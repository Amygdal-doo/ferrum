//! The connection's state: the status bar item ("SSH: box" / "Container:
//! api", green when connected, amber while reconnecting, red when lost)
//! with its menu, and the banner shown while the connection is down.
//! A lost connection is noticed by a once-a-second look at the host;
//! editors turn read-only and reconnecting is tried again and again, ever
//! later ([`BACKOFF`]), until it works or the user steps in.

use std::sync::Arc;
use std::time::Duration;

use ferrum_ui::components::{
    Button, ButtonCommon, ButtonStyle, Clickable, ContextMenu, PopoverMenu,
};
use ferrum_ui::prelude::*;
use ferrumeditor_core::host::LocalHost;
use ferrumeditor_core::session::RemoteTarget;

use super::super::{Pane, PaneNode, Workspace};

/// How often the connection is looked at.
const WATCH: Duration = Duration::from_secs(1);

/// Waits before each automatic reconnect; after the last one it stays
/// down until Reconnect is clicked.
const BACKOFF: [u64; 6] = [1, 2, 4, 8, 16, 30];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConnState {
    Connected,
    /// Reconnecting (try `attempt`, counting from 1).
    Reconnecting {
        attempt: usize,
    },
    /// Down; no more automatic tries.
    Disconnected,
}

impl Workspace {
    /// Starts looking at the connection once a second.
    pub(super) fn watch_connection(&mut self, cx: &mut Context<Self>) {
        let task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(WATCH).await;
                if this
                    .update(cx, |this, cx| this.check_connection(cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        if let Some(session) = self.remote.session.as_mut() {
            session.watch = Some(task);
        }
    }

    fn check_connection(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.remote.session.as_ref() else {
            return;
        };
        if session.state == ConnState::Connected && !session.host.is_connected() {
            let label = session.target.label();
            self.remote_log(format!("The connection to {label} was lost"));
            self.set_editors_offline(true, cx);
            self.schedule_reconnect(0, cx);
        }
    }

    fn set_editors_offline(&mut self, offline: bool, cx: &mut Context<Self>) {
        for editor in self.all_editors() {
            editor.update(cx, |e, cx| e.set_offline(offline, cx));
        }
    }

    /// Tries again after the `attempt`-th wait, or gives up.
    fn schedule_reconnect(&mut self, attempt: usize, cx: &mut Context<Self>) {
        let Some(session) = self.remote.session.as_mut() else {
            return;
        };
        let Some(wait) = BACKOFF.get(attempt) else {
            session.state = ConnState::Disconnected;
            session.retry = None;
            cx.notify();
            return;
        };
        session.state = ConnState::Reconnecting {
            attempt: attempt + 1,
        };
        let wait = Duration::from_secs(*wait);
        session.retry = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| this.reconnect(Some(attempt), cx))
                .ok();
        }));
        cx.notify();
    }

    /// Reconnects now: automatic try `attempt`, or the user's (`None`).
    pub(crate) fn reconnect(&mut self, attempt: Option<usize>, cx: &mut Context<Self>) {
        let Some(session) = self.remote.session.as_mut() else {
            self.info("This window has no remote connection", cx);
            return;
        };
        let host = session.host.clone();
        let label = session.target.label();
        session.state = ConnState::Reconnecting {
            attempt: attempt.map_or(1, |a| a + 1),
        };
        let job = cx
            .background_executor()
            .spawn(async move { host.reconnect() });
        session.retry = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |this, cx| this.reconnected(&label, attempt, result, cx))
                .ok();
        }));
        cx.notify();
    }

    fn reconnected(
        &mut self,
        label: &str,
        attempt: Option<usize>,
        result: std::io::Result<()>,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.remote.session.as_mut() else {
            return;
        };
        session.retry = None;
        // Watches the server refused are retried on the next reconnect;
        // the connection itself is up.
        if result.is_ok() || session.host.is_connected() {
            session.state = ConnState::Connected;
            self.set_editors_offline(false, cx);
            self.remote_log(format!("Reconnected to {label}"));
            self.info(format!("Reconnected to {label}"), cx);
            if let Some(tree) = self.tree.clone() {
                tree.update(cx, |tree, cx| tree.refresh(cx));
            }
            self.file_list = None;
            return;
        }
        let error = result.err().map(|e| e.to_string()).unwrap_or_default();
        self.remote_log(format!("Could not reconnect to {label}: {error}"));
        match attempt {
            Some(attempt) => self.schedule_reconnect(attempt + 1, cx),
            None => {
                if let Some(session) = self.remote.session.as_mut() {
                    session.state = ConnState::Disconnected;
                }
                self.error(format!("Could not reconnect to {label}: {error}"), cx);
            }
        }
    }

    /// "Close Remote Connection": the window goes back to this machine,
    /// empty. Refused while files have unsaved changes.
    pub(crate) fn close_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.remote.session.is_none() {
            self.info("This window has no remote connection", cx);
            return;
        }
        if self.all_editors().iter().any(|e| e.read(cx).is_dirty()) {
            self.error("Save or close the files with unsaved changes first", cx);
            return;
        }
        let Some(session) = self.remote.session.take() else {
            return;
        };
        session.host.disconnect();
        let id = self.next_pane_id;
        self.next_pane_id += 1;
        self.panes = vec![Pane::new(id)];
        self.layout = PaneNode::Leaf(id);
        self.active_pane = 0;
        self.tools.term = None;
        self.root = None;
        self.roots.clear();
        self.workspace_file = None;
        self.set_host(Arc::new(LocalHost), window, cx);
        self.sync_lsp_projects(cx);
        let label = session.target.label();
        self.remote_log(format!("Closed the connection to {label}"));
        self.info(format!("Closed the connection to {label}"), cx);
        self.focus_active(window, cx);
    }

    /// The status bar item and its menu.
    pub(in crate::workspace) fn render_remote_status(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let session = self.remote.session.as_ref()?;
        let (color, tip) = match session.state {
            ConnState::Connected => (Color::Success, "Connected"),
            ConnState::Reconnecting { .. } => (Color::Warning, "Reconnecting…"),
            ConnState::Disconnected => (Color::Error, "Disconnected"),
        };
        let icon = match session.target {
            RemoteTarget::Ssh { .. } => IconName::Server,
            RemoteTarget::Container { .. } => IconName::Container,
        };
        let trigger = Button::new("status-remote", session.target.label())
            .start_icon(Icon::new(icon).size(IconSize::XSmall).color(color))
            .color(color)
            .label_size(LabelSize::Small)
            .tooltip(Tooltip::text(tip));
        let weak = cx.weak_entity();
        let forwards = self.forward_labels();
        let menu = PopoverMenu::new("remote-menu")
            .anchor(gpui::Anchor::BottomLeft)
            .trigger(trigger)
            .menu(move |window, cx| {
                let weak = weak.clone();
                let forwards = forwards.clone();
                Some(ContextMenu::build(window, cx, move |menu, _, _| {
                    remote_menu(menu, weak.clone(), &forwards)
                }))
            });
        Some(
            div()
                .debug_selector(|| "status-remote".into())
                .child(menu)
                .into_any_element(),
        )
    }

    /// "Connection lost — Reconnect" over the editors while it is down.
    pub(in crate::workspace) fn render_remote_banner(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let session = self.remote.session.as_ref()?;
        let detail = match session.state {
            ConnState::Connected => return None,
            ConnState::Reconnecting { attempt } => {
                format!("Reconnecting (try {attempt})… Files are read-only until then.")
            }
            ConnState::Disconnected => "Files are read-only until it is back.".to_string(),
        };
        let colors = cx.theme().colors();
        Some(
            h_flex()
                .id("remote-banner")
                .debug_selector(|| "remote-banner".into())
                .flex_none()
                .px_3()
                .py_1p5()
                .gap_2()
                .rounded_md()
                .mb(ferrum_ui::PANE_GAP)
                .bg(colors.surface_background)
                .border_1()
                .border_color(colors.border)
                .child(Icon::new(IconName::Warning).color(Color::Error))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            Label::new(format!("Connection lost — {}", session.target.label()))
                                .size(LabelSize::Small),
                        )
                        .child(
                            Label::new(detail)
                                .size(LabelSize::XSmall)
                                .color(Color::Muted),
                        ),
                )
                .child(
                    Button::new("remote-reconnect", "Reconnect")
                        .style(ButtonStyle::Filled)
                        .on_click(cx.listener(|this, _, _, cx| this.reconnect(None, cx))),
                )
                .into_any_element(),
        )
    }
}

/// Reconnect, Close Remote Connection, Show Log, and the forwarded ports
/// (picking one stops it).
fn remote_menu(menu: ContextMenu, weak: WeakEntity<Workspace>, forwards: &[String]) -> ContextMenu {
    let run = |name: &'static str| {
        let weak = weak.clone();
        move |window: &mut Window, cx: &mut App| {
            weak.update(cx, |w, cx| w.run_command(name, window, cx))
                .ok();
        }
    };
    let mut menu = menu
        .entry("Reconnect", None, run("remote:reconnect"))
        .entry(
            "Close Remote Connection",
            None,
            run("remote:close-connection"),
        )
        .separator()
        .entry("Forward a Port…", None, run("remote:forward-port"));
    for (index, label) in forwards.iter().enumerate() {
        let weak = weak.clone();
        menu = menu.entry(format!("Stop Forwarding {label}"), None, move |_, cx| {
            weak.update(cx, |w, cx| w.stop_forward(index, cx)).ok();
        });
    }
    menu.separator()
        .entry("Show Log", None, run("remote:show-log"))
}

#[cfg(test)]
impl Workspace {
    /// The status item's label and the connection's state.
    pub fn remote_status(&self) -> Option<(String, ConnState)> {
        let session = self.remote.session.as_ref()?;
        Some((session.target.label(), session.state))
    }
}
