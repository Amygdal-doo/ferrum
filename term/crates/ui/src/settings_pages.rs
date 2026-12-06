//! FerrumTerm's Terminal page in the shared Settings window (theme, font,
//! cursor, Option key, selection, scrollback, bell, shell, tabs), also
//! shown by FerrumIDE and FerrumEngineer. Keyboard and Machines are in
//! `settings_keyboard` and `settings_machines`. What it sets is also in
//! `~/.ferrum/term/config.toml` (see `config`).

use std::cell::RefCell;

use ferrum_ui::components::{
    Button, ButtonCommon, ButtonStyle, Clickable, IconButton, IconName, StyledTypography, h_flex,
    v_flex,
};
use ferrum_ui::gpui::{
    self, AnyElement, App, AppContext as _, Context, Entity, Hsla, IntoElement, ParentElement,
    Render, Styled, Subscription, Window, div, px,
};
use ferrum_ui::settings::SettingsPage;
use ferrum_ui::settings::widgets::{Row, Section, Segmented, Switch, select};
use ferrum_ui::theme::ActiveTheme;
use ferrum_ui::{TextInput, TextInputEvent};

use crate::settings::{self, Bell, Blink, CursorStyle};
use crate::theme::{self, Palette, THEMES};

/// Scrollback choices, in lines.
const SCROLLBACK: [u32; 5] = [1_000, 5_000, 10_000, 50_000, 100_000];
const SCROLLBACK_LABELS: [&str; 5] = [
    "1,000 lines",
    "5,000 lines",
    "10,000 lines",
    "50,000 lines",
    "100,000 lines",
];

fn tint(rgb: u32) -> Hsla {
    gpui::rgb(rgb).into()
}

/// Settings › Terminal.
#[derive(Default)]
pub struct TerminalPage {
    view: RefCell<Option<Entity<TerminalSettingsView>>>,
}

impl SettingsPage for TerminalPage {
    fn id(&self) -> &'static str {
        "terminal"
    }
    fn title(&self) -> &'static str {
        "Terminal"
    }
    fn icon(&self) -> IconName {
        IconName::Terminal
    }
    fn tint(&self) -> Hsla {
        tint(0x3dd68c)
    }
    fn keywords(&self) -> &'static [&'static str] {
        &[
            "theme",
            "integration",
            "commands",
            "colors",
            "colours",
            "config",
            "toml",
            "scrollback",
            "bell",
            "font",
            "cursor",
            "blink",
            "option",
            "meta",
            "copy",
            "selection",
            "shell",
            "startup",
        ]
    }
    fn render(&self, window: &mut Window, cx: &mut App) -> AnyElement {
        self.view
            .borrow_mut()
            .get_or_insert_with(|| cx.new(|cx| TerminalSettingsView::new(window, cx)))
            .clone()
            .into_any_element()
    }
}

pub struct TerminalSettingsView {
    hooks_message: Option<String>,
    /// Why `config.toml` could not be opened.
    config_message: Option<String>,
    font_family: Entity<TextInput>,
    startup: Entity<TextInput>,
    _subscriptions: Vec<Subscription>,
}

impl TerminalSettingsView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let current = settings::get();
        let font_family = cx.new(|cx| {
            TextInput::new(window, cx)
                .placeholder("Lilex (bundled)")
                .with_text(current.font_family.clone().unwrap_or_default())
        });
        let startup = cx.new(|cx| {
            TextInput::new(window, cx)
                .monospace()
                .placeholder("Default login shell")
                .with_text(current.startup_command.clone())
        });
        let font_changed = cx.subscribe(&font_family, |_, input, event, cx| {
            if *event == TextInputEvent::Changed {
                let text = input.read(cx).text().trim().to_owned();
                settings::update(|s| s.font_family = (!text.is_empty()).then_some(text));
                cx.refresh_windows();
            }
        });
        let startup_saved = cx.subscribe(&startup, |_, input, event, cx| {
            if *event == TextInputEvent::Changed {
                let text = input.read(cx).text().to_owned();
                settings::update(|s| s.startup_command = text);
            }
        });
        Self {
            hooks_message: None,
            config_message: None,
            font_family,
            startup,
            _subscriptions: vec![font_changed, startup_saved],
        }
    }
}

/// `fterm` next to this executable (an app bundle ships both), else on
/// `PATH` or in `~/.ferrum/bin`.
fn fterm() -> Option<std::path::PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("fterm")))
        .filter(|path| path.is_file())
        .or_else(|| ferrum_ui::integrations::find_executable("fterm"))
}

fn install_fterm_skill() -> String {
    let Some(fterm) = fterm() else {
        return "`fterm` was not found. Install FerrumTerm with FerrumLauncher to get it.".into();
    };
    match std::process::Command::new(fterm)
        .args(["skill", "setup", "--hooks"])
        .output()
    {
        Ok(out) if out.status.success() => {
            let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if text.is_empty() {
                "Installed.".into()
            } else {
                text
            }
        }
        Ok(out) => format!(
            "fterm failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ),
        Err(error) => format!("Could not run fterm: {error}"),
    }
}

fn switch_row(
    id: &'static str,
    title: &'static str,
    detail: Option<&'static str>,
    on: bool,
    set: fn(&mut settings::TermSettings, bool),
) -> Row {
    let mut row = Row::new(id, title).control(Switch::new(id, on).on_change(move |on, _, cx| {
        settings::update(|s| set(s, on));
        cx.refresh_windows();
    }));
    if let Some(detail) = detail {
        row = row.detail(detail);
    }
    row
}

/// The theme's background with its foreground and sixteen colours.
fn theme_preview(cx: &App) -> impl IntoElement {
    let palette = Palette::current(cx);
    let colors = cx.theme().colors();
    let swatch = |color: Hsla| div().size(px(14.)).rounded_sm().bg(color);
    h_flex()
        .w_full()
        .my_2()
        .px_3()
        .py_2()
        .gap_1()
        .rounded_md()
        .border_1()
        .border_color(colors.border_variant)
        .bg(palette.background)
        .text_color(palette.foreground)
        .font_buffer(cx)
        .child(div().pr_2().child("~/ferrum $ ls"))
        .children(palette.ansi.into_iter().map(swatch))
}

/// `path` with the home folder as `~`.
fn tilde(path: &str) -> String {
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && path.starts_with(&home) => {
            format!("~{}", &path[home.len()..])
        }
        _ => path.to_owned(),
    }
}

/// Opens `config.toml` in the default text editor, writing it first when
/// it doesn't exist yet.
fn open_config() -> Option<String> {
    let path = crate::config::path()?;
    if !path.exists() {
        settings::write_config(&settings::get());
    }
    let opened = std::process::Command::new("open")
        .arg("-t")
        .arg(&path)
        .status();
    match opened {
        Ok(status) if status.success() => None,
        _ => Some(format!("Could not open {}", path.display())),
    }
}

/// A line of terminal text with the cursor drawn in the chosen style.
fn cursor_preview(style: CursorStyle, cx: &App) -> impl IntoElement {
    let colors = cx.theme().colors();
    let caret = match style {
        CursorStyle::Block => div().w(px(9.)).h(px(18.)).bg(colors.text_accent),
        CursorStyle::Beam => div().w(px(2.)).h(px(18.)).bg(colors.text_accent),
        CursorStyle::Underline => div()
            .w(px(9.))
            .h(px(18.))
            .flex()
            .items_end()
            .child(div().w_full().h(px(2.)).bg(colors.text_accent)),
    };
    h_flex()
        .w_full()
        .my_2()
        .px_3()
        .py_2()
        .gap_1()
        .rounded_md()
        .border_1()
        .border_color(colors.border_variant)
        .bg(colors.terminal_background)
        .text_color(colors.terminal_foreground)
        .font_buffer(cx)
        .child("~/ferrum $")
        .child(caret)
}

impl Render for TerminalSettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = settings::get();
        let size = s.font_size;
        let style_index = CursorStyle::ALL
            .iter()
            .position(|c| *c == s.cursor_style)
            .unwrap_or(0);
        let blink_index = Blink::ALL
            .iter()
            .position(|b| *b == s.cursor_blink)
            .unwrap_or(0);
        let font_size = h_flex()
            .gap_1()
            .child(
                IconButton::new("font-smaller", IconName::Dash).on_click(move |_, _, cx| {
                    settings::update(|s| s.font_size = (s.font_size - 1.).max(8.));
                    cx.refresh_windows();
                }),
            )
            .child(
                div()
                    .w(px(48.))
                    .text_center()
                    .child(format!("{size:.0} pt")),
            )
            .child(
                IconButton::new("font-bigger", IconName::Plus).on_click(move |_, _, cx| {
                    settings::update(|s| s.font_size = (s.font_size + 1.).min(40.));
                    cx.refresh_windows();
                }),
            );

        let tab_index = usize::from(s.tab_position == settings::TabPosition::Sidebar);
        let theme_index = THEMES
            .iter()
            .position(|t| t.id == theme::by_id(&s.theme).id)
            .unwrap_or(0);
        let scrollback_index = SCROLLBACK
            .iter()
            .position(|n| *n >= s.scrollback)
            .unwrap_or(SCROLLBACK.len() - 1);
        let bell_index = Bell::ALL.iter().position(|b| *b == s.bell).unwrap_or(0);
        let config_path = crate::config::path()
            .map(|p| tilde(&p.display().to_string()))
            .unwrap_or_default();
        v_flex()
            .w_full()
            .gap_6()
            .child(
                Section::new("Theme")
                    .row(theme_preview(cx))
                    .row(
                        Row::new("theme", "Colour theme")
                            .detail("Ferrum follows the app's light or dark theme.")
                            .control(select(
                                "theme-select",
                                &THEMES.map(|t| t.name),
                                theme_index,
                                |i, _, cx| {
                                    settings::update(|s| s.theme = THEMES[i].id.to_owned());
                                    cx.refresh_windows();
                                },
                                window,
                                cx,
                            )),
                    ),
            )
            .child(
                Section::new("Look")
                    .row(
                        Row::new("space-marks", "Space marks")
                            .detail("Sessions and folders in the sidebar keep a colour dot, or show their first letter.")
                            .control(
                                Segmented::new(
                                    "space-marks-segments",
                                    usize::from(s.space_marks == settings::SpaceMarks::Letters),
                                )
                                .item("Dots")
                                .item("Letters")
                                .on_select(|i, _, cx| {
                                    settings::update(|s| {
                                        s.space_marks = if i == 1 {
                                            settings::SpaceMarks::Letters
                                        } else {
                                            settings::SpaceMarks::Dots
                                        }
                                    });
                                    cx.refresh_windows();
                                }),
                            ),
                    )
                    .row(
                        Row::new("pane-gap", "Pane gaps")
                            .detail("Room around the terminal and between the panes beside it.")
                            .control(
                                Segmented::new(
                                    "pane-gap-segments",
                                    settings::PaneGap::ALL
                                        .iter()
                                        .position(|g| *g == s.pane_gap)
                                        .unwrap_or(2),
                                )
                                .item("None")
                                .item("Small")
                                .item("Normal")
                                .on_select(|i, _, cx| {
                                    settings::update(|s| {
                                        s.pane_gap = settings::PaneGap::ALL
                                            .get(i)
                                            .copied()
                                            .unwrap_or_default()
                                    });
                                    cx.refresh_windows();
                                }),
                            ),
                    )
                    .row(
                        Row::new("sidebar-fold", "Sidebar button")
                            .detail("Hides the sidebar, or folds it to a narrow rail of your tabs.")
                            .control(
                                Segmented::new(
                                    "sidebar-fold-segments",
                                    usize::from(s.sidebar_fold == settings::SidebarFold::Rail),
                                )
                                .item("Hide")
                                .item("Fold to rail")
                                .on_select(|i, _, cx| {
                                    settings::update(|s| {
                                        s.sidebar_fold = if i == 1 {
                                            settings::SidebarFold::Rail
                                        } else {
                                            settings::SidebarFold::Hide
                                        }
                                    });
                                    cx.refresh_windows();
                                }),
                            ),
                    ),
            )
            .child(
                Section::new("Tabs and Sidebar")
                    .row(
                        Row::new("tab-position", "Show tabs")
                            .detail(
                                "In the sidebar, under their session, or across the top of the \
                                 terminal (the sidebar then lists sessions). Also in \
                                 FerrumIDE's and FerrumEngineer's terminals.",
                            )
                            .control(
                                Segmented::new("tab-position-segments", tab_index)
                                    .icon_item(IconName::ThreadsSidebarLeftClosed, "Top")
                                    .icon_item(IconName::ThreadsSidebarLeftOpen, "Sidebar")
                                    .on_select(|i, _, cx| {
                                        settings::update(|s| {
                                            s.tab_position = if i == 1 {
                                                settings::TabPosition::Sidebar
                                            } else {
                                                settings::TabPosition::Top
                                            }
                                        });
                                        cx.refresh_windows();
                                    }),
                            ),
                    )
                    .row(switch_row(
                        "sidebar-agents",
                        "Show agents",
                        Some("The Agents section at the bottom of the sidebar."),
                        s.sidebar_agents,
                        |s, on| s.sidebar_agents = on,
                    ))
                    .row(switch_row(
                        "sidebar-hosts",
                        "Show machines",
                        Some("The machines you added (Settings › Machines), and their port forwards."),
                        s.sidebar_hosts,
                        |s, on| s.sidebar_hosts = on,
                    ))
                    .footnote("Right-click a tab for Icon and colour… to give it another icon."),
            )
            .child(
                Section::new("Font")
                    .row(
                        Row::new("font-family", "Font family")
                            .detail("Any installed monospace font.")
                            .control(div().w(px(240.)).child(self.font_family.clone())),
                    )
                    .row(
                        Row::new("font-size", "Font size")
                            .detail("⌘+ and ⌘− zoom from here; ⌘0 returns to it.")
                            .control(font_size),
                    ),
            )
            .child(
                Section::new("Cursor")
                    .row(cursor_preview(s.cursor_style, cx))
                    .row(
                        Row::new("cursor-style", "Cursor style").control(select(
                            "cursor-style-select",
                            &CursorStyle::ALL.map(CursorStyle::label),
                            style_index,
                            |i, _, cx| {
                                settings::update(|s| s.cursor_style = CursorStyle::ALL[i]);
                                cx.refresh_windows();
                            },
                            window,
                            cx,
                        )),
                    )
                    .row(
                        Row::new("cursor-blink", "Blink speed").control(select(
                            "cursor-blink-select",
                            &Blink::ALL.map(Blink::label),
                            blink_index,
                            |i, _, cx| {
                                settings::update(|s| s.cursor_blink = Blink::ALL[i]);
                                cx.refresh_windows();
                            },
                            window,
                            cx,
                        )),
                    )
                    .row(switch_row(
                        "force-cursor",
                        "Force style",
                        Some("Ignore programs asking for another cursor shape."),
                        s.force_cursor_style,
                        |s, on| s.force_cursor_style = on,
                    )),
            )
            .child(crate::settings_keyboard::option_key_section(cx))
            .child(
                Section::new("Selection").row(switch_row(
                    "copy-on-select",
                    "Copy on selection",
                    Some("Selected text goes to the clipboard when you release the mouse."),
                    s.copy_on_select,
                    |s, on| s.copy_on_select = on,
                )),
            )
            .child(
                Section::new("Scrollback and Bell")
                    .row(
                        Row::new("scrollback", "Scrollback")
                            .detail("Lines each new terminal keeps; ⌘F searches them.")
                            .control(select(
                                "scrollback-select",
                                &SCROLLBACK_LABELS,
                                scrollback_index,
                                |i, _, cx| {
                                    settings::update(|s| s.scrollback = SCROLLBACK[i]);
                                    cx.refresh_windows();
                                },
                                window,
                                cx,
                            )),
                    )
                    .row(
                        Row::new("bell", "Bell")
                            .detail("When a program rings the terminal bell.")
                            .control(select(
                                "bell-select",
                                &Bell::ALL.map(Bell::label),
                                bell_index,
                                |i, _, cx| {
                                    settings::update(|s| s.bell = Bell::ALL[i]);
                                    cx.refresh_windows();
                                },
                                window,
                                cx,
                            )),
                    ),
            )
            .child(
                Section::new("Tabs").row(switch_row(
                    "activity-in-tabs",
                    "Show activity in tabs",
                    Some("A tab shows ◐ working, ⚠ blocked, ✕ error or ✓ done for its agents."),
                    s.activity_in_tabs,
                    |s, on| s.activity_in_tabs = on,
                )),
            )
            .child(
                Section::new("Agents")
                    .row(
                        Row::new("fterm-skill", "fterm skill and status hooks")
                            .detail(
                                "Teaches Claude Code and Codex to open panes with `fterm`, and \
                                 adds Claude Code and Codex hooks that report working / blocked / done.",
                            )
                            .control(
                                Button::new("install-fterm-skill", "Install")
                                    .style(ButtonStyle::Subtle)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.hooks_message = Some(install_fterm_skill());
                                        cx.notify();
                                    })),
                            ),
                    )
                    .footnote(self.hooks_message.clone().unwrap_or_else(|| {
                        "Runs `fterm skill setup --hooks`; `fterm skill remove` undoes it.".into()
                    })),
            )
            .child(
                Section::new("Style")
                    .row(
                        Row::new("terminal-style", "Terminal style")
                            .detail(
                                "Warp: commands typed in an editor at the bottom, output growing \
                                 up from it, each command a card. Classic: the shell's own line, \
                                 output from the top. The switches below fine-tune it.",
                            )
                            .control(select(
                                "terminal-style-select",
                                &["Warp", "Classic"],
                                usize::from(!s.input_editor),
                                |i, _, cx| {
                                    let warp = i == 0;
                                    settings::update(|s| {
                                        s.input_editor = warp;
                                        s.output_from_bottom = warp;
                                        s.block_cards = warp;
                                    });
                                    cx.refresh_windows();
                                },
                                window,
                                cx,
                            )),
                    )
                    .row(switch_row(
                        "input-editor",
                        "Command editor",
                        Some(
                            "At a prompt, type commands in an editor at the bottom of the pane, \
                             as in Warp: select with Shift+arrows and the mouse, ⇧⏎ for a new \
                             line, ↑ for history; Tab hands the command to the shell to complete. \
                             Needs shell integration.",
                        ),
                        s.input_editor,
                        |s, on| s.input_editor = on,
                    ))
                    .row(switch_row(
                        "output-from-bottom",
                        "Output from the bottom",
                        Some(
                            "New output appears just above the editor and pushes older output \
                             up, as in Warp. Off: it starts at the top, as in a classic terminal.",
                        ),
                        s.output_from_bottom,
                        |s, on| s.output_from_bottom = on,
                    ))
                    .row(switch_row(
                        "block-cards",
                        "Commands as cards",
                        Some("Each command with its output on its own card; click one to select it."),
                        s.block_cards,
                        |s, on| s.block_cards = on,
                    ))
                    .row(switch_row(
                        "welcome-card",
                        "Welcome card",
                        Some("Shortcuts for a new terminal session above its first command."),
                        s.welcome_card,
                        |s, on| s.welcome_card = on,
                    ))
                    .row(switch_row(
                        "input-hints",
                        "Input hints",
                        Some("The key hints under the command editor (⏎ run, ⇧⏎ new line…)."),
                        s.input_hints,
                        |s, on| s.input_hints = on,
                    ))
                    .row(switch_row(
                        "status-line",
                        "Status line",
                        Some("Under the terminal: the folder (click to copy), the cursor, Open in an editor, ⌘P."),
                        s.status_line,
                        |s, on| s.status_line = on,
                    )),
            )
            .child(
                Section::new("Shell")
                    .row(
                        Row::new("startup", "Startup command")
                            .control(div().w(px(280.)).child(self.startup.clone())),
                    )
                    .row(switch_row(
                        "shell-integration",
                        "Shell integration",
                        Some(
                            "Marks each command in new zsh and fish shells, so its output, \
                             exit code, copy, hide and ⌘↑ / ⌘↓ work. For bash, add \
                             eval \"$(fterm shell-integration bash)\" to ~/.bashrc.",
                        ),
                        s.shell_integration,
                        |s, on| s.shell_integration = on,
                    ))
                    .footnote(
                        "Executable and arguments; quotes group arguments. Applies to new \
                         terminals, tabs and splits. SSH hosts use their own shell.",
                    ),
            )
            .child(
                Section::new("Config File")
                    .row(
                        Row::new("config-file", "config.toml")
                            .detail(
                                "Theme, font, cursor, scrollback, Option key, copy on selection \
                                 and bell as a plain file. Edits apply within a second; changes \
                                 here are written to it.",
                            )
                            .control(
                                Button::new("open-config", "Open")
                                    .style(ButtonStyle::Subtle)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.config_message = open_config();
                                        cx.notify();
                                    })),
                            ),
                    )
                    .footnote(self.config_message.clone().unwrap_or(config_path)),
            )
    }
}
