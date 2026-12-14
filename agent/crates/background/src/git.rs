//! The git side of background tasks, through the `git` command (blocking:
//! call it off the UI thread). Each task gets a worktree on a new branch
//! from the base commit, so the user's checkout, index and stash are never
//! touched while it runs.
//!
//! Calls that write to a repository (worktrees, branches, commits, merges)
//! hold [`repo_lock`] so two tasks never race for `index.lock` or a ref.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

/// Runs `git -C dir args…`; stdout, or `git <args>: <stderr>`.
pub fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    git_env(dir, args, &[])
}

pub(crate) fn git_env(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<String, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .envs(env.iter().copied())
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("git: {e}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let error = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(format!("git {}: {error}", args.join(" ")))
    }
}

/// The repository's shared git directory (the same for all its
/// worktrees).
pub fn common_dir(dir: &Path) -> Result<PathBuf, String> {
    let out = git(dir, &["rev-parse", "--git-common-dir"])?;
    let path = PathBuf::from(out.trim());
    let path = if path.is_absolute() {
        path
    } else {
        dir.join(path)
    };
    Ok(path.canonicalize().unwrap_or(path))
}

static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();

/// One mutex per repository (keyed by its common git directory), shared
/// by every worktree of it.
pub fn repo_lock(dir: &Path) -> Arc<Mutex<()>> {
    let key = common_dir(dir).unwrap_or_else(|_| dir.to_path_buf());
    LOCKS
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(key)
        .or_default()
        .clone()
}

/// Runs `f` holding the repository's lock.
pub(crate) fn locked<T>(dir: &Path, f: impl FnOnce() -> T) -> T {
    let lock = repo_lock(dir);
    let _guard: MutexGuard<'_, ()> = lock.lock().unwrap_or_else(PoisonError::into_inner);
    f()
}

/// Where a task starts from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Base {
    /// The repository's top folder.
    pub root: PathBuf,
    /// The branch checked out (`HEAD` when detached).
    pub ref_name: String,
    pub sha: String,
}

/// The repository holding `path`, its current branch and HEAD commit.
pub fn base_of(path: &Path) -> Result<Base, String> {
    let top = git(path, &["rev-parse", "--show-toplevel"])
        .map_err(|_| format!("{} is not in a git repository.", path.display()))?;
    let root = PathBuf::from(top.trim());
    let root = root.canonicalize().unwrap_or(root);
    let sha = git(&root, &["rev-parse", "--verify", "HEAD^{commit}"])
        .map_err(|_| "Commit something first: tasks start from HEAD.".to_string())?
        .trim()
        .to_string();
    let ref_name = git(&root, &["symbolic-ref", "--quiet", "--short", "HEAD"])
        .map(|r| r.trim().to_string())
        .unwrap_or_else(|_| "HEAD".into());
    Ok(Base {
        root,
        ref_name,
        sha,
    })
}

/// Like [`base_of`], starting from `branch` (a branch or any commit-ish)
/// instead of HEAD when one is given.
pub fn base_on(path: &Path, branch: Option<&str>) -> Result<Base, String> {
    let base = base_of(path)?;
    let Some(branch) = branch.map(str::trim).filter(|b| !b.is_empty()) else {
        return Ok(base);
    };
    let sha = git(
        &base.root,
        &["rev-parse", "--verify", &format!("{branch}^{{commit}}")],
    )
    .map_err(|_| format!("There is no branch or commit named {branch}."))?
    .trim()
    .to_string();
    Ok(Base {
        ref_name: branch.trim_start_matches("refs/heads/").to_string(),
        sha,
        ..base
    })
}

/// The repository's local branches, by name.
pub fn branches(path: &Path) -> Result<Vec<String>, String> {
    let out = git(
        path,
        &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
    )?;
    Ok(out
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect())
}

/// Creates `worktree` on a new `branch` at `base`; returns its canonical
/// path.
pub fn add_worktree(
    repo: &Path,
    worktree: &Path,
    branch: &str,
    base: &str,
) -> Result<PathBuf, String> {
    if let Some(parent) = worktree.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let target = worktree.to_string_lossy().into_owned();
    locked(repo, || {
        git(repo, &["worktree", "add", "-b", branch, &target, base])
    })?;
    Ok(worktree
        .canonicalize()
        .unwrap_or_else(|_| worktree.to_path_buf()))
}

/// Keeps `pattern` out of `git status` through `info/exclude` (once).
pub fn exclude(repo: &Path, pattern: &str) -> Result<(), String> {
    let file = common_dir(repo)?.join("info").join("exclude");
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    if text.lines().any(|line| line.trim() == pattern) {
        return Ok(());
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let mut text = text;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(pattern);
    text.push('\n');
    std::fs::write(&file, text).map_err(|e| format!("{}: {e}", file.display()))
}

/// An author for commits when the repository has none configured.
fn identity(dir: &Path) -> Vec<(&'static str, &'static str)> {
    if git(dir, &["config", "user.email"]).is_ok() {
        return Vec::new();
    }
    vec![
        ("GIT_AUTHOR_NAME", "Ferrum Agent"),
        ("GIT_AUTHOR_EMAIL", "agent@ferrum.invalid"),
        ("GIT_COMMITTER_NAME", "Ferrum Agent"),
        ("GIT_COMMITTER_EMAIL", "agent@ferrum.invalid"),
    ]
}

/// Commits everything in `worktree` (untracked files included, hooks
/// skipped: it is the agent's own branch). `None` when nothing changed.
pub fn commit_all(worktree: &Path, message: &str) -> Result<Option<String>, String> {
    locked(worktree, || {
        git(worktree, &["add", "-A"])?;
        if git(worktree, &["diff", "--cached", "--quiet"]).is_ok() {
            return Ok(None);
        }
        let env = identity(worktree);
        git_env(
            worktree,
            &["commit", "--no-verify", "--quiet", "-m", message],
            &env,
        )?;
        Ok(Some(
            git(worktree, &["rev-parse", "HEAD"])?.trim().to_string(),
        ))
    })
}

/// What a task changed against its base.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Diff {
    /// `git diff --binary`.
    pub patch: String,
    /// `(path, +lines, −lines)`; binary files count 0 / 0.
    pub files: Vec<(String, usize, usize)>,
}

impl Diff {
    pub fn totals(&self) -> (usize, usize) {
        self.files
            .iter()
            .fold((0, 0), |(a, d), (_, add, del)| (a + add, d + del))
    }
}

fn parse_numstat(numstat: &str) -> Vec<(String, usize, usize)> {
    numstat
        .lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            let add = parts.next()?.parse().unwrap_or(0);
            let del = parts.next()?.parse().unwrap_or(0);
            Some((parts.next()?.to_string(), add, del))
        })
        .collect()
}

/// Everything `worktree` holds now (committed or not, untracked files
/// included) against `base`. Staged in a scratch index, so the worktree's
/// own index is left alone.
pub fn diff(worktree: &Path, base: &str) -> Result<Diff, String> {
    let git_dir = git(worktree, &["rev-parse", "--absolute-git-dir"])?;
    let index = PathBuf::from(git_dir.trim()).join("ferrum-diff-index");
    let index_str = index.to_string_lossy().into_owned();
    let env = [("GIT_INDEX_FILE", index_str.as_str())];
    let result = (|| {
        git_env(worktree, &["read-tree", "HEAD"], &env)?;
        git_env(worktree, &["add", "-A"], &env)?;
        let patch = git_env(worktree, &["diff", "--cached", "--binary", base], &env)?;
        let numstat = git_env(worktree, &["diff", "--cached", "--numstat", base], &env)?;
        Ok(Diff {
            patch,
            files: parse_numstat(&numstat),
        })
    })();
    let _ = std::fs::remove_file(&index);
    result
}

/// The committed difference between `base` and `branch`.
pub fn branch_diff(repo: &Path, base: &str, branch: &str) -> Result<Diff, String> {
    let range = format!("{base}..{branch}");
    Ok(Diff {
        patch: git(repo, &["diff", "--binary", &range])?,
        files: parse_numstat(&git(repo, &["diff", "--numstat", &range])?),
    })
}

/// Uncommitted changes as `git status --porcelain` lines.
pub fn dirty(dir: &Path) -> Result<Vec<String>, String> {
    Ok(git(dir, &["status", "--porcelain"])?
        .lines()
        .map(str::to_string)
        .collect())
}

pub fn branch_exists(repo: &Path, branch: &str) -> bool {
    git(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ],
    )
    .is_ok()
}

/// Removes a task's worktree (its uncommitted changes are lost); a folder
/// already gone is not an error.
pub fn remove(repo: &Path, worktree: &Path) -> Result<(), String> {
    locked(repo, || {
        let removed = if worktree.exists() {
            let path = worktree.to_string_lossy().into_owned();
            git(repo, &["worktree", "remove", "--force", &path]).map(|_| ())
        } else {
            Ok(())
        };
        git(repo, &["worktree", "prune"]).ok();
        removed
    })
}

/// Deletes `branch` (merged or not); a missing branch is not an error.
pub fn delete_branch(repo: &Path, branch: &str) -> Result<(), String> {
    if !branch_exists(repo, branch) {
        return Ok(());
    }
    locked(repo, || git(repo, &["branch", "-D", branch]).map(|_| ()))
}

/// Forgets worktrees whose folders were deleted.
pub fn prune(repo: &Path) -> Result<(), String> {
    locked(repo, || git(repo, &["worktree", "prune"]).map(|_| ()))
}

/// Worktrees of `repo` under `dir` (to find ones no task owns).
pub fn leftovers(repo: &Path, dir: &Path) -> Vec<PathBuf> {
    let Ok(list) = git(repo, &["worktree", "list", "--porcelain"]) else {
        return Vec::new();
    };
    let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    list.lines()
        .filter_map(|line| line.strip_prefix("worktree "))
        .map(PathBuf::from)
        .filter(|path| path.starts_with(&dir))
        .collect()
}
