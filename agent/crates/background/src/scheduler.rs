//! [`Scheduler`]: the background agents of every repository. Tasks wait in
//! a FIFO queue and start while fewer than `max_parallel` run (3 by
//! default; a repository's `.ferrum/agents.toml` can lower its own share).
//! Each runs in [`crate::runner`]. Every change is saved to `tasks.json`
//! and sent to [`Scheduler::subscribe`]rs.
//!
//! Nothing resumes by itself after a restart: tasks that were running come
//! back Interrupted; queued ones start again.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use chrono::Utc;
use ferrumagent_core::permissions::{Decision, PermissionRequest};
use ferrumagent_core::session::{AgentChoice, SessionConfig};
use ferrumagent_core::thread::title_from;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use tokio::runtime::Handle;

use crate::config::{RepoAgentsConfig, WorktreeLocation};
use crate::model::{BackgroundTask, LogEntry, LogKind, TaskStatus, TaskUpdate};
use crate::runner::RunHandle;
use crate::store::TaskStore;

pub const DEFAULT_MAX_PARALLEL: usize = 3;

/// The chat session settings for a task's worktree. The runner then sets
/// the mode, the agent, the thread to resume and the approval level.
pub type SessionFactory = Arc<dyn Fn(&Path) -> SessionConfig + Send + Sync>;

#[derive(Clone)]
pub struct SchedulerConfig {
    /// `tasks.json` and `logs/`.
    pub state_dir: PathBuf,
    /// Worktrees of repositories that do not keep their own.
    pub worktrees_dir: PathBuf,
    pub max_parallel: usize,
    pub session: SessionFactory,
}

impl SchedulerConfig {
    /// The default folders (see [`crate::paths`]) and the user's agent
    /// settings and keys, with threads and permission choices kept apart
    /// from the interactive chat's.
    pub fn load() -> Self {
        let state_dir = crate::paths::background_home();
        Self {
            session: default_session(crate::paths::sessions_home(&state_dir)),
            worktrees_dir: crate::paths::worktrees_home(),
            max_parallel: DEFAULT_MAX_PARALLEL,
            state_dir,
        }
    }
}

/// [`SessionConfig::load`] for the worktree, with `home` as its thread and
/// permission folder and the login shell's `PATH`.
pub fn default_session(home: PathBuf) -> SessionFactory {
    ferrumagent_core::shell_path::resolve_in_background();
    Arc::new(move |worktree: &Path| {
        let mut config = SessionConfig::load(worktree);
        config.home = home.clone();
        if config.path_env.is_none() {
            config.path_env = ferrumagent_core::shell_path::resolved();
        }
        config
    })
}

/// What the launch dialog asks for.
#[derive(Debug, Clone, Default)]
pub struct LaunchRequest {
    /// Any folder in the repository.
    pub repo: PathBuf,
    pub prompt: String,
    /// Default: from the prompt.
    pub title: Option<String>,
    /// Default: the user's default agent.
    pub agent: Option<AgentChoice>,
    /// The branch (or commit) to start from and apply back to. Default:
    /// the checked-out branch.
    pub base: Option<String>,
}

#[derive(Default)]
pub(crate) struct State {
    pub tasks: Vec<BackgroundTask>,
    pub queue: VecDeque<String>,
    pub running: HashMap<String, Arc<RunHandle>>,
    /// Messages to send instead of the resume prompt, by task.
    pub follow_ups: HashMap<String, String>,
}

pub(crate) struct Inner {
    pub config: SchedulerConfig,
    pub max_parallel: AtomicUsize,
    pub store: TaskStore,
    pub state: Mutex<State>,
    subscribers: Mutex<Vec<UnboundedSender<TaskUpdate>>>,
    pub runtime: Handle,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Inner {
    pub fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    pub fn emit(&self, update: TaskUpdate) {
        lock(&self.subscribers).retain(|tx| tx.unbounded_send(update.clone()).is_ok());
    }

    pub fn task(&self, id: &str) -> Option<BackgroundTask> {
        self.state().tasks.iter().find(|t| t.id == id).cloned()
    }

    /// Changes a task, saves every task and tells subscribers.
    pub fn update(&self, id: &str, f: impl FnOnce(&mut BackgroundTask)) -> Option<BackgroundTask> {
        let mut state = self.state();
        let task = state.tasks.iter_mut().find(|t| t.id == id)?;
        f(task);
        task.updated = Utc::now();
        let task = task.clone();
        self.save(&state.tasks);
        drop(state);
        self.emit(TaskUpdate::Task(Box::new(task.clone())));
        Some(task)
    }

    /// Sets the status (logged when it changes).
    pub fn set_status(&self, id: &str, status: TaskStatus) -> Option<BackgroundTask> {
        let before = self.task(id)?.status;
        let task = self.update(id, |t| t.set_status(status));
        if before != status {
            self.log(id, LogKind::Status { status });
        }
        task
    }

    pub fn save(&self, tasks: &[BackgroundTask]) {
        if let Err(e) = self.store.save(tasks) {
            tracing::warn!("saving background tasks: {e}");
        }
    }

    pub fn log(&self, id: &str, kind: LogKind) {
        let entry = LogEntry::now(kind);
        if let Err(e) = self.store.append_log(id, &entry) {
            tracing::warn!("background task log: {e}");
        }
        self.emit(TaskUpdate::Log {
            id: id.to_string(),
            entry: Box::new(entry),
        });
    }

    /// Starts queued tasks while there is room.
    pub fn pump(self: &Arc<Self>) {
        let max = self.max_parallel.load(Ordering::SeqCst).max(1);
        let mut starts = Vec::new();
        {
            let mut state = self.state();
            let mut per_repo: HashMap<PathBuf, usize> = HashMap::new();
            for id in state.running.keys() {
                if let Some(task) = state.tasks.iter().find(|t| &t.id == id) {
                    *per_repo.entry(task.repo.clone()).or_default() += 1;
                }
            }
            let mut caps: HashMap<PathBuf, usize> = HashMap::new();
            let mut index = 0;
            while index < state.queue.len() && state.running.len() < max {
                let id = state.queue[index].clone();
                let Some(task) = state.tasks.iter().find(|t| t.id == id) else {
                    state.queue.remove(index);
                    continue;
                };
                let repo = task.repo.clone();
                let cap = *caps.entry(repo.clone()).or_insert_with(|| {
                    RepoAgentsConfig::load(&repo)
                        .ok()
                        .and_then(|c| c.max_parallel)
                        .unwrap_or(usize::MAX)
                });
                let busy = per_repo.entry(repo).or_default();
                if *busy >= cap {
                    index += 1;
                    continue;
                }
                *busy += 1;
                state.queue.remove(index);
                let handle = Arc::new(RunHandle::default());
                state.running.insert(id.clone(), handle.clone());
                starts.push((id, handle));
            }
        }
        for (id, handle) in starts {
            let inner = self.clone();
            self.runtime.spawn(async move {
                let status = crate::runner::run(&inner, &id, &handle).await;
                // Out of the running set before the final status shows, so
                // a resume right after it finds the task idle.
                inner.state().running.remove(&id);
                inner.set_status(&id, status);
                inner.pump();
            });
        }
    }

    pub fn enqueue(self: &Arc<Self>, id: &str) -> Result<(), String> {
        {
            let mut state = self.state();
            if state.running.contains_key(id) || state.queue.iter().any(|q| q == id) {
                return Err("That task is already queued or running.".into());
            }
            state.queue.push_back(id.to_string());
        }
        self.set_status(id, TaskStatus::Queued);
        self.pump();
        Ok(())
    }
}

/// The background agents of every repository; cheap to clone.
#[derive(Clone)]
pub struct Scheduler {
    pub(crate) inner: Arc<Inner>,
}

impl Scheduler {
    /// Loads the saved tasks and starts the queued ones. Async work runs
    /// on the FerrumChat runtime.
    pub fn open(config: SchedulerConfig) -> Result<Self, String> {
        let store = TaskStore::new(&config.state_dir);
        let mut tasks = store.load()?;
        tasks.sort_by_key(|t| t.created);
        let queue = tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Queued)
            .map(|t| t.id.clone())
            .collect();
        let inner = Arc::new(Inner {
            max_parallel: AtomicUsize::new(config.max_parallel),
            config,
            store,
            state: Mutex::new(State {
                tasks,
                queue,
                running: HashMap::new(),
                follow_ups: HashMap::new(),
            }),
            subscribers: Mutex::new(Vec::new()),
            runtime: ferrumagent_core::runtime::handle(),
        });
        inner.save(&inner.state().tasks);
        inner.pump();
        Ok(Self { inner })
    }

    /// Every change from now on.
    pub fn subscribe(&self) -> UnboundedReceiver<TaskUpdate> {
        let (tx, rx) = unbounded();
        lock(&self.inner.subscribers).push(tx);
        rx
    }

    /// Every task, oldest first.
    pub fn tasks(&self) -> Vec<BackgroundTask> {
        self.inner.state().tasks.clone()
    }

    pub fn task(&self, id: &str) -> Option<BackgroundTask> {
        self.inner.task(id)
    }

    /// The saved log of a task.
    pub fn log(&self, id: &str) -> Vec<LogEntry> {
        self.inner.store.read_log(id)
    }

    pub fn max_parallel(&self) -> usize {
        self.inner.max_parallel.load(Ordering::SeqCst)
    }

    pub fn set_max_parallel(&self, max: usize) {
        self.inner.max_parallel.store(max.max(1), Ordering::SeqCst);
        self.inner.pump();
    }

    /// Queues a new task on a new branch from the repository's HEAD.
    /// Blocking (git): call it off the UI thread.
    pub fn launch(&self, request: LaunchRequest) -> Result<BackgroundTask, String> {
        if request.prompt.trim().is_empty() {
            return Err("Describe the task first.".into());
        }
        let base = crate::git::base_on(&request.repo, request.base.as_deref())?;
        let config = RepoAgentsConfig::load(&base.root)?;
        let id = crate::model::new_id();
        let title = request
            .title
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| title_from(&request.prompt));
        let worktree = match config.worktrees {
            WorktreeLocation::Home => self
                .inner
                .config
                .worktrees_dir
                .join(crate::paths::repo_key(&base.root))
                .join(&id),
            WorktreeLocation::Repo => base.root.join(".ferrum").join("worktrees").join(&id),
        };
        let now = Utc::now();
        let task = BackgroundTask {
            branch: crate::model::branch_name(&config.branch_prefix, &title, &id),
            id,
            title,
            prompt: request.prompt,
            agent: request.agent.map(|a| a.key()),
            repo: base.root,
            base_ref: base.ref_name,
            base_sha: base.sha,
            worktree,
            thread_id: None,
            status: TaskStatus::Queued,
            usage: Default::default(),
            cost: None,
            created: now,
            updated: now,
            started: None,
            finished: None,
            outcome: None,
            error: None,
            pr_url: None,
            commit: None,
            question: None,
            attempts: 0,
        };
        {
            let mut state = self.inner.state();
            state.tasks.push(task.clone());
            self.inner.save(&state.tasks);
        }
        self.inner.emit(TaskUpdate::Task(Box::new(task.clone())));
        self.inner.enqueue(&task.id)?;
        Ok(task)
    }

    /// Stops a queued or running task (its worktree is kept).
    pub fn stop(&self, id: &str) -> Result<(), String> {
        let handle = {
            let mut state = self.inner.state();
            if let Some(at) = state.queue.iter().position(|q| q == id) {
                state.queue.remove(at);
                None
            } else {
                Some(
                    state
                        .running
                        .get(id)
                        .cloned()
                        .ok_or("That task is not running.")?,
                )
            }
        };
        match handle {
            Some(handle) => handle.stop(),
            None => {
                self.inner.set_status(id, TaskStatus::Stopped);
            }
        }
        Ok(())
    }

    /// Continues an interrupted, stopped or failed task in its worktree and
    /// thread.
    pub fn resume(&self, id: &str) -> Result<(), String> {
        let task = self.task(id).ok_or("No such task.")?;
        if !task.status.can_resume() {
            return Err(format!("A {} task cannot be resumed.", task.status.label()));
        }
        self.inner.enqueue(id)
    }

    /// Continues a finished (Done), stopped, interrupted or failed task in
    /// its worktree and thread with a new message from the user — after
    /// they denied a permission, say. Its work is committed again when the
    /// turn ends.
    pub fn follow_up(&self, id: &str, prompt: &str) -> Result<(), String> {
        let prompt = prompt.trim();
        if prompt.is_empty() {
            return Err("Write the follow-up first.".into());
        }
        let task = self.task(id).ok_or("No such task.")?;
        if !(task.status.can_resume() || task.status == TaskStatus::Done) {
            return Err(format!(
                "A {} task cannot take a follow-up.",
                task.status.label()
            ));
        }
        self.inner
            .state()
            .follow_ups
            .insert(id.to_string(), prompt.to_string());
        self.inner.log(
            id,
            LogKind::Notice {
                message: format!("Follow-up: {prompt}"),
            },
        );
        self.inner.enqueue(id).inspect_err(|_| {
            self.inner.state().follow_ups.remove(id);
        })
    }

    /// Starts a task over: a fresh worktree and branch from its base
    /// commit, and a new thread. Blocking (git).
    pub fn retry(&self, id: &str) -> Result<(), String> {
        let task = self.task(id).ok_or("No such task.")?;
        if !task.status.can_retry() {
            return Err(format!("A {} task cannot be retried.", task.status.label()));
        }
        if self.inner.state().running.contains_key(id) {
            return Err("That task is still stopping.".into());
        }
        crate::git::remove(&task.repo, &task.worktree)?;
        crate::git::delete_branch(&task.repo, &task.branch)?;
        self.inner.update(id, |t| {
            t.thread_id = None;
            t.commit = None;
            t.started = None;
        });
        self.inner.log(
            id,
            LogKind::Notice {
                message: "Starting over from the base commit.".into(),
            },
        );
        self.inner.enqueue(id)
    }

    /// The permission prompts a NeedsInput task waits on.
    pub fn open_permissions(&self, id: &str) -> Vec<PermissionRequest> {
        let handle = self.inner.state().running.get(id).cloned();
        handle.map(|h| h.open_permissions()).unwrap_or_default()
    }

    /// Answers one of [`Self::open_permissions`].
    pub fn respond(&self, id: &str, request: u64, decision: Decision) -> Result<(), String> {
        let handle = self
            .inner
            .state()
            .running
            .get(id)
            .cloned()
            .ok_or("That task is not running.")?;
        handle.respond(request, decision)
    }

    /// Drops an applied or discarded task from the list and its log.
    pub fn forget(&self, id: &str) -> Result<(), String> {
        let mut state = self.inner.state();
        let at = state
            .tasks
            .iter()
            .position(|t| t.id == id)
            .ok_or("No such task.")?;
        if !matches!(
            state.tasks[at].status,
            TaskStatus::Applied | TaskStatus::Discarded
        ) {
            return Err("Apply or discard the task first.".into());
        }
        state.tasks.remove(at);
        self.inner.save(&state.tasks);
        drop(state);
        self.inner.store.remove_log(id);
        self.inner.emit(TaskUpdate::Removed(id.to_string()));
        Ok(())
    }
}
