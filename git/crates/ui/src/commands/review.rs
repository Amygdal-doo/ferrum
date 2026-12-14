//! The pending review of the selected pull request (draft comments and a
//! summary kept on disk until Submit) and the AI review that fills it with
//! hints. Nothing is posted until the user submits.

use crate::app::GitView;
use crate::components::actions::Action;
use crate::components::review::{DraftTarget, LineTarget};
use crate::state::{AiRun, Load, PrTab};
use ferrumgit_application::forge::ReviewEvent;
use ferrumgit_application::review::CANCELLED;
use ferrumgit_application::{CancellationToken, ReviewProgress};
use ferrumgit_domain::{DraftComment, PendingReview, RepoId};
use gpui::{Context, Pixels, Point, Window};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// How often the progress of an AI review is redrawn.
const AI_TICK: Duration = Duration::from_millis(250);

/// Orders two line targets of one file by their line (new side first).
fn line_key(t: &LineTarget) -> u64 {
    t.new_line.or(t.old_line).unwrap_or(0)
}

impl GitView {
    /// Loads the pending review of `number` from disk (once per selection).
    pub(crate) fn load_pending_review(&mut self, id: RepoId, number: u64, cx: &mut Context<Self>) {
        if self.state.view(id).prs.pending_for == Some(number) {
            return;
        }
        let services = self.services.clone();
        self.spawn_run(
            cx,
            async move { services.pending_review(id, number).await },
            move |app, result, cx| match result {
                Ok(review) => app.state.update_view(id, |v| {
                    if v.prs.selected == Some(number) {
                        v.prs.pending = review;
                        v.prs.pending_for = Some(number);
                    }
                }),
                Err(e) => app.notify(e, true, cx),
            },
        );
    }

    /// Changes the loaded pending review and saves it.
    pub(crate) fn edit_pending(
        &mut self,
        id: RepoId,
        f: impl FnOnce(&mut PendingReview),
        cx: &mut Context<Self>,
    ) {
        let view = self.state.view(id);
        let Some(number) = view
            .prs
            .selected
            .filter(|n| view.prs.pending_for == Some(*n))
        else {
            return;
        };
        let mut review = PendingReview::default();
        self.state.update_view(id, |v| {
            f(&mut v.prs.pending);
            review = v.prs.pending.clone();
        });
        let services = self.services.clone();
        self.spawn_run(
            cx,
            async move { services.save_pending_review(id, number, &review).await },
            |app, result, cx| {
                if let Err(e) = result {
                    app.notify(e, true, cx);
                }
            },
        );
        cx.notify();
    }

    /// Shift-click on another line while writing a line comment: the
    /// comment covers the lines between (same file).
    pub fn extend_review_range(
        &mut self,
        target: LineTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(draft) = self.review_draft.as_mut() else {
            return self.start_review_draft(DraftTarget::Line(target), window, cx);
        };
        let DraftTarget::Line(current) = &draft.target else {
            return self.start_review_draft(DraftTarget::Line(target), window, cx);
        };
        if current.path != target.path {
            return self.start_review_draft(DraftTarget::Line(target), window, cx);
        }
        let anchor = draft.start.clone().unwrap_or_else(|| current.clone());
        let (start, end) = if line_key(&target) >= line_key(&anchor) {
            (anchor, target)
        } else {
            (target, anchor)
        };
        draft.start = (start != end).then_some(start);
        draft.target = DraftTarget::Line(end);
        cx.notify();
    }

    /// "Add to review" / "Save" in the composer: the comment goes into the
    /// pending review instead of being posted.
    pub fn add_draft_to_review(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.review_draft.as_ref() else {
            return;
        };
        let body = draft.input.read(cx).text().trim().to_owned();
        if body.is_empty() {
            return;
        }
        let id = draft.repo;
        let head = self
            .state
            .view(id)
            .prs
            .detail
            .ready()
            .map(|d| d.pr.head_sha.clone())
            .unwrap_or_default();
        match draft.target.clone() {
            DraftTarget::Line(t) => {
                let start = draft.start.clone();
                let comment = DraftComment {
                    path: t.path,
                    old_line: t.old_line,
                    new_line: t.new_line,
                    start_old_line: start.as_ref().and_then(|s| s.old_line),
                    start_new_line: start.as_ref().and_then(|s| s.new_line),
                    body,
                    accepted: true,
                    ..DraftComment::default()
                };
                self.edit_pending(
                    id,
                    move |p| {
                        if p.head_sha.is_empty() {
                            p.head_sha = head;
                        }
                        p.add(comment);
                    },
                    cx,
                );
            }
            DraftTarget::Edit(comment) => {
                self.edit_pending(
                    id,
                    move |p| {
                        p.edit(&comment, body);
                    },
                    cx,
                );
            }
            DraftTarget::Reply(_) => return,
        }
        self.review_draft = None;
        self.review_subscription = None;
        cx.notify();
    }

    pub fn delete_pending_comment(&mut self, id: RepoId, comment: String, cx: &mut Context<Self>) {
        self.edit_pending(
            id,
            move |p| {
                p.delete(&comment);
            },
            cx,
        );
    }

    pub fn accept_pending_comment(&mut self, id: RepoId, comment: String, cx: &mut Context<Self>) {
        self.edit_pending(
            id,
            move |p| {
                p.accept(&comment);
            },
            cx,
        );
    }

    pub fn accept_all_pending(&mut self, id: RepoId, cx: &mut Context<Self>) {
        self.edit_pending(id, PendingReview::accept_all, cx);
    }

    pub fn set_pending_body(&mut self, id: RepoId, body: String, cx: &mut Context<Self>) {
        if self.state.view(id).prs.pending.body == body {
            return;
        }
        self.edit_pending(id, move |p| p.body = body, cx);
    }

    /// Deletes the pending review (after the confirmation dialog).
    pub fn discard_pending_review(&mut self, id: RepoId, number: u64, cx: &mut Context<Self>) {
        self.state.update_view(id, |v| {
            if v.prs.pending_for == Some(number) {
                v.prs.pending = PendingReview::default();
            }
        });
        let services = self.services.clone();
        self.spawn_run(
            cx,
            async move { services.discard_pending_review(id, number).await },
            |app, result, cx| match result {
                Ok(()) => app.notify("Pending review discarded", false, cx),
                Err(e) => app.notify(e, true, cx),
            },
        );
        cx.notify();
    }

    /// Posts the pending review in one go: summary `body`, the accepted
    /// comments and `event`.
    pub fn submit_pending_review(
        &mut self,
        number: u64,
        event: ReviewEvent,
        body: String,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.state.active_entry() else {
            return;
        };
        let id = entry.id;
        let view = self.state.view(id);
        let (Some(detail), Some(pending)) = (
            view.prs.detail.ready().cloned(),
            view.prs.pending_of(number).cloned(),
        ) else {
            return;
        };
        let review = PendingReview { body, ..pending };
        let services = self.services.clone();
        self.pr_job(
            id,
            "Submitting review",
            async move {
                services
                    .submit_pending_review(&entry, &detail, event, &review)
                    .await
            },
            move |app, posted, cx| {
                app.state.update_view(id, |v| {
                    if v.prs.pending_for == Some(number) {
                        v.prs.pending = PendingReview::default();
                    }
                });
                let verdict = match event {
                    ReviewEvent::Comment => "Review submitted",
                    ReviewEvent::Approve => "Approved",
                    ReviewEvent::RequestChanges => "Changes requested",
                };
                let msg = match posted {
                    0 => verdict.to_owned(),
                    1 => format!("{verdict} with 1 comment"),
                    n => format!("{verdict} with {n} comments"),
                };
                app.notify(msg, false, cx);
                app.select_pull_request(id, number, cx);
            },
            cx,
        );
    }

    /// "Review with AI": sends the selected pull request's diff to the
    /// chosen reviewer; its findings become hints in the pending review.
    pub fn start_ai_review(&mut self, id: RepoId, cx: &mut Context<Self>) {
        let Some(entry) = self.state.entry(id) else {
            return;
        };
        let view = self.state.view(id);
        let Some(detail) = view.prs.detail.ready().cloned() else {
            return;
        };
        if view.prs.ai.is_some() {
            return;
        }
        let number = detail.pr.number;
        let changes = view.prs.changes.ready().cloned();
        let (reviewer, label) = match self.ai_reviewer.clone() {
            Some((key, label)) => (Some(key), label),
            None => (None, "the default model".to_owned()),
        };
        let progress = Arc::new(Mutex::new(ReviewProgress::default()));
        let cancel = CancellationToken::new();
        self.state.update_view(id, |v| {
            v.prs.ai = Some(AiRun {
                number,
                reviewer: label.clone(),
                progress: progress.clone(),
                cancel: cancel.clone(),
            });
            v.prs.ai_note = None;
        });
        let profile = self.state.profile_of(&entry);
        let services = self.services.clone();
        let sink = progress.clone();
        let fetch = changes.is_none();
        self.spawn_run(
            cx,
            async move {
                let changes = match changes {
                    Some(c) => (*c).clone(),
                    None => {
                        services
                            .pull_request_changes(
                                &entry,
                                profile.as_ref(),
                                &detail.pr,
                                Some(cancel.clone()),
                            )
                            .await?
                    }
                };
                let review = services
                    .ai_review_pull_request(
                        &entry,
                        &detail,
                        &changes,
                        reviewer,
                        cancel,
                        Arc::new(move |p| {
                            *sink.lock().unwrap_or_else(PoisonError::into_inner) = p;
                        }),
                    )
                    .await?;
                Ok::<_, ferrumgit_application::AppError>((
                    changes,
                    review,
                    detail.pr.head_sha.clone(),
                ))
            },
            move |app, result, cx| {
                app.state.update_view(id, |v| v.prs.ai = None);
                let (changes, review, head) = match result {
                    Ok(r) => r,
                    Err(e) if e.contains(CANCELLED) || e.contains("cancel") => {
                        return app.notify("AI review cancelled", false, cx);
                    }
                    Err(e) => return app.notify(e, true, cx),
                };
                let still_selected = app.state.view(id).prs.selected == Some(number);
                if !still_selected {
                    return;
                }
                let paths: Vec<String> = review.comments.iter().map(|c| c.path.clone()).collect();
                let hints = review.comments.len();
                let mut note = match hints {
                    0 => format!("{label} found nothing to flag"),
                    1 => format!("{label} left 1 hint"),
                    n => format!("{label} left {n} hints"),
                };
                if review.moved > 0 {
                    note.push_str(&format!(" · {} moved onto the diff", review.moved));
                }
                if review.dropped > 0 {
                    note.push_str(&format!(" · {} off the diff dropped", review.dropped));
                }
                if !review.failed_parts.is_empty() {
                    note.push_str(&format!(
                        " · {} of {} parts unreadable",
                        review.failed_parts.len(),
                        review.parts
                    ));
                }
                app.state.update_view(id, |v| {
                    if fetch {
                        v.prs.changes = Load::Ready(Arc::new(changes));
                    }
                    v.expanded.extend(paths);
                    v.prs.tab = PrTab::Files;
                    v.prs.ai_note = Some(note.clone());
                });
                let summary = review.summary;
                app.edit_pending(
                    id,
                    move |p| {
                        p.drop_unaccepted_hints();
                        for c in review.comments {
                            p.add(c);
                        }
                        if p.body.trim().is_empty() {
                            p.body = summary;
                        }
                        p.head_sha = head;
                    },
                    cx,
                );
                app.notify(
                    if hints == 0 {
                        note
                    } else {
                        format!("{note}: edit, accept or delete them, then Submit")
                    },
                    false,
                    cx,
                );
            },
        );
        // Redraw the progress while the review runs.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(AI_TICK).await;
                let running = this
                    .update(cx, |app, cx| {
                        let running = app.state.view(id).prs.ai.is_some();
                        if running {
                            cx.notify();
                        }
                        running
                    })
                    .unwrap_or(false);
                if !running {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    pub fn cancel_ai_review(&mut self, id: RepoId, cx: &mut Context<Self>) {
        if let Some(run) = &self.state.view(id).prs.ai {
            run.cancel.cancel();
        }
        cx.notify();
    }

    /// Lists the models and ACP agents that can review, in a menu.
    pub fn open_ai_reviewer_menu(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let services = self.services.clone();
        self.spawn_run(
            cx,
            async move { services.ai_reviewers().await },
            move |app, result, cx| match result {
                Ok(models) if models.is_empty() => app.notify(
                    "No AI model is set up: add a provider key in the agent's Models and API keys",
                    true,
                    cx,
                ),
                Ok(models) => {
                    let current = app.ai_reviewer.as_ref().map(|(k, _)| k.clone());
                    let items = models
                        .into_iter()
                        .map(|m| Action::SetAiReviewer {
                            selected: current.as_deref() == Some(m.key.as_str()),
                            label: format!("{} · {}", m.label, m.group),
                            key: m.key,
                        })
                        .collect();
                    app.open_menu(position, items, cx);
                }
                Err(e) => app.notify(e, true, cx),
            },
        );
    }
}
