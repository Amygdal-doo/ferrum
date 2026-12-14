//! Editing a breakpoint (right-click in the gutter's breakpoint lane, the
//! Debug pane's pencil, or "Debug: Edit Breakpoint"): a condition, a hit
//! count and a log message (a logpoint logs instead of stopping). Saving
//! with every field empty leaves a plain breakpoint.

use std::path::{Path, PathBuf};

use ferrum_ui::components::{Button, ButtonCommon, ButtonStyle, Clickable};
use ferrum_ui::prelude::*;
use ferrum_ui::{Modal, TextInput, TextInputEvent};
use ferrumeditor_core::dap::BreakpointOptions;

use super::{Dialog, Workspace};

pub struct BreakpointEditor {
    pub path: PathBuf,
    /// 1-based.
    pub line: usize,
    /// Whether the line had a breakpoint (Remove is offered).
    existed: bool,
    pub condition: Entity<TextInput>,
    pub hit_condition: Entity<TextInput>,
    pub log_message: Entity<TextInput>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    /// Opens the breakpoint editor for 1-based `line` of `path`.
    pub(super) fn edit_breakpoint(
        &mut self,
        path: &Path,
        line: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.debugger.read(cx).breakpoints.get(path, line).cloned();
        let existed = current.is_some();
        let current = current.unwrap_or_default();
        let mut input = |text: Option<String>, hint: &'static str, cx: &mut Context<Self>| {
            cx.new(|cx| {
                TextInput::new(window, cx)
                    .placeholder(hint)
                    .monospace()
                    .with_text(text.unwrap_or_default())
            })
        };
        let condition = input(current.condition, "Condition, e.g. i > 10", cx);
        let hit_condition = input(current.hit_condition, "Hit count, e.g. 5 or >= 5", cx);
        let log_message = input(
            current.log_message,
            "Log message, e.g. i is {i} (logs instead of stopping)",
            cx,
        );
        let mut subscriptions = Vec::new();
        for field in [&condition, &hit_condition, &log_message] {
            subscriptions.push(cx.subscribe_in(
                field,
                window,
                |this: &mut Self, _, event, window, cx| {
                    if *event == TextInputEvent::Submit {
                        this.save_breakpoint_edit(window, cx);
                    }
                },
            ));
        }
        condition.update(cx, |i, cx| i.focus(window, cx));
        self.dialog = Some(Dialog::Breakpoint(Box::new(BreakpointEditor {
            path: path.to_path_buf(),
            line,
            existed,
            condition,
            hit_condition,
            log_message,
            _subscriptions: subscriptions,
        })));
        cx.notify();
    }

    /// The editor's 0-based `row` (right-click in the gutter).
    pub(super) fn edit_breakpoint_in(
        &mut self,
        editor: &Entity<crate::editor::EditorView>,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match editor.read(cx).path.clone() {
            Some(path) => self.edit_breakpoint(&path, row + 1, window, cx),
            None => self.info("Save the file to set breakpoints in it", cx),
        }
    }

    pub(super) fn save_breakpoint_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dialog::Breakpoint(editor)) = &self.dialog else {
            return;
        };
        let options = BreakpointOptions::new(
            editor.condition.read(cx).text(),
            editor.hit_condition.read(cx).text(),
            editor.log_message.read(cx).text(),
        );
        let (path, line) = (editor.path.clone(), editor.line);
        self.debugger
            .update(cx, |d, cx| d.set_breakpoint(&path, line, Some(options), cx));
        self.finish_breakpoint_edit(window, cx);
    }

    fn remove_edited_breakpoint(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dialog::Breakpoint(editor)) = &self.dialog else {
            return;
        };
        let (path, line) = (editor.path.clone(), editor.line);
        self.debugger
            .update(cx, |d, cx| d.set_breakpoint(&path, line, None, cx));
        self.finish_breakpoint_edit(window, cx);
    }

    fn finish_breakpoint_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dialog = None;
        self.sync_debug_marks(cx);
        self.focus_active(window, cx);
        cx.notify();
    }

    pub(super) fn render_breakpoint_editor(
        &self,
        editor: &BreakpointEditor,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = editor
            .path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let field = |label: &'static str, input: &Entity<TextInput>| {
            v_flex()
                .gap_1()
                .child(Label::new(label).size(LabelSize::Small).color(Color::Muted))
                .child(input.clone())
        };
        let close = cx.listener(|this, _, window, cx| {
            this.dialog = None;
            this.focus_active(window, cx);
            cx.notify();
        });
        Modal::new(format!("Breakpoint — {name}:{}", editor.line))
            .width(px(520.))
            .on_dismiss(close)
            .child(
                v_flex()
                    .gap_2()
                    .on_action(
                        cx.listener(|this, _: &ferrum_ui::menu::Cancel, window, cx| {
                            this.dialog = None;
                            this.focus_active(window, cx);
                            cx.notify();
                        }),
                    )
                    .child(field("Stop when (condition)", &editor.condition))
                    .child(field("Stop on hit count", &editor.hit_condition))
                    .child(field("Log message (logpoint)", &editor.log_message)),
            )
            .when(editor.existed, |modal| {
                modal.footer(Button::new("breakpoint-remove", "Remove").on_click(
                    cx.listener(|this, _, window, cx| this.remove_edited_breakpoint(window, cx)),
                ))
            })
            .footer(
                Button::new("breakpoint-save", "Save")
                    .style(ButtonStyle::Filled)
                    .on_click(
                        cx.listener(|this, _, window, cx| this.save_breakpoint_edit(window, cx)),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
impl Workspace {
    /// The open breakpoint editor's condition, hit count and log message.
    pub fn breakpoint_editor_inputs(&self) -> Option<[Entity<TextInput>; 3]> {
        match &self.dialog {
            Some(Dialog::Breakpoint(e)) => Some([
                e.condition.clone(),
                e.hit_condition.clone(),
                e.log_message.clone(),
            ]),
            _ => None,
        }
    }

    pub fn save_breakpoint_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_breakpoint_edit(window, cx);
    }
}
