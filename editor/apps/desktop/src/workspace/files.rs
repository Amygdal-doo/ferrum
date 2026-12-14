//! Opening, saving, closing and reloading files; the open-file / folder
//! dialogs; unsaved-changes prompts; quitting.

use std::path::{Path, PathBuf};

use ferrum_ui::prelude::*;
use ferrumeditor_core::cli::OpenTarget;
use ferrumeditor_core::files::{self, LoadError};
use ferrumeditor_core::images::ImageFormat;
use gpui::{PathPromptOptions, PromptLevel};

use super::{PaneItem, Workspace};
use crate::editor::EditorView;
use crate::file_viewer::FileViewer;
use crate::notebook::{self, NotebookView};

/// A `.ferrum-workspace` / `.code-workspace` file to open as a workspace.
fn is_workspace_target(path: &Path) -> bool {
    path.is_file() && ferrumeditor_core::workspace_file::is_workspace_file(path)
}

/// Runs after a successful save (e.g. closing the tab).
pub type AfterSave = Box<dyn FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>)>;

impl Workspace {
    /// Opens CLI targets: the first folder (or workspace file) becomes the
    /// project, files open in tabs at their line / column.
    pub fn open_targets(
        &mut self,
        targets: Vec<OpenTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for target in targets {
            if target.path.is_dir() {
                if self.root.is_none() {
                    self.set_root(target.path.clone(), window, cx);
                }
            } else if is_workspace_target(&target.path) {
                if self.root.is_none() {
                    self.open_workspace_file(&target.path, window, cx);
                }
            } else {
                self.open_file_at(
                    &target.path,
                    target.line.map(|l| l - 1),
                    target.column.map(|c| c - 1),
                    window,
                    cx,
                );
            }
        }
    }

    /// Opens `root` as the window's only folder (leaving any workspace
    /// file; see `roots.rs`).
    pub fn set_root(&mut self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace_file = None;
        self.workspace_settings = toml::Table::new();
        // A fresh tree, as for any newly opened folder.
        self.tree = None;
        self.set_roots(vec![super::Root::new(root)], window, cx);
    }

    /// The language servers serve the window's folders (see
    /// `LspStore::set_window_projects`).
    pub(super) fn sync_lsp_projects(&self, cx: &mut Context<Self>) {
        if let Some(store) = crate::lsp_store::LspStore::global(cx) {
            let id = cx.entity_id();
            let roots = self.root_paths();
            store.update(cx, |store, cx| store.set_window_projects(id, roots, cx));
        }
    }

    /// Find in files searches the window's folders.
    pub(super) fn sync_project_find_roots(&self, cx: &mut Context<Self>) {
        let roots = self.roots().to_vec();
        let host = self.host.clone();
        self.project_find
            .update(cx, |pf, cx| pf.set_roots(host, roots, cx));
    }

    /// Shows the root in the project bar, which also records it as the
    /// most recent project of every Ferrum app (`~/.ferrum/projects.json`).
    /// Tests skip the recording so they never touch the user's list.
    pub(super) fn sync_project_bar(&mut self, cx: &mut Context<Self>) {
        // Nor is a remote folder a project of this machine.
        if cfg!(test) || !self.host.id().is_local() {
            return;
        }
        let root = self.root.clone();
        self.project_bar
            .update(cx, |bar, cx| bar.set_project(root, cx));
    }

    /// Opens `path` (or activates its tab). A missing file opens as an empty
    /// buffer that will be created on save. Images open in an image viewer
    /// and other binary files in a viewer offering other apps; both return
    /// `None`, as do files that fail to load.
    pub fn open_file(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<EditorView>> {
        let fs = self.host.fs();
        let path = fs.canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if ImageFormat::from_path(&path).is_some() && fs.is_file(&path) {
            self.open_viewer(path, window, cx);
            return None;
        }
        // Notebooks read, save and run their kernels on this machine; a
        // remote one opens as text.
        if notebook::is_notebook(&path)
            && self.host.id().is_local()
            && self.open_notebook(&path, window, cx)
        {
            return None;
        }
        self.open_text_file(&path, window, cx)
    }

    /// Opens `path` (canonical) as a notebook, reusing its tab. False when
    /// it does not parse (it then opens as text, with a notice).
    pub fn open_notebook(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        for (p, pane) in self.panes.iter().enumerate() {
            for (i, item) in pane.items.iter().enumerate() {
                if let PaneItem::Notebook(notebook) = item
                    && notebook.read(cx).path == path
                {
                    if p == self.active_pane {
                        self.activate_item(p, i, window, cx);
                    } else {
                        self.add_item(PaneItem::Notebook(notebook.clone()), window, cx);
                    }
                    return true;
                }
            }
        }
        let parsed = match NotebookView::read(path) {
            Ok(parsed) => parsed,
            Err(error) => {
                self.error(
                    format!("Can't open {} as a notebook: {error}", path.display()),
                    cx,
                );
                return false;
            }
        };
        let notebook = cx.new(|cx| NotebookView::from_notebook(path.to_path_buf(), parsed, cx));
        self.add_item(PaneItem::Notebook(notebook), window, cx);
        true
    }

    /// Saves a notebook to its file.
    pub fn save_notebook(
        &mut self,
        notebook: &Entity<NotebookView>,
        then: Option<AfterSave>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match notebook.update(cx, |n, cx| n.save(cx)) {
            Ok(()) => {
                if let Some(then) = then {
                    then(self, window, cx);
                }
            }
            Err(error) => self.error(format!("Save failed: {error}"), cx),
        }
        cx.notify();
    }

    /// Opens `path` in a text editor, even an image (SVG "Open as Text").
    pub fn open_text_file(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<EditorView>> {
        let path = self
            .host
            .fs()
            .canonicalize(path)
            .unwrap_or_else(|_| path.to_path_buf());
        for (p, pane) in self.panes.iter().enumerate() {
            for (i, item) in pane.items.iter().enumerate() {
                if let PaneItem::Editor(editor) = item
                    && editor.read(cx).path.as_deref() == Some(path.as_path())
                {
                    let editor = editor.clone();
                    if p == self.active_pane {
                        self.activate_item(p, i, window, cx);
                    } else {
                        self.add_item(PaneItem::Editor(editor.clone()), window, cx);
                    }
                    return Some(editor);
                }
            }
        }
        // Read on the UI thread, as files have always been opened.
        let host = self.host.clone();
        let editor = if host.fs().exists(&path) {
            match files::load_with(host.fs(), &path) {
                Ok(file) => {
                    cx.new(|cx| EditorView::from_file_on(host, file, path.clone(), window, cx))
                }
                Err(LoadError::Binary) => {
                    self.open_viewer(path, window, cx);
                    return None;
                }
                Err(error) => {
                    self.error(format!("Can't open {}: {error}", path.display()), cx);
                    return None;
                }
            }
        } else {
            cx.new(|cx| EditorView::new_on(host, "", Some(path.clone()), window, cx))
        };
        self.add_item(PaneItem::Editor(editor.clone()), window, cx);
        Some(editor)
    }

    /// Shows `path` (canonical) in a viewer, reusing its tab if it is open.
    fn open_viewer(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        // Viewers read the file straight from this machine's disk.
        if !self.host.id().is_local() {
            self.info(
                format!(
                    "Images and binary files of a remote project can't be shown yet: {}",
                    path.display()
                ),
                cx,
            );
            return;
        }
        for (p, pane) in self.panes.iter().enumerate() {
            for (i, item) in pane.items.iter().enumerate() {
                if let PaneItem::Viewer(viewer) = item
                    && viewer.read(cx).path == path
                {
                    if p == self.active_pane {
                        self.activate_item(p, i, window, cx);
                    } else {
                        self.add_item(PaneItem::Viewer(viewer.clone()), window, cx);
                    }
                    return;
                }
            }
        }
        let viewer = cx.new(|cx| FileViewer::new(path, cx));
        self.add_item(PaneItem::Viewer(viewer), window, cx);
    }

    /// Opens a file and moves the caret to 0-based `line` / `column`.
    pub fn open_file_at(
        &mut self,
        path: &Path,
        line: Option<usize>,
        column: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.open_file(path, window, cx) else {
            return;
        };
        if let Some(line) = line {
            editor.update(cx, |editor, cx| {
                editor.state.go_to_point(line, column.unwrap_or(0));
                editor.scroll_to_line(line, cx);
            });
        }
    }

    pub fn new_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let host = self.host.clone();
        let editor = cx.new(|cx| EditorView::new_on(host, "", None, window, cx));
        self.add_item(PaneItem::Editor(editor), window, cx);
    }

    pub fn open_file_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt_paths(false, window, cx);
    }

    pub fn open_folder_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt_paths(true, window, cx);
    }

    fn prompt_paths(&mut self, folders: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.local_only("The Open dialogs", cx) {
            return;
        }
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: !folders,
            directories: folders,
            multiple: !folders,
            prompt: Some(if folders { "Open Folder" } else { "Open" }.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                for path in paths {
                    if path.is_dir() {
                        this.set_root(path, window, cx);
                    } else if is_workspace_target(&path) {
                        this.open_workspace_file(&path, window, cx);
                    } else {
                        this.open_file(&path, window, cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// Saves `editor`; untitled buffers (or `save_as`) ask for a path.
    /// `then` runs after a successful save.
    pub fn save_editor(
        &mut self,
        editor: Entity<EditorView>,
        save_as: bool,
        then: Option<AfterSave>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if editor.read(cx).read_only() {
            self.info(
                "Snapshots are read-only: use Restore (Local History: Restore)",
                cx,
            );
            return;
        }
        let current = editor.read(cx).path.clone();
        if let (Some(_), false) = (&current, save_as) {
            match editor.update(cx, |editor, cx| editor.save(None, cx)) {
                Ok(()) => {
                    if let Some(then) = then {
                        then(self, window, cx);
                    }
                }
                Err(error) => self.error(format!("Save failed: {error}"), cx),
            }
            cx.notify();
            return;
        }
        // The Save As dialog picks a path on this machine.
        if !self.local_only("Save As", cx) {
            return;
        }
        let directory = current
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(|| self.root.clone())
            .unwrap_or_else(|| PathBuf::from("."));
        let suggested = current
            .as_deref()
            .and_then(Path::file_name)
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "untitled.txt".into());
        let receiver = cx.prompt_for_new_path(&directory, Some(&suggested));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = receiver.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                match editor.update(cx, |editor, cx| editor.save(Some(path), cx)) {
                    Ok(()) => {
                        if let Some(then) = then {
                            then(this, window, cx);
                        }
                    }
                    Err(error) => this.error(format!("Save failed: {error}"), cx),
                }
                this.sync_tree_selection(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn save_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for notebook in self.all_notebooks() {
            if notebook.read(cx).is_dirty(cx) {
                self.save_notebook(&notebook, None, window, cx);
            }
        }
        for editor in self.all_editors() {
            let (dirty, has_path) = {
                let e = editor.read(cx);
                (e.is_dirty(), e.path.is_some())
            };
            if dirty && has_path {
                self.save_editor(editor, false, None, window, cx);
            }
        }
    }

    /// Closes an item, asking first if it is the last view of an editor with
    /// unsaved changes.
    pub fn request_close_item(
        &mut self,
        pane: usize,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self
            .panes
            .get(pane)
            .and_then(|p| p.items.get(index))
            .cloned()
        else {
            return;
        };
        if let PaneItem::Notebook(notebook) = &item {
            self.request_close_notebook(pane, index, notebook.clone(), window, cx);
            return;
        }
        let PaneItem::Editor(editor) = &item else {
            self.remove_item(pane, index, window, cx);
            return;
        };
        let views = self
            .panes
            .iter()
            .flat_map(|p| p.items.iter())
            .filter(|i| matches!(i, PaneItem::Editor(e) if e == editor))
            .count();
        if !editor.read(cx).is_dirty() || views > 1 {
            self.remove_item(pane, index, window, cx);
            return;
        }
        let name = editor.read(cx).title();
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("Save changes to “{name}” before closing?"),
            Some("Your changes will be lost if you don't save them."),
            &["Save", "Don't Save", "Cancel"],
            cx,
        );
        let editor = editor.clone();
        cx.spawn_in(window, async move |this, cx| {
            let Ok(answer) = answer.await else { return };
            this.update_in(cx, |this, window, cx| match answer {
                0 => {
                    let target = editor.clone();
                    let close = Box::new(
                        move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                            if let Some((p, i)) = this.locate(&target) {
                                this.remove_item(p, i, window, cx);
                            }
                        },
                    );
                    this.save_editor(editor.clone(), false, Some(close), window, cx);
                }
                1 => {
                    if let Some((p, i)) = this.locate(&editor) {
                        this.remove_item(p, i, window, cx);
                    }
                }
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    /// Closes a notebook's tab, asking first if it has unsaved changes.
    fn request_close_notebook(
        &mut self,
        pane: usize,
        index: usize,
        notebook: Entity<NotebookView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !notebook.read(cx).is_dirty(cx) {
            self.remove_item(pane, index, window, cx);
            return;
        }
        let name = notebook.read(cx).title();
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("Save changes to “{name}” before closing?"),
            Some("Your changes will be lost if you don't save them."),
            &["Save", "Don't Save", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let Ok(answer) = answer.await else { return };
            this.update_in(cx, |this, window, cx| {
                let close = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                    if let Some((p, i)) = this.locate_item(notebook.entity_id()) {
                        this.remove_item(p, i, window, cx);
                    }
                };
                match answer {
                    0 => {
                        let target = notebook.clone();
                        let after: AfterSave = Box::new(move |this, window, cx| {
                            if let Some((p, i)) = this.locate_item(target.entity_id()) {
                                this.remove_item(p, i, window, cx);
                            }
                        });
                        this.save_notebook(&notebook, Some(after), window, cx);
                    }
                    1 => close(this, window, cx),
                    _ => {}
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn locate(&self, editor: &Entity<EditorView>) -> Option<(usize, usize)> {
        self.panes.iter().enumerate().find_map(|(p, pane)| {
            pane.items
                .iter()
                .position(|i| matches!(i, PaneItem::Editor(e) if e == editor))
                .map(|i| (p, i))
        })
    }

    pub fn close_active_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.active_pane;
        if self.panes[pane].items.is_empty() {
            self.close_pane(pane, window, cx);
        } else {
            let index = self.panes[pane].active;
            self.request_close_item(pane, index, window, cx);
        }
    }

    pub fn reopen_closed_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.closed_tabs.pop() {
            self.open_file(&path, window, cx);
        }
    }

    /// Reloads every open file whose disk stamp changed: silently when it
    /// has no unsaved edits, otherwise after asking.
    pub fn check_disk_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for editor in self.all_editors() {
            let (path, stamp, dirty) = {
                let e = editor.read(cx);
                (e.path.clone(), e.disk_stamp, e.is_dirty())
            };
            let Some(path) = path else { continue };
            // On the UI thread (window activation, watcher events): one
            // stat per open file.
            let current = files::disk_stamp_with(self.host.fs(), &path);
            if current.is_none() || current == stamp {
                continue;
            }
            let ask = dirty
                && cx
                    .global::<crate::settings::Settings>()
                    .config
                    .confirm_reload_dirty;
            if !ask {
                if let Err(error) = editor.update(cx, |e, cx| e.reload_from_disk(cx)) {
                    self.error(format!("Reload failed: {error}"), cx);
                }
                continue;
            }
            // Ask once per change: remember the new stamp now.
            editor.update(cx, |e, _| e.disk_stamp = current);
            let name = editor.read(cx).title();
            let answer = window.prompt(
                PromptLevel::Warning,
                &format!("“{name}” changed on disk."),
                Some("Reload it and lose your unsaved changes, or keep your version?"),
                &["Reload", "Keep My Changes"],
                cx,
            );
            cx.spawn_in(window, async move |this, cx| {
                if answer.await == Ok(0) {
                    this.update_in(cx, |this, _, cx| {
                        if let Err(error) = editor.update(cx, |e, cx| e.reload_from_disk(cx)) {
                            this.error(format!("Reload failed: {error}"), cx);
                        }
                    })
                    .ok();
                }
            })
            .detach();
            // One prompt at a time; the next change check picks up the rest.
            break;
        }
    }
}
