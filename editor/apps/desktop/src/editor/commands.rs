//! `editor:*` commands, dispatched by name from key bindings, menus and
//! the command palette.

use ferrumeditor_core::editor::matching_bracket;
use gpui::{ClipboardItem, Context, Window};

use super::{EditorEvent, EditorView};
use crate::actions::RunCommand;

/// Clipboard metadata marking whole-line copies (pasted above the caret).
const LINE_MODE: &str = "ferrum-editor-line";

impl EditorView {
    pub(super) fn on_run_command(
        &mut self,
        action: &RunCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.run_command(&action.name, window, cx) {
            cx.propagate();
        }
    }

    fn page_rows(&self) -> isize {
        self.last_layout.as_ref().map_or(20, |l| {
            ((l.bounds.size.height / l.line_height).floor() as isize - 1).max(1)
        })
    }

    /// Runs an editor command; false if `name` is not one.
    pub fn run_command(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.blocks_command(name) {
            return true;
        }
        // Keys typed into the rename input must not edit the buffer.
        if self.rename_focused(window, cx) {
            if name == "editor:cancel" {
                self.cancel_rename(window, cx);
            }
            return true;
        }
        if self.inline_edit_command(name, window, cx) {
            return true;
        }
        if self.ghost_command(name, cx) {
            return true;
        }
        if name == "editor:rename-symbol" {
            self.start_rename(window, cx);
            return true;
        }
        if self.peek_command(name, cx) {
            return true;
        }
        if self.completion_command(name, cx) {
            return true;
        }
        if self.run_lsp_command(name, cx) {
            return true;
        }
        if self.fold_command(name, cx) {
            return true;
        }
        if self.assist_command(name, cx) {
            return true;
        }
        let linked = matches!(
            name,
            "editor:backspace"
                | "editor:delete"
                | "editor:delete-word-left"
                | "editor:delete-word-right"
                | "editor:cut"
                | "editor:paste"
        )
        .then(|| self.linked_before_edit())
        .flatten();
        if self.hunk_command(name, cx) {
            return true;
        }
        let version = self.state.buffer().version();
        let selections = self.state.selections().to_vec();
        let page = self.page_rows();
        let s = &mut self.state;
        let map = &self.display_map;
        match name {
            "editor:undo" => {
                s.undo();
            }
            "editor:redo" => {
                s.redo();
            }
            "editor:copy" => write_clipboard(s.copy(), cx),
            "editor:cut" => {
                let copied = s.cut();
                write_clipboard(copied, cx);
            }
            "editor:paste" => {
                if let Some(item) = cx.read_from_clipboard()
                    && let Some(text) = item.text()
                {
                    let line_mode = item.metadata().is_some_and(|m| m == LINE_MODE);
                    s.paste(&text, line_mode);
                }
            }
            "editor:select-all" => s.select_all(),
            "editor:select-line" => s.select_line(),
            "editor:newline" => s.newline(),
            "editor:newline-below" => s.newline_below(),
            "editor:newline-above" => s.newline_above(),
            "editor:backspace" => s.backspace(),
            "editor:delete" => s.delete(),
            "editor:delete-word-left" => s.delete_word_left(),
            "editor:delete-word-right" => s.delete_word_right(),
            "editor:delete-to-line-start" => s.delete_to_line_start(),
            "editor:delete-to-line-end" => s.delete_to_line_end(),
            "editor:delete-line" => s.delete_lines(),
            "editor:tab" => {
                let snippets = crate::settings::of(window, cx)
                    .snippets
                    .for_language(s.language);
                s.tab(&snippets);
            }
            "editor:shift-tab" => s.shift_tab(),
            "editor:indent" => s.indent_lines(),
            "editor:outdent" => s.outdent_lines(),
            "editor:toggle-comment" => s.toggle_comment(),
            "editor:duplicate-lines" => s.duplicate_lines(),
            "editor:move-line-up" => s.move_lines_up(),
            "editor:move-line-down" => s.move_lines_down(),
            "editor:join-lines" => s.join_lines(),
            "editor:upper-case" => s.upper_case(),
            "editor:lower-case" => s.lower_case(),
            "editor:select-next" => s.select_next_occurrence(),
            "editor:select-all-occurrences" => s.select_all_occurrences(),
            "editor:split-selection-into-lines" => s.split_selection_into_lines(),
            "editor:add-cursor-above" => s.add_cursor_above(map),
            "editor:add-cursor-below" => s.add_cursor_below(map),
            "editor:go-to-matching-bracket" => {
                if let Some((_, partner)) = matching_bracket(s.buffer(), s.primary().head) {
                    s.set_cursor(partner.start);
                }
            }
            "editor:cancel" => {
                if !s.escape() {
                    return false;
                }
            }
            "editor:show-character-palette" => window.show_character_palette(),
            "editor:move-left" => s.move_left(false),
            "editor:move-right" => s.move_right(false),
            "editor:move-up" => s.move_vertical(-1, false, map),
            "editor:move-down" => s.move_vertical(1, false, map),
            "editor:select-left" => s.move_left(true),
            "editor:select-right" => s.move_right(true),
            "editor:select-up" => s.move_vertical(-1, true, map),
            "editor:select-down" => s.move_vertical(1, true, map),
            "editor:move-to-previous-word" => s.move_word_left(false),
            "editor:move-to-next-word" => s.move_word_right(false),
            "editor:select-to-previous-word" => s.move_word_left(true),
            "editor:select-to-next-word" => s.move_word_right(true),
            "editor:move-to-line-start" => s.move_line_start(false),
            "editor:move-to-line-end" => s.move_line_end(false),
            "editor:select-to-line-start" => s.move_line_start(true),
            "editor:select-to-line-end" => s.move_line_end(true),
            "editor:move-to-top" => s.move_doc_start(false),
            "editor:move-to-bottom" => s.move_doc_end(false),
            "editor:select-to-top" => s.move_doc_start(true),
            "editor:select-to-bottom" => s.move_doc_end(true),
            "editor:page-up" => s.move_vertical(-page, false, map),
            "editor:page-down" => s.move_vertical(page, false, map),
            "editor:select-page-up" => s.move_vertical(-page, true, map),
            "editor:select-page-down" => s.move_vertical(page, true, map),
            "editor:toggle-soft-wrap" => self.soft_wrap = !self.soft_wrap,
            "editor:toggle-line-numbers" => self.show_line_numbers = !self.show_line_numbers,
            "editor:toggle-indent-guides" => self.show_indent_guides = !self.show_indent_guides,
            "editor:toggle-minimap" => self.show_minimap = !self.show_minimap,
            "editor:toggle-sticky-scroll" => self.show_sticky_scroll = !self.show_sticky_scroll,
            "editor:toggle-inlay-hints" => self.toggle_inlay_hints(cx),
            _ => return false,
        }
        self.marked_range = None;
        let edited = self.state.buffer().version() != version;
        if edited {
            self.after_edit(cx);
            self.mirror_linked_edit(linked, cx);
        }
        if self.state.selections() != selections.as_slice() {
            cx.emit(EditorEvent::SelectionsChanged);
        }
        if matches!(name, "editor:backspace" | "editor:delete-word-left") {
            self.refilter_completion(cx);
        }
        self.ghost_after_command(name, edited, cx);
        if name == "editor:newline" && self.state.buffer().version() != version {
            self.format_on_type("\n", cx);
        }
        self.request_autoscroll();
        cx.notify();
        true
    }

    /// Expand / shrink selection, Emmet on Tab and code lenses.
    fn assist_command(&mut self, name: &str, cx: &mut Context<Self>) -> bool {
        match name {
            "editor:expand-selection" => self.expand_selection(cx),
            "editor:shrink-selection" => self.shrink_selection(cx),
            "editor:tab" => return self.expand_emmet(cx),
            "editor:expand-emmet-abbreviation" => {
                if !self.expand_emmet(cx) {
                    cx.emit(EditorEvent::Notice(
                        "No Emmet abbreviation before the caret".into(),
                    ));
                }
            }
            "editor:refresh-code-lenses" => self.lens_links_status(true, cx),
            _ => return false,
        }
        true
    }

    /// Completion, hover, problems and go to definition.
    fn run_lsp_command(&mut self, name: &str, cx: &mut Context<Self>) -> bool {
        let head = self.state.primary().head;
        match name {
            "editor:show-completions" => self.trigger_completion(true, None, cx),
            "editor:go-to-definition" => self.go_to_definition(head, cx),
            "editor:show-hover" => self.show_hover_at(head, cx),
            "editor:find-references" => self.find_references(cx),
            "editor:show-code-actions" => self.show_code_actions(cx),
            "editor:format-document" => {
                self.format_document(true, cx);
            }
            "editor:format-selection" => self.format_selection(cx),
            "editor:show-signature-help" => self.request_signature_help(None, cx),
            _ if self.run_nav_command(name, cx) => {}
            "editor:go-to-next-problem" | "editor:go-to-previous-problem" => {
                if self.go_to_problem(name.ends_with("next-problem"), cx) {
                    cx.emit(EditorEvent::SelectionsChanged);
                }
            }
            "editor:cancel" if self.lsp.hover.is_some() || self.actions.signature.is_some() => {
                self.hide_hover(cx);
                self.hide_signature_help(cx);
            }
            _ => {
                self.hide_hover(cx);
                // Deleting inside the call keeps signature help; moving away closes it.
                if !matches!(name, "editor:backspace" | "editor:delete") {
                    self.hide_signature_help(cx);
                }
                return false;
            }
        }
        cx.notify();
        true
    }
}

fn write_clipboard(copied: ferrumeditor_core::editor::ClipboardText, cx: &mut Context<EditorView>) {
    let item = if copied.line_mode {
        ClipboardItem::new_string_with_metadata(copied.text, LINE_MODE.to_string())
    } else {
        ClipboardItem::new_string(copied.text)
    };
    cx.write_to_clipboard(item);
}
