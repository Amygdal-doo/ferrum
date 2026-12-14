//! Default apps, drawn the same in every app's Settings › Default Apps and
//! in FerrumLauncher's Default apps view: an app's file types and links
//! grouped as in `ferrum_defaults::table`, who opens each now, "Make … default",
//! "Make default for all" and "Restore previous"; and the terminal and
//! editor Ferrum's own buttons use. The work is in `ferrum_defaults::ops`,
//! against the [`Handlers`] in [`DefaultsEnv`] (a mock in tests).

use std::path::PathBuf;
use std::rc::Rc;

use ferrum_defaults::ops::{self, Report, RowState};
use ferrum_defaults::{
    Associations, DefaultApps, EditorChoice, Handlers, Platform, TerminalChoice,
};
use gpui::{AnyElement, App, Global, IntoElement, ParentElement, SharedString, Styled, Window};

use crate::components::{
    Button, ButtonCommon, ButtonStyle, Clickable, Color, Disableable, Label, LabelCommon,
    LabelSize, h_flex,
};
use crate::settings::widgets::{Row, Section, select};

/// The system's handlers and the store (`~/.ferrum/default-apps.json`).
pub struct DefaultsEnv {
    pub handlers: Rc<dyn Handlers>,
    pub store: PathBuf,
}

impl Global for DefaultsEnv {}

impl Default for DefaultsEnv {
    fn default() -> Self {
        Self {
            handlers: Rc::from(ferrum_defaults::handlers::system()),
            store: ferrum_defaults::store::default_path()
                .unwrap_or_else(|| PathBuf::from(".ferrum").join(ferrum_defaults::store::FILE)),
        }
    }
}

/// Uses `handlers` and `store` instead of the system's (tests).
pub fn set_env(handlers: Rc<dyn Handlers>, store: PathBuf, cx: &mut App) {
    cx.set_global(DefaultsEnv { handlers, store });
}

fn env(cx: &mut App) -> (Rc<dyn Handlers>, PathBuf) {
    let env = cx.default_global::<DefaultsEnv>();
    (env.handlers.clone(), env.store.clone())
}

/// Makes `app` the default for `rows` (all when `None`), tells the user
/// and redraws (again a moment later: macOS applies changes after asking).
pub fn make_default(app: &'static Associations, rows: Option<&[&str]>, cx: &mut App) -> Report {
    let (handlers, store) = env(cx);
    let report = ops::make_default(app, rows, handlers.as_ref(), &store);
    finish(app, "Default apps", &report, cx);
    report
}

/// Puts back what `app` replaced.
pub fn restore(app: &'static Associations, cx: &mut App) -> Report {
    let (handlers, store) = env(cx);
    let report = ops::restore(app, handlers.as_ref(), &store);
    finish(app, "Restored previous defaults", &report, cx);
    report
}

fn finish(app: &Associations, title: &str, report: &Report, cx: &mut App) {
    crate::notify::notify("settings", title, report.summary(app.name), cx);
    cx.refresh_windows();
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(std::time::Duration::from_millis(1200))
            .await;
        cx.update(|cx| cx.refresh_windows());
    })
    .detach();
}

/// Every change "Make Ferrum my default for everything" would make, for
/// the given apps: (app, change).
pub fn plan_all(
    apps: &[&'static Associations],
    cx: &mut App,
) -> Vec<(&'static Associations, ops::Change)> {
    let (handlers, _) = env(cx);
    apps.iter()
        .flat_map(|app| {
            ops::plan(app, None, handlers.as_ref())
                .into_iter()
                .map(move |change| (*app, change))
        })
        .collect()
}

fn state_label(state: &RowState, platform: Platform) -> (String, Color) {
    match state {
        RowState::Ours => ("Default".to_owned(), Color::Success),
        RowState::Other(name) => (format!("Now: {name}"), Color::Muted),
        RowState::Unknown if platform == Platform::Windows => {
            ("Set in Windows Settings".to_owned(), Color::Muted)
        }
        RowState::Unknown => ("No default".to_owned(), Color::Muted),
    }
}

/// The sections for `app`: one per group, each row with its state and a
/// "Make … default" button, then "Make default for all" / "Restore
/// previous".
pub fn app_sections(app: &'static Associations, cx: &mut App) -> Vec<AnyElement> {
    let (handlers, store) = env(cx);
    let platform = handlers.platform();
    let rows = ops::rows(app, handlers.as_ref());
    let id = app.app_id;
    let mut out = Vec::new();
    let mut groups: Vec<&str> = Vec::new();
    for row in &rows {
        if !groups.contains(&row.group) {
            groups.push(row.group);
        }
    }
    for group in groups {
        let mut section = Section::new(group);
        for row in rows.iter().filter(|r| r.group == group) {
            let control = if row.settable {
                let state = ops::row_state(app, row, handlers.as_ref());
                let (text, color) = state_label(&state, platform);
                let row_id = row.id.clone();
                h_flex()
                    .gap_2()
                    .child(Label::new(text).size(LabelSize::Small).color(color))
                    .child(
                        Button::new(
                            SharedString::from(format!("{id}-{}-make", row.id)),
                            format!("Make {} default", app.name),
                        )
                        .style(ButtonStyle::Subtle)
                        .disabled(state == RowState::Ours)
                        .on_click(move |_, _, cx| {
                            make_default(app, Some(&[row_id.as_str()]), cx);
                        }),
                    )
                    .into_any_element()
            } else {
                Label::new(match platform {
                    Platform::MacOs => "In Finder's Open With",
                    _ => "In Open With",
                })
                .size(LabelSize::Small)
                .color(Color::Muted)
                .into_any_element()
            };
            section = section.row(
                Row::new(
                    SharedString::from(format!("{id}-{}", row.id)),
                    row.title.clone(),
                )
                .detail(row.detail.clone())
                .control(control),
            );
        }
        out.push(section.into_any_element());
    }
    let can_restore = ops::can_restore(app, &store);
    let bulk = Section::new(format!("{} for everything above", app.name))
        .row(
            Row::new(
                SharedString::from(format!("{id}-all")),
                format!("Make {} the default", app.name),
            )
            .detail(match platform {
                Platform::MacOs => "macOS may ask you to confirm some of the changes.",
                Platform::Windows => {
                    "Windows lets only you choose defaults: this opens Settings › Default apps."
                }
                Platform::Linux => "Sets them with xdg-mime.",
            })
            .control(
                Button::new(
                    SharedString::from(format!("{id}-all-button")),
                    "Make default for all",
                )
                .style(ButtonStyle::Filled)
                .on_click(move |_, _, cx| {
                    make_default(app, None, cx);
                }),
            ),
        )
        .row(
            Row::new(
                SharedString::from(format!("{id}-restore")),
                "Restore previous",
            )
            .detail("Gives each type back to the app that opened it before.")
            .control(
                Button::new(
                    SharedString::from(format!("{id}-restore-button")),
                    "Restore",
                )
                .style(ButtonStyle::Subtle)
                .disabled(!can_restore)
                .on_click(move |_, _, cx| {
                    restore(app, cx);
                }),
            ),
        );
    out.push(bulk.into_any_element());
    out
}

fn save_preference(cx: &mut App, change: impl FnOnce(&mut DefaultApps)) {
    let (_, store) = env(cx);
    let mut prefs = DefaultApps::load(&store);
    change(&mut prefs);
    if let Err(e) = prefs.save(&store) {
        crate::notify::notify(
            "settings",
            "Default apps",
            format!("Could not save: {e}"),
            cx,
        );
    }
    cx.refresh_windows();
}

/// The terminal and editor Ferrum's "Open in terminal / editor" buttons use.
pub fn preferences_section(window: &mut Window, cx: &mut App) -> AnyElement {
    let (_, store) = env(cx);
    let prefs = DefaultApps::load(&store);
    let terminal = prefs.terminal.unwrap_or_default();
    let editor = prefs.editor.unwrap_or_default();
    let terminals = TerminalChoice::ALL.map(TerminalChoice::label);
    let editors = EditorChoice::ALL.map(EditorChoice::label);
    let terminal_index = TerminalChoice::ALL
        .iter()
        .position(|c| *c == terminal)
        .unwrap_or(0);
    let editor_index = EditorChoice::ALL
        .iter()
        .position(|c| *c == editor)
        .unwrap_or(0);
    Section::new("Inside Ferrum")
        .detail("What the Open in terminal and Open in editor buttons of every Ferrum app use.")
        .row(Row::new("preferred-terminal", "Terminal").control(select(
            "preferred-terminal-select",
            &terminals,
            terminal_index,
            |i, _, cx| save_preference(cx, |p| p.terminal = TerminalChoice::ALL.get(i).copied()),
            window,
            cx,
        )))
        .row(Row::new("preferred-editor", "Editor").control(select(
            "preferred-editor-select",
            &editors,
            editor_index,
            |i, _, cx| save_preference(cx, |p| p.editor = EditorChoice::ALL.get(i).copied()),
            window,
            cx,
        )))
        .into_any_element()
}
