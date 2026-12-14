//! Multi-root workspaces: the window's root folders (`roots`; the first is
//! also `root`, which single-folder features keep using), the workspace
//! file they came from (`.ferrum-workspace`, or VS Code's
//! `.code-workspace`) and its shared settings, and the commands File ›
//! Open Workspace…, Save Workspace As…, Add Folder to Workspace… and
//! Remove Folder from Workspace.
//!
//! Adding or removing a folder rewrites an open `.ferrum-workspace`; a
//! `.code-workspace` is left as VS Code wrote it (the session remembers
//! the folders).

use std::path::{Path, PathBuf};

use ferrum_ui::prelude::*;
use ferrumeditor_core::workspace_file::{self, WorkspaceRoot};
use gpui::PathPromptOptions;

use super::Workspace;
use crate::picker::{PickerItem, PickerKind};
use crate::tree_view::TreeView;

/// One root folder of a window: its path and the name to show instead of
/// the folder's.
pub type Root = WorkspaceRoot;

impl Workspace {
    /// Every root folder of the window, in order (empty without a folder).
    pub fn roots(&self) -> &[Root] {
        &self.roots
    }

    /// The paths of [`Workspace::roots`].
    pub fn root_paths(&self) -> Vec<PathBuf> {
        self.roots().iter().map(|r| r.path.clone()).collect()
    }

    /// The workspace file the window has open, if any.
    pub fn workspace_file(&self) -> Option<&Path> {
        self.workspace_file.as_deref()
    }

    /// The root folder holding `path` (the innermost when roots nest).
    pub(crate) fn root_of(&self, path: &Path) -> Option<&Path> {
        self.roots
            .iter()
            .map(|r| r.path.as_path())
            .filter(|root| path.starts_with(root))
            .max_by_key(|root| root.components().count())
    }

    /// Makes `roots` the window's folders: the tree, watcher, settings and
    /// the features that follow the first folder. Paths are made canonical
    /// and duplicates dropped; an empty list changes nothing.
    pub(crate) fn set_roots(
        &mut self,
        roots: Vec<Root>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut unique: Vec<Root> = Vec::new();
        for mut root in roots {
            root.path = self.host.fs().canonicalize(&root.path).unwrap_or(root.path);
            if !unique.iter().any(|r| r.path == root.path) {
                unique.push(root);
            }
        }
        let Some(first) = unique.first().map(|r| r.path.clone()) else {
            return;
        };
        match self.tree.clone() {
            Some(tree) => tree.update(cx, |tree, cx| tree.set_roots(unique.clone(), cx)),
            None => {
                let roots = unique.clone();
                let host = self.host.clone();
                let tree = cx.new(|cx| TreeView::with_roots(host, roots, window, cx));
                let subscription = cx.subscribe_in(&tree, window, Self::on_tree_event);
                self._subscriptions.push(subscription);
                self.tree = Some(tree);
            }
        }
        self.tree_visible = true;
        self.roots = unique;
        let old = self.root.replace(first.clone());
        let first_changed = old.as_ref() != Some(&first);
        self.sync_lsp_projects(cx);
        self.file_list = None;
        if first_changed {
            let project = Some(first.clone());
            self.debugger.update(cx, |d, cx| d.set_project(project, cx));
        }
        self.refresh_trust(cx);
        self.sync_project_find_roots(cx);
        if first_changed {
            self.sync_project_bar(cx);
            self.sync_ci_project(cx);
            self.sync_logs_project(cx);
            self.sync_background_agents_project(cx);
            self.tools_follow_root(old, window, cx);
        }
        self.load_project_settings(cx);
        self.start_watcher(window, cx);
        if window.focused(cx).is_none() {
            self.focus_active(window, cx);
        }
        self.sync_tree_selection(cx);
        cx.notify();
    }

    /// Opens a `.ferrum-workspace` / `.code-workspace` in this window: its
    /// folders become the roots and its settings lie under theirs. False
    /// (with a notice) when it can't be read or lists no folder.
    pub fn open_workspace_file(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // Workspace files are read and written on this machine.
        if !self.local_only("Workspace files", cx) {
            return false;
        }
        let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let file = match workspace_file::read(&path) {
            Ok(file) => file,
            Err(error) => {
                self.error(format!("Can't open the workspace: {error}"), cx);
                return false;
            }
        };
        if file.roots.is_empty() {
            self.error(format!("{} lists no folders", display_name(&path)), cx);
            return false;
        }
        self.workspace_file = Some(path);
        self.workspace_settings = file.settings;
        self.set_roots(file.roots, window, cx);
        if let Some(first) = file.warnings.first() {
            let more = file.warnings.len() - 1;
            let suffix = if more > 0 {
                format!(" (+{more} more)")
            } else {
                String::new()
            };
            self.error(format!("Workspace: {first}{suffix}"), cx);
        }
        true
    }

    /// Writes the roots (and the open workspace file's settings) to a new
    /// `.ferrum-workspace` at `path`, which becomes the window's
    /// workspace file. The extension is added when missing.
    pub fn save_workspace_as(&mut self, path: &Path, cx: &mut Context<Self>) -> bool {
        if !self.local_only("Workspace files", cx) {
            return false;
        }
        if self.roots.is_empty() {
            self.info("Open a folder first (⌘⇧O)", cx);
            return false;
        }
        let path = match path.extension().and_then(|e| e.to_str()) {
            Some(ext) if ext == workspace_file::EXTENSION => path.to_path_buf(),
            // What we write is TOML, which VS Code can't read.
            Some(ext) if ext == workspace_file::VSCODE_EXTENSION => {
                path.with_extension(workspace_file::EXTENSION)
            }
            _ => {
                let mut name = path.as_os_str().to_owned();
                name.push(format!(".{}", workspace_file::EXTENSION));
                PathBuf::from(name)
            }
        };
        if let Err(error) = workspace_file::write(&path, &self.roots, &self.workspace_settings) {
            self.error(format!("Could not save {}: {error}", path.display()), cx);
            return false;
        }
        self.info(
            format!("Saved the workspace as {}", display_name(&path)),
            cx,
        );
        self.workspace_file = Some(path.canonicalize().unwrap_or(path));
        cx.notify();
        true
    }

    /// Adds a folder to the window (the first one opens like Open Folder).
    pub fn add_root(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let fs = self.host.fs();
        if !fs.is_dir(&path) {
            self.error(format!("{} is not a folder", path.display()), cx);
            return;
        }
        let path = fs.canonicalize(&path).unwrap_or(path);
        if self.roots.is_empty() {
            self.set_root(path, window, cx);
            return;
        }
        if self.roots.iter().any(|r| r.path == path) {
            self.info(
                format!("{} is already in the workspace", display_name(&path)),
                cx,
            );
            return;
        }
        let mut roots = self.roots.clone();
        roots.push(Root::new(path));
        self.set_roots(roots, window, cx);
        self.write_workspace_file(cx);
    }

    /// Removes a root folder; the last one stays (Open Folder… switches).
    pub fn remove_root(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if !self.roots.iter().any(|r| r.path == path) {
            return;
        }
        if self.roots.len() == 1 {
            self.info(
                "A workspace keeps at least one folder (Open Folder… switches to another)",
                cx,
            );
            return;
        }
        let roots: Vec<Root> = self
            .roots
            .iter()
            .filter(|r| r.path != path)
            .cloned()
            .collect();
        self.set_roots(roots, window, cx);
        self.write_workspace_file(cx);
    }

    /// Keeps an open `.ferrum-workspace` in step with the roots.
    fn write_workspace_file(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.workspace_file.clone() else {
            return;
        };
        if path.extension().and_then(|e| e.to_str()) != Some(workspace_file::EXTENSION) {
            return;
        }
        if let Err(error) = workspace_file::write(&path, &self.roots, &self.workspace_settings) {
            self.error(format!("Could not update {}: {error}", path.display()), cx);
        }
    }

    pub(super) fn open_workspace_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open Workspace".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                for path in paths {
                    if workspace_file::is_workspace_file(&path) {
                        this.open_workspace_file(&path, window, cx);
                    } else {
                        this.info("Pick a .ferrum-workspace or .code-workspace file", cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn save_workspace_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(first) = self.root.clone() else {
            self.info("Open a folder first (⌘⇧O)", cx);
            return;
        };
        let directory = self
            .workspace_file
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(|| first.parent().map(Path::to_path_buf))
            .unwrap_or(first.clone());
        let suggested = format!("{}.{}", display_name(&first), workspace_file::EXTENSION);
        let receiver = cx.prompt_for_new_path(&directory, Some(&suggested));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = receiver.await else {
                return;
            };
            this.update(cx, |this, cx| {
                this.save_workspace_as(&path, cx);
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn add_folder_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some("Add to Workspace".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                for path in paths {
                    this.add_root(path, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Remove Folder from Workspace: asks which (there must be two).
    pub(super) fn remove_folder_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.roots.len() < 2 {
            self.info(
                "Only one folder is open: Add Folder to Workspace… adds another",
                cx,
            );
            return;
        }
        self.location_items = self.root_items();
        self.toggle_picker(PickerKind::Roots, window, cx);
    }

    /// The roots as picker items (label, folder), payload the path.
    fn root_items(&self) -> Vec<PickerItem> {
        let labels = workspace_file::labels(&self.roots);
        self.roots
            .iter()
            .zip(labels)
            .map(|(root, label)| {
                PickerItem::new(
                    label,
                    root.path.to_string_lossy().to_string(),
                    root.path.to_string_lossy(),
                )
            })
            .collect()
    }

    /// A root picked in Remove Folder from Workspace.
    pub(super) fn remove_root_payload(
        &mut self,
        payload: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.remove_root(Path::new(payload), window, cx);
    }
}

/// The file or folder name of `path`.
fn display_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.to_string_lossy().to_string(),
        |n| n.to_string_lossy().to_string(),
    )
}
