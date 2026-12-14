//! Apply, Create PR and Discard on temporary repositories, with a local
//! bare remote and a fake `gh` (nothing reaches a real remote).

mod common;

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use common::{Harness, head, read, repo, run};
use ferrumagent_background::finish::{
    self, ApplyMode, CommandRunner, FinishError, ProgramOutput, PullRequest, SystemRunner,
};
use ferrumagent_background::git;
use ferrumagent_background::model::{Outcome, TaskStatus};
use serde_json::json;

/// A worktree on `branch` from HEAD with one commit per `(file, text)`.
fn branch_with(root: &Path, branch: &str, commits: &[(&str, &str)]) -> PathBuf {
    let path = root
        .parent()
        .expect("parent")
        .join("wts")
        .join(branch.replace('/', "-"));
    let wt = git::add_worktree(root, &path, branch, &head(root)).expect("worktree");
    for (file, text) in commits {
        std::fs::write(wt.join(file), text).expect("write");
        git::commit_all(&wt, &format!("edit {file}"))
            .expect("commit")
            .expect("a change");
    }
    wt
}

fn parents(root: &Path, rev: &str) -> usize {
    run(root, &["rev-list", "--parents", "-n", "1", rev])
        .split_whitespace()
        .count()
        - 1
}

#[test]
fn merge_squash_and_cherry_pick() {
    for mode in [ApplyMode::Merge, ApplyMode::Squash, ApplyMode::CherryPick] {
        let (_dir, root) = repo();
        let base = head(&root);
        branch_with(
            &root,
            "task",
            &[("new.txt", "new\n"), ("a.txt", "one\nTWO\nthree\n")],
        );
        let sha = finish::apply(&root, "task", Some("main"), mode, "Apply task")
            .unwrap_or_else(|e| panic!("{mode:?}: {e}"));
        assert_eq!(head(&root), sha);
        assert_eq!(read(&root.join("new.txt")), "new\n");
        assert_eq!(read(&root.join("a.txt")), "one\nTWO\nthree\n");
        assert_eq!(run(&root, &["status", "--porcelain"]), "", "{mode:?}");
        let new_commits = run(&root, &["rev-list", &format!("{base}..HEAD")])
            .lines()
            .count();
        match mode {
            ApplyMode::Merge => {
                assert_eq!(parents(&root, "HEAD"), 2);
                assert_eq!(new_commits, 3);
                assert!(run(&root, &["log", "-1", "--format=%s"]).contains("Apply task"));
            }
            ApplyMode::Squash => {
                assert_eq!(parents(&root, "HEAD"), 1);
                assert_eq!(new_commits, 1);
                assert!(run(&root, &["log", "-1", "--format=%s"]).contains("Apply task"));
            }
            ApplyMode::CherryPick => {
                assert_eq!(new_commits, 2);
                assert_eq!(
                    run(&root, &["log", "-1", "--format=%s"]).trim(),
                    "edit a.txt"
                );
            }
        }
        assert_eq!(
            finish::apply(&root, "task", Some("main"), mode, "again"),
            Err(FinishError::NothingToApply),
            "{mode:?}"
        );
    }
}

#[test]
fn conflicts_abort_and_leave_the_checkout_clean() {
    for mode in [ApplyMode::Merge, ApplyMode::Squash, ApplyMode::CherryPick] {
        let (_dir, root) = repo();
        branch_with(
            &root,
            "task",
            &[("other.txt", "x\n"), ("a.txt", "one\nBRANCH\nthree\n")],
        );
        std::fs::write(root.join("a.txt"), "one\nMAIN\nthree\n").expect("write");
        run(&root, &["commit", "-qam", "main change"]);
        // An untracked file of the user's survives the abort.
        std::fs::write(root.join("notes.txt"), "mine").expect("write");
        let before = head(&root);

        let result = finish::apply(&root, "task", Some("main"), mode, "Apply");
        assert_eq!(
            result,
            Err(FinishError::Conflict(vec!["a.txt".into()])),
            "{mode:?}"
        );
        assert_eq!(head(&root), before, "{mode:?}");
        assert_eq!(
            run(&root, &["status", "--porcelain"]),
            "?? notes.txt\n",
            "{mode:?}"
        );
        assert_eq!(read(&root.join("a.txt")), "one\nMAIN\nthree\n");
        assert!(!root.join("other.txt").exists(), "{mode:?}");
        assert!(!root.join(".git/MERGE_HEAD").exists());
        assert!(!root.join(".git/CHERRY_PICK_HEAD").exists());
    }
}

#[test]
fn a_dirty_or_wrong_checkout_is_refused() {
    let (_dir, root) = repo();
    branch_with(&root, "task", &[("new.txt", "new\n")]);
    std::fs::write(root.join("a.txt"), "edited").expect("write");
    let result = finish::apply(&root, "task", Some("main"), ApplyMode::Merge, "m");
    assert_eq!(result, Err(FinishError::Dirty(vec![" M a.txt".into()])));
    assert_eq!(read(&root.join("a.txt")), "edited", "left alone");
    run(&root, &["checkout", "-q", "--", "a.txt"]);

    run(&root, &["checkout", "-q", "-b", "elsewhere"]);
    let result = finish::apply(&root, "task", Some("main"), ApplyMode::Merge, "m");
    assert_eq!(
        result,
        Err(FinishError::WrongBranch {
            expected: "main".into(),
            actual: "elsewhere".into()
        })
    );
    assert!(finish::apply(&root, "gone", None, ApplyMode::Merge, "m").is_err());
    // Untracked files alone do not block.
    std::fs::write(root.join("scratch.txt"), "s").expect("write");
    finish::apply(&root, "task", None, ApplyMode::Merge, "m").expect("apply");
}

/// Runs `git` for real (against the local bare remote) and records `gh`.
struct FakeGh {
    calls: Mutex<Vec<(String, Vec<String>)>>,
    gh_installed: bool,
}

impl FakeGh {
    fn new(gh_installed: bool) -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            gh_installed,
        }
    }

    fn calls(&self) -> Vec<(String, Vec<String>)> {
        self.calls.lock().expect("lock").clone()
    }
}

impl CommandRunner for FakeGh {
    fn run(&self, program: &str, args: &[String], cwd: &Path) -> std::io::Result<ProgramOutput> {
        self.calls
            .lock()
            .expect("lock")
            .push((program.to_string(), args.to_vec()));
        match program {
            "git" => SystemRunner.run(program, args, cwd),
            "gh" if self.gh_installed => Ok(ProgramOutput {
                success: true,
                stdout: "Creating pull request…\nhttps://github.example/o/r/pull/7\n".into(),
                stderr: String::new(),
            }),
            _ => Err(std::io::Error::new(std::io::ErrorKind::NotFound, "no gh")),
        }
    }
}

/// A bare repository as `origin` of `root`.
fn bare_remote(dir: &Path, root: &Path) -> PathBuf {
    let remote = dir.join("remote.git");
    std::fs::create_dir_all(&remote).expect("mkdir");
    run(&remote, &["init", "-q", "--bare"]);
    run(
        root,
        &["remote", "add", "origin", &remote.to_string_lossy()],
    );
    remote
}

#[test]
fn create_pr_pushes_to_the_remote_and_calls_gh() {
    let (dir, root) = repo();
    let remote = bare_remote(dir.path(), &root);
    let wt = branch_with(&root, "ferrum/agent/x-1", &[("new.txt", "new\n")]);
    let runner = FakeGh::new(true);
    let pr = PullRequest {
        remote: "origin",
        branch: "ferrum/agent/x-1",
        base: "main",
        title: "Add new",
        body: "Body",
    };
    let url = finish::create_pr(&runner, &root, &pr).expect("pr");
    assert_eq!(url, "https://github.example/o/r/pull/7");
    assert_eq!(
        run(&remote, &["rev-parse", "ferrum/agent/x-1"]).trim(),
        head(&wt),
        "pushed"
    );
    assert_eq!(
        run(&root, &["config", "branch.ferrum/agent/x-1.remote"]).trim(),
        "origin",
        "-u set the upstream"
    );
    let calls = runner.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].0, "git");
    assert_eq!(calls[0].1, ["push", "-u", "origin", "ferrum/agent/x-1"]);
    assert_eq!(calls[1].0, "gh");
    assert_eq!(
        calls[1].1,
        [
            "pr",
            "create",
            "--head",
            "ferrum/agent/x-1",
            "--base",
            "main",
            "--title",
            "Add new",
            "--body",
            "Body"
        ]
    );

    // No gh: a hint.
    let missing = FakeGh::new(false);
    assert_eq!(
        finish::create_pr(&missing, &root, &pr),
        Err(FinishError::GhMissing)
    );
    assert!(FinishError::GhMissing.to_string().contains("gh auth login"));

    // A detached base: refused before anything runs.
    let none = FakeGh::new(true);
    let detached = PullRequest { base: "HEAD", ..pr };
    assert!(finish::create_pr(&none, &root, &detached).is_err());
    assert!(none.calls().is_empty());
}

#[test]
fn a_failed_push_stops_before_gh() {
    let (_dir, root) = repo();
    branch_with(&root, "b", &[("n", "n")]);
    let runner = FakeGh::new(true);
    let pr = PullRequest {
        remote: "nowhere",
        branch: "b",
        base: "main",
        title: "t",
        body: "b",
    };
    let err = finish::create_pr(&runner, &root, &pr).expect_err("no such remote");
    assert!(err.to_string().contains("git push"), "{err}");
    assert_eq!(runner.calls().len(), 1);
}

#[test]
fn discard_removes_the_worktree_and_branch() {
    let (_dir, root) = repo();
    let wt = branch_with(&root, "task", &[("n", "n")]);
    finish::discard(&root, &wt, "task").expect("discard");
    assert!(!wt.exists());
    assert!(!git::branch_exists(&root, "task"));
    finish::discard(&root, &wt, "task").expect("twice is fine");
}

#[test]
fn a_finished_task_is_applied_then_discarded_and_forgotten() {
    let h = Harness::new(3, None);
    h.mock.push_tool(
        "t1",
        "write_file",
        json!({"path": "feature.txt", "content": "feature\n"}),
    );
    h.mock.push_text("ok");
    let task = h.launch("Add the feature");
    h.wait(&task.id, TaskStatus::Done);
    let diff = h.scheduler.diff(&task.id).expect("diff");
    assert_eq!(diff.files, [("feature.txt".to_string(), 1, 0)]);

    h.scheduler
        .apply(&task.id, ApplyMode::Merge)
        .expect("apply");
    let applied = h.task(&task.id);
    assert_eq!(applied.status, TaskStatus::Applied);
    assert_eq!(applied.outcome, Some(Outcome::Merged));
    assert_eq!(read(&h.root.join("feature.txt")), "feature\n");
    assert_eq!(parents(&h.root, "HEAD"), 2);

    h.scheduler
        .forget(&task.id)
        .expect("forget an applied task");
    assert!(h.scheduler.task(&task.id).is_none());

    let h2 = Harness::new(3, None);
    h2.mock.push_text("nothing");
    let other = h2.launch("Throw away");
    h2.wait(&other.id, TaskStatus::Done);
    h2.scheduler.discard(&other.id).expect("discard");
    let discarded = h2.task(&other.id);
    assert_eq!(discarded.status, TaskStatus::Discarded);
    assert!(!discarded.worktree.exists());
    assert!(!git::branch_exists(&h2.root, &discarded.branch));
    assert!(h2.scheduler.apply(&other.id, ApplyMode::Merge).is_err());
    h2.scheduler.forget(&other.id).expect("forget");
    assert!(h2.scheduler.task(&other.id).is_none());
    assert!(h2.scheduler.log(&other.id).is_empty());
}

#[test]
fn a_task_opens_a_pull_request_on_click() {
    let h = Harness::new(3, None);
    let remote = bare_remote(h.dir.path(), &h.root);
    h.mock.push_tool(
        "t1",
        "write_file",
        json!({"path": "pr.txt", "content": "pr\n"}),
    );
    h.mock.push_text("ok");
    let task = h.launch("Open a PR");
    h.wait(&task.id, TaskStatus::Done);
    let runner = FakeGh::new(true);
    let url = h
        .scheduler
        .create_pr(&task.id, &runner, "origin")
        .expect("pr");
    let after = h.task(&task.id);
    assert_eq!(after.pr_url.as_deref(), Some(url.as_str()));
    assert_eq!(after.outcome, Some(Outcome::PrOpened));
    assert_eq!(after.status, TaskStatus::Applied);
    assert!(run(&remote, &["branch", "--list"]).contains(&after.branch));
    let calls = runner.calls();
    let gh = &calls[1].1;
    assert_eq!(gh[gh.len() - 3], "Open a PR");
    assert!(
        gh[gh.len() - 1].contains(&task.id),
        "the body names the task"
    );
}

#[test]
fn unfinished_tasks_cannot_be_applied_or_discarded_while_running() {
    let h = Harness::new(3, Some(std::time::Duration::from_millis(300)));
    h.mock.push_text("slow");
    let task = h.launch("Slow");
    h.wait(&task.id, TaskStatus::Running);
    assert!(h.scheduler.apply(&task.id, ApplyMode::Merge).is_err());
    assert!(h.scheduler.discard(&task.id).is_err());
    assert!(h.scheduler.forget(&task.id).is_err());
    h.wait(&task.id, TaskStatus::Done);
}
