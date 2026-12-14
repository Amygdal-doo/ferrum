//! File watching: every root folder (tree refresh, reload changed files
//! and images, git branch), the folders of the active profile's settings
//! files plus `themes/` and `icon-themes/` (applied live), and the roots'
//! `.ferrum/editor.toml` / `.vscode/settings.json`. The roots are watched
//! through the workspace's host (`Fs::watch`); events are collected on a
//! channel and drained on a timer.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use ferrum_ui::prelude::*;
use ferrumeditor_core::host::{Fs, Host, LocalFs, Watch, WatchCallback};

use super::Workspace;
use crate::settings::Settings;

const POLL: Duration = Duration::from_millis(300);

pub struct Watcher {
    /// Owns the watches: dropping it stops them.
    _task: Task<()>,
}

impl Workspace {
    pub(crate) fn start_watcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.watcher = None;
        // Tests drive `on_fs_changes` directly; starting an FSEvents stream
        // would make every workspace test hang whenever fseventsd stalls.
        // A remote host's watches arrive over its connection, so tests on
        // one do watch.
        let local = self.host.id().is_local();
        if cfg!(test) && local {
            return;
        }
        // A root inside another is watched with it.
        let roots: Vec<PathBuf> = self
            .root_paths()
            .into_iter()
            .filter(|root| {
                !self
                    .roots
                    .iter()
                    .any(|other| &other.path != root && root.starts_with(&other.path))
            })
            .collect();
        // Settings, themes and icon themes are always on this machine.
        let settings_dirs = if cfg!(test) {
            Vec::new()
        } else {
            cx.global::<Settings>().watched_dirs()
        };
        let host = self.host.clone();
        let (sender, receiver) = channel::<Vec<PathBuf>>();
        let task = cx.spawn_in(window, async move |this, cx| {
            // Off the UI thread: a remote watch is a round trip.
            let _watches = cx
                .background_executor()
                .spawn(async move { watch(&*host, roots, settings_dirs, sender) })
                .await;
            loop {
                cx.background_executor().timer(POLL).await;
                let paths = drain(&receiver);
                if paths.is_empty() {
                    continue;
                }
                if this
                    .update_in(cx, |this, window, cx| this.on_fs_changes(paths, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        self.watcher = Some(Watcher { _task: task });
    }

    pub(crate) fn on_fs_changes(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let settings_changed = cx.global::<Settings>().files.as_ref().is_some_and(|files| {
            paths
                .iter()
                .any(|p| files.is_settings_file(p) || files.is_theme_path(p))
        });
        if settings_changed {
            self.reload_settings(cx);
        } else if paths.iter().any(|p| self.is_project_settings_path(p)) {
            self.load_project_settings(cx);
        }
        let in_git = |p: &PathBuf| p.components().any(|c| c.as_os_str() == ".git");
        // Build output churns constantly; don't refresh the tree for it.
        let noisy = |p: &PathBuf| {
            p.components()
                .any(|c| matches!(c.as_os_str().to_str(), Some("target" | "node_modules")))
        };
        if paths.iter().any(in_git) {
            self.project_bar
                .update(cx, |bar, cx| bar.refresh_branch(cx));
            for editor in self.all_editors() {
                editor.update(cx, |e, cx| e.load_git_base(cx));
            }
            // The roots' headers and the status bar show branches.
            self.refresh_active_branch();
            if self.roots.len() > 1
                && let Some(tree) = self.tree.clone()
            {
                tree.update(cx, |tree, cx| tree.refresh(cx));
            }
        }
        let roots = self.root_paths();
        if paths
            .iter()
            .any(|p| roots.iter().any(|root| p.starts_with(root)) && !in_git(p) && !noisy(p))
        {
            self.file_list = None;
            if let Some(tree) = self.tree.clone() {
                tree.update(cx, |tree, cx| tree.refresh(cx));
            }
        }
        self.update_code_index(&paths, cx);
        let open_changed = self
            .all_editors()
            .iter()
            .any(|e| e.read(cx).path.as_ref().is_some_and(|p| paths.contains(p)));
        if open_changed {
            self.check_disk_changes(window, cx);
        }
        // Viewers have no edits to lose: they just re-read the file.
        for viewer in self.all_viewers() {
            if paths.contains(&viewer.read(cx).path) {
                viewer.update(cx, |viewer, cx| viewer.reload(cx));
            }
        }
        cx.notify();
    }

    /// Re-reads every settings file and applies it to the running app.
    pub fn reload_settings(&mut self, cx: &mut Context<Self>) {
        let next = cx.global::<Settings>().reload();
        self.apply_new_settings(next, "Settings reloaded", cx);
    }

    /// Makes `next` the app's settings and applies them to this window,
    /// with a notice of their problems (else `done`).
    pub(super) fn apply_new_settings(
        &mut self,
        next: Settings,
        done: &str,
        cx: &mut Context<Self>,
    ) {
        let mut problems = next.problems.clone();
        problems.extend(crate::actions::apply_keymap(&next.keymap, cx));
        let theme = next.theme.clone();
        cx.set_global(next);
        crate::theme_apply::apply(&theme, cx);
        // A default editor theme follows the suite's choice again.
        ferrum_ui::appearance::reapply(cx);
        crate::actions::set_menus(cx);
        for editor in self.all_editors() {
            editor.update(cx, |e, cx| e.apply_settings(cx));
        }
        self.refresh_trust(cx);
        match problems.first() {
            Some(first) => {
                let more = problems.len() - 1;
                let suffix = if more > 0 {
                    format!(" (+{more} more)")
                } else {
                    String::new()
                };
                self.error(format!("{first}{suffix}"), cx);
            }
            None => self.info(done.to_string(), cx),
        }
    }
}

/// Watches the roots on `host` (recursively) and the settings folders on
/// this machine; every change is sent on `sender`.
fn watch(
    host: &dyn Host,
    roots: Vec<PathBuf>,
    settings_dirs: Vec<(PathBuf, bool)>,
    sender: Sender<Vec<PathBuf>>,
) -> Vec<Box<dyn Watch>> {
    let callback = |sender: &Sender<Vec<PathBuf>>| -> WatchCallback {
        let sender = sender.clone();
        Box::new(move |paths| {
            sender.send(paths).ok();
        })
    };
    let mut watches = Vec::new();
    let targets = roots
        .into_iter()
        .map(|root| (host.fs(), root, true))
        .chain(
            settings_dirs
                .into_iter()
                .filter(|(dir, _)| LocalFs.exists(dir))
                .map(|(dir, recursive)| (&LocalFs as &dyn Fs, dir, recursive)),
        );
    for (fs, dir, recursive) in targets {
        match fs.watch(&dir, recursive, callback(&sender)) {
            Ok(watch) => watches.push(watch),
            Err(error) => eprintln!("ferrumeditor: cannot watch {}: {error}", dir.display()),
        }
    }
    watches
}

fn drain(receiver: &Receiver<Vec<PathBuf>>) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = Vec::new();
    for path in receiver.try_iter().flatten() {
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths
}
