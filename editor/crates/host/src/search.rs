//! Find in files and the project file list, run where the files are: walks
//! a folder (respecting `.gitignore`), skips binary and oversized files, and
//! reports matches per line. `ferrumeditor_core::project_search` re-exports
//! the types and holds the tests.

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::query::{FindError, SearchQuery};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SearchLimits {
    /// Stop after this many matches (the result is marked `truncated`).
    pub max_results: usize,
    /// Files larger than this (bytes) are skipped.
    pub max_file_size: u64,
    /// Lines longer than this (bytes) are shown as a window around the match.
    pub max_line_len: usize,
}

impl Default for SearchLimits {
    fn default() -> Self {
        Self {
            max_results: 10_000,
            max_file_size: 4 * 1024 * 1024,
            max_line_len: 400,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct LineMatch {
    /// 0-based line number.
    pub line: usize,
    /// Byte range of the match within `line_text` (clamped to the line).
    pub byte_range: Range<usize>,
    /// The line (or, for very long lines, a window of it around the match).
    pub line_text: String,
    /// Byte offset of `line_text`'s first byte within the full line; 0 unless
    /// the line was windowed. `byte_range.start + line_offset` is the column
    /// in the real line.
    pub line_offset: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FileMatch {
    /// Absolute path (root joined with the walked path).
    pub path: PathBuf,
    pub matches: Vec<LineMatch>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ProjectSearchResult {
    pub files: Vec<FileMatch>,
    pub total_matches: usize,
    pub files_searched: usize,
    pub truncated: bool,
    pub cancelled: bool,
}

/// Searches the text files under `root` (see [`crate::Fs::search`]) on this
/// machine. Setting `cancel` stops the walk at the next file; the partial
/// result is returned with `cancelled = true`.
pub fn search_local(
    root: &Path,
    query: &SearchQuery,
    limits: &SearchLimits,
    cancel: &AtomicBool,
    allow: &dyn Fn(&Path) -> bool,
    buffers: &HashMap<PathBuf, String>,
) -> Result<ProjectSearchResult, FindError> {
    let compiled = query.compile()?;
    let mut result = ProjectSearchResult::default();
    for entry in walker(root).build() {
        if cancel.load(Ordering::Relaxed) {
            result.cancelled = true;
            break;
        }
        let Ok(entry) = entry else { continue };
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let path = entry.path();
        if !allow(path.strip_prefix(root).unwrap_or(path)) {
            continue;
        }
        let text = if let Some(text) = buffers.get(path) {
            text.clone()
        } else {
            if entry
                .metadata()
                .map_or(true, |m| m.len() > limits.max_file_size)
            {
                continue;
            }
            let Ok(bytes) = std::fs::read(path) else {
                continue;
            };
            if bytes.iter().take(8192).any(|b| *b == 0) {
                continue;
            }
            let Ok(text) = String::from_utf8(bytes) else {
                continue;
            };
            text
        };
        result.files_searched += 1;

        let ranges = compiled.find_all(&text);
        if ranges.is_empty() {
            continue;
        }
        let mut matches = Vec::new();
        let mut line = 0;
        let mut line_start = 0;
        let mut scanned = 0;
        for range in ranges {
            if result.total_matches >= limits.max_results {
                result.truncated = true;
                break;
            }
            for (i, b) in text.as_bytes()[scanned..range.start].iter().enumerate() {
                if *b == b'\n' {
                    line += 1;
                    line_start = scanned + i + 1;
                }
            }
            scanned = range.start;
            let line_end = text[line_start..]
                .find('\n')
                .map_or(text.len(), |i| line_start + i);
            let full = text[line_start..line_end].trim_end_matches('\r');
            let start = range.start - line_start;
            let end = (range.end.min(line_end) - line_start)
                .min(full.len())
                .max(start);
            matches.push(windowed(full, line, start..end, limits.max_line_len));
            result.total_matches += 1;
        }
        if !matches.is_empty() {
            result.files.push(FileMatch {
                path: path.to_path_buf(),
                matches,
            });
        }
        if result.truncated {
            break;
        }
    }
    Ok(result)
}

/// A walker that honours `.gitignore` (even outside a git repo), shows
/// dotfiles, never enters `.git`, and visits entries in name order.
pub fn walker(root: &Path) -> ignore::WalkBuilder {
    let mut builder = ignore::WalkBuilder::new(root);
    builder
        .hidden(false)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .require_git(false)
        .parents(true)
        .sort_by_file_name(|a, b| a.cmp(b))
        .filter_entry(|entry| entry.file_name() != ".git");
    builder
}

/// One match's line, cut to a window around the match when longer than
/// `max_len`.
pub fn windowed(full: &str, line: usize, range: Range<usize>, max_len: usize) -> LineMatch {
    if full.len() <= max_len {
        return LineMatch {
            line,
            byte_range: range,
            line_text: full.to_string(),
            line_offset: 0,
        };
    }
    let mut start = range.start.saturating_sub(max_len / 4);
    while !full.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = (start + max_len)
        .min(full.len())
        .max(range.end.min(full.len()));
    while !full.is_char_boundary(end) {
        end += 1;
    }
    LineMatch {
        line,
        byte_range: range.start - start..range.end.min(end) - start,
        line_text: full[start..end].to_string(),
        line_offset: start,
    }
}

/// Files under `root` relative to it, in name order, respecting `.gitignore`,
/// including dotfiles but never `.git` or `.DS_Store`; at most `limit`.
pub fn list_local_files(root: &Path, limit: usize) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in walker(root).build() {
        if files.len() >= limit {
            break;
        }
        let Ok(entry) = entry else { continue };
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        if entry.file_name() == ".DS_Store" {
            continue;
        }
        if let Ok(relative) = entry.path().strip_prefix(root) {
            files.push(relative.to_path_buf());
        }
    }
    files
}
