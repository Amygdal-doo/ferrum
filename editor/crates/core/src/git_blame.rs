//! Inline blame: who last changed each line, from `git blame --porcelain`
//! (the git CLI, no libgit2), the "author, 3 days ago • summary" text
//! shown after the caret line, and mapping blamed lines onto a buffer
//! edited since.

use std::io::{Read as _, Write as _};
use std::path::Path;

use ferrumeditor_host::{Host, LocalHost, ProcessSpec, StdioMode};

use similar::{Algorithm, DiffOp, capture_diff_slices};

use crate::git::{relative_path_with, split_lines};

/// The commit that last touched a line.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BlameCommit {
    pub hash: String,
    pub author: String,
    pub author_mail: String,
    /// Seconds since the Unix epoch.
    pub author_time: i64,
    pub summary: String,
}

impl BlameCommit {
    /// Lines git has not committed yet carry the all-zero hash.
    pub fn is_uncommitted(&self) -> bool {
        self.hash.chars().all(|c| c == '0')
    }

    pub fn short_hash(&self) -> &str {
        &self.hash[..self.hash.len().min(8)]
    }
}

/// A file's blame: one commit per line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Blame {
    commits: Vec<BlameCommit>,
    /// Index into `commits` for each 0-based line.
    lines: Vec<Option<usize>>,
}

impl Blame {
    pub fn line(&self, line: usize) -> Option<&BlameCommit> {
        self.lines
            .get(line)
            .copied()
            .flatten()
            .and_then(|i| self.commits.get(i))
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }
}

/// Parses `git blame --porcelain` output.
pub fn parse_porcelain(output: &str) -> Blame {
    let mut blame = Blame::default();
    let mut current: Option<(usize, usize)> = None; // (commit, final line)
    let is_header = |line: &str| {
        let mut parts = line.split(' ');
        let hash = parts.next().unwrap_or_default();
        hash.len() >= 40 && hash.chars().all(|c| c.is_ascii_hexdigit()) && parts.count() >= 2
    };
    for line in output.lines() {
        if line.starts_with('\t') {
            if let Some((commit, final_line)) = current {
                if blame.lines.len() <= final_line {
                    blame.lines.resize(final_line + 1, None);
                }
                blame.lines[final_line] = Some(commit);
                // Lines of a group after the first repeat only the header.
                current = Some((commit, final_line + 1));
            }
            continue;
        }
        if is_header(line) {
            let mut parts = line.split(' ');
            let hash = parts.next().unwrap_or_default();
            let final_line = parts
                .nth(1)
                .and_then(|n| n.parse::<usize>().ok())
                .unwrap_or(1)
                .saturating_sub(1);
            let commit = match blame.commits.iter().position(|c| c.hash == hash) {
                Some(index) => index,
                None => {
                    blame.commits.push(BlameCommit {
                        hash: hash.to_string(),
                        ..BlameCommit::default()
                    });
                    blame.commits.len() - 1
                }
            };
            current = Some((commit, final_line));
            continue;
        }
        let Some((commit, _)) = current else {
            continue;
        };
        let entry = &mut blame.commits[commit];
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        match key {
            "author" => entry.author = value.to_string(),
            "author-mail" => {
                entry.author_mail = value.trim_matches(['<', '>']).to_string();
            }
            "author-time" => entry.author_time = value.parse().unwrap_or(0),
            "summary" => entry.summary = value.to_string(),
            _ => {}
        }
    }
    blame
}

/// Blames `contents` (the buffer as it is now) as the version of `file`;
/// `None` when git is missing or the file is not tracked.
pub fn blame(repo_root: &Path, file: &Path, contents: &str) -> Option<Blame> {
    blame_with(&LocalHost, repo_root, file, contents)
}

/// [`blame`] with `git` run on `host`.
pub fn blame_with(host: &dyn Host, repo_root: &Path, file: &Path, contents: &str) -> Option<Blame> {
    let relative = relative_path_with(host.fs(), repo_root, file)?;
    let spec = ProcessSpec::new("git")
        .arg("-C")
        .arg(repo_root)
        .args([
            "--no-optional-locks",
            "blame",
            "--porcelain",
            "--contents",
            "-",
            "--",
        ])
        .arg(relative)
        .stderr(StdioMode::Null);
    let mut child = host.spawn(&spec).ok()?;
    let mut stdin = child.take_stdin()?;
    let contents = contents.to_string();
    // Write from another thread: git may fill stdout before reading all of
    // stdin.
    let writer = std::thread::spawn(move || stdin.write_all(contents.as_bytes()));
    let mut stdout = Vec::new();
    let read = child.take_stdout()?.read_to_end(&mut stdout);
    let status = child.wait().ok()?;
    writer.join().ok()?.ok()?;
    read.ok()?;
    if !status.success() {
        return None;
    }
    Some(parse_porcelain(&String::from_utf8_lossy(&stdout)))
}

/// A commit's full message (`git show -s --format=%B`).
pub fn commit_message(repo_root: &Path, hash: &str) -> Option<String> {
    commit_message_with(&LocalHost, repo_root, hash)
}

/// [`commit_message`] with `git` run on `host`.
pub fn commit_message_with(host: &dyn Host, repo_root: &Path, hash: &str) -> Option<String> {
    let spec = ProcessSpec::new("git")
        .arg("-C")
        .arg(repo_root)
        .args(["--no-optional-locks", "show", "-s", "--format=%B", hash])
        .stdin(StdioMode::Null)
        .stderr(StdioMode::Null);
    let output = host.output(&spec).ok()?;
    output.status.success().then(|| {
        String::from_utf8_lossy(&output.stdout)
            .trim_end()
            .to_string()
    })
}

/// "3 days ago" for an age in seconds.
pub fn relative_time(seconds: i64) -> String {
    let seconds = seconds.max(0);
    let (n, unit) = match seconds {
        0..60 => return "just now".to_string(),
        60..3_600 => (seconds / 60, "minute"),
        3_600..86_400 => (seconds / 3_600, "hour"),
        86_400..604_800 => (seconds / 86_400, "day"),
        604_800..2_592_000 => (seconds / 604_800, "week"),
        2_592_000..31_536_000 => (seconds / 2_592_000, "month"),
        _ => (seconds / 31_536_000, "year"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

/// Longest summary shown inline, in chars.
const SUMMARY_CHARS: usize = 60;

/// The inline text: "author, 3 days ago • summary"; `None` = an edited
/// line not committed yet.
pub fn annotation(commit: Option<&BlameCommit>, now: i64) -> String {
    let Some(commit) = commit.filter(|c| !c.is_uncommitted()) else {
        return "You • Uncommitted changes".to_string();
    };
    let mut summary: String = commit.summary.chars().take(SUMMARY_CHARS).collect();
    if commit.summary.chars().count() > SUMMARY_CHARS {
        summary.push('…');
    }
    format!(
        "{}, {} • {}",
        commit.author,
        relative_time(now - commit.author_time),
        summary
    )
}

/// For each line of `current`, the line of `blamed` it still is (`None`
/// for lines edited since). `None` when more than `limit` lines changed:
/// the blame is too stale to show.
pub fn line_map(blamed: &str, current: &str, limit: usize) -> Option<Vec<Option<usize>>> {
    let old = split_lines(blamed);
    let new = split_lines(current);
    let mut map = vec![None; new.len()];
    let mut changed = 0;
    for op in capture_diff_slices(Algorithm::Myers, &old, &new) {
        match op {
            DiffOp::Equal {
                old_index,
                new_index,
                len,
            } => {
                for i in 0..len {
                    map[new_index + i] = Some(old_index + i);
                }
            }
            DiffOp::Insert { new_len, .. } | DiffOp::Replace { new_len, .. } => {
                changed += new_len;
            }
            DiffOp::Delete { old_len, .. } => changed += old_len,
        }
        if changed > limit {
            return None;
        }
    }
    Some(map)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    const PORCELAIN: &str = "\
1111111111111111111111111111111111111111 1 1 2
author Ada
author-mail <ada@example.com>
author-time 1000
author-tz +0000
committer Ada
summary First commit
filename a.txt
\tone
1111111111111111111111111111111111111111 2 2
\ttwo
0000000000000000000000000000000000000000 3 3 1
author Not Committed Yet
author-mail <not.committed.yet>
author-time 2000
summary Version of a.txt from a.txt
filename a.txt
\tthree
";

    #[test]
    fn parses_porcelain_groups() {
        let blame = parse_porcelain(PORCELAIN);
        assert_eq!(blame.line_count(), 3);
        let first = blame.line(0).expect("line 0");
        assert_eq!(first.author, "Ada");
        assert_eq!(first.author_mail, "ada@example.com");
        assert_eq!(first.author_time, 1000);
        assert_eq!(first.summary, "First commit");
        assert_eq!(first.short_hash(), "11111111");
        assert_eq!(blame.line(1), Some(first));
        assert!(blame.line(2).expect("line 2").is_uncommitted());
        assert!(blame.line(3).is_none());
    }

    #[test]
    fn relative_times() {
        assert_eq!(relative_time(5), "just now");
        assert_eq!(relative_time(60), "1 minute ago");
        assert_eq!(relative_time(7_200), "2 hours ago");
        assert_eq!(relative_time(3 * 86_400), "3 days ago");
        assert_eq!(relative_time(14 * 86_400), "2 weeks ago");
        assert_eq!(relative_time(65 * 86_400), "2 months ago");
        assert_eq!(relative_time(800 * 86_400), "2 years ago");
    }

    #[test]
    fn annotation_text() {
        let blame = parse_porcelain(PORCELAIN);
        let now = 1000 + 3 * 86_400;
        assert_eq!(
            annotation(blame.line(0), now),
            "Ada, 3 days ago • First commit"
        );
        assert_eq!(annotation(blame.line(2), now), "You • Uncommitted changes");
        assert_eq!(annotation(None, now), "You • Uncommitted changes");
        let long = BlameCommit {
            hash: "1".repeat(40),
            author: "B".into(),
            summary: "x".repeat(80),
            ..BlameCommit::default()
        };
        assert!(annotation(Some(&long), 0).ends_with(&format!("{}…", "x".repeat(60))));
    }

    #[test]
    fn line_map_follows_edits() {
        let map = line_map("a\nb\nc\n", "new\na\nc\n", 10).expect("small edit");
        assert_eq!(map, vec![None, Some(0), Some(2), Some(3)]);
        assert!(line_map("a\nb\nc\n", "x\ny\nz\n", 2).is_none());
    }

    #[test]
    fn blames_with_git() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let git = |args: &[&str]| {
            let status = Command::new("git")
                .arg("-C")
                .arg(root)
                .args(["-c", "user.name=Ada", "-c", "user.email=ada@example.com"])
                .args(args)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .expect("git");
            assert!(status.success(), "git {args:?}");
        };
        std::fs::write(root.join("a.txt"), "one\ntwo\n").expect("write");
        git(&["init", "-q"]);
        git(&["add", "a.txt"]);
        git(&["commit", "-q", "-m", "Add a"]);
        let file = root.join("a.txt");
        let blame = blame(root, &file, "one\nchanged\n").expect("blame");
        let first = blame.line(0).expect("line 0");
        assert_eq!(first.author, "Ada");
        assert_eq!(first.summary, "Add a");
        assert!(blame.line(1).expect("line 1").is_uncommitted());
        assert_eq!(commit_message(root, &first.hash).as_deref(), Some("Add a"));
        // Untracked files have no blame.
        std::fs::write(root.join("new.txt"), "x\n").expect("write");
        assert!(super::blame(root, &root.join("new.txt"), "x\n").is_none());
    }
}
