//! The view's message ("Copied …", errors) as a toast card in the bottom
//! right corner, like the app's notifications: a dot, the first line as
//! the title, the rest under it, × to close; it closes by itself after its
//! `ttl` (sooner for "Copied …"). An agent's card shows its terminal when
//! clicked.

use super::TermView;
use ferrum_ui::components::{
    Color, Icon, IconName, IconSize, Label, LabelCommon, LabelSize, v_flex,
};
use ferrum_ui::gpui::{AnyElement, Context, FontWeight, MouseButton, div, prelude::*, px};
use ferrum_ui::theme::ActiveTheme;

const WIDTH: f32 = 340.;

/// (title, body) of a message: its first line, then the rest.
fn split(message: &str) -> (&str, Option<&str>) {
    match message.split_once('\n') {
        Some((title, body)) if !body.trim().is_empty() => (title, Some(body)),
        Some((title, _)) => (title, None),
        None => (message, None),
    }
}

impl TermView {
    pub(super) fn render_message(
        &self,
        message: crate::app::Message,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let (title, body) = split(&message.text);
        // Over the status line when it is shown.
        let bottom = if crate::settings::get().status_line {
            38.
        } else {
            12.
        };
        let close = div()
            .id("message-close")
            .absolute()
            .top(px(-7.))
            .right(px(-7.))
            .size(px(18.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .border_1()
            .border_color(colors.border)
            .bg(colors.elevated_surface_background)
            .cursor_pointer()
            .hover(|s| s.bg(colors.element_hover))
            .on_click(cx.listener(|view, _, _, cx| {
                cx.stop_propagation();
                view.app.message = None;
                cx.notify();
            }))
            .child(
                Icon::new(IconName::Close)
                    .size(IconSize::XSmall)
                    .color(Color::Muted),
            );
        div()
            .id("message-toast")
            .absolute()
            .right(px(16.))
            .bottom(px(bottom))
            .w(px(WIDTH))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex()
            .items_start()
            .gap_3()
            .px_4()
            .py_3()
            .rounded_lg()
            .border_1()
            .border_color(colors.border_variant)
            .bg(colors.elevated_surface_background)
            .shadow_lg()
            .when_some(message.about, |card, (session, block)| {
                card.cursor_pointer()
                    .on_click(cx.listener(move |view, _, window, cx| {
                        window.activate_window();
                        if let Some(session) = session {
                            view.app.focus_block(session, block);
                        }
                        view.app.message = None;
                        window.focus(&view.focus_handle, cx);
                        view.after_change(cx);
                    }))
            })
            .child(
                div()
                    .mt(px(6.))
                    .size(px(7.))
                    .flex_none()
                    .rounded_full()
                    .bg(colors.text_accent),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        Label::new(title.to_owned())
                            .size(LabelSize::Small)
                            .weight(FontWeight::MEDIUM),
                    )
                    .children(body.map(|body| {
                        Label::new(body.to_owned())
                            .size(LabelSize::XSmall)
                            .color(Color::Muted)
                            .truncate()
                    })),
            )
            .child(close)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::split;

    #[test]
    fn first_line_is_the_title() {
        assert_eq!(split("Copied\n/Users/me"), ("Copied", Some("/Users/me")));
        assert_eq!(split("Link copied"), ("Link copied", None));
        assert_eq!(split("Done\n"), ("Done", None));
    }
}
