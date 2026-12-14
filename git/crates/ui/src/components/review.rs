//! Pull request review comments inline in the diff: existing threads under
//! their lines, a click on a line to start one (shift-click a second line
//! for a range), Reply in a thread. A comment is posted at once ("Comment
//! now") or kept in the pending review ("Add to review"); pending comments,
//! AI hints among them, sit under their lines marked "Pending" until the
//! review is submitted.

use crate::app::GitView;
use crate::components::detail::chip;
use crate::components::detail::{markdown, unix};
use crate::components::now_secs;
use crate::components::widgets::{ghost_button, primary_button, small_button};
use ferrum_ui::TextInput;
use ferrum_ui::components::{
    Clickable, Color, Disableable, Label, LabelCommon, LabelSize, StyledTypography, Tooltip,
    h_flex, v_flex,
};
use ferrum_ui::theme::ActiveTheme;
use ferrumgit_application::forge::{NewLineComment, ReviewThread};
use ferrumgit_domain::text::relative_time;
use ferrumgit_domain::{DiffLine, DraftComment, RepoId, Severity};
use gpui::{
    AnyElement, ClickEvent, Context, Div, Entity, SharedString, Stateful, div, prelude::*, px,
};
use std::sync::Arc;

/// A diff line comments can be attached to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineTarget {
    pub path: String,
    pub old_line: Option<u64>,
    pub new_line: Option<u64>,
}

impl LineTarget {
    #[must_use]
    pub fn of(path: &str, line: &DiffLine) -> Self {
        Self {
            path: path.to_owned(),
            old_line: line.old_no.map(u64::from),
            new_line: line.new_no.map(u64::from),
        }
    }
}

/// The pull request whose diff is shown, with its threads.
#[derive(Clone)]
pub struct ReviewCtx {
    pub repo: RepoId,
    pub number: u64,
    pub threads: Arc<Vec<ReviewThread>>,
    /// The pending review's comments.
    pub pending: Arc<Vec<DraftComment>>,
}

/// What the comment being written answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DraftTarget {
    /// A new thread on a line.
    Line(LineTarget),
    /// A reply in thread `id`.
    Reply(String),
    /// Editing pending comment `id`.
    Edit(String),
}

/// The comment being written (one at a time).
pub struct ReviewDraft {
    pub repo: RepoId,
    pub number: u64,
    pub target: DraftTarget,
    /// Where a range starts (shift-click); the target is its last line.
    pub start: Option<LineTarget>,
    pub input: Entity<TextInput>,
    pub sending: bool,
}

/// Makes a diff line start a comment when clicked.
pub fn comment_on_click(
    row: Stateful<Div>,
    target: LineTarget,
    cx: &mut Context<GitView>,
) -> Stateful<Div> {
    row.cursor_pointer()
        .tooltip(Tooltip::text(
            "Comment on this line (shift-click another line for a range)",
        ))
        .on_click(cx.listener(move |app, event: &ClickEvent, window, cx| {
            if event.modifiers().shift {
                app.extend_review_range(target.clone(), window, cx);
            } else {
                app.start_review_draft(DraftTarget::Line(target.clone()), window, cx);
            }
        }))
}

/// Threads on `line` and, when one is being written there, the composer.
pub fn review_notes(
    app: &GitView,
    review: &ReviewCtx,
    line: &LineTarget,
    cx: &mut Context<GitView>,
) -> Vec<AnyElement> {
    let mut out: Vec<AnyElement> = review
        .threads
        .iter()
        .filter(|t| t.is_on(&line.path, line.old_line, line.new_line))
        .map(|t| thread_box(app, review, t, cx))
        .collect();
    for c in review
        .pending
        .iter()
        .filter(|c| c.is_on(&line.path, line.old_line, line.new_line))
    {
        let editing = app.review_draft.as_ref().is_some_and(|d| {
            d.repo == review.repo
                && d.number == review.number
                && d.target == DraftTarget::Edit(c.id.clone())
        });
        out.push(if editing {
            note_frame(composer(app, cx), cx)
        } else {
            pending_box(review.repo, c, cx)
        });
    }
    let draft_here = app.review_draft.as_ref().is_some_and(|d| {
        d.repo == review.repo
            && d.number == review.number
            && d.target == DraftTarget::Line(line.clone())
    });
    if draft_here {
        out.push(note_frame(composer(app, cx), cx));
    }
    out
}

fn severity_color(s: Severity) -> Color {
    match s {
        Severity::Blocker => Color::Error,
        Severity::Major => Color::Warning,
        Severity::Minor => Color::Accent,
        Severity::Nit => Color::Muted,
    }
}

/// A pending comment under its line: "Pending", AI and severity marks,
/// the text, and Edit / Delete / Accept.
fn pending_box(repo: RepoId, c: &DraftComment, cx: &mut Context<GitView>) -> AnyElement {
    let (edit, delete, accept) = (c.id.clone(), c.id.clone(), c.id.clone());
    let marks = h_flex()
        .gap_1()
        .child(chip("Pending", Color::Warning))
        .when_some(c.ai.as_ref(), |d, ai| {
            d.child(chip("AI", Color::Accent))
                .when_some(ai.severity, |d, s| {
                    d.child(chip(s.label(), severity_color(s)))
                })
        })
        .when(c.is_range(), |d| {
            d.child(
                Label::new(c.location())
                    .size(LabelSize::XSmall)
                    .color(Color::Muted),
            )
        })
        .when(!c.accepted, |d| {
            d.child(
                Label::new("hint: accept or edit it to post it")
                    .size(LabelSize::XSmall)
                    .color(Color::Muted),
            )
        });
    let actions = h_flex()
        .gap_2()
        .child(
            ghost_button(SharedString::from(format!("pending-edit-{}", c.id)), "Edit").on_click(
                cx.listener(move |app, _, window, cx| {
                    app.start_review_draft(DraftTarget::Edit(edit.clone()), window, cx);
                }),
            ),
        )
        .child(
            ghost_button(
                SharedString::from(format!("pending-delete-{}", c.id)),
                "Delete",
            )
            .on_click(cx.listener(move |app, _, _, cx| {
                app.delete_pending_comment(repo, delete.clone(), cx);
            })),
        )
        .when(!c.accepted, |d| {
            d.child(
                small_button(
                    SharedString::from(format!("pending-accept-{}", c.id)),
                    "Accept",
                )
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.accept_pending_comment(repo, accept.clone(), cx);
                })),
            )
        });
    note_frame(
        v_flex()
            .gap_2()
            .child(marks)
            .child(markdown(&c.body, cx))
            .child(actions)
            .into_any_element(),
        cx,
    )
}

fn note_frame(child: AnyElement, cx: &mut Context<GitView>) -> AnyElement {
    let colors = cx.theme().colors();
    div()
        .pl(px(104.))
        .pr_4()
        .py_1()
        .font_ui(cx)
        .child(
            v_flex()
                .gap_2()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(colors.border)
                .bg(colors.elevated_surface_background)
                .child(child),
        )
        .into_any_element()
}

fn thread_box(
    app: &GitView,
    review: &ReviewCtx,
    thread: &ReviewThread,
    cx: &mut Context<GitView>,
) -> AnyElement {
    let now = now_secs();
    let comments: Vec<AnyElement> = thread
        .comments
        .iter()
        .map(|c| {
            v_flex()
                .gap_0p5()
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Label::new(c.author.clone())
                                .size(LabelSize::Small)
                                .weight(gpui::FontWeight::SEMIBOLD),
                        )
                        .child(
                            Label::new(relative_time(unix(&c.created_at), now))
                                .size(LabelSize::XSmall)
                                .color(Color::Muted),
                        ),
                )
                .child(markdown(&c.body, cx))
                .into_any_element()
        })
        .collect();
    let replying = app.review_draft.as_ref().is_some_and(|d| {
        d.repo == review.repo
            && d.number == review.number
            && d.target == DraftTarget::Reply(thread.id.clone())
    });
    let id = thread.id.clone();
    let footer = if replying {
        composer(app, cx)
    } else {
        h_flex()
            .gap_2()
            .child(
                ghost_button(SharedString::from(format!("reply-{}", thread.id)), "Reply").on_click(
                    cx.listener(move |app, _, window, cx| {
                        app.start_review_draft(DraftTarget::Reply(id.clone()), window, cx);
                    }),
                ),
            )
            .when(thread.resolved, |d| {
                d.child(
                    Label::new("Resolved")
                        .size(LabelSize::XSmall)
                        .color(Color::Success),
                )
            })
            .into_any_element()
    };
    note_frame(
        v_flex()
            .gap_2()
            .children(comments)
            .child(footer)
            .into_any_element(),
        cx,
    )
}

fn composer(app: &GitView, cx: &mut Context<GitView>) -> AnyElement {
    let Some(draft) = &app.review_draft else {
        return div().into_any_element();
    };
    let sending = draft.sending;
    let empty = draft.input.read(cx).text().trim().is_empty();
    let range = match (&draft.start, &draft.target) {
        (Some(s), DraftTarget::Line(t)) => {
            let n = |t: &LineTarget| t.new_line.or(t.old_line).unwrap_or(0);
            Some(format!("Lines {}–{}", n(s), n(t)))
        }
        _ => None,
    };
    let cancel = ghost_button("review-draft-cancel", "Cancel")
        .disabled(sending)
        .on_click(cx.listener(|app, _, _, cx| app.cancel_review_draft(cx)));
    let buttons = match &draft.target {
        DraftTarget::Line(_) => h_flex()
            .gap_2()
            .child(cancel)
            .child(
                small_button(
                    "review-draft-send",
                    if sending { "Sending…" } else { "Comment now" },
                )
                .disabled(sending || empty)
                .on_click(cx.listener(|app, _, _, cx| app.send_review_draft(cx))),
            )
            .child(
                primary_button("review-draft-add", "Add to review")
                    .disabled(sending || empty)
                    .on_click(cx.listener(|app, _, _, cx| app.add_draft_to_review(cx))),
            ),
        DraftTarget::Edit(_) => h_flex().gap_2().child(cancel).child(
            primary_button("review-draft-save", "Save")
                .disabled(empty)
                .on_click(cx.listener(|app, _, _, cx| app.add_draft_to_review(cx))),
        ),
        DraftTarget::Reply(_) => h_flex().gap_2().child(cancel).child(
            primary_button(
                "review-draft-send",
                if sending { "Sending…" } else { "Reply" },
            )
            .disabled(sending || empty)
            .on_click(cx.listener(|app, _, _, cx| app.send_review_draft(cx))),
        ),
    };
    v_flex()
        .gap_2()
        .children(range.map(|r| Label::new(r).size(LabelSize::XSmall).color(Color::Muted)))
        .child(draft.input.clone())
        .child(h_flex().justify_end().child(buttons))
        .into_any_element()
}

impl ReviewDraft {
    /// The forge request for this draft (`None` for a reply).
    #[must_use]
    pub fn line_comment(&self, body: String) -> Option<NewLineComment> {
        match &self.target {
            DraftTarget::Line(t) => Some(NewLineComment {
                path: t.path.clone(),
                old_line: t.old_line,
                new_line: t.new_line,
                start_old_line: self.start.as_ref().and_then(|s| s.old_line),
                start_new_line: self.start.as_ref().and_then(|s| s.new_line),
                body,
            }),
            DraftTarget::Reply(_) | DraftTarget::Edit(_) => None,
        }
    }
}
