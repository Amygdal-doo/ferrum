//! The command editor, as in Warp: while a pane's shell waits at a prompt
//! (shell integration), the bottom of the pane is a text field with the
//! folder above it, and the command is written there instead of in the
//! shell's own line: arrows, Shift+arrows, Option for words, the mouse,
//! ⌘A / ⌘C / ⌘X / ⌘V and undo work as in any editor. ⏎ hands the command to
//! the shell and runs it, ⇧⏎ adds a line, ↑ / ↓ walk the history (on the
//! first / last line). Tab lists completions (see `completion_menu`); when
//! none fit, Tab, like ⌃R (history search), hands the command over to the
//! shell's line until it runs or is cleared. The terminal shows its output
//! above the editor, without the shell's prompt.

use super::TermView;
use crate::line_edit;
use ferrum_ui::TextInput;
use ferrum_ui::components::{
    Color, Icon, IconName, IconSize, Label, LabelCommon, LabelSize, h_flex, v_flex,
};
use ferrum_ui::gpui::{
    AnyElement, App, Context, Entity, Focusable, IntoElement, KeyBinding, Keystroke, MouseButton,
    MouseDownEvent, Window, actions, div, prelude::*, px,
};
use ferrum_ui::theme::ActiveTheme;
use ferrumterm_protocol::{BlockId, Input};
use std::collections::{HashMap, HashSet};

/// Key context of the editor's field.
pub(crate) const INPUT_CONTEXT: &str = "FerrumTermInput";
/// Most rows the text takes before it scrolls.
const MAX_LINES: usize = 10;
/// Height besides the text, in terminal rows: the folder, the hints and
/// padding.
const CHROME_ROWS: f32 = 3.1;
const PLACEHOLDER: &str = "Type a command…";
const HINTS: &str = "⏎ run   ⇧⏎ new line   ⇥ complete   ↑ history   ⌃C clear   ⌘K ask";

actions!(
    ferrum_term_input,
    [
        RunCommand,
        NewLine,
        HistoryPrevious,
        HistoryNext,
        Complete,
        CompletePrevious,
        CloseCompletion,
        ClearInput,
        SendEof,
        ClearScreen,
        SearchHistory,
    ]
);

/// The editor's keys (they win over the text field's own).
#[must_use]
pub(crate) fn key_bindings() -> Vec<KeyBinding> {
    let context = Some("FerrumTermInput > FerrumTextInput");
    vec![
        KeyBinding::new("enter", RunCommand, context),
        KeyBinding::new("shift-enter", NewLine, context),
        KeyBinding::new("up", HistoryPrevious, context),
        KeyBinding::new("down", HistoryNext, context),
        KeyBinding::new("tab", Complete, context),
        KeyBinding::new("shift-tab", CompletePrevious, context),
        KeyBinding::new("escape", CloseCompletion, context),
        KeyBinding::new("ctrl-c", ClearInput, context),
        KeyBinding::new("ctrl-d", SendEof, context),
        KeyBinding::new("ctrl-l", ClearScreen, context),
        KeyBinding::new("ctrl-r", SearchHistory, context),
    ]
}

/// The panes' editors and where commands are typed.
#[derive(Default)]
pub(crate) struct InputEditors {
    pub(super) editors: HashMap<BlockId, Entity<TextInput>>,
    /// Panes whose shell waits at a prompt (from the frames).
    at_prompt: HashSet<BlockId>,
    /// Panes typing in the shell's own line (handed over by Tab / ⌃R), and
    /// whether text was seen there since (cleared, the editor returns).
    in_shell: HashMap<BlockId, bool>,
    pub(super) history: crate::history::History,
    /// The Tab completions, while listed (see `completion_menu`).
    pub(crate) completion: Option<super::completion_menu::OpenCompletion>,
    /// Typing narrows the completions.
    subscriptions: Vec<ferrum_ui::gpui::Subscription>,
    /// Terminal rows each shown editor takes (from the last render), for
    /// painting the rows above it.
    pub(crate) heights: HashMap<BlockId, u16>,
    /// The ⌘K prompt (words → a command), while open.
    pub(super) ask: Option<super::ask_command::AskCommand>,
}

impl InputEditors {
    /// The text in `block`'s editor.
    #[cfg(test)]
    pub(crate) fn editors_text(&self, block: BlockId, cx: &App) -> Option<String> {
        self.editors
            .get(&block)
            .map(|e| e.read(cx).text().to_owned())
    }
}

/// Keys that empty the shell's line: to its end, then kill to its start.
fn clear_line() -> [Input; 2] {
    [Input::Key("C-e".into()), Input::Key("C-u".into())]
}

/// The input typing `text` into the shell's line.
fn type_text(text: &str) -> Input {
    if text.contains('\n') {
        Input::Paste(text.to_owned())
    } else {
        Input::Text(text.to_owned())
    }
}

impl TermView {
    /// Whether `block`'s commands are typed in the editor now.
    pub(crate) fn input_active(&self, block: BlockId) -> bool {
        crate::settings::get().input_editor
            && self.input.at_prompt.contains(&block)
            && !self.input.in_shell.contains_key(&block)
    }

    /// Follows a pane's frames: at a prompt or not, and back from the
    /// shell's line once its command ran or its line was cleared.
    pub(super) fn input_frame(&mut self, block: BlockId) {
        let Some(frame) = self.app.frames.get(&block) else {
            return;
        };
        if frame.display_offset != 0 {
            return;
        }
        if line_edit::waiting_command(frame).is_some() {
            self.input.at_prompt.insert(block);
        } else {
            self.input.at_prompt.remove(&block);
            self.input.in_shell.remove(&block);
            return;
        }
        if let Some(seen) = self.input.in_shell.get_mut(&block) {
            match line_edit::typed_line(frame).map(|l| l.len()) {
                Some(0) if *seen => {
                    self.input.in_shell.remove(&block);
                }
                Some(n) if n > 0 => *seen = true,
                _ => {}
            }
        }
    }

    fn input_for(
        &mut self,
        block: BlockId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        if let Some(editor) = self.input.editors.get(&block) {
            return editor.clone();
        }
        let editor = cx.new(|cx| {
            TextInput::new(window, cx)
                .monospace()
                .borderless()
                .multiline(1)
                .soft_wrap(true)
                .placeholder(PLACEHOLDER)
        });
        let subscription = cx.subscribe(&editor, move |view, _, event, cx| {
            if matches!(event, ferrum_ui::TextInputEvent::Changed) {
                view.refresh_completion(block, cx);
            }
        });
        self.input.subscriptions.push(subscription);
        self.input.editors.insert(block, editor.clone());
        editor
    }

    /// The editor of the focused pane, when it is shown.
    fn focused_input(&self) -> Option<(BlockId, Entity<TextInput>)> {
        let block = self
            .app
            .focused()
            .filter(|b| self.input.heights.contains_key(b))?;
        Some((block, self.input.editors.get(&block)?.clone()))
    }

    /// Whether one of the editors has the keyboard.
    pub(crate) fn input_focused(&self, window: &Window, cx: &App) -> bool {
        self.input
            .editors
            .values()
            .any(|e| e.read(cx).focus_handle(cx).is_focused(window))
    }

    /// The editors over the panes at a prompt (and their heights for
    /// painting); moves the keyboard to the focused pane's one.
    pub(crate) fn render_input_editors(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = Vec::new();
        let mut heights = HashMap::new();
        if let Some(metrics) = self.metrics {
            let cell_height = f32::from(metrics.cell_height);
            let (origin_x, origin_y) = self.canvas_origin;
            for (block, x, y, w, h) in self.app.panes.clone() {
                if !self.input_active(block) {
                    continue;
                }
                let editor = self.input_for(block, window, cx);
                let (lines, line_height) = {
                    let e = editor.read(cx);
                    (
                        e.painted_rows().clamp(1, MAX_LINES),
                        e.line_height().map_or(cell_height, f32::from),
                    )
                };
                let mut chrome = if crate::settings::get().input_hints {
                    CHROME_ROWS
                } else {
                    CHROME_ROWS - 1.
                };
                if self.asking(block) {
                    chrome += super::ask_command::ASK_ROWS;
                }
                let rows = ((lines as f32 * line_height) / cell_height + chrome).ceil();
                let pane_rows = (h / cell_height).round();
                if pane_rows < rows + 1. {
                    continue;
                }
                heights.insert(block, rows as u16);
                let top = y - origin_y + cell_height * (pane_rows - rows);
                let card =
                    self.input_card(block, editor, x - origin_x, top, w, cell_height * rows, cx);
                out.push(card);
            }
        }
        self.input.heights = heights;
        self.sync_input_focus(window, cx);
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn input_card(
        &self,
        block: BlockId,
        editor: Entity<TextInput>,
        left: f32,
        top: f32,
        width: f32,
        height: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let background = crate::theme::Palette::current(cx).background;
        let cwd = self.pane_folder(block);
        v_flex()
            .id(("term-input", block.0))
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(width))
            .h(px(height))
            .occlude()
            .overflow_hidden()
            .bg(background)
            .border_t_1()
            .border_color(colors.border)
            .px(px(super::PADDING + 2.))
            .pt_2()
            .gap_0p5()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, event: &MouseDownEvent, _, _| {
                    view.app
                        .click(f32::from(event.position.x), f32::from(event.position.y));
                }),
            )
            // ⌘K: a command from words (see `ask_command`).
            .on_key_down(cx.listener(move |view, event, window, cx| {
                view.ask_key(block, event, window, cx);
            }))
            .child(
                h_flex().child(
                    h_flex()
                        .id(("term-input-folder", block.0))
                        .gap_1()
                        .px_1()
                        .rounded_sm()
                        .cursor_pointer()
                        .bg(colors.element_background)
                        .hover(|chip| chip.bg(colors.element_hover))
                        .tooltip(ferrum_ui::components::Tooltip::text("Copy the path"))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |view, _, _, cx| {
                            let path = view.pane_folder(block);
                            cx.write_to_clipboard(ferrum_ui::gpui::ClipboardItem::new_string(
                                path.clone(),
                            ));
                            view.app.notify_brief(format!("Copied\n{path}"));
                            cx.notify();
                        }))
                        .child(
                            Icon::new(IconName::Folder)
                                .size(IconSize::XSmall)
                                .color(Color::Muted),
                        )
                        .child(Label::new(cwd).size(LabelSize::XSmall).color(Color::Muted)),
                ),
            )
            .children(self.ask_row(block, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .key_context(INPUT_CONTEXT)
                    .on_action(cx.listener(move |view, _: &RunCommand, _, cx| {
                        if view.completion_open(block) {
                            view.accept_completion(None, cx);
                        } else {
                            view.run_input(block, cx);
                        }
                    }))
                    .on_action(cx.listener(move |view, _: &NewLine, window, cx| {
                        view.with_input(block, cx, |e, cx| e.insert("\n", window, cx));
                    }))
                    .on_action(cx.listener(move |view, _: &HistoryPrevious, _, cx| {
                        if view.completion_open(block) {
                            view.move_completion(false, cx);
                        } else {
                            view.input_history(block, true, cx);
                        }
                    }))
                    .on_action(cx.listener(move |view, _: &HistoryNext, _, cx| {
                        if view.completion_open(block) {
                            view.move_completion(true, cx);
                        } else {
                            view.input_history(block, false, cx);
                        }
                    }))
                    .on_action(cx.listener(move |view, _: &Complete, window, cx| {
                        view.tab_complete(block, window, cx);
                    }))
                    .on_action(cx.listener(move |view, _: &CompletePrevious, _, cx| {
                        if view.completion_open(block) {
                            view.move_completion(false, cx);
                        } else {
                            cx.propagate();
                        }
                    }))
                    .on_action(cx.listener(move |view, _: &CloseCompletion, _, cx| {
                        if view.completion_open(block) {
                            view.close_completion(cx);
                        } else {
                            cx.propagate();
                        }
                    }))
                    .on_action(cx.listener(move |view, _: &SearchHistory, window, cx| {
                        view.hand_to_shell(block, "C-r", window, cx);
                    }))
                    .on_action(cx.listener(move |view, _: &ClearInput, _, cx| {
                        if view.input_text(block, cx).is_empty() {
                            view.send_keys(block, vec![Input::Key("C-c".into())]);
                        } else {
                            view.with_input(block, cx, |e, cx| e.set_text("", cx));
                            view.input.history.reset();
                        }
                    }))
                    .on_action(cx.listener(move |view, _: &SendEof, _, cx| {
                        if view.input_text(block, cx).is_empty() {
                            view.send_keys(block, vec![Input::Key("C-d".into())]);
                        } else {
                            cx.propagate();
                        }
                    }))
                    .on_action(cx.listener(move |view, _: &ClearScreen, _, _| {
                        view.send_keys(block, vec![Input::Key("C-l".into())]);
                    }))
                    .child(editor),
            )
            .when(crate::settings::get().input_hints, |card| {
                card.child(
                    Label::new(HINTS)
                        .size(LabelSize::XSmall)
                        .color(Color::Muted)
                        .truncate(),
                )
            })
            .into_any_element()
    }

    /// The directory `block`'s shell is in: as read from its process
    /// after a `cd` (see `crate::project`), else the one it started in
    /// (empty when unknown).
    pub(crate) fn pane_cwd(&self, block: BlockId) -> String {
        if let Some(dir) = self.project.as_ref().and_then(|p| p.live_dir(block)) {
            return dir.display().to_string();
        }
        self.app
            .window()
            .and_then(|w| w.blocks.iter().find(|b| b.id == block))
            .and_then(|b| b.cwd.clone())
            .unwrap_or_default()
    }

    /// The pane's folder as `pwd` prints it (the home folder when unknown).
    pub(super) fn pane_folder(&self, block: BlockId) -> String {
        let cwd = self.pane_cwd(block);
        if cwd.is_empty() {
            std::env::var("HOME").unwrap_or_else(|_| "~".to_owned())
        } else {
            cwd
        }
    }

    pub(super) fn input_text(&self, block: BlockId, cx: &Context<Self>) -> String {
        self.input
            .editors
            .get(&block)
            .map(|e| e.read(cx).text().to_owned())
            .unwrap_or_default()
    }

    pub(super) fn with_input(
        &self,
        block: BlockId,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut TextInput, &mut Context<TextInput>),
    ) {
        if let Some(editor) = self.input.editors.get(&block) {
            editor.update(cx, f);
        }
    }

    /// ⏎: the shell's line gets the command and runs it; the editor empties.
    pub(super) fn run_input(&mut self, block: BlockId, cx: &mut Context<Self>) {
        let text = self.input_text(block, cx);
        let mut input = Vec::new();
        if !text.trim().is_empty() {
            input.extend(clear_line());
            input.push(type_text(&text));
            self.input.history.push(&text);
        }
        input.push(Input::Key("Enter".into()));
        self.send_keys(block, input);
        self.with_input(block, cx, |e, cx| e.set_text("", cx));
        self.input.history.reset();
        self.input.completion = None;
        cx.notify();
    }

    /// ↑ / ↓ on the first / last line: the history; elsewhere the caret
    /// moves between lines.
    pub(super) fn input_history(&mut self, block: BlockId, back: bool, cx: &mut Context<Self>) {
        let Some(editor) = self.input.editors.get(&block).cloned() else {
            return;
        };
        let (text, cursor) = {
            let e = editor.read(cx);
            (e.text().to_owned(), e.cursor())
        };
        let other_line = if back {
            text[..cursor].contains('\n')
        } else {
            text[cursor..].contains('\n')
        };
        if other_line {
            cx.propagate();
            return;
        }
        let entry = if back {
            self.input.history.previous(&text)
        } else {
            self.input.history.next()
        };
        match entry {
            Some(entry) => editor.update(cx, |e, cx| e.set_text(entry, cx)),
            None if !back => cx.propagate(),
            None => {}
        }
    }

    /// Tab / ⌃R: the command goes to the shell's own line, then `key`;
    /// the pane types there until the command runs or the line is cleared.
    pub(super) fn hand_to_shell(
        &mut self,
        block: BlockId,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.input_text(block, cx);
        let mut input = clear_line().to_vec();
        if !text.is_empty() {
            input.push(type_text(&text));
        }
        input.push(Input::Key(key.into()));
        self.send_keys(block, input);
        self.with_input(block, cx, |e, cx| e.set_text("", cx));
        self.input.history.reset();
        self.input.in_shell.insert(block, false);
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// The focused pane's editor gets the keyboard when the terminal had
    /// it (and nothing is selected there, so ⌘C still copies); a hidden
    /// editor gives it back to the terminal.
    fn sync_input_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.focused_input().map(|(_, e)| e);
        let focused = self
            .input
            .editors
            .values()
            .find(|e| e.read(cx).focus_handle(cx).is_focused(window))
            .cloned();
        let term_focused = self.focus_handle.is_focused(window);
        match (target, focused) {
            (Some(target), Some(focused)) if target == focused => {}
            (Some(target), focused)
                if focused.is_some() || (term_focused && self.selection.is_none()) =>
            {
                cx.defer_in(window, move |_, window, cx| {
                    let handle = target.focus_handle(cx);
                    window.focus(&handle, cx);
                });
            }
            (None, Some(_)) => {
                let handle = self.focus_handle.clone();
                cx.defer_in(window, move |_, window, cx| window.focus(&handle, cx));
            }
            _ => {}
        }
    }

    /// A key pressed while the terminal has the keyboard but the focused
    /// pane is at its editor: the editor takes the keyboard. `Some(true)`:
    /// the key is used up; `Some(false)`: its text still arrives (through
    /// the input handler, see [`Self::insert_into_input`]).
    pub(super) fn redirect_to_input(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        if keystroke.modifiers.platform {
            return None;
        }
        let (_, editor) = self.focused_input()?;
        self.clear_selection();
        let handle = editor.focus_handle(cx);
        window.focus(&handle, cx);
        let text = keystroke.key_char.is_some()
            && !keystroke.modifiers.control
            && !keystroke.modifiers.alt;
        Some(!text)
    }

    /// Text typed while the terminal had the keyboard goes to the editor
    /// when the focused pane is at a prompt.
    pub(super) fn insert_into_input(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((_, editor)) = self.focused_input() else {
            return false;
        };
        editor.update(cx, |e, cx| e.insert(text, window, cx));
        let handle = editor.focus_handle(cx);
        window.focus(&handle, cx);
        true
    }

    /// ⌘V while the terminal has the keyboard: into the editor when the
    /// focused pane is at a prompt.
    pub(crate) fn paste_into_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return false;
        };
        self.insert_into_input(&text, window, cx)
    }
}
