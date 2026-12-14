//! The machine the window's project lives on (`Workspace::host`): this
//! one, or another reached through `ferrum-remote-server`. Files, the
//! tree, search, tasks, git and language servers go through it; features
//! that only make sense on this machine check [`Workspace::local_only`].

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use ferrum_ui::prelude::*;
use ferrumeditor_core::host::{
    DirEntryInfo, FindError, Fs, Host, Metadata, ProjectSearchResult, SearchLimits, SearchQuery,
    Watch, WatchCallback,
};

use super::Workspace;

impl Workspace {
    /// Makes `host` the project's machine (before a folder is opened on
    /// it): the tree, the watcher and new editors use it from now on.
    /// "Open Remote Folder…" (remote PR4) calls it; tests do now.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn set_host(&mut self, host: Arc<dyn Host>, window: &mut Window, cx: &mut Context<Self>) {
        self.host = host;
        self.tree = None;
        self.file_list = None;
        self.start_watcher(window, cx);
        cx.notify();
    }

    /// True on this machine; otherwise shows that `feature` needs a local
    /// project and returns false.
    pub(crate) fn local_only(&mut self, feature: &str, cx: &mut Context<Self>) -> bool {
        if self.host.id().is_local() {
            return true;
        }
        self.info(
            format!(
                "{feature} works on local projects only (this one is on {})",
                self.host.id()
            ),
            cx,
        );
        false
    }
}

/// Deletes `path` (a folder only when empty, unless `recursive`). `Fs`
/// has no delete yet, so on another machine it goes to that machine's
/// trash instead.
pub(crate) fn remove_path(host: &dyn Host, path: &Path, recursive: bool) -> io::Result<()> {
    if !host.id().is_local() {
        return host.fs().trash(path);
    }
    if path.is_dir() && recursive {
        std::fs::remove_dir_all(path)
    } else if path.is_dir() {
        std::fs::remove_dir(path)
    } else {
        std::fs::remove_file(path)
    }
}

/// A host's file system as an owned `Arc<dyn Fs>` (for a `FileTree`).
pub(crate) fn host_fs(host: Arc<dyn Host>) -> Arc<dyn Fs> {
    Arc::new(HostFs(host))
}

struct HostFs(Arc<dyn Host>);

impl Fs for HostFs {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        self.0.fs().read(path)
    }

    fn write_atomic(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        self.0.fs().write_atomic(path, bytes)
    }

    fn metadata(&self, path: &Path) -> io::Result<Metadata> {
        self.0.fs().metadata(path)
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        self.0.fs().canonicalize(path)
    }

    fn read_dir(&self, dir: &Path) -> io::Result<Vec<DirEntryInfo>> {
        self.0.fs().read_dir(dir)
    }

    fn create_file(&self, path: &Path) -> io::Result<()> {
        self.0.fs().create_file(path)
    }

    fn create_dir(&self, path: &Path) -> io::Result<()> {
        self.0.fs().create_dir(path)
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.0.fs().rename(from, to)
    }

    fn trash(&self, path: &Path) -> io::Result<()> {
        self.0.fs().trash(path)
    }

    fn list_files(&self, root: &Path, limit: usize) -> Vec<PathBuf> {
        self.0.fs().list_files(root, limit)
    }

    fn search(
        &self,
        root: &Path,
        query: &SearchQuery,
        limits: &SearchLimits,
        cancel: &AtomicBool,
        allow: &dyn Fn(&Path) -> bool,
        buffers: &HashMap<PathBuf, String>,
    ) -> Result<ProjectSearchResult, FindError> {
        self.0
            .fs()
            .search(root, query, limits, cancel, allow, buffers)
    }

    fn watch(
        &self,
        path: &Path,
        recursive: bool,
        on_change: WatchCallback,
    ) -> io::Result<Box<dyn Watch>> {
        self.0.fs().watch(path, recursive, on_change)
    }
}
