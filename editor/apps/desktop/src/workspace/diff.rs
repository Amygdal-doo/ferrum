//! Side-by-side diffs as tabs: "Git: Compare with HEAD" (the active file,
//! unsaved edits included, against its last commit), "Git: Compare
//! With…" (the active file and one picked in a dialog), "Git: Compare
//! Selected Files" (the tree's selection and the active file, else two
//! picked files) and the tree's "Compare with Active File".

use std::path::{Path, PathBuf};

use ferrum_ui::prelude::*;
use ferrumeditor_core::host::Fs;
use gpui::PathPromptOptions;

use super::{PaneItem, Workspace};
use crate::diff_view::{DiffSide, DiffView};

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

fn read_side(fs: &dyn Fs, path: &Path) -> Result<DiffSide, String> {
    let file = ferrumeditor_core::files::load_with(fs, path)
        .map_err(|e| format!("Could not read {}: {e}", file_name(path)))?;
    Ok(DiffSide {
        label: path.display().to_string().into(),
        text: file.text,
    })
}

impl Workspace {
    /// Opens a diff tab in the active pane.
    pub(super) fn open_diff(
        &mut self,
        left: DiffSide,
        right: DiffSide,
        title: String,
        icon_path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.new(|cx| DiffView::new(left, right, title, icon_path, cx));
        self.add_item(PaneItem::Diff(view), window, cx);
    }

    /// The active editor's text and file, for comparing.
    fn active_side(&self, cx: &App) -> Option<(DiffSide, Option<PathBuf>)> {
        let editor = self.active_editor()?;
        let editor = editor.read(cx);
        let label = match &editor.path {
            Some(path) => format!("{} (working copy)", path.display()),
            None => "untitled".to_string(),
        };
        Some((
            DiffSide {
                label: label.into(),
                text: editor.state.text(),
            },
            editor.path.clone(),
        ))
    }

    pub(super) fn compare_with_head(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.active_editor() else {
            self.info("Open a file to compare with HEAD", cx);
            return;
        };
        let (repo, path) = {
            let editor = editor.read(cx);
            (editor.git_repo.clone(), editor.path.clone())
        };
        let (Some(repo), Some(path)) = (repo, path) else {
            self.info("The file is not in a git repository", cx);
            return;
        };
        let lookup = (repo.clone(), path.clone());
        let host = self.host.clone();
        cx.spawn_in(window, async move |this, cx| {
            let head = cx
                .background_executor()
                .spawn(async move {
                    ferrumeditor_core::git::head_contents_with(&*host, &lookup.0, &lookup.1)
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                let Some(head) = head else {
                    this.info(format!("{} is not in HEAD", file_name(&path)), cx);
                    return;
                };
                let Some((current, _)) = this.active_side(cx) else {
                    return;
                };
                let left = DiffSide {
                    label: format!("{} (HEAD)", path.display()).into(),
                    text: head,
                };
                let title = format!("{} ↔ HEAD", file_name(&path));
                this.open_diff(left, current, title, Some(path), window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Compares the active file (left) with `other` (right).
    pub(super) fn compare_active_with(
        &mut self,
        other: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((current, path)) = self.active_side(cx) else {
            self.info("Open a file to compare with", cx);
            return;
        };
        if path.as_deref() == Some(other.as_path()) {
            self.info("That is the active file", cx);
            return;
        }
        match read_side(self.host.fs(), &other) {
            Ok(right) => {
                let left_name = path.as_deref().map_or("untitled".to_string(), file_name);
                let title = format!("{left_name} ↔ {}", file_name(&other));
                self.open_diff(current, right, title, path, window, cx);
            }
            Err(error) => self.error(error, cx),
        }
    }

    /// Compares two files on disk.
    pub(super) fn compare_files(
        &mut self,
        left: &Path,
        right: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fs = self.host.fs();
        match (read_side(fs, left), read_side(fs, right)) {
            (Ok(l), Ok(r)) => {
                let title = format!("{} ↔ {}", file_name(left), file_name(right));
                self.open_diff(l, r, title, Some(left.to_path_buf()), window, cx);
            }
            (Err(error), _) | (_, Err(error)) => self.error(error, cx),
        }
    }

    /// Picks files in a dialog: one is compared with the active file, two
    /// with each other.
    pub(super) fn compare_with_dialog(
        &mut self,
        two: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The dialog picks files on this machine.
        if !self.local_only("Comparing files picked in a dialog", cx) {
            return;
        }
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: two,
            prompt: Some("Compare".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| match paths.as_slice() {
                [one] => this.compare_active_with(one.clone(), window, cx),
                [left, right] => this.compare_files(left, right, window, cx),
                _ => this.info("Pick one or two files to compare", cx),
            })
            .ok();
        })
        .detach();
    }

    /// The tree's selected file against the active one; without such a
    /// pair, two files picked in a dialog.
    pub(super) fn compare_selected_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self
            .tree
            .as_ref()
            .and_then(|tree| tree.read(cx).selected_path().map(Path::to_path_buf))
            .filter(|p| self.host.fs().is_file(p));
        let active = self.active_path(cx);
        match selected {
            Some(selected) if active.is_some() && active.as_ref() != Some(&selected) => {
                self.compare_active_with(selected, window, cx)
            }
            _ => self.compare_with_dialog(true, window, cx),
        }
    }
}

#[cfg(test)]
impl Workspace {
    /// The active pane's active item, if it is a diff.
    pub fn active_diff(&self) -> Option<Entity<DiffView>> {
        match self.panes.get(self.active_pane)?.active_item()? {
            PaneItem::Diff(diff) => Some(diff.clone()),
            _ => None,
        }
    }
}
