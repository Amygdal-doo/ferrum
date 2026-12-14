//! [`BackgroundAgents`]: the dashboard's view model. It follows a
//! [`Scheduler`] (every [`TaskUpdate`]), keeps the tasks, the diff totals,
//! the logs of the tasks a view opened and their open permission prompts,
//! raises notifications when a task needs the user, finishes or fails, and
//! runs the user's actions (blocking git off the UI thread), reporting
//! each as a [`Notice`].

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ferrum_ui::Notice;
use ferrumagent_background::finish::{CommandRunner, SystemRunner};
use ferrumagent_background::git::Diff;
use ferrumagent_background::scheduler::SessionFactory;
use ferrumagent_background::{
    ApplyMode, BackgroundTask, LaunchRequest, LogEntry, LogKind, Scheduler, SchedulerConfig,
    TaskStatus, TaskUpdate,
};
use ferrumagent_core::models::ModelStore;
use ferrumagent_core::permissions::{Decision, PermissionRequest};
use ferrumagent_core::session::AgentOption;
use ferrumagent_core::thread::ThreadEvent;
use ferrumagent_ui::{DONE_EVENT, FAILED_EVENT, NEEDS_YOU_EVENT, Notifier, ToastClick};
use futures::StreamExt;
use gpui::{App, AppContext as _, Context, Entity, EventEmitter, Global, Task};

/// Where Create PR pushes.
pub const REMOTE: &str = "origin";

/// What the model tells its views.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentsEvent {
    /// Show this task (a notification was clicked).
    OpenTask(String),
}

/// See the module docs.
pub struct BackgroundAgents {
    scheduler: Scheduler,
    session: SessionFactory,
    tasks: Vec<BackgroundTask>,
    diffs: HashMap<String, Result<Diff, String>>,
    logs: HashMap<String, Vec<LogEntry>>,
    /// Text streaming in, not yet a log line.
    streaming: HashMap<String, String>,
    permissions: HashMap<String, Vec<PermissionRequest>>,
    /// Tasks whose permission prompt the user denied.
    denied: HashSet<String>,
    /// An action running for a task ("Applying…").
    busy: HashMap<String, &'static str>,
    notice: Option<Notice>,
    notifier: Notifier,
    pr_runner: Arc<dyn CommandRunner>,
    _listen: Task<()>,
    _dismiss: Option<Task<()>>,
}

impl EventEmitter<AgentsEvent> for BackgroundAgents {}

struct Shared(Entity<BackgroundAgents>);

impl Global for Shared {}

impl BackgroundAgents {
    /// The app's one model (every window shares it, so a task is never run
    /// by two schedulers). `config` is only called the first time.
    pub fn shared(
        config: impl FnOnce() -> SchedulerConfig,
        cx: &mut App,
    ) -> Result<Entity<Self>, String> {
        if let Some(shared) = cx.try_global::<Shared>() {
            return Ok(shared.0.clone());
        }
        let config = config();
        let session = config.session.clone();
        let scheduler = Scheduler::open(config)?;
        let model = cx.new(|cx| Self::new(scheduler, session, cx));
        cx.set_global(Shared(model.clone()));
        Ok(model)
    }

    /// A model over `scheduler`; `session` is the scheduler's session
    /// factory (for the agents the launch dialog offers).
    pub fn new(scheduler: Scheduler, session: SessionFactory, cx: &mut Context<Self>) -> Self {
        let mut updates = scheduler.subscribe();
        let listen = cx.spawn(async move |this, cx| {
            while let Some(update) = updates.next().await {
                let mut batch = vec![update];
                while let Ok(more) = updates.try_recv() {
                    batch.push(more);
                    if batch.len() >= 256 {
                        break;
                    }
                }
                let alive = this.update(cx, |this, cx| {
                    for update in batch {
                        this.on_update(update, cx);
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
            }
        });
        let mut this = Self {
            tasks: scheduler.tasks(),
            scheduler,
            session,
            diffs: HashMap::new(),
            logs: HashMap::new(),
            streaming: HashMap::new(),
            permissions: HashMap::new(),
            denied: HashSet::new(),
            busy: HashMap::new(),
            notice: None,
            notifier: ferrumagent_ui::default_notifier(),
            pr_runner: Arc::new(SystemRunner),
            _listen: listen,
            _dismiss: None,
        };
        let ids: Vec<String> = this
            .tasks
            .iter()
            .filter(|t| has_diff(t.status))
            .map(|t| t.id.clone())
            .collect();
        for id in ids {
            this.refresh_diff(&id, cx);
        }
        this
    }

    /// How notifications are delivered (tests record them).
    pub fn set_notifier(&mut self, notifier: Notifier) {
        self.notifier = notifier;
    }

    /// Runs `git push` and `gh` for Create PR (tests stand in for them).
    pub fn set_pr_runner(&mut self, runner: Arc<dyn CommandRunner>) {
        self.pr_runner = runner;
    }

    pub fn scheduler(&self) -> &Scheduler {
        &self.scheduler
    }

    pub fn tasks(&self) -> &[BackgroundTask] {
        &self.tasks
    }

    pub fn task(&self, id: &str) -> Option<&BackgroundTask> {
        self.tasks.iter().find(|t| t.id == id)
    }

    /// The tasks in dashboard sections ([`TaskStatus::ORDER`]: needing
    /// input, running and queued first), newest first in each; empty
    /// sections left out.
    pub fn groups(&self) -> Vec<(TaskStatus, Vec<&BackgroundTask>)> {
        TaskStatus::ORDER
            .iter()
            .filter_map(|&status| {
                let mut tasks: Vec<&BackgroundTask> =
                    self.tasks.iter().filter(|t| t.status == status).collect();
                tasks.sort_by_key(|t| std::cmp::Reverse(t.created));
                (!tasks.is_empty()).then_some((status, tasks))
            })
            .collect()
    }

    /// `(+lines, −lines)` of a task's branch, once read.
    pub fn totals(&self, id: &str) -> Option<(usize, usize)> {
        match self.diffs.get(id)? {
            Ok(diff) => Some(diff.totals()),
            Err(_) => None,
        }
    }

    pub fn diff(&self, id: &str) -> Option<&Result<Diff, String>> {
        self.diffs.get(id)
    }

    /// The task's log (read the first time a view asks, then live).
    pub fn log(&mut self, id: &str) -> &[LogEntry] {
        if !self.logs.contains_key(id) {
            let log = self.scheduler.log(id);
            self.logs.insert(id.to_string(), log);
        }
        &self.logs[id]
    }

    /// The agent's text still streaming in.
    pub fn streaming(&self, id: &str) -> Option<&str> {
        self.streaming
            .get(id)
            .map(String::as_str)
            .filter(|s| !s.is_empty())
    }

    pub fn permissions(&self, id: &str) -> &[PermissionRequest] {
        self.permissions.get(id).map_or(&[], Vec::as_slice)
    }

    /// The user denied one of the task's prompts (offer a follow-up).
    pub fn was_denied(&self, id: &str) -> bool {
        self.denied.contains(id)
    }

    pub fn busy(&self, id: &str) -> Option<&'static str> {
        self.busy.get(id).copied()
    }

    pub fn notice(&self) -> Option<&Notice> {
        self.notice.as_ref()
    }

    pub fn dismiss_notice(&mut self, cx: &mut Context<Self>) {
        self.notice = None;
        cx.notify();
    }

    /// The agents the launch dialog offers (the Agent pane's list).
    pub fn agent_options(&self, repo: &Path) -> Vec<AgentOption> {
        ModelStore::from_config(&(self.session)(repo)).agent_options()
    }

    // ----- Updates ------------------------------------------------------

    fn on_update(&mut self, update: TaskUpdate, cx: &mut Context<Self>) {
        match update {
            TaskUpdate::Task(task) => {
                let task = *task;
                let before = self.task(&task.id).map(|t| t.status);
                match self.tasks.iter_mut().find(|t| t.id == task.id) {
                    Some(slot) => *slot = task.clone(),
                    None => self.tasks.push(task.clone()),
                }
                if before != Some(task.status) {
                    self.status_changed(&task, cx);
                }
            }
            TaskUpdate::Removed(id) => {
                self.tasks.retain(|t| t.id != id);
                self.streaming.remove(&id);
                self.diffs.remove(&id);
                self.logs.remove(&id);
                self.permissions.remove(&id);
            }
            TaskUpdate::Log { id, entry } => {
                match &entry.kind {
                    LogKind::Text { .. } => {
                        self.streaming.remove(&id);
                    }
                    LogKind::Commit { .. } => self.refresh_diff(&id, cx),
                    LogKind::Permission { allowed: None, .. } => {
                        self.permissions
                            .insert(id.clone(), self.scheduler.open_permissions(&id));
                    }
                    _ => {}
                }
                if let Some(log) = self.logs.get_mut(&id) {
                    log.push(*entry);
                }
            }
            TaskUpdate::Thread { id, event } => match *event {
                ThreadEvent::TextDelta(delta) => {
                    self.streaming.entry(id).or_default().push_str(&delta);
                }
                ThreadEvent::ToolCallUpdated { changed, .. } if !changed.is_empty() => {
                    self.refresh_diff(&id, cx);
                }
                _ => {}
            },
        }
    }

    fn status_changed(&mut self, task: &BackgroundTask, cx: &mut Context<Self>) {
        let id = task.id.clone();
        if task.status == TaskStatus::NeedsInput {
            self.permissions
                .insert(id.clone(), self.scheduler.open_permissions(&id));
        } else {
            self.permissions.remove(&id);
        }
        if !task.status.is_active() {
            self.streaming.remove(&id);
        }
        if matches!(task.status, TaskStatus::Queued | TaskStatus::SettingUp) {
            self.denied.remove(&id);
        }
        if has_diff(task.status) {
            self.refresh_diff(&id, cx);
        }
        let title = ferrumagent_core::status::one_line(&task.title, 60);
        let (event, heading, body) = match task.status {
            TaskStatus::NeedsInput => (
                NEEDS_YOU_EVENT,
                format!("{title} needs you"),
                task.question
                    .clone()
                    .unwrap_or_else(|| "A permission prompt is waiting.".into()),
            ),
            TaskStatus::Done => (
                DONE_EVENT,
                format!("{title} finished"),
                format!("Review its branch {} and apply it.", task.branch),
            ),
            TaskStatus::Failed => (
                FAILED_EVENT,
                format!("{title} failed"),
                task.error
                    .clone()
                    .unwrap_or_else(|| "The agent failed.".into()),
            ),
            _ => return,
        };
        let model = cx.weak_entity();
        let click: ToastClick = std::rc::Rc::new(move |_, cx| {
            let id = id.clone();
            model
                .update(cx, |_, cx| cx.emit(AgentsEvent::OpenTask(id)))
                .ok();
        });
        (self.notifier)(event, heading, body, click, cx);
    }

    /// Reads the task's diff again, off the UI thread.
    pub fn refresh_diff(&mut self, id: &str, cx: &mut Context<Self>) {
        let scheduler = self.scheduler.clone();
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            let job = id.clone();
            let diff = cx
                .background_spawn(async move { scheduler.diff(&job) })
                .await;
            this.update(cx, |this, cx| {
                this.diffs.insert(id, diff);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn show(&mut self, notice: Notice, cx: &mut Context<Self>) {
        self.notice = Some(notice);
        self._dismiss = Some(Notice::dismiss_later(cx, |this: &mut Self, _| {
            this.notice = None;
        }));
        cx.notify();
    }

    fn report(&mut self, result: Result<String, String>, cx: &mut Context<Self>) {
        match result {
            Ok(message) => self.show(Notice::info(message), cx),
            Err(error) => self.show(Notice::error(error), cx),
        }
    }

    /// Runs blocking `work` for task `id` off the UI thread, shows `label`
    /// meanwhile and the outcome after.
    fn run(
        &mut self,
        id: &str,
        label: &'static str,
        work: impl FnOnce(Scheduler) -> Result<String, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.busy.contains_key(id) {
            return;
        }
        self.busy.insert(id.to_string(), label);
        cx.notify();
        let scheduler = self.scheduler.clone();
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { work(scheduler) }).await;
            this.update(cx, |this, cx| {
                this.busy.remove(&id);
                this.report(result, cx);
                this.refresh_diff(&id, cx);
            })
            .ok();
        })
        .detach();
    }

    // ----- Actions --------------------------------------------------------

    /// Queues a new task; `done` gets the outcome (the dialog closes on
    /// success).
    pub fn launch(
        &mut self,
        request: LaunchRequest,
        done: impl FnOnce(Result<BackgroundTask, String>, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        let scheduler = self.scheduler.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { scheduler.launch(request) })
                .await;
            this.update(cx, |this, cx| {
                if let Err(e) = &result {
                    this.show(Notice::error(e.clone()), cx);
                }
            })
            .ok();
            cx.update(|cx| done(result, cx));
        })
        .detach();
    }

    pub fn stop(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Err(e) = self.scheduler.stop(id) {
            self.show(Notice::error(e), cx);
        }
    }

    pub fn resume(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Err(e) = self.scheduler.resume(id) {
            self.show(Notice::error(e), cx);
        }
    }

    pub fn retry(&mut self, id: &str, cx: &mut Context<Self>) {
        let job = id.to_string();
        self.run(
            id,
            "Starting over…",
            move |s| {
                s.retry(&job)
                    .map(|()| "Started over from the base commit.".into())
            },
            cx,
        );
    }

    /// Answers a permission prompt.
    pub fn respond(&mut self, id: &str, request: u64, decision: Decision, cx: &mut Context<Self>) {
        match self.scheduler.respond(id, request, decision) {
            Ok(()) => {
                if decision == Decision::Deny {
                    self.denied.insert(id.to_string());
                }
                if let Some(open) = self.permissions.get_mut(id) {
                    open.retain(|r| r.id != request);
                }
                cx.notify();
            }
            Err(e) => self.show(Notice::error(e), cx),
        }
    }

    /// Continues the task in its thread with `prompt`.
    pub fn follow_up(&mut self, id: &str, prompt: &str, cx: &mut Context<Self>) -> bool {
        match self.scheduler.follow_up(id, prompt) {
            Ok(()) => {
                self.denied.remove(id);
                true
            }
            Err(e) => {
                self.show(Notice::error(e), cx);
                false
            }
        }
    }

    /// Merges, squashes or cherry-picks the branch into the user's
    /// checkout; a checkout with uncommitted changes is refused.
    pub fn apply(&mut self, id: &str, mode: ApplyMode, cx: &mut Context<Self>) {
        let job = id.to_string();
        self.run(
            id,
            "Applying…",
            move |s| {
                let task = s.task(&job).ok_or("No such task.")?;
                s.apply(&job, mode)
                    .map(|sha| {
                        format!(
                            "{} into {} ({}).",
                            mode.outcome().label(),
                            task.base_ref,
                            sha.get(..8).unwrap_or(&sha)
                        )
                    })
                    .map_err(|e| format!("Apply refused: {e}"))
            },
            cx,
        );
    }

    /// Pushes the branch to `origin` and opens a pull request. Only ever
    /// called from the Create PR button.
    pub fn create_pr(&mut self, id: &str, cx: &mut Context<Self>) {
        let job = id.to_string();
        let runner = self.pr_runner.clone();
        self.run(
            id,
            "Opening a pull request…",
            move |s| {
                s.create_pr(&job, runner.as_ref(), REMOTE)
                    .map(|url| format!("Pull request opened: {url}"))
                    .map_err(|e| e.to_string())
            },
            cx,
        );
    }

    /// Deletes the worktree and branch (the view asked for confirmation).
    pub fn discard(&mut self, id: &str, cx: &mut Context<Self>) {
        let job = id.to_string();
        self.run(
            id,
            "Discarding…",
            move |s| {
                s.discard(&job)
                    .map(|()| "Discarded the worktree and branch.".into())
                    .map_err(|e| e.to_string())
            },
            cx,
        );
    }

    /// Removes an applied task's worktree (its branch stays).
    pub fn clean_up(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(task) = self.task(id).cloned() else {
            return;
        };
        self.run(
            id,
            "Cleaning up…",
            move |_| {
                ferrumagent_background::git::remove(&task.repo, &task.worktree)
                    .map(|()| "Removed the worktree.".into())
            },
            cx,
        );
    }

    /// Drops an applied or discarded task from the list.
    pub fn forget(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Err(e) = self.scheduler.forget(id) {
            self.show(Notice::error(e), cx);
        }
    }
}

/// Whether a task in `status` has a worktree or branch worth diffing.
fn has_diff(status: TaskStatus) -> bool {
    !matches!(
        status,
        TaskStatus::Queued | TaskStatus::SettingUp | TaskStatus::Discarded
    )
}

/// The repository a dashboard opened on launches into by default.
pub fn default_repo(project: Option<&Path>, tasks: &[BackgroundTask]) -> Option<PathBuf> {
    project
        .map(Path::to_path_buf)
        .or_else(|| tasks.last().map(|t| t.repo.clone()))
}
