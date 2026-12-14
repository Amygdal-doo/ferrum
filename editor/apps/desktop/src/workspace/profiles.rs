//! *Profiles:* commands: switch the app-wide profile (config, keymap,
//! snippets and theme files, see `ferrumeditor_core::profiles`), make,
//! rename, delete, export and import them, and bring VS Code's profiles
//! over. The active profile is kept in the session; every window follows
//! a switch.

use ferrum_ui::prelude::*;
use ferrum_ui::{TextInput, TextInputEvent};
use ferrumeditor_core::paths::UserFiles;
use ferrumeditor_core::profiles::{self, DEFAULT_PROFILE, EXPORT_EXTENSION};
use ferrumeditor_core::vscode_import::{self, profiles as vscode_profiles};

use super::dialogs::DialogKind;
use super::{Dialog, Workspace};
use crate::picker::{PickerItem, PickerKind};
use crate::settings::{MAC, Settings};

/// Separates a profile picker payload's action from its argument.
const SEP: char = '\u{1f}';

/// What a profile name dialog does.
pub enum ProfileDialog {
    NewEmpty,
    NewFromCurrent,
    Rename(String),
}

impl ProfileDialog {
    pub fn title(&self) -> &'static str {
        match self {
            Self::NewEmpty => "New Empty Profile",
            Self::NewFromCurrent => "New Profile from Current",
            Self::Rename(_) => "Rename Profile",
        }
    }

    pub fn action(&self) -> &'static str {
        match self {
            Self::Rename(_) => "Rename",
            _ => "Create",
        }
    }
}

/// What picking a profile does.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Switch,
    Rename,
    Delete,
    Export,
    VsCode,
}

impl Action {
    fn id(self) -> &'static str {
        match self {
            Self::Switch => "switch",
            Self::Rename => "rename",
            Self::Delete => "delete",
            Self::Export => "export",
            Self::VsCode => "vscode",
        }
    }

    fn from_id(id: &str) -> Option<Self> {
        [
            Self::Switch,
            Self::Rename,
            Self::Delete,
            Self::Export,
            Self::VsCode,
        ]
        .into_iter()
        .find(|a| a.id() == id)
    }

    fn placeholder(self) -> &'static str {
        match self {
            Self::Switch => "Switch to profile…",
            Self::Rename => "Rename profile…",
            Self::Delete => "Delete profile…",
            Self::Export => "Export profile…",
            Self::VsCode => "Import VS Code profile…",
        }
    }
}

impl Workspace {
    /// The editor folder's files, or a notice that there is none.
    fn profile_root(&mut self, cx: &mut Context<Self>) -> Option<UserFiles> {
        let root = cx.global::<Settings>().root_files.clone();
        if root.is_none() {
            self.error("No home folder: profiles need ~/.ferrum/editor", cx);
        }
        root
    }

    /// Makes `name` the app's profile: reloads its settings (writing any
    /// missing file), applies them in every window, watches its folders
    /// and records it in the session.
    pub fn switch_profile(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let next = cx.global::<Settings>().with_profile(name);
        let done = format!("Profile: {}", next.profile);
        self.apply_new_settings(next, &done, cx);
        self.start_watcher(window, cx);
        Self::save_session_profile(cx);
        let me = cx.entity_id();
        cx.defer(move |cx| {
            for (handle, workspace) in crate::windows::all(cx) {
                if workspace.entity_id() == me {
                    continue;
                }
                handle
                    .update(cx, |_, window, cx| {
                        workspace.update(cx, |w, cx| w.follow_profile_switch(window, cx))
                    })
                    .ok();
            }
        });
    }

    /// Another window switched profiles: apply the new settings here.
    fn follow_profile_switch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for editor in self.all_editors() {
            editor.update(cx, |e, cx| e.apply_settings(cx));
        }
        self.refresh_trust(cx);
        self.start_watcher(window, cx);
        cx.notify();
    }

    /// Opens the profile picker for one of the actions.
    fn profile_picker(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let items = match action {
            Action::VsCode => self.vscode_profile_items(cx),
            _ => self.profile_items(action, cx),
        };
        if items.is_empty() {
            return;
        }
        self.location_items = items;
        self.toggle_picker(PickerKind::Profiles, window, cx);
    }

    fn profile_items(&mut self, action: Action, cx: &mut Context<Self>) -> Vec<PickerItem> {
        let Some(root) = self.profile_root(cx) else {
            return Vec::new();
        };
        let active = cx.global::<Settings>().profile.clone();
        let with_default = matches!(action, Action::Switch | Action::Export);
        let mut names: Vec<String> = with_default
            .then(|| DEFAULT_PROFILE.to_string())
            .into_iter()
            .chain(profiles::list(&root).into_iter().map(|p| p.name))
            .collect();
        if action == Action::Switch {
            names.retain(|n| *n != active);
        }
        if names.is_empty() {
            let message = match action {
                Action::Switch => "No other profile: Profiles: New Empty… makes one",
                _ => "No profiles yet: Profiles: New Empty… makes one",
            };
            self.info(message, cx);
        }
        names
            .into_iter()
            .map(|name| {
                let detail = if name == active { "active" } else { "" };
                let payload = format!("{}{SEP}{name}", action.id());
                PickerItem::new(name, detail, payload)
            })
            .collect()
    }

    /// The profiles of every VS Code-like editor found.
    fn vscode_profile_items(&mut self, cx: &mut Context<Self>) -> Vec<PickerItem> {
        let Some(home) = self.vscode_home.clone().or_else(vscode_import::home) else {
            self.error("No home folder to look for VS Code in", cx);
            return Vec::new();
        };
        let mut items = Vec::new();
        for (s, source) in vscode_import::sources(&home).iter().enumerate() {
            for (p, profile) in vscode_profiles::list(&source.user_dir).iter().enumerate() {
                let payload = format!("{}{SEP}{s}{SEP}{p}", Action::VsCode.id());
                items.push(PickerItem::new(profile.name.clone(), source.app, payload));
            }
        }
        if items.is_empty() {
            self.info(
                "No VS Code, Cursor, VSCodium or Windsurf profiles found",
                cx,
            );
        }
        items
    }

    pub(super) fn profile_picker_placeholder(items: &[PickerItem]) -> &'static str {
        items
            .first()
            .and_then(|item| item.payload.split(SEP).next())
            .and_then(Action::from_id)
            .map_or("Pick a profile…", Action::placeholder)
    }

    /// A row of the profile picker was confirmed.
    pub(super) fn profile_payload(
        &mut self,
        payload: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut parts = payload.split(SEP);
        let Some(action) = parts.next().and_then(Action::from_id) else {
            return;
        };
        let Some(name) = parts.next().map(str::to_string) else {
            return;
        };
        match action {
            Action::Switch => self.switch_profile(&name, window, cx),
            Action::Rename => {
                if self.refuse_active(&name, "renaming", cx) {
                    return;
                }
                self.open_profile_dialog(ProfileDialog::Rename(name), window, cx);
            }
            Action::Delete => self.delete_profile(&name, window, cx),
            Action::Export => self.export_profile_dialog(&name, window, cx),
            Action::VsCode => {
                let index = parts.next().and_then(|p| p.parse::<usize>().ok());
                if let (Ok(source), Some(index)) = (name.parse::<usize>(), index) {
                    self.import_vscode_profile(source, index, cx);
                }
            }
        }
    }

    /// The active profile can't be renamed or deleted: switch first.
    fn refuse_active(&mut self, name: &str, doing: &str, cx: &mut Context<Self>) -> bool {
        let active = cx.global::<Settings>().profile.clone();
        let refuse = active.eq_ignore_ascii_case(name);
        if refuse {
            self.error(
                format!("“{active}” is the active profile: switch to another before {doing} it"),
                cx,
            );
        }
        refuse
    }

    fn open_profile_dialog(
        &mut self,
        kind: ProfileDialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let initial = match &kind {
            ProfileDialog::Rename(name) => name.clone(),
            _ => String::new(),
        };
        let input = cx.new(|cx| TextInput::new(window, cx).with_text(initial.clone()));
        input.update(cx, |input, cx| {
            input.select_range(0..initial.len(), cx);
            input.focus(window, cx);
        });
        let subscription =
            cx.subscribe_in(&input, window, |this: &mut Self, _, event, window, cx| {
                if *event == TextInputEvent::Submit {
                    this.submit_dialog(window, cx);
                }
            });
        self.dialog = Some(Dialog::Input {
            kind: DialogKind::Profile(kind),
            input,
            _subscription: subscription,
        });
        cx.notify();
    }

    /// The name dialog's OK: makes or renames the profile. New profiles
    /// become the active one. False keeps the dialog open.
    pub(super) fn submit_profile_dialog(
        &mut self,
        kind: &ProfileDialog,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(root) = self.profile_root(cx) else {
            return true;
        };
        let commands = cx.global::<Settings>().commands.clone();
        let current = cx.global::<Settings>().files.clone();
        let result = match kind {
            ProfileDialog::NewEmpty => profiles::create_empty(&root, name, &commands, MAC),
            ProfileDialog::NewFromCurrent => {
                profiles::create_from(&root, current.as_ref().unwrap_or(&root), name)
            }
            ProfileDialog::Rename(old) => profiles::rename(&root, old, name),
        };
        match result {
            Ok(profile) => {
                self.dialog = None;
                if matches!(kind, ProfileDialog::Rename(_)) {
                    self.info(format!("Renamed the profile to “{}”", profile.name), cx);
                    self.focus_active(window, cx);
                } else {
                    self.switch_profile(&profile.name, window, cx);
                    self.focus_active(window, cx);
                }
                true
            }
            Err(error) => {
                self.error(error.to_string(), cx);
                false
            }
        }
    }

    fn delete_profile(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.refuse_active(name, "deleting", cx) {
            return;
        }
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            &format!("Delete the profile “{name}”?"),
            Some("Its config, keymap, snippets and theme files are deleted."),
            &["Delete", "Cancel"],
            cx,
        );
        let name = name.to_string();
        cx.spawn_in(window, async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            this.update(cx, |this, cx| this.delete_profile_now(&name, cx))
                .ok();
        })
        .detach();
    }

    /// Deletes `name` (never the active profile).
    pub fn delete_profile_now(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.refuse_active(name, "deleting", cx) {
            return;
        }
        let Some(root) = self.profile_root(cx) else {
            return;
        };
        match profiles::delete(&root, name) {
            Ok(()) => self.info(format!("Deleted the profile “{name}”"), cx),
            Err(error) => self.error(error.to_string(), cx),
        }
    }

    fn export_profile_dialog(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.profile_root(cx) else {
            return;
        };
        let text = match profiles::export(&root, name) {
            Ok(text) => text,
            Err(error) => {
                self.error(error.to_string(), cx);
                return;
            }
        };
        let directory = self.root.clone().unwrap_or_else(|| root.dir.clone());
        let suggested = format!("{name}.{EXPORT_EXTENSION}");
        let receiver = cx.prompt_for_new_path(&directory, Some(&suggested));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = receiver.await else {
                return;
            };
            this.update(cx, |this, cx| match std::fs::write(&path, &text) {
                Ok(()) => this.info(format!("Exported to {}", path.display()), cx),
                Err(error) => this.error(format!("{}: {error}", path.display()), cx),
            })
            .ok();
        })
        .detach();
    }

    fn import_profile_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import Profile".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            if let Some(path) = paths.into_iter().next() {
                this.update(cx, |this, cx| this.import_profile_file(&path, cx))
                    .ok();
            }
        })
        .detach();
    }

    /// Makes a profile from an exported `.ferrum-profile` file.
    pub fn import_profile_file(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        let Some(root) = self.profile_root(cx) else {
            return;
        };
        match profiles::import_file(&root, path) {
            Ok(imported) => {
                let name = imported.profile.name;
                match imported.warnings.first() {
                    Some(first) => self.error(format!("Imported “{name}”; {first}"), cx),
                    None => self.info(
                        format!("Imported the profile “{name}” (Profiles: Switch… uses it)"),
                        cx,
                    ),
                }
            }
            Err(error) => self.error(format!("{}: {error}", path.display()), cx),
        }
    }

    fn import_vscode_profile(&mut self, source: usize, index: usize, cx: &mut Context<Self>) {
        let (Some(root), Some(home)) = (
            self.profile_root(cx),
            self.vscode_home.clone().or_else(vscode_import::home),
        ) else {
            return;
        };
        let Some(source) = vscode_import::sources(&home).into_iter().nth(source) else {
            return;
        };
        let Some(vscode) = vscode_profiles::list(&source.user_dir)
            .into_iter()
            .nth(index)
        else {
            return;
        };
        match profiles::import_vscode(&root, &source, &vscode) {
            Ok((profile, report)) => self.info(
                format!(
                    "Made the profile “{}” from {}: {}",
                    profile.name,
                    source.app,
                    report.summary()
                ),
                cx,
            ),
            Err(error) => self.error(error.to_string(), cx),
        }
    }

    /// The `profiles:*` commands.
    pub(super) fn run_profile_command(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match name {
            "profiles:switch" => self.profile_picker(Action::Switch, window, cx),
            "profiles:new-empty" => self.open_profile_dialog(ProfileDialog::NewEmpty, window, cx),
            "profiles:new-from-current" => {
                self.open_profile_dialog(ProfileDialog::NewFromCurrent, window, cx)
            }
            "profiles:rename" => self.profile_picker(Action::Rename, window, cx),
            "profiles:delete" => self.profile_picker(Action::Delete, window, cx),
            "profiles:export" => self.profile_picker(Action::Export, window, cx),
            "profiles:import" => self.import_profile_dialog(window, cx),
            "profiles:import-from-vscode" => self.profile_picker(Action::VsCode, window, cx),
            _ => {}
        }
    }
}

/// The status bar's profile label: the active profile unless Default.
pub(super) fn status_label(cx: &App) -> Option<String> {
    let settings = cx.global::<Settings>();
    settings
        .in_profile()
        .then(|| format!("Profile: {}", settings.profile))
}
