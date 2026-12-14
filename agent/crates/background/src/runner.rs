//! One run of a task: make the worktree (and run the repository's setup
//! commands in it), open a [`ChatSession`] there, send the prompt (or ask
//! a resumed thread to carry on), answer its permission prompts, and when
//! the turn ends commit everything on the task's branch.
//!
//! Nobody watches a background task, so permissions are decided here:
//! reading is allowed; file edits are allowed when every path they name is
//! inside the worktree; commands run only when the repository's
//! `allow_commands` covers them. Anything else leaves the prompt open and
//! the task NeedsInput until the user answers it.

use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use ferrumagent_core::modes::Mode;
use ferrumagent_core::permissions::{Approval, Decision, PermissionRequest};
use ferrumagent_core::provider::StopReason;
use ferrumagent_core::session::{AgentChoice, ChatSession, SessionEvent};
use ferrumagent_core::thread::ThreadEvent;
use ferrumagent_core::tools::{Access, CommandOutput, CommandRunner};
use futures::StreamExt;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::config::{RepoAgentsConfig, WorktreeLocation};
use crate::model::{LogKind, TaskStatus, TaskUpdate};
use crate::scheduler::Inner;

/// Sent to a resumed thread that already has messages.
pub const RESUME_PROMPT: &str =
    "You were interrupted. Continue the task where you left off and finish it.";

/// Setup output kept per command (the tail).
const SETUP_OUTPUT_LIMIT: usize = 30 * 1024;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A running task, as the scheduler reaches it.
#[derive(Default)]
pub struct RunHandle {
    cancel: CancellationToken,
    session: Mutex<Option<ChatSession>>,
    open: Mutex<Vec<PermissionRequest>>,
}

impl RunHandle {
    pub fn stop(&self) {
        self.cancel.cancel();
        if let Some(session) = lock(&self.session).as_ref() {
            session.cancel();
        }
    }

    pub fn open_permissions(&self) -> Vec<PermissionRequest> {
        lock(&self.open).clone()
    }

    pub fn respond(&self, request: u64, decision: Decision) -> Result<(), String> {
        let session = lock(&self.session)
            .clone()
            .ok_or("The task has no session.")?;
        {
            let mut open = lock(&self.open);
            let before = open.len();
            open.retain(|r| r.id != request);
            if open.len() == before {
                return Err("That question was already answered.".into());
            }
        }
        session.respond_permission(request, decision);
        Ok(())
    }
}

/// Runs the task to its end; returns the status it ends in (Done, Failed
/// or Stopped).
pub(crate) async fn run(inner: &Arc<Inner>, id: &str, handle: &RunHandle) -> TaskStatus {
    match run_inner(inner, id, handle).await {
        Ok(status) => status,
        Err(e) if handle.cancel.is_cancelled() => {
            inner.log(id, LogKind::Notice { message: e });
            TaskStatus::Stopped
        }
        Err(e) => {
            inner.log(id, LogKind::Error { message: e.clone() });
            inner.update(id, |t| t.error = Some(e));
            TaskStatus::Failed
        }
    }
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(f)
        .await
        .unwrap_or_else(|e| Err(e.to_string()))
}

async fn run_inner(inner: &Arc<Inner>, id: &str, handle: &RunHandle) -> Result<TaskStatus, String> {
    let task = inner.task(id).ok_or("the task is gone")?;
    let repo = task.repo.clone();
    let config = {
        let repo = repo.clone();
        blocking(move || RepoAgentsConfig::load(&repo)).await?
    };
    inner.set_status(id, TaskStatus::SettingUp);
    inner.update(id, |t| t.attempts += 1);

    let mut session_config = (inner.config.session)(&task.worktree);
    let fresh = !task.worktree.exists();
    if fresh {
        let (repo, worktree, branch, base) = (
            repo.clone(),
            task.worktree.clone(),
            task.branch.clone(),
            task.base_sha.clone(),
        );
        let location = config.worktrees;
        blocking(move || {
            if location == WorktreeLocation::Repo {
                crate::git::exclude(&repo, "/.ferrum/worktrees/")?;
            }
            if crate::git::branch_exists(&repo, &branch) {
                // A stopped run's branch whose folder was deleted.
                crate::git::prune(&repo)?;
                let path = worktree.to_string_lossy().into_owned();
                crate::git::locked(&repo, || {
                    crate::git::git(&repo, &["worktree", "add", &path, &branch])
                })?;
                Ok(())
            } else {
                crate::git::add_worktree(&repo, &worktree, &branch, &base).map(|_| ())
            }
        })
        .await?;
        for command in &config.setup {
            if handle.cancel.is_cancelled() {
                return Ok(TaskStatus::Stopped);
            }
            let out = setup_command(
                command,
                &task.worktree,
                &config,
                session_config.path_env.as_deref(),
                &handle.cancel,
            )
            .await;
            inner.log(
                id,
                LogKind::Setup {
                    command: command.clone(),
                    exit_code: out.exit_code,
                    output: out.output.clone(),
                },
            );
            if handle.cancel.is_cancelled() {
                return Ok(TaskStatus::Stopped);
            }
            if out.exit_code != Some(0) {
                return Err(format!(
                    "Setup failed: `{command}` {}",
                    match out.exit_code {
                        Some(code) => format!("exited with {code}"),
                        None => "did not finish".into(),
                    }
                ));
            }
        }
    }

    // The session.
    session_config.mode = Mode::Agent;
    // Every write and command reaches the broker below, whatever the
    // user's approval level for the interactive chat.
    session_config.settings.approval = Approval::Ask;
    session_config.thread_id = task.thread_id.clone();
    if let Some(agent) = task.agent.as_deref().and_then(AgentChoice::parse) {
        session_config.agent = Some(agent);
    }
    if !config.env.is_empty() {
        session_config.runner = Arc::new(EnvRunner {
            inner: session_config.runner.clone(),
            env: config.env.clone().into_iter().collect(),
        });
    }
    let (session, mut events) = blocking(move || ChatSession::new(session_config)).await?;
    *lock(&handle.session) = Some(session.clone());
    if handle.cancel.is_cancelled() {
        return Ok(TaskStatus::Stopped);
    }
    let thread = session.thread();
    let resumed = !thread.messages.is_empty();
    inner.update(id, |t| t.thread_id = Some(thread.id.clone()));
    inner.set_status(id, TaskStatus::Running);
    let follow_up = inner.state().follow_ups.remove(id);
    let message = match (follow_up, resumed) {
        (Some(follow_up), true) => follow_up,
        (Some(follow_up), false) => format!("{}\n\n{follow_up}", task.prompt),
        (None, true) => RESUME_PROMPT.to_string(),
        (None, false) => task.prompt.clone(),
    };
    session.send(&message, Vec::new());

    let worktree = task
        .worktree
        .canonicalize()
        .unwrap_or_else(|_| task.worktree.clone());
    let mut log = ThreadLog::default();
    let mut stop: Option<StopReason> = None;
    let mut started = false;
    loop {
        let event = tokio::select! {
            e = events.next() => e,
            _ = handle.cancel.cancelled(), if !session_cancelled(handle) => {
                session.cancel();
                continue;
            }
        };
        let Some(event) = event else {
            log.flush(inner, id);
            return Err("The agent session ended unexpectedly.".into());
        };
        match event {
            SessionEvent::Thread(event) => {
                if let ThreadEvent::TurnEnded(reason) = &event {
                    stop = Some(reason.clone());
                }
                if let ThreadEvent::Usage { usage, .. } = &event {
                    let usage = *usage;
                    inner.update(id, |t| t.usage.add(usage));
                }
                log.push(inner, id, event);
            }
            SessionEvent::Permission(request) => {
                let allowed = decide(&request, &worktree, &config);
                inner.log(
                    id,
                    LogKind::Permission {
                        request: request.clone(),
                        allowed: allowed.then_some(true),
                    },
                );
                if allowed {
                    session.respond_permission(request.id, Decision::AllowOnce);
                } else {
                    let question = ferrumagent_core::status::permission_summary(&request);
                    lock(&handle.open).push(request);
                    inner.set_status(id, TaskStatus::NeedsInput);
                    inner.update(id, |t| t.question = Some(question));
                }
            }
            SessionEvent::PermissionClosed(request) => {
                let empty = {
                    let mut open = lock(&handle.open);
                    open.retain(|r| r.id != request);
                    open.is_empty()
                };
                if empty && inner.task(id).map(|t| t.status) == Some(TaskStatus::NeedsInput) {
                    inner.set_status(id, TaskStatus::Running);
                }
            }
            SessionEvent::Busy(true) => started = true,
            SessionEvent::Busy(false) if started => break,
            SessionEvent::Notice(message) => inner.log(id, LogKind::Notice { message }),
            _ => {}
        }
    }
    log.flush(inner, id);
    lock(&handle.open).clear();

    if handle.cancel.is_cancelled() {
        return Ok(TaskStatus::Stopped);
    }
    match stop.unwrap_or(StopReason::EndTurn) {
        StopReason::Error(e) => Err(e),
        StopReason::Cancelled => Err("The turn was cancelled.".into()),
        StopReason::EndTurn | StopReason::ToolUse | StopReason::MaxTokens | StopReason::Refusal => {
            let message = commit_message(&task.title, &task.prompt, id);
            let wt = task.worktree.clone();
            let commit = blocking(move || crate::git::commit_all(&wt, &message)).await?;
            if let Some(sha) = &commit {
                inner.log(id, LogKind::Commit { sha: sha.clone() });
            }
            let sha = commit.or_else(|| {
                crate::git::git(&task.worktree, &["rev-parse", "HEAD"])
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| *s != task.base_sha)
            });
            inner.update(id, |t| t.commit = sha);
            Ok(TaskStatus::Done)
        }
    }
}

fn session_cancelled(handle: &RunHandle) -> bool {
    // Once cancelled, stop polling the token (it stays ready) and wait for
    // the session to wind down.
    handle.cancel.is_cancelled()
}

fn commit_message(title: &str, prompt: &str, id: &str) -> String {
    let mut message = title.trim().to_string();
    if prompt.trim() != title.trim() {
        message.push_str("\n\n");
        message.push_str(prompt.trim());
    }
    message.push_str(&format!("\n\nFerrum background agent task {id}"));
    message
}

/// Whether a permission can be given without the user.
pub fn decide(request: &PermissionRequest, worktree: &Path, config: &RepoAgentsConfig) -> bool {
    match request.access {
        Access::Read | Access::Plan => true,
        Access::Write => {
            let paths = paths_in(&request.input);
            !paths.is_empty() && paths.iter().all(|p| inside(worktree, p))
        }
        Access::Execute => command_of(&request.input).is_some_and(|c| config.allows_command(&c)),
        Access::External => false,
    }
}

/// Path-like fields of a tool's input (ours: `path`; ACP agents:
/// `file_path`, `abs_path`, `paths`…).
fn paths_in(input: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if let Value::Object(map) = input {
        for (key, value) in map {
            if !(key.contains("path") || key == "file" || key == "files") {
                continue;
            }
            match value {
                Value::String(s) => out.push(s.clone()),
                Value::Array(items) => {
                    out.extend(items.iter().filter_map(|v| v.as_str().map(str::to_string)));
                }
                _ => {}
            }
        }
    }
    out
}

/// `path` (relative to the worktree, or absolute) stays inside it.
fn inside(worktree: &Path, path: &str) -> bool {
    let joined = worktree.join(path);
    let mut normal = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::ParentDir => {
                if !normal.pop() {
                    return false;
                }
            }
            Component::CurDir => {}
            other => normal.push(other),
        }
    }
    normal.starts_with(worktree)
}

/// The shell command a tool wants to run: a string, or an argv array.
fn command_of(input: &Value) -> Option<String> {
    match input.get("command")? {
        Value::String(s) => Some(s.clone()),
        Value::Array(items) => {
            let parts: Option<Vec<&str>> = items.iter().map(Value::as_str).collect();
            Some(parts?.join(" "))
        }
        _ => None,
    }
}

async fn setup_command(
    command: &str,
    cwd: &Path,
    config: &RepoAgentsConfig,
    path_env: Option<&str>,
    cancel: &CancellationToken,
) -> CommandOutput {
    let mut cmd = tokio::process::Command::new("sh");
    cmd.args(["-c", command])
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0")
        .envs(&config.env)
        .kill_on_drop(true);
    if let Some(path) = path_env {
        cmd.env("PATH", path);
    }
    let output = tokio::select! {
        o = cmd.output() => o,
        _ = cancel.cancelled() => {
            return CommandOutput {
                output: "stopped".into(),
                exit_code: None,
                timed_out: false,
            };
        }
    };
    match output {
        Ok(output) => {
            let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
            text.push_str(&String::from_utf8_lossy(&output.stderr));
            if text.len() > SETUP_OUTPUT_LIMIT {
                let mut start = text.len() - SETUP_OUTPUT_LIMIT;
                while !text.is_char_boundary(start) {
                    start += 1;
                }
                text = text[start..].to_string();
            }
            CommandOutput {
                output: text,
                exit_code: output.status.code(),
                timed_out: false,
            }
        }
        Err(e) => CommandOutput {
            output: format!("could not start: {e}"),
            exit_code: None,
            timed_out: false,
        },
    }
}

/// Runs the agent's commands with the repository's `[env]` exported.
struct EnvRunner {
    inner: Arc<dyn CommandRunner>,
    env: Vec<(String, String)>,
}

#[async_trait::async_trait]
impl CommandRunner for EnvRunner {
    async fn run(&self, command: &str, cwd: &Path, timeout: Duration) -> CommandOutput {
        let mut script = String::new();
        for (key, value) in &self.env {
            if key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                script.push_str(&format!(
                    "export {key}='{}'\n",
                    value.replace('\'', "'\\''")
                ));
            }
        }
        script.push_str(command);
        self.inner.run(&script, cwd, timeout).await
    }
}

/// Thread events into log lines, streamed text joined per block.
#[derive(Default)]
struct ThreadLog {
    text: String,
    thinking: String,
}

impl ThreadLog {
    fn push(&mut self, inner: &Inner, id: &str, event: ThreadEvent) {
        match &event {
            ThreadEvent::TextDelta(delta) => self.text.push_str(delta),
            ThreadEvent::ThinkingDelta(delta) => self.thinking.push_str(delta),
            ThreadEvent::Usage { .. } | ThreadEvent::ContextWindow(_) => {}
            _ => {
                self.flush(inner, id);
                inner.log(
                    id,
                    LogKind::Thread {
                        event: event.clone(),
                    },
                );
            }
        }
        inner.emit(TaskUpdate::Thread {
            id: id.to_string(),
            event: Box::new(event),
        });
    }

    fn flush(&mut self, inner: &Inner, id: &str) {
        if !self.thinking.is_empty() {
            let text = std::mem::take(&mut self.thinking);
            inner.log(id, LogKind::Thinking { text });
        }
        if !self.text.is_empty() {
            let text = std::mem::take(&mut self.text);
            inner.log(id, LogKind::Text { text });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn request(access: Access, input: Value) -> PermissionRequest {
        PermissionRequest {
            id: 1,
            tool_call_id: "c".into(),
            tool: "t".into(),
            title: "t".into(),
            input,
            access,
        }
    }

    #[test]
    fn the_broker_rules() {
        let wt = Path::new("/w/task");
        let config = RepoAgentsConfig {
            allow_commands: vec!["cargo test".into()],
            ..RepoAgentsConfig::default()
        };
        let yes = |access, input| decide(&request(access, input), wt, &config);
        assert!(yes(Access::Read, json!({})));
        assert!(yes(Access::Plan, json!({})));
        assert!(yes(Access::Write, json!({"path": "src/a.rs"})));
        assert!(yes(Access::Write, json!({"file_path": "/w/task/src/a.rs"})));
        assert!(yes(Access::Write, json!({"path": "src/../b.rs"})));
        assert!(!yes(Access::Write, json!({"path": "../other/a.rs"})));
        assert!(!yes(Access::Write, json!({"file_path": "/etc/passwd"})));
        assert!(!yes(Access::Write, json!({"path": "a", "paths": ["/x"]})));
        assert!(!yes(Access::Write, json!({"content": "no path"})));
        assert!(yes(Access::Execute, json!({"command": "cargo test -p x"})));
        assert!(yes(Access::Execute, json!({"command": ["cargo", "test"]})));
        assert!(!yes(Access::Execute, json!({"command": "rm -rf /"})));
        assert!(!yes(Access::Execute, json!({})));
        assert!(!yes(Access::External, json!({"command": "cargo test"})));
    }

    #[test]
    fn commit_messages() {
        assert_eq!(
            commit_message("Fix it", "Fix it", "abc"),
            "Fix it\n\nFerrum background agent task abc"
        );
        assert!(commit_message("T", "Do the thing", "abc").contains("\n\nDo the thing\n\n"));
    }
}
