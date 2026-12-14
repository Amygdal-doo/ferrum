//! Local history: a snapshot of a file on every save, kept under
//! `~/.ferrum/editor/history/<hash of the path>/` (one folder per file,
//! with `source.txt` naming the file). Identical contents are stored once,
//! each file keeps at most [`Limits::max_entries`] snapshots, and old or
//! surplus snapshots are pruned across all files.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

/// The file in each folder that names the file its snapshots belong to.
const SOURCE_FILE: &str = "source.txt";
const SUFFIX: &str = ".snap";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Snapshots kept per file (newest first).
    pub max_entries: usize,
    /// All snapshots together; the oldest go first.
    pub max_total_bytes: u64,
    /// Snapshots older than this are dropped.
    pub max_age: Duration,
    /// Larger files are not snapshotted.
    pub max_file_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_entries: 50,
            max_total_bytes: 256 * 1024 * 1024,
            max_age: Duration::from_secs(30 * 24 * 60 * 60),
            max_file_bytes: 8 * 1024 * 1024,
        }
    }
}

/// One stored version of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// The snapshot's own file.
    pub file: PathBuf,
    /// When it was saved.
    pub time: SystemTime,
    pub size: u64,
    /// Hex digest of the contents (dedupe key).
    pub hash: String,
}

impl Snapshot {
    pub fn read(&self) -> io::Result<Vec<u8>> {
        std::fs::read(&self.file)
    }

    /// Parses `<millis>-<hash>.snap` in `dir`.
    fn parse(file: PathBuf) -> Option<Self> {
        let name = file.file_name()?.to_str()?.strip_suffix(SUFFIX)?;
        let (millis, hash) = name.split_once('-')?;
        let millis: u64 = millis.parse().ok()?;
        let size = std::fs::metadata(&file).ok()?.len();
        Some(Self {
            time: UNIX_EPOCH + Duration::from_millis(millis),
            size,
            hash: hash.to_string(),
            file,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalHistory {
    root: PathBuf,
    limits: Limits,
}

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)[..12]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn millis(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

impl LocalHistory {
    pub fn new(root: impl Into<PathBuf>, limits: Limits) -> Self {
        Self {
            root: root.into(),
            limits,
        }
    }

    /// The folder holding `source`'s snapshots.
    pub fn dir_for(&self, source: &Path) -> PathBuf {
        self.root.join(digest(source.to_string_lossy().as_bytes()))
    }

    /// Stores `contents` as `source`'s newest snapshot (see
    /// [`Self::record_at`]).
    pub fn record(&self, source: &Path, contents: &[u8]) -> io::Result<Option<Snapshot>> {
        self.record_at(source, contents, SystemTime::now())
    }

    /// Stores `contents` as a snapshot taken at `now`, then prunes. Returns
    /// `None` when nothing was stored: the newest snapshot already has
    /// these contents, or the file is too large. An older snapshot with the
    /// same contents moves up to `now` instead of being stored twice.
    pub fn record_at(
        &self,
        source: &Path,
        contents: &[u8],
        now: SystemTime,
    ) -> io::Result<Option<Snapshot>> {
        if contents.len() as u64 > self.limits.max_file_bytes || self.limits.max_entries == 0 {
            return Ok(None);
        }
        let dir = self.dir_for(source);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join(SOURCE_FILE), source.to_string_lossy().as_bytes())?;
        let hash = digest(contents);
        let existing = self.list(source);
        if existing.first().is_some_and(|s| s.hash == hash) {
            return Ok(None);
        }
        let mut at = millis(now);
        // Keep the newest first even if the clock went backwards.
        if let Some(newest) = existing.first() {
            at = at.max(millis(newest.time) + 1);
        }
        let file = dir.join(format!("{at}-{hash}{SUFFIX}"));
        match existing.iter().find(|s| s.hash == hash) {
            Some(older) => std::fs::rename(&older.file, &file)?,
            None => {
                let temp = dir.join(format!(".{at}-{hash}.tmp"));
                std::fs::write(&temp, contents)?;
                std::fs::rename(&temp, &file)?;
            }
        }
        self.prune_file(&dir);
        self.prune(now);
        Ok(Snapshot::parse(file))
    }

    /// `source`'s snapshots, newest first.
    pub fn list(&self, source: &Path) -> Vec<Snapshot> {
        list_dir(&self.dir_for(source))
    }

    /// Keeps the newest `max_entries` snapshots in `dir`.
    fn prune_file(&self, dir: &Path) {
        for old in list_dir(dir).iter().skip(self.limits.max_entries) {
            std::fs::remove_file(&old.file).ok();
        }
    }

    /// Drops snapshots older than `max_age`, then the oldest ones until
    /// all fit in `max_total_bytes`; empty folders go too.
    pub fn prune(&self, now: SystemTime) {
        let Ok(entries) = std::fs::read_dir(&self.root) else {
            return;
        };
        let dirs: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        let mut all: Vec<Snapshot> = Vec::new();
        for dir in &dirs {
            for snapshot in list_dir(dir) {
                let age = now.duration_since(snapshot.time).unwrap_or_default();
                if age > self.limits.max_age {
                    std::fs::remove_file(&snapshot.file).ok();
                } else {
                    all.push(snapshot);
                }
            }
        }
        all.sort_by_key(|s| s.time);
        let mut total: u64 = all.iter().map(|s| s.size).sum();
        for snapshot in &all {
            if total <= self.limits.max_total_bytes {
                break;
            }
            if std::fs::remove_file(&snapshot.file).is_ok() {
                total = total.saturating_sub(snapshot.size);
            }
        }
        for dir in &dirs {
            if list_dir(dir).is_empty() {
                std::fs::remove_dir_all(dir).ok();
            }
        }
    }
}

fn list_dir(dir: &Path) -> Vec<Snapshot> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<Snapshot> = entries
        .filter_map(Result::ok)
        .filter_map(|e| Snapshot::parse(e.path()))
        .collect();
    out.sort_by(|a, b| b.time.cmp(&a.time).then_with(|| b.file.cmp(&a.file)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(1_700_000_000 + secs)
    }

    fn history(dir: &Path, limits: Limits) -> LocalHistory {
        LocalHistory::new(dir.join("history"), limits)
    }

    #[test]
    fn records_lists_and_dedupes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let h = history(dir.path(), Limits::default());
        let source = Path::new("/project/src/main.rs");
        let first = h.record_at(source, b"one", at(0)).expect("record");
        assert!(first.is_some());
        // The same contents again: nothing new.
        assert!(
            h.record_at(source, b"one", at(1))
                .expect("record")
                .is_none()
        );
        h.record_at(source, b"two", at(2)).expect("record");
        let list = h.list(source);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].read().expect("read"), b"two");
        assert_eq!(list[1].read().expect("read"), b"one");
        assert_eq!(list[0].size, 3);
        // An older identical version moves to the top instead of a copy.
        h.record_at(source, b"one", at(3)).expect("record");
        let list = h.list(source);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].read().expect("read"), b"one");
        assert_eq!(list[0].time, at(3));
        let source_txt = h.dir_for(source).join(SOURCE_FILE);
        assert_eq!(
            std::fs::read_to_string(source_txt).expect("source"),
            "/project/src/main.rs"
        );
        // Other files have their own folder.
        assert!(h.list(Path::new("/project/other.rs")).is_empty());
        assert_ne!(h.dir_for(source), h.dir_for(Path::new("/project/other.rs")));
    }

    #[test]
    fn caps_entries_per_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let h = history(
            dir.path(),
            Limits {
                max_entries: 3,
                ..Limits::default()
            },
        );
        let source = Path::new("/a.txt");
        for i in 0..6u64 {
            h.record_at(source, format!("v{i}").as_bytes(), at(i))
                .expect("record");
        }
        let list = h.list(source);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].read().expect("read"), b"v5");
        assert_eq!(list[2].read().expect("read"), b"v3");
    }

    #[test]
    fn prunes_by_age_and_total_size() {
        let dir = tempfile::tempdir().expect("tempdir");
        let h = history(
            dir.path(),
            Limits {
                max_total_bytes: 10,
                max_age: Duration::from_secs(100),
                ..Limits::default()
            },
        );
        let (a, b) = (Path::new("/a"), Path::new("/b"));
        h.record_at(a, b"aaaa", at(0)).expect("record");
        h.record_at(b, b"bbbb", at(10)).expect("record");
        h.record_at(a, b"AAAA", at(20)).expect("record");
        // 12 bytes > 10: the oldest snapshot (a's first) went.
        assert_eq!(h.list(a).len(), 1);
        assert_eq!(h.list(b).len(), 1);
        // Much later everything is too old except the new one; b's folder
        // is removed with its last snapshot.
        h.record_at(a, b"new", at(1000)).expect("record");
        assert_eq!(h.list(a).len(), 1);
        assert!(h.list(b).is_empty());
        assert!(!h.dir_for(b).exists());
    }

    #[test]
    fn skips_large_files_and_ignores_stray_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let h = history(
            dir.path(),
            Limits {
                max_file_bytes: 4,
                ..Limits::default()
            },
        );
        let source = Path::new("/big");
        assert!(
            h.record_at(source, b"12345", at(0))
                .expect("record")
                .is_none()
        );
        assert!(h.list(source).is_empty());
        h.record_at(source, b"1234", at(1)).expect("record");
        std::fs::write(h.dir_for(source).join("junk.snap"), "x").expect("write");
        assert_eq!(h.list(source).len(), 1);
    }
}
