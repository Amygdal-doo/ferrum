//! Bridges the editor's token theme to the GPUI/`ui` theme so the window
//! chrome (panels, tabs, buttons, inputs, terminal) follows the active
//! theme and the user's overrides. The `ui` theme is app-wide while each
//! window has its own profile: a window puts its profile's in place as it
//! starts drawing ([`for_window`]), from a cache of the converted themes.

use std::sync::Arc;

use ferrum_ui::appearance::{AppearancePrefs, Backdrop};
use ferrum_ui::theme::{ActiveTheme, Appearance, GlobalTheme};
use ferrumeditor_core::theme::{Color, Theme};
use gpui::{App, Global, Hsla, Rgba, WindowId};

/// A window chrome theme.
type UiTheme = Arc<ferrum_ui::theme::Theme>;

/// The `ui` themes made from the editor themes in use (with the backdrop
/// their interface style set), by editor theme.
#[derive(Default)]
struct Converted(Vec<(Arc<Theme>, UiTheme, Backdrop)>);

impl Global for Converted {}

pub fn hsla(color: Color) -> Hsla {
    Rgba {
        r: f32::from(color.r) / 255.0,
        g: f32::from(color.g) / 255.0,
        b: f32::from(color.b) / 255.0,
        a: f32::from(color.a) / 255.0,
    }
    .into()
}

/// A UI token as GPUI colour.
pub fn ui(theme: &Theme, token: &str) -> Hsla {
    hsla(theme.ui(token))
}

/// Makes `theme` the window chrome's theme and repaints every window.
pub fn apply(theme: &Arc<Theme>, cx: &mut App) {
    let (ui, backdrop) = convert(theme, cx);
    remember(theme, &ui, backdrop, cx);
    cx.set_global(backdrop);
    GlobalTheme::update_theme(cx, ui);
    cx.refresh_windows();
}

/// Window `id` starts drawing: its profile's theme becomes the chrome's
/// (no repaint: the window is drawing already).
pub fn for_window(id: WindowId, cx: &mut App) {
    crate::settings::begin_draw(id, cx);
    let theme = crate::settings::in_window(Some(id), cx).theme.clone();
    let known = cx.try_global::<Converted>().and_then(|c| {
        c.0.iter()
            .find(|(t, ..)| Arc::ptr_eq(t, &theme))
            .map(|(_, ui, backdrop)| (ui.clone(), *backdrop))
    });
    let (ui, backdrop) = match known {
        Some(known) => known,
        None => {
            let (ui, backdrop) = convert(&theme, cx);
            remember(&theme, &ui, backdrop, cx);
            (ui, backdrop)
        }
    };
    if !Arc::ptr_eq(cx.theme(), &ui) {
        cx.set_global(backdrop);
        GlobalTheme::update_theme(cx, ui);
    }
}

/// Keeps `ui` for `theme`, forgetting themes nothing else holds.
fn remember(theme: &Arc<Theme>, ui: &UiTheme, backdrop: Backdrop, cx: &mut App) {
    let list = &mut cx.default_global::<Converted>().0;
    list.retain(|(t, ..)| !Arc::ptr_eq(t, theme) && Arc::strong_count(t) > 1);
    list.push((theme.clone(), ui.clone(), backdrop));
}

/// The `ui` theme for `theme` (on the current one's fonts and sizes) and
/// the backdrop of the interface style.
fn convert(theme: &Theme, cx: &mut App) -> (UiTheme, Backdrop) {
    let mut base = (**cx.theme()).clone();
    let t = |token: &str| ui(theme, token);
    base.appearance = if theme.dark {
        Appearance::Dark
    } else {
        Appearance::Light
    };
    base.name = theme.name.clone().into();
    let c = &mut base.styles.colors;
    c.background = t("background");
    c.surface_background = t("panel");
    c.elevated_surface_background = t("surface");
    c.panel_background = t("panel");
    c.editor_background = t("editor");
    c.editor_foreground = t("text");
    c.editor_gutter_background = t("gutter");
    c.editor_line_number = t("line_number");
    c.editor_active_line_number = t("line_number_active");
    c.editor_active_line_background = t("current_line");
    c.toolbar_background = t("editor");
    c.text = t("text");
    c.text_muted = t("text_muted");
    c.text_placeholder = t("text_placeholder");
    c.text_disabled = t("text_placeholder");
    c.text_accent = t("accent");
    c.icon = t("text_muted");
    c.icon_muted = t("text_placeholder");
    c.icon_accent = t("accent");
    c.border = t("border");
    c.border_variant = t("border");
    c.border_focused = t("border_focused");
    c.border_selected = t("accent");
    c.panel_focused_border = t("border_focused");
    c.pane_focused_border = t("border_focused");
    c.element_background = t("element_hover");
    c.element_hover = t("element_hover");
    c.element_active = t("element_selected");
    c.element_selected = t("element_selected");
    c.ghost_element_hover = t("element_hover");
    c.ghost_element_active = t("element_selected");
    c.ghost_element_selected = t("element_selected");
    c.title_bar_background = t("title_bar");
    c.title_bar_inactive_background = t("title_bar");
    c.status_bar_background = t("status_bar");
    c.tab_bar_background = t("tab_bar");
    c.tab_active_background = t("tab_active");
    c.tab_inactive_background = t("tab_inactive");
    c.scrollbar_thumb_background = t("scrollbar");
    c.search_match_background = t("find_match");
    c.version_control_added = t("git_added");
    c.version_control_modified = t("git_modified");
    c.version_control_deleted = t("git_deleted");
    c.element_selection_background = t("selection");
    let term = |token: &str| hsla(theme.terminal(token));
    c.terminal_background = term("background");
    c.terminal_ansi_background = term("background");
    c.terminal_foreground = term("foreground");
    c.terminal_bright_foreground = term("bright_white");
    c.terminal_ansi_black = term("black");
    c.terminal_ansi_red = term("red");
    c.terminal_ansi_green = term("green");
    c.terminal_ansi_yellow = term("yellow");
    c.terminal_ansi_blue = term("blue");
    c.terminal_ansi_magenta = term("magenta");
    c.terminal_ansi_cyan = term("cyan");
    c.terminal_ansi_white = term("white");
    c.terminal_ansi_bright_black = term("bright_black");
    c.terminal_ansi_bright_red = term("bright_red");
    c.terminal_ansi_bright_green = term("bright_green");
    c.terminal_ansi_bright_yellow = term("bright_yellow");
    c.terminal_ansi_bright_blue = term("bright_blue");
    c.terminal_ansi_bright_magenta = term("bright_magenta");
    c.terminal_ansi_bright_cyan = term("bright_cyan");
    c.terminal_ansi_bright_white = term("bright_white");
    let status = &mut base.styles.status;
    status.error = t("error");
    status.warning = t("warning");
    status.success = t("success");
    if let Some(player) = base.styles.player.0.first_mut() {
        player.cursor = t("cursor");
        player.selection = t("selection");
    }
    // Keep text readable whatever the token theme says, and rebuild the
    // status tints for this theme's background.
    base.make_legible();
    // Solid / Gradient / Glass from Settings › Interface (it sets the
    // backdrop).
    ferrum_ui::appearance::stylize(&mut base, cx);
    let backdrop = ferrum_ui::appearance::backdrop(cx);
    (Arc::new(base), backdrop)
}

/// Follows the suite's appearance (Settings › Interface / Themes) unless
/// the user configured another editor theme: Ferrum Dark / Light map to the
/// editor's own built-ins, any other built-in theme is converted into an
/// editor theme so the buffer, tree and tabs match the rest of the suite.
/// Every loaded profile with a default editor theme follows.
pub fn follow_appearance(prefs: &AppearancePrefs, appearance: Appearance, cx: &mut App) {
    let preset = prefs.preset(appearance);
    let builtin = if appearance.is_light() {
        "ferrum-light"
    } else {
        "ferrum-dark"
    };
    let mut followed = false;
    for settings in crate::settings::all_mut(cx) {
        if !matches!(
            settings.config.theme.as_str(),
            "ferrum-dark" | "ferrum-light"
        ) {
            continue;
        }
        if preset.id == builtin {
            settings.set_theme(builtin);
        } else {
            settings.theme = Arc::new(editor_theme_from(&preset.theme()));
        }
        followed = true;
    }
    if followed {
        let theme = crate::settings::current(cx).theme.clone();
        apply(&theme, cx);
    }
}

fn color(c: Hsla) -> Color {
    let rgba = Rgba::from(c);
    let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    Color {
        r: byte(rgba.r),
        g: byte(rgba.g),
        b: byte(rgba.b),
        a: byte(rgba.a),
    }
}

/// An editor token theme with the UI and terminal colours of a `ferrum-ui`
/// theme; syntax colours come from the editor's built-in of the same
/// appearance.
pub fn editor_theme_from(source: &ferrum_ui::theme::Theme) -> Theme {
    use ferrumeditor_core::theme::Section::{Terminal, Ui};
    let dark = !source.appearance.is_light();
    let mut theme = Theme::base(source.name.as_ref(), dark);
    let c = source.colors();
    let s = source.status();
    for (token, value) in [
        ("background", c.background),
        ("panel", c.panel_background),
        ("surface", c.elevated_surface_background),
        ("editor", c.editor_background),
        ("gutter", c.editor_gutter_background),
        ("border", c.border),
        ("border_focused", c.border_focused),
        ("text", c.text),
        ("text_muted", c.text_muted),
        ("text_placeholder", c.text_placeholder),
        ("accent", c.text_accent),
        ("element_hover", c.element_hover),
        ("element_selected", c.element_selected),
        ("tab_active", c.tab_active_background),
        ("tab_inactive", c.tab_inactive_background),
        ("tab_bar", c.tab_bar_background),
        ("status_bar", c.status_bar_background),
        ("title_bar", c.title_bar_background),
        ("selection", c.text_accent.opacity(0.22)),
        ("cursor", c.text_accent),
        ("current_line", c.editor_active_line_background),
        ("line_number", c.editor_line_number),
        ("line_number_active", c.editor_active_line_number),
        ("git_added", c.version_control_added),
        ("git_modified", c.version_control_modified),
        ("git_deleted", c.version_control_deleted),
        ("error", s.error),
        ("warning", s.warning),
        ("success", s.success),
    ] {
        theme.set(Ui, token, color(value));
    }
    for (token, value) in [
        ("background", c.terminal_background),
        ("foreground", c.terminal_foreground),
        ("black", c.terminal_ansi_black),
        ("red", c.terminal_ansi_red),
        ("green", c.terminal_ansi_green),
        ("yellow", c.terminal_ansi_yellow),
        ("blue", c.terminal_ansi_blue),
        ("magenta", c.terminal_ansi_magenta),
        ("cyan", c.terminal_ansi_cyan),
        ("white", c.terminal_ansi_white),
        ("bright_black", c.terminal_ansi_bright_black),
        ("bright_red", c.terminal_ansi_bright_red),
        ("bright_green", c.terminal_ansi_bright_green),
        ("bright_yellow", c.terminal_ansi_bright_yellow),
        ("bright_blue", c.terminal_ansi_bright_blue),
        ("bright_magenta", c.terminal_ansi_bright_magenta),
        ("bright_cyan", c.terminal_ansi_bright_cyan),
        ("bright_white", c.terminal_ansi_bright_white),
    ] {
        theme.set(Terminal, token, color(value));
    }
    theme
}
