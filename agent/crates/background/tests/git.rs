//! The git layer on temporary repositories.

mod common;

use std::sync::Arc;

use common::{head, read, repo, run};
use ferrumagent_background::git;

#[test]
fn base_of_finds_the_top_folder_branch_and_head() {
    let (_dir, root) = repo();
    std::fs::create_dir_all(root.join("sub")).expect("mkdir");
    let base = git::base_of(&root.join("sub")).expect("base");
    assert_eq!(base.root, root);
    assert_eq!(base.ref_name, "main");
    assert_eq!(base.sha, head(&root));

    run(&root, &["checkout", "-q", "--detach"]);
    assert_eq!(git::base_of(&root).expect("base").ref_name, "HEAD");

    let empty = tempfile::tempdir().expect("tempdir");
    assert!(git::base_of(empty.path()).is_err(), "not a repository");
    run(empty.path(), &["init", "-q"]);
    let err = git::base_of(empty.path()).expect_err("no commits");
    assert!(err.contains("Commit something first"), "{err}");
}

#[test]
fn worktree_commit_diff_and_cleanup() {
    let (dir, root) = repo();
    let base = head(&root);
    let wt_dir = dir.path().join("worktrees");
    let wt = git::add_worktree(&root, &wt_dir.join("t1"), "ferrum/agent/t-1", &base)
        .expect("add worktree");
    assert!(wt.join("a.txt").is_file());
    assert!(git::branch_exists(&root, "ferrum/agent/t-1"));

    // Changes in the worktree, the user's checkout untouched.
    std::fs::write(wt.join("a.txt"), "one\nTWO\nthree\n").expect("write");
    std::fs::write(wt.join("new.txt"), "hello\n").expect("write");
    assert!(git::dirty(&root).expect("dirty").is_empty());

    // The live diff includes the untracked file and leaves the index alone.
    let diff = git::diff(&wt, &base).expect("diff");
    let mut files: Vec<_> = diff.files.iter().map(|f| f.0.clone()).collect();
    files.sort();
    assert_eq!(files, ["a.txt", "new.txt"]);
    assert_eq!(diff.totals(), (2, 1));
    assert!(diff.patch.contains("+TWO"));
    let status = git::dirty(&wt).expect("dirty");
    assert!(status.iter().any(|l| l.starts_with("??")), "{status:?}");

    let sha = git::commit_all(&wt, "Agent work")
        .expect("commit")
        .expect("something to commit");
    assert_eq!(head(&wt), sha);
    assert_eq!(
        run(&root, &["rev-parse", "ferrum/agent/t-1"]).trim(),
        sha,
        "committed on the task branch"
    );
    assert_eq!(head(&root), base, "the checkout's branch did not move");
    assert_eq!(git::commit_all(&wt, "again").expect("commit"), None);

    let committed = git::branch_diff(&root, &base, "ferrum/agent/t-1").expect("branch diff");
    assert_eq!(committed.files.len(), 2);

    assert_eq!(git::leftovers(&root, &wt_dir), std::slice::from_ref(&wt));
    git::remove(&root, &wt).expect("remove");
    assert!(!wt.exists());
    assert!(git::leftovers(&root, &wt_dir).is_empty());
    git::remove(&root, &wt).expect("removing twice is fine");
    git::delete_branch(&root, "ferrum/agent/t-1").expect("delete branch");
    assert!(!git::branch_exists(&root, "ferrum/agent/t-1"));
    git::delete_branch(&root, "ferrum/agent/t-1").expect("deleting twice is fine");
    assert_eq!(read(&root.join("a.txt")), "one\ntwo\nthree\n");
}

#[test]
fn commit_without_an_identity_uses_the_agents() {
    let (dir, root) = repo();
    run(&root, &["config", "--unset", "user.email"]);
    run(&root, &["config", "--unset", "user.name"]);
    let wt = git::add_worktree(&root, &dir.path().join("wt"), "b", &head(&root)).expect("worktree");
    std::fs::write(wt.join("x.txt"), "x").expect("write");
    // Only works when the global config has no identity either; either way
    // the commit must succeed.
    git::commit_all(&wt, "x").expect("commit").expect("sha");
}

#[test]
fn deleted_worktree_folders_are_pruned() {
    let (dir, root) = repo();
    let wts = dir.path().join("wts");
    let wt = git::add_worktree(&root, &wts.join("wt"), "b", &head(&root)).expect("worktree");
    std::fs::remove_dir_all(&wt).expect("rm");
    git::prune(&root).expect("prune");
    assert!(git::leftovers(&root, &wts).is_empty());
    git::remove(&root, &wt).expect("a missing folder is fine");
}

#[test]
fn exclude_is_written_once() {
    let (_dir, root) = repo();
    std::fs::create_dir_all(root.join(".ferrum/worktrees/x")).expect("mkdir");
    std::fs::write(root.join(".ferrum/worktrees/x/f"), "f").expect("write");
    git::exclude(&root, "/.ferrum/worktrees/").expect("exclude");
    git::exclude(&root, "/.ferrum/worktrees/").expect("exclude");
    let text = read(&root.join(".git/info/exclude"));
    assert_eq!(text.matches("/.ferrum/worktrees/").count(), 1);
    assert!(git::dirty(&root).expect("dirty").is_empty());
}

#[test]
fn the_lock_is_shared_by_a_repos_worktrees() {
    let (dir, root) = repo();
    let wt = git::add_worktree(&root, &dir.path().join("wt"), "b", &head(&root)).expect("worktree");
    assert!(Arc::ptr_eq(&git::repo_lock(&root), &git::repo_lock(&wt)));
    let (_other_dir, other) = repo();
    assert!(!Arc::ptr_eq(
        &git::repo_lock(&root),
        &git::repo_lock(&other)
    ));
}

#[test]
fn parallel_worktrees_of_one_repo() {
    let (dir, root) = repo();
    let base = head(&root);
    let handles: Vec<_> = (0..6)
        .map(|i| {
            let root = root.clone();
            let base = base.clone();
            let path = dir.path().join("wts").join(format!("wt{i}"));
            std::thread::spawn(move || {
                let wt = git::add_worktree(&root, &path, &format!("b{i}"), &base)?;
                std::fs::write(wt.join(format!("f{i}")), "x").map_err(|e| e.to_string())?;
                git::commit_all(&wt, "work")
            })
        })
        .collect();
    for handle in handles {
        handle
            .join()
            .expect("thread")
            .expect("git")
            .expect("commit");
    }
    assert_eq!(git::leftovers(&root, &dir.path().join("wts")).len(), 6);
}
