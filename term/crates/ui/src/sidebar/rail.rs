//! Space marks and the rail. A session or folder is marked with a coloured
//! dot or its first letter (Settings › Terminal › Look › Space marks); its
//! colour comes from its name, so it stays the same. With "Sidebar button:
//! fold to a rail" the hidden sidebar leaves a narrow column of the
//! session's tabs: their icon or letter, the running light, a click to go.

use ferrum_ui::components::{Color, Icon, IconSize, Tooltip};
use ferrum_ui::gpui::{
    self, AnyElement, App, Context, Hsla, SharedString, div, prelude::*, px, rgb,
};
use ferrum_ui::theme::ActiveTheme;
use ferrumterm_protocol::WindowInfo;

use crate::settings::SpaceMarks;
use crate::view::TermView;

/// Width of the rail.
pub(crate) const RAIL_WIDTH: f32 = 46.;

const PALETTE: [u32; 8] = [
    0x2f9e8f, 0xd9822b, 0x4c7fe0, 0x8b5cf6, 0xd9467a, 0x5aa83c, 0xc9a227, 0x3aa0c8,
];

/// The colour of a space named `name`.
pub(crate) fn mark_color(name: &str) -> Hsla {
    let hash = name.bytes().fold(2166136261u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(16777619)
    });
    rgb(PALETTE[hash as usize % PALETTE.len()]).into()
}

/// The first letter or digit of `name`, upper case (`?` without one).
pub(crate) fn initial(name: &str) -> String {
    name.chars()
        .find(|c| c.is_alphanumeric())
        .map_or_else(|| "?".into(), |c| c.to_uppercase().collect())
}

/// A letter tile of `size` px in `color`.
fn letter(name: &str, color: Hsla, size: f32) -> AnyElement {
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(size * 0.28))
        .bg(color)
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(size * 0.62))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(gpui::white())
        .child(initial(name))
        .into_any_element()
}

/// The mark of a space (session or folder) named `name`.
pub(crate) fn space_mark(name: &str) -> AnyElement {
    let color = mark_color(name);
    match crate::settings::get().space_marks {
        SpaceMarks::Dots => div()
            .flex_none()
            .size(px(16.))
            .flex()
            .items_center()
            .justify_center()
            .child(div().size(px(8.)).rounded(px(2.5)).bg(color))
            .into_any_element(),
        SpaceMarks::Letters => letter(name, color, 16.),
    }
}

impl TermView {
    /// A tab's mark in the rail: its icon (custom, agent, program) or letter.
    fn rail_mark(&self, w: &WindowInfo, cx: &App) -> AnyElement {
        if let Some(style) = self.app.ui.tab_styles.get(&w.id.to_string()) {
            return Icon::new(style.icon_name())
                .size(IconSize::Medium)
                .color(Color::Custom(style.hsla()))
                .into_any_element();
        }
        if let Some(logo) = crate::tab_style::TabStyle::agent_logo(w) {
            return ferrum_ui::agent_logo(logo, px(18.), cx).into_any_element();
        }
        if let Some(look) = crate::program::tab_look(w) {
            return Icon::new(look.icon)
                .size(IconSize::Medium)
                .color(Color::Custom(look.hsla()))
                .into_any_element();
        }
        let name = crate::view::tab_label(w, 40);
        letter(&name, mark_color(&name), 20.)
    }

    /// The folded sidebar: the current session's tabs, one mark each.
    pub(crate) fn render_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors().clone();
        let accent = colors.text_accent;
        let mut rail = gpui::div()
            .id("sidebar-rail")
            .flex_none()
            .w(px(RAIL_WIDTH))
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .gap_1()
            .pt(ferrum_ui::title_row_height())
            .overflow_y_scroll();
        let Some(session) = self.app.session() else {
            return rail;
        };
        let session_id = session.id;
        for w in &session.windows {
            let active = w.id == session.active_window;
            let (block, label) = (w.focused, crate::view::tab_label(w, 60));
            rail = rail.child(
                div()
                    .id(SharedString::from(format!("rail-{}", w.id)))
                    .relative()
                    .flex_none()
                    .size(px(34.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .when(active, |tile| tile.bg(ferrum_ui::active_fill(cx)))
                    .hover(|tile| tile.bg(ferrum_ui::hover_fill(cx)))
                    .tooltip(Tooltip::text(label))
                    .child(self.rail_mark(w, cx))
                    .when(crate::program::window_running(w), |tile| {
                        tile.child(ferrum_ui::running_light(
                            SharedString::from(format!("rail-light-{}", w.id)),
                            accent,
                            px(8.),
                        ))
                    })
                    .on_click(cx.listener(move |view, _, window, cx| {
                        window.focus(&view.focus_handle, cx);
                        view.app.focus_block(session_id, block);
                        view.after_change(cx);
                    })),
            );
        }
        rail
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_keep_their_colour_and_letter() {
        assert_eq!(mark_color("website"), mark_color("website"));
        assert_eq!(initial("website"), "W");
        assert_eq!(initial("~/docs"), "D");
        assert_eq!(initial("…"), "?");
    }
}
