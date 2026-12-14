//! Test helpers: temporary repositories driven by the `git` command.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;

/// Runs git in `dir` with a fixed identity; panics on failure.
pub fn run(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(["-c", "user.name=T", "-c", "user.email=t@e.x"])
        .args([
            "-c",
            "init.defaultBranch=main",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// A repository on `main` with `a.txt` committed, its identity configured
/// locally (as a user's would be). Returns the temp dir and the repo root.
pub fn repo() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("repo");
    std::fs::create_dir_all(&root).expect("mkdir");
    let root = root.canonicalize().expect("canonical");
    run(&root, &["init", "-q", "-b", "main"]);
    run(&root, &["config", "user.name", "T"]);
    run(&root, &["config", "user.email", "t@e.x"]);
    run(&root, &["config", "commit.gpgsign", "false"]);
    std::fs::write(root.join("a.txt"), "one\ntwo\nthree\n").expect("write");
    run(&root, &["add", "-A"]);
    run(&root, &["commit", "-q", "-m", "init"]);
    (dir, root)
}

pub fn head(dir: &Path) -> String {
    run(dir, &["rev-parse", "HEAD"]).trim().to_string()
}

pub fn read(path: &Path) -> String {
    std::fs::read_to_string(path).expect("read")
}
