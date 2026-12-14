//! Document sync: whether the server wants whole texts or range changes,
//! the range changes (`TextDocumentContentChangeEvent`s) that turn the
//! text the server has into the buffer's, and ranges kept elsewhere
//! (hints, tokens, highlights) following the buffer's edits.

use std::ops::Range;

use serde_json::{Value, json};

use super::position::{PositionEncoding, offset_to_position};
use crate::buffer::Buffer;

/// More separate changes than this are sent as the whole text.
const MAX_CHANGES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncKind {
    /// The server wants no changes (we still send the whole text).
    None,
    Full,
    Incremental,
}

/// `capabilities.textDocumentSync`: a number or `{ change: n }`.
pub fn sync_kind(capabilities: &Value) -> SyncKind {
    let sync = &capabilities["textDocumentSync"];
    let kind = sync.as_u64().or_else(|| sync["change"].as_u64());
    match kind {
        Some(2) => SyncKind::Incremental,
        Some(0) => SyncKind::None,
        _ => SyncKind::Full,
    }
}

/// A changed stretch: `old` in the text the server has, `new` in the
/// buffer. Spans are sorted and never touch.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Span {
    old: Range<usize>,
    new: Range<usize>,
}

/// Folds the buffer's edits (replaced range in the text at that moment,
/// inserted length) into disjoint changed spans.
fn changed_spans(edits: &[(Range<usize>, usize)]) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    for (range, inserted) in edits {
        let (a, b) = (range.start, range.end.max(range.start));
        let delta = *inserted as isize - (b - a) as isize;
        // Spans touching [a, b] merge with the edit.
        let first = spans.partition_point(|s| s.new.end < a);
        let last = spans.partition_point(|s| s.new.start <= b);
        // Text outside every span is the same in both: shift by the spans
        // before it.
        let shift_before = |index: usize| -> isize {
            spans[..index]
                .last()
                .map_or(0, |s| s.new.end as isize - s.old.end as isize)
        };
        let merged = if first < last {
            let (head, tail) = (&spans[first], &spans[last - 1]);
            let old_start = if a < head.new.start {
                head.old.start - (head.new.start - a)
            } else {
                head.old.start
            };
            let old_end = if b > tail.new.end {
                tail.old.end + (b - tail.new.end)
            } else {
                tail.old.end
            };
            let new_start = a.min(head.new.start);
            let new_end = (b.max(tail.new.end) as isize + delta) as usize;
            Span {
                old: old_start..old_end,
                new: new_start..new_end,
            }
        } else {
            let shift = shift_before(first);
            Span {
                old: (a as isize - shift) as usize..(b as isize - shift) as usize,
                new: a..a + inserted,
            }
        };
        spans.splice(first..last, [merged]);
        for span in &mut spans[first + 1..] {
            span.new = (span.new.start as isize + delta) as usize
                ..(span.new.end as isize + delta) as usize;
        }
    }
    spans
}

/// The `contentChanges` that turn `old` (the text the server has) into
/// `new`, given `new`'s edits since `old`. Changes are listed from the
/// end of the document backwards, so each range is a position in the
/// server's text as it stands. `None` when a whole-text change is better
/// (too many scattered edits).
pub fn incremental_changes(
    old: &Buffer,
    new: &Buffer,
    edits: &[(Range<usize>, usize)],
    encoding: PositionEncoding,
) -> Option<Vec<Value>> {
    let spans = changed_spans(edits);
    if spans.len() > MAX_CHANGES {
        return None;
    }
    let changes = spans
        .iter()
        .rev()
        .map(|span| {
            let start = offset_to_position(old, span.old.start, encoding);
            let end = offset_to_position(old, span.old.end, encoding);
            json!({
                "range": { "start": start.to_json(), "end": end.to_json() },
                "text": new.slice(span.new.clone()),
            })
        })
        .collect();
    Some(changes)
}

/// Where `range` is after `edits` (oldest first): moved by edits before
/// it, `None` once an edit touches its inside. An insertion at its start
/// pushes it right; one at its end leaves it.
pub fn follow_edits(range: Range<usize>, edits: &[(Range<usize>, usize)]) -> Option<Range<usize>> {
    let mut range = range;
    for (edit, inserted) in edits {
        let shift = |o: usize| o + inserted - edit.len();
        let before = if range.is_empty() {
            // A point (an inlay hint) stays put when text is typed at it.
            edit.end < range.start || (edit.end == range.start && !edit.is_empty())
        } else {
            edit.end <= range.start
        };
        if before {
            range = shift(range.start)..shift(range.end);
        } else if edit.start < range.end || (range.is_empty() && edit.start < range.start) {
            return None;
        }
    }
    Some(range)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lsp::position::{LspRange, range_to_offsets};

    /// Applies changes the way a server does.
    fn apply(buffer: &mut Buffer, changes: &[Value], encoding: PositionEncoding) {
        for change in changes {
            let range: LspRange = serde_json::from_value(change["range"].clone()).expect("a range");
            let offsets = range_to_offsets(buffer, range, encoding);
            buffer.edit(offsets, change["text"].as_str().expect("text"));
        }
    }

    fn check(text: &str, steps: &[(Range<usize>, &str)], encoding: PositionEncoding) -> usize {
        let old = Buffer::new(text);
        let mut new = old.clone();
        for (range, insert) in steps {
            new.edit(range.clone(), insert);
        }
        let edits = new.edits_since(old.version()).expect("journal");
        let changes = incremental_changes(&old, &new, &edits, encoding).expect("changes");
        let mut server = old.clone();
        apply(&mut server, &changes, encoding);
        assert_eq!(server.text(), new.text(), "{steps:?} {changes:?}");
        changes.len()
    }

    #[test]
    fn sync_kind_from_number_or_options() {
        assert_eq!(
            sync_kind(&json!({"textDocumentSync": 2})),
            SyncKind::Incremental
        );
        assert_eq!(
            sync_kind(&json!({"textDocumentSync": {"openClose": true, "change": 2}})),
            SyncKind::Incremental
        );
        assert_eq!(sync_kind(&json!({"textDocumentSync": 1})), SyncKind::Full);
        assert_eq!(sync_kind(&json!({"textDocumentSync": 0})), SyncKind::None);
        assert_eq!(sync_kind(&json!({})), SyncKind::Full);
    }

    #[test]
    fn typing_merges_into_one_change() {
        let n = check(
            "fn main() {}\n",
            &[(11..11, "a"), (12..12, "b"), (13..13, "c"), (13..14, "")],
            PositionEncoding::Utf16,
        );
        assert_eq!(n, 1);
    }

    #[test]
    fn scattered_edits_become_separate_changes() {
        // Two cursors far apart, then a deletion that spans one of them.
        let text = "line one\nline two\nline three\nline four\n";
        let n = check(
            text,
            &[(0..0, "// "), (32..32, "X"), (3..7, ""), (40..41, "\n\n")],
            PositionEncoding::Utf16,
        );
        assert!(n >= 2, "{n}");
        check(
            text,
            &[(5..5, "a"), (2..9, ""), (0..0, "z")],
            PositionEncoding::Utf8,
        );
        check(text, &[(0..text.len(), "all new")], PositionEncoding::Utf16);
    }

    #[test]
    fn positions_count_utf16_or_bytes() {
        // Edits after astral and accented characters, across lines.
        let text = "a😀b\nčx = \"é\";\n";
        for encoding in [PositionEncoding::Utf16, PositionEncoding::Utf8] {
            check(text, &[(5..6, "Z"), (9..9, "😀"), (0..0, "\n")], encoding);
            check(text, &[(1..5, ""), (3..8, "ok")], encoding);
        }
        let old = Buffer::new("a😀b");
        let mut new = old.clone();
        new.edit(5..6, "c");
        let edits = new.edits_since(0).expect("journal");
        let changes =
            incremental_changes(&old, &new, &edits, PositionEncoding::Utf16).expect("changes");
        assert_eq!(
            changes[0]["range"]["start"],
            json!({"line": 0, "character": 3})
        );
        assert_eq!(changes[0]["text"], "c");
    }

    #[test]
    fn random_edits_round_trip() {
        // A small deterministic generator: many edit sequences, checked
        // against applying the changes.
        let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n.max(1) as u64) as usize
        };
        let pieces = ["", "x", "é", "😀", "\n", "ab\ncd", "  "];
        for _ in 0..300 {
            let mut buffer = Buffer::new("start é\nsecond 😀 line\nthird\n");
            let old = buffer.clone();
            for _ in 0..1 + next(6) {
                let a = buffer.clip(next(buffer.len() + 1));
                let b = buffer.clip((a + next(6)).min(buffer.len()));
                buffer.edit(a..b, pieces[next(pieces.len())]);
            }
            let edits = buffer.edits_since(old.version()).expect("journal");
            for encoding in [PositionEncoding::Utf16, PositionEncoding::Utf8] {
                let changes =
                    incremental_changes(&old, &buffer, &edits, encoding).expect("changes");
                let mut server = old.clone();
                apply(&mut server, &changes, encoding);
                assert_eq!(server.text(), buffer.text());
            }
        }
    }

    #[test]
    fn too_many_changes_fall_back() {
        let text = "x\n".repeat(200);
        let old = Buffer::new(&text);
        let mut new = old.clone();
        for row in (0..150).rev() {
            new.edit(row * 2..row * 2 + 1, "y");
        }
        let edits = new.edits_since(0).expect("journal");
        assert!(incremental_changes(&old, &new, &edits, PositionEncoding::Utf16).is_none());
    }

    #[test]
    fn ranges_follow_edits() {
        // Before, after, inside, and insertions at the edges.
        assert_eq!(follow_edits(10..15, &[(0..2, 5)]), Some(13..18));
        assert_eq!(follow_edits(10..15, &[(20..22, 0)]), Some(10..15));
        assert_eq!(follow_edits(10..15, &[(12..13, 0)]), None);
        assert_eq!(follow_edits(10..15, &[(10..10, 2)]), Some(12..17));
        assert_eq!(follow_edits(10..15, &[(15..15, 2)]), Some(10..15));
        assert_eq!(follow_edits(10..15, &[(14..16, 0)]), None);
        // A point stays where text is typed at it, moves for text before.
        assert_eq!(follow_edits(5..5, &[(5..5, 3)]), Some(5..5));
        assert_eq!(follow_edits(5..5, &[(2..3, 3)]), Some(7..7));
        assert_eq!(follow_edits(5..5, &[(4..6, 0)]), None);
        assert_eq!(follow_edits(5..5, &[(5..6, 0)]), Some(5..5));
    }
}
