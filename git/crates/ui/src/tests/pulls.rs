//! The pull requests page against a fake GitHub (no network) and a scripted
//! model: state filters, search and "Load more"; then "Review with AI"
//! fills the pending review with hints, the user accepts one, submits the
//! review in one request, and a discarded review asks first.

use super::{git, host, wait_for};
use crate::state::{Dialog, Load, PrTab};
use crate::{AppServices, GitView, GitViewOptions};
use async_trait::async_trait;
use ferrumagent_core::models::ModelStore;
use ferrumagent_core::provider::mock::MockProvider;
use ferrumagent_core::secrets::MemoryStore;
use ferrumagent_core::settings::AgentSettings;
use ferrumgit_application::PrChanges;
use ferrumgit_application::forge::{
    ForgeResult, HttpRequest, HttpResponse, PrStateFilter, ReviewEvent, Transport,
};
use ferrumgit_credentials::SessionStore;
use ferrumgit_domain::{DiffLine, DraftComment, FileDiff, Hunk, LineKind};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const API: &str = "https://api.github.com";

#[derive(Default)]
struct FakeGitHub {
    sent: Mutex<Vec<HttpRequest>>,
}

fn pull(n: u64, title: &str, state: &str, merged: bool) -> Value {
    json!({
        "number": n, "title": title, "state": state, "draft": false,
        "merged_at": if merged { json!("2026-11-01T00:00:00Z") } else { Value::Null },
        "user": {"login": "someone"}, "updated_at": format!("2026-11-{:02}T00:00:00Z", n),
        "html_url": format!("https://github.com/acme/widgets/pull/{n}"),
        "requested_reviewers": [], "labels": [],
        "head": {"ref": format!("branch-{n}"), "sha": "7".repeat(40), "repo": {"full_name": "acme/widgets"}},
        "base": {"ref": "main", "sha": "0".repeat(40), "repo": {"full_name": "acme/widgets"}}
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
        let mut headers = vec![("x-ratelimit-remaining".to_owned(), "4999".to_owned())];
        let body = match (request.method.as_str(), path.as_str()) {
            ("GET", "/user") => json!({"login": "me"}),
            ("GET", p) if p.starts_with("/repos/acme/widgets/pulls?state=open") => {
                if p.ends_with("&page=2") {
                    json!([pull(6, "Older change", "open", false)])
                } else {
                    headers.push((
                        "link".into(),
                        format!("<{API}/repos/acme/widgets/pulls?state=open&page=2>; rel=\"next\""),
                    ));
                    json!([
                        pull(8, "Fix typo", "open", false),
                        pull(7, "Add login", "open", false)
                    ])
                }
            }
            ("GET", p) if p.starts_with("/repos/acme/widgets/pulls?state=closed") => {
                json!([
                    pull(5, "Dark mode", "closed", true),
                    pull(4, "Abandoned", "closed", false)
                ])
            }
            ("GET", "/repos/acme/widgets/pulls/7") => pull(7, "Add login", "open", false),
            ("GET", p) if p.contains("/check-runs") => json!({"check_runs": []}),
            ("GET", p) if p.ends_with("/status") => json!({"statuses": []}),
            ("GET", "/repos/acme/widgets") => json!({}),
            ("GET", _) => json!([]),
            ("POST", "/repos/acme/widgets/pulls/7/reviews") => json!({"id": 1}),
            other => panic!("unexpected request {other:?}"),
        };
        Ok(HttpResponse {
            status: 200,
            headers,
            body: body.to_string(),
        })
    }
}

fn changes() -> PrChanges {
    PrChanges {
        files: vec![FileDiff {
            path: "login.rs".into(),
            hunks: vec![Hunk {
                header: "@@ -0,0 +1,2 @@".into(),
                new_start: 1,
                new_lines: 2,
                lines: vec![
                    DiffLine {
                        kind: LineKind::Added,
                        content: "fn login() {".into(),
                        old_no: None,
                        new_no: Some(1),
                    },
                    DiffLine {
                        kind: LineKind::Added,
                        content: "}".into(),
                        old_no: None,
                        new_no: Some(2),
                    },
                ],
                ..Hunk::default()
            }],
            additions: 2,
            ..FileDiff::default()
        }],
        ..PrChanges::default()
    }
}

#[gpui::test]
fn lists_filters_and_reviews_pull_requests_with_ai_hints(cx: &mut gpui::TestAppContext) {
    let data = tempfile::tempdir().expect("data dir");
    let repo = tempfile::tempdir().expect("repo");
    let dir = repo.path();
    git(dir, &["init", "-q", "-b", "main"]);
    std::fs::write(dir.join("a.txt"), "one\n").expect("write");
    git(dir, &["add", "."]);
    git(dir, &["commit", "-q", "-m", "first"]);
    git(
        dir,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/acme/widgets.git",
        ],
    );

    let mock = MockProvider::new();
    mock.push_text(
        "{\"summary\": \"Adds login.\", \"findings\": [{\"path\": \"login.rs\", \"line\": 1, \
         \"severity\": \"blocker\", \"title\": \"No auth\", \"body\": \"Checks nothing.\"}]}",
    );
    let store = ModelStore::new(
        data.path().join("agent"),
        Arc::new(MemoryStore::default()),
        Arc::new(Mutex::new(AgentSettings::default())),
        Some(Arc::new(mock.clone())),
        Vec::new(),
    );
    let tokens = Arc::new(SessionStore::default());
    ferrumgit_credentials::CredentialStore::set(tokens.as_ref(), "github.com", "fake-token")
        .expect("token");
    let fake = Arc::new(FakeGitHub::default());
    cx.executor().allow_parking();
    let services = AppServices::start_with(
        data.path(),
        ferrumgit_git::Git::new(),
        Arc::new(SessionStore::default()),
    )
    .expect("services")
    .with_token_store(tokens)
    .with_forge_transport(fake.clone(), Arc::new(|_: &[String]| None))
    .with_model_store(store);
    cx.update(|cx| {
        ferrum_ui::init_for_tests(cx);
        crate::init_with_services(services, cx);
    });
    let (host, cx) = host(Some(dir.to_path_buf()), GitViewOptions::desktop(), cx);
    let view = host.read_with(cx, |h, _| h.git.clone());
    wait_for(cx, &view, |v: &GitView| {
        v.state
            .active
            .is_some_and(|id| v.state.view(id).data.is_some())
    });
    let id = view.read_with(cx, |v, _| v.state.active.expect("active"));

    // First page, then the search box, then "Load more" (Link header).
    view.update(cx, |v, cx| v.open_pull_requests(id, cx));
    wait_for(cx, &view, |v| v.state.view(id).prs.list.ready().is_some());
    view.read_with(cx, |v, _| {
        let prs = &v.state.view(id).prs;
        assert_eq!(prs.visible().len(), 2);
        assert_eq!(prs.list.ready().and_then(|l| l.next_page), Some(2));
    });
    view.update(cx, |v, cx| v.set_pr_search(id, "#7".into(), cx));
    view.read_with(cx, |v, _| {
        let numbers: Vec<u64> = v
            .state
            .view(id)
            .prs
            .visible()
            .iter()
            .map(|p| p.number)
            .collect();
        assert_eq!(numbers, [7]);
    });
    view.update(cx, |v, cx| {
        v.set_pr_search(id, String::new(), cx);
        v.load_more_pull_requests(id, cx);
    });
    wait_for(cx, &view, |v| v.state.view(id).prs.visible().len() == 3);
    view.read_with(cx, |v, _| {
        assert_eq!(
            v.state.view(id).prs.list.ready().and_then(|l| l.next_page),
            None
        );
    });

    // Merged only: GitHub's closed list, told apart by `merged_at`.
    view.update(cx, |v, cx| v.set_pr_state(id, PrStateFilter::Merged, cx));
    wait_for(cx, &view, |v| {
        v.state.view(id).prs.list.ready().is_some()
            && v.state.view(id).prs.state == PrStateFilter::Merged
    });
    view.read_with(cx, |v, _| {
        let numbers: Vec<u64> = v
            .state
            .view(id)
            .prs
            .visible()
            .iter()
            .map(|p| p.number)
            .collect();
        assert_eq!(numbers, [5]);
    });
    view.update(cx, |v, cx| v.set_pr_state(id, PrStateFilter::Open, cx));
    wait_for(cx, &view, |v| v.state.view(id).prs.list.ready().is_some());

    // Select #7; its (empty) pending review loads from disk.
    view.update(cx, |v, cx| v.select_pull_request(id, 7, cx));
    wait_for(cx, &view, |v| {
        let prs = &v.state.view(id).prs;
        prs.detail.ready().is_some() && prs.pending_for == Some(7)
    });
    // The diff as if fetched (the git side is covered by the services tests).
    view.update(cx, |v, _| {
        v.state
            .update_view(id, |r| r.prs.changes = Load::Ready(Arc::new(changes())));
    });

    // Review with AI: the finding becomes a hint, the summary the body.
    view.update(cx, |v, cx| v.start_ai_review(id, cx));
    view.read_with(cx, |v, _| assert!(v.state.view(id).prs.ai.is_some()));
    wait_for(cx, &view, |v| {
        let prs = &v.state.view(id).prs;
        prs.ai.is_none() && !prs.pending.comments.is_empty()
    });
    let hint = view.read_with(cx, |v, _| {
        let r = v.state.view(id);
        assert_eq!(r.prs.tab, PrTab::Files);
        assert!(r.expanded.contains("login.rs"));
        assert!(
            r.prs
                .ai_note
                .as_deref()
                .is_some_and(|n| n.contains("1 hint"))
        );
        let p = &r.prs.pending;
        assert_eq!(p.body, "Adds login.");
        assert_eq!(p.comments.len(), 1);
        assert!(!p.comments[0].accepted);
        assert!(p.comments[0].body.starts_with("**Blocker:** No auth"));
        p.comments[0].id.clone()
    });
    assert_eq!(mock.requests()[0].max_tokens, 8_192);
    assert!(
        fake.sent
            .lock()
            .expect("lock")
            .iter()
            .all(|r| r.method.as_str() == "GET"),
        "nothing is posted before Submit"
    );

    // Edit the hint (accepts it) and add a comment of one's own.
    view.update(cx, |v, cx| {
        v.edit_pending(
            id,
            |p| {
                p.edit(&hint, "No auth check here.".into());
                p.add(DraftComment {
                    path: "login.rs".into(),
                    new_line: Some(2),
                    body: "Close brace?".into(),
                    accepted: true,
                    ..DraftComment::default()
                });
            },
            cx,
        );
    });

    // Submit: one review request with both comments.
    view.update(cx, |v, cx| {
        v.submit_pending_review(7, ReviewEvent::Comment, "Adds login.".into(), cx);
    });
    wait_for(cx, &view, |v| {
        v.state.view(id).prs.pending.is_empty() && !v.state.is_busy(id)
    });
    let review = fake
        .sent
        .lock()
        .expect("lock")
        .iter()
        .find(|r| r.url.ends_with("/pulls/7/reviews"))
        .cloned()
        .expect("review posted");
    let body: Value = serde_json::from_str(review.body.as_deref().expect("body")).expect("json");
    assert_eq!(body["event"], "COMMENT");
    assert_eq!(body["comments"].as_array().map(Vec::len), Some(2));
    assert_eq!(body["comments"][0]["body"], "No auth check here.");

    // Discarding asks first; confirming empties the pending review.
    view.update(cx, |v, cx| {
        v.edit_pending(
            id,
            |p| {
                p.add(DraftComment {
                    path: "login.rs".into(),
                    new_line: Some(1),
                    body: "Draft".into(),
                    accepted: true,
                    ..DraftComment::default()
                });
            },
            cx,
        );
    });
    cx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.open_dialog(Dialog::DiscardReview { number: 7 }, window, cx);
        });
    });
    view.read_with(cx, |v, _| {
        assert_eq!(
            v.state.view(id).prs.pending.comments.len(),
            1,
            "not before confirming"
        );
    });
    cx.update(|window, cx| view.update(cx, |v, cx| v.submit_dialog(window, cx)));
    wait_for(cx, &view, |v| v.state.view(id).prs.pending.is_empty());
}
