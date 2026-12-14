//! Per-window profiles: every window shows the settings of its own
//! profile. [`WindowProfiles`] keeps the [`Settings`] of each profile some
//! window uses (one copy per profile, shared by its windows) and which
//! window uses which; [`of`] reads a window's settings. A new window takes
//! the profile of the window it was opened from; a profile no window uses
//! any more is dropped (the last one is kept while no window is open).
//!
//! Code without a window at hand (the language servers' store, helpers
//! called while a view draws, the Keymap and Extensions pages' own
//! methods) reads [`current`]: the window being drawn, else the most
//! recently focused window. Editors and workspaces know their window, so
//! they read theirs. GPUI's key bindings and menus are app-wide: they
//! follow the focused window's profile, applied again when focus moves to
//! a window on another profile. The `ferrum_ui` theme of the window chrome
//! is app-wide too; each window puts its own in place as it draws (see
//! `theme_apply::for_window`).

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};

use gpui::{App, Global, Window, WindowId};

use super::Settings;

pub struct WindowProfiles {
    /// The settings of each profile in use, by profile name.
    profiles: BTreeMap<String, Settings>,
    /// Each window's profile.
    windows: HashMap<WindowId, String>,
    /// The most recently focused window.
    focused: Cell<Option<WindowId>>,
    /// The window drawing right now (see [`begin_draw`]).
    drawing: Cell<Option<WindowId>>,
    /// The profile whose key bindings and menus are installed.
    keymap: Option<String>,
}

impl Global for WindowProfiles {}

/// A window's id.
pub fn window_id(window: &Window) -> WindowId {
    window.window_handle().window_id()
}

/// Makes `settings` the only profile loaded (at launch and in tests); the
/// windows opened next use it.
pub fn install(settings: Settings, cx: &mut App) {
    let name = settings.profile.clone();
    let mut profiles = BTreeMap::new();
    profiles.insert(name.clone(), settings);
    cx.set_global(WindowProfiles {
        profiles,
        windows: HashMap::new(),
        focused: Cell::new(None),
        drawing: Cell::new(None),
        keymap: Some(name),
    });
    cx.on_window_closed(|cx, id| {
        if cx.has_global::<WindowProfiles>() {
            cx.global_mut::<WindowProfiles>().close(id);
        }
    })
    .detach();
}

/// The settings of `window`'s profile.
pub fn of<'a>(window: &Window, cx: &'a App) -> &'a Settings {
    in_window(Some(window_id(window)), cx)
}

/// [`of`], to change (every window on the profile sees the change).
pub fn of_mut<'a>(window: &Window, cx: &'a mut App) -> &'a mut Settings {
    in_window_mut(Some(window_id(window)), cx)
}

/// The settings of the window `id` ([`current`] for `None` or a window
/// without a profile).
pub fn in_window(id: Option<WindowId>, cx: &App) -> &Settings {
    cx.global::<WindowProfiles>().settings(id)
}

pub fn in_window_mut(id: Option<WindowId>, cx: &mut App) -> &mut Settings {
    let profiles = cx.global_mut::<WindowProfiles>();
    let name = profiles.name(id).to_string();
    profiles.profiles.get_mut(&name).expect("a loaded profile")
}

/// The settings of the window being drawn, else of the most recently
/// focused window: for code without a window (see the module doc).
pub fn current(cx: &App) -> &Settings {
    in_window(None, cx)
}

pub fn current_mut(cx: &mut App) -> &mut Settings {
    in_window_mut(None, cx)
}

impl WindowProfiles {
    /// The profile of window `id`, else of the window drawing, else of the
    /// most recently focused one, else any loaded.
    fn name(&self, id: Option<WindowId>) -> &str {
        [id, self.drawing.get(), self.focused.get()]
            .into_iter()
            .flatten()
            .find_map(|id| self.windows.get(&id))
            .filter(|name| self.profiles.contains_key(*name))
            .or_else(|| self.profiles.keys().next())
            .map_or("", String::as_str)
    }

    fn settings(&self, id: Option<WindowId>) -> &Settings {
        self.profiles
            .get(self.name(id))
            .expect("WindowProfiles always has a profile")
    }

    /// The loaded profile called `name` (any case), if any.
    fn loaded_key(&self, name: &str) -> Option<String> {
        self.profiles
            .keys()
            .find(|key| key.eq_ignore_ascii_case(name))
            .cloned()
    }

    /// Drops the profiles no window uses; with no window left, `keep`
    /// (or one of them) stays.
    fn prune(&mut self, keep: Option<&str>) {
        let windows = &self.windows;
        let keep = keep.filter(|_| windows.is_empty());
        self.profiles
            .retain(|name, _| windows.values().any(|n| n == name) || keep == Some(name.as_str()));
    }

    fn close(&mut self, id: WindowId) {
        let Some(name) = self.windows.remove(&id) else {
            return;
        };
        if self.focused.get() == Some(id) {
            self.focused.set(self.windows.keys().next().copied());
        }
        self.prune(Some(&name));
    }
}

/// Gives window `id` a profile (the current one: the window it was opened
/// from) unless it has one, and makes it the focused window.
pub fn register(id: WindowId, cx: &mut App) {
    let profiles = cx.global_mut::<WindowProfiles>();
    if !profiles.windows.contains_key(&id) {
        let name = profiles.name(None).to_string();
        profiles.windows.insert(id, name);
    }
    profiles.focused.set(Some(id));
}

/// Gives window `id` the loaded profile `name`; false when it isn't loaded.
pub fn assign(id: WindowId, name: &str, cx: &mut App) -> bool {
    let profiles = cx.global_mut::<WindowProfiles>();
    let Some(key) = profiles.loaded_key(name) else {
        return false;
    };
    profiles.windows.insert(id, key);
    profiles.prune(None);
    true
}

/// Loads `settings` as its profile (replacing that profile's settings
/// when loaded) and gives it to the windows `ids`.
pub fn assign_loaded(ids: &[WindowId], settings: Settings, cx: &mut App) {
    let profiles = cx.global_mut::<WindowProfiles>();
    let key = profiles
        .loaded_key(&settings.profile)
        .unwrap_or_else(|| settings.profile.clone());
    let only = profiles.windows.is_empty();
    profiles.profiles.insert(key.clone(), settings);
    for id in ids {
        profiles.windows.insert(*id, key.clone());
    }
    profiles.prune(only.then_some(key.as_str()));
}

/// The settings of the loaded profile `name`.
pub fn loaded<'a>(name: &str, cx: &'a App) -> Option<&'a Settings> {
    let profiles = cx.global::<WindowProfiles>();
    profiles
        .loaded_key(name)
        .and_then(|key| profiles.profiles.get(&key))
}

/// Every loaded profile's settings.
pub fn all_mut(cx: &mut App) -> impl Iterator<Item = &mut Settings> {
    cx.global_mut::<WindowProfiles>().profiles.values_mut()
}

/// The names of the loaded profiles.
pub fn loaded_names(cx: &App) -> Vec<String> {
    cx.global::<WindowProfiles>()
        .profiles
        .keys()
        .cloned()
        .collect()
}

/// The windows on the profile `name`.
pub fn windows_on(name: &str, cx: &App) -> Vec<WindowId> {
    cx.global::<WindowProfiles>()
        .windows
        .iter()
        .filter(|(_, n)| n.eq_ignore_ascii_case(name))
        .map(|(id, _)| *id)
        .collect()
}

/// Window `id` got the focus. True when its profile's key bindings and
/// menus are not the ones installed (see [`keymap_installed`]).
pub fn focus(id: WindowId, cx: &App) -> bool {
    let profiles = cx.global::<WindowProfiles>();
    profiles.focused.set(Some(id));
    profiles
        .windows
        .get(&id)
        .is_some_and(|name| profiles.keymap.as_ref() != Some(name))
}

/// Whether window `id` is the most recently focused one.
pub fn is_focused(id: WindowId, cx: &App) -> bool {
    cx.global::<WindowProfiles>().focused.get() == Some(id)
}

/// Records that `name`'s key bindings and menus are the installed ones.
pub fn keymap_installed(name: &str, cx: &mut App) {
    cx.global_mut::<WindowProfiles>().keymap = Some(name.to_string());
}

/// Window `id` starts drawing: code without a window reads its settings
/// until the frame is done.
pub fn begin_draw(id: WindowId, cx: &mut App) {
    let profiles = cx.global::<WindowProfiles>();
    if profiles.drawing.replace(Some(id)) != Some(id) {
        cx.defer(move |cx| {
            if let Some(profiles) = cx.try_global::<WindowProfiles>()
                && profiles.drawing.get() == Some(id)
            {
                profiles.drawing.set(None);
            }
        });
    }
}
