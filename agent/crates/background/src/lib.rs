//! Background agents: FerrumChat agents that work unattended, each in its
//! own git worktree on its own branch, while the user keeps working in
//! their checkout.
//!
//! - [`model`]: tasks, their status and outcome, log lines and updates.
//! - [`store`]: `tasks.json` and per-task logs (see [`paths`]).
//! - [`config`]: a repository's `.ferrum/agents.toml` (setup commands,
//!   environment, concurrency, branch prefix, command allowlist).
//! - [`git`]: worktrees, commits and diffs through the `git` command, with
//!   a per-repository lock around writes.
//! - [`scheduler`]: the queue with its concurrency limit, stop / resume /
//!   retry, and [`scheduler::Scheduler::subscribe`] for a UI.
//! - [`runner`]: one run of a task (setup, chat session, unattended
//!   permission answers, commit).
//! - [`finish`]: Apply (merge / squash / cherry-pick), Create PR and
//!   Discard, each only on the user's action.

pub mod config;
pub mod finish;
pub mod git;
pub mod model;
pub mod paths;
pub mod runner;
pub mod scheduler;
pub mod store;

pub use config::RepoAgentsConfig;
pub use finish::{ApplyMode, FinishError};
pub use model::{BackgroundTask, LogEntry, LogKind, Outcome, TaskStatus, TaskUpdate};
pub use scheduler::{LaunchRequest, Scheduler, SchedulerConfig};
pub use store::TaskStore;
