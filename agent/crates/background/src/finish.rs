//! Finishing a task, always on the user's explicit action:
//!
//! - **Apply**: bring the task's branch into the user's checkout with
//!   `merge --no-ff`, `merge --squash` or `cherry-pick`. A checkout with
//!   uncommitted changes to tracked files is refused; on a conflict the
//!   operation is aborted (the checkout is left as it was) and the
//!   conflicting files are reported.
//! - **Create PR**: `git push -u` and `gh pr create`, through a
//!   [`CommandRunner`] so tests (and hosts) can stand in for them.
//! - **Discard**: remove the worktree and delete the branch.
//!
//! The plain functions are blocking git; [`Scheduler`] wraps them for a
//! task and records the outcome.

use std::path::Path;

use crate::git::{self, git, git_env, locked};
use crate::model::{LogKind, Outcome, TaskStatus};
use crate::scheduler::Scheduler;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyMode {
    /// A merge commit (`merge --no-ff`).
    Merge,
    /// One new commit with all the changes (`merge --squash`).
    Squash,
    /// The task's commits replayed on top (`cherry-pick`).
    CherryPick,
}

impl ApplyMode {
    pub fn outcome(self) -> Outcome {
        match self {
            Self::Merge => Outcome::Merged,
            Self::Squash => Outcome::Squashed,
            Self::CherryPick => Outcome::CherryPicked,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FinishError {
    /// The checkout has uncommitted changes (`git status --porcelain`).
    Dirty(Vec<String>),
    /// The checkout is on another branch than the task started from.
    WrongBranch { expected: String, actual: String },
    /// Aborted; these files conflicted.
    Conflict(Vec<String>),
    /// The branch has nothing the checkout lacks.
    NothingToApply,
    /// `gh` is not installed or not on `PATH`.
    GhMissing,
    /// The task is in the wrong state, or anything else.
    Other(String),
}

impl std::fmt::Display for FinishError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Dirty(files) => write!(
                f,
                "Commit or stash your changes first ({} file{} changed).",
                files.len(),
                if files.len() == 1 { "" } else { "s" }
            ),
            Self::WrongBranch { expected, actual } => write!(
                f,
                "Check out {expected} first (the checkout is on {actual})."
            ),
            Self::Conflict(files) => {
                write!(f, "Conflicts in {}; nothing was changed.", files.join(", "))
            }
            Self::NothingToApply => write!(f, "The branch has no changes to apply."),
            Self::GhMissing => write!(
                f,
                "Install the GitHub CLI (gh) and run `gh auth login` to open pull requests."
            ),
            Self::Other(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for FinishError {}

impl From<String> for FinishError {
    fn from(e: String) -> Self {
        Self::Other(e)
    }
}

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

fn conflicts(repo: &Path) -> Vec<String> {
    git(repo, &["diff", "--name-only", "--diff-filter=U"])
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

/// Brings `branch` into `repo`'s checkout. `into`: the branch the
/// checkout must be on (`None` or `HEAD`: any). Returns the new HEAD.
pub fn apply(
    repo: &Path,
    branch: &str,
    into: Option<&str>,
    mode: ApplyMode,
    message: &str,
) -> Result<String, FinishError> {
    locked(repo, || apply_locked(repo, branch, into, mode, message))
}

fn apply_locked(
    repo: &Path,
    branch: &str,
    into: Option<&str>,
    mode: ApplyMode,
    message: &str,
) -> Result<String, FinishError> {
    if let Some(expected) = into.filter(|b| *b != "HEAD") {
        let actual = git(repo, &["symbolic-ref", "--quiet", "--short", "HEAD"])
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "a detached HEAD".into());
        if actual != expected {
            return Err(FinishError::WrongBranch {
                expected: expected.into(),
                actual,
            });
        }
    }
    let dirty: Vec<String> = git::dirty(repo)?
        .into_iter()
        .filter(|line| !line.starts_with("??"))
        .collect();
    if !dirty.is_empty() {
        return Err(FinishError::Dirty(dirty));
    }
    if !git::branch_exists(repo, branch) {
        return Err(FinishError::Other(format!("The branch {branch} is gone.")));
    }
    if git(repo, &["merge-base", "--is-ancestor", branch, "HEAD"]).is_ok() {
        return Err(FinishError::NothingToApply);
    }
    let env = identity(repo);
    let result = match mode {
        ApplyMode::Merge => git_env(
            repo,
            &[
                "merge",
                "--no-ff",
                "--no-verify",
                "--no-edit",
                "-m",
                message,
                branch,
            ],
            &env,
        )
        .map(|_| ()),
        ApplyMode::Squash => git_env(repo, &["merge", "--squash", branch], &env).and_then(|_| {
            if git(repo, &["diff", "--cached", "--quiet"]).is_ok() {
                return Err(String::new());
            }
            git_env(
                repo,
                &["commit", "--no-verify", "--quiet", "-m", message],
                &env,
            )
            .map(|_| ())
        }),
        ApplyMode::CherryPick => {
            // Commits whose change is not in HEAD yet (`git cherry`: `+`),
            // oldest first; ones picked before are skipped.
            let commits: Vec<String> = git(repo, &["cherry", "HEAD", branch])?
                .lines()
                .filter_map(|l| l.strip_prefix("+ "))
                .map(str::to_string)
                .collect();
            if commits.is_empty() {
                return Err(FinishError::NothingToApply);
            }
            let mut args = vec!["cherry-pick"];
            args.extend(commits.iter().map(String::as_str));
            git_env(repo, &args, &env).map(|_| ())
        }
    };
    match result {
        Ok(()) => Ok(git(repo, &["rev-parse", "HEAD"])?.trim().to_string()),
        Err(error) => {
            let files = conflicts(repo);
            abort(repo, mode);
            if mode == ApplyMode::Squash && error.is_empty() {
                Err(FinishError::NothingToApply)
            } else if files.is_empty() {
                Err(FinishError::Other(error))
            } else {
                Err(FinishError::Conflict(files))
            }
        }
    }
}

/// Puts the checkout back as it was before a failed apply (its tracked
/// files were clean, so nothing of the user's is lost).
fn abort(repo: &Path, mode: ApplyMode) {
    let git_dir = git(repo, &["rev-parse", "--absolute-git-dir"])
        .map(|s| std::path::PathBuf::from(s.trim()))
        .unwrap_or_default();
    match mode {
        ApplyMode::Merge if git_dir.join("MERGE_HEAD").exists() => {
            git(repo, &["merge", "--abort"]).ok();
        }
        ApplyMode::CherryPick if git_dir.join("CHERRY_PICK_HEAD").exists() => {
            git(repo, &["cherry-pick", "--abort"]).ok();
        }
        ApplyMode::Squash => {
            git(repo, &["reset", "--hard", "--quiet", "HEAD"]).ok();
        }
        _ => {}
    }
}

/// What a [`CommandRunner`] ran.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProgramOutput {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Runs a program (`git`, `gh`) for [`create_pr`]. `Err` when it cannot
/// start (`NotFound`: not installed).
pub trait CommandRunner: Send + Sync {
    fn run(&self, program: &str, args: &[String], cwd: &Path) -> std::io::Result<ProgramOutput>;
}

/// Runs programs as child processes, never prompting on a terminal.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemRunner;

impl CommandRunner for SystemRunner {
    fn run(&self, program: &str, args: &[String], cwd: &Path) -> std::io::Result<ProgramOutput> {
        let output = std::process::Command::new(program)
            .args(args)
            .current_dir(cwd)
            .stdin(std::process::Stdio::null())
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GH_PROMPT_DISABLED", "1")
            .output()?;
        Ok(ProgramOutput {
            success: output.status.success(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }
}

/// What [`create_pr`] opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequest<'a> {
    pub remote: &'a str,
    pub branch: &'a str,
    /// The branch the PR merges into.
    pub base: &'a str,
    pub title: &'a str,
    pub body: &'a str,
}

/// Pushes the branch and opens a pull request with `gh`; returns its URL.
/// Only ever called on the user's click.
pub fn create_pr(
    runner: &dyn CommandRunner,
    repo: &Path,
    pr: &PullRequest<'_>,
) -> Result<String, FinishError> {
    if pr.base.is_empty() || pr.base == "HEAD" {
        return Err(FinishError::Other(
            "The task started from a detached HEAD: there is no branch to open a pull request against."
                .into(),
        ));
    }
    let args = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let push = runner
        .run("git", &args(&["push", "-u", pr.remote, pr.branch]), repo)
        .map_err(|e| FinishError::Other(format!("git: {e}")))?;
    if !push.success {
        return Err(FinishError::Other(format!(
            "git push: {}",
            push.stderr.trim()
        )));
    }
    let created = runner.run(
        "gh",
        &args(&[
            "pr", "create", "--head", pr.branch, "--base", pr.base, "--title", pr.title, "--body",
            pr.body,
        ]),
        repo,
    );
    let created = match created {
        Ok(out) => out,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(FinishError::GhMissing),
        Err(e) => return Err(FinishError::Other(format!("gh: {e}"))),
    };
    if !created.success {
        return Err(FinishError::Other(format!(
            "gh pr create: {}",
            created.stderr.trim()
        )));
    }
    created
        .stdout
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| l.starts_with("http"))
        .map(str::to_string)
        .ok_or_else(|| FinishError::Other("gh did not print the pull request's URL.".into()))
}

/// Removes the worktree and deletes the branch.
pub fn discard(repo: &Path, worktree: &Path, branch: &str) -> Result<(), FinishError> {
    git::remove(repo, worktree)?;
    git::delete_branch(repo, branch)?;
    Ok(())
}

impl Scheduler {
    /// What the task changed against its base: everything in its worktree
    /// (committed or not), or its branch once the worktree is gone.
    /// Blocking (git).
    pub fn diff(&self, id: &str) -> Result<git::Diff, String> {
        let task = self.task(id).ok_or("No such task.")?;
        if task.worktree.exists() {
            git::diff(&task.worktree, &task.base_sha)
        } else {
            git::branch_diff(&task.repo, &task.base_sha, &task.branch)
        }
    }

    fn finishable(&self, id: &str) -> Result<crate::model::BackgroundTask, FinishError> {
        let task = self
            .task(id)
            .ok_or(FinishError::Other("No such task.".into()))?;
        if !task.status.can_finish() || self.inner.state().running.contains_key(id) {
            return Err(FinishError::Other(format!(
                "A {} task cannot be applied.",
                task.status.label()
            )));
        }
        Ok(task)
    }

    /// Applies a Done task's branch to the user's checkout (which must be
    /// on the task's base branch). Blocking (git).
    pub fn apply(&self, id: &str, mode: ApplyMode) -> Result<String, FinishError> {
        let task = self.finishable(id)?;
        let message = format!(
            "{}\n\nFerrum background agent task {} ({})",
            task.title, task.id, task.branch
        );
        let result = apply(
            &task.repo,
            &task.branch,
            Some(&task.base_ref),
            mode,
            &message,
        );
        match &result {
            Ok(sha) => {
                self.inner.log(
                    id,
                    LogKind::Notice {
                        message: format!(
                            "{} into {} ({sha}).",
                            mode.outcome().label(),
                            task.base_ref
                        ),
                    },
                );
                self.inner.update(id, |t| t.outcome = Some(mode.outcome()));
                self.inner.set_status(id, TaskStatus::Applied);
            }
            Err(e) => self.inner.log(
                id,
                LogKind::Error {
                    message: e.to_string(),
                },
            ),
        }
        result
    }

    /// Pushes a Done task's branch to `remote` and opens a pull request
    /// against its base branch; returns the URL. Blocking.
    pub fn create_pr(
        &self,
        id: &str,
        runner: &dyn CommandRunner,
        remote: &str,
    ) -> Result<String, FinishError> {
        let task = self.finishable(id)?;
        let body = format!(
            "{}\n\n---\nOpened by a Ferrum background agent (task {}).",
            task.prompt.trim(),
            task.id
        );
        let result = create_pr(
            runner,
            &task.repo,
            &PullRequest {
                remote,
                branch: &task.branch,
                base: &task.base_ref,
                title: &task.title,
                body: &body,
            },
        );
        match &result {
            Ok(url) => {
                self.inner.log(
                    id,
                    LogKind::Notice {
                        message: format!("Pull request opened: {url}"),
                    },
                );
                let url = url.clone();
                self.inner.update(id, |t| {
                    t.pr_url = Some(url);
                    t.outcome = Some(Outcome::PrOpened);
                });
                self.inner.set_status(id, TaskStatus::Applied);
            }
            Err(e) => self.inner.log(
                id,
                LogKind::Error {
                    message: e.to_string(),
                },
            ),
        }
        result
    }

    /// Deletes a task's worktree and branch (after the user confirmed).
    /// Stop a running task first. Blocking (git).
    pub fn discard(&self, id: &str) -> Result<(), FinishError> {
        let task = self
            .task(id)
            .ok_or(FinishError::Other("No such task.".into()))?;
        let busy = {
            let state = self.inner.state();
            state.running.contains_key(id) || state.queue.iter().any(|q| q == id)
        };
        if busy || task.status.is_active() {
            return Err(FinishError::Other("Stop the task first.".into()));
        }
        discard(&task.repo, &task.worktree, &task.branch)?;
        self.inner.log(
            id,
            LogKind::Notice {
                message: format!("Discarded the worktree and branch {}.", task.branch),
            },
        );
        self.inner.set_status(id, TaskStatus::Discarded);
        Ok(())
    }
}
