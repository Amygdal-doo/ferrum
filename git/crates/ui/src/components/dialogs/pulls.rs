//! Pull request dialogs: forge settings + token onboarding, create, review, merge.

use super::{DialogState, WIDE, modal, width};
use crate::app::GitView;
use crate::commands::pulls::open_url;
use crate::components::widgets::{
    caption, card, confirm_button, danger_button, field, ghost_button, hint, primary_button,
    radio_row, small_button,
};
use ferrum_ui::TextInput;
use ferrum_ui::components::{
    Checkbox, Clickable, Color, Disableable, Label, LabelCommon, LabelSize, ToggleState,
    Toggleable, h_flex, v_flex,
};
use ferrumgit_application::forge::{MergeMethod, NewPullRequest, ReviewEvent};
use ferrumgit_domain::{ForgeKind, PendingReview, RefKind, RepoForge, RepoId, TokenSource};
use gpui::{AnyElement, Context, Entity, SharedString, Window, div, prelude::*};

pub struct ForgeSettingsForm {
    pub id: RepoId,
    pub kind: Option<ForgeKind>,
    pub token: Entity<TextInput>,
    pub api_url: Entity<TextInput>,
    pub remote: Entity<TextInput>,
    /// GitHub CLI account chosen for this repository (empty = automatic).
    pub account: String,
    /// The GitHub CLI's accounts on the host; `None` while loading.
    pub accounts: Option<Vec<String>>,
}

pub struct CreatePrForm {
    pub title: Entity<TextInput>,
    pub body: Entity<TextInput>,
    pub base: Entity<TextInput>,
    pub head: String,
    pub draft: bool,
    /// An AI draft of the title and description is being written.
    pub drafting: bool,
}

pub struct ReviewForm {
    pub number: u64,
    pub event: ReviewEvent,
    pub body: Entity<TextInput>,
    /// The pending review this dialog submits ("Review…"); `None` for a
    /// plain comment or review without drafts.
    pub pending: Option<PendingReview>,
}

pub struct MergeForm {
    pub number: u64,
    pub methods: Vec<MergeMethod>,
    pub method: Option<MergeMethod>,
}

fn text(
    placeholder: &str,
    value: String,
    window: &mut Window,
    cx: &mut Context<GitView>,
) -> Entity<TextInput> {
    let placeholder = placeholder.to_owned();
    cx.new(|cx| {
        TextInput::new(window, cx)
            .placeholder(placeholder)
            .with_text(value)
    })
}

impl ForgeSettingsForm {
    pub fn new(
        app: &mut GitView,
        id: RepoId,
        window: &mut Window,
        cx: &mut Context<GitView>,
    ) -> Self {
        let forge = app.state.entry(id).map(|e| e.forge).unwrap_or_default();
        let token = cx.new(|cx| {
            TextInput::new(window, cx)
                .placeholder("Paste a personal access token")
                .masked(true)
        });
        let api_url = text(
            "Detected from the remote (e.g. https://git.example.com/api/v4)",
            forge.api_url,
            window,
            cx,
        );
        let remote = text("origin", forge.remote, window, cx);
        app.watch_input(&token, window, cx);
        Self {
            id,
            kind: forge.kind,
            token,
            api_url,
            remote,
            account: forge.account,
            accounts: None,
        }
    }
}

impl CreatePrForm {
    pub fn new(app: &GitView, window: &mut Window, cx: &mut Context<GitView>) -> Self {
        let view = app
            .state
            .active
            .map(|id| app.state.view(id))
            .unwrap_or_default();
        let snap = view
            .data
            .as_ref()
            .map(|d| d.snapshot.clone())
            .unwrap_or_default();
        let head = snap.status.branch.head.clone().unwrap_or_default();
        let title = snap
            .status
            .branch
            .oid
            .as_ref()
            .and_then(|oid| snap.commits.iter().find(|c| &c.oid == oid))
            .map(|c| c.summary.clone())
            .unwrap_or_default();
        // Base: the forge remote's default-looking branch.
        let remote = view
            .prs
            .info
            .ready()
            .map_or_else(|| "origin".to_owned(), |i| i.repo.remote.clone());
        let remote_has = |b: &str| {
            snap.refs
                .iter()
                .any(|r| r.is(RefKind::RemoteBranch) && r.name == format!("{remote}/{b}"))
        };
        let base = ["main", "master", "develop", "trunk"]
            .into_iter()
            .find(|b| *b != head && remote_has(b))
            .unwrap_or("main")
            .to_owned();
        let body = cx.new(|cx| {
            TextInput::new(window, cx)
                .placeholder("Description (Markdown)")
                .multiline(6)
        });
        Self {
            title: text("Title", title, window, cx),
            body,
            base: text("Base branch", base, window, cx),
            head,
            draft: false,
            drafting: false,
        }
    }

    pub fn build(&self, cx: &Context<GitView>) -> Option<NewPullRequest> {
        let title = self.title.read(cx).text().trim().to_owned();
        let base = self.base.read(cx).text().trim().to_owned();
        (!title.is_empty() && !base.is_empty() && base != self.head).then(|| NewPullRequest {
            title,
            body: self.body.read(cx).text().to_owned(),
            head: self.head.clone(),
            base,
            draft: self.draft,
        })
    }
}

impl ReviewForm {
    pub fn new(
        number: u64,
        event: ReviewEvent,
        pending: Option<PendingReview>,
        window: &mut Window,
        cx: &mut Context<GitView>,
    ) -> Self {
        let text = pending.as_ref().map(|p| p.body.clone()).unwrap_or_default();
        let body = cx.new(|cx| {
            TextInput::new(window, cx)
                .placeholder(if pending.is_some() {
                    "Summary of the review (Markdown)"
                } else {
                    "Leave a comment (Markdown)"
                })
                .multiline(6)
                .with_text(text)
        });
        // With draft comments, a plain "Comment" review is the usual verdict.
        let event = match &pending {
            Some(p) if !p.comments.is_empty() => ReviewEvent::Comment,
            _ => event,
        };
        Self {
            number,
            event,
            body,
            pending,
        }
    }

    /// Submits the pending review (comments and all) rather than a single post.
    #[must_use]
    pub fn batched(&self) -> bool {
        self.pending.is_some()
    }

    pub fn valid(&self, cx: &Context<GitView>) -> bool {
        let has_text = !self.body.read(cx).text().trim().is_empty();
        let comments = self.pending.as_ref().map_or(0, |p| p.accepted().count());
        match self.event {
            ReviewEvent::Approve => true,
            ReviewEvent::RequestChanges => has_text,
            ReviewEvent::Comment => has_text || comments > 0,
        }
    }
}

impl MergeForm {
    pub fn new(app: &GitView, number: u64) -> Self {
        let methods = app
            .state
            .active
            .and_then(|id| {
                app.state
                    .view(id)
                    .prs
                    .detail
                    .ready()
                    .map(|d| d.merge_methods.clone())
            })
            .unwrap_or_default();
        Self {
            number,
            method: methods.first().copied(),
            methods,
        }
    }
}

fn form_mut<T>(
    app: &mut GitView,
    f: impl FnOnce(&mut DialogState) -> Option<&mut T>,
) -> Option<&mut T> {
    app.dialog.as_mut().and_then(f)
}

/// "GitHub CLI account for this repository: Automatic · work · home", shown
/// when gh has several accounts on the host (or one was chosen). Saves at once.
fn account_row(
    app: &GitView,
    form: &ForgeSettingsForm,
    cx: &mut Context<GitView>,
) -> Option<AnyElement> {
    let accounts = form.accounts.as_ref()?;
    if accounts.len() < 2 && form.account.is_empty() {
        return None;
    }
    let id = form.id;
    let entry = app.state.entry(id)?;
    let choices = std::iter::once(String::new()).chain(accounts.iter().cloned());
    let buttons: Vec<AnyElement> = choices
        .map(|login| {
            let label = if login.is_empty() {
                "Automatic".to_owned()
            } else {
                login.clone()
            };
            let forge = RepoForge {
                account: login.clone(),
                ..entry.forge.clone()
            };
            small_button(SharedString::from(format!("forge-account-{login}")), label)
                .toggle_state(form.account == login)
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(DialogState::ForgeSettings(f)) = &mut app.dialog {
                        f.account.clone_from(&forge.account);
                    }
                    app.save_repo_forge(id, forge.clone(), cx);
                }))
                .into_any_element()
        })
        .collect();
    Some(
        v_flex()
            .gap_1()
            .child(Label::new("GitHub CLI account for this repository").size(LabelSize::Small))
            .child(h_flex().gap_1().flex_wrap().children(buttons))
            .child(hint(
                "Automatic tries each logged-in account and remembers the one that can see this repository.",
            ))
            .into_any_element(),
    )
}

pub fn render_forge_settings(
    app: &GitView,
    form: &ForgeSettingsForm,
    cx: &mut Context<GitView>,
) -> AnyElement {
    let id = form.id;
    let info = app.state.view(id).prs.info.clone();
    let detected = info.ready().cloned();
    let selected_kind = form.kind;
    let kind_rows: Vec<AnyElement> = [
        (
            None,
            "Detect from the remote URL",
            "github.com, gitlab.com, and hosts named like gitlab.* / github.*",
        ),
        (
            Some(ForgeKind::GitHub),
            "GitHub Enterprise",
            "REST API at https://<host>/api/v3",
        ),
        (
            Some(ForgeKind::GitLab),
            "GitLab (self-managed)",
            "REST API at https://<host>/api/v4",
        ),
    ]
    .into_iter()
    .map(|(kind, title, sub)| {
        radio_row(
            SharedString::from(format!("forge-kind-{kind:?}")),
            selected_kind == kind,
            title,
            Some(sub.into()),
            cx.listener(move |app, _, _, cx| {
                if let Some(f) = form_mut(app, |d| match d {
                    DialogState::ForgeSettings(f) => Some(f),
                    _ => None,
                }) {
                    f.kind = kind;
                }
                cx.notify();
            }),
            cx,
        )
        .into_any_element()
    })
    .collect();

    let token_section = match &detected {
        Some(info) => {
            let host = info.repo.host.clone();
            let url = info.help.create_url.clone();
            let is_github = info.repo.kind == ForgeKind::GitHub;
            let status = match (info.has_token, info.token_source, &info.account) {
                _ if info.repo_token => {
                    "This repository uses its own token from the OS keychain.".to_owned()
                }
                (true, _, Some(login)) => {
                    format!("Using the GitHub CLI account `{login}` for this repository.")
                }
                (true, TokenSource::GhCli, None) => {
                    "Using the GitHub CLI login (`gh auth token`).".to_owned()
                }
                (true, TokenSource::Keychain, None) => {
                    "A token is stored in the OS keychain.".to_owned()
                }
                (false, ..) => "No token yet.".to_owned(),
            };
            let repo_token = info.repo_token;
            let (h1, h2, h3) = (host.clone(), host.clone(), host.clone());
            card(cx)
                .child(Label::new(format!(
                    "{} · {}",
                    info.repo.kind.label(),
                    info.repo.path()
                )))
                .child(hint(info.help.text.clone()))
                .child(
                    Label::new(format!("Required scope: {}", info.help.scopes))
                        .size(LabelSize::Small)
                        .color(Color::Accent),
                )
                .child(hint(status))
                .child(field("Personal access token", form.token.clone()))
                .child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .child(
                            small_button("forge-create-token", "Create a token in the browser")
                                .on_click(move |_, _, _| open_url(&url)),
                        )
                        .child(primary_button("forge-save-token", "Save token").on_click(
                            cx.listener(move |app, _, window, cx| {
                                let token = match &app.dialog {
                                    Some(DialogState::ForgeSettings(f)) => {
                                        f.token.read(cx).text().to_owned()
                                    }
                                    _ => return,
                                };
                                app.close_dialog(window, cx);
                                app.save_forge_token(id, h1.clone(), token, cx);
                            }),
                        ))
                        .child(
                            small_button("forge-save-repo-token", "Save for this repository only")
                                .on_click(cx.listener(move |app, _, window, cx| {
                                    let token = match &app.dialog {
                                        Some(DialogState::ForgeSettings(f)) => {
                                            f.token.read(cx).text().to_owned()
                                        }
                                        _ => return,
                                    };
                                    app.close_dialog(window, cx);
                                    app.save_repo_token(id, Some(token), cx);
                                })),
                        )
                        .when(is_github, |d| {
                            d.child(
                                small_button("forge-use-gh", "Use GitHub CLI login").on_click(
                                    cx.listener(move |app, _, window, cx| {
                                        app.close_dialog(window, cx);
                                        app.use_gh_cli(id, h2.clone(), cx);
                                    }),
                                ),
                            )
                        })
                        .when(info.has_token && !repo_token, |d| {
                            d.child(danger_button("forge-clear-token", "Remove token").on_click(
                                cx.listener(move |app, _, window, cx| {
                                    app.close_dialog(window, cx);
                                    app.clear_forge_token(id, h3.clone(), cx);
                                }),
                            ))
                        })
                        .when(repo_token, |d| {
                            d.child(
                                danger_button("forge-clear-repo-token", "Remove repository token")
                                    .on_click(cx.listener(move |app, _, window, cx| {
                                        app.close_dialog(window, cx);
                                        app.save_repo_token(id, None, cx);
                                    })),
                            )
                        }),
                )
                .when_some(account_row(app, form, cx), |d, row| d.child(row))
                .into_any_element()
        }
        None => hint(match &info {
            crate::state::Load::Failed(e) => e.clone(),
            _ => "Detecting the forge…".to_owned(),
        })
        .into_any_element(),
    };

    modal("Pull requests", cx)
        .width(width(WIDE))
        .child(v_flex().gap_2().child(caption("Access token")).child(token_section))
        .child(
            v_flex()
                .gap_2()
                .child(caption("Forge for this repository"))
                .child(v_flex().children(kind_rows))
                .child(field("API base URL (optional)", form.api_url.clone()))
                .child(field("Remote (optional, default origin)", form.remote.clone()))
                .child(hint("Change these only for self-hosted servers that are not detected, or to use a different remote (e.g. upstream).")),
        )
        .footer(ghost_button("forge-cancel", "Close").on_click(cx.listener(|app, _, window, cx| app.close_dialog(window, cx))))
        .footer(primary_button("forge-save-settings", "Save settings").on_click(cx.listener(move |app, _, window, cx| {
            let Some(DialogState::ForgeSettings(f)) = &app.dialog else { return };
            let forge = RepoForge {
                remote: f.remote.read(cx).text().to_owned(),
                kind: f.kind,
                api_url: f.api_url.read(cx).text().to_owned(),
                account: f.account.clone(),
                own_token: false, // kept as it is by the service
            };
            app.close_dialog(window, cx);
            app.save_repo_forge(id, forge, cx);
        })))
        .into_any_element()
}

pub fn render_create(app: &GitView, form: &CreatePrForm, cx: &mut Context<GitView>) -> AnyElement {
    let noun = app
        .state
        .active
        .and_then(|id| {
            app.state
                .view(id)
                .prs
                .info
                .ready()
                .map(|i| i.repo.kind.pr_noun())
        })
        .unwrap_or("pull request");
    let valid = form.build(cx).is_some();
    let draft = form.draft;
    let detached = form.head.is_empty();
    modal(format!("New {noun}"), cx)
        .width(width(WIDE))
        .child(hint(if detached {
            "HEAD is detached; check out the branch to propose first.".to_owned()
        } else {
            format!(
                "From {} · pushed first if it has no upstream or unpushed commits.",
                form.head
            )
        }))
        .child(field("Title", form.title.clone()))
        .child(field("Into (base branch)", form.base.clone()))
        .child(field("Description", form.body.clone()))
        .child(
            h_flex()
                .gap_2()
                .child(
                    small_button(
                        "pr-ai-draft",
                        if form.drafting {
                            "Drafting…"
                        } else {
                            "Draft with AI"
                        },
                    )
                    .disabled(form.drafting || detached)
                    .on_click(cx.listener(|app, _, _, cx| app.draft_pull_request(cx))),
                )
                .child(hint(
                    "Title and description from the branch's commits; edit before creating.",
                )),
        )
        .child(
            Checkbox::new("pr-draft", ToggleState::from(draft))
                .label("Create as draft")
                .on_click(cx.listener(|app, state: &ToggleState, _, cx| {
                    if let Some(DialogState::CreatePr(f)) = &mut app.dialog {
                        f.draft = state.selected();
                    }
                    cx.notify();
                })),
        )
        .footer(
            ghost_button("pr-create-cancel", "Cancel")
                .on_click(cx.listener(|app, _, window, cx| app.close_dialog(window, cx))),
        )
        .footer(
            primary_button("pr-create", format!("Create {noun}"))
                .disabled(!valid || detached)
                .on_click(cx.listener(|app, _, window, cx| app.submit_dialog(window, cx))),
        )
        .into_any_element()
}

/// The pending review's comments in the submit dialog.
fn pending_list(app: &GitView, form: &ReviewForm, cx: &mut Context<GitView>) -> AnyElement {
    let Some(id) = app.state.active else {
        return div().into_any_element();
    };
    // The live pending review (deletes and accepts update it).
    let pending = app
        .state
        .view(id)
        .prs
        .pending_of(form.number)
        .cloned()
        .unwrap_or_default();
    let accepted = pending.accepted().count();
    let hints = pending.unaccepted();
    let number = form.number;
    let rows: Vec<AnyElement> = pending
        .comments
        .iter()
        .map(|c| {
            let first = c.body.lines().next().unwrap_or_default().to_owned();
            let (del, acc) = (c.id.clone(), c.id.clone());
            h_flex()
                .gap_2()
                .child(
                    Label::new(c.location())
                        .size(LabelSize::XSmall)
                        .color(Color::Muted),
                )
                .when(c.ai.is_some(), |d| {
                    d.child(
                        Label::new("AI")
                            .size(LabelSize::XSmall)
                            .color(Color::Accent),
                    )
                })
                .child(
                    div().flex_1().min_w_0().child(
                        Label::new(first)
                            .size(LabelSize::Small)
                            .color(if c.accepted {
                                Color::Default
                            } else {
                                Color::Muted
                            })
                            .truncate(),
                    ),
                )
                .when(!c.accepted, |d| {
                    d.child(
                        ghost_button(
                            SharedString::from(format!("review-accept-{}", c.id)),
                            "Accept",
                        )
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.accept_pending_comment(id, acc.clone(), cx);
                        })),
                    )
                })
                .child(
                    ghost_button(SharedString::from(format!("review-del-{}", c.id)), "Delete")
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.delete_pending_comment(id, del.clone(), cx);
                        })),
                )
                .into_any_element()
        })
        .collect();
    v_flex()
        .gap_1()
        .child(caption(&format!(
            "{accepted} comment{} will be posted{}",
            if accepted == 1 { "" } else { "s" },
            if hints > 0 {
                format!(
                    "; {hints} AI hint{} not accepted will be left out",
                    if hints == 1 { "" } else { "s" }
                )
            } else {
                String::new()
            }
        )))
        .children(rows)
        .child(
            h_flex()
                .gap_2()
                .when(hints > 0, |d| {
                    d.child(
                        small_button("review-accept-all", "Accept all hints").on_click(
                            cx.listener(move |app, _, _, cx| app.accept_all_pending(id, cx)),
                        ),
                    )
                })
                .child(
                    danger_button("review-discard", "Discard review…").on_click(cx.listener(
                        move |app, _, window, cx| {
                            app.open_dialog(
                                crate::state::Dialog::DiscardReview { number },
                                window,
                                cx,
                            );
                        },
                    )),
                ),
        )
        .into_any_element()
}

pub fn render_review(app: &GitView, form: &ReviewForm, cx: &mut Context<GitView>) -> AnyElement {
    let current = form.event;
    let rows: Vec<AnyElement> = ReviewEvent::ALL
        .into_iter()
        .map(|e| {
            let sub = match e {
                ReviewEvent::Comment => "Post a comment without a verdict.",
                ReviewEvent::Approve => "Approve the changes (a comment is optional).",
                ReviewEvent::RequestChanges => "Ask for changes before merging (GitLab: withdraws your approval and posts the comment).",
            };
            radio_row(
                SharedString::from(format!("review-{e:?}")),
                current == e,
                e.label(),
                Some(sub.into()),
                cx.listener(move |app, _, _, cx| {
                    if let Some(DialogState::PrReview(f)) = &mut app.dialog {
                        f.event = e;
                    }
                    cx.notify();
                }),
                cx,
            )
            .into_any_element()
        })
        .collect();
    let valid = form.valid(cx);
    let pending = form.batched().then(|| pending_list(app, form, cx));
    modal(format!("Review #{}", form.number), cx)
        .width(width(WIDE))
        .child(v_flex().children(rows))
        .child(form.body.clone())
        .children(pending)
        .footer(
            ghost_button("review-cancel", "Cancel")
                .on_click(cx.listener(|app, _, window, cx| app.close_dialog(window, cx))),
        )
        .footer(
            confirm_button(
                "review-submit",
                current.label(),
                current == ReviewEvent::RequestChanges,
            )
            .disabled(!valid)
            .on_click(cx.listener(|app, _, window, cx| app.submit_dialog(window, cx))),
        )
        .into_any_element()
}

pub fn render_merge(form: &MergeForm, cx: &mut Context<GitView>) -> AnyElement {
    let current = form.method;
    let rows: Vec<AnyElement> = form
        .methods
        .iter()
        .copied()
        .map(|m| {
            radio_row(
                SharedString::from(format!("merge-{m:?}")),
                current == Some(m),
                m.label(),
                None,
                cx.listener(move |app, _, _, cx| {
                    if let Some(DialogState::PrMerge(f)) = &mut app.dialog {
                        f.method = Some(m);
                    }
                    cx.notify();
                }),
                cx,
            )
            .into_any_element()
        })
        .collect();
    modal(format!("Merge #{} on the server?", form.number), cx)
        .child(hint(
            "The merge happens on the forge, only if nobody pushed to the branch since this view was loaded. Pull afterwards to get the result locally.",
        ))
        .when(rows.is_empty(), |m| m.child(Label::new("This project allows no merge method for you.").color(Color::Warning)))
        .child(v_flex().children(rows))
        .footer(ghost_button("merge-cancel", "Cancel").on_click(cx.listener(|app, _, window, cx| app.close_dialog(window, cx))))
        .footer(
            confirm_button("merge-confirm", "Merge", true)
                .disabled(current.is_none())
                .on_click(cx.listener(|app, _, window, cx| app.submit_dialog(window, cx))),
        )
        .into_any_element()
}
