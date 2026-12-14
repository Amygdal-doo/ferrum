//! Zen mode (⌘K Z): only the text. The tool panes and the tree close (and
//! come back on the way out), the tab bar, status bar and minimap hide,
//! the line numbers too (`zen_hide_line_numbers`), and the text sits in a
//! centred column (`zen_center_layout`). Escape twice, or ⌘K Z again,
//! leaves it.

use std::time::{Duration, Instant};

use ferrum_ui::prelude::*;
use ferrumeditor_core::tool_layout::ToolKind;
use gpui::KeystrokeEvent;

use super::Workspace;
use crate::settings::Settings;

/// Escape twice within this time leaves Zen mode.
const DOUBLE_ESCAPE: Duration = Duration::from_millis(600);
/// Width of the centred column.
pub(super) const ZEN_COLUMN: f32 = 920.;

/// Two Escapes in a row, close together.
#[derive(Debug, Default)]
pub(super) struct DoubleEscape {
    last: Option<Instant>,
}

impl DoubleEscape {
    /// An Escape at `now`; true when it is the second.
    pub fn escape(&mut self, now: Instant) -> bool {
        match self.last.take() {
            Some(last) if now.saturating_duration_since(last) <= DOUBLE_ESCAPE => true,
            _ => {
                self.last = Some(now);
                false
            }
        }
    }

    /// Any other key breaks the pair.
    pub fn other_key(&mut self) {
        self.last = None;
    }
}

/// What Zen mode hid, to bring back.
pub(super) struct Zen {
    tools: Vec<ToolKind>,
    tree_visible: bool,
    escapes: DoubleEscape,
}

impl Workspace {
    #[cfg(test)]
    pub fn zen_mode(&self) -> bool {
        self.zen.is_some()
    }

    pub(super) fn toggle_zen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.zen.is_some() {
            self.exit_zen(window, cx);
        } else {
            self.enter_zen(window, cx);
        }
    }

    fn enter_zen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tools = self.tools.layout.open_tools();
        for kind in &tools {
            self.tools.layout.set_open(*kind, false);
        }
        self.zen = Some(Zen {
            tools,
            tree_visible: self.tree_visible,
            escapes: DoubleEscape::default(),
        });
        self.tree_visible = false;
        self.project_find_visible = false;
        self.sync_zen_editors(cx);
        self.focus_active(window, cx);
        cx.notify();
    }

    pub(super) fn exit_zen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(zen) = self.zen.take() else {
            return;
        };
        self.tree_visible = zen.tree_visible;
        for kind in zen.tools {
            self.show_tool(kind, window, cx);
        }
        self.sync_zen_editors(cx);
        cx.notify();
    }

    /// Escape twice leaves Zen mode (whoever handled the Escapes).
    pub(super) fn on_keystroke_for_zen(
        &mut self,
        event: &KeystrokeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(zen) = self.zen.as_mut() else {
            return;
        };
        let keystroke = &event.keystroke;
        let m = keystroke.modifiers;
        let plain = !(m.control || m.alt || m.shift || m.platform || m.function);
        if keystroke.key == "escape" && plain {
            if zen.escapes.escape(Instant::now()) {
                self.exit_zen(window, cx);
            }
        } else if !matches!(
            keystroke.key.as_str(),
            "shift" | "control" | "alt" | "platform" | "function"
        ) {
            zen.escapes.other_key();
        }
    }

    /// Editors hide the minimap (and line numbers, per the setting) in Zen
    /// mode.
    pub(super) fn sync_zen_editors(&mut self, cx: &mut Context<Self>) {
        let zen = self
            .zen
            .is_some()
            .then(|| cx.global::<Settings>().config.zen_hide_line_numbers);
        for editor in self.all_editors() {
            if editor.read(cx).zen != zen {
                editor.update(cx, |e, cx| {
                    e.zen = zen;
                    cx.notify();
                });
            }
        }
    }

    /// The editor area in Zen mode: centred in a column when the setting
    /// says so.
    pub(super) fn zen_center(&self, content: AnyElement, cx: &App) -> AnyElement {
        if !cx.global::<Settings>().config.zen_center_layout {
            return content;
        }
        h_flex()
            .size_full()
            .justify_center()
            .child(div().h_full().w_full().max_w(px(ZEN_COLUMN)).child(content))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_escapes_close_together_count() {
        let start = Instant::now();
        let mut escapes = DoubleEscape::default();
        assert!(!escapes.escape(start));
        assert!(escapes.escape(start + Duration::from_millis(200)));
        // A pair is used up; the next Escape starts again.
        assert!(!escapes.escape(start + Duration::from_millis(300)));
        // Too slow.
        assert!(!escapes.escape(start + Duration::from_secs(2)));
        // Another key in between.
        escapes.other_key();
        assert!(!escapes.escape(start + Duration::from_millis(2100)));
    }
}
