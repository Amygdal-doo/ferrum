//! A local index of a project's code for `codebase_search` (FerrumChat's
//! agent tool) and the Semantic toggle of FerrumIDE's Find in files.
//!
//! Files (respecting `.gitignore`) are split into chunks — functions,
//! methods, classes… where a tree-sitter grammar exists (see [`chunk`]),
//! line windows otherwise — and ranked with BM25 over code-aware tokens
//! (see [`tokenize`]). The index lives in memory per project (see
//! [`shared`]), is refreshed incrementally (changed size or mtime) and is
//! cached under the user's cache folder, never in the project.

pub mod chunk;
mod index;
mod store;
pub mod tokenize;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub use index::{Hit, Index, RefreshStats};
pub use store::{load, save};

/// Overrides the cache folder (tests).
pub const CACHE_ENV: &str = "FERRUM_INDEX_CACHE";

/// A search refreshes the index when the last walk is older than this.
const STALE: Duration = Duration::from_secs(5);

/// A project's index plus when it was last walked.
pub struct Shared {
    pub index: Index,
    refreshed: Option<Instant>,
    cache: Option<PathBuf>,
}

impl Shared {
    /// The index cached at `cache` (or a new one), not yet walked.
    pub fn open(root: &Path, cache: Option<PathBuf>) -> Self {
        let index = cache
            .as_deref()
            .and_then(|c| load(c, root))
            .unwrap_or_else(|| Index::new(root));
        Self {
            index,
            refreshed: None,
            cache,
        }
    }

    /// Walks the project if it has not been walked lately, then saves the
    /// index when it changed.
    pub fn ensure_fresh(&mut self) {
        if self.refreshed.is_some_and(|t| t.elapsed() < STALE) {
            return;
        }
        self.index.refresh(&AtomicBool::new(false));
        self.refreshed = Some(Instant::now());
        self.save();
    }

    /// Re-indexes saved or changed files (a full walk when one is new).
    pub fn update_paths(&mut self, paths: &[PathBuf]) {
        if !self.index.update_paths(paths) {
            self.index.refresh(&AtomicBool::new(false));
            self.refreshed = Some(Instant::now());
        }
        self.save();
    }

    fn save(&mut self) {
        if !self.index.is_dirty() {
            return;
        }
        if let Some(cache) = &self.cache
            && save(&self.index, cache).is_ok()
        {
            self.index.dirty = false;
        }
    }
}

type Registry = Mutex<HashMap<PathBuf, Arc<Mutex<Shared>>>>;

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(Registry::default)
}

/// The project's index, shared by everything in the process (loaded from
/// the cache the first time, not yet refreshed).
pub fn shared(root: &Path) -> Arc<Mutex<Shared>> {
    let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
    map.entry(root.to_path_buf())
        .or_insert_with(|| Arc::new(Mutex::new(Shared::open(root, cache_file(root)))))
        .clone()
}

/// The project's index if something already opened it.
pub fn loaded(root: &Path) -> Option<Arc<Mutex<Shared>>> {
    registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(root)
        .cloned()
}

/// Refreshes (when stale) and searches the project's index.
pub fn search_project(root: &Path, query: &str, limit: usize) -> Vec<Hit> {
    let shared = shared(root);
    let mut shared = shared.lock().unwrap_or_else(|e| e.into_inner());
    shared.ensure_fresh();
    shared.index.search(query, limit)
}

/// `<cache>/ferrum/index/<name>-<hash of the path>.idx`; `None` for
/// throwaway projects in the temp folder (kept in memory only).
pub fn cache_file(root: &Path) -> Option<PathBuf> {
    use sha2::{Digest, Sha256};
    let temp = std::env::temp_dir();
    if root.starts_with(&temp) || temp.canonicalize().is_ok_and(|t| root.starts_with(t)) {
        return None;
    }
    let base = match std::env::var_os(CACHE_ENV).filter(|v| !v.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => directories::BaseDirs::new()?
            .cache_dir()
            .join("ferrum")
            .join("index"),
    };
    let digest = Sha256::digest(root.to_string_lossy().as_bytes());
    let hash: String = digest.iter().take(6).map(|b| format!("{b:02x}")).collect();
    let name: String = root
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .take(40)
        .collect();
    Some(base.join(format!("{name}-{hash}.idx")))
}

/// The line of a hit that best matches `query` (most query tokens), with
/// the byte range of the first matching word: (0-based line, its text,
/// range).
pub fn best_line(text: &str, hit: &Hit, query: &str) -> (usize, String, std::ops::Range<usize>) {
    let wanted: Vec<String> = tokenize::tokens(query);
    let mut best = (hit.start_line, String::new(), 0..0, 0usize);
    for (i, line) in text
        .lines()
        .enumerate()
        .skip(hit.start_line)
        .take(hit.end_line.saturating_sub(hit.start_line))
    {
        let found = tokenize::tokens(line)
            .iter()
            .filter(|t| wanted.contains(t))
            .count();
        if best.1.is_empty() && !line.trim().is_empty() || found > best.3 {
            best = (i, line.to_string(), word_range(line, &wanted), found);
        }
    }
    (best.0, best.1, best.2)
}

/// Byte range of the first word in `line` with a wanted token.
fn word_range(line: &str, wanted: &[String]) -> std::ops::Range<usize> {
    let mut start = None;
    for (i, c) in line
        .char_indices()
        .chain(std::iter::once((line.len(), ' ')))
    {
        if c.is_alphanumeric() || c == '_' {
            start.get_or_insert(i);
        } else if let Some(s) = start.take()
            && tokenize::tokens(&line[s..i])
                .iter()
                .any(|t| wanted.contains(t))
        {
            return s..i;
        }
    }
    0..0
}

/// Hits as text for the agent: `path:12-40 fn name` then the first lines.
pub fn format_hits(root: &Path, hits: &[Hit], snippet_lines: usize) -> String {
    if hits.is_empty() {
        return "No matches in the codebase index.".into();
    }
    let mut out = String::new();
    for hit in hits {
        let label = match &hit.symbol {
            Some(symbol) => format!(" {} `{symbol}`", hit.kind),
            None => String::new(),
        };
        out.push_str(&format!(
            "{}:{}-{}{label} (score {:.2})\n",
            hit.path,
            hit.start_line + 1,
            hit.end_line,
            hit.score
        ));
        if let Ok(text) = std::fs::read_to_string(root.join(&hit.path)) {
            let span = hit.end_line.saturating_sub(hit.start_line);
            for (i, line) in text
                .lines()
                .enumerate()
                .skip(hit.start_line)
                .take(span.min(snippet_lines))
            {
                let line: String = line.chars().take(200).collect();
                out.push_str(&format!("{:>5}\t{line}\n", i + 1));
            }
            if span > snippet_lines {
                out.push_str("    …\n");
            }
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests;
