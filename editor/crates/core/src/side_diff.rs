//! Side-by-side rows for the diff pane ("Compare with HEAD", "Compare
//! Selected Files"): both versions aligned line by line, with the
//! `similar` diff FerrumIDE's gutter marks use.

use similar::{Algorithm, DiffOp, capture_diff_slices};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    Equal,
    /// Only on the left.
    Removed,
    /// Only on the right.
    Added,
    /// Different on the two sides.
    Changed,
}

/// One aligned row: a 0-based line number and its text on each side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SideRow {
    pub kind: RowKind,
    pub left: Option<(usize, String)>,
    pub right: Option<(usize, String)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SideDiff {
    pub rows: Vec<SideRow>,
    /// Lines only on the right / only on the left (changed rows count on
    /// both).
    pub added: usize,
    pub removed: usize,
    /// Rows where a run of changes starts.
    pub change_starts: Vec<usize>,
}

impl SideDiff {
    pub fn is_identical(&self) -> bool {
        self.change_starts.is_empty()
    }
}

/// Lines of `text` for display: `\r` dropped, no empty line after a final
/// newline.
fn display_lines(text: &str) -> Vec<&str> {
    let text = text.strip_suffix('\n').unwrap_or(text);
    if text.is_empty() {
        return Vec::new();
    }
    text.split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect()
}

/// `left` and `right` aligned for a two-column view.
pub fn side_by_side(left: &str, right: &str) -> SideDiff {
    let old = display_lines(left);
    let new = display_lines(right);
    let mut diff = SideDiff::default();
    let side = |lines: &[&str], i: usize| Some((i, lines[i].to_string()));
    let mut in_change = false;
    for op in capture_diff_slices(Algorithm::Myers, &old, &new) {
        let (old_range, new_range) = match op {
            DiffOp::Equal {
                old_index,
                new_index,
                len,
            } => {
                in_change = false;
                for i in 0..len {
                    diff.rows.push(SideRow {
                        kind: RowKind::Equal,
                        left: side(&old, old_index + i),
                        right: side(&new, new_index + i),
                    });
                }
                continue;
            }
            DiffOp::Delete {
                old_index, old_len, ..
            } => (old_index..old_index + old_len, 0..0),
            DiffOp::Insert {
                new_index, new_len, ..
            } => (0..0, new_index..new_index + new_len),
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => (
                old_index..old_index + old_len,
                new_index..new_index + new_len,
            ),
        };
        if !in_change {
            diff.change_starts.push(diff.rows.len());
            in_change = true;
        }
        let rows = old_range.len().max(new_range.len());
        for i in 0..rows {
            let left = (i < old_range.len()).then(|| old_range.start + i);
            let right = (i < new_range.len()).then(|| new_range.start + i);
            let kind = match (left, right) {
                (Some(_), Some(_)) => RowKind::Changed,
                (Some(_), None) => RowKind::Removed,
                _ => RowKind::Added,
            };
            diff.added += usize::from(right.is_some());
            diff.removed += usize::from(left.is_some());
            diff.rows.push(SideRow {
                kind,
                left: left.and_then(|i| side(&old, i)),
                right: right.and_then(|i| side(&new, i)),
            });
        }
    }
    diff
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(diff: &SideDiff) -> Vec<RowKind> {
        diff.rows.iter().map(|r| r.kind).collect()
    }

    #[test]
    fn identical_files() {
        let diff = side_by_side("a\nb\n", "a\r\nb\r\n");
        assert!(diff.is_identical());
        assert_eq!(kinds(&diff), vec![RowKind::Equal; 2]);
        assert!(side_by_side("", "").rows.is_empty());
    }

    #[test]
    fn rows_line_up_changes() {
        let diff = side_by_side("a\nb\nc\nd\n", "a\nB\nB2\nc\n");
        assert_eq!(
            kinds(&diff),
            vec![
                RowKind::Equal,
                RowKind::Changed,
                RowKind::Added,
                RowKind::Equal,
                RowKind::Removed,
            ]
        );
        assert_eq!(diff.rows[1].left, Some((1, "b".into())));
        assert_eq!(diff.rows[1].right, Some((1, "B".into())));
        assert_eq!(diff.rows[2].left, None);
        assert_eq!(diff.rows[4].left, Some((3, "d".into())));
        assert_eq!(diff.rows[4].right, None);
        assert_eq!(diff.change_starts, vec![1, 4]);
        assert_eq!((diff.added, diff.removed), (2, 2));
    }
}
