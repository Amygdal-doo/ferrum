//! The `git:*` commands: ⌥⌘G / ⌃⇧G toggle the Git pane (FerrumGIT's view,
//! embedded); "Open in FerrumGIT app" launches the stand-alone app on the
//! project. With several root folders both use the active file's
//! repository (else the first root's), and the status bar shows its
//! branch.

use std::path::{Path, PathBuf};

use ferrum_ui::prelude::*;
use ferrumeditor_core::git;
use ferrumeditor_core::tool_layout::ToolKind;

use super::{Workspace, find_on_path};
use crate::registry::CommandRegistry;

/// The active file's repository and branch, followed while rendering.
#[derive(Default)]
pub(super) struct ActiveRepo {
    /// The file they were found for.
    file: Option<PathBuf>,
    pub repo: Option<PathBuf>,
    pub branch: Option<String>,
}

impl Workspace {
    /// The repository git actions use: with several roots the active
    /// file's (when it is in one of them), else the first root.
    pub(crate) fn git_repo(&self) -> Option<PathBuf> {
        self.active_repo
            .repo
            .clone()
            .filter(|_| self.roots.len() > 1)
            .or_else(|| self.root.clone())
    }

    /// Follows the active file's repository: the Git pane moves to it and
    /// the status bar shows its branch (several roots only).
    pub(super) fn follow_active_repo(&mut self, cx: &mut Context<Self>) {
        let file = self
            .active_path(cx)
            .filter(|p| self.roots.len() > 1 && self.root_of(p).is_some());
        if file == self.active_repo.file {
            return;
        }
        let fs = self.host.fs();
        let repo = file.as_deref().and_then(|f| git::repo_root_with(fs, f));
        let moved = repo.is_some() && repo != self.active_repo.repo;
        self.active_repo = ActiveRepo {
            branch: repo
                .as_deref()
                .and_then(|r| git::current_branch_with(fs, r)),
            file,
            repo,
        };
        if moved && let (Some(view), Some(repo)) = (self.tools.git.clone(), self.git_repo()) {
            view.update(cx, |g, cx| g.set_repo(&repo, cx));
        }
    }

    /// The branch the status bar shows for the active file (several
    /// roots), after following it as rendering does.
    #[cfg(test)]
    pub fn active_branch(&mut self, cx: &mut Context<Self>) -> Option<String> {
        self.follow_active_repo(cx);
        self.active_repo
            .branch
            .clone()
            .filter(|_| self.roots.len() > 1)
    }

    /// The branch may have changed (`.git` was written).
    pub(super) fn refresh_active_branch(&mut self) {
        self.active_repo.branch = self
            .active_repo
            .repo
            .as_deref()
            .and_then(|r| git::current_branch_with(self.host.fs(), r));
    }
}

pub(super) fn register(r: &mut CommandRegistry) {
    for name in ["git:toggle-view", "git:show-panel"] {
        r.register(name, |w, window, cx| {
            // FerrumGIT's view runs git on this machine.
            if w.local_only("The Git pane", cx) {
                w.toggle_tool_focus(ToolKind::Git, window, cx)
            }
        });
    }
    r.register("git:open-in-ferrumgit", |w, _, cx| {
        if !w.local_only("Open in FerrumGIT", cx) {
            return;
        }
        let Some(root) = w.git_repo() else {
            w.info("Open a folder first", cx);
            return;
        };
        match open_in_ferrumgit(&root) {
            Ok(()) => w.info("Opened in FerrumGIT", cx),
            Err(error) => w.error(error, cx),
        }
    });
}

/// Starts the FerrumGIT app on `repo`: the `ferrumgit` binary on PATH,
/// else (macOS) the installed app bundle.
fn open_in_ferrumgit(repo: &Path) -> Result<(), String> {
    if let Some(binary) = find_on_path("ferrumgit") {
        return std::process::Command::new(binary)
            .arg(repo)
            .current_dir(repo)
            .spawn()
            .map(drop)
            .map_err(|e| format!("Could not open FerrumGIT: {e}"));
    }
    if cfg!(target_os = "macos") {
        let status = std::process::Command::new("open")
            .args(["-a", "FerrumGIT"])
            .arg(repo)
            .status()
            .map_err(|e| format!("Could not open FerrumGIT: {e}"))?;
        if status.success() {
            return Ok(());
        }
    }
    Err("FerrumGIT is not installed (no `ferrumgit` on PATH)".into())
}
