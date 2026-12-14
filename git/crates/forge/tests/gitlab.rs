//! GitLab REST v4 mapping (self-managed host, nested group), replayed from
//! recorded fixtures (no network).

mod common;

use common::Fixtures;
use ferrumgit_domain::{ForgeKind, RepoForge, Secret};
use ferrumgit_forge::{
    Api, CheckState, DiffRefs, DiffSide, Forge, ForgeError, MergeMethod, NewLineComment,
    NewPullRequest, NewReview, PrDetail, PrFilter, PrQuery, PrState, PrStateFilter, PullRequest,
    ReviewDecision, ReviewEvent, TimelineKind, client, resolve,
};
use std::sync::Arc;

const BASE: &str = "https://gitlab.example.com/api/v4";
const P: &str = "/projects/platform%2Ftools%2Fapp";
const TOKEN: &str = "glpat-test-not-real";

fn forge(fx: Arc<Fixtures>) -> Box<dyn Forge> {
    let repo = resolve(
        &[(
            "origin".into(),
            "ssh://git@gitlab.example.com:2222/platform/tools/app.git".into(),
        )],
        &RepoForge::default(),
    )
    .expect("repo");
    assert_eq!(repo.kind, ForgeKind::GitLab);
    assert_eq!(repo.api_url, BASE);
    let api = Api::new(
        fx,
        repo.kind,
        &repo.host,
        &repo.api_url,
        Secret::new(TOKEN),
        Arc::default(),
    );
    client(repo, api)
}

fn run<F: std::future::Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("rt")
        .block_on(f)
}

fn listing(query: &str) -> Fixtures {
    Fixtures::new(BASE, "gitlab")
        .on("GET /user", "user.json")
        .on(
            &format!("GET {P}/merge_requests?state=opened&order_by=updated_at&sort=desc&per_page=50{query}"),
            "mrs.json",
        )
        .on(&format!("GET {P}/merge_requests/4"), "mr_4.json")
        .on(&format!("GET {P}/merge_requests/6"), "mr_6.json")
        .on(&format!("GET {P}/merge_requests/4/approvals"), "approvals_4.json")
        .on(&format!("GET {P}/merge_requests/6/approvals"), "approvals_6.json")
}

#[test]
fn lists_merge_requests_with_pipeline_and_approval_status() {
    let fx = Arc::new(listing(""));
    let list = run(forge(fx.clone()).list(PrFilter::All)).expect("list");
    assert_eq!(list.viewer, "jdoe");
    assert_eq!(
        list.prs.iter().map(|p| p.number).collect::<Vec<_>>(),
        [6, 4]
    );

    let fix = &list.prs[0];
    assert_eq!(fix.title, "Fix crash on start");
    assert_eq!(
        (fix.head_branch.as_str(), fix.base_branch.as_str()),
        ("fix-crash", "main")
    );
    assert!(fix.from_fork, "source project differs from target");
    assert_eq!(fix.review, ReviewDecision::Approved);
    assert_eq!(fix.checks, CheckState::Failure);

    let ci = &list.prs[1];
    assert!(ci.draft);
    assert_eq!(ci.labels, ["ci"]);
    assert_eq!(ci.review, ReviewDecision::ReviewRequired);
    assert_eq!(ci.checks, CheckState::Pending);

    assert!(fx.sent().iter().all(|r| {
        r.headers
            .iter()
            .any(|(k, v)| k == "private-token" && v == TOKEN)
    }));
}

#[test]
fn filters_on_the_server() {
    let fx = Arc::new(listing("&author_username=jdoe"));
    let mine = run(forge(fx).list(PrFilter::Mine)).expect("mine");
    // The fixture returns both; the client still drops other authors.
    assert_eq!(mine.prs.iter().map(|p| p.number).collect::<Vec<_>>(), [4]);
    let fx = Arc::new(listing("&reviewer_username=jdoe"));
    let asked = run(forge(fx).list(PrFilter::ReviewRequested)).expect("review");
    assert_eq!(asked.prs.iter().map(|p| p.number).collect::<Vec<_>>(), [6]);
}

#[test]
fn loads_detail_with_jobs_notes_and_merge_options() {
    let fx = Arc::new(
        Fixtures::new(BASE, "gitlab")
            .on(&format!("GET {P}/merge_requests/6"), "mr_6.json")
            .on(
                &format!("GET {P}/merge_requests/6/commits?per_page=100"),
                "commits_6.json",
            )
            .on(
                &format!(
                    "GET {P}/merge_requests/6/notes?sort=asc&order_by=created_at&per_page=100"
                ),
                "notes_6.json",
            )
            .on(
                &format!("GET {P}/merge_requests/6/discussions?per_page=100"),
                "discussions_6.json",
            )
            .on(
                &format!("GET {P}/merge_requests/6/approvals"),
                "approvals_6.json",
            )
            .on(&format!("GET {P}"), "project.json")
            .on(
                &format!("GET {P}/pipelines/901/jobs?per_page=100"),
                "jobs_901.json",
            ),
    );
    let d = run(forge(fx).detail(6)).expect("detail");
    assert!(d.body.contains("stack trace"));
    assert_eq!(d.mergeable, Some(true));
    assert_eq!(d.merge_methods, [MergeMethod::Rebase, MergeMethod::Squash]);
    assert_eq!(d.commits[0].summary, "Guard against missing config");
    assert_eq!(d.commits[0].author, "Alex Smith");
    let checks: Vec<(&str, CheckState)> = d
        .checks
        .iter()
        .map(|c| (c.name.as_str(), c.state))
        .collect();
    assert_eq!(
        checks,
        [
            ("build", CheckState::Success),
            ("flaky-e2e", CheckState::Neutral),
            ("unit", CheckState::Failure)
        ]
    );
    assert_eq!(d.checks[2].detail, "test · failed");
    assert_eq!(d.pr.checks, CheckState::Failure);
    let kinds: Vec<&TimelineKind> = d.timeline.iter().map(|t| &t.kind).collect();
    assert_eq!(
        kinds,
        [
            &TimelineKind::Event,
            &TimelineKind::LineComment {
                path: "src/main.rs".into(),
                line: Some(17)
            },
            &TimelineKind::Comment,
            &TimelineKind::Event,
        ]
    );

    // Diff discussions become threads; plain comments do not.
    let threads: Vec<(&str, Option<u64>, DiffSide, usize, bool)> = d
        .threads
        .iter()
        .map(|t| (t.id.as_str(), t.line, t.side, t.comments.len(), t.resolved))
        .collect();
    assert_eq!(
        threads,
        [
            ("d-line", Some(17), DiffSide::Left, 2, false),
            ("d-resolved", Some(4), DiffSide::Right, 1, true),
        ]
    );
    assert!(d.threads[0].is_on("src/main.rs", Some(17), None));
    assert_eq!(
        d.diff_refs.as_ref().map(|r| r.start_sha.as_str()),
        Some("ssss")
    );
}

#[test]
fn starts_and_replies_to_discussions() {
    let mr6 = format!("{P}/merge_requests/6");
    let fx = Arc::new(
        Fixtures::new(BASE, "gitlab")
            .on_status(&format!("POST {mr6}/discussions"), 201, &[], "")
            .on_status(
                &format!("POST {mr6}/discussions/d-line/notes"),
                201,
                &[],
                "",
            ),
    );
    let gl = forge(fx.clone());
    let mut detail = PrDetail {
        pr: ferrumgit_forge::PullRequest {
            number: 6,
            ..Default::default()
        },
        ..PrDetail::default()
    };
    let unchanged = NewLineComment {
        path: "src/main.rs".into(),
        old_line: Some(3),
        new_line: Some(4),
        body: "Nit".into(),
        ..NewLineComment::default()
    };
    // Without the diff version GitLab cannot place it.
    assert!(matches!(
        run(gl.line_comment(&detail, &unchanged)),
        Err(ForgeError::Invalid(_))
    ));
    detail.diff_refs = Some(DiffRefs {
        base_sha: "b".into(),
        start_sha: "s".into(),
        head_sha: "h".into(),
    });
    run(gl.line_comment(&detail, &unchanged)).expect("line comment");
    let body: serde_json::Value = serde_json::from_str(
        fx.sent_to(&format!("POST {mr6}/discussions"))
            .and_then(|r| r.body)
            .as_deref()
            .expect("body"),
    )
    .expect("json");
    assert_eq!(
        body,
        serde_json::json!({"body": "Nit", "position": {
            "position_type": "text", "base_sha": "b", "start_sha": "s", "head_sha": "h",
            "old_path": "src/main.rs", "new_path": "src/main.rs", "old_line": 3, "new_line": 4
        }})
    );
    run(gl.reply(6, "d-line", "Thanks")).expect("reply");
    assert!(
        fx.sent_to(&format!("POST {mr6}/discussions/d-line/notes"))
            .is_some()
    );
}

#[test]
fn creates_reviews_and_merges() {
    let mr6 = format!("{P}/merge_requests/6");
    let fx = Arc::new(
        Fixtures::new(BASE, "gitlab")
            .on_status(
                &format!("POST {P}/merge_requests"),
                201,
                &[],
                "created.json",
            )
            .on_status(&format!("POST {mr6}/notes"), 201, &[], "note.json")
            .on_status(&format!("POST {mr6}/approve"), 201, &[], "approve.json")
            .on_status(&format!("POST {mr6}/unapprove"), 404, &[], "not_found.json")
            .on_status(&format!("PUT {mr6}/merge"), 405, &[], "merge_refused.json"),
    );
    let gl = forge(fx.clone());
    let created = run(gl.create(&NewPullRequest {
        title: "Add docs".into(),
        body: "Docs.".into(),
        head: "docs".into(),
        base: "main".into(),
        draft: true,
    }))
    .expect("create");
    assert_eq!(created.number, 7);
    let body: serde_json::Value = serde_json::from_str(
        fx.sent_to(&format!("POST {P}/merge_requests"))
            .and_then(|r| r.body)
            .as_deref()
            .expect("body"),
    )
    .expect("json");
    assert_eq!(
        body,
        serde_json::json!({"source_branch": "docs", "target_branch": "main", "title": "Draft: Add docs", "description": "Docs."})
    );

    run(gl.review(6, ReviewEvent::Approve, "")).expect("approve");
    // Not approved before: the 404 from unapprove is fine; the note is posted.
    run(gl.review(6, ReviewEvent::RequestChanges, "Needs a test")).expect("request changes");
    let notes: Vec<String> = fx
        .sent()
        .into_iter()
        .filter(|r| r.url.ends_with("/notes"))
        .filter_map(|r| r.body)
        .collect();
    assert_eq!(notes.len(), 1);
    assert!(notes[0].contains("Changes requested") && notes[0].contains("Needs a test"));

    let err = run(gl.merge(6, MergeMethod::Squash, "6666")).expect_err("refused");
    assert!(matches!(err, ForgeError::Rejected(ref m) if m == "Branch cannot be merged"));
    let merge: serde_json::Value = serde_json::from_str(
        fx.sent_to(&format!("PUT {mr6}/merge"))
            .and_then(|r| r.body)
            .as_deref()
            .expect("body"),
    )
    .expect("json");
    assert_eq!(merge["squash"], true);
    assert_eq!(merge["sha"], "6666");
}

#[test]
fn lists_merged_pages_with_the_next_page_header() {
    let low = [("ratelimit-remaining", "12")];
    let fx = Arc::new(
        Fixtures::new(BASE, "gitlab")
            .on_status("GET /user", 200, &low, "user.json")
            .on_status(
                &format!("GET {P}/merge_requests?state=merged&order_by=updated_at&sort=desc&per_page=50&page=2&author_username=jdoe"),
                200,
                &[("ratelimit-remaining", "12"), ("x-next-page", "3")],
                "mrs_merged_page2.json",
            )
            .on_status(
                &format!("GET {P}/merge_requests?state=closed&order_by=updated_at&sort=desc&per_page=50"),
                200,
                &[("ratelimit-remaining", "12"), ("x-next-page", "")],
                "mrs_merged_page2.json",
            ),
    );
    let gl = forge(fx);
    let mine = run(gl.list_page(&PrQuery {
        filter: PrFilter::Mine,
        state: PrStateFilter::Merged,
        page: 2,
    }))
    .expect("merged");
    assert_eq!(mine.prs.len(), 1);
    assert_eq!(mine.prs[0].state, PrState::Merged);
    assert_eq!(mine.next_page, Some(3));
    // An empty `x-next-page` is the last page; a merged MR is not "closed".
    let closed = run(gl.list_page(&PrQuery {
        state: PrStateFilter::Closed,
        ..PrQuery::default()
    }))
    .expect("closed");
    assert!(closed.prs.is_empty());
    assert_eq!(closed.next_page, None);
}

fn detail_6() -> PrDetail {
    PrDetail {
        pr: PullRequest {
            number: 6,
            ..PullRequest::default()
        },
        diff_refs: Some(DiffRefs {
            base_sha: "b".repeat(40),
            start_sha: "s".repeat(40),
            head_sha: "h".repeat(40),
        }),
        ..PrDetail::default()
    }
}

#[test]
fn submits_a_batched_review_as_draft_notes_then_publishes_and_approves() {
    let mr6 = format!("{P}/merge_requests/6");
    let fx = Arc::new(
        Fixtures::new(BASE, "gitlab")
            .on_status(
                &format!("POST {mr6}/draft_notes"),
                201,
                &[],
                "draft_note.json",
            )
            .on_status(
                &format!("POST {mr6}/draft_notes/bulk_publish"),
                204,
                &[],
                "",
            )
            .on_status(&format!("POST {mr6}/approve"), 201, &[], "approve.json")
            .on_status(&format!("POST {mr6}/unapprove"), 404, &[], "not_found.json"),
    );
    let gl = forge(fx.clone());
    let review = NewReview {
        event: ReviewEvent::Approve,
        body: "Nice work".into(),
        comments: vec![
            NewLineComment {
                path: "app/main.go".into(),
                new_line: Some(14),
                body: "Off by one?".into(),
                ..NewLineComment::default()
            },
            NewLineComment {
                path: "app/main.go".into(),
                new_line: Some(22),
                start_new_line: Some(18),
                body: "Simplify".into(),
                ..NewLineComment::default()
            },
        ],
    };
    run(gl.submit_review(&detail_6(), &review)).expect("submit");
    let sent: Vec<String> = fx
        .sent()
        .iter()
        .map(|r| r.url.trim_start_matches(BASE).to_owned())
        .collect();
    assert_eq!(
        sent,
        [
            format!("{mr6}/draft_notes"),
            format!("{mr6}/draft_notes"),
            format!("{mr6}/draft_notes"),
            format!("{mr6}/draft_notes/bulk_publish"),
            format!("{mr6}/approve"),
        ],
        "drafts, one publish, then the verdict"
    );
    let bodies: Vec<serde_json::Value> = fx
        .sent()
        .iter()
        .filter(|r| r.url.ends_with("/draft_notes"))
        .map(|r| serde_json::from_str(r.body.as_deref().expect("body")).expect("json"))
        .collect();
    assert_eq!(bodies[0]["note"], "Off by one?");
    assert_eq!(bodies[0]["position"]["new_line"], 14);
    assert_eq!(bodies[0]["position"]["head_sha"], "h".repeat(40));
    assert!(bodies[0]["position"].get("line_range").is_none());
    let range = &bodies[1]["position"]["line_range"];
    assert_eq!(range["start"]["new_line"], 18);
    assert_eq!(range["start"]["type"], "new");
    assert_eq!(range["end"]["new_line"], 22);
    // sha1("app/main.go") + "_old_new".
    let code = range["start"]["line_code"].as_str().expect("code");
    assert!(code.ends_with("_18_18") && code.len() == 40 + 6, "{code}");
    assert_eq!(bodies[2], serde_json::json!({"note": "Nice work"}));

    // Request changes: summary marked, approval withdrawn (404 = was not approved).
    run(gl.submit_review(
        &detail_6(),
        &NewReview {
            event: ReviewEvent::RequestChanges,
            body: "Needs tests".into(),
            comments: Vec::new(),
        },
    ))
    .expect("request changes");
    let last = fx.sent();
    let summary = last
        .iter()
        .rev()
        .find(|r| r.url.ends_with("/draft_notes"))
        .and_then(|r| r.body.clone())
        .expect("summary");
    assert!(summary.contains("Changes requested") && summary.contains("Needs tests"));
    assert!(last.last().expect("last").url.ends_with("/unapprove"));
}
