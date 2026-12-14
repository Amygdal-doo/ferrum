//! Peek Definition / Peek References: the places a request found, each
//! with a few lines of its file around the target, for the inline popup
//! under the caret line.

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};

use super::position::{LspRange, PositionEncoding, units_to_column};

/// Lines shown above the target.
pub const LINES_BEFORE: usize = 2;
/// Lines shown below the target (a function body, mostly).
pub const LINES_AFTER: usize = 12;
/// Longest line kept, in bytes.
const LINE_LIMIT: usize = 300;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeekEntry {
    pub path: PathBuf,
    pub range: LspRange,
    /// 0-based line of `lines[0]`.
    pub first_line: usize,
    /// The snippet; empty when the file can't be read.
    pub lines: Vec<String>,
    /// Byte range of the target on its line (`range.start.line`), clipped
    /// to the kept text.
    pub target: Range<usize>,
}

impl PeekEntry {
    /// The target's line, for the list of places.
    pub fn line_text(&self) -> &str {
        self.lines
            .get(self.range.start.line as usize - self.first_line)
            .map_or("", |l| l.trim())
    }
}

/// The places found by one peek, and the one shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeekList {
    /// "Definition" / "3 references to `foo`".
    pub title: String,
    pub entries: Vec<PeekEntry>,
    pub selected: usize,
}

impl PeekList {
    pub fn new(title: impl Into<String>, entries: Vec<PeekEntry>) -> Self {
        Self {
            title: title.into(),
            entries,
            selected: 0,
        }
    }

    pub fn current(&self) -> Option<&PeekEntry> {
        self.entries.get(self.selected)
    }

    /// Moves the selection, wrapping around.
    pub fn select_by(&mut self, delta: isize) {
        let count = self.entries.len() as isize;
        if count > 0 {
            self.selected = (self.selected as isize + delta).rem_euclid(count) as usize;
        }
    }
}

/// Snippets for `locations` (sorted by file and position, duplicates
/// dropped). `lines` gives a file's text by line; each file is read once.
pub fn build_peek(
    locations: &[(PathBuf, LspRange)],
    encoding: PositionEncoding,
    lines: &mut dyn FnMut(&Path) -> Option<Vec<String>>,
) -> Vec<PeekEntry> {
    let mut sorted: Vec<&(PathBuf, LspRange)> = locations.iter().collect();
    sorted.sort_by(|a, b| (&a.0, a.1.start).cmp(&(&b.0, b.1.start)));
    sorted.dedup();
    let mut files: HashMap<PathBuf, Option<Vec<String>>> = HashMap::new();
    sorted
        .into_iter()
        .map(|(path, range)| {
            let text = files.entry(path.clone()).or_insert_with(|| lines(path));
            snippet(path, *range, encoding, text.as_deref().unwrap_or_default())
        })
        .collect()
}

fn snippet(path: &Path, range: LspRange, encoding: PositionEncoding, text: &[String]) -> PeekEntry {
    let line = range.start.line as usize;
    if line >= text.len() {
        return PeekEntry {
            path: path.to_path_buf(),
            range,
            first_line: line,
            lines: Vec::new(),
            target: 0..0,
        };
    }
    let first = line.saturating_sub(LINES_BEFORE);
    let last = (line + LINES_AFTER).min(text.len() - 1);
    let target_line = &text[line];
    let start = units_to_column(target_line, range.start.character, encoding);
    let end = if range.end.line == range.start.line {
        units_to_column(target_line, range.end.character, encoding).max(start)
    } else {
        target_line.len()
    };
    let lines: Vec<String> = text[first..=last].iter().map(|l| clip(l)).collect();
    let kept = lines[line - first].len();
    PeekEntry {
        path: path.to_path_buf(),
        range,
        first_line: first,
        lines,
        target: start.min(kept)..end.min(kept),
    }
}

/// `line` cut to [`LINE_LIMIT`] bytes (on a character boundary).
fn clip(line: &str) -> String {
    if line.len() <= LINE_LIMIT {
        return line.to_string();
    }
    let mut end = LINE_LIMIT;
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &line[..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lsp::position::Position;

    fn at(line: u32, c0: u32, c1: u32) -> LspRange {
        LspRange {
            start: Position::new(line, c0),
            end: Position::new(line, c1),
        }
    }

    #[test]
    fn snippets_surround_the_target() {
        let a = PathBuf::from("/p/a.rs");
        let b = PathBuf::from("/p/b.rs");
        let text: Vec<String> = (0..30).map(|n| format!("line {n}")).collect();
        let mut reads = 0;
        let mut lines = |path: &Path| {
            reads += 1;
            (path == a).then(|| text.clone())
        };
        let entries = build_peek(
            &[
                (b.clone(), at(0, 0, 1)),
                (a.clone(), at(20, 5, 7)),
                (a.clone(), at(1, 0, 4)),
                (a.clone(), at(1, 0, 4)),
            ],
            PositionEncoding::Utf16,
            &mut lines,
        );
        // Each file read once; sorted, duplicates dropped.
        assert_eq!(reads, 2);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].range.start.line, 1);
        // Near the top: starts at the first line.
        assert_eq!(entries[0].first_line, 0);
        assert_eq!(entries[0].lines.len(), 1 + 1 + LINES_AFTER);
        assert_eq!(entries[0].line_text(), "line 1");
        assert_eq!(&entries[0].lines[1][entries[0].target.clone()], "line");
        // Near the end: stops at the last line.
        let late = &entries[1];
        assert_eq!(late.first_line, 18);
        assert_eq!(late.lines.last().map(String::as_str), Some("line 29"));
        assert_eq!(&late.lines[2][late.target.clone()], "20");
        // b.rs can't be read: listed without a snippet.
        assert!(entries[2].lines.is_empty());
        assert_eq!(entries[2].line_text(), "");
    }

    #[test]
    fn targets_use_the_encoding_and_long_lines_are_clipped() {
        let p = PathBuf::from("/p/u.rs");
        let text = vec![format!("let 😀 = x; {}", "y".repeat(400))];
        let mut lines = |_: &Path| Some(text.clone());
        // UTF-16: the emoji is two units, so `=` is at unit 7.
        let entries = build_peek(&[(p, at(0, 7, 8))], PositionEncoding::Utf16, &mut lines);
        let entry = &entries[0];
        assert_eq!(&entry.lines[0][entry.target.clone()], "=");
        assert!(entry.lines[0].ends_with('…'));
        assert!(entry.lines[0].len() <= LINE_LIMIT + '…'.len_utf8());
    }

    #[test]
    fn selection_wraps() {
        let entry = |line| PeekEntry {
            path: PathBuf::from("/p/a.rs"),
            range: at(line, 0, 1),
            first_line: 0,
            lines: Vec::new(),
            target: 0..0,
        };
        let mut list = PeekList::new("2 references", vec![entry(0), entry(3)]);
        assert_eq!(list.current().map(|e| e.range.start.line), Some(0));
        list.select_by(-1);
        assert_eq!(list.selected, 1);
        list.select_by(1);
        assert_eq!(list.selected, 0);
        let mut empty = PeekList::new("none", Vec::new());
        empty.select_by(1);
        assert!(empty.current().is_none());
    }
}
