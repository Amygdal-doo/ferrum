//! The file-system half of a host.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::SystemTime;

use crate::query::{FindError, SearchQuery};
use crate::search::{ProjectSearchResult, SearchLimits};

/// Modification time and size, used to notice changes on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct DiskStamp {
    pub modified: Option<SystemTime>,
    pub len: u64,
}

/// What [`Fs::metadata`] reports (symlinks followed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Metadata {
    pub is_dir: bool,
    pub is_file: bool,
    pub len: u64,
    pub modified: Option<SystemTime>,
}

impl Metadata {
    pub fn stamp(&self) -> DiskStamp {
        DiskStamp {
            modified: self.modified,
            len: self.len,
        }
    }
}

/// One entry of a directory listing.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct DirEntryInfo {
    pub path: PathBuf,
    pub name: String,
    /// Symlinks are followed, so a link to a folder is a folder.
    pub is_dir: bool,
}

/// Called with the paths that changed (never for mere reads).
pub type WatchCallback = Box<dyn Fn(Vec<PathBuf>) + Send + Sync + 'static>;

/// A running watch; dropping it stops the events.
pub trait Watch: Send {}

/// A host's file system. Paths are the host's own (absolute) paths.
pub trait Fs: Send + Sync {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>>;

    /// Writes via a temporary file in the same folder and renames it over
    /// the target, keeping the original file's permissions.
    fn write_atomic(&self, path: &Path, bytes: &[u8]) -> io::Result<()>;

    fn metadata(&self, path: &Path) -> io::Result<Metadata>;

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf>;

    /// The entries of `dir` in no particular order, nothing filtered out.
    fn read_dir(&self, dir: &Path) -> io::Result<Vec<DirEntryInfo>>;

    /// Creates an empty file (and missing parent folders); fails if it exists.
    fn create_file(&self, path: &Path) -> io::Result<()>;

    /// Creates a folder (and missing parents); fails if it already exists.
    fn create_dir(&self, path: &Path) -> io::Result<()>;

    /// Renames / moves, creating missing parents of `to`; refuses to
    /// overwrite an existing target (a case-only rename is allowed).
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;

    /// Moves a file or folder to the trash.
    fn trash(&self, path: &Path) -> io::Result<()>;

    /// Files under `root` relative to it, in name order, honouring ignore
    /// files, including dotfiles but never `.git` or `.DS_Store`; at most
    /// `limit` entries.
    fn list_files(&self, root: &Path, limit: usize) -> Vec<PathBuf>;

    /// Find in files under `root`: files whose path relative to `root` pass
    /// `allow`, with the files in `buffers` (absolute path → text) read from
    /// there instead of disk. Setting `cancel` stops at the next file.
    fn search(
        &self,
        root: &Path,
        query: &SearchQuery,
        limits: &SearchLimits,
        cancel: &AtomicBool,
        allow: &dyn Fn(&Path) -> bool,
        buffers: &HashMap<PathBuf, String>,
    ) -> Result<ProjectSearchResult, FindError>;

    /// Watches `path` (and below it when `recursive`).
    fn watch(
        &self,
        path: &Path,
        recursive: bool,
        on_change: WatchCallback,
    ) -> io::Result<Box<dyn Watch>>;

    fn read_to_string(&self, path: &Path) -> io::Result<String> {
        String::from_utf8(self.read(path)?).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "stream did not contain valid UTF-8",
            )
        })
    }

    fn stamp(&self, path: &Path) -> io::Result<DiskStamp> {
        Ok(self.metadata(path)?.stamp())
    }

    fn exists(&self, path: &Path) -> bool {
        self.metadata(path).is_ok()
    }

    fn is_file(&self, path: &Path) -> bool {
        self.metadata(path).is_ok_and(|m| m.is_file)
    }

    fn is_dir(&self, path: &Path) -> bool {
        self.metadata(path).is_ok_and(|m| m.is_dir)
    }
}
