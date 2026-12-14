//! The notebook's toolbar: add cells, change the selected cell's type,
//! move or delete it.

use ferrum_ui::prelude::*;

use super::NotebookView;

/// A small toolbar button running a notebook command.
pub(super) fn command_button(
    id: &'static str,
    label: &'static str,
    command: &'static str,
    cx: &mut Context<NotebookView>,
) -> Button {
    Button::new(id, label)
        .style(ButtonStyle::Subtle)
        .label_size(LabelSize::Small)
        .on_click(cx.listener(move |this, _, window, cx| {
            this.run_command(command, window, cx);
        }))
}

impl NotebookView {
    pub(super) fn render_toolbar(&mut self, cx: &mut Context<Self>) -> Div {
        let colors = cx.theme().colors().clone();
        let toggle_label = match self.cells.get(self.active) {
            Some(cell) if cell.is_code() => "To Markdown",
            _ => "To Code",
        };
        h_flex()
            .flex_none()
            .w_full()
            .h(px(34.))
            .px_2()
            .gap_1()
            .border_b_1()
            .border_color(colors.border_variant)
            .bg(colors.panel_background)
            .child(command_button(
                "notebook-add-code",
                "+ Code",
                "notebook:add-code-cell",
                cx,
            ))
            .child(command_button(
                "notebook-add-markdown",
                "+ Markdown",
                "notebook:add-markdown-cell",
                cx,
            ))
            .child(div().w(px(1.)).h(px(16.)).bg(colors.border_variant))
            .child(command_button(
                "notebook-toggle-type",
                toggle_label,
                "notebook:toggle-cell-type",
                cx,
            ))
            .child(command_button(
                "notebook-move-up",
                "Move Up",
                "notebook:move-cell-up",
                cx,
            ))
            .child(command_button(
                "notebook-move-down",
                "Move Down",
                "notebook:move-cell-down",
                cx,
            ))
            .child(command_button(
                "notebook-delete",
                "Delete",
                "notebook:delete-cell",
                cx,
            ))
            .child(div().flex_1())
    }
}
