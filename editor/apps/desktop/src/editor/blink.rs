//! Caret blinking (`cursor_blink`): the caret blinks while the editor has
//! focus in the front window, stays on while typing or moving (each edit or
//! move restarts the wait), and stops, shown, when the window goes to the
//! background or the editor loses focus.

use std::time::Duration;

use gpui::Context;

use super::EditorView;
use crate::settings::Settings;

/// How long the caret stays on (and off) per blink, and the pause after a
/// keystroke before it starts blinking again.
pub const BLINK_INTERVAL: Duration = Duration::from_millis(500);

#[derive(Default)]
pub(super) struct Blink {
    visible: bool,
    /// Bumped by every restart, so an older timer loop stops.
    epoch: usize,
    task: Option<gpui::Task<()>>,
    pub(super) focused: bool,
    pub(super) window_active: bool,
}

impl Blink {
    pub(super) fn new(window_active: bool) -> Self {
        Self {
            visible: true,
            window_active,
            ..Self::default()
        }
    }
}

impl EditorView {
    /// Whether the caret is drawn in this blink phase.
    pub fn cursor_visible(&self) -> bool {
        self.blink.visible
    }

    /// Shows the caret and starts blinking again after a pause: after
    /// typing, moving, focusing or a settings change.
    pub(crate) fn pause_blink(&mut self, cx: &mut Context<Self>) {
        self.blink.visible = true;
        self.blink.epoch += 1;
        self.blink.task = None;
        let enabled = cx
            .global::<Settings>()
            .config_for(self.path.as_deref())
            .cursor_blink;
        if !enabled || !self.blink.focused || !self.blink.window_active {
            cx.notify();
            return;
        }
        let epoch = self.blink.epoch;
        self.blink.task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BLINK_INTERVAL).await;
                let running = this
                    .update(cx, |this, cx| {
                        if this.blink.epoch != epoch {
                            return false;
                        }
                        this.blink.visible = !this.blink.visible;
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !running {
                    break;
                }
            }
        }));
        cx.notify();
    }

    /// Stops blinking with the caret shown (window in the background,
    /// focus elsewhere).
    pub(super) fn stop_blink(&mut self, cx: &mut Context<Self>) {
        self.blink.visible = true;
        self.blink.epoch += 1;
        self.blink.task = None;
        cx.notify();
    }

    pub(super) fn blink_window_activation(&mut self, active: bool, cx: &mut Context<Self>) {
        self.blink.window_active = active;
        if active {
            self.pause_blink(cx);
        } else {
            self.stop_blink(cx);
        }
    }

    pub(super) fn blink_focus(&mut self, focused: bool, cx: &mut Context<Self>) {
        self.blink.focused = focused;
        if focused {
            self.pause_blink(cx);
        } else {
            self.stop_blink(cx);
        }
    }
}
