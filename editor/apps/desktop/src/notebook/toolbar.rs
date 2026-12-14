//! The notebook's toolbar: run cells, interrupt or restart the kernel,
//! clear outputs, add cells, change the selected cell's type, move or
//! delete it; and the kernel's name and state, which opens the kernel
//! picker.

use ferrum_ui::prelude::*;

use super::NotebookView;
use super::kernel::KernelStatus;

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
                "notebook-run-all",
                "Run All",
                "notebook:run-all",
                cx,
            ))
            .child(command_button(
                "notebook-interrupt",
                "Interrupt",
                "notebook:interrupt",
                cx,
            ))
            .child(command_button(
                "notebook-restart",
                "Restart",
                "notebook:restart",
                cx,
            ))
            .child(command_button(
                "notebook-clear",
                "Clear Outputs",
                "notebook:clear-outputs",
                cx,
            ))
            .child(div().w(px(1.)).h(px(16.)).bg(colors.border_variant))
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
            .child(self.render_kernel_button(cx))
    }

    /// "● Python 3 — idle": opens the kernel picker.
    fn render_kernel_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let status = &self.kernel.status;
        let dot = match status {
            KernelStatus::Idle => Color::Success,
            KernelStatus::Busy | KernelStatus::Starting | KernelStatus::Restarting => {
                Color::Warning
            }
            KernelStatus::Dead => Color::Error,
            KernelStatus::None => Color::Muted,
        };
        let name = self
            .kernel
            .display_name
            .clone()
            .or_else(|| self.notebook.kernel_name().map(str::to_string))
            .unwrap_or_else(|| "Select Kernel".into());
        h_flex()
            .id("notebook-kernel")
            .debug_selector(|| "notebook-kernel".into())
            .gap_1()
            .px_2()
            .py_0p5()
            .rounded_md()
            .cursor_pointer()
            .hover(|style| style.bg(cx.theme().colors().element_hover))
            .child(Label::new("●").size(LabelSize::XSmall).color(dot))
            .child(Label::new(name).size(LabelSize::Small))
            .child(
                Label::new(status.label())
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.run_command("notebook:select-kernel", window, cx);
            }))
    }

    /// The kernels to pick from, under the toolbar while the picker is open.
    pub(super) fn render_kernel_picker(&self, cx: &mut Context<Self>) -> Option<Div> {
        let choices = self.kernel.picker.clone()?;
        let colors = cx.theme().colors().clone();
        Some(
            v_flex()
                .flex_none()
                .w_full()
                .px_3()
                .py_2()
                .gap_1()
                .border_b_1()
                .border_color(colors.border_variant)
                .bg(colors.elevated_surface_background)
                .child(
                    h_flex()
                        .justify_between()
                        .child(Label::new("Select a kernel").size(LabelSize::Small))
                        .child(
                            Button::new("notebook-kernel-cancel", "Cancel")
                                .style(ButtonStyle::Subtle)
                                .label_size(LabelSize::Small)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.kernel.picker = None;
                                    cx.notify();
                                })),
                        ),
                )
                .children(choices.into_iter().enumerate().map(|(i, choice)| {
                    let label = format!("{} ({})", choice.display_name, choice.name);
                    Button::new(("notebook-kernel-choice", i), label)
                        .style(ButtonStyle::Subtle)
                        .label_size(LabelSize::Small)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.pick_kernel(choice.clone(), cx);
                        }))
                })),
        )
    }
}
