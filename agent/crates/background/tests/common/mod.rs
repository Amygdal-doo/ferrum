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

use std::sync::Arc;
use std::time::{Duration, Instant};

use ferrumagent_background::model::{BackgroundTask, TaskStatus};
use ferrumagent_background::scheduler::{LaunchRequest, Scheduler, SchedulerConfig};
use ferrumagent_core::provider::mock::MockProvider;
use ferrumagent_core::session::SessionConfig;

/// A scheduler over a temporary repository, its state, worktrees and chat
/// home in temporary folders, every session answered by `mock`.
pub struct Harness {
    pub dir: tempfile::TempDir,
    pub root: PathBuf,
    pub mock: MockProvider,
    pub scheduler: Scheduler,
    pub config: SchedulerConfig,
}

impl Harness {
    pub fn new(max_parallel: usize, delay: Option<Duration>) -> Self {
        let (dir, root) = repo();
        let mut mock = MockProvider::new();
        mock.delay = delay;
        let home = dir.path().join("chat-home");
        let provider = mock.clone();
        let config = SchedulerConfig {
            state_dir: dir.path().join("state"),
            worktrees_dir: dir.path().join("worktrees"),
            max_parallel,
            session: Arc::new(move |worktree: &Path| {
                let mut config = SessionConfig::isolated(worktree, &home);
                config.provider_override = Some(Arc::new(provider.clone()));
                config
            }),
        };
        let scheduler = Scheduler::open(config.clone()).expect("scheduler");
        Self {
            dir,
            root,
            mock,
            scheduler,
            config,
        }
    }

    pub fn launch(&self, prompt: &str) -> BackgroundTask {
        self.scheduler
            .launch(LaunchRequest {
                repo: self.root.clone(),
                prompt: prompt.into(),
                ..LaunchRequest::default()
            })
            .expect("launch")
    }

    pub fn task(&self, id: &str) -> BackgroundTask {
        self.scheduler.task(id).expect("task")
    }

    /// Polls until the task is in `status`; panics after 30 s.
    pub fn wait(&self, id: &str, status: TaskStatus) -> BackgroundTask {
        self.wait_for(&format!("{status:?}"), || {
            let task = self.task(id);
            (task.status == status).then_some(task)
        })
    }

    pub fn wait_for<T>(&self, what: &str, mut f: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(hit) = f() {
                return hit;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}: {:#?}",
                self.scheduler.tasks()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Writes `.ferrum/agents.toml` (kept out of `git status`, as a user
    /// would ignore or commit it).
    pub fn write_config(&self, toml: &str) {
        std::fs::create_dir_all(self.root.join(".ferrum")).expect("mkdir");
        std::fs::write(self.root.join(".ferrum/agents.toml"), toml).expect("write");
        let exclude = self.root.join(".git/info/exclude");
        let mut text = std::fs::read_to_string(&exclude).unwrap_or_default();
        text.push_str("\n/.ferrum/agents.toml\n");
        std::fs::write(exclude, text).expect("exclude");
    }
}
