//! The server's file system, one request per call.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

use ferrumeditor_host::{
    DirEntryInfo, FindError, Fs, Metadata, ProjectSearchResult, SearchLimits, SearchQuery, Watch,
    WatchCallback,
};
use ferrumeditor_remote_proto::{Request, Response, WatchId};

use crate::conn::lock;
use crate::{Inner, WatchEntry, unexpected};

pub(crate) struct RemoteFs {
    pub(crate) inner: Arc<Inner>,
}

impl RemoteFs {
    fn call(&self, req: Request) -> io::Result<Response> {
        self.inner.conn()?.call(req)
    }

    fn unit(&self, req: Request) -> io::Result<()> {
        match self.call(req)? {
            Response::Unit => Ok(()),
            other => unexpected(other),
        }
    }

    fn paths(&self, req: Request) -> io::Result<Vec<PathBuf>> {
        match self.call(req)? {
            Response::Paths(paths) => Ok(paths),
            other => unexpected(other),
        }
    }

    /// The `allow` mask is a closure, which cannot cross the wire: the
    /// server lists the files the search would visit, the mask is applied
    /// here, and the search runs over the files it let through.
    fn search_remote(
        &self,
        root: &Path,
        query: &SearchQuery,
        limits: &SearchLimits,
        cancel: &AtomicBool,
        allow: &dyn Fn(&Path) -> bool,
        buffers: &HashMap<PathBuf, String>,
    ) -> io::Result<Result<ProjectSearchResult, FindError>> {
        let conn = self.inner.conn()?;
        let all = self.paths(Request::SearchFiles {
            root: root.to_path_buf(),
        })?;
        let total = all.len();
        let allowed: Vec<PathBuf> = all.into_iter().filter(|rel| allow(rel)).collect();
        let only = (allowed.len() < total).then_some(allowed);
        let buffers = buffers
            .iter()
            .filter(|(path, _)| path.starts_with(root))
            .map(|(path, text)| (path.clone(), text.clone()))
            .collect();
        let req = Request::Search {
            root: root.to_path_buf(),
            query: query.clone(),
            limits: limits.clone(),
            only,
            buffers,
        };
        match conn.call_cancellable(req, cancel)? {
            Response::Search(result) => Ok(result),
            other => unexpected(other),
        }
    }
}

impl Fs for RemoteFs {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        match self.call(Request::Read {
            path: path.to_path_buf(),
        })? {
            Response::Bytes(bytes) => Ok(bytes),
            other => unexpected(other),
        }
    }

    fn write_atomic(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        self.unit(Request::WriteAtomic {
            path: path.to_path_buf(),
            bytes: bytes.to_vec(),
        })
    }

    fn metadata(&self, path: &Path) -> io::Result<Metadata> {
        match self.call(Request::Metadata {
            path: path.to_path_buf(),
        })? {
            Response::Metadata(metadata) => Ok(metadata),
            other => unexpected(other),
        }
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        match self.call(Request::Canonicalize {
            path: path.to_path_buf(),
        })? {
            Response::Path(path) => Ok(path),
            other => unexpected(other),
        }
    }

    fn read_dir(&self, dir: &Path) -> io::Result<Vec<DirEntryInfo>> {
        match self.call(Request::ReadDir {
            dir: dir.to_path_buf(),
        })? {
            Response::Entries(entries) => Ok(entries),
            other => unexpected(other),
        }
    }

    fn create_file(&self, path: &Path) -> io::Result<()> {
        self.unit(Request::CreateFile {
            path: path.to_path_buf(),
        })
    }

    fn create_dir(&self, path: &Path) -> io::Result<()> {
        self.unit(Request::CreateDir {
            path: path.to_path_buf(),
        })
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.unit(Request::Rename {
            from: from.to_path_buf(),
            to: to.to_path_buf(),
        })
    }

    fn trash(&self, path: &Path) -> io::Result<()> {
        self.unit(Request::Trash {
            path: path.to_path_buf(),
        })
    }

    /// Empty when the host cannot be reached (as for a missing folder).
    fn list_files(&self, root: &Path, limit: usize) -> Vec<PathBuf> {
        self.paths(Request::ListFiles {
            root: root.to_path_buf(),
            limit,
        })
        .unwrap_or_default()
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
        // A bad query fails here, like on this machine, without a trip.
        query.compile()?;
        if cancel.load(Ordering::Relaxed) {
            return Ok(ProjectSearchResult {
                cancelled: true,
                ..ProjectSearchResult::default()
            });
        }
        self.search_remote(root, query, limits, cancel, allow, buffers)
            .unwrap_or_else(|error| Err(FindError::Host(error.to_string())))
    }

    fn watch(
        &self,
        path: &Path,
        recursive: bool,
        on_change: WatchCallback,
    ) -> io::Result<Box<dyn Watch>> {
        let conn = self.inner.conn()?;
        let id = self.inner.next_watch.fetch_add(1, Ordering::Relaxed) + 1;
        lock(&self.inner.watches).insert(
            id,
            WatchEntry {
                path: path.to_path_buf(),
                recursive,
                callback: Arc::new(on_change),
            },
        );
        let result = conn.call(Request::Watch {
            watch: id,
            path: path.to_path_buf(),
            recursive,
        });
        match result {
            Ok(Response::Unit) => Ok(Box::new(RemoteWatch {
                inner: Arc::downgrade(&self.inner),
                id,
            })),
            other => {
                lock(&self.inner.watches).remove(&id);
                other.and_then(unexpected)
            }
        }
    }
}

/// Dropping it stops the watch here and on the server.
struct RemoteWatch {
    inner: Weak<Inner>,
    id: WatchId,
}

impl Watch for RemoteWatch {}

impl Drop for RemoteWatch {
    fn drop(&mut self) {
        let Some(inner) = self.inner.upgrade() else {
            return;
        };
        lock(&inner.watches).remove(&self.id);
        if let Ok(conn) = inner.conn() {
            conn.notify(Request::Unwatch { watch: self.id });
        }
    }
}
