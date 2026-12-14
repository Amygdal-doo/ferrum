//! Find in files: walks a folder (respecting `.gitignore`), skips binary and
//! oversized files, and reports matches per line. The walk runs on the
//! project's host (`ferrumeditor_host::search`); these are its entry points.
//! A multi-root workspace searches each root in turn ([`search_roots`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

pub use ferrumeditor_host::search::{FileMatch, LineMatch, ProjectSearchResult, SearchLimits};
use ferrumeditor_host::{Fs, LocalFs};

use crate::find::{FindError, SearchQuery};
use crate::workspace_file::{self, WorkspaceRoot};

/// Searches every text file under `root`. Setting `cancel` stops the walk at
/// the next file; the partial result is returned with `cancelled = true`.
pub fn search_project(
    root: &Path,
    query: &SearchQuery,
    limits: &SearchLimits,
    cancel: &AtomicBool,
) -> Result<ProjectSearchResult, FindError> {
    search_project_where(root, query, limits, cancel, &|_| true)
}

/// [`search_project`] over the files whose path relative to `root` passes
/// `allow` (a file mask).
pub fn search_project_where(
    root: &Path,
    query: &SearchQuery,
    limits: &SearchLimits,
    cancel: &AtomicBool,
    allow: &dyn Fn(&Path) -> bool,
) -> Result<ProjectSearchResult, FindError> {
    search_project_with_buffers(root, query, limits, cancel, allow, &HashMap::new())
}

/// [`search_project_where`] reading the files in `buffers` (absolute path →
/// text, e.g. open files with unsaved edits) from there instead of disk.
pub fn search_project_with_buffers(
    root: &Path,
    query: &SearchQuery,
    limits: &SearchLimits,
    cancel: &AtomicBool,
    allow: &dyn Fn(&Path) -> bool,
    buffers: &HashMap<PathBuf, String>,
) -> Result<ProjectSearchResult, FindError> {
    search_project_with(&LocalFs, root, query, limits, cancel, allow, buffers)
}

/// [`search_project_with_buffers`] run by `fs`, where the files are.
pub fn search_project_with(
    fs: &dyn Fs,
    root: &Path,
    query: &SearchQuery,
    limits: &SearchLimits,
    cancel: &AtomicBool,
    allow: &dyn Fn(&Path) -> bool,
    buffers: &HashMap<PathBuf, String>,
) -> Result<ProjectSearchResult, FindError> {
    fs.search(root, query, limits, cancel, allow, buffers)
}

/// One root's part of a multi-root search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootMatches {
    pub root: PathBuf,
    /// The root's unique label (see `workspace_file::labels`).
    pub label: String,
    pub result: ProjectSearchResult,
}

/// [`search_project_with_buffers`] over every root, in order, sharing
/// `limits.max_results`. A file inside a root nested in another is only
/// searched in the inner one; `allow` sees paths relative to their root.
/// Roots without matches are left out.
pub fn search_roots(
    roots: &[WorkspaceRoot],
    query: &SearchQuery,
    limits: &SearchLimits,
    cancel: &AtomicBool,
    allow: &dyn Fn(&Path) -> bool,
    buffers: &HashMap<PathBuf, String>,
) -> Result<Vec<RootMatches>, FindError> {
    search_roots_with(&LocalFs, roots, query, limits, cancel, allow, buffers)
}

/// [`search_roots`] run by `fs`, where the files are.
pub fn search_roots_with(
    fs: &dyn Fs,
    roots: &[WorkspaceRoot],
    query: &SearchQuery,
    limits: &SearchLimits,
    cancel: &AtomicBool,
    allow: &dyn Fn(&Path) -> bool,
    buffers: &HashMap<PathBuf, String>,
) -> Result<Vec<RootMatches>, FindError> {
    let labels = workspace_file::labels(roots);
    let mut found = Vec::new();
    let mut remaining = limits.max_results;
    for (root, label) in roots.iter().zip(labels) {
        let inner: Vec<&Path> = roots
            .iter()
            .map(|r| r.path.as_path())
            .filter(|p| *p != root.path && p.starts_with(&root.path))
            .collect();
        let allow_here = |relative: &Path| {
            let absolute = root.path.join(relative);
            !inner.iter().any(|i| absolute.starts_with(i)) && allow(relative)
        };
        let limits = SearchLimits {
            max_results: remaining,
            ..limits.clone()
        };
        let result =
            search_project_with(fs, &root.path, query, &limits, cancel, &allow_here, buffers)?;
        remaining = remaining.saturating_sub(result.total_matches);
        let stop = result.truncated || result.cancelled;
        if !result.files.is_empty() || stop {
            found.push(RootMatches {
                root: root.path.clone(),
                label,
                result,
            });
        }
        if stop {
            break;
        }
    }
    Ok(found)
}

#[cfg(test)]
use ferrumeditor_host::search::windowed;

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn project() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        fs::create_dir_all(root.join("src")).expect("mkdir");
        fs::create_dir_all(root.join("target")).expect("mkdir");
        fs::create_dir_all(root.join(".git")).expect("mkdir");
        fs::write(root.join(".gitignore"), "target/\n").expect("write");
        fs::write(
            root.join("src/a.rs"),
            "fn main() {\n    let needle = 1;\n}\n",
        )
        .expect("write");
        fs::write(root.join("src/b.rs"), "needle needle\nnothing\nNEEDLE\n").expect("write");
        fs::write(root.join("target/out.rs"), "needle\n").expect("write");
        fs::write(root.join(".git/config"), "needle\n").expect("write");
        fs::write(root.join("bin.dat"), b"needle\0\x01").expect("write");
        dir
    }

    fn run(root: &Path, query: SearchQuery) -> ProjectSearchResult {
        search_project(
            root,
            &query,
            &SearchLimits::default(),
            &AtomicBool::new(false),
        )
        .expect("search")
    }

    #[test]
    fn searches_only_files_the_mask_allows() {
        let dir = project();
        let result = search_project_where(
            dir.path(),
            &SearchQuery::plain("needle"),
            &SearchLimits::default(),
            &AtomicBool::new(false),
            &|rel| rel.ends_with("b.rs"),
        )
        .expect("search");
        assert_eq!(result.files.len(), 1);
        assert!(result.files[0].path.ends_with("src/b.rs"));
    }

    #[test]
    fn open_buffers_are_searched_instead_of_disk() {
        let dir = project();
        let buffers =
            HashMap::from([(dir.path().join("src/a.rs"), "needle\nneedle\n".to_string())]);
        let result = search_project_with_buffers(
            dir.path(),
            &SearchQuery::plain("needle"),
            &SearchLimits::default(),
            &AtomicBool::new(false),
            &|_| true,
            &buffers,
        )
        .expect("search");
        assert!(result.files[0].path.ends_with("src/a.rs"));
        assert_eq!(
            result.files[0]
                .matches
                .iter()
                .map(|m| m.line)
                .collect::<Vec<_>>(),
            vec![0, 1]
        );
    }

    #[test]
    fn finds_matches_and_respects_gitignore() {
        let dir = project();
        let result = run(dir.path(), SearchQuery::plain("needle"));
        let names: Vec<_> = result
            .files
            .iter()
            .map(|f| {
                f.path
                    .strip_prefix(dir.path())
                    .expect("prefix")
                    .to_path_buf()
            })
            .collect();
        assert_eq!(
            names,
            vec![PathBuf::from("src/a.rs"), PathBuf::from("src/b.rs")]
        );
        assert_eq!(result.total_matches, 4);
        assert!(!result.truncated && !result.cancelled);
        let a = &result.files[0].matches[0];
        assert_eq!(a.line, 1);
        assert_eq!(a.byte_range, 8..14);
        assert_eq!(a.line_text, "    let needle = 1;");
        let b = &result.files[1].matches;
        assert_eq!(b.iter().map(|m| m.line).collect::<Vec<_>>(), vec![0, 0, 2]);
        assert_eq!(b[1].byte_range, 7..13);
    }

    #[test]
    fn case_sensitive_and_regex() {
        let dir = project();
        let result = run(
            dir.path(),
            SearchQuery::plain("NEEDLE").case_sensitive(true),
        );
        assert_eq!(result.total_matches, 1);
        let result = run(dir.path(), SearchQuery::plain(r"let \w+").regex(true));
        assert_eq!(result.total_matches, 1);
        assert_eq!(result.files[0].matches[0].byte_range, 4..14);
    }

    #[test]
    fn invalid_query_is_an_error() {
        let dir = project();
        let error = search_project(
            dir.path(),
            &SearchQuery::plain("(").regex(true),
            &SearchLimits::default(),
            &AtomicBool::new(false),
        );
        assert!(matches!(error, Err(FindError::InvalidRegex(_))));
    }

    #[test]
    fn several_roots_are_searched_with_labels() {
        let one = project();
        let two = tempfile::tempdir().expect("tempdir");
        fs::create_dir_all(two.path().join("api/inner")).expect("mkdir");
        fs::write(two.path().join("api/b.rs"), "needle\n").expect("write");
        fs::write(two.path().join("api/inner/c.rs"), "needle needle\n").expect("write");
        let roots = [
            WorkspaceRoot::new(one.path()),
            WorkspaceRoot {
                path: two.path().join("api"),
                name: Some("API".into()),
            },
            WorkspaceRoot::new(two.path().join("api/inner")),
            WorkspaceRoot::new(two.path().join("nothing-here")),
        ];
        let query = SearchQuery::plain("needle");
        let search = |limits: &SearchLimits| {
            search_roots(
                &roots,
                &query,
                limits,
                &AtomicBool::new(false),
                &|_| true,
                &HashMap::new(),
            )
            .expect("search")
        };
        let found = search(&SearchLimits::default());
        let labels: Vec<&str> = found.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels.len(), 3);
        assert_eq!(labels[1..], ["API", "inner"]);
        assert_eq!(
            found[0].result,
            run(one.path(), SearchQuery::plain("needle"))
        );
        // inner/c.rs belongs to the inner root only.
        assert_eq!(found[1].result.files.len(), 1);
        assert_eq!(found[2].result.total_matches, 2);
        // The limit is for all roots together.
        let first = found[0].result.total_matches;
        let found = search(&SearchLimits {
            max_results: first + 2,
            ..SearchLimits::default()
        });
        assert_eq!(found.len(), 3);
        assert!(!found[1].result.truncated);
        assert!(found[2].result.truncated);
        assert_eq!(found[2].result.total_matches, 1);
    }

    #[test]
    fn max_results_truncates() {
        let dir = project();
        let limits = SearchLimits {
            max_results: 2,
            ..SearchLimits::default()
        };
        let result = search_project(
            dir.path(),
            &SearchQuery::plain("needle"),
            &limits,
            &AtomicBool::new(false),
        )
        .expect("search");
        assert_eq!(result.total_matches, 2);
        assert!(result.truncated);
    }

    #[test]
    fn cancel_stops_the_walk() {
        let dir = project();
        let result = search_project(
            dir.path(),
            &SearchQuery::plain("needle"),
            &SearchLimits::default(),
            &AtomicBool::new(true),
        )
        .expect("search");
        assert!(result.cancelled);
        assert!(result.files.is_empty());
    }

    #[test]
    fn oversized_files_are_skipped() {
        let dir = project();
        let limits = SearchLimits {
            max_file_size: 10,
            ..SearchLimits::default()
        };
        let result = search_project(
            dir.path(),
            &SearchQuery::plain("needle"),
            &limits,
            &AtomicBool::new(false),
        )
        .expect("search");
        assert!(result.files.is_empty());
    }

    #[test]
    fn long_lines_are_windowed() {
        let line = format!("{}needle{}", "x".repeat(1000), "y".repeat(1000));
        let m = windowed(&line, 3, 1000..1006, 400);
        assert!(m.line_text.len() <= 400);
        assert_eq!(&m.line_text[m.byte_range.clone()], "needle");
        assert_eq!(m.byte_range.start + m.line_offset, 1000);
    }
}
