//! Several GitHub accounts on one host: a fake `gh` is logged in with
//! `home` (active) and `work`; a fake GitHub lets only some tokens see
//! `acme/widgets`. No network, no real `gh`, tokens in session memory.

use async_trait::async_trait;
use ferrumgit_application::forge::{ForgeResult, HttpRequest, HttpResponse, PrFilter, Transport};
use ferrumgit_application::{AppError, AppServices, GhOutput};
use ferrumgit_credentials::{CredentialStore, SessionStore};
use ferrumgit_domain::{RepoEntry, RepoForge};
use ferrumgit_git::Git;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};

const API: &str = "https://api.github.com";

/// GitHub where only the tokens in `readers` can see acme/widgets.
#[derive(Default)]
struct FakeGitHub {
    readers: Mutex<Vec<String>>,
    sent: Mutex<Vec<(String, String)>>,
}

impl FakeGitHub {
    fn allow(&self, tokens: &[&str]) {
        *self.readers.lock().expect("lock") = tokens.iter().map(|t| (*t).to_owned()).collect();
    }

    /// `(token, path)` of every request since the last call.
    fn take(&self) -> Vec<(String, String)> {
        std::mem::take(&mut *self.sent.lock().expect("lock"))
    }
}

#[async_trait]
impl Transport for FakeGitHub {
    async fn send(&self, request: HttpRequest) -> ForgeResult<HttpResponse> {
        let token = request
            .headers
            .iter()
            .find(|(k, _)| k == "authorization")
            .map(|(_, v)| v.trim_start_matches("Bearer ").to_owned())
            .unwrap_or_default();
        let path = request
            .url
            .strip_prefix(API)
            .unwrap_or(&request.url)
            .to_owned();
        self.sent
            .lock()
            .expect("lock")
            .push((token.clone(), path.clone()));
        let visible = self.readers.lock().expect("lock").contains(&token);
        let (status, body) = match path.as_str() {
            "/user" => (200, serde_json::json!({"login": token})),
            p if p.starts_with("/repos/acme/widgets") && !visible => {
                (404, serde_json::json!({"message": "Not Found"}))
            }
            "/repos/acme/widgets" => (200, serde_json::json!({"full_name": "acme/widgets"})),
            p if p.starts_with("/repos/acme/widgets/pulls?") => (200, serde_json::json!([])),
            "/repos/acme/widgets/pulls/999" => (404, serde_json::json!({"message": "Not Found"})),
            other => panic!("unexpected request {other}"),
        };
        Ok(HttpResponse {
            status,
            headers: vec![("x-ratelimit-remaining".into(), "4999".into())],
            body: body.to_string(),
        })
    }
}

/// A modern `gh` (`--json`) logged in as `home` (active) and `work`.
fn fake_gh(calls: Arc<Mutex<Vec<String>>>) -> ferrumgit_application::GhRunner {
    Arc::new(move |args: &[String]| {
        calls.lock().expect("lock").push(args.join(" "));
        let out = |stdout: String| GhOutput {
            success: true,
            stdout,
            stderr: String::new(),
        };
        match (args[1].as_str(), args.get(5).map(String::as_str)) {
            ("token", None | Some("home")) => Some(out("tok-home\n".into())),
            ("token", Some("work")) => Some(out("tok-work\n".into())),
            ("status", _) if args.contains(&"--json".to_owned()) => {
                Some(out(r#"{"hosts":{"github.com":[
                    {"state":"success","active":true,"login":"home"},
                    {"state":"success","active":false,"login":"work"}]}}"#
                    .into()))
            }
            _ => Some(GhOutput::default()),
        }
    })
}

struct Fixture {
    _tmp: tempfile::TempDir,
    svc: AppServices,
    github: Arc<FakeGitHub>,
    tokens: Arc<SessionStore>,
    gh_calls: Arc<Mutex<Vec<String>>>,
    work: PathBuf,
}

/// A repository whose origin is github.com/acme/widgets.
fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().expect("tmp");
    let work = tmp.path().join("work");
    let cfg = tmp.path().join("gitconfig");
    std::fs::write(&cfg, "[init]\n\tdefaultBranch = main\n").expect("cfg");
    std::fs::create_dir_all(&work).expect("work");
    for args in [
        &["init", "-q"][..],
        &["remote", "add", "origin", "git@github.com:acme/widgets.git"],
    ] {
        let ok = Command::new("git")
            .args(args)
            .current_dir(&work)
            .env("GIT_CONFIG_GLOBAL", &cfg)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .expect("git");
        assert!(ok.success());
    }
    let git = Git::new()
        .with_env("GIT_CONFIG_GLOBAL", cfg.as_os_str())
        .with_env("GIT_CONFIG_NOSYSTEM", "1");
    let github = Arc::new(FakeGitHub::default());
    let tokens = Arc::new(SessionStore::default());
    let gh_calls: Arc<Mutex<Vec<String>>> = Arc::default();
    let svc = AppServices::start_with(
        &tmp.path().join("data"),
        git,
        Arc::new(SessionStore::default()),
    )
    .expect("services")
    .with_token_store(tokens.clone())
    .with_forge_transport(github.clone(), fake_gh(gh_calls.clone()));
    Fixture {
        _tmp: tmp,
        svc,
        github,
        tokens,
        gh_calls,
        work,
    }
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

fn tokens_used(sent: &[(String, String)]) -> Vec<&str> {
    let mut t: Vec<&str> = sent.iter().map(|(t, _)| t.as_str()).collect();
    t.dedup();
    t
}

#[test]
fn another_gh_account_is_found_remembered_and_dropped() {
    let f = fixture();
    let (s, github, calls) = (f.svc.clone(), f.github.clone(), f.gh_calls.clone());
    let work = f.work.display().to_string();
    block_on(&f.svc, async move {
        let entry: RepoEntry = s.add_repo(&work).await.expect("add");
        s.use_gh_cli("github.com").await.expect("gh");
        assert_eq!(
            s.gh_accounts("github.com").await.expect("accounts"),
            ["home", "work"]
        );

        // The active account cannot see the repo; `work` can.
        github.allow(&["tok-work"]);
        github.take();
        s.pull_requests(&entry, PrFilter::All).await.expect("list");
        let sent = github.take();
        assert_eq!(tokens_used(&sent), ["tok-home", "tok-work"]);
        assert!(sent.contains(&("tok-work".into(), "/repos/acme/widgets".into())));
        let info = s.forge_info(&entry).await.expect("info");
        assert_eq!(info.account.as_deref(), Some("work"));
        let saved = s.store.load_gh_accounts().await.expect("saved");
        assert_eq!(
            (saved[0].repo.as_str(), saved[0].login.as_str()),
            ("acme/widgets", "work")
        );

        // Later loads go straight to it, without asking gh for accounts.
        calls.lock().expect("lock").clear();
        s.pull_requests(&entry, PrFilter::All).await.expect("list");
        assert_eq!(tokens_used(&github.take()), ["tok-work"]);
        assert!(
            calls
                .lock()
                .expect("lock")
                .iter()
                .all(|c| !c.contains("status"))
        );

        // A real 404 (no such pull request) does not switch accounts.
        let err = s.pull_request(&entry, 999).await.expect_err("missing");
        assert!(err.to_string().contains("Not found (404)"), "{err}");
        assert_eq!(
            s.forge_info(&entry).await.expect("info").account.as_deref(),
            Some("work")
        );

        // Nobody can see it any more: the error names who was tried.
        github.allow(&[]);
        let err = s
            .pull_requests(&entry, PrFilter::All)
            .await
            .expect_err("no access");
        let text = err.to_string();
        assert!(text.contains("acme/widgets"), "{text}");
        assert!(text.contains("tried `home`, `work`"), "{text}");
        assert!(
            text.contains("gh auth login --hostname github.com"),
            "{text}"
        );
        assert!(text.contains("Repository settings"), "{text}");
        assert_eq!(s.forge_info(&entry).await.expect("info").account, None);

        // The active account works again: used as before.
        github.allow(&["tok-home"]);
        github.take();
        s.pull_requests(&entry, PrFilter::All).await.expect("list");
        assert_eq!(tokens_used(&github.take()), ["tok-home"]);
    });
}

#[test]
fn a_saved_token_that_cannot_see_the_repo_falls_back_to_gh() {
    let f = fixture();
    let (s, github) = (f.svc.clone(), f.github.clone());
    let work = f.work.display().to_string();
    block_on(&f.svc, async move {
        let entry: RepoEntry = s.add_repo(&work).await.expect("add");
        s.set_forge_token("github.com", "tok-pasted")
            .await
            .expect("token");
        github.allow(&["tok-work"]);
        s.pull_requests(&entry, PrFilter::All).await.expect("list");
        assert_eq!(
            s.forge_info(&entry).await.expect("info").account.as_deref(),
            Some("work")
        );
        // The remembered account stops working and nobody else can see it;
        // next time the saved token is tried first again.
        github.allow(&[]);
        let err = s
            .pull_requests(&entry, PrFilter::All)
            .await
            .expect_err("none");
        assert!(err.to_string().contains("tried `home`, `work`"), "{err}");
        let err = s
            .pull_requests(&entry, PrFilter::All)
            .await
            .expect_err("none");
        assert!(
            err.to_string()
                .contains("tried the token saved for github.com, `home`, `work`"),
            "{err}"
        );
    });
}

#[test]
fn per_repository_account_and_token() {
    let f = fixture();
    let (s, github, tokens) = (f.svc.clone(), f.github.clone(), f.tokens.clone());
    let work = f.work.display().to_string();
    block_on(&f.svc, async move {
        let entry: RepoEntry = s.add_repo(&work).await.expect("add");
        s.use_gh_cli("github.com").await.expect("gh");

        // A chosen account is used as is: no switching when it fails.
        let entry = s
            .set_repo_forge(
                entry,
                RepoForge {
                    account: " work ".into(),
                    ..RepoForge::default()
                },
            )
            .await
            .expect("account");
        assert_eq!(entry.forge.account, "work");
        github.allow(&["tok-home"]);
        github.take();
        let err = s
            .pull_requests(&entry, PrFilter::All)
            .await
            .expect_err("chosen");
        assert!(err.to_string().contains("Not found (404)"), "{err}");
        assert_eq!(tokens_used(&github.take()), ["tok-work"]);

        // A repository token wins over everything and is kept per repo.
        let err = s
            .set_repo_token(entry.clone(), "  ")
            .await
            .expect_err("empty");
        assert!(matches!(err, AppError::Invalid(_)));
        let entry = s
            .set_repo_token(entry, "tok-repo\n")
            .await
            .expect("repo token");
        assert!(entry.forge.own_token);
        assert_eq!(
            tokens
                .get("github.com/acme/widgets")
                .expect("get")
                .as_deref(),
            Some("tok-repo")
        );
        assert_eq!(tokens.get("github.com").expect("get"), None);
        github.allow(&["tok-repo"]);
        s.pull_requests(&entry, PrFilter::All).await.expect("list");
        assert_eq!(tokens_used(&github.take()), ["tok-repo"]);
        let info = s.forge_info(&entry).await.expect("info");
        assert!(info.repo_token && info.has_token);

        // Saving other settings keeps the repository token.
        let entry = s
            .set_repo_forge(entry, RepoForge::default())
            .await
            .expect("settings");
        assert!(entry.forge.own_token && entry.forge.account.is_empty());

        let entry = s.clear_repo_token(entry).await.expect("clear");
        assert!(!entry.forge.own_token);
        assert_eq!(tokens.get("github.com/acme/widgets").expect("get"), None);
        assert!(!s.forge_info(&entry).await.expect("info").repo_token);
    });
}
