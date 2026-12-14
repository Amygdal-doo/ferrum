//! AI review by an external ACP agent, against a scripted fake agent (this
//! test binary re-run with `FERRUM_FAKE_ACP_REVIEW=1`): it is started in a
//! temporary worktree of the PR head, switched to a read-only mode, may
//! read the code there but not write, answers the review prompt with JSON
//! that becomes hints, and the worktree is removed afterwards.

use ferrumagent_core::acp::AcpAgentConfig;
use ferrumagent_core::models::ModelStore;
use ferrumagent_core::secrets::MemoryStore;
use ferrumagent_core::settings::AgentSettings;
use ferrumgit_application::forge::{PrDetail, PullRequest};
use ferrumgit_application::{AppServices, CancellationToken, PrChanges};
use ferrumgit_credentials::SessionStore;
use ferrumgit_domain::{DiffLine, FileDiff, Hunk, LineKind};
use ferrumgit_git::Git;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

const FAKE: &str = "FERRUM_FAKE_ACP_REVIEW";

fn send(message: &Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{message}");
    let _ = out.flush();
}

/// The fake agent: line-delimited JSON-RPC on stdin / stdout.
#[test]
fn fake_acp_reviewer() {
    if std::env::var(FAKE).is_err() {
        return;
    }
    // libtest printed "test name ... " without a newline.
    println!();
    let mut lines = std::io::stdin().lock().lines();
    let mut read = move || -> Option<Value> {
        loop {
            let line = lines.next()?.ok()?;
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                return Some(v);
            }
        }
    };
    let mut cwd = String::new();
    let mut mode = String::from("default");
    while let Some(message) = read() {
        let id = message["id"].clone();
        let params = &message["params"];
        match message["method"].as_str().unwrap_or_default() {
            "initialize" => send(&json!({"jsonrpc": "2.0", "id": id, "result": {
                "protocolVersion": 1, "agentCapabilities": {"loadSession": false},
                "agentInfo": {"name": "fake-reviewer", "version": "0"}, "authMethods": []}})),
            "session/new" => {
                cwd = params["cwd"].as_str().unwrap_or_default().to_owned();
                send(
                    &json!({"jsonrpc": "2.0", "id": id, "result": {"sessionId": "r1",
                    "modes": {"currentModeId": "default", "availableModes": [
                        {"id": "default", "name": "Default"}, {"id": "plan", "name": "Plan"}]}}}),
                );
            }
            "session/set_mode" => {
                mode = params["modeId"].as_str().unwrap_or_default().to_owned();
                send(&json!({"jsonrpc": "2.0", "id": id, "result": {}}));
            }
            "session/prompt" => {
                let prompt = params["prompt"][0]["text"].as_str().unwrap_or_default();
                // The code is there to read (the PR head, not the main checkout).
                let code = std::fs::read_to_string(Path::new(&cwd).join("feature.txt"))
                    .unwrap_or_else(|_| "missing".into());
                // Writing must be refused.
                send(
                    &json!({"jsonrpc": "2.0", "id": 900, "method": "fs/write_text_file",
                    "params": {"sessionId": "r1", "path": format!("{cwd}/feature.txt"), "content": "x"}}),
                );
                let refused = loop {
                    let Some(m) = read() else { return };
                    if m["id"] == 900 {
                        break m.get("error").is_some();
                    }
                };
                let finding = json!({"summary": format!("Reviewed in {mode} mode."),
                    "findings": [{"path": "feature.txt", "line": 1, "severity": "minor",
                        "title": format!("read: {}; write refused: {refused}; instructions: {}",
                            code.trim(), prompt.contains("careful, senior code reviewer")),
                        "body": "Consider a better greeting."}]});
                for piece in [
                    "Here is my review:\n```json\n",
                    &finding.to_string(),
                    "\n```",
                ] {
                    send(
                        &json!({"jsonrpc": "2.0", "method": "session/update", "params": {
                        "sessionId": "r1", "update": {"sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": piece}}}}),
                    );
                }
                send(&json!({"jsonrpc": "2.0", "id": id, "result": {"stopReason": "end_turn"}}));
            }
            _ => {
                if !id.is_null() {
                    send(&json!({"jsonrpc": "2.0", "id": id, "result": {}}));
                }
            }
        }
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

#[test]
fn an_acp_agent_reviews_in_a_worktree_of_the_pr_head() {
    if std::env::var(FAKE).is_ok() {
        return;
    }
    let tmp = tempfile::tempdir().expect("tmp");
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo).expect("mkdir");
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("base.txt"), "base\n").expect("write");
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "base"]);
    git(&repo, &["switch", "-q", "-c", "feature"]);
    std::fs::write(repo.join("feature.txt"), "hello from the PR\n").expect("write");
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "feature"]);
    let head = git(&repo, &["rev-parse", "HEAD"]);
    git(&repo, &["update-ref", "refs/ferrumgit/pr/7/head", &head]);
    git(&repo, &["switch", "-q", "main"]);
    assert!(!repo.join("feature.txt").exists());

    let exe = std::env::current_exe().expect("exe");
    let agent = AcpAgentConfig {
        id: "fake".into(),
        name: "Fake reviewer".into(),
        command: exe.to_string_lossy().into_owned(),
        args: vec![
            "fake_acp_reviewer".into(),
            "--exact".into(),
            "--nocapture".into(),
            "--test-threads=1".into(),
        ],
        env: BTreeMap::from([(FAKE.to_owned(), "1".to_owned())]),
    };
    let store = ModelStore::new(
        tmp.path().join("agent-home"),
        Arc::new(MemoryStore::default()),
        Arc::new(Mutex::new(AgentSettings::default())),
        None,
        vec![agent],
    );
    let svc = AppServices::start_with(
        &tmp.path().join("data"),
        Git::new(),
        Arc::new(SessionStore::default()),
    )
    .expect("services")
    .with_model_store(store);

    let file = FileDiff {
        path: "feature.txt".into(),
        hunks: vec![Hunk {
            header: "@@ -0,0 +1 @@".into(),
            new_start: 1,
            new_lines: 1,
            lines: vec![DiffLine {
                kind: LineKind::Added,
                content: "hello from the PR".into(),
                old_no: None,
                new_no: Some(1),
            }],
            ..Hunk::default()
        }],
        ..FileDiff::default()
    };
    let s = svc.clone();
    let path = repo.display().to_string();
    let handle = svc.spawn(async move {
        let reviewers = s.ai_reviewers().await.expect("reviewers");
        assert!(
            reviewers.iter().any(|r| r.key == "acp:fake"),
            "{reviewers:?}"
        );
        let entry = s.add_repo(&path).await.expect("add");
        let detail = PrDetail {
            pr: PullRequest {
                number: 7,
                head_sha: head,
                ..PullRequest::default()
            },
            ..PrDetail::default()
        };
        let changes = PrChanges {
            files: vec![file],
            ..PrChanges::default()
        };
        let review = s
            .ai_review_pull_request(
                &entry,
                &detail,
                &changes,
                Some("acp:fake".into()),
                CancellationToken::new(),
                Arc::new(|_| {}),
            )
            .await;
        (entry, review)
    });
    let (entry, review) = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("rt")
        .block_on(handle)
        .expect("task");
    let review = review.expect("review");
    assert_eq!(review.reviewer, "acp:fake");
    assert_eq!(review.summary, "Reviewed in plan mode.");
    assert_eq!(review.comments.len(), 1);
    let hint = review.comments[0].ai.as_ref().expect("ai");
    assert_eq!(
        hint.title,
        "read: hello from the PR; write refused: true; instructions: true"
    );
    assert_eq!(review.comments[0].new_line, Some(1));
    // The temporary worktree is gone; the main checkout is untouched.
    let tree = std::env::temp_dir().join(format!("ferrumgit-review-{}-7", entry.id));
    assert!(!tree.exists());
    assert_eq!(git(&repo, &["worktree", "list"]).lines().count(), 1);
    assert_eq!(git(&repo, &["status", "--porcelain"]), "");
}
