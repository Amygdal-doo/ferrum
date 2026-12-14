//! Drawing the peek popup: a band under the caret line with the selected
//! place's lines on the left (the target marked) and the places on the
//! right. Clicking a place shows it; double-clicking it (or the lines)
//! opens it.

use ferrumeditor_core::lsp::peek::{LINES_AFTER, LINES_BEFORE};
use ferrumeditor_core::theme::Theme;
use gpui::{
    Anchor, AnyElement, ClickEvent, Context, HighlightStyle, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Pixels, SharedString, Size, StatefulInteractiveElement, Styled,
    StyledText, div, point, prelude::FluentBuilder as _, px,
};

use super::popups::popup;
use super::{EditorView, LayoutSnapshot};
use crate::settings::Settings;
use crate::theme_apply::ui;

const LIST_WIDTH: Pixels = px(280.);
const HEADER_HEIGHT: Pixels = px(26.);

impl EditorView {
    pub(super) fn render_peek(
        &self,
        layout: &LayoutSnapshot,
        theme: &Theme,
        font_size: Pixels,
        viewport: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let peek = self.live_peek()?;
        let origin = layout.point_for_offset(peek.anchor)?;
        let entry = peek.list.current()?;
        let line_height = layout.line_height;
        let font = SharedString::from(cx.global::<Settings>().config.font_family.clone());
        let surface = ui(theme, "surface");
        let border = ui(theme, "border");
        let text = ui(theme, "text");
        let muted = ui(theme, "text_muted");
        let accent = ui(theme, "accent");
        let selected_bg = ui(theme, "element_selected");

        let rows = (LINES_BEFORE + LINES_AFTER + 1) as f32;
        let height = HEADER_HEIGHT + line_height * rows + px(8.);
        let width = (layout.bounds.right() - layout.text_left - px(12.)).max(px(420.));
        let below = origin.y + line_height + height < viewport.height;
        let (anchor, position) = if below {
            (
                Anchor::TopLeft,
                point(layout.text_left - px(4.), origin.y + line_height),
            )
        } else {
            (
                Anchor::BottomLeft,
                point(layout.text_left - px(4.), origin.y),
            )
        };

        let target_line = entry.range.start.line as usize;
        let mark = HighlightStyle {
            background_color: Some(accent.opacity(0.3)),
            ..Default::default()
        };
        let snippet_rows = entry.lines.iter().enumerate().map(|(i, line)| {
            let number = entry.first_line + i;
            let is_target = number == target_line;
            let shown: SharedString = line.clone().into();
            let highlights = if is_target && entry.target.start < entry.target.end {
                vec![(entry.target.clone(), mark)]
            } else {
                Vec::new()
            };
            div()
                .flex()
                .h(line_height)
                .items_center()
                .when(is_target, |d| d.bg(selected_bg.opacity(0.5)))
                .child(
                    div()
                        .w(px(48.))
                        .flex_none()
                        .pr_2()
                        .text_right()
                        .text_color(muted)
                        .child((number + 1).to_string()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_color(text)
                        .child(StyledText::new(shown).with_highlights(highlights)),
                )
        });
        let snippet = div()
            .id("peek-snippet")
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .py_1()
            .font_family(font.clone())
            .text_size(font_size)
            .when(entry.lines.is_empty(), |d| {
                d.px_2().text_color(muted).child("The file can't be read")
            })
            .children(snippet_rows)
            .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                if event.click_count() >= 2 {
                    this.open_peek_entry(None, cx);
                }
            }));

        let places = peek.list.entries.iter().enumerate().map(|(index, e)| {
            let name = e
                .path
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().to_string());
            let selected = index == peek.list.selected;
            div()
                .id(("peek-place", index))
                .px_2()
                .py_0p5()
                .cursor_pointer()
                .when(selected, |d| d.bg(selected_bg))
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    if event.click_count() >= 2 {
                        this.open_peek_entry(Some(index), cx);
                    } else {
                        this.select_peek_entry(index, cx);
                    }
                }))
                .child(
                    div().flex().gap_1().text_color(text).child(name).child(
                        div()
                            .text_color(muted)
                            .child(format!(":{}", e.range.start.line + 1)),
                    ),
                )
                .child(
                    div()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .font_family(font.clone())
                        .text_size(font_size * 0.85)
                        .text_color(muted)
                        .child(e.line_text().to_string()),
                )
        });
        let list = div()
            .id("peek-places")
            .w(LIST_WIDTH)
            .flex_none()
            .h_full()
            .border_l_1()
            .border_color(border)
            .overflow_y_scroll()
            .text_size(font_size * 0.9)
            .children(places);

        let file = entry.path.to_string_lossy().to_string();
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .h(HEADER_HEIGHT)
            .px_2()
            .border_b_1()
            .border_color(border)
            .text_size(font_size * 0.85)
            .child(
                div()
                    .flex_none()
                    .text_color(text)
                    .child(peek.list.title.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_color(muted)
                    .child(file),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(muted)
                    .child("↑↓ select · Enter open · Esc close"),
            );
        let body = div()
            .id("peek-popup")
            .occlude()
            .w(width)
            .h(height)
            .flex()
            .flex_col()
            .bg(surface)
            .border_1()
            .border_color(ui(theme, "border_focused"))
            .rounded_md()
            .shadow_md()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(header)
            .child(div().flex().flex_1().min_h_0().child(snippet).child(list));
        Some(popup(anchor, position, body.into_any_element()))
    }
}
