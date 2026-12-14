//! Git changes in the editor: a click on a change marker in the gutter
//! opens a popover with the lines HEAD had there, to revert or stage that
//! hunk; ⌥F5 / ⇧⌥F5 step from change to change.

use std::sync::Arc;

use ferrumeditor_core::git_hunks::{self, Hunk};
use ferrumeditor_core::theme::Theme;
use gpui::{
    Anchor, AnyElement, Context, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Pixels, SharedString, StatefulInteractiveElement, Styled, div, point,
    prelude::FluentBuilder as _, px,
};

use super::blame::BlameState;
use super::{EditorEvent, EditorView, LayoutSnapshot};
use crate::theme_apply::ui;

/// Clicks this close to the gutter's left edge on a changed line open the
/// hunk popover (the rest of the breakpoint lane toggles breakpoints).
pub(super) const GIT_LANE: Pixels = px(8.);
/// Removed lines shown in the popover.
const POPOVER_LINES: usize = 20;

/// Git state of an editor beyond the gutter marks.
#[derive(Default)]
pub(crate) struct GitUi {
    /// Changed regions against HEAD, computed with the marks.
    pub hunks: Arc<Vec<Hunk>>,
    /// The hunk whose popover is open.
    pub popover: Option<Hunk>,
    pub blame: BlameState,
}

impl EditorView {
    /// Hunks for the buffer as it is now (the cached ones lag edits by the
    /// diff's debounce).
    pub(super) fn current_hunks(&self) -> Arc<Vec<Hunk>> {
        let Some(base) = self.git_base.as_ref() else {
            return Arc::default();
        };
        if self.git_version == Some(self.state.buffer().version()) {
            return self.git_ui.hunks.clone();
        }
        Arc::new(git_hunks::diff_hunks(base, &self.state.text()))
    }

    /// Lines as the diff counts them (a trailing newline starts one).
    fn line_count_for_hunks(&self) -> usize {
        self.state.buffer().line_count()
    }

    /// Opens the popover for the change at `row`; false if there is none.
    pub(super) fn open_hunk_at_row(&mut self, row: usize, cx: &mut Context<Self>) -> bool {
        let hunks = self.current_hunks();
        let count = self.line_count_for_hunks();
        let Some(hunk) = git_hunks::hunk_at(&hunks, row, count) else {
            return false;
        };
        self.git_ui.popover = Some(hunk.clone());
        cx.notify();
        true
    }

    /// The open popover's hunk, else the one at the caret.
    fn target_hunk(&self) -> Option<Hunk> {
        if let Some(hunk) = &self.git_ui.popover {
            return Some(hunk.clone());
        }
        let row = self.cursor_point().row;
        git_hunks::hunk_at(&self.current_hunks(), row, self.line_count_for_hunks()).cloned()
    }

    /// `editor:*` commands about git changes; false if `name` is not one.
    pub(super) fn hunk_command(&mut self, name: &str, cx: &mut Context<Self>) -> bool {
        match name {
            "editor:go-to-next-change" | "editor:go-to-previous-change" => {
                let forward = name == "editor:go-to-next-change";
                let hunks = self.current_hunks();
                let row = self.cursor_point().row;
                match git_hunks::next_change(&hunks, row, self.line_count_for_hunks(), forward) {
                    Some(line) => {
                        let line = line.min(self.state.buffer().line_count().saturating_sub(1));
                        self.state.go_to_point(line, 0);
                        self.request_autoscroll();
                        cx.emit(EditorEvent::SelectionsChanged);
                        cx.notify();
                    }
                    None => cx.emit(EditorEvent::Notice("No changes against HEAD".into())),
                }
            }
            "editor:show-hunk" => {
                let row = self.cursor_point().row;
                if !self.open_hunk_at_row(row, cx) {
                    cx.emit(EditorEvent::Notice("No change at the caret".into()));
                }
            }
            "editor:revert-hunk" => match self.target_hunk() {
                Some(hunk) => self.revert_hunk(&hunk, cx),
                None => cx.emit(EditorEvent::Notice("No change at the caret".into())),
            },
            "editor:stage-hunk" => match self.target_hunk() {
                Some(hunk) => self.stage_hunk(hunk, cx),
                None => cx.emit(EditorEvent::Notice("No change at the caret".into())),
            },
            "editor:cancel" if self.git_ui.popover.is_some() => {
                self.git_ui.popover = None;
                cx.notify();
            }
            _ => return false,
        }
        true
    }

    /// Puts HEAD's lines back in place of `hunk` (one undo step).
    pub(super) fn revert_hunk(&mut self, hunk: &Hunk, cx: &mut Context<Self>) {
        let text = git_hunks::revert_hunk(&self.state.text(), hunk);
        self.state.set_text_preserving(&text);
        let line = hunk
            .new_start
            .min(self.state.buffer().line_count().saturating_sub(1));
        self.state.go_to_point(line, 0);
        self.git_ui.popover = None;
        self.request_autoscroll();
        self.after_edit(cx);
    }

    /// Stages `hunk` (`git apply --cached`) in the background.
    pub(super) fn stage_hunk(&mut self, hunk: Hunk, cx: &mut Context<Self>) {
        let (Some(repo), Some(path), Some(base)) = (
            self.git_repo.clone(),
            self.path.clone(),
            self.git_base.clone(),
        ) else {
            cx.emit(EditorEvent::Notice("The file is not tracked by git".into()));
            return;
        };
        self.git_ui.popover = None;
        cx.notify();
        let host = self.host.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(
                    async move { git_hunks::stage_hunk_with(&*host, &repo, &path, &base, &hunk) },
                )
                .await;
            this.update(cx, |_, cx| {
                cx.emit(EditorEvent::Notice(match result {
                    Ok(()) => "Staged the change".to_string(),
                    Err(error) => format!("Could not stage the change: {error}"),
                }));
            })
            .ok();
        })
        .detach();
    }

    /// The hunk popover under the change: what HEAD had, Revert, Stage.
    pub(super) fn render_hunk_popover(
        &self,
        layout: &LayoutSnapshot,
        theme: &Theme,
        font: SharedString,
        font_size: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let hunk = self.git_ui.popover.as_ref()?;
        let count = self.line_count_for_hunks();
        let last = hunk.anchor_line(count) + hunk.new_lines.len().max(1) - 1;
        let position = layout
            .rows
            .iter()
            .rfind(|r| r.buffer_row == last)
            .map(|r| point(layout.text_left - px(4.), r.top + layout.line_height))
            .or_else(|| {
                layout
                    .rows
                    .first()
                    .map(|r| point(layout.text_left - px(4.), r.top))
            })?;
        let surface = ui(theme, "surface");
        let muted = ui(theme, "text_muted");
        let removed = ui(theme, "git_deleted");
        let (old, new) = (hunk.old_lines.len(), hunk.new_lines.len());
        let plural = |n: usize| if n == 1 { "line" } else { "lines" };
        let summary = match hunk.kind() {
            ferrumeditor_core::git::LineMark::Added => format!("{new} {} added", plural(new)),
            ferrumeditor_core::git::LineMark::Deleted => {
                format!("{old} {} removed", plural(old))
            }
            ferrumeditor_core::git::LineMark::Modified => {
                format!("{old} {} changed to {new}", plural(old))
            }
        };
        let shown = hunk.old_lines.iter().take(POPOVER_LINES);
        let more = old.saturating_sub(POPOVER_LINES);
        let button = |id: &'static str, label: &'static str, accent: bool| {
            let label = label.to_string();
            div()
                .id(id)
                .px_2()
                .py_0p5()
                .rounded_sm()
                .text_size(font_size * 0.85)
                .when(accent, |d| d.bg(ui(theme, "accent")).text_color(surface))
                .when(!accent, |d| d.border_1().border_color(ui(theme, "border")))
                .cursor_pointer()
                .child(label)
        };
        let note = |text: String| {
            div()
                .px_1()
                .text_size(font_size * 0.8)
                .text_color(muted)
                .child(text)
        };
        let body = div()
            .id("hunk-popover")
            .occlude()
            .min_w(px(260.))
            .max_w(px(680.))
            .bg(surface)
            .border_1()
            .border_color(ui(theme, "border_focused"))
            .rounded_md()
            .shadow_md()
            .p_1()
            .flex()
            .flex_col()
            .gap_1()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(note(format!("HEAD · {summary}")))
                    .child(div().flex_1())
                    .child(button("hunk-revert", "Revert", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            if let Some(hunk) = this.git_ui.popover.clone() {
                                this.revert_hunk(&hunk, cx);
                            }
                        },
                    )))
                    .child(button("hunk-stage", "Stage", true).on_click(cx.listener(
                        |this, _, _, cx| {
                            if let Some(hunk) = this.git_ui.popover.clone() {
                                this.stage_hunk(hunk, cx);
                            }
                        },
                    )))
                    .child(button("hunk-close", "×", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.git_ui.popover = None;
                            cx.notify();
                        },
                    ))),
            )
            .children(shown.map(|line| {
                div()
                    .px_1()
                    .font_family(font.clone())
                    .text_size(font_size * 0.9)
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .bg(removed.opacity(0.12))
                    .text_color(removed)
                    .child(format!("− {line}"))
            }))
            .when(old == 0, |d| {
                d.child(note("Nothing was here in HEAD".to_string()))
            })
            .when(more > 0, |d| {
                d.child(note(format!("… {more} more removed lines")))
            });
        Some(super::popups::popup(
            Anchor::TopLeft,
            position,
            body.into_any_element(),
        ))
    }
}

#[cfg(test)]
impl EditorView {
    /// The hunk whose popover is open.
    pub fn hunk_popover(&self) -> Option<&Hunk> {
        self.git_ui.popover.as_ref()
    }

    /// A point on the change marker of buffer `row`, if it is on screen.
    pub fn change_marker_point(&self, row: usize) -> Option<gpui::Point<Pixels>> {
        let layout = self.last_layout.as_ref()?;
        let line = layout.rows.iter().find(|r| r.buffer_row == row)?;
        Some(point(
            layout.bounds.left() + px(4.),
            line.top + layout.line_height / 2.,
        ))
    }
}
