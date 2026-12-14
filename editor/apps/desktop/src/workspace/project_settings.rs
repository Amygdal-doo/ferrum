//! The open project's own settings: `.ferrum/editor.toml` (or the
//! matching keys of `.vscode/settings.json`) of every root folder, over the
//! workspace file's settings, read when the folders open and whenever one
//! of those files changes, applied to the open editors; and *Application:
//! Open Project Config*.

use std::path::Path;

use ferrum_ui::prelude::*;
use ferrumeditor_core::project_config::{PROJECT_FILE, ProjectSource, VSCODE_FILE, template};

use super::Workspace;
use crate::settings::Settings;

impl Workspace {
    /// Re-reads the roots' settings and applies them to open editors.
    pub(crate) fn load_project_settings(&mut self, cx: &mut Context<Self>) {
        if self.roots.is_empty() {
            return;
        }
        // On the UI thread, as always: a read or two per root.
        let fs = super::host_fs(self.host.clone());
        let mut warnings = Vec::new();
        for root in self.root_paths() {
            let settings = cx.global_mut::<Settings>();
            warnings.extend(settings.load_project_with(
                fs.clone(),
                &root,
                &self.workspace_settings,
            ));
        }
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
    /// roots' settings files.
    pub(super) fn is_project_settings_path(&self, path: &Path) -> bool {
        self.roots.iter().any(|root| {
            [PROJECT_FILE, VSCODE_FILE, ".ferrum", ".vscode"]
                .iter()
                .any(|relative| path == root.path.join(relative))
        })
    }

    /// Opens `.ferrum/editor.toml` of the active file's root (else the
    /// first), creating it (documented, with the values
    /// `.vscode/settings.json` gave the project) when missing.
    pub(super) fn open_project_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active_root = self
            .active_path(cx)
            .and_then(|path| self.root_of(&path).map(Path::to_path_buf));
        let Some(root) = active_root.or_else(|| self.root.clone()) else {
            self.info(
                "Open a folder first: project settings live in its .ferrum/editor.toml",
                cx,
            );
            return;
        };
        let path = root.join(PROJECT_FILE);
        let host = self.host.clone();
        if !host.fs().exists(&path) {
            let from_vscode = cx
                .global::<Settings>()
                .project(&root)
                .filter(|p| matches!(p.layer.source, Some(ProjectSource::VsCode(_))))
                .map(|p| p.layer.table.clone())
                .unwrap_or_default();
            let created = host.fs().create_file(&path).and_then(|()| {
                host.fs()
                    .write_atomic(&path, template(&from_vscode).as_bytes())
            });
            if let Err(error) = created {
                self.error(format!("Could not create {}: {error}", path.display()), cx);
                return;
            }
            self.load_project_settings(cx);
        }
        self.open_file(&path, window, cx);
    }
}
