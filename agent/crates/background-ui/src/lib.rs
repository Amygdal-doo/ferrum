//! The background agents dashboard: FerrumChat agents working unattended
//! in their own git worktrees (`ferrumagent-background`), as a GPUI view a
//! host shows as a pane or page.
//!
//! ```ignore
//! let model = BackgroundAgents::shared(SchedulerConfig::load, cx)?;
//! let dashboard = cx.new(|cx| AgentsDashboard::new(model, Some(project), window, cx));
//! cx.subscribe(&dashboard, |_, _, event, cx| match event {
//!     DashboardEvent::Reveal => { /* show the pane: a notification was clicked */ }
//! });
//! ```
//!
//! - [`model`]: [`BackgroundAgents`], the view model over a
//!   [`ferrumagent_background::Scheduler`] (one per app), its actions and
//!   notifications (`ferrum_ui::notify`, FerrumChat's Settings ›
//!   Notifications events).
//! - [`dashboard`]: the task list by status, then a task's page
//!   (`detail.rs`) with its live log, permission prompts and review tab,
//!   and the launch dialog (`launch.rs`).
//! - [`diff`]: the branch diff in files and hunks for the read-only review.

pub mod dashboard;
mod detail;
pub mod diff;
pub mod format;
mod launch;
pub mod model;
mod review;

#[cfg(test)]
mod tests;

pub use dashboard::{AgentsDashboard, DashboardEvent, Tab};
pub use ferrumagent_background as background;
pub use model::{AgentsEvent, BackgroundAgents, REMOTE};
