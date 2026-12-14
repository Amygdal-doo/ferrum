//! Drawing of the diff pane: a header with both sides' names, the counts
//! and change navigation, then aligned rows (line number and text per
//! side) in a uniform list, removed lines red on the left, added green on
//! the right.

use ferrum_ui::components::{IconButton, IconName, IconSize};
use ferrum_ui::prelude::*;
use ferrumeditor_core::side_diff::{RowKind, SideRow};
use gpui::{Hsla, uniform_list};

use super::DiffView;
use crate::settings::Settings;
use crate::theme_apply::ui;

/// Width of a side's line-number column.
const NUMBER_WIDTH: Pixels = px(48.);

#[derive(Clone, Copy)]
struct RowColors {
    text: Hsla,
    muted: Hsla,
    added: Hsla,
    removed: Hsla,
    empty: Hsla,
}

fn half(side: Option<&(usize, String)>, tint: Option<Hsla>, colors: RowColors) -> impl IntoElement {
    let (number, text) = match side {
        Some((line, text)) => ((line + 1).to_string(), text.replace('\t', "    ")),
        None => (String::new(), String::new()),
    };
    h_flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_hidden()
        .when_some(tint, |d, tint| d.bg(tint))
        .when(side.is_none(), |d| d.bg(colors.empty))
        .child(
            div()
                .flex_none()
                .w(NUMBER_WIDTH)
                .pr_2()
                .text_right()
                .text_color(colors.muted)
                .child(number),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .whitespace_nowrap()
                .overflow_hidden()
                .text_color(colors.text)
                .child(text),
        )
}

fn render_row(row: &SideRow, colors: RowColors) -> impl IntoElement {
    let (left, right) = match row.kind {
        RowKind::Equal => (None, None),
        RowKind::Removed => (Some(colors.removed), None),
        RowKind::Added => (None, Some(colors.added)),
        RowKind::Changed => (Some(colors.removed), Some(colors.added)),
    };
    h_flex()
        .w_full()
        .h_full()
        .child(half(row.left.as_ref(), left, colors))
        .child(div().flex_none().w(px(1.)).h_full().bg(colors.empty))
        .child(half(row.right.as_ref(), right, colors))
}

impl Render for DiffView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = cx.global::<Settings>();
        let theme = settings.theme.clone();
        let font = SharedString::from(settings.config.font_family.clone());
        let font_size = px(settings.font_size());
        let line_height = (font_size * settings.config.line_height).round();
        let colors = RowColors {
            text: ui(&theme, "text"),
            muted: ui(&theme, "line_number"),
            added: ui(&theme, "git_added").opacity(0.16),
            removed: ui(&theme, "git_deleted").opacity(0.16),
            empty: ui(&theme, "border").opacity(0.35),
        };
        let border = cx.theme().colors().border_variant;
        let diff = &self.diff;
        let stats = if diff.is_identical() {
            "No differences".to_string()
        } else {
            let changes = diff.change_starts.len();
            format!(
                "{changes} change{} · +{} −{}",
                if changes == 1 { "" } else { "s" },
                diff.added,
                diff.removed
            )
        };
        let heading = |label: SharedString| {
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(Label::new(label).size(LabelSize::Small).color(Color::Muted))
        };
        let count = diff.rows.len();
        let list = uniform_list(
            "diff-rows",
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, _, _| {
                this.diff.rows[range]
                    .iter()
                    .map(|row| {
                        div()
                            .h(line_height)
                            .w_full()
                            .child(render_row(row, colors))
                            .into_any_element()
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .flex_1()
        .min_h_0()
        .font_family(font)
        .text_size(font_size);
        v_flex()
            .id("diff-view")
            .key_context("FerrumDiffView")
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(cx.theme().colors().editor_background)
            .child(
                h_flex()
                    .flex_none()
                    .h(px(30.))
                    .px_2()
                    .gap_2()
                    .border_b_1()
                    .border_color(border)
                    .child(heading(self.left.clone()))
                    .child(heading(self.right.clone()))
                    .child(Label::new(stats).size(LabelSize::Small).color(Color::Muted))
                    .child(
                        IconButton::new("diff-previous-change", IconName::ChevronUp)
                            .icon_size(IconSize::Small)
                            .on_click(cx.listener(|this, _, _, cx| this.go_to_change(false, cx))),
                    )
                    .child(
                        IconButton::new("diff-next-change", IconName::ChevronDown)
                            .icon_size(IconSize::Small)
                            .on_click(cx.listener(|this, _, _, cx| this.go_to_change(true, cx))),
                    ),
            )
            .when(count == 0, |d| {
                d.child(empty_state("Both sides are empty", ""))
            })
            .child(list)
    }
}
