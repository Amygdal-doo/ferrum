//! Rendering of the find-in-files panel: the query and replace rows and
//! the results, with the before / after of each match while replacing.

use std::ops::Range;

use ferrum_ui::components::{IconButton, IconName, IconSize};
use ferrum_ui::prelude::*;
use ferrumeditor_core::project_replace::ReplaceTarget;
use gpui::{HighlightStyle, StrikethroughStyle, StyledText};

use super::{ProjectFind, ProjectFindEvent, Row};
use crate::settings::Settings;

/// `text` from its first non-blank char, with `highlights` moved along.
fn trimmed(
    text: &str,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
) -> (SharedString, Vec<(Range<usize>, HighlightStyle)>) {
    let shown = text.trim_start();
    let cut = text.len() - shown.len();
    let highlights = highlights
        .into_iter()
        .map(|(r, style)| {
            (
                r.start.saturating_sub(cut)..r.end.saturating_sub(cut).min(shown.len()),
                style,
            )
        })
        .filter(|(r, _)| {
            r.start < r.end && shown.is_char_boundary(r.start) && shown.is_char_boundary(r.end)
        })
        .collect();
    (shown.to_string().into(), highlights)
}

impl ProjectFind {
    /// A small button with a debug selector, for the rows and header.
    fn replace_button(
        &self,
        id: impl Into<ElementId>,
        selector: String,
        icon: IconName,
        tip: &'static str,
        on_click: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div().debug_selector(move || selector).child(
            IconButton::new(id, icon)
                .icon_size(IconSize::Small)
                .tooltip(Tooltip::text(tip))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    on_click(this, cx);
                })),
        )
    }

    fn render_row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let replacing = self.replace_open && self.result.as_ref().is_some_and(|r| r.1.is_some());
        match self.rows.get(ix).cloned() {
            Some(Row::File { path, count }) => h_flex()
                .id(("pf-file", ix))
                .group("pf-row")
                .px_2()
                .gap_2()
                .when_some(
                    crate::file_icons::icon_element(
                        &path,
                        ferrumeditor_core::icons::EntryKind::File,
                        cx,
                    ),
                    |this, icon| this.child(icon),
                )
                .child(Label::new(self.relative(&path)).size(LabelSize::Small))
                .child(
                    Label::new(count.to_string())
                        .size(LabelSize::XSmall)
                        .color(Color::Muted),
                )
                .child(div().flex_1())
                .when(replacing, |this| {
                    let file = path.clone();
                    this.child(self.replace_button(
                        ("pf-replace-file", ix),
                        format!("pf-replace-row-{ix}"),
                        IconName::ReplaceAll,
                        "Replace All in File",
                        move |this, cx| {
                            this.request_replace(Some(vec![file.clone()]), ReplaceTarget::All, cx)
                        },
                        cx,
                    ))
                })
                .into_any_element(),
            Some(Row::Match {
                path,
                line,
                column,
                text,
                range,
                preview,
            }) => {
                let search = HighlightStyle {
                    background_color: Some(colors.search_match_background),
                    ..Default::default()
                };
                let (shown, highlights) = match &preview {
                    // The old match struck through, the new text after it.
                    Some((after, new_range)) => {
                        let theme = &cx.global::<Settings>().theme;
                        let removed = crate::theme_apply::ui(theme, "git_deleted").opacity(0.3);
                        let added = crate::theme_apply::ui(theme, "git_added").opacity(0.3);
                        let range = range.start.min(text.len())..range.end.min(text.len());
                        let new = after.get(new_range.clone()).unwrap_or("");
                        let piece = |r: Range<usize>| text.get(r).unwrap_or("");
                        let combined = format!(
                            "{}{}{}{}",
                            piece(0..range.start),
                            piece(range.clone()),
                            new,
                            piece(range.end..text.len())
                        );
                        let old_style = HighlightStyle {
                            background_color: Some(removed),
                            strikethrough: Some(StrikethroughStyle {
                                thickness: px(1.),
                                color: None,
                            }),
                            ..Default::default()
                        };
                        let new_style = HighlightStyle {
                            background_color: Some(added),
                            ..Default::default()
                        };
                        let new_start = range.end;
                        trimmed(
                            &combined,
                            vec![
                                (range, old_style),
                                (new_start..new_start + new.len(), new_style),
                            ],
                        )
                    }
                    None => trimmed(&text, vec![(range, search)]),
                };
                let file = path.clone();
                h_flex()
                    .id(("pf-match", ix))
                    .group("pf-row")
                    .pl_6()
                    .pr_2()
                    .gap_2()
                    .rounded_sm()
                    .hover(|this| this.bg(colors.element_hover))
                    .child(
                        div().w(px(44.)).flex_none().child(
                            Label::new(format!("{}", line + 1))
                                .size(LabelSize::XSmall)
                                .color(Color::Muted),
                        ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .font_buffer(cx)
                            .text_ui_sm(cx)
                            .child(StyledText::new(shown).with_highlights(highlights)),
                    )
                    .when(replacing, |this| {
                        this.child(self.replace_button(
                            ("pf-replace-match", ix),
                            format!("pf-replace-row-{ix}"),
                            IconName::Replace,
                            "Replace",
                            move |this, cx| {
                                this.request_replace(
                                    Some(vec![file.clone()]),
                                    ReplaceTarget::At { line, column },
                                    cx,
                                )
                            },
                            cx,
                        ))
                    })
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(ProjectFindEvent::Open {
                            path: path.clone(),
                            line,
                            column,
                        });
                    }))
                    .into_any_element()
            }
            None => div().into_any_element(),
        }
    }
}

impl Render for ProjectFind {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors().clone();
        let count = self.rows.len();
        let toggle = |id: &'static str,
                      icon: IconName,
                      on: bool,
                      tip: &'static str,
                      which: u8,
                      cx: &mut Context<Self>| {
            div().debug_selector(move || id.to_string()).child(
                IconButton::new(id, icon)
                    .icon_size(IconSize::Small)
                    .toggle_state(on)
                    .tooltip(Tooltip::text(tip))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(which, cx))),
            )
        };
        let can_replace = self.result.as_ref().is_some_and(|r| r.1.is_some());
        v_flex()
            .key_context("FerrumProjectFind")
            .size_full()
            .bg(colors.panel_background)
            .on_action(
                cx.listener(|_, _: &ferrum_ui::menu::Cancel, _, cx| {
                    cx.emit(ProjectFindEvent::Close)
                }),
            )
            .child(
                h_flex()
                    .p_1p5()
                    .gap_1()
                    .when(!self.replace_open, |this| {
                        this.border_b_1().border_color(colors.border)
                    })
                    .child(
                        IconButton::new("pf-toggle-replace", IconName::Replace)
                            .icon_size(IconSize::Small)
                            .toggle_state(self.replace_open)
                            .tooltip(Tooltip::text("Toggle Replace"))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.toggle_replace(window, cx)),
                            ),
                    )
                    .child(div().flex_1().min_w_0().child(self.input.clone()))
                    .child(toggle(
                        "pf-case",
                        IconName::CaseSensitive,
                        self.case_sensitive,
                        "Match Case",
                        0,
                        cx,
                    ))
                    .child(toggle(
                        "pf-word",
                        IconName::WholeWord,
                        self.whole_word,
                        "Whole Word",
                        1,
                        cx,
                    ))
                    .child(toggle(
                        "pf-regex",
                        IconName::Regex,
                        self.regex,
                        "Regular Expression",
                        2,
                        cx,
                    ))
                    .child(
                        IconButton::new("pf-search", IconName::MagnifyingGlass)
                            .icon_size(IconSize::Small)
                            .tooltip(Tooltip::text("Search"))
                            .on_click(cx.listener(|this, _, _, cx| this.search(cx))),
                    )
                    .child(
                        div().px_2().child(
                            Label::new(self.status.clone())
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                        ),
                    )
                    .child(
                        IconButton::new("pf-close", IconName::Close)
                            .icon_size(IconSize::Small)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(ProjectFindEvent::Close))),
                    ),
            )
            .when(self.replace_open, |this| {
                this.child(
                    h_flex()
                        .px_1p5()
                        .pb_1p5()
                        .gap_1()
                        .border_b_1()
                        .border_color(colors.border)
                        // Lines up with the query field.
                        .child(div().w(px(24.)).flex_none())
                        .child(div().flex_1().min_w_0().child(self.replace.clone()))
                        .child(
                            div().debug_selector(|| "pf-replace-all".into()).child(
                                IconButton::new("pf-replace-all", IconName::ReplaceAll)
                                    .icon_size(IconSize::Small)
                                    .disabled(!can_replace || count == 0)
                                    .tooltip(Tooltip::text("Replace All"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.request_replace(None, ReplaceTarget::All, cx)
                                    })),
                            ),
                        ),
                )
            })
            .child(
                div().flex_1().min_h_0().py_1().child(
                    uniform_list(
                        "project-find-results",
                        count,
                        cx.processor(|this, range: Range<usize>, _, cx| {
                            range.map(|ix| this.render_row(ix, cx)).collect()
                        }),
                    )
                    .size_full(),
                ),
            )
    }
}
