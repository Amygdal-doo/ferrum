//! The command editor's Tab completions (see `crate::completion`), as in
//! Warp: a list over the caret, Tab / ↓ go down (from the last back to the
//! first), ⇧Tab / ↑ up, ⏎ takes the chosen one, Esc closes it; typing
//! narrows it. With a single
//! fit Tab completes at once. When nothing fits, Tab hands the command to
//! the shell's own completion as before.

use super::TermView;
use crate::completion::{self, Completion, Kind};
use ferrum_ui::components::{
    Color, Icon, IconName, IconSize, Label, LabelCommon, LabelSize, StyledTypography, h_flex,
    v_flex,
};
use ferrum_ui::gpui::{
    AnyElement, Context, FontWeight, MouseButton, SharedString, Window, div, prelude::*, px,
};
use ferrum_ui::theme::ActiveTheme;
use ferrumterm_protocol::BlockId;

/// Rows shown at once.
const ROWS: usize = 8;
const ROW_HEIGHT: f32 = 26.;
const WIDTH: f32 = 380.;

/// An open list.
pub(crate) struct OpenCompletion {
    block: BlockId,
    completion: Completion,
    selected: usize,
}

impl TermView {
    /// The text before the caret in `block`'s editor.
    fn text_before_caret(&self, block: BlockId, cx: &Context<Self>) -> Option<String> {
        let editor = self.input.editors.get(&block)?.read(cx);
        Some(editor.text()[..editor.cursor()].to_owned())
    }

    fn completions_for(&self, block: BlockId, cx: &Context<Self>) -> Option<Completion> {
        let before = self.text_before_caret(block, cx)?;
        let cwd = self.pane_cwd(block);
        let cwd = if cwd.is_empty() {
            std::env::var("HOME").unwrap_or_default()
        } else {
            cwd
        };
        completion::complete(&before, std::path::Path::new(&cwd))
    }

    /// Tab: the next completion while the list is open; else opens it (or
    /// completes a single fit; or asks the shell).
    pub(super) fn tab_complete(
        &mut self,
        block: BlockId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.completion_open(block) {
            self.move_completion(true, cx);
            return;
        }
        match self.completions_for(block, cx) {
            Some(c) if c.items.len() == 1 => {
                self.input.completion = Some(OpenCompletion {
                    block,
                    completion: c,
                    selected: 0,
                });
                self.accept_completion(None, cx);
            }
            Some(completion) => {
                self.input.completion = Some(OpenCompletion {
                    block,
                    completion,
                    selected: 0,
                });
                cx.notify();
            }
            None => self.hand_to_shell(block, "Tab", window, cx),
        }
    }

    pub(super) fn completion_open(&self, block: BlockId) -> bool {
        self.input
            .completion
            .as_ref()
            .is_some_and(|c| c.block == block)
    }

    /// ↑ / ↓ in the open list (wrapping).
    pub(super) fn move_completion(&mut self, down: bool, cx: &mut Context<Self>) {
        if let Some(open) = &mut self.input.completion {
            let n = open.completion.items.len();
            open.selected = if down {
                (open.selected + 1) % n
            } else {
                (open.selected + n - 1) % n
            };
            cx.notify();
        }
    }

    pub(super) fn close_completion(&mut self, cx: &mut Context<Self>) {
        if self.input.completion.take().is_some() {
            cx.notify();
        }
    }

    /// Puts the chosen completion (or item `index`) in place of the word.
    pub(super) fn accept_completion(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        let Some(open) = self.input.completion.take() else {
            return;
        };
        let Some(item) = open
            .completion
            .items
            .get(index.unwrap_or(open.selected))
            .cloned()
        else {
            return;
        };
        let start = open.completion.start;
        self.with_input(open.block, cx, |editor, cx| {
            let cursor = editor.cursor();
            let text = editor.text();
            if start > cursor || !text.is_char_boundary(start) {
                return;
            }
            let mut replacement = item.replacement.clone();
            // A command or a file is followed by its arguments.
            if item.kind != Kind::Directory && !text[cursor..].starts_with(' ') {
                replacement.push(' ');
            }
            let new = format!("{}{replacement}{}", &text[..start], &text[cursor..]);
            let caret = start + replacement.len();
            editor.set_text(new, cx);
            editor.select_range(caret..caret, cx);
        });
        cx.notify();
    }

    /// Typing narrows the open list (it closes when nothing fits).
    pub(super) fn refresh_completion(&mut self, block: BlockId, cx: &mut Context<Self>) {
        if !self.completion_open(block) {
            return;
        }
        let chosen = self
            .input
            .completion
            .as_ref()
            .and_then(|o| o.completion.items.get(o.selected))
            .map(|i| i.name.clone());
        self.input.completion = self.completions_for(block, cx).map(|completion| {
            let selected = chosen
                .and_then(|name| completion.items.iter().position(|i| i.name == name))
                .unwrap_or(0);
            OpenCompletion {
                block,
                completion,
                selected,
            }
        });
        cx.notify();
    }

    /// The open list, over the caret.
    pub(crate) fn render_completion(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.input.completion.as_ref()?;
        let caret = self
            .input
            .editors
            .get(&open.block)?
            .read(cx)
            .caret_bounds()?;
        let colors = cx.theme().colors().clone();
        let (origin_x, origin_y) = self.canvas_origin;
        let items = &open.completion.items;
        let first = open.selected.saturating_sub(ROWS - 1);
        let shown = items.len().min(ROWS);
        let height = ROW_HEIGHT * shown as f32 + 8.;
        let left = f32::from(caret.origin.x) - origin_x - 28.;
        let top = (f32::from(caret.origin.y) - origin_y - height - 6.).max(0.);
        let mut list = v_flex()
            .id("completion-list")
            .w(px(WIDTH))
            .p_1()
            .rounded_md()
            .border_1()
            .border_color(colors.border)
            .bg(colors.elevated_surface_background)
            .shadow_lg();
        for (index, item) in items.iter().enumerate().skip(first).take(ROWS) {
            let selected = index == open.selected;
            list = list.child(
                h_flex()
                    .id(SharedString::from(format!("completion-{index}")))
                    .h(px(ROW_HEIGHT))
                    .px_2()
                    .gap_2()
                    .rounded_sm()
                    .cursor_pointer()
                    .when(selected, |row| row.bg(colors.element_selected))
                    .hover(|row| row.bg(colors.element_hover))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.accept_completion(Some(index), cx);
                    }))
                    .child(
                        Icon::new(match item.kind {
                            Kind::Directory => IconName::Folder,
                            Kind::File => IconName::File,
                            Kind::Command => IconName::Terminal,
                        })
                        .size(IconSize::Small)
                        .color(if selected {
                            Color::Default
                        } else {
                            Color::Muted
                        }),
                    )
                    .child(
                        div()
                            .font_buffer(cx)
                            .text_size(px(13.))
                            .text_color(colors.text)
                            .truncate()
                            .child(item.name.clone()),
                    )
                    .child(
                        Label::new(item.kind.label())
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    ),
            );
        }
        let chosen = items.get(open.selected)?;
        let detail = v_flex()
            .w(px(240.))
            .p_2()
            .gap_0p5()
            .rounded_md()
            .border_1()
            .border_color(colors.border)
            .bg(colors.elevated_surface_background)
            .child(
                div()
                    .font_buffer(cx)
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(colors.text)
                    .truncate()
                    .child(chosen.name.clone()),
            )
            .child(
                Label::new(format!(
                    "{}   ⇥ ↑↓ choose  ⏎ take  esc close",
                    chosen.kind.label()
                ))
                .size(LabelSize::XSmall)
                .color(Color::Muted),
            );
        Some(
            h_flex()
                .absolute()
                .left(px(left.max(0.)))
                .top(px(top))
                .items_start()
                .gap_1()
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(list)
                .child(detail)
                .into_any_element(),
        )
    }
}
