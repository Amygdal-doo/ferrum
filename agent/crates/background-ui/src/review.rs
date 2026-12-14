//! The Review tab: the task's branch diff, file by file and hunk by hunk,
//! read-only (see `diff.rs`).

use ferrum_ui::prelude::*;
use ferrum_ui::theme::theme_settings;
use ferrumagent_background::BackgroundTask;
use ferrumagent_core::review::LineKind;

use crate::dashboard::AgentsDashboard;
use crate::diff;

/// Lines of a file's diff drawn before "N more lines".
const DIFF_LINES: usize = 400;

impl AgentsDashboard {
    pub(crate) fn render_review(
        &self,
        task: &BackgroundTask,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let mono = theme_settings(cx).buffer_font.family.clone();
        let list = v_flex()
            .id("agents-review")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_2()
            .py_2()
            .gap_2();
        let files = match self.model.read(cx).diff(&task.id) {
            None => {
                return list
                    .child(
                        Label::new("Reading the diff…")
                            .size(LabelSize::XSmall)
                            .color(Color::Muted),
                    )
                    .into_any_element();
            }
            Some(Err(e)) => {
                return list
                    .child(
                        Label::new(e.clone())
                            .size(LabelSize::XSmall)
                            .color(Color::Error),
                    )
                    .into_any_element();
            }
            Some(Ok(d)) => diff::parse(&d.patch),
        };
        if files.is_empty() {
            return list
                .child(
                    Label::new("No changes on this branch.")
                        .size(LabelSize::XSmall)
                        .color(Color::Muted),
                )
                .into_any_element();
        }
        let status = cx.theme().status().clone();
        list.children(files.into_iter().enumerate().map(|(f, file)| {
            let mut shown = 0;
            let mut lines = v_flex()
                .id(("agents-diff-lines", f))
                .overflow_x_scroll()
                .font_family(mono.clone())
                .text_xs();
            for hunk in &file.hunks {
                lines = lines.child(
                    div()
                        .px_1()
                        .text_color(colors.text_muted)
                        .bg(colors.surface_background)
                        .child(hunk.header.clone()),
                );
                for (kind, text) in &hunk.lines {
                    if shown >= DIFF_LINES {
                        break;
                    }
                    shown += 1;
                    let (sign, bg) = match kind {
                        LineKind::Added => ("+", Some(status.created.opacity(0.15))),
                        LineKind::Removed => ("-", Some(status.deleted.opacity(0.15))),
                        LineKind::Context => (" ", None),
                    };
                    lines = lines.child(
                        div()
                            .px_1()
                            .whitespace_nowrap()
                            .when_some(bg, |d, bg| d.bg(bg))
                            .child(format!("{sign} {text}")),
                    );
                }
            }
            let total: usize = file.hunks.iter().map(|h| h.lines.len()).sum();
            v_flex()
                .rounded_sm()
                .border_1()
                .border_color(colors.border_variant)
                .bg(colors.editor_background)
                .overflow_hidden()
                .child(
                    h_flex()
                        .px_2()
                        .py_0p5()
                        .gap_1()
                        .border_b_1()
                        .border_color(colors.border_variant)
                        .child(
                            div().flex_1().min_w_0().child(
                                Label::new(file.path.clone())
                                    .size(LabelSize::XSmall)
                                    .single_line()
                                    .truncate(),
                            ),
                        )
                        .child(
                            Label::new(format!("+{}", file.additions))
                                .size(LabelSize::XSmall)
                                .color(Color::Created),
                        )
                        .child(
                            Label::new(format!("−{}", file.deletions))
                                .size(LabelSize::XSmall)
                                .color(Color::Deleted),
                        ),
                )
                .when(file.binary, |this| {
                    this.child(
                        div().px_2().py_1().child(
                            Label::new("Binary file")
                                .size(LabelSize::XSmall)
                                .color(Color::Muted),
                        ),
                    )
                })
                .child(lines)
                .when(total > shown, |this| {
                    this.child(
                        div().px_2().py_0p5().child(
                            Label::new(format!("{} more lines", total - shown))
                                .size(LabelSize::XSmall)
                                .color(Color::Muted),
                        ),
                    )
                })
        }))
        .into_any_element()
    }
}
