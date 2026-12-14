//! The data of background agents: a [`BackgroundTask`] (what to do, where
//! it runs, how far it got), its [`TaskStatus`] and [`Outcome`], the log
//! lines kept per task ([`LogEntry`]) and the [`TaskUpdate`]s a UI
//! subscribes to.

use std::path::PathBuf;

use chrono::{DateTime, Utc};
use ferrumagent_core::permissions::PermissionRequest;
use ferrumagent_core::provider::Usage;
use ferrumagent_core::thread::ThreadEvent;
use serde::{Deserialize, Serialize};

/// Where a task is, in the order a dashboard groups them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    /// Waiting on a permission the repository's allowlist does not cover.
    NeedsInput,
    /// Waiting for a free slot.
    Queued,
    /// Creating the worktree and running the setup commands.
    SettingUp,
    Running,
    /// The app quit while the task ran: resume or retry it.
    Interrupted,
    /// The user stopped it.
    Stopped,
    /// The agent finished; its work is committed on the task's branch.
    Done,
    Failed,
    /// Merged or cherry-picked into the base branch, or opened as a PR.
    Applied,
    /// Its worktree and branch were deleted.
    Discarded,
}

impl TaskStatus {
    /// Dashboard section order.
    pub const ORDER: [Self; 10] = [
        Self::NeedsInput,
        Self::Running,
        Self::SettingUp,
        Self::Queued,
        Self::Done,
        Self::Failed,
        Self::Interrupted,
        Self::Stopped,
        Self::Applied,
        Self::Discarded,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::NeedsInput => "Needs input",
            Self::Queued => "Queued",
            Self::SettingUp => "Setting up",
            Self::Running => "Running",
            Self::Interrupted => "Interrupted",
            Self::Stopped => "Stopped",
            Self::Done => "Done",
            Self::Failed => "Failed",
            Self::Applied => "Applied",
            Self::Discarded => "Discarded",
        }
    }

    /// Holding a slot: setting up, running or waiting on the user.
    pub fn is_active(self) -> bool {
        matches!(self, Self::SettingUp | Self::Running | Self::NeedsInput)
    }

    /// Can be continued in the same worktree and thread.
    pub fn can_resume(self) -> bool {
        matches!(self, Self::Interrupted | Self::Stopped | Self::Failed)
    }

    /// Can start over from the base commit.
    pub fn can_retry(self) -> bool {
        matches!(
            self,
            Self::Interrupted | Self::Stopped | Self::Failed | Self::Done
        )
    }

    /// Its branch can be merged, picked or pushed.
    pub fn can_finish(self) -> bool {
        matches!(self, Self::Done | Self::Applied)
    }
}

/// How a task's work left its branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// `git merge --no-ff`.
    Merged,
    /// `git merge --squash` and one commit.
    Squashed,
    CherryPicked,
    PrOpened,
}

impl Outcome {
    pub fn label(self) -> &'static str {
        match self {
            Self::Merged => "Merged",
            Self::Squashed => "Squashed",
            Self::CherryPicked => "Cherry-picked",
            Self::PrOpened => "Pull request opened",
        }
    }
}

/// One unattended agent run in its own worktree and branch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackgroundTask {
    pub id: String,
    pub title: String,
    pub prompt: String,
    /// `provider/model` or `acp:<agent id>`; `None`: the default agent.
    #[serde(default)]
    pub agent: Option<String>,
    /// The repository's top folder.
    pub repo: PathBuf,
    /// The branch checked out at launch (`HEAD` when detached): where
    /// Apply merges and PRs point.
    pub base_ref: String,
    pub base_sha: String,
    /// `ferrum/agent/<slug>-<short id>`.
    pub branch: String,
    pub worktree: PathBuf,
    /// The chat thread (set once the session opened).
    #[serde(default)]
    pub thread_id: Option<String>,
    pub status: TaskStatus,
    #[serde(default)]
    pub usage: Usage,
    /// In US dollars, when the model's price is known.
    #[serde(default)]
    pub cost: Option<f64>,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
    #[serde(default)]
    pub started: Option<DateTime<Utc>>,
    #[serde(default)]
    pub finished: Option<DateTime<Utc>>,
    #[serde(default)]
    pub outcome: Option<Outcome>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub pr_url: Option<String>,
    /// The commit made when the agent finished.
    #[serde(default)]
    pub commit: Option<String>,
    /// What the agent waits for (NeedsInput), in one line.
    #[serde(default)]
    pub question: Option<String>,
    /// Runs started (1 for the first; retries and resumes add one).
    #[serde(default)]
    pub attempts: u32,
}

impl BackgroundTask {
    /// The first 8 characters of the id.
    pub fn short_id(&self) -> &str {
        self.id.get(..8).unwrap_or(&self.id)
    }

    pub(crate) fn set_status(&mut self, status: TaskStatus) {
        let now = Utc::now();
        self.status = status;
        self.updated = now;
        match status {
            TaskStatus::SettingUp if self.started.is_none() => self.started = Some(now),
            TaskStatus::Done | TaskStatus::Failed | TaskStatus::Stopped => {
                self.finished = Some(now);
            }
            TaskStatus::Queued | TaskStatus::SettingUp => self.finished = None,
            _ => {}
        }
        if status != TaskStatus::NeedsInput {
            self.question = None;
        }
        if matches!(status, TaskStatus::Queued | TaskStatus::SettingUp) {
            self.error = None;
        }
    }
}

/// A new id (a v4 UUID without dashes).
pub fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// A branch-safe slug of `title`: lowercase ASCII letters, digits and
/// single dashes, at most 40 characters (`task` when nothing is left).
pub fn slug(title: &str) -> String {
    let mut out = String::new();
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
        if out.len() >= 40 {
            break;
        }
    }
    let out = out.trim_end_matches('-').to_string();
    if out.is_empty() { "task".into() } else { out }
}

/// `<prefix>/<slug>-<short id>`.
pub fn branch_name(prefix: &str, title: &str, id: &str) -> String {
    let prefix = prefix.trim_matches('/');
    let short = id.get(..8).unwrap_or(id);
    format!("{prefix}/{}-{short}", slug(title))
}

/// One line of a task's log (`logs/<id>.jsonl`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogEntry {
    pub at: DateTime<Utc>,
    #[serde(flatten)]
    pub kind: LogKind,
}

impl LogEntry {
    pub fn now(kind: LogKind) -> Self {
        Self {
            at: Utc::now(),
            kind,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LogKind {
    Status {
        status: TaskStatus,
    },
    /// A setup command from `.ferrum/agents.toml`.
    Setup {
        command: String,
        exit_code: Option<i32>,
        output: String,
    },
    /// The agent's text, streamed deltas joined.
    Text {
        text: String,
    },
    Thinking {
        text: String,
    },
    /// Any other thread event (tool calls, plans, usage, errors…).
    Thread {
        event: ThreadEvent,
    },
    /// A permission the agent asked for, and whether it was let through.
    Permission {
        request: PermissionRequest,
        allowed: Option<bool>,
    },
    Commit {
        sha: String,
    },
    Notice {
        message: String,
    },
    Error {
        message: String,
    },
}

/// What a subscriber hears.
#[derive(Debug, Clone, PartialEq)]
pub enum TaskUpdate {
    /// A task was added or changed: the whole new state.
    Task(Box<BackgroundTask>),
    Removed(String),
    /// A line added to the task's log.
    Log {
        id: String,
        entry: Box<LogEntry>,
    },
    /// A streamed thread event (text deltas included), for a live view.
    Thread {
        id: String,
        event: Box<ThreadEvent>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_and_branches() {
        assert_eq!(slug("Fix the Login bug!"), "fix-the-login-bug");
        assert_eq!(slug("  ** "), "task");
        assert_eq!(slug("ünïcode — only"), "n-code-only");
        assert!(slug(&"word ".repeat(30)).len() <= 40);
        assert_eq!(
            branch_name("ferrum/agent/", "Add tests", "0123456789abcdef"),
            "ferrum/agent/add-tests-01234567"
        );
    }

    #[test]
    fn statuses() {
        assert!(TaskStatus::NeedsInput.is_active());
        assert!(!TaskStatus::Queued.is_active());
        assert!(TaskStatus::Interrupted.can_resume());
        assert!(!TaskStatus::Done.can_resume());
        assert!(TaskStatus::Done.can_finish());
        assert_eq!(TaskStatus::ORDER.len(), 10);
        assert_eq!(
            serde_json::to_string(&TaskStatus::NeedsInput).expect("json"),
            "\"needs_input\""
        );
    }

    #[test]
    fn log_entries_round_trip() {
        let entry = LogEntry::now(LogKind::Setup {
            command: "pnpm i".into(),
            exit_code: Some(0),
            output: "ok".into(),
        });
        let line = serde_json::to_string(&entry).expect("json");
        assert!(line.contains("\"kind\":\"setup\""), "{line}");
        let back: LogEntry = serde_json::from_str(&line).expect("parse");
        assert_eq!(back, entry);
    }
}
