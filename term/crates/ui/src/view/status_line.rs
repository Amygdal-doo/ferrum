//! The line under the terminal: the focused pane's folder (a click copies
//! it), the cursor's line and column, where the output sits (bottom as in
//! Warp, or top), "Open in" an editor (FerrumIDE, VS Code, Zed, Cursor or
//! the Finder) and ⌘P (Go to terminal).

use super::TermView;
use ferrum_ui::components::{
    Button, ButtonCommon, ButtonSize, ButtonStyle, Color, ContextMenu, Icon, IconName, IconSize,
    Label, LabelCommon, LabelSize, PopoverMenu, Tooltip, h_flex,
};
use ferrum_ui::gpui::{self, AnyElement, ClipboardItem, Context, MouseButton, div, prelude::*, px};
use ferrum_ui::search::SearchMode;
use ferrum_ui::theme::ActiveTheme;
use std::path::{Path, PathBuf};

/// Editors "Open in" offers: (name, macOS app, command elsewhere).
const EDITORS: [(&str, &str, &str); 4] = [
    ("Visual Studio Code", "Visual Studio Code", "code"),
    ("Cursor", "Cursor", "cursor"),
    ("Zed", "Zed", "zed"),
    ("Windsurf", "Windsurf", "windsurf"),
];

/// Whether `app` (macOS) or `command` (elsewhere) is installed.
fn editor_installed(app: &str, command: &str) -> bool {
    if cfg!(target_os = "macos") {
        let name = format!("{app}.app");
        let home = std::env::var_os("HOME").map(PathBuf::from);
        Path::new("/Applications").join(&name).exists()
            || home.is_some_and(|h| h.join("Applications").join(&name).exists())
    } else {
        ferrum_ui::integrations::find_executable(command).is_some()
    }
}

/// Opens `folder` in `app` / `command`; `None` opens it in the file manager.
fn open_folder(editor: Option<(&str, &str)>, folder: &str) -> std::io::Result<()> {
    let mut command = if cfg!(target_os = "macos") {
        let mut c = std::process::Command::new("open");
        if let Some((app, _)) = editor {
            c.arg("-a").arg(app);
        }
        c
    } else {
        std::process::Command::new(editor.map_or("xdg-open", |(_, command)| command))
    };
    command.arg(folder).spawn().map(drop)
}

impl TermView {
    pub(crate) fn render_status_line(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !crate::settings::get().status_line {
            return None;
        }
        let colors = cx.theme().colors().clone();
        let block = self.app.focused()?;
        let cwd = self.pane_cwd(block);
        let folder = self.pane_folder(block);
        let cursor = self
            .app
            .frames
            .get(&block)
            .and_then(|f| f.cursor.as_ref().map(|c| (c.row, c.col)));
        let bottom = crate::settings::get().output_from_bottom;
        let item = |id: &'static str| {
            h_flex()
                .id(id)
                .h(px(20.))
                .px_1p5()
                .gap_1()
                .rounded_sm()
                .cursor_pointer()
                .hover(|s| s.bg(colors.element_hover))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };
        let copy = cwd.clone();
        let path_chip = item("status-path")
            .min_w_0()
            .tooltip(Tooltip::text("Copy the path"))
            .on_click(cx.listener(move |view, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                view.app.notify(format!("Copied {copy}"));
                cx.notify();
            }))
            .child(
                Icon::new(IconName::Folder)
                    .size(IconSize::XSmall)
                    .color(Color::Muted),
            )
            .child(
                Label::new(folder)
                    .size(LabelSize::XSmall)
                    .color(Color::Muted)
                    .truncate(),
            );
        let position = cursor.map(|(row, col)| {
            Label::new(format!("Ln {}, Col {}", row + 1, col + 1))
                .size(LabelSize::XSmall)
                .color(Color::Muted)
        });
        let anchor = item("status-output-position")
            .tooltip(Tooltip::text(if bottom {
                "Output grows from the bottom, as in Warp; click for the top"
            } else {
                "Output starts at the top; click for the bottom, as in Warp"
            }))
            .on_click(cx.listener(move |_, _, _, cx| {
                crate::settings::update(|s| s.output_from_bottom = !bottom);
                cx.notify();
            }))
            .child(
                Icon::new(if bottom {
                    IconName::ArrowDown
                } else {
                    IconName::ArrowUp
                })
                .size(IconSize::XSmall)
                .color(Color::Muted),
            )
            .child(
                Label::new(if bottom { "Bottom" } else { "Top" })
                    .size(LabelSize::XSmall)
                    .color(Color::Muted),
            );
        let go_to = item("status-go-to")
            .tooltip(Tooltip::text("Go to a terminal (⌘P)"))
            .on_click(cx.listener(|view, _, window, cx| {
                view.toggle_search(SearchMode::GoTo, window, cx);
            }))
            .child(
                Icon::new(IconName::MagnifyingGlass)
                    .size(IconSize::XSmall)
                    .color(Color::Muted),
            )
            .child(Label::new("⌘P").size(LabelSize::XSmall).color(Color::Muted));
        Some(
            h_flex()
                .id("status-line")
                .flex_none()
                .h(px(26.))
                .w_full()
                .px_2()
                .gap_2()
                .border_t_1()
                .border_color(colors.border_variant)
                .child(path_chip)
                .children(position)
                .child(div().flex_1())
                .child(anchor)
                .child(self.open_in_menu(cwd, cx))
                .child(go_to)
                .into_any_element(),
        )
    }

    /// "Open in": the pane's folder in FerrumIDE, an editor, or the Finder.
    fn open_in_menu(&self, cwd: String, cx: &mut Context<Self>) -> impl IntoElement {
        let weak = cx.weak_entity();
        PopoverMenu::new("status-open-in")
            .anchor(gpui::Anchor::BottomRight)
            .trigger(
                Button::new("status-open-in-button", "Open in")
                    .style(ButtonStyle::Subtle)
                    .size(ButtonSize::Compact)
                    .label_size(LabelSize::XSmall)
                    .color(Color::Muted),
            )
            .menu(move |window, cx| {
                let (weak, cwd) = (weak.clone(), cwd.clone());
                Some(ContextMenu::build(window, cx, move |mut menu, _, _| {
                    let notify = |weak: &gpui::WeakEntity<TermView>, cx: &mut gpui::App, msg| {
                        if let Err(error) = weak.update(cx, |view, cx| {
                            view.app.notify(msg);
                            cx.notify();
                        }) {
                            tracing::debug!(%error, "terminal view closed");
                        }
                    };
                    let (w, folder) = (weak.clone(), cwd.clone());
                    menu = menu.icon_entry("FerrumIDE", IconName::Code, move |_, cx| {
                        if let Err(error) = ferrum_ui::project::open_in(
                            ferrum_ui::project::FerrumApp::Editor,
                            Path::new(&folder),
                        ) {
                            notify(&w, cx, error);
                        }
                    });
                    for (name, app, command) in EDITORS {
                        let (w, folder) = (weak.clone(), cwd.clone());
                        if editor_installed(app, command) {
                            menu = menu.entry(name, None, move |_, cx| {
                                if let Err(error) = open_folder(Some((app, command)), &folder) {
                                    notify(&w, cx, format!("Can't open {name}: {error}"));
                                }
                            });
                        } else {
                            menu = menu.disabled_entry(name).with_badge("not installed");
                        }
                    }
                    let (w, folder) = (weak.clone(), cwd.clone());
                    menu.separator().icon_entry(
                        if cfg!(target_os = "macos") {
                            "Finder"
                        } else {
                            "File manager"
                        },
                        IconName::Folder,
                        move |_, cx| {
                            if let Err(error) = open_folder(None, &folder) {
                                notify(&w, cx, format!("Can't open the folder: {error}"));
                            }
                        },
                    )
                }))
            })
    }
}
