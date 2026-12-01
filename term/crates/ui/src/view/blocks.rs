//! Command blocks in the view (shell integration; see `crate::blocks`): on
//! the command under the pointer a ⋮ menu as in Warp (copy it, its command,
//! output or folder, attach it to an agent, find, scroll to its top or
//! bottom), the exit code chip and "Ask agent" on a failed one (see
//! `agent_pane`), and ⌘↑ / ⌘↓ between commands. The server
//! knows every command in the scrollback (`Request::Commands`) and its
//! output (`Request::CommandOutput`).

use super::TermView;
use crate::app::UiEvent;
use crate::blocks::{self, Jump};
use ferrum_ui::components::{
    Button, ButtonCommon, ButtonSize, ButtonStyle, Clickable, Color, ContextMenu, Icon, IconButton,
    IconName, IconSize, Label, LabelCommon, LabelSize, PopoverMenu, Tooltip, h_flex,
};
use ferrum_ui::gpui::{
    self, AnyElement, ClipboardItem, Context, ElementId, IntoElement, Window, div, prelude::*, px,
};
use ferrum_ui::theme::ActiveTheme;
use ferrumterm_protocol::{BlockId, CommandInfo, CommandMark, Request, Response};

/// What a menu entry does to the view.
type Act = Box<dyn Fn(&mut TermView, &mut Window, &mut Context<TermView>)>;

/// The first server revision with command blocks.
const BLOCKS_REVISION: u32 = 3;

impl TermView {
    /// The command under window point `(x, y)`, if any (for the toolbar).
    pub(crate) fn command_under(&self, x: f32, y: f32) -> Option<(BlockId, u64)> {
        let metrics = self.metrics?;
        let &(block, _, py, _, h) = self
            .app
            .panes
            .iter()
            .find(|(_, px, py, w, h)| x >= *px && x < px + w && y >= *py && y < py + h)?;
        let at = ((y - py) / f32::from(metrics.cell_height)).floor();
        if at < 0. || y >= py + h {
            return None;
        }
        let row = self.frame_row(block, at as usize)?;
        let frame = self.app.frames.get(&block)?;
        blocks::at_row(frame, row).map(|c| (block, c.id))
    }

    /// The frame row painted at screen row `at` of `block` (rows of
    /// collapsed outputs are left out, see `paint`).
    pub(crate) fn frame_row(&self, block: BlockId, at: usize) -> Option<u16> {
        match self.row_maps.get(&block) {
            Some(rows) => rows.get(at).copied().filter(|r| *r != blocks::BLANK),
            None => u16::try_from(at).ok(),
        }
    }

    /// Tracks the command under the pointer; `true` when it changed.
    pub(crate) fn hover_command(&mut self, x: f32, y: f32) -> bool {
        let under = self.command_under(x, y);
        if under == self.hovered_command {
            return false;
        }
        self.hovered_command = under;
        true
    }

    /// Whether command `id` of `block` is done (a card that can be selected).
    pub(crate) fn finished_command(&self, block: BlockId, id: u64) -> bool {
        self.command(block, id)
            .is_some_and(|c| !c.running && c.output.is_some())
    }

    fn command(&self, block: BlockId, id: u64) -> Option<&CommandMark> {
        self.app
            .frames
            .get(&block)?
            .commands
            .iter()
            .find(|c| c.id == id)
    }

    pub(crate) fn copy_command(&mut self, block: BlockId, id: u64, cx: &mut Context<Self>) {
        let Some(command) = self.command(block, id).map(|c| c.command.clone()) else {
            return;
        };
        cx.write_to_clipboard(ferrum_ui::gpui::ClipboardItem::new_string(command));
        self.app.notify_brief("Copied the command");
        self.after_change(cx);
    }

    /// Asks the server for the output of command `id` of `block`, then `then`.
    pub(crate) fn with_output(
        &self,
        block: BlockId,
        id: u64,
        then: impl FnOnce(String) -> UiEvent + Send + 'static,
    ) {
        let Some(client) = self.app.client.clone() else {
            return;
        };
        let proxy = self.app.proxy.clone();
        self.app.rt.spawn(async move {
            let request = Request::CommandOutput {
                target: Some(block.to_string()),
                command: id,
            };
            let event = match client.request(request).await {
                Ok(Response::Text { text }) => then(text),
                Ok(_) => return,
                Err(e) => UiEvent::Message(e.to_string()),
            };
            let _ = proxy.unbounded_send(event);
        });
    }

    /// Copies the command line and its output.
    fn copy_block(&mut self, block: BlockId, id: u64) {
        let command = self
            .command(block, id)
            .map(|c| c.command.clone())
            .unwrap_or_default();
        self.with_output(block, id, move |output| {
            UiEvent::Copied(format!("{command}\n{output}"), "Copied the block".into())
        });
    }

    pub(crate) fn copy_output(&mut self, block: BlockId, id: u64) {
        self.with_output(block, id, |text| {
            UiEvent::Copied(text, "Copied the command's output".into())
        });
    }

    /// ⌘↑ / ⌘↓: asks for the pane's commands, then scrolls (see `on_commands`).
    pub(crate) fn jump_command(&mut self, to: Jump, cx: &mut Context<Self>) {
        if let Some(block) = self.app.focused() {
            self.jump_in(block, to, cx);
        }
    }

    /// Asks for `block`'s commands, then scrolls `to` (see `on_commands`).
    pub(super) fn jump_in(&mut self, block: BlockId, to: Jump, cx: &mut Context<Self>) {
        let Some(client) = self.app.client.clone() else {
            return;
        };
        if client.server_revision() < BLOCKS_REVISION {
            self.app
                .notify("Restart the FerrumTerm server to move between commands");
            self.after_change(cx);
            return;
        }
        let proxy = self.app.proxy.clone();
        self.app.rt.spawn(async move {
            let request = Request::Commands {
                target: Some(block.to_string()),
            };
            if let Ok(Response::Commands { commands }) = client.request(request).await {
                let _ = proxy.unbounded_send(UiEvent::Commands(block, commands, to));
            }
        });
    }

    pub(crate) fn on_commands(
        &mut self,
        block: BlockId,
        commands: &[CommandInfo],
        to: Jump,
        cx: &mut Context<Self>,
    ) {
        let Some(frame) = self.app.frames.get(&block) else {
            return;
        };
        if commands.is_empty() {
            self.app.notify(
                "No commands to move between: this shell has no FerrumTerm shell integration",
            );
            self.after_change(cx);
            return;
        }
        // The command editor covers the pane's bottom rows.
        let editor = self.input.heights.get(&block).copied().unwrap_or(0);
        let shown = frame.rows.saturating_sub(editor).max(1);
        let Some((id, lines)) = blocks::jump(frame, commands, to, shown) else {
            return;
        };
        self.selected_command = id.map(|id| (block, id));
        if lines != 0 {
            self.app.send(Request::Scroll {
                target: Some(block.to_string()),
                lines: Some(lines),
            });
        }
        cx.notify();
    }

    /// The toolbar of the hovered command, and the chips of failed ones,
    /// over the panes.
    pub(crate) fn render_command_bars(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(metrics) = self.metrics else {
            return Vec::new();
        };
        let cell_height = f32::from(metrics.cell_height);
        let (origin_x, origin_y) = self.canvas_origin;
        let mut out = Vec::new();
        for &(block, x, y, w, _) in &self.app.panes {
            let Some(frame) = self.app.frames.get(&block) else {
                continue;
            };
            let rows = self.row_maps.get(&block);
            let place = |row: u16| match rows {
                Some(rows) => rows.iter().position(|r| *r == row),
                None => Some(usize::from(row)),
            };
            for command in &frame.commands {
                let hovered = self.hovered_command == Some((block, command.id));
                if !(hovered || blocks::failed(command)) {
                    continue;
                }
                let Some(at) = (command.top..=command.bottom).find_map(place) else {
                    continue;
                };
                let bar = self.command_bar(block, command, hovered, cx);
                out.push(
                    h_flex()
                        .absolute()
                        .top(px(y - origin_y + cell_height * at as f32))
                        .left(px(x - origin_x))
                        .w(px(w))
                        .justify_end()
                        .pr_1()
                        .child(bar)
                        .into_any_element(),
                );
            }
        }
        out
    }

    fn command_bar(
        &self,
        block: BlockId,
        command: &CommandMark,
        hovered: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let colors = cx.theme().colors().clone();
        let id = command.id;
        let key = |what: &str| ElementId::Name(format!("cmd-{block}-{id}-{what}").into());
        let status = if command.running {
            Some(Label::new("running").color(Color::Accent))
        } else {
            command
                .exit
                .filter(|c| *c != 0)
                .map(|code| Label::new(format!("exit {code}")).color(Color::Error))
        };
        h_flex()
            .id(key("bar"))
            .occlude()
            .gap_0p5()
            .px_1()
            .rounded_md()
            .border_1()
            .border_color(colors.border_variant)
            .bg(colors.elevated_surface_background)
            .shadow_sm()
            .children(status.map(|s| div().px_1().child(s.size(LabelSize::XSmall))))
            // A failed command offers the agent, hovered or not.
            .when(blocks::failed(command) && self.can_ask_agent(), |bar| {
                bar.child(
                    Button::new(key("ask"), "Ask agent")
                        .style(ButtonStyle::Subtle)
                        .size(ButtonSize::Compact)
                        .label_size(LabelSize::XSmall)
                        .start_icon(
                            Icon::new(IconName::Sparkle)
                                .size(IconSize::XSmall)
                                .color(Color::Accent),
                        )
                        .tooltip(Tooltip::text(
                            "Open the Agent pane with this command, its exit code and its output",
                        ))
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.ask_agent_about_command(block, id, window, cx);
                        })),
                )
            })
            .when(hovered, |bar| {
                bar.child(self.block_menu(block, command, cx))
            })
    }

    /// The ⋮ menu of command `command` of `block`, as in Warp.
    fn block_menu(
        &self,
        block: BlockId,
        command: &CommandMark,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let id = command.id;
        let has_command = !command.command.is_empty();
        let has_output = command.output.is_some();
        let agent = self.can_ask_agent();
        let weak = cx.weak_entity();
        PopoverMenu::new(ElementId::Name(format!("cmd-{block}-{id}-menu").into()))
            .anchor(gpui::Anchor::TopRight)
            .trigger(
                IconButton::new(
                    ElementId::Name(format!("cmd-{block}-{id}-more").into()),
                    IconName::Ellipsis,
                )
                .icon_size(IconSize::XSmall)
                .tooltip(Tooltip::text("More")),
            )
            .menu(move |window, cx| {
                let weak = weak.clone();
                Some(ContextMenu::build(window, cx, move |mut menu, _, _| {
                    let on = |f: Act| {
                        let weak = weak.clone();
                        move |window: &mut Window, cx: &mut gpui::App| {
                            if let Err(error) = weak.update(cx, |view, cx| f(view, window, cx)) {
                                tracing::debug!(%error, "terminal view closed before the menu ran");
                            }
                        }
                    };
                    if has_output {
                        menu = menu.icon_entry(
                            "Copy",
                            IconName::Copy,
                            on(Box::new(move |view, _, _| view.copy_block(block, id))),
                        );
                    }
                    if has_command {
                        menu = menu.entry(
                            "Copy command",
                            None,
                            on(Box::new(move |view, _, cx| {
                                view.copy_command(block, id, cx)
                            })),
                        );
                    }
                    if has_output {
                        menu = menu.entry(
                            "Copy output",
                            None,
                            on(Box::new(move |view, _, _| view.copy_output(block, id))),
                        );
                    }
                    menu = menu.entry(
                        "Copy working directory",
                        None,
                        on(Box::new(move |view, _, cx| {
                            let folder = view.pane_folder(block);
                            cx.write_to_clipboard(ClipboardItem::new_string(folder.clone()));
                            view.app.notify_brief(format!("Copied\n{folder}"));
                            cx.notify();
                        })),
                    );
                    if agent && has_command {
                        menu = menu.separator().icon_entry(
                            "Attach as agent context",
                            IconName::Sparkle,
                            on(Box::new(move |view, window, cx| {
                                view.ask_agent_about_command(block, id, window, cx);
                            })),
                        );
                    }
                    menu.separator()
                        .icon_entry(
                            "Find",
                            IconName::MagnifyingGlass,
                            on(Box::new(|view, window, cx| view.open_find(window, cx))),
                        )
                        .with_keys("⌘F")
                        .separator()
                        .entry(
                            "Scroll to top of block",
                            None,
                            on(Box::new(move |view, _, cx| {
                                view.jump_in(block, Jump::Top(id), cx);
                            })),
                        )
                        .entry(
                            "Scroll to bottom of block",
                            None,
                            on(Box::new(move |view, _, cx| {
                                view.jump_in(block, Jump::Bottom(id), cx);
                            })),
                        )
                }))
            })
    }
}
