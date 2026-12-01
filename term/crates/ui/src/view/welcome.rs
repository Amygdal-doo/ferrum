//! The "New terminal session" card (as in Warp): a few shortcuts right
//! above a new pane's output while it grows from the bottom (Settings ›
//! Terminal › Style › Welcome card). It goes away once the pane ran its
//! first command, or for good with "Don't show again".

use super::TermView;
use ferrum_ui::components::{
    Color, Icon, IconName, IconSize, Label, LabelCommon, LabelSize, h_flex, v_flex,
};
use ferrum_ui::gpui::{AnyElement, Context, FontWeight, MouseButton, div, prelude::*, px};
use ferrum_ui::theme::ActiveTheme;

/// Rows the card needs above the output.
const CARD_ROWS: usize = 12;

/// (keys, what they do).
const HINTS: [(&str, &str); 7] = [
    ("⌘T", "new tab"),
    ("⌘D  ⇧⌘D", "split right / down"),
    ("↑", "cycle past commands"),
    ("⌘↑  ⌘↓", "jump between commands"),
    ("⌘F", "find in the output"),
    ("+", "start an agent, a worktree or a file (top right)"),
    ("right-click", "paste, find, split the pane"),
];

impl TermView {
    /// The card over each pane with room for it at the top.
    pub(crate) fn render_welcome(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        // A pane that ran a command is past its welcome.
        for (block, frame) in &self.app.frames {
            if frame
                .commands
                .iter()
                .any(|c| c.running || c.output.is_some())
            {
                self.welcomed.insert(*block);
            }
        }
        let settings = crate::settings::get();
        let Some(metrics) = self
            .metrics
            .filter(|_| settings.welcome_card && settings.output_from_bottom)
        else {
            return Vec::new();
        };
        let cell_height = f32::from(metrics.cell_height);
        let (origin_x, origin_y) = self.canvas_origin;
        let mut out = Vec::new();
        for &(block, x, y, w, _) in &self.app.panes {
            let blank = self.row_maps.get(&block).map_or(0, |rows| {
                rows.iter()
                    .take_while(|r| **r == crate::blocks::BLANK)
                    .count()
            });
            if blank < CARD_ROWS || w < 280. || self.welcomed.contains(&block) {
                continue;
            }
            // Right above the first row of output.
            let top = y - origin_y + cell_height * (blank - CARD_ROWS) as f32;
            out.push(self.welcome_card(x - origin_x, top, w, cell_height, cx));
        }
        out
    }

    fn welcome_card(
        &self,
        left: f32,
        top: f32,
        width: f32,
        cell_height: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let key = |keys: &'static str| {
            div()
                .px_1()
                .rounded_sm()
                .bg(colors.element_background)
                .border_1()
                .border_color(colors.border_variant)
                .child(Label::new(keys).size(LabelSize::XSmall))
        };
        v_flex()
            .id("welcome-card")
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(width))
            .h(px(cell_height * (CARD_ROWS - 1) as f32))
            .occlude()
            .px(px(super::PADDING + 2.))
            .pt_2()
            .gap_1()
            .border_b_1()
            .border_color(colors.border_variant)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Icon::new(IconName::Terminal)
                            .size(IconSize::Medium)
                            .color(Color::Muted),
                    )
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(colors.text)
                            .child("New terminal session"),
                    ),
            )
            .children(HINTS.map(|(keys, what)| {
                h_flex()
                    .gap_2()
                    .child(key(keys))
                    .child(Label::new(what).size(LabelSize::Small).color(Color::Muted))
            }))
            .child(
                h_flex().justify_end().child(
                    div()
                        .id("welcome-dismiss")
                        .cursor_pointer()
                        .text_size(px(11.))
                        .text_color(colors.text_muted)
                        .hover(|s| s.text_color(colors.text))
                        .child("Don't show again")
                        .on_click(cx.listener(|_, _, _, cx| {
                            crate::settings::update(|s| s.welcome_card = false);
                            cx.notify();
                        })),
                ),
            )
            .into_any_element()
    }
}
