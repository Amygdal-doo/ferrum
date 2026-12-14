//! The tree view: the opened folder on the left, with expand / collapse,
//! keyboard navigation and a context menu. File operations are emitted as
//! [`TreeEvent`]s for the workspace to carry out (dialogs, Trash).
//!
//! A multi-root workspace shows a header row per root folder (its name and
//! git branch) with the folder's entries under it; a single root renders
//! without one.

mod render;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ferrumeditor_core::file_tree::{FileTree, VisibleEntry};
use ferrumeditor_core::host::{Fs, Host};
use ferrumeditor_core::workspace_file::{self, WorkspaceRoot};
use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, Pixels, Point, ScrollStrategy,
    UniformListScrollHandle, Window,
};

/// A tree entry being dragged.
#[derive(Clone)]
pub struct DraggedEntry {
    pub path: PathBuf,
    pub name: String,
}

impl gpui::Render for DraggedEntry {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        use ferrum_ui::prelude::*;
        let colors = cx.theme().colors();
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(colors.element_selected)
            .border_1()
            .border_color(colors.border_focused)
            .text_sm()
            .child(self.name.clone())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeEvent {
    Open(PathBuf),
    NewFile {
        dir: PathBuf,
    },
    NewFolder {
        dir: PathBuf,
    },
    Rename(PathBuf),
    Delete(PathBuf),
    /// Move a file or folder (dragged onto a folder) into `to_dir`.
    Move {
        from: PathBuf,
        to_dir: PathBuf,
    },
    RevealInFinder(PathBuf),
    /// Compare this file with the active one (side-by-side diff).
    CompareWithActive(PathBuf),
    /// Remove this root folder from the workspace (its header's menu).
    RemoveRoot(PathBuf),
}

/// A right-click menu open at `position` for `path`.
#[derive(Debug, Clone)]
struct ContextMenuState {
    path: PathBuf,
    position: Point<Pixels>,
}

/// One root folder of the tree.
struct RootTree {
    tree: FileTree,
    /// Unique among the roots (see `workspace_file::labels`).
    label: String,
    branch: Option<String>,
}

impl RootTree {
    fn new(host: &Arc<dyn Host>, root: PathBuf) -> Self {
        let branch = branch_of(host.fs(), &root);
        Self {
            tree: FileTree::new_with(crate::workspace::host_fs(host.clone()), root),
            label: String::new(),
            branch,
        }
    }
}

fn branch_of(fs: &dyn Fs, root: &Path) -> Option<String> {
    ferrumeditor_core::git::repo_root_with(fs, root)
        .and_then(|repo| ferrumeditor_core::git::current_branch_with(fs, &repo))
}

pub struct TreeView {
    /// Never empty; the first is the workspace's main folder.
    roots: Vec<RootTree>,
    /// Root folders folded under their header (multi-root only).
    collapsed_roots: HashSet<PathBuf>,
    /// Flattened visible entries, rebuilt after every tree change. With
    /// several roots each root's header is an entry for the root itself.
    entries: Vec<VisibleEntry>,
    selected: Option<PathBuf>,
    active_file: Option<PathBuf>,
    focus_handle: FocusHandle,
    scroll: UniformListScrollHandle,
    menu: Option<ContextMenuState>,
    /// The machine the folders are on; read on the UI thread, as the tree
    /// always has been.
    host: Arc<dyn Host>,
}

impl EventEmitter<TreeEvent> for TreeView {}

impl Focusable for TreeView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl TreeView {
    /// A tree of one or more root folders.
    pub fn with_roots(
        host: Arc<dyn Host>,
        roots: Vec<WorkspaceRoot>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            roots: Vec::new(),
            collapsed_roots: HashSet::new(),
            entries: Vec::new(),
            selected: None,
            active_file: None,
            focus_handle: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            menu: None,
            host,
        };
        this.set_roots(roots, cx);
        this
    }

    /// The first root folder.
    pub fn root(&self) -> &Path {
        self.roots[0].tree.root()
    }

    /// Every root folder, in order.
    pub fn roots(&self) -> Vec<PathBuf> {
        self.roots
            .iter()
            .map(|r| r.tree.root().to_path_buf())
            .collect()
    }

    /// Whether headers are shown (more than one root).
    fn multi(&self) -> bool {
        self.roots.len() > 1
    }

    /// Whether `path` is a root shown as a header.
    fn is_header(&self, path: &Path) -> bool {
        self.multi() && self.roots.iter().any(|r| r.tree.root() == path)
    }

    /// Changes the root folders, keeping what was expanded in the ones
    /// that stay. An empty list is ignored.
    pub fn set_roots(&mut self, roots: Vec<WorkspaceRoot>, cx: &mut Context<Self>) {
        if roots.is_empty() {
            return;
        }
        let labels = workspace_file::labels(&roots);
        let mut old = std::mem::take(&mut self.roots);
        self.roots = roots
            .iter()
            .zip(labels)
            .map(|(root, label)| {
                let mut tree = match old.iter().position(|r| r.tree.root() == root.path) {
                    Some(index) => old.swap_remove(index),
                    None => RootTree::new(&self.host, root.path.clone()),
                };
                tree.label = label;
                tree
            })
            .collect();
        let paths = self.roots();
        self.collapsed_roots.retain(|p| paths.contains(p));
        self.rebuild(cx);
    }

    /// The tree holding `path`: the innermost root containing it.
    fn tree_for(&mut self, path: &Path) -> Option<&mut FileTree> {
        self.roots
            .iter_mut()
            .map(|r| &mut r.tree)
            .filter(|t| path.starts_with(t.root()))
            .max_by_key(|t| t.root().components().count())
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.entries = if self.multi() {
            let mut entries = Vec::new();
            for root in &self.roots {
                let path = root.tree.root().to_path_buf();
                let expanded = !self.collapsed_roots.contains(&path);
                entries.push(VisibleEntry {
                    path,
                    name: root.label.clone(),
                    is_dir: true,
                    depth: 0,
                    expanded,
                });
                if expanded {
                    entries.extend(root.tree.visible_entries().into_iter().map(|mut e| {
                        e.depth += 1;
                        e
                    }));
                }
            }
            entries
        } else {
            self.roots[0].tree.visible_entries()
        };
        cx.notify();
    }

    /// Re-reads every loaded folder (after changes on disk) and the roots'
    /// branches.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        for root in &mut self.roots {
            root.tree.refresh();
            root.branch = branch_of(self.host.fs(), root.tree.root());
        }
        self.rebuild(cx);
    }

    /// Expands the ancestors of `path`, selects it and scrolls to it.
    pub fn reveal(&mut self, path: &Path, cx: &mut Context<Self>) -> bool {
        let Some(tree) = self.tree_for(path) else {
            return false;
        };
        if !tree.reveal(path) {
            return false;
        }
        let root = tree.root().to_path_buf();
        self.collapsed_roots.remove(&root);
        self.selected = Some(path.to_path_buf());
        self.rebuild(cx);
        self.scroll_to_selected();
        true
    }

    /// The selected entry (file or folder).
    pub fn selected_path(&self) -> Option<&Path> {
        self.selected.as_deref()
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus_handle, cx);
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus_handle.is_focused(window)
    }

    pub fn collapse_all(&mut self, cx: &mut Context<Self>) {
        let expanded: Vec<PathBuf> = self
            .entries
            .iter()
            .filter(|e| e.is_dir && e.expanded)
            .map(|e| e.path.clone())
            .collect();
        for path in expanded.iter().rev() {
            if let Some(tree) = self.tree_for(path) {
                tree.collapse(path);
            }
        }
        self.rebuild(cx);
    }

    /// Marks the active editor's file (without moving the selection).
    pub fn set_active_file(&mut self, path: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.active_file != path {
            self.active_file = path;
            cx.notify();
        }
    }

    fn selected_index(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        self.entries.iter().position(|e| &e.path == selected)
    }

    fn scroll_to_selected(&self) {
        if let Some(index) = self.selected_index() {
            self.scroll.scroll_to_item(index, ScrollStrategy::Center);
        }
    }

    fn select_index(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(entry) = self.entries.get(index) {
            self.selected = Some(entry.path.clone());
            self.scroll_to_selected();
            cx.notify();
        }
    }

    /// Folder for new files: the selected folder, the selected file's
    /// parent, or the root.
    fn target_dir(&self) -> PathBuf {
        match self.selected.as_ref() {
            Some(path) if self.is_dir(path) => path.clone(),
            Some(path) => path
                .parent()
                .map_or_else(|| self.root().to_path_buf(), Path::to_path_buf),
            None => self.root().to_path_buf(),
        }
    }

    /// Whether `path` is a folder: as listed, else asked of the host.
    fn is_dir(&self, path: &Path) -> bool {
        match self.entries.iter().find(|e| e.path == path) {
            Some(entry) => entry.is_dir,
            None => self.host.fs().is_dir(path),
        }
    }

    /// Click (or Enter) on an entry: folders toggle, files open.
    fn activate(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.selected = Some(path.clone());
        self.menu = None;
        if self.is_header(&path) {
            if !self.collapsed_roots.remove(&path) {
                self.collapsed_roots.insert(path);
            }
            self.rebuild(cx);
        } else if self.is_dir(&path) {
            if let Some(tree) = self.tree_for(&path) {
                tree.toggle(&path);
            }
            self.rebuild(cx);
        } else {
            cx.emit(TreeEvent::Open(path));
            cx.notify();
        }
    }

    fn emit_for_selected(
        &mut self,
        make: impl FnOnce(PathBuf) -> TreeEvent,
        cx: &mut Context<Self>,
    ) {
        if let Some(path) = self.selected.clone() {
            cx.emit(make(path));
        }
    }

    pub fn run_command(
        &mut self,
        name: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.menu = None;
        match name {
            "tree-view:select-next" => {
                let next = self
                    .selected_index()
                    .map_or(0, |i| (i + 1).min(self.entries.len().saturating_sub(1)));
                self.select_index(next, cx);
            }
            "tree-view:select-previous" => {
                let previous = self.selected_index().map_or(0, |i| i.saturating_sub(1));
                self.select_index(previous, cx);
            }
            "tree-view:expand" => {
                if let Some(index) = self.selected_index() {
                    let entry = self.entries[index].clone();
                    if entry.is_dir && !entry.expanded {
                        self.set_expanded(&entry.path, true);
                        self.rebuild(cx);
                    } else if entry.is_dir {
                        let child = self
                            .entries
                            .get(index + 1)
                            .filter(|e| e.depth > entry.depth);
                        if child.is_some() {
                            self.select_index(index + 1, cx);
                        }
                    }
                }
            }
            "tree-view:collapse" => {
                if let Some(index) = self.selected_index() {
                    let entry = self.entries[index].clone();
                    if entry.is_dir && entry.expanded {
                        self.set_expanded(&entry.path, false);
                        self.rebuild(cx);
                    } else if let Some(parent) = self.entries[..index]
                        .iter()
                        .rposition(|e| e.depth < entry.depth)
                    {
                        self.select_index(parent, cx);
                    }
                }
            }
            "tree-view:open-selected" => {
                if let Some(path) = self.selected.clone() {
                    self.activate(path, cx);
                }
            }
            "tree-view:new-file" => cx.emit(TreeEvent::NewFile {
                dir: self.target_dir(),
            }),
            "tree-view:new-folder" => cx.emit(TreeEvent::NewFolder {
                dir: self.target_dir(),
            }),
            "tree-view:rename" => self.emit_for_selected(TreeEvent::Rename, cx),
            "tree-view:delete" => self.emit_for_selected(TreeEvent::Delete, cx),
            "tree-view:reveal-in-finder" => self.emit_for_selected(TreeEvent::RevealInFinder, cx),
            "tree-view:collapse-all" => self.collapse_all(cx),
            _ => return false,
        }
        true
    }

    /// Expands or collapses a folder (or a root's header).
    fn set_expanded(&mut self, path: &Path, expanded: bool) {
        if self.is_header(path) {
            if expanded {
                self.collapsed_roots.remove(path);
            } else {
                self.collapsed_roots.insert(path.to_path_buf());
            }
        } else if let Some(tree) = self.tree_for(path) {
            if expanded {
                tree.expand(path);
            } else {
                tree.collapse(path);
            }
        }
    }
}

#[cfg(test)]
impl TreeView {
    /// (file name, icon id) of every visible entry, as the rows render them.
    pub fn visible_icon_ids(&self, cx: &App) -> Vec<(String, Option<String>)> {
        let settings = cx.global::<crate::settings::Settings>();
        self.entries
            .iter()
            .map(|e| {
                let kind = crate::file_icons::file_kind(e.is_dir, e.expanded);
                let icon = crate::file_icons::icon_for(&e.path, kind, settings);
                (e.name.clone(), icon.map(|i| i.id))
            })
            .collect()
    }

    pub fn toggle_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.activate(path.to_path_buf(), cx);
    }

    pub fn active_file(&self) -> Option<&Path> {
        self.active_file.as_deref()
    }

    /// (name, depth) of every visible row; headers read `# name (branch)`.
    pub fn rows(&self) -> Vec<(String, usize)> {
        self.entries
            .iter()
            .map(|e| {
                let name = match self.roots.iter().find(|r| r.tree.root() == e.path) {
                    Some(root) if self.multi() => match &root.branch {
                        Some(branch) => format!("# {} ({branch})", root.label),
                        None => format!("# {}", root.label),
                    },
                    _ => e.name.clone(),
                };
                (name, e.depth)
            })
            .collect()
    }

    /// Opens the context menu of `path` (as a right click would).
    pub fn open_menu(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.selected = Some(path.to_path_buf());
        self.menu = Some(ContextMenuState {
            path: path.to_path_buf(),
            position: Point::default(),
        });
        cx.notify();
    }

    /// The open context menu's entries (labels).
    pub fn menu_labels(&self) -> Vec<&'static str> {
        self.menu
            .as_ref()
            .map(|menu| {
                self.menu_items(&menu.path)
                    .into_iter()
                    .map(|(_, label, _)| label)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Picks `label` in the open context menu.
    pub fn click_menu(&mut self, label: &str, cx: &mut Context<Self>) {
        let Some(menu) = self.menu.take() else {
            return;
        };
        if let Some((_, _, event)) = self
            .menu_items(&menu.path)
            .into_iter()
            .find(|(_, l, _)| *l == label)
        {
            cx.emit(event);
        }
        cx.notify();
    }
}
