//! Moving files and folders by dragging them in the tree view: into the
//! folder dropped on (or beside the file dropped on). A name already there
//! is replaced only after asking; open tabs follow the move. There is no
//! undo (the tree's other file operations have none either): drag it back.

use std::path::{Path, PathBuf};

use ferrum_ui::prelude::*;
use ferrumeditor_core::host::Host;
use gpui::PromptLevel;

use super::Workspace;

/// Why a move can't happen, or `None` when it can.
fn refusal(from: &Path, to_dir: &Path) -> Option<&'static str> {
    if from.parent() == Some(to_dir) {
        return Some("");
    }
    if to_dir.starts_with(from) {
        return Some("A folder can't move into itself");
    }
    None
}

/// Deletes the item a move replaces. `Fs` has no delete yet, so on
/// another machine it goes to that machine's trash instead.
fn remove_for_replace(host: &dyn Host, target: &Path) -> std::io::Result<()> {
    if !host.id().is_local() {
        return host.fs().trash(target);
    }
    if target.is_dir() {
        std::fs::remove_dir_all(target)
    } else {
        std::fs::remove_file(target)
    }
}

impl Workspace {
    pub(super) fn move_tree_entry(
        &mut self,
        from: PathBuf,
        to_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(reason) = refusal(&from, &to_dir) {
            if !reason.is_empty() {
                self.error(reason, cx);
            }
            return;
        }
        let Some(name) = from.file_name().map(|n| n.to_os_string()) else {
            return;
        };
        let target = to_dir.join(&name);
        if !self.host.fs().exists(&target) {
            self.finish_move(&from, &target, window, cx);
            return;
        }
        let shown = name.to_string_lossy().to_string();
        let folder = to_dir.file_name().map_or_else(
            || to_dir.display().to_string(),
            |n| n.to_string_lossy().to_string(),
        );
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("Replace “{shown}” in “{folder}”?"),
            Some("An item with this name is already there. Replacing it deletes it."),
            &["Replace", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            this.update_in(cx, |this, window, cx| {
                let removed = remove_for_replace(&*this.host, &target);
                if let Err(error) = removed {
                    this.error(format!("{}: {error}", target.display()), cx);
                    return;
                }
                // Tabs of the replaced item now show a file that is gone.
                this.close_tabs_under(&target, window, cx);
                this.finish_move(&from, &target, window, cx);
            })
            .ok();
        })
        .detach();
    }

    fn finish_move(
        &mut self,
        from: &Path,
        target: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = ferrumeditor_core::file_tree::rename_with(self.host.fs(), from, target)
        {
            self.error(format!("Could not move {}: {error}", from.display()), cx);
            return;
        }
        self.retarget_editors(from, target, cx);
        if let Some(tree) = self.tree.clone() {
            tree.update(cx, |tree, cx| {
                tree.refresh(cx);
                tree.reveal(target, cx);
            });
        }
        self.file_list = None;
        if let Some(store) = crate::lsp_store::LspStore::global(cx) {
            store
                .read(cx)
                .files_changed(&[from.to_path_buf(), target.to_path_buf()]);
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Closes (without asking) every tab showing `path` or a file in it.
    pub(super) fn close_tabs_under(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for p in 0..self.panes.len() {
            let Some(pane) = self.panes.get(p) else {
                continue;
            };
            let doomed: Vec<usize> = pane
                .items
                .iter()
                .enumerate()
                .filter(|(_, item)| item.path(cx).is_some_and(|f| f.starts_with(path)))
                .map(|(i, _)| i)
                .collect();
            for i in doomed.into_iter().rev() {
                self.remove_item(p, i, window, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_moves_into_itself_and_ignores_no_ops() {
        let root = Path::new("/p");
        assert_eq!(refusal(&root.join("a.txt"), root), Some(""));
        assert_eq!(
            refusal(&root.join("src"), &root.join("src/inner")),
            Some("A folder can't move into itself")
        );
        assert_eq!(
            refusal(&root.join("src"), &root.join("src")),
            Some("A folder can't move into itself")
        );
        assert_eq!(refusal(&root.join("a.txt"), &root.join("src")), None);
    }
}
