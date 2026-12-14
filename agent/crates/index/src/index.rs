//! The inverted index: chunks with their term frequencies, postings per
//! term, BM25 scoring. Files are re-chunked when their size or mtime
//! changes; removed chunks are dropped from postings lazily (skipped while
//! scoring, compacted once they pile up).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::UNIX_EPOCH;

use crate::chunk::chunk_file;
use crate::tokenize::tokens;

/// Files larger than this are left out.
const MAX_FILE: u64 = 1024 * 1024;
/// Stop indexing after this many files (huge trees).
const MAX_FILES: usize = 50_000;
const K1: f32 = 1.2;
const B: f32 = 0.75;
/// Symbol-name tokens count this many times.
const SYMBOL_WEIGHT: u16 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileEntry {
    pub mtime: u64,
    pub size: u64,
    pub chunks: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChunkEntry {
    pub file: String,
    pub start: u32,
    pub end: u32,
    pub symbol: Option<String>,
    pub kind: String,
    pub len: u32,
    /// (term id, frequency).
    pub terms: Vec<(u32, u16)>,
}

/// A ranked chunk.
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    /// Relative to the project, `/`-separated.
    pub path: String,
    /// 0-based first line.
    pub start_line: usize,
    /// 0-based line after the last.
    pub end_line: usize,
    pub symbol: Option<String>,
    pub kind: String,
    pub score: f32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RefreshStats {
    pub files: usize,
    pub updated: usize,
    pub removed: usize,
}

#[derive(Debug, Default)]
pub struct Index {
    pub(crate) root: PathBuf,
    pub(crate) vocab: Vec<String>,
    pub(crate) term_ids: HashMap<String, u32>,
    pub(crate) files: BTreeMap<String, FileEntry>,
    pub(crate) chunks: Vec<Option<ChunkEntry>>,
    postings: Vec<Vec<(u32, u16)>>,
    total_len: u64,
    live: usize,
    dead: usize,
    /// Changed since the last save.
    pub(crate) dirty: bool,
}

impl Index {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            ..Self::default()
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    pub fn chunk_count(&self) -> usize {
        self.live
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Walks the project (respecting `.gitignore`) and re-indexes files
    /// whose size or mtime changed, dropping deleted ones.
    pub fn refresh(&mut self, cancel: &AtomicBool) -> RefreshStats {
        let mut stats = RefreshStats::default();
        let mut seen = HashSet::new();
        let walk = ignore::WalkBuilder::new(&self.root)
            .hidden(false)
            .require_git(false)
            .filter_entry(|e| e.file_name() != ".git")
            .build();
        for entry in walk.flatten() {
            if cancel.load(Ordering::Relaxed) {
                return stats;
            }
            if !entry.file_type().is_some_and(|t| t.is_file()) {
                continue;
            }
            let Some(rel) = self.relative(entry.path()) else {
                continue;
            };
            if seen.len() >= MAX_FILES {
                break;
            }
            seen.insert(rel.clone());
            stats.files += 1;
            if self.update_one(&rel, entry.path()) {
                stats.updated += 1;
            }
        }
        let gone: Vec<String> = self
            .files
            .keys()
            .filter(|k| !seen.contains(*k))
            .cloned()
            .collect();
        for rel in gone {
            self.remove_file(&rel);
            stats.removed += 1;
        }
        self.maybe_compact();
        stats
    }

    /// Re-indexes these files (saved or changed on disk). Returns `false`
    /// when one is new to the index: the caller should [`Self::refresh`]
    /// so `.gitignore` decides whether it belongs.
    pub fn update_paths(&mut self, paths: &[PathBuf]) -> bool {
        let mut known = true;
        for path in paths {
            let Some(rel) = self.relative(path) else {
                continue;
            };
            if self.files.contains_key(&rel) {
                if path.is_file() {
                    self.update_one(&rel, path);
                } else {
                    self.remove_file(&rel);
                }
            } else if path.is_file() && !looks_ignored(&rel) {
                known = false;
            }
        }
        self.maybe_compact();
        known
    }

    fn relative(&self, path: &Path) -> Option<String> {
        let rel = path.strip_prefix(&self.root).ok()?;
        let rel = rel.to_string_lossy().replace('\\', "/");
        (!rel.is_empty()).then_some(rel)
    }

    /// Indexes `rel` if it changed; returns whether it did.
    fn update_one(&mut self, rel: &str, path: &Path) -> bool {
        let Ok(meta) = std::fs::metadata(path) else {
            return false;
        };
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos() as u64);
        let size = meta.len();
        if self
            .files
            .get(rel)
            .is_some_and(|f| f.mtime == mtime && f.size == size)
        {
            return false;
        }
        self.remove_file(rel);
        let text = (size <= MAX_FILE && !skipped_name(rel))
            .then(|| read_text(path))
            .flatten();
        let chunks = match text {
            Some(text) => self.add_chunks(rel, &text),
            None => Vec::new(),
        };
        self.files.insert(
            rel.to_string(),
            FileEntry {
                mtime,
                size,
                chunks,
            },
        );
        self.dirty = true;
        true
    }

    fn add_chunks(&mut self, rel: &str, text: &str) -> Vec<u32> {
        let lines: Vec<&str> = text.lines().collect();
        let name_tokens = tokens(
            Path::new(rel)
                .file_stem()
                .map(|s| s.to_string_lossy())
                .unwrap_or_default()
                .as_ref(),
        );
        let mut ids = Vec::new();
        for chunk in chunk_file(Path::new(rel), text) {
            let body = lines[chunk.start..chunk.end.min(lines.len())].join("\n");
            let mut counts: HashMap<String, u16> = HashMap::new();
            for token in tokens(&body).into_iter().chain(name_tokens.iter().cloned()) {
                *counts.entry(token).or_default() += 1;
            }
            if let Some(symbol) = &chunk.symbol {
                for token in tokens(symbol) {
                    *counts.entry(token).or_default() += SYMBOL_WEIGHT;
                }
            }
            if counts.is_empty() {
                continue;
            }
            let terms: Vec<(u32, u16)> = counts
                .into_iter()
                .map(|(term, tf)| (self.term_id(term), tf))
                .collect();
            ids.push(self.insert_chunk(ChunkEntry {
                file: rel.to_string(),
                start: chunk.start as u32,
                end: chunk.end as u32,
                symbol: chunk.symbol,
                kind: chunk.kind,
                len: terms.iter().map(|(_, tf)| u32::from(*tf)).sum(),
                terms,
            }));
        }
        ids
    }

    pub(crate) fn term_id(&mut self, term: String) -> u32 {
        if let Some(id) = self.term_ids.get(&term) {
            return *id;
        }
        let id = self.vocab.len() as u32;
        self.vocab.push(term.clone());
        self.term_ids.insert(term, id);
        self.postings.push(Vec::new());
        id
    }

    pub(crate) fn insert_chunk(&mut self, chunk: ChunkEntry) -> u32 {
        let id = self.chunks.len() as u32;
        for (term, tf) in &chunk.terms {
            self.postings[*term as usize].push((id, *tf));
        }
        self.total_len += u64::from(chunk.len);
        self.live += 1;
        self.chunks.push(Some(chunk));
        id
    }

    fn remove_file(&mut self, rel: &str) {
        let Some(entry) = self.files.remove(rel) else {
            return;
        };
        for id in entry.chunks {
            if let Some(chunk) = self.chunks.get_mut(id as usize).and_then(Option::take) {
                self.total_len -= u64::from(chunk.len);
                self.live -= 1;
                self.dead += 1;
            }
        }
        self.dirty = true;
    }

    /// Rebuilds postings without removed chunks once they are a quarter.
    fn maybe_compact(&mut self) {
        if self.dead > 1024 && self.dead * 4 > self.live {
            self.compact();
        }
    }

    pub(crate) fn compact(&mut self) {
        let old = std::mem::take(&mut self.chunks);
        let mut remap: HashMap<u32, u32> = HashMap::new();
        self.postings = vec![Vec::new(); self.vocab.len()];
        self.total_len = 0;
        self.live = 0;
        self.dead = 0;
        for (old_id, chunk) in old.into_iter().enumerate() {
            if let Some(chunk) = chunk {
                let new_id = self.insert_chunk(chunk);
                remap.insert(old_id as u32, new_id);
            }
        }
        for file in self.files.values_mut() {
            file.chunks = file
                .chunks
                .iter()
                .filter_map(|id| remap.get(id).copied())
                .collect();
        }
    }

    /// The best `limit` chunks for `query`, BM25-ranked.
    pub fn search(&self, query: &str, limit: usize) -> Vec<Hit> {
        let mut terms: Vec<u32> = tokens(query)
            .into_iter()
            .filter_map(|t| self.term_ids.get(&t).copied())
            .collect();
        terms.sort_unstable();
        terms.dedup();
        if terms.is_empty() || self.live == 0 {
            return Vec::new();
        }
        let n = self.live as f32;
        let avg = (self.total_len as f32 / n).max(1.0);
        let mut scores: HashMap<u32, f32> = HashMap::new();
        for term in terms {
            let postings = &self.postings[term as usize];
            let df = postings
                .iter()
                .filter(|(id, _)| self.chunks[*id as usize].is_some())
                .count() as f32;
            if df == 0.0 {
                continue;
            }
            let idf = (1.0 + (n - df + 0.5) / (df + 0.5)).ln();
            for (id, tf) in postings {
                let Some(chunk) = &self.chunks[*id as usize] else {
                    continue;
                };
                let tf = f32::from(*tf);
                let norm = K1 * (1.0 - B + B * chunk.len as f32 / avg);
                *scores.entry(*id).or_default() += idf * tf * (K1 + 1.0) / (tf + norm);
            }
        }
        let mut ranked: Vec<(u32, f32)> = scores.into_iter().collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        ranked
            .into_iter()
            .take(limit)
            .filter_map(|(id, score)| {
                let chunk = self.chunks[id as usize].as_ref()?;
                Some(Hit {
                    path: chunk.file.clone(),
                    start_line: chunk.start as usize,
                    end_line: chunk.end as usize,
                    symbol: chunk.symbol.clone(),
                    kind: chunk.kind.clone(),
                    score,
                })
            })
            .collect()
    }
}

/// Build output and dependency folders, for paths the watcher reports.
fn looks_ignored(rel: &str) -> bool {
    rel.split('/')
        .any(|part| matches!(part, ".git" | "target" | "node_modules"))
}

/// Lock files and minified bundles: large and never what one looks for.
fn skipped_name(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    name.ends_with(".lock")
        || name.ends_with(".min.js")
        || name.ends_with(".map")
        || matches!(name, "package-lock.json" | "pnpm-lock.yaml" | "yarn.lock")
}

/// UTF-8 text without NULs and without minified-length lines.
pub(crate) fn read_text(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.iter().take(8192).any(|b| *b == 0) {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    let lines = text.lines().count().max(1);
    (text.len() / lines <= 400).then_some(text)
}
