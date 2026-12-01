//! The terminal's right-click menu (as in Warp): on a link "Copy link" and
//! "Open link" first, then Copy / Paste, Find, Clear, input hints and
//! splitting the pane four ways.

use super::TermView;
use crate::input::Shortcut;
use ferrum_ui::components::{ContextMenu, IconName, right_click_menu};
use ferrum_ui::gpui::{self, AnyElement, ClipboardItem, Context, Window, prelude::*};
use ferrumterm_protocol::{Direction, Input};

/// What a menu entry does to the view.
type Act = Box<dyn Fn(&mut TermView, &mut Window, &mut Context<TermView>)>;

impl TermView {
    /// The link at window point `(x, y)`, if any.
    pub(crate) fn link_under(&self, x: f32, y: f32) -> Option<String> {
        let metrics = self.metrics?;
        let &(block, px, py, ..) = self.pane_at(x, y)?;
        let at = ((y - py) / f32::from(metrics.cell_height)).floor() as usize;
        let col = ((x - px) / f32::from(metrics.cell_width)).floor() as usize;
        let row = self.frame_row(block, at)?;
        let line = self.app.frames.get(&block)?.line_text(usize::from(row));
        crate::links::link_at(&line, col)
    }

    /// The pane at window point `(x, y)`: (block, x, y, width, height).
    fn pane_at(
        &self,
        x: f32,
        y: f32,
    ) -> Option<&(ferrumterm_protocol::BlockId, f32, f32, f32, f32)> {
        self.app
            .panes
            .iter()
            .find(|(_, px, py, w, h)| x >= *px && x < px + w && y >= *py && y < py + h)
    }

    /// `panes` with the right-click menu.
    pub(crate) fn terminal_menu(&self, panes: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let weak = cx.weak_entity();
        right_click_menu("terminal-menu")
            .fill()
            .trigger(move |_, _, _| panes)
            .menu(move |window, cx| {
                let weak = weak.clone();
                let (link, selection, hints, block) = weak
                    .upgrade()
                    .map(|view| {
                        let view = view.read(cx);
                        let link = view.right_click_at.and_then(|(x, y)| view.link_under(x, y));
                        let selection = view.selection.as_ref().is_some_and(|s| !s.is_empty());
                        let block = view
                            .right_click_at
                            .and_then(|(x, y)| view.pane_at(x, y).map(|p| p.0))
                            .or_else(|| view.app.focused());
                        (link, selection, crate::settings::get().input_hints, block)
                    })
                    .unwrap_or_default();
                ContextMenu::build(window, cx, move |mut menu, _, _| {
                    let on = |f: Act| {
                        let weak = weak.clone();
                        move |window: &mut Window, cx: &mut gpui::App| {
                            if let Err(error) = weak.update(cx, |view, cx| {
                                f(view, window, cx);
                                view.after_change(cx);
                            }) {
                                tracing::debug!(%error, "terminal view closed before the menu ran");
                            }
                        }
                    };
                    let shortcut = |s: Shortcut| -> Act {
                        Box::new(move |view, window, cx| view.shortcut_action(s, window, cx))
                    };
                    if let Some(link) = &link {
                        let (copy, open) = (link.clone(), link.clone());
                        menu = menu
                            .icon_entry(
                                "Copy link",
                                IconName::Link,
                                on(Box::new(move |view, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                                    view.app.notify_brief("Link copied");
                                })),
                            )
                            .icon_entry(
                                "Open link",
                                IconName::ExternalLink,
                                on(Box::new(move |_, _, _| crate::links::open(&open))),
                            )
                            .with_keys("⌘-click")
                            .separator();
                    }
                    if selection {
                        menu = menu
                            .icon_entry("Copy", IconName::Copy, on(shortcut(Shortcut::Copy)))
                            .with_keys("⌘C");
                    }
                    menu = menu
                        .entry("Paste", None, on(shortcut(Shortcut::Paste)))
                        .with_keys("⌘V")
                        .entry("Copy the screen", None, on(shortcut(Shortcut::CopyScreen)))
                        .with_keys("⇧⌘C")
                        .separator()
                        .icon_entry(
                            "Find",
                            IconName::MagnifyingGlass,
                            on(shortcut(Shortcut::Find)),
                        )
                        .with_keys("⌘F")
                        .entry(
                            "Clear the screen",
                            None,
                            on(Box::new(move |view, _, _| {
                                if let Some(block) = block {
                                    view.send_keys(block, vec![Input::Key("C-l".into())]);
                                }
                            })),
                        )
                        .with_keys("⌃L")
                        .separator()
                        .entry(
                            if hints {
                                "Hide input hint text"
                            } else {
                                "Show input hint text"
                            },
                            None,
                            on(Box::new(move |_, _, _| {
                                crate::settings::update(|s| s.input_hints = !hints);
                            })),
                        )
                        .separator();
                    for (label, dir, keys) in [
                        ("Split pane right", Direction::Right, Some("⌘D")),
                        ("Split pane left", Direction::Left, None),
                        ("Split pane down", Direction::Down, Some("⇧⌘D")),
                        ("Split pane up", Direction::Up, None),
                    ] {
                        menu = menu.entry(
                            label,
                            None,
                            on(Box::new(move |view, _, _| {
                                view.app.split(block.map(|b| b.to_string()), dir);
                            })),
                        );
                        if let Some(keys) = keys {
                            menu = menu.with_keys(keys);
                        }
                    }
                    menu.separator()
                        .entry("Close pane", None, on(shortcut(Shortcut::CloseBlock)))
                        .with_keys("⌘W")
                })
            })
            .into_any_element()
    }
}
