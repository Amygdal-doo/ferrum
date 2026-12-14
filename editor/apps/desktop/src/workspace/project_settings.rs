//! The open project's own settings: `.ferrum/editor.toml` (or the
//! matching keys of `.vscode/settings.json`) read when the folder opens and
//! whenever either file changes, applied to the open editors; and
//! *Application: Open Project Config*.

use std::path::Path;

use ferrum_ui::prelude::*;
use ferrumeditor_core::project_config::{PROJECT_FILE, ProjectSource, VSCODE_FILE, template};

use super::Workspace;
use crate::settings::Settings;

impl Workspace {
    /// Re-reads the project's settings and applies them to open editors.
    pub(crate) fn load_project_settings(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let warnings = cx.global_mut::<Settings>().load_project(&root);
        for editor in self.all_editors() {
            editor.update(cx, |e, cx| e.apply_settings(cx));
        }
        if let Some(first) = warnings.first() {
            let more = warnings.len() - 1;
            let suffix = if more > 0 {
                format!(" (+{more} more)")
            } else {
                String::new()
            };
            self.error(format!("{first}{suffix}"), cx);
        }
    }

    /// Whether a changed path is (or creates / removes) one of the
    /// project's settings files.
    pub(super) fn is_project_settings_path(&self, path: &Path) -> bool {
        let Some(root) = &self.root else {
            return false;
        };
        [PROJECT_FILE, VSCODE_FILE, ".ferrum", ".vscode"]
            .iter()
            .any(|relative| path == root.join(relative))
    }

    /// Opens `.ferrum/editor.toml`, creating it (documented, with the
    /// values `.vscode/settings.json` gave the project) when missing.
    pub(super) fn open_project_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            self.info(
                "Open a folder first: project settings live in its .ferrum/editor.toml",
                cx,
            );
            return;
        };
        let path = root.join(PROJECT_FILE);
        if !path.exists() {
            let from_vscode = cx
                .global::<Settings>()
                .project(&root)
                .filter(|p| matches!(p.layer.source, Some(ProjectSource::VsCode(_))))
                .map(|p| p.layer.table.clone())
                .unwrap_or_default();
            let created = path
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| std::fs::write(&path, template(&from_vscode)));
            if let Err(error) = created {
                self.error(format!("Could not create {}: {error}", path.display()), cx);
                return;
            }
            self.load_project_settings(cx);
        }
        self.open_file(&path, window, cx);
    }
}
