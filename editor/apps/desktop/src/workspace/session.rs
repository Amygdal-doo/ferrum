//! Session save / restore: the open folder (or root folders and workspace
//! file), the window's profile, pane layout, tabs, cursor and scroll
//! positions (`~/.ferrum/editor/session.json`). Hot exit adds the
//! unsaved buffers, as backup files the tabs refer to.

use std::collections::HashMap;
use std::path::PathBuf;

use ferrum_ui::prelude::*;
use ferrumeditor_core::profiles::DEFAULT_PROFILE;
use ferrumeditor_core::session::{self, PaneLayout, PaneSession, Session, TabSession};
use gpui::EntityId;

use super::{Pane, PaneItem, PaneNode, Workspace};
use crate::editor::EditorView;

/// Unsaved buffers written while saving a hot-exit session, one backup
/// per editor (an editor shown in two panes is written once).
struct Backups {
    dir: PathBuf,
    names: HashMap<EntityId, String>,
}

impl Backups {
    /// The backup holding `editor`'s unsaved contents, written on first
    /// use; `None` when it has nothing unsaved.
    fn backup(&mut self, editor: &Entity<EditorView>, cx: &App) -> Option<String> {
        let view = editor.read(cx);
        if !view.is_dirty() {
            return None;
        }
        if let Some(name) = self.names.get(&editor.entity_id()) {
            return Some(name.clone());
        }
        let name = format!("{}.txt", self.names.len());
        if let Err(error) = session::write_backup(&self.dir, &name, &view.state.text()) {
            eprintln!("ferrumeditor: could not keep unsaved changes: {error}");
            return None;
        }
        self.names.insert(editor.entity_id(), name.clone());
        Some(name)
    }
}

impl Workspace {
    pub(super) fn session_path(cx: &App) -> Option<std::path::PathBuf> {
        crate::settings::current(cx)
            .files
            .as_ref()
            .map(|f| f.session.clone())
    }

    /// The window's profile as the session keeps it (`None` for Default).
    fn session_profile(&self, cx: &App) -> Option<String> {
        let settings = self.settings(cx);
        settings.in_profile().then(|| settings.profile.clone())
    }

    /// Records the window's profile in the session file at once, so a
    /// crash keeps it.
    pub(super) fn save_session_profile(&self, cx: &App) {
        let Some(path) = Self::session_path(cx) else {
            return;
        };
        let mut saved = session::load(&path);
        saved.profile = self.session_profile(cx);
        if let Err(error) = session::save(&path, &saved) {
            eprintln!("ferrumeditor: could not save the session: {error}");
        }
    }

    /// The per-project tool pane layouts stored in the session file.
    pub(super) fn saved_tool_layouts(
        &self,
        cx: &App,
    ) -> std::collections::BTreeMap<String, ferrumeditor_core::tool_layout::ToolLayout> {
        Self::session_path(cx)
            .map(|path| session::load(&path).tools)
            .unwrap_or_default()
    }

    fn backups_dir(cx: &App) -> Option<PathBuf> {
        crate::settings::current(cx)
            .files
            .as_ref()
            .map(|f| f.backups_dir.clone())
    }

    pub fn save_session(&self, cx: &App) {
        self.write_session(None, &[], cx);
    }

    /// Hot exit: saves the session with every unsaved buffer (untitled
    /// ones too), including `others` from other windows, which join the
    /// active pane. False when there is nowhere to keep them.
    pub fn save_session_hot(&self, others: &[Entity<EditorView>], cx: &App) -> bool {
        let Some(dir) = Self::backups_dir(cx) else {
            return false;
        };
        if Self::session_path(cx).is_none() || session::clear_backups(&dir).is_err() {
            return false;
        }
        let mut backups = Backups {
            dir,
            names: HashMap::new(),
        };
        self.write_session(Some(&mut backups), others, cx)
    }

    /// Whether the last session holds unsaved buffers from a hot exit (to
    /// restore even when the window opens with files or without
    /// `restore_session`).
    pub fn unsaved_session_pending(cx: &App) -> bool {
        crate::settings::current(cx).config.hot_exit
            && Self::session_path(cx).is_some_and(|p| session::load(&p).has_backups())
    }

    fn write_session(
        &self,
        mut backups: Option<&mut Backups>,
        others: &[Entity<EditorView>],
        cx: &App,
    ) -> bool {
        let Some(path) = Self::session_path(cx) else {
            return false;
        };
        let order = self.layout.leaves();
        let active_id = self.panes.get(self.active_pane).map(|p| p.id);
        let mut layout = self.layout_session(&self.layout, &mut backups, cx);
        if backups.is_some() {
            let active = order
                .iter()
                .position(|id| Some(*id) == active_id)
                .unwrap_or(0);
            if let Some(pane) = layout.panes_mut().into_iter().nth(active) {
                for editor in others {
                    pane.tabs.extend(editor_tab(editor, &mut backups, cx));
                }
            }
        }
        // A remote folder is kept apart: its paths are not this machine's.
        let remote = self
            .remote_target()
            .zip(self.root.clone())
            .map(|(target, path)| session::RemoteFolder {
                target: target.clone(),
                path,
            });
        let local = remote.is_none();
        let saved = session::load(&path);
        let session = Session {
            folder: self.root.clone().filter(|_| local),
            layout,
            active_pane: order
                .iter()
                .position(|id| Some(*id) == active_id)
                .unwrap_or(0),
            tree_visible: self.tree_visible,
            tree_width: f32::from(self.tree_width),
            // Other windows' / earlier runs' projects keep their layouts.
            tools: {
                let mut tools = saved.tools;
                tools.extend(self.tool_layouts());
                tools
            },
            profile: self.session_profile(cx),
            workspace_file: self.workspace_file.clone().filter(|_| local),
            // One folder is `folder` alone, as before multi-root.
            roots: if self.roots.len() > 1 && local {
                self.root_paths()
            } else {
                Vec::new()
            },
            remote,
            recent_remote: saved.recent_remote,
        };
        if let Err(error) = session::save(&path, &session) {
            eprintln!("ferrumeditor: could not save the session: {error}");
            return false;
        }
        true
    }

    fn layout_session(
        &self,
        node: &PaneNode,
        backups: &mut Option<&mut Backups>,
        cx: &App,
    ) -> PaneLayout {
        match node {
            PaneNode::Leaf(id) => {
                PaneLayout::Pane(self.pane_index(*id).map_or_else(PaneSession::default, |i| {
                    pane_session(&self.panes[i], backups, cx)
                }))
            }
            PaneNode::Split { axis, children } => PaneLayout::Split {
                axis: *axis,
                children: children
                    .iter()
                    .map(|c| self.layout_session(c, backups, cx))
                    .collect(),
            },
        }
    }

    /// Restores the last session. Returns false when there was none.
    pub fn restore_session(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(path) = Self::session_path(cx) else {
            return false;
        };
        if !path.exists() {
            return false;
        }
        let saved = session::load(&path);
        if saved.has_backups() {
            // Restored once: later windows must not bring them back again.
            let mut rest = saved.clone();
            rest.drop_backups();
            session::save(&path, &rest).ok();
        }
        // The window it was saved from had this profile.
        let profile = saved.profile.as_deref().unwrap_or(DEFAULT_PROFILE);
        if !self.settings(cx).profile.eq_ignore_ascii_case(profile) {
            self.switch_profile(profile, window, cx);
        }
        self.tools.saved = saved.tools.clone();
        self.load_tool_layout(cx);
        // A remote folder: connect first, then the tabs (see `remote`).
        if let Some(remote) = saved.remote.clone() {
            let then = super::remote::AfterConnect::Restore(remote.path, Box::new(saved));
            self.connect_remote(remote.target, then, window, cx);
            return true;
        }
        self.restore_roots(&saved, window, cx);
        self.restore_layout(&saved, window, cx);
        true
    }

    /// The saved panes, tabs and tree of `saved` (after its folders).
    pub(super) fn restore_layout(
        &mut self,
        saved: &Session,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tree_visible = saved.tree_visible;
        self.tree_width = px(saved.tree_width.clamp(140., 600.));
        self.panes.clear();
        self.next_pane_id = 0;
        self.layout = self.restore_node(&saved.layout, window, cx);
        if self.panes.is_empty() {
            self.panes.push(Pane::new(self.next_pane_id));
            self.layout = PaneNode::Leaf(self.next_pane_id);
            self.next_pane_id += 1;
        }
        let order = self.layout.leaves();
        self.active_pane = order
            .get(saved.active_pane)
            .and_then(|id| self.pane_index(*id))
            .unwrap_or(0);
        self.sync_tool_views(window, cx);
        self.focus_active(window, cx);
        cx.notify();
    }

    /// The session's folders: its workspace file (with the folders the
    /// session had, which may differ from a `.code-workspace` we don't
    /// rewrite), else its root folders, else its one folder.
    fn restore_roots(&mut self, saved: &Session, window: &mut Window, cx: &mut Context<Self>) {
        let existing: Vec<PathBuf> = saved.roots.iter().filter(|r| r.is_dir()).cloned().collect();
        if let Some(file) = saved.workspace_file.as_deref().filter(|f| f.is_file())
            && self.open_workspace_file(file, window, cx)
        {
            if !existing.is_empty() && existing != self.root_paths() {
                let named = self.roots.clone();
                let roots = existing
                    .into_iter()
                    .map(|path| {
                        named
                            .iter()
                            .find(|r| r.path == path)
                            .cloned()
                            .unwrap_or_else(|| super::Root::new(path))
                    })
                    .collect();
                self.set_roots(roots, window, cx);
            }
            return;
        }
        if existing.len() > 1 {
            self.set_roots(
                existing.into_iter().map(super::Root::new).collect(),
                window,
                cx,
            );
        } else if let Some(folder) = saved.folder.clone().filter(|f| f.is_dir()) {
            self.set_root(folder, window, cx);
        }
    }

    fn restore_node(
        &mut self,
        layout: &PaneLayout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PaneNode {
        match layout {
            PaneLayout::Pane(saved) => {
                let id = self.next_pane_id;
                self.next_pane_id += 1;
                self.panes.push(Pane::new(id));
                self.active_pane = self.panes.len() - 1;
                let backups = Self::backups_dir(cx);
                for tab in &saved.tabs {
                    let unsaved = tab
                        .backup
                        .as_deref()
                        .zip(backups.as_deref())
                        .and_then(|(name, dir)| session::read_backup(dir, name));
                    let editor = if tab.is_untitled() {
                        let Some(text) = unsaved.as_deref() else {
                            continue;
                        };
                        let editor = {
                            let host = self.host.clone();
                            cx.new(|cx| EditorView::new_on(host, text, None, window, cx))
                        };
                        self.add_item(PaneItem::Editor(editor.clone()), window, cx);
                        Some(editor)
                    } else if self.host.fs().is_file(&tab.path) || unsaved.is_some() {
                        self.open_file(&tab.path, window, cx)
                    } else {
                        None
                    };
                    if let Some(editor) = editor {
                        editor.update(cx, |e, cx| {
                            if let Some(text) = &unsaved
                                && e.path.is_some()
                            {
                                e.restore_unsaved(text, cx);
                            }
                            e.state.go_to_point(tab.line, tab.column);
                            e.set_scroll_line(tab.scroll_line);
                        });
                    }
                }
                let pane = &mut self.panes[self.active_pane];
                pane.active = saved.active.min(pane.items.len().saturating_sub(1));
                PaneNode::Leaf(id)
            }
            PaneLayout::Split { axis, children } => {
                let children: Vec<PaneNode> = children
                    .iter()
                    .map(|c| self.restore_node(c, window, cx))
                    .collect();
                match children.len() {
                    0 => self.restore_node(&PaneLayout::default(), window, cx),
                    1 => children.into_iter().next().unwrap_or(PaneNode::Leaf(0)),
                    _ => PaneNode::Split {
                        axis: *axis,
                        children,
                    },
                }
            }
        }
    }
}

/// An editor's tab: files always; untitled buffers only with a backup
/// (hot exit); snapshot views never.
fn editor_tab(
    editor: &Entity<EditorView>,
    backups: &mut Option<&mut Backups>,
    cx: &App,
) -> Option<TabSession> {
    let backup = backups.as_deref_mut().and_then(|b| b.backup(editor, cx));
    let view = editor.read(cx);
    if view.read_only() || (view.path.is_none() && backup.is_none()) {
        return None;
    }
    let point = view.cursor_point();
    Some(TabSession {
        path: view.path.clone().unwrap_or_default(),
        line: point.row,
        column: point.col,
        scroll_line: view.scroll_line(),
        backup,
    })
}

fn pane_session(pane: &Pane, backups: &mut Option<&mut Backups>, cx: &App) -> PaneSession {
    let mut tabs = Vec::new();
    let mut active = 0;
    for (i, item) in pane.items.iter().enumerate() {
        let tab = match item {
            PaneItem::Editor(editor) => {
                let Some(tab) = editor_tab(editor, backups, cx) else {
                    continue;
                };
                tab
            }
            // Images reopen in a viewer.
            PaneItem::Viewer(viewer) => TabSession {
                path: viewer.read(cx).path.clone(),
                ..TabSession::default()
            },
            // Notebooks reopen from their file.
            PaneItem::Notebook(notebook) => TabSession {
                path: notebook.read(cx).path.clone(),
                ..TabSession::default()
            },
            PaneItem::Preview(..) | PaneItem::Diff(_) => continue,
        };
        if i == pane.active {
            active = tabs.len();
        }
        tabs.push(tab);
    }
    PaneSession { tabs, active }
}
