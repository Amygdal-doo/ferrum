//! Pull requests end to end without network: a local bare repository plays
//! GitHub's git side (`refs/pull/<n>/head`), reached through an `insteadOf`
//! rewrite of `https://github.com/acme/widgets.git`; a fake transport plays
//! the REST API. Tokens are fake and kept in session memory.

use async_trait::async_trait;
use ferrumagent_core::models::ModelStore;
use ferrumagent_core::provider::mock::MockProvider;
use ferrumagent_core::secrets::MemoryStore;
use ferrumagent_core::settings::AgentSettings;
use ferrumgit_application::forge::{
    ForgeResult, HttpRequest, HttpResponse, NewPullRequest, PrDetail, PrFilter, ReviewEvent,
    Transport,
};
use ferrumgit_application::{AppServices, CancellationToken, GhOutput, ReviewProgress};
use ferrumgit_credentials::{CredentialStore, SessionStore};
use ferrumgit_domain::{DraftComment, PendingReview, Severity};
use ferrumgit_domain::{RepoEntry, TokenSource};
use ferrumgit_git::Git;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

const API: &str = "https://api.github.com";

/// Answers the few endpoints these tests use; records every request.
#[derive(Default)]
struct FakeGitHub {
    sent: Mutex<Vec<HttpRequest>>,
}

fn pull(n: u64, head: &str, head_repo: &str, sha: &str) -> serde_json::Value {
    serde_json::json!({
        "number": n, "title": format!("PR {n}"), "state": "open", "draft": false,
        "user": {"login": "someone"}, "updated_at": format!("2026-11-0{n}T00:00:00Z"),
        "html_url": format!("https://github.com/acme/widgets/pull/{n}"),
        "requested_reviewers": [], "labels": [],
        "head": {"ref": head, "sha": sha, "repo": {"full_name": head_repo}},
        "base": {"ref": "main", "sha": "0", "repo": {"full_name": "acme/widgets"}}
    })
}

#[async_trait]
impl Transport for FakeGitHub {
    async fn send(&self, request: HttpRequest) -> ForgeResult<HttpResponse> {
        self.sent.lock().expect("lock").push(request.clone());
        let path = request
            .url
            .strip_prefix(API)
            .unwrap_or(&request.url)
            .to_owned();
        let (status, body) = match (request.method.as_str(), path.as_str()) {
            ("GET", "/user") => (200, serde_json::json!({"login": "me"})),
            ("GET", p) if p.starts_with("/repos/acme/widgets/pulls?") => (
                200,
                serde_json::json!([
                    pull(7, "feature", "acme/widgets", "7"),
                    pull(8, "patch-1", "fork/widgets", "8")
                ]),
            ),
            ("GET", p) if p.contains("/reviews") => (200, serde_json::json!([])),
            ("GET", p) if p.contains("/check-runs") => (200, serde_json::json!({"check_runs": []})),
            ("GET", p) if p.ends_with("/status") => (200, serde_json::json!({"statuses": []})),
            ("POST", "/repos/acme/widgets/pulls/7/reviews") => (200, serde_json::json!({"id": 1})),
            ("POST", "/repos/acme/widgets/pulls") => {
                let sent: serde_json::Value =
                    serde_json::from_str(request.body.as_deref().unwrap_or("{}")).expect("json");
                let head = sent["head"].as_str().unwrap_or_default().to_owned();
                (201, pull(9, &head, "acme/widgets", "9"))
            }
            other => panic!("unexpected request {other:?}"),
        };
        Ok(HttpResponse {
            status,
            headers: vec![("x-ratelimit-remaining".into(), "4999".into())],
            body: body.to_string(),
        })
    }
}

struct Env {
    _tmp: tempfile::TempDir,
    cfg: PathBuf,
    remote: PathBuf,
    work: PathBuf,
}

fn git(env: &Env, dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", &env.cfg)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn commit(env: &Env, file: &str, text: &str, msg: &str) {
    std::fs::write(env.work.join(file), text).expect("write");
    git(env, &env.work, &["add", file]);
    git(env, &env.work, &["commit", "-q", "-m", msg]);
}

/// main: base → later; feature (PR 7): base → f1 → f2; PR 8 (fork): base → fork-only.
fn setup() -> Env {
    let tmp = tempfile::tempdir().expect("tmp");
    let root = tmp.path().to_path_buf();
    let remote = root.join("remote.git");
    let work = root.join("work");
    let cfg = root.join("gitconfig");
    std::fs::write(
        &cfg,
        format!(
            "[user]\n\tname = Tester\n\temail = t@example.com\n[commit]\n\tgpgsign = false\n[init]\n\tdefaultBranch = main\n[url \"{}\"]\n\tinsteadOf = https://github.com/acme/widgets.git\n",
            remote.display()
        ),
    )
    .expect("cfg");
    std::fs::create_dir_all(&work).expect("work");
    let env = Env {
        _tmp: tmp,
        cfg,
        remote,
        work,
    };
    git(&env, &root, &["init", "-q", "--bare", "remote.git"]);
    git(&env, &env.work, &["init", "-q"]);
    git(
        &env,
        &env.work,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/acme/widgets.git",
        ],
    );
    commit(&env, "base.txt", "base\n", "base");
    git(&env, &env.work, &["push", "-q", "origin", "main"]);
    git(&env, &env.work, &["switch", "-q", "-c", "feature"]);
    commit(&env, "feature.txt", "one\n", "f1");
    commit(&env, "feature.txt", "one\ntwo\n", "f2");
    git(
        &env,
        &env.work,
        &[
            "push",
            "-q",
            "origin",
            "feature",
            "feature:refs/pull/7/head",
        ],
    );
    git(&env, &env.work, &["switch", "-q", "--detach", "main"]);
    commit(&env, "fork.txt", "from a fork\n", "fork-only");
    git(
        &env,
        &env.work,
        &["push", "-q", "origin", "HEAD:refs/pull/8/head"],
    );
    git(&env, &env.work, &["switch", "-q", "main"]);
    commit(&env, "later.txt", "later\n", "later on main");
    git(&env, &env.work, &["push", "-q", "origin", "main"]);
    // Forget the local feature branch so checkout has to create it.
    git(&env, &env.work, &["branch", "-q", "-D", "feature"]);
    env
}

type GhToken = Arc<Mutex<Option<String>>>;

/// A model store whose models answer with `mock` (no network, no keychain).
fn model_store(env: &Env, mock: &MockProvider) -> ModelStore {
    ModelStore::new(
        env.cfg.with_file_name("agent-home"),
        Arc::new(MemoryStore::default()),
        Arc::new(Mutex::new(AgentSettings::default())),
        Some(Arc::new(mock.clone())),
        Vec::new(),
    )
}

fn services(env: &Env) -> (AppServices, Arc<FakeGitHub>, Arc<SessionStore>, GhToken) {
    let git = Git::new()
        .with_env("GIT_CONFIG_GLOBAL", env.cfg.as_os_str())
        .with_env("GIT_CONFIG_NOSYSTEM", "1")
        .with_askpass("/usr/bin/false");
    let fake = Arc::new(FakeGitHub::default());
    let tokens = Arc::new(SessionStore::default());
    let gh: GhToken = Arc::default();
    let gh_lookup = gh.clone();
    let svc = AppServices::start_with(
        &env.cfg.with_file_name("data"),
        git,
        Arc::new(SessionStore::default()),
    )
    .expect("services")
    .with_token_store(tokens.clone())
    .with_forge_transport(
        fake.clone(),
        // A fake `gh`: `auth token` prints the token while one is set.
        Arc::new(move |args: &[String]| {
            let token = gh_lookup.lock().expect("lock").clone();
            Some(GhOutput {
                success: token.is_some() && args[1] == "token",
                stdout: token.unwrap_or_default(),
                stderr: String::new(),
            })
        }),
    );
    (svc, fake, tokens, gh)
}

fn block_on<F: std::future::Future<Output = ()> + Send + 'static>(svc: &AppServices, f: F) {
    let handle = svc.spawn(f);
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("rt");
    if let Err(e) = rt.block_on(handle) {
        std::panic::resume_unwind(e.into_panic());
    }
}

#[test]
fn lists_diffs_and_checks_out_pull_requests() {
    let env = setup();
    let (svc, fake, tokens, _) = services(&env);
    let s = svc.clone();
    let work = env.work.display().to_string();
    let remote = env.remote.clone();
    block_on(&svc, async move {
        let entry: RepoEntry = s.add_repo(&work).await.expect("add");

        // Detected from the configured URL (git shows the rewritten local path).
        let info = s.forge_info(&entry).await.expect("info");
        assert_eq!(info.repo.path(), "acme/widgets");
        assert!(!info.has_token);
        assert_eq!(info.help.scopes, "repo");
        let err = s
            .pull_requests(&entry, PrFilter::All)
            .await
            .expect_err("no token");
        assert!(
            err.to_string().contains("No access token for github.com"),
            "{err}"
        );

        s.set_forge_token("github.com", "  fake-token-1 \n")
            .await
            .expect("token");
        assert_eq!(
            tokens.get("github.com").expect("get").as_deref(),
            Some("fake-token-1")
        );
        assert!(s.forge_info(&entry).await.expect("info").has_token);

        let list = s.pull_requests(&entry, PrFilter::All).await.expect("list");
        assert_eq!(list.viewer, "me");
        let (pr7, pr8) = (list.prs[1].clone(), list.prs[0].clone());
        assert_eq!((pr7.number, pr8.number), (7, 8));
        assert!(fake.sent.lock().expect("lock").iter().all(|r| {
            r.headers
                .iter()
                .any(|(k, v)| k == "authorization" && v == "Bearer fake-token-1")
        }));

        // Diff against the merge base: main's later commit is not part of it.
        let changes = s
            .pull_request_changes(&entry, None, &pr7, None)
            .await
            .expect("changes");
        let files: Vec<&str> = changes.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(files, ["feature.txt"]);
        assert_eq!(changes.files[0].additions, 2);

        // Fetched PR refs stay out of the commit graph.
        s.pull_request_changes(&entry, None, &pr8, None)
            .await
            .expect("fork changes");
        let data = s.load(&entry.path, 100).await.expect("load");
        assert!(
            !data
                .snapshot
                .commits
                .iter()
                .any(|c| c.summary == "fork-only")
        );

        // Same-project PR: tracking branch with the head's name.
        let msg = s
            .checkout_pull_request(&entry, None, &pr7, None)
            .await
            .expect("checkout 7");
        assert_eq!(msg, "Checked out feature");
        let status = s.load(&entry.path, 10).await.expect("load").snapshot.status;
        assert_eq!(status.branch.head.as_deref(), Some("feature"));
        assert_eq!(status.branch.upstream.as_deref(), Some("origin/feature"));

        // Fork PR: a prefixed local branch at the PR head; again is a no-op switch.
        let msg = s
            .checkout_pull_request(&entry, None, &pr8, None)
            .await
            .expect("checkout 8");
        assert_eq!(msg, "Checked out pr-8-patch-1");
        s.checkout_pull_request(&entry, None, &pr8, None)
            .await
            .expect("checkout 8 again");
        let head = s.load(&entry.path, 10).await.expect("load").snapshot;
        assert_eq!(head.status.branch.head.as_deref(), Some("pr-8-patch-1"));
        let tip = head
            .commits
            .iter()
            .find(|c| c.summary == "fork-only")
            .expect("fork commit");
        assert_eq!(head.status.branch.oid.as_ref(), Some(&tip.oid));

        // Create from a new local branch: it is pushed first, then proposed.
        s.run_op(
            &entry,
            None,
            &ferrumgit_domain::RepoOp::CreateBranch {
                name: "new-thing".into(),
                start: Some("main".into()),
                checkout: true,
            },
            None,
        )
        .await
        .expect("branch");
        let created = s
            .create_pull_request(
                &entry,
                None,
                NewPullRequest {
                    title: "New thing".into(),
                    base: "main".into(),
                    ..NewPullRequest::default()
                },
                None,
            )
            .await
            .expect("create");
        assert_eq!(
            (created.number, created.head_branch.as_str()),
            (9, "new-thing")
        );
        let pushed = Command::new("git")
            .args(["rev-parse", "--verify", "-q", "refs/heads/new-thing"])
            .current_dir(&remote)
            .output()
            .expect("git");
        assert!(pushed.status.success(), "branch pushed before creating");

        // Validation happens before any push or request.
        let err = s
            .create_pull_request(
                &entry,
                None,
                NewPullRequest {
                    title: "x".into(),
                    base: "new-thing".into(),
                    ..NewPullRequest::default()
                },
                None,
            )
            .await
            .expect_err("same branch");
        assert!(err.to_string().contains("base branch"), "{err}");

        s.clear_forge_token("github.com").await.expect("clear");
        assert_eq!(tokens.get("github.com").expect("get"), None);
        assert!(!s.forge_info(&entry).await.expect("info").has_token);
    });
}

#[test]
fn github_cli_token_source() {
    let env = setup();
    let (svc, fake, _tokens, gh) = services(&env);
    let s = svc.clone();
    let work = env.work.display().to_string();
    block_on(&svc, async move {
        let entry = s.add_repo(&work).await.expect("add");
        let err = s.use_gh_cli("github.com").await.expect_err("gh logged out");
        assert!(
            err.to_string()
                .contains("gh auth login --hostname github.com"),
            "{err}"
        );

        *gh.lock().expect("lock") = Some("fake-gh-token".into());
        s.use_gh_cli("github.com").await.expect("gh");
        let info = s.forge_info(&entry).await.expect("info");
        assert_eq!(info.token_source, TokenSource::GhCli);
        assert!(info.has_token);
        s.pull_requests(&entry, PrFilter::Mine).await.expect("list");
        let sent = fake.sent.lock().expect("lock").clone();
        assert!(sent.iter().all(|r| {
            r.headers
                .iter()
                .any(|(k, v)| k == "authorization" && v == "Bearer fake-gh-token")
        }));
        // Mine: nothing authored by "me".
        let mine = s.pull_requests(&entry, PrFilter::Mine).await.expect("mine");
        assert!(mine.prs.is_empty());

        // Settings: a bad API URL is rejected; a custom one is used.
        let bad = s
            .set_repo_forge(
                entry.clone(),
                ferrumgit_domain::RepoForge {
                    api_url: "ftp://x".into(),
                    ..Default::default()
                },
            )
            .await;
        assert!(matches!(
            bad,
            Err(ferrumgit_application::AppError::Invalid(_))
        ));
        let entry = s
            .set_repo_forge(
                entry,
                ferrumgit_domain::RepoForge {
                    api_url: "https://ghe.example.com/api/v3/".into(),
                    ..Default::default()
                },
            )
            .await
            .expect("forge settings");
        assert_eq!(
            s.forge_repo(&entry).await.expect("repo").api_url,
            "https://ghe.example.com/api/v3"
        );
    });
}

/// The whole review flow: the AI reviews PR 7's real diff (a scripted model
/// answers), its findings land as hints in a pending review that survives
/// a restart, the user adds a comment and accepts one hint, and Submit
/// posts the summary, the accepted comments and the verdict as one review.
#[test]
fn ai_hints_become_a_pending_review_submitted_in_one_go() {
    let env = setup();
    let (svc, fake, _tokens, _) = services(&env);
    let mock = MockProvider::new();
    mock.push_text(
        "```json\n{\"summary\": \"Adds feature.txt with two lines.\", \"findings\": [\
         {\"path\": \"feature.txt\", \"line\": 2, \"severity\": \"major\", \"title\": \"Second line\", \
          \"body\": \"Should be capitalised.\", \"suggestion\": \"Two\"},\
         {\"path\": \"feature.txt\", \"line\": 1, \"severity\": \"nit\", \"title\": \"First line\", \"body\": \"Meh.\"},\
         {\"path\": \"missing.txt\", \"line\": 1, \"severity\": \"major\", \"title\": \"Gone\", \"body\": \"x\"},\
         {\"title\": \"no place\"}]}\n```",
    );
    let svc = svc.with_model_store(model_store(&env, &mock));
    let s = svc.clone();
    let work = env.work.display().to_string();
    let progress: Arc<Mutex<Vec<ReviewProgress>>> = Arc::default();
    let seen = progress.clone();
    let (entry, pending) = {
        let (tx, rx) = std::sync::mpsc::channel();
        block_on(&svc, async move {
            let entry: RepoEntry = s.add_repo(&work).await.expect("add");
            s.set_forge_token("github.com", "fake-token-1")
                .await
                .expect("token");
            let list = s.pull_requests(&entry, PrFilter::All).await.expect("list");
            let pr7 = list.prs.iter().find(|p| p.number == 7).expect("7").clone();
            let changes = s
                .pull_request_changes(&entry, None, &pr7, None)
                .await
                .expect("changes");
            let detail = PrDetail {
                pr: pr7,
                body: "Adds the feature file.".into(),
                ..PrDetail::default()
            };
            let review = s
                .ai_review_pull_request(
                    &entry,
                    &detail,
                    &changes,
                    None,
                    CancellationToken::new(),
                    Arc::new(move |p| seen.lock().expect("lock").push(p)),
                )
                .await
                .expect("ai review");
            assert_eq!(review.summary, "Adds feature.txt with two lines.");
            assert_eq!((review.dropped, review.unreadable), (1, 1));
            assert_eq!(review.parts, 1);
            let lines: Vec<Option<u64>> = review.comments.iter().map(|c| c.new_line).collect();
            assert_eq!(lines, [Some(2), Some(1)], "most severe first");
            assert!(review.comments.iter().all(|c| !c.accepted));
            assert!(review.comments[0].body.contains("```suggestion\nTwo\n```"));

            // Hints go into the pending review with the summary; the user
            // writes a comment of their own. Kept on disk.
            let mut pending = PendingReview {
                body: review.summary.clone(),
                head_sha: detail.pr.head_sha.clone(),
                ..PendingReview::default()
            };
            let mut ids = Vec::new();
            for c in review.comments {
                ids.push(pending.add(c));
            }
            pending.add(DraftComment {
                path: "feature.txt".into(),
                new_line: Some(1),
                body: "Why a new file?".into(),
                accepted: true,
                ..DraftComment::default()
            });
            pending.accept(&ids[0]);
            s.save_pending_review(entry.id, 7, &pending)
                .await
                .expect("save");
            tx.send((entry, pending)).expect("send");
        });
        rx.recv().expect("result")
    };
    let sent = mock.requests();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].max_tokens, 8_192,
        "reviews get a larger answer budget"
    );
    assert!(sent[0].system.contains("careful, senior code reviewer"));
    let prompt = format!("{:?}", sent[0].messages);
    assert!(
        prompt.contains("feature.txt") && prompt.contains("+two"),
        "{prompt}"
    );
    assert_eq!(
        progress.lock().expect("lock").clone(),
        [
            ReviewProgress { done: 0, total: 1 },
            ReviewProgress { done: 1, total: 1 }
        ]
    );

    // A restart (new services on the same data) finds the pending review.
    let (again, _, _, _) = services(&env);
    let s = again.clone();
    let expected = pending.clone();
    let id = entry.id;
    block_on(&again, async move {
        let loaded = s.pending_review(id, 7).await.expect("load");
        assert_eq!(loaded, expected);
        assert_eq!(loaded.unaccepted(), 1);
        assert_eq!(
            loaded.comments[0].ai.as_ref().and_then(|a| a.severity),
            Some(Severity::Major)
        );
    });

    // Submit: one request with the accepted comments only.
    let s = svc.clone();
    let submitted = pending.clone();
    block_on(&svc, async move {
        let list = s.pull_requests(&entry, PrFilter::All).await.expect("list");
        let pr7 = list.prs.iter().find(|p| p.number == 7).expect("7").clone();
        let detail = PrDetail {
            pr: pr7,
            ..PrDetail::default()
        };
        let posted = s
            .submit_pending_review(&entry, &detail, ReviewEvent::RequestChanges, &submitted)
            .await
            .expect("submit");
        assert_eq!(posted, 2);
        assert!(
            s.pending_review(entry.id, 7)
                .await
                .expect("load")
                .is_empty()
        );
    });
    let review = fake
        .sent
        .lock()
        .expect("lock")
        .iter()
        .find(|r| r.url.ends_with("/pulls/7/reviews"))
        .cloned()
        .expect("review sent");
    let body: serde_json::Value =
        serde_json::from_str(review.body.as_deref().expect("body")).expect("json");
    assert_eq!(body["event"], "REQUEST_CHANGES");
    assert_eq!(body["body"], "Adds feature.txt with two lines.");
    let comments = body["comments"].as_array().expect("comments");
    assert_eq!(comments.len(), 2, "the unaccepted nit stays out");
    assert_eq!(comments[0]["line"], 2);
    assert!(
        comments[0]["body"]
            .as_str()
            .is_some_and(|b| b.contains("```suggestion"))
    );
    assert_eq!(comments[1]["body"], "Why a new file?");
}

/// A model that answers with prose instead of JSON fails the review with a
/// clear message; a cancelled review sends nothing.
#[test]
fn malformed_answers_and_cancelling() {
    let env = setup();
    let (svc, _fake, _tokens, _) = services(&env);
    let mock = MockProvider::new();
    mock.push_text("I looked at it and it seems fine to me!");
    let svc = svc.with_model_store(model_store(&env, &mock));
    let s = svc.clone();
    let work = env.work.display().to_string();
    let file = ferrumgit_domain::FileDiff {
        path: "a.rs".into(),
        hunks: vec![ferrumgit_domain::Hunk {
            header: "@@ -0,0 +1,1 @@".into(),
            new_start: 1,
            new_lines: 1,
            lines: vec![ferrumgit_domain::DiffLine {
                kind: ferrumgit_domain::LineKind::Added,
                content: "fn main() {}".into(),
                old_no: None,
                new_no: Some(1),
            }],
            ..Default::default()
        }],
        ..Default::default()
    };
    block_on(&svc, async move {
        let entry: RepoEntry = s.add_repo(&work).await.expect("add");
        let changes = ferrumgit_application::PrChanges {
            files: vec![file],
            ..Default::default()
        };
        let detail = PrDetail::default();
        let none: ferrumgit_application::ProgressFn = Arc::new(|_| {});
        let err = s
            .ai_review_pull_request(
                &entry,
                &detail,
                &changes,
                None,
                CancellationToken::new(),
                none.clone(),
            )
            .await
            .expect_err("prose");
        assert!(err.to_string().contains("not the JSON asked for"), "{err}");

        let cancel = CancellationToken::new();
        cancel.cancel();
        let err = s
            .ai_review_pull_request(&entry, &detail, &changes, None, cancel, none.clone())
            .await
            .expect_err("cancelled");
        assert!(err.to_string().contains("cancelled"), "{err}");

        // Nothing to review.
        let err = s
            .ai_review_pull_request(
                &entry,
                &detail,
                &Default::default(),
                None,
                CancellationToken::new(),
                none,
            )
            .await
            .expect_err("empty");
        assert!(err.to_string().contains("no text changes"), "{err}");
    });
    assert_eq!(
        mock.requests().len(),
        1,
        "the cancelled review sent nothing"
    );
}
