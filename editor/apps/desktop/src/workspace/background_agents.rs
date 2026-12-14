//! Background agents in the workspace: the Background Agents pane
//! (`ferrumagent-background-ui`'s dashboard), `agents:background-new` and
//! `agents:background-dashboard`, and keeping new tasks on the editor's
//! project. The app's one scheduler starts the first time the pane opens;
//! a notification about a task opens the pane on it.

use ferrum_ui::prelude::*;
use ferrumagent_background_ui::background::SchedulerConfig;
use ferrumagent_background_ui::{AgentsDashboard, BackgroundAgents, DashboardEvent};
use ferrumeditor_core::tool_layout::ToolKind;

use super::Workspace;
use crate::registry::CommandRegistry;

pub(super) fn register(r: &mut CommandRegistry) {
    r.register("agents:background-dashboard", |w, window, cx| {
        w.toggle_tool_focus(ToolKind::Agents, window, cx)
    });
    r.register("agents:background-new", |w, window, cx| {
        if !w.tool_open(ToolKind::Agents) {
            w.open_tool(ToolKind::Agents, window, cx);
        }
        if let Some(dashboard) = w.background_agents.clone() {
            dashboard.update(cx, |d, cx| d.open_launch(window, cx));
        }
    });
}

/// The user's background agents; tests keep theirs in a temp folder.
#[cfg(not(test))]
fn scheduler_config() -> SchedulerConfig {
    SchedulerConfig::load()
}

#[cfg(test)]
fn scheduler_config() -> SchedulerConfig {
    let dir = std::env::temp_dir().join(format!(
        "ferrumeditor-test-background-{}",
        std::process::id()
    ));
    let home = dir.join("agent");
    SchedulerConfig {
        state_dir: dir.join("state"),
        worktrees_dir: dir.join("worktrees"),
        max_parallel: 1,
        session: std::sync::Arc::new(move |worktree: &std::path::Path| {
            ferrumagent_ui::core::session::SessionConfig::isolated(worktree, &home)
        }),
    }
}

impl Workspace {
    /// The pane is opening: its view exists and launches into the project.
    pub(super) fn show_background_agents(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.background_agents.is_none() {
            let model = match BackgroundAgents::shared(scheduler_config, cx) {
                Ok(model) => model,
                Err(e) => {
                    self.error(format!("Background agents: {e}"), cx);
                    return false;
                }
            };
            let root = self.root.clone();
            let view = cx.new(|cx| AgentsDashboard::new(model, root, window, cx));
            let subscription = cx.subscribe_in(&view, window, |this, _, event, window, cx| {
                let DashboardEvent::Reveal = event;
                if !this.tool_open(ToolKind::Agents) {
                    this.open_tool(ToolKind::Agents, window, cx);
                }
            });
            self._subscriptions.push(subscription);
            self.background_agents = Some(view);
        }
        self.sync_background_agents_project(cx);
        true
    }

    /// The editor opened another folder: new tasks launch there.
    pub(super) fn sync_background_agents_project(&mut self, cx: &mut Context<Self>) {
        if let Some(view) = self.background_agents.clone() {
            let root = self.root.clone();
            view.update(cx, |view, cx| view.set_project(root, cx));
        }
    }
}

#[cfg(test)]
impl Workspace {
    pub fn background_agents(&self) -> Option<&Entity<AgentsDashboard>> {
        self.background_agents.as_ref()
    }
}
