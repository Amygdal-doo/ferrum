//! Changed regions ("hunks") of a file against HEAD for the gutter
//! popover: what a change replaced, reverting it in the buffer, staging it
//! with `git apply --cached` (a patch made here, no libgit2), and stepping
//! from change to change.

use std::io::{Read as _, Write as _};
use std::path::Path;

use ferrumeditor_host::{Host, LocalHost, ProcessSpec, StdioMode};

use similar::{Algorithm, DiffOp, TextDiff, capture_diff_slices};

use crate::git::{LineMark, relative_path_with, split_lines};

/// One run of changed lines. Line numbers are 0-based and count lines the
/// way [`crate::git::diff_marks`] does (split on `\n`, `\r` dropped).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    /// First replaced line in HEAD's version.
    pub old_start: usize,
    /// HEAD's lines this change replaced (empty for pure additions).
    pub old_lines: Vec<String>,
    /// First line of the change in the current text.
    pub new_start: usize,
    /// The lines that replaced them (empty for pure deletions).
    pub new_lines: Vec<String>,
}

impl Hunk {
    pub fn kind(&self) -> LineMark {
        match (self.old_lines.is_empty(), self.new_lines.is_empty()) {
            (true, _) => LineMark::Added,
            (false, true) => LineMark::Deleted,
            (false, false) => LineMark::Modified,
        }
    }

    /// The line the gutter marks for this change: its first line, or for
    /// a deletion the line below it (the last line at the end of the file).
    pub fn anchor_line(&self, line_count: usize) -> usize {
        if self.new_lines.is_empty() {
            self.new_start.min(line_count.saturating_sub(1))
        } else {
            self.new_start
        }
    }

    /// Whether `line` is one the gutter marks for this change.
    pub fn covers(&self, line: usize, line_count: usize) -> bool {
        let start = self.anchor_line(line_count);
        line >= start && line < start + self.new_lines.len().max(1)
    }
}

/// Changed regions of `current` against `base`, in order.
pub fn diff_hunks(base: &str, current: &str) -> Vec<Hunk> {
    let old = split_lines(base);
    let new = split_lines(current);
    let mut hunks: Vec<Hunk> = Vec::new();
    let mut open: Option<Hunk> = None;
    for op in capture_diff_slices(Algorithm::Myers, &old, &new) {
        let (old_range, new_range) = match op {
            DiffOp::Equal { .. } => {
                hunks.extend(open.take());
                continue;
            }
            DiffOp::Delete {
                old_index,
                old_len,
                new_index,
            } => (old_index..old_index + old_len, new_index..new_index),
            DiffOp::Insert {
                old_index,
                new_index,
                new_len,
            } => (old_index..old_index, new_index..new_index + new_len),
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
        let hunk = open.get_or_insert_with(|| Hunk {
            old_start: old_range.start,
            old_lines: Vec::new(),
            new_start: new_range.start,
            new_lines: Vec::new(),
        });
        hunk.old_lines
            .extend(old[old_range].iter().map(|l| (*l).to_string()));
        hunk.new_lines
            .extend(new[new_range].iter().map(|l| (*l).to_string()));
    }
    hunks.extend(open);
    hunks
}

/// The change the gutter shows at `line`, if any.
pub fn hunk_at(hunks: &[Hunk], line: usize, line_count: usize) -> Option<&Hunk> {
    hunks.iter().find(|h| h.covers(line, line_count))
}

/// The line of the next (or previous) change from `line`, wrapping around
/// the file; `None` without changes.
pub fn next_change(hunks: &[Hunk], line: usize, line_count: usize, forward: bool) -> Option<usize> {
    let anchors: Vec<usize> = hunks.iter().map(|h| h.anchor_line(line_count)).collect();
    if forward {
        anchors
            .iter()
            .find(|a| **a > line)
            .or(anchors.first())
            .copied()
    } else {
        anchors
            .iter()
            .rev()
            .find(|a| **a < line)
            .or(anchors.last())
            .copied()
    }
}

/// `current` with `hunk` put back to HEAD's lines.
pub fn revert_hunk(current: &str, hunk: &Hunk) -> String {
    let mut lines: Vec<&str> = split_lines(current);
    let start = hunk.new_start.min(lines.len());
    let end = (start + hunk.new_lines.len()).min(lines.len());
    lines.splice(start..end, hunk.old_lines.iter().map(String::as_str));
    lines.join("\n")
}

/// A patch (with three lines of context) that applies only `hunk` to
/// `base`, the file at `path` (relative to the repository, `/`-separated).
pub fn hunk_patch(base: &str, hunk: &Hunk, path: &str) -> String {
    let crlf = base.contains("\r\n");
    let normalized = base.replace("\r\n", "\n");
    let mut lines: Vec<&str> = normalized.split('\n').collect();
    let start = hunk.old_start.min(lines.len());
    let end = (start + hunk.old_lines.len()).min(lines.len());
    lines.splice(start..end, hunk.new_lines.iter().map(String::as_str));
    let mut staged = lines.join("\n");
    if crlf {
        staged = staged.replace('\n', "\r\n");
    }
    let diff = TextDiff::from_lines(base, staged.as_str());
    let body = diff
        .unified_diff()
        .context_radius(3)
        .header(&format!("a/{path}"), &format!("b/{path}"))
        .to_string();
    format!("diff --git a/{path} b/{path}\n{body}")
}

/// Stages `hunk` of `file` (whose HEAD version is `base`) in the index.
pub fn stage_hunk(repo_root: &Path, file: &Path, base: &str, hunk: &Hunk) -> Result<(), String> {
    stage_hunk_with(&LocalHost, repo_root, file, base, hunk)
}

/// [`stage_hunk`] with `git` run on `host`.
pub fn stage_hunk_with(
    host: &dyn Host,
    repo_root: &Path,
    file: &Path,
    base: &str,
    hunk: &Hunk,
) -> Result<(), String> {
    let relative = relative_path_with(host.fs(), repo_root, file)
        .ok_or("The file is outside the repository")?;
    let patch = hunk_patch(base, hunk, &relative);
    let spec = ProcessSpec::new("git")
        .arg("-C")
        .arg(repo_root)
        .args([
            "--no-optional-locks",
            "apply",
            "--cached",
            "--whitespace=nowarn",
            "-",
        ])
        .stdout(StdioMode::Null);
    let mut child = host
        .spawn(&spec)
        .map_err(|e| format!("Could not run git: {e}"))?;
    child
        .take_stdin()
        .ok_or("git has no stdin")?
        .write_all(patch.as_bytes())
        .map_err(|e| format!("Could not write the patch: {e}"))?;
    let mut stderr = Vec::new();
    if let Some(mut pipe) = child.take_stderr() {
        pipe.read_to_end(&mut stderr)
            .map_err(|e| format!("git apply failed: {e}"))?;
    }
    let status = child
        .wait()
        .map_err(|e| format!("git apply failed: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        let message = String::from_utf8_lossy(&stderr).trim().to_string();
        Err(if message.is_empty() {
            "git apply --cached failed".to_string()
        } else {
            message
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    fn lines(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn hunks_group_adjacent_changes() {
        let hunks = diff_hunks("a\nb\nc\nd\ne\n", "a\nB\nB2\nc\ne\n");
        assert_eq!(
            hunks,
            vec![
                Hunk {
                    old_start: 1,
                    old_lines: lines(&["b"]),
                    new_start: 1,
                    new_lines: lines(&["B", "B2"]),
                },
                Hunk {
                    old_start: 3,
                    old_lines: lines(&["d"]),
                    new_start: 4,
                    new_lines: Vec::new(),
                },
            ]
        );
        assert_eq!(hunks[0].kind(), LineMark::Modified);
        assert_eq!(hunks[1].kind(), LineMark::Deleted);
        assert!(diff_hunks("same\n", "same\n").is_empty());
    }

    #[test]
    fn hunk_lookup_matches_the_gutter_marks() {
        let base = "a\nb\nc\n";
        let current = "a\nx\nb\n";
        let hunks = diff_hunks(base, current);
        let count = split_lines(current).len();
        // Line 1 was added; line 3 ("" after the last newline) carries
        // the deletion of "c".
        assert_eq!(
            hunk_at(&hunks, 1, count).map(Hunk::kind),
            Some(LineMark::Added)
        );
        assert!(hunk_at(&hunks, 0, count).is_none());
        let marks = crate::git::diff_marks(base, current);
        for (line, mark) in marks {
            assert_eq!(hunk_at(&hunks, line, count).map(Hunk::kind), Some(mark));
        }
    }

    #[test]
    fn next_and_previous_change_wrap() {
        let hunks = diff_hunks("1\n2\n3\n4\n5\n6\n", "1\nX\n3\n4\nY\n6\n");
        let count = 7;
        assert_eq!(next_change(&hunks, 0, count, true), Some(1));
        assert_eq!(next_change(&hunks, 1, count, true), Some(4));
        assert_eq!(next_change(&hunks, 4, count, true), Some(1));
        assert_eq!(next_change(&hunks, 4, count, false), Some(1));
        assert_eq!(next_change(&hunks, 0, count, false), Some(4));
        assert_eq!(next_change(&[], 0, count, true), None);
    }

    #[test]
    fn revert_puts_back_head_lines() {
        let base = "a\nb\nc\nd\n";
        let current = "a\nB\nc\nd\nnew\n";
        let hunks = diff_hunks(base, current);
        assert_eq!(hunks.len(), 2);
        assert_eq!(revert_hunk(current, &hunks[0]), "a\nb\nc\nd\nnew\n");
        assert_eq!(revert_hunk(current, &hunks[1]), "a\nB\nc\nd\n");
        let deleted = diff_hunks(base, "a\nd\n");
        assert_eq!(revert_hunk("a\nd\n", &deleted[0]), base);
    }

    #[test]
    fn patch_holds_only_the_hunk() {
        let base = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n";
        let current = "1\nTWO\n3\n4\n5\n6\n7\n8\n9\nTEN\n";
        let hunks = diff_hunks(base, current);
        let patch = hunk_patch(base, &hunks[0], "src/a.txt");
        assert!(
            patch.starts_with(
                "diff --git a/src/a.txt b/src/a.txt\n--- a/src/a.txt\n+++ b/src/a.txt\n"
            )
        );
        assert!(patch.contains("-2\n+TWO\n"));
        assert!(!patch.contains("TEN"));
    }

    #[test]
    fn stage_hunk_with_git() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let git = |args: &[&str]| {
            let status = Command::new("git")
                .arg("-C")
                .arg(root)
                .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
                .args(args)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .expect("git");
            assert!(status.success(), "git {args:?}");
        };
        let base = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n";
        std::fs::write(root.join("a.txt"), base).expect("write");
        git(&["init", "-q"]);
        git(&["add", "a.txt"]);
        git(&["commit", "-q", "-m", "init"]);
        let current = "1\nTWO\n3\n4\n5\n6\n7\n8\n9\nTEN\n";
        std::fs::write(root.join("a.txt"), current).expect("write");
        let hunks = diff_hunks(base, current);
        stage_hunk(root, &root.join("a.txt"), base, &hunks[1]).expect("staged");
        let staged = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["show", ":a.txt"])
            .output()
            .expect("git show");
        assert_eq!(
            String::from_utf8_lossy(&staged.stdout),
            "1\n2\n3\n4\n5\n6\n7\n8\n9\nTEN\n"
        );
        // The same hunk again no longer applies to the index.
        assert!(stage_hunk(root, &root.join("a.txt"), base, &hunks[1]).is_err());
    }
}
