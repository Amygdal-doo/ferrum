//! This machine: `std::fs`, `std::process`, `notify` and `trash`, exactly as
//! FerrumIDE used them before there was a host seam.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::AtomicBool;

use notify::Watcher as _;

use crate::fs::{DirEntryInfo, Fs, Metadata, Watch, WatchCallback};
use crate::login::login_shell_path;
use crate::process::{ExitStatus, Process, ProcessSpec, StdioMode};
use crate::query::{FindError, SearchQuery};
use crate::search::{ProjectSearchResult, SearchLimits, list_local_files, search_local};
use crate::{Host, HostId, TerminalEndpoint};

/// This machine's file system.
#[derive(Debug, Clone, Copy, Default)]
pub struct LocalFs;

impl Fs for LocalFs {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        std::fs::read(path)
    }

    fn write_atomic(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        let dir = path.parent().unwrap_or(Path::new("."));
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
        let tmp = dir.join(format!(".{name}.ferrum-tmp"));
        std::fs::write(&tmp, bytes)?;
        if let Ok(metadata) = std::fs::metadata(path) {
            let _ = std::fs::set_permissions(&tmp, metadata.permissions());
        }
        std::fs::rename(&tmp, path).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
    }

    fn metadata(&self, path: &Path) -> io::Result<Metadata> {
        let metadata = std::fs::metadata(path)?;
        Ok(Metadata {
            is_dir: metadata.is_dir(),
            is_file: metadata.is_file(),
            len: metadata.len(),
            modified: metadata.modified().ok(),
        })
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        path.canonicalize()
    }

    fn read_dir(&self, dir: &Path) -> io::Result<Vec<DirEntryInfo>> {
        let mut entries = Vec::new();
        for entry in std::fs::read_dir(dir)? {
            let Ok(entry) = entry else { continue };
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            // Follows symlinks so a link to a folder behaves like a folder.
            let is_dir = std::fs::metadata(&path).is_ok_and(|m| m.is_dir());
            entries.push(DirEntryInfo { path, name, is_dir });
        }
        Ok(entries)
    }

    fn create_file(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map(|_| ())
    }

    fn create_dir(&self, path: &Path) -> io::Result<()> {
        if path.exists() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "already exists",
            ));
        }
        std::fs::create_dir_all(path)
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        if to.exists() && !same_file_ignoring_case(from, to) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "target already exists",
            ));
        }
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::rename(from, to)
    }

    fn trash(&self, path: &Path) -> io::Result<()> {
        trash::delete(path).map_err(io::Error::other)
    }

    fn list_files(&self, root: &Path, limit: usize) -> Vec<PathBuf> {
        list_local_files(root, limit)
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
        search_local(root, query, limits, cancel, allow, buffers)
    }

    fn watch(
        &self,
        path: &Path,
        recursive: bool,
        on_change: WatchCallback,
    ) -> io::Result<Box<dyn Watch>> {
        let mut watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                let Ok(event) = event else { return };
                if matches!(event.kind, notify::EventKind::Access(_)) || event.paths.is_empty() {
                    return;
                }
                on_change(event.paths);
            })
            .map_err(io::Error::other)?;
        let mode = if recursive {
            notify::RecursiveMode::Recursive
        } else {
            notify::RecursiveMode::NonRecursive
        };
        watcher.watch(path, mode).map_err(io::Error::other)?;
        Ok(Box::new(LocalWatch(watcher)))
    }
}

/// Renaming `a.txt` to `A.txt` on a case-insensitive file system.
fn same_file_ignoring_case(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

struct LocalWatch(#[allow(dead_code)] notify::RecommendedWatcher);

impl Watch for LocalWatch {}

/// A process on this machine.
pub struct LocalProcess {
    child: Child,
}

impl LocalProcess {
    pub fn new(child: Child) -> Self {
        Self { child }
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    /// The exit status if the process has ended, without blocking (a
    /// remote server polls this so `kill` is never stuck behind `wait`).
    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.child.try_wait().map(|s| s.map(ExitStatus::from))
    }
}

impl Process for LocalProcess {
    fn take_stdin(&mut self) -> Option<Box<dyn Write + Send>> {
        self.child
            .stdin
            .take()
            .map(|s| Box::new(s) as Box<dyn Write + Send>)
    }

    fn take_stdout(&mut self) -> Option<Box<dyn Read + Send>> {
        self.child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>)
    }

    fn take_stderr(&mut self) -> Option<Box<dyn Read + Send>> {
        self.child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>)
    }

    fn kill(&mut self) -> io::Result<()> {
        self.child.kill()
    }

    fn wait(&mut self) -> io::Result<ExitStatus> {
        self.child.wait().map(ExitStatus::from)
    }
}

fn stdio(mode: StdioMode) -> Stdio {
    match mode {
        StdioMode::Piped => Stdio::piped(),
        StdioMode::Null => Stdio::null(),
    }
}

/// This machine.
#[derive(Debug, Clone, Copy, Default)]
pub struct LocalHost;

impl LocalHost {
    /// Starts `spec` as a [`std::process::Child`] (for callers that need the
    /// concrete process, e.g. its pid).
    pub fn spawn_local(&self, spec: &ProcessSpec) -> io::Result<LocalProcess> {
        let mut command = Command::new(&spec.program);
        command
            .args(&spec.args)
            .stdin(stdio(spec.stdin))
            .stdout(stdio(spec.stdout))
            .stderr(stdio(spec.stderr));
        if let Some(cwd) = &spec.cwd {
            command.current_dir(cwd);
        }
        for (key, value) in &spec.env {
            command.env(key, value);
        }
        command.spawn().map(LocalProcess::new)
    }
}

impl Host for LocalHost {
    fn id(&self) -> HostId {
        HostId::Local
    }

    fn fs(&self) -> &dyn Fs {
        &LocalFs
    }

    fn spawn(&self, spec: &ProcessSpec) -> io::Result<Box<dyn Process>> {
        Ok(Box::new(self.spawn_local(spec)?))
    }

    fn login_env(&self) -> HashMap<String, String> {
        login_shell_path()
            .map(|path| HashMap::from([("PATH".to_string(), path)]))
            .unwrap_or_default()
    }

    fn terminal_endpoint(&self) -> TerminalEndpoint {
        TerminalEndpoint::Local
    }
}
