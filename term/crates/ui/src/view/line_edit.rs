//! Editing the typed command like a text field (see `crate::line_edit`):
//! Shift+arrows select, typing / Backspace / Delete replace the selection,
//! ⌘X cuts it, ⌘A selects the whole command, and a mouse selection inside
//! the command can be typed over too.

use super::TermView;
use crate::line_edit::{self, LineSelection, TypedLine};
use ferrum_ui::gpui::{ClipboardItem, Context, Keystroke};
use ferrumterm_protocol::{BlockId, Input, Request};

impl TermView {
    /// The focused pane and the command typed there, when its shell waits
    /// for one.
    pub(super) fn typed_line(&self) -> Option<(BlockId, TypedLine)> {
        let block = self.app.focused()?;
        Some((block, line_edit::typed_line(self.app.frames.get(&block)?)?))
    }

    /// The selection in the focused pane's command, if any.
    fn focused_line_selection(&self) -> Option<LineSelection> {
        self.line_sel
            .filter(|s| Some(s.block) == self.app.focused() && !s.range().is_empty())
    }

    /// Handles `keystroke` as an edit of the typed command; `false` leaves
    /// it to the terminal.
    pub(super) fn edit_line(&mut self, keystroke: &Keystroke) -> bool {
        let m = &keystroke.modifiers;
        let key = keystroke.key.as_str();
        if m.shift
            && !m.control
            && let Some(motion) = line_edit::motion(key, m.alt, m.platform)
        {
            let Some((block, line)) = self.typed_line() else {
                return false;
            };
            let (anchor, head) = self
                .line_sel
                .filter(|s| s.block == block)
                .map_or((line.cursor, line.cursor), |s| (s.anchor, s.head));
            let to = line.target(head, motion);
            self.send_keys(block, line_edit::moves(head, to));
            self.select_line(block, &line, anchor, to);
            // Even with nothing typed: the shell would print `D` / `C`.
            return true;
        }
        let Some(sel) = self.focused_line_selection() else {
            return false;
        };
        let plain = !m.shift && !m.control && !m.alt && !m.platform;
        match key {
            "left" | "right" if plain => {
                let range = sel.range();
                let to = if key == "left" {
                    range.start
                } else {
                    range.end
                };
                self.send_keys(sel.block, line_edit::moves(sel.head, to));
                self.clear_selection();
            }
            "backspace" | "delete" if plain => self.delete_line_selection(),
            "escape" if plain => self.clear_selection(),
            _ => return false,
        }
        true
    }

    /// Selects characters `anchor..head` of `block`'s command (the shell's
    /// cursor is at `head`).
    fn select_line(&mut self, block: BlockId, line: &TypedLine, anchor: usize, head: usize) {
        self.clear_selection();
        self.line_sel = Some(LineSelection {
            block,
            anchor,
            head,
        });
        let range = anchor.min(head)..anchor.max(head);
        if !range.is_empty() {
            self.selection = Some(line.selection(block, range.clone()));
            self.selection_text = Some(line.text(range));
        }
    }

    /// Deletes the selected part of the typed command (before typing or
    /// pasting over it).
    pub(super) fn delete_line_selection(&mut self) {
        if let Some(sel) = self.focused_line_selection() {
            self.send_keys(sel.block, line_edit::delete(sel.head, sel.range()));
        }
        self.clear_selection();
    }

    /// A mouse selection inside the typed command becomes a command
    /// selection: the cursor moves to its end, and typing replaces it.
    pub(super) fn adopt_mouse_selection(&mut self) {
        let Some(s) = self.selection.clone().filter(|s| !s.is_empty()) else {
            return;
        };
        let Some(line) = self
            .app
            .frames
            .get(&s.block)
            .and_then(line_edit::typed_line)
        else {
            return;
        };
        let cell = |c: crate::selection::Cell| Some((u16::try_from(c.row).ok()?, c.col));
        let Some((anchor, head)) = cell(s.anchor)
            .zip(cell(s.head))
            .and_then(|(a, h)| line.chars_in_cells(a, h))
        else {
            return;
        };
        self.send_keys(s.block, line_edit::moves(line.cursor, head));
        self.line_sel = Some(LineSelection {
            block: s.block,
            anchor,
            head,
        });
    }

    /// ⌘A at a prompt: selects the whole typed command. `false` when the
    /// focused pane has none.
    pub(crate) fn select_all_line(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((block, line)) = self.typed_line().filter(|(_, l)| l.len() > 0) else {
            return false;
        };
        let head = self
            .line_sel
            .filter(|s| s.block == block)
            .map_or(line.cursor, |s| s.head);
        self.send_keys(block, line_edit::moves(head, line.len()));
        self.select_line(block, &line, 0, line.len());
        cx.notify();
        true
    }

    /// ⌘X: copies the selected part of the typed command and deletes it.
    /// `false` when nothing in the command is selected.
    pub(crate) fn cut_line(&mut self, cx: &mut Context<Self>) -> bool {
        if self.focused_line_selection().is_none() {
            return false;
        }
        if let Some(text) = &self.selection_text {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        }
        self.delete_line_selection();
        cx.notify();
        true
    }

    pub(super) fn send_keys(&self, block: BlockId, input: Vec<Input>) {
        if !input.is_empty() {
            self.app.send(Request::Input {
                target: Some(block.to_string()),
                input,
            });
        }
    }
}
