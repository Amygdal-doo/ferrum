//! Workbench views: the Problems pane (⇧⌘M; the status bar's counts toggle
//! it) and the Keyboard Shortcuts editor (⌘K ⌘S) over the window.

use ferrum_ui::prelude::*;
use ferrumeditor_core::tool_layout::ToolKind;

use super::Workspace;
use crate::keymap_page::{KeymapPage, KeymapPageEvent};
use crate::problems_panel::ProblemsPanelEvent;

impl Workspace {
    pub(super) fn on_problems_event(
        &mut self,
        _: &Entity<crate::problems_panel::ProblemsPanel>,
        event: &ProblemsPanelEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ProblemsPanelEvent::Open {
            path,
            position,
            encoding,
        } = event;
        let payload = super::lsp::location_payload(path, *position, *encoding);
        self.open_location_payload(&payload, window, cx);
    }

    /// The Problems pane follows the project folder (for relative paths).
    pub(super) fn sync_problems_root(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        if self.problems.read(cx).root() != root.as_deref() {
            self.problems
                .update(cx, |panel, cx| panel.set_root(root, cx));
        }
    }

    #[cfg(test)]
    pub fn problems_panel(&self) -> &Entity<crate::problems_panel::ProblemsPanel> {
        &self.problems
    }

    /// ⇧⌘M and the status bar's counts.
    pub(super) fn toggle_problems(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_problems_root(cx);
        self.toggle_tool_focus(ToolKind::Problems, window, cx);
    }

    #[cfg(test)]
    pub fn keymap_page(&self) -> Option<&Entity<KeymapPage>> {
        self.keymap_page.as_ref()
    }

    pub(super) fn open_keymap_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(page) = &self.keymap_page {
            page.update(cx, |p, cx| p.focus(window, cx));
            return;
        }
        let page = cx.new(|cx| KeymapPage::new(window, cx));
        let sub = cx.subscribe_in(&page, window, |this, _, event, window, cx| match event {
            KeymapPageEvent::Changed => this.reload_settings(cx),
            KeymapPageEvent::Close => this.close_keymap_page(window, cx),
        });
        self.keymap_subscription = Some(sub);
        page.update(cx, |p, cx| p.focus(window, cx));
        self.keymap_page = Some(page);
        cx.notify();
    }

    pub(super) fn close_keymap_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keymap_page = None;
        self.keymap_subscription = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    /// The Keyboard Shortcuts editor as a large card over the window.
    pub(super) fn render_keymap_page(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let page = self.keymap_page.clone()?;
        let colors = cx.theme().colors().clone();
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .items_center()
                .bg(gpui::black().opacity(0.3))
                .occlude()
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.close_keymap_page(window, cx)),
                )
                .child(
                    div()
                        .w(relative(0.9))
                        .max_w(px(1000.))
                        .h(relative(0.85))
                        .rounded_lg()
                        .border_1()
                        .border_color(colors.border)
                        .bg(colors.elevated_surface_background)
                        .shadow_lg()
                        .overflow_hidden()
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(page),
                )
                .into_any_element(),
        )
    }
}
