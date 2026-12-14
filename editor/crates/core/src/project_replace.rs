//! Project-wide replace for the find-in-files panel: the edits for one
//! file's text (every match, or the one match at a line / column), files
//! that are not open replaced on disk atomically, and the before / after
//! preview of a result line. Regex queries expand `$1` / `${name}` / `\n`
//! as in the buffer find ([`CompiledQuery::expand_replacement`]).

use std::ops::Range;
use std::path::Path;

use ferrumeditor_host::{Fs, LocalFs};

use crate::files::{self, SaveOptions};
use crate::find::CompiledQuery;
use crate::project_search::LineMatch;

/// Which matches of a file to replace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplaceTarget {
    All,
    /// The match starting at 0-based `line`, byte `column` (as the search
    /// reported it).
    At {
        line: usize,
        column: usize,
    },
}

/// Byte offset of `line` / `column` in `text` (LF line endings), if the
/// line exists and is long enough.
fn offset_of(text: &str, line: usize, column: usize) -> Option<usize> {
    let start = if line == 0 {
        0
    } else {
        text.match_indices('\n').nth(line - 1)?.0 + 1
    };
    let end = text[start..].find('\n').map_or(text.len(), |i| start + i);
    (start + column <= end).then_some(start + column)
}

/// The edits (match range → expanded replacement) that replace `target`
/// in `text`. Empty when the match at a line / column is no longer there.
pub fn replacement_edits(
    text: &str,
    query: &CompiledQuery,
    replacement: &str,
    target: ReplaceTarget,
) -> Vec<(Range<usize>, String)> {
    let matches = query.find_all(text);
    let chosen: Vec<Range<usize>> = match target {
        ReplaceTarget::All => matches,
        ReplaceTarget::At { line, column } => {
            let Some(at) = offset_of(text, line, column) else {
                return Vec::new();
            };
            matches.into_iter().filter(|m| m.start == at).collect()
        }
    };
    chosen
        .into_iter()
        .map(|range| {
            let new = query.expand_replacement(text, range.clone(), replacement);
            (range, new)
        })
        .collect()
}

/// `text` with non-overlapping, sorted `edits` applied.
pub fn apply_edits(text: &str, edits: &[(Range<usize>, String)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (range, new) in edits {
        out.push_str(&text[last..range.start]);
        out.push_str(new);
        last = range.end;
    }
    out.push_str(&text[last..]);
    out
}

/// Replaces `target` in the file at `path` on disk (atomically, keeping
/// its line endings and BOM). Returns how many matches were replaced.
pub fn replace_on_disk(
    path: &Path,
    query: &CompiledQuery,
    replacement: &str,
    target: ReplaceTarget,
) -> Result<usize, String> {
    replace_on_disk_with(&LocalFs, path, query, replacement, target)
}

/// [`replace_on_disk`] reading and writing through `fs`.
pub fn replace_on_disk_with(
    fs: &dyn Fs,
    path: &Path,
    query: &CompiledQuery,
    replacement: &str,
    target: ReplaceTarget,
) -> Result<usize, String> {
    let file = files::load_with(fs, path).map_err(|e| format!("{}: {e}", path.display()))?;
    let edits = replacement_edits(&file.text, query, replacement, target);
    if edits.is_empty() {
        return Ok(0);
    }
    let text = apply_edits(&file.text, &edits);
    let options = SaveOptions {
        line_ending: file.line_ending,
        bom: file.bom,
        trim_trailing_whitespace: false,
        ensure_final_newline: false,
    };
    files::write_atomic_with(fs, path, &files::encode(&text, options))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(edits.len())
}

/// A result line after the replace: its text and the byte range of the
/// replacement in it. Captures are expanded against the line itself.
pub fn preview_line(
    line: &LineMatch,
    query: &CompiledQuery,
    replacement: &str,
) -> (String, Range<usize>) {
    let text = &line.line_text;
    let range = line.byte_range.start.min(text.len())..line.byte_range.end.min(text.len());
    let new = query.expand_replacement(text, range.clone(), replacement);
    let mut out = String::with_capacity(text.len() + new.len());
    out.push_str(&text[..range.start]);
    out.push_str(&new);
    out.push_str(&text[range.end..]);
    (out, range.start..range.start + new.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::find::SearchQuery;

    fn compiled(pattern: &str, regex: bool) -> CompiledQuery {
        SearchQuery::plain(pattern)
            .regex(regex)
            .case_sensitive(true)
            .compile()
            .expect("compiles")
    }

    #[test]
    fn replaces_every_match_with_regex_groups() {
        let query = compiled(r"(\w+)@(\w+)", true);
        let text = "me@home\nyou@work\n";
        let edits = replacement_edits(text, &query, "$2:$1", ReplaceTarget::All);
        assert_eq!(edits.len(), 2);
        assert_eq!(apply_edits(text, &edits), "home:me\nwork:you\n");
    }

    #[test]
    fn plain_replacement_is_literal() {
        let query = compiled("a", false);
        let edits = replacement_edits("banana", &query, "$1", ReplaceTarget::All);
        assert_eq!(apply_edits("banana", &edits), "b$1n$1n$1");
    }

    #[test]
    fn replaces_only_the_match_at_a_line_and_column() {
        let query = compiled("x", false);
        let text = "x x\nx x\n";
        let edits = replacement_edits(text, &query, "y", ReplaceTarget::At { line: 1, column: 2 });
        assert_eq!(apply_edits(text, &edits), "x x\nx y\n");
        // Out of date: nothing there any more.
        let edits = replacement_edits(text, &query, "y", ReplaceTarget::At { line: 1, column: 1 });
        assert!(edits.is_empty());
        let edits = replacement_edits(text, &query, "y", ReplaceTarget::At { line: 9, column: 0 });
        assert!(edits.is_empty());
    }

    #[test]
    fn on_disk_keeps_crlf_and_bom() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("a.txt");
        std::fs::write(&path, b"\xef\xbb\xbfold one\r\nold two\r\n").expect("write");
        let query = compiled("old", false);
        let count = replace_on_disk(&path, &query, "new", ReplaceTarget::All).expect("replace");
        assert_eq!(count, 2);
        assert_eq!(
            std::fs::read(&path).expect("read"),
            b"\xef\xbb\xbfnew one\r\nnew two\r\n"
        );
        // Nothing left to replace: the file is not rewritten.
        assert_eq!(
            replace_on_disk(&path, &query, "new", ReplaceTarget::All),
            Ok(0)
        );
    }

    #[test]
    fn preview_shows_the_line_after_the_replace() {
        let query = compiled(r"let (\w+)", true);
        let line = LineMatch {
            line: 0,
            byte_range: 4..14,
            line_text: "    let needle = 1;".into(),
            line_offset: 0,
        };
        let (text, range) = preview_line(&line, &query, "const ${1}_V");
        assert_eq!(text, "    const needle_V = 1;");
        assert_eq!(&text[range], "const needle_V");
    }
}
