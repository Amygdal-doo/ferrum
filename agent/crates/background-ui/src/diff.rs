//! A task's branch diff for the Review tab, read-only: `git diff`'s patch
//! split into files and hunks. (FerrumChat's hunk review accepts and
//! rejects changes against a session snapshot, so it cannot show a branch
//! diff; this draws the same hunks without the buttons.)

use ferrumagent_core::review::LineKind;

/// One file of a patch.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiffFile {
    pub path: String,
    pub additions: usize,
    pub deletions: usize,
    pub binary: bool,
    pub hunks: Vec<DiffHunk>,
}

/// `@@ -a,b +c,d @@` and its lines.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiffHunk {
    pub header: String,
    pub lines: Vec<(LineKind, String)>,
}

/// The files of a unified diff (as `git diff --binary` prints it).
pub fn parse(patch: &str) -> Vec<DiffFile> {
    let mut files: Vec<DiffFile> = Vec::new();
    for line in patch.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            files.push(DiffFile {
                path: path_from_header(rest),
                ..DiffFile::default()
            });
            continue;
        }
        let Some(file) = files.last_mut() else {
            continue;
        };
        if line.starts_with("@@") {
            file.hunks.push(DiffHunk {
                header: line.to_string(),
                lines: Vec::new(),
            });
            continue;
        }
        if file.hunks.is_empty() {
            if let Some(path) = line.strip_prefix("+++ b/") {
                file.path = path.to_string();
            } else if line.starts_with("Binary files") || line == "GIT binary patch" {
                file.binary = true;
            }
            continue;
        }
        let hunk = file.hunks.last_mut().expect("a hunk");
        let (kind, text) = match line.split_at_checked(1) {
            Some(("+", text)) => {
                file.additions += 1;
                (LineKind::Added, text)
            }
            Some(("-", text)) => {
                file.deletions += 1;
                (LineKind::Removed, text)
            }
            Some((" ", text)) => (LineKind::Context, text),
            // "\ No newline at end of file", or an empty context line.
            Some(("\\", _)) => continue,
            None => (LineKind::Context, ""),
            Some(_) => continue,
        };
        hunk.lines.push((kind, text.to_string()));
    }
    files
}

/// `a/x b/x` → `x` (the new side).
fn path_from_header(rest: &str) -> String {
    match rest.rsplit_once(" b/") {
        Some((_, path)) => path.to_string(),
        None => rest.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_hunks_and_counts() {
        let patch = [
            "diff --git a/a.txt b/a.txt",
            "index 1..2 100644",
            "--- a/a.txt",
            "+++ b/a.txt",
            "@@ -1,3 +1,3 @@",
            " one",
            "-two",
            "+TWO",
            " three",
            "\\ No newline at end of file",
            "diff --git a/new.txt b/new.txt",
            "new file mode 100644",
            "--- /dev/null",
            "+++ b/new.txt",
            "@@ -0,0 +1 @@",
            "+hello",
            "diff --git a/logo.png b/logo.png",
            "GIT binary patch",
            "literal 3",
        ]
        .join("\n");
        let patch = patch.as_str();
        let files = parse(patch);
        assert_eq!(files.len(), 3);
        assert_eq!(files[0].path, "a.txt");
        assert_eq!((files[0].additions, files[0].deletions), (1, 1));
        assert_eq!(files[0].hunks.len(), 1);
        assert_eq!(files[0].hunks[0].header, "@@ -1,3 +1,3 @@");
        assert_eq!(
            files[0].hunks[0].lines[1],
            (LineKind::Removed, "two".to_string())
        );
        assert_eq!(files[0].hunks[0].lines.len(), 4);
        assert_eq!(files[1].path, "new.txt");
        assert_eq!(files[1].additions, 1);
        assert!(files[2].binary);
        assert!(files[2].hunks.is_empty());
        assert!(parse("").is_empty());
    }
}
