//! The Agents page: background agents (`ferrumagent-background-ui`'s
//! dashboard), each working on a task in its own git worktree and branch.
//! The app's one scheduler starts the first time the page opens; tasks
//! launch into the current project; a notification about a task opens the
//! page on it.

use std::path::Path;
use std::sync::Arc;

use ferrum_ui::prelude::*;
use ferrumagent_background_ui::background::SchedulerConfig;
use ferrumagent_background_ui::background::scheduler::{DEFAULT_MAX_PARALLEL, SessionFactory};
use ferrumagent_background_ui::{AgentsDashboard, BackgroundAgents, DashboardEvent};

use crate::app::FerrumEngineer;
use crate::nav::Page;

/// The scheduler's folders under FerrumChat's home (the user's, or a test's
/// temp folder).
fn scheduler_config(agent_home: &Path) -> SchedulerConfig {
    let state_dir = agent_home.join("background");
    let sessions = ferrumagent_background_ui::background::paths::sessions_home(&state_dir);
    let (session, worktrees_dir): (SessionFactory, _) = if cfg!(test) {
        let session: SessionFactory = Arc::new(move |worktree: &Path| {
            ferrumagent_ui::core::session::SessionConfig::isolated(worktree, &sessions)
        });
        (session, agent_home.join("worktrees"))
    } else {
        (
            ferrumagent_background_ui::background::scheduler::default_session(sessions),
            ferrumagent_background_ui::background::paths::worktrees_home(),
        )
    };
    SchedulerConfig {
        state_dir,
        worktrees_dir,
        max_parallel: DEFAULT_MAX_PARALLEL,
        session,
    }
}

impl FerrumEngineer {
    /// The dashboard, created the first time the page opens.
    pub(crate) fn ensure_background_agents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.background_agents.is_some() {
            return;
        }
        let home = self.agent_home.clone();
        let model = match BackgroundAgents::shared(|| scheduler_config(&home), cx) {
            Ok(model) => model,
            Err(e) => {
                self.show_notice(Notice::error(format!("Background agents: {e}")), cx);
                return;
            }
        };
        let project = self.project.clone();
        let view = cx.new(|cx| AgentsDashboard::new(model, project, window, cx));
        let subscription = cx.subscribe_in(&view, window, |this, _, event, window, cx| {
            let DashboardEvent::Reveal = event;
            this.show_page(Page::Agents, window, cx);
        });
        self.background_agents_subscription = Some(subscription);
        self.background_agents = Some(view);
    }

    pub(crate) fn agents_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let page = div()
            .id("page-agents")
            .debug_selector(|| format!("page-{}", Page::Agents.title()))
            .size_full()
            .flex()
            .flex_col();
        let Some(view) = self.background_agents.clone() else {
            return page.into_any_element();
        };
        let project = self.project.clone();
        if view.read(cx).project() != project.as_deref() {
            view.update(cx, |view, cx| view.set_project(project, cx));
        }
        page.child(view).into_any_element()
    }
}
