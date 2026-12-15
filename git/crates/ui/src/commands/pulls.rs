//! Pull / merge requests page: forge info, listing, detail, actions.

use crate::app::GitView;
use crate::components::dialogs::DialogState;
use crate::components::review::{DraftTarget, ReviewDraft};
use crate::state::{Busy, Load, Page, PrTab};
use ferrum_ui::TextInput;
use ferrumgit_application::forge::{
    MergeMethod, NewPullRequest, PrFilter, PrQuery, PrStateFilter, PullRequest, ReviewEvent,
};
use ferrumgit_domain::{RepoEntry, RepoForge, RepoId};
use gpui::{AppContext as _, Context, Window};
use std::sync::Arc;

/// Opens `url` in the default browser (http(s) only).
pub fn open_url(url: &str) {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        tracing::warn!("refusing to open a non-web URL");
        return;
    }
    super::workspace::reveal(url);
}

impl GitView {
    /// Shows the pull requests page and loads it the first time.
    pub fn open_pull_requests(&mut self, id: RepoId, cx: &mut Context<Self>) {
        self.state.update_view(id, |v| {
            v.page = Page::PullRequests;
            v.file = None;
        });
        if matches!(self.state.view(id).prs.info, Load::Idle | Load::Failed(_)) {
            self.load_forge_info(id, cx);
        }
        cx.notify();
    }

    /// Detects the forge and token state, then lists when a token exists.
    pub fn load_forge_info(&mut self, id: RepoId, cx: &mut Context<Self>) {
        let Some(entry) = self.state.entry(id) else {
            return;
        };
        self.state.update_view(id, |v| v.prs.info = Load::Loading);
        let services = self.services.clone();
        self.spawn_run(
            cx,
            async move { services.forge_info(&entry).await },
            move |app, result, cx| {
                let ready = result.as_ref().is_ok_and(|i| i.has_token);
                app.state.update_view(id, |v| {
                    v.prs.info = match result {
                        Ok(info) => Load::Ready(Arc::new(info)),
                        Err(e) => Load::Failed(e),
                    };
                });
                if ready {
                    app.load_pull_requests(id, cx);
                }
            },
        );
    }

    pub fn set_pr_filter(&mut self, id: RepoId, filter: PrFilter, cx: &mut Context<Self>) {
        self.state.update_view(id, |v| v.prs.filter = filter);
        self.load_pull_requests(id, cx);
    }

    pub fn set_pr_state(&mut self, id: RepoId, state: PrStateFilter, cx: &mut Context<Self>) {
        self.state.update_view(id, |v| v.prs.state = state);
        self.load_pull_requests(id, cx);
    }

    /// The search box: filters the loaded pull requests as you type.
    pub fn set_pr_search(&mut self, id: RepoId, text: String, cx: &mut Context<Self>) {
        self.state.update_view(id, |v| v.prs.search = text);
        cx.notify();
    }

    /// Loads the first page (replacing the list).
    pub fn load_pull_requests(&mut self, id: RepoId, cx: &mut Context<Self>) {
        let Some(entry) = self.state.entry(id) else {
            return;
        };
        let view = self.state.view(id);
        let query = PrQuery {
            filter: view.prs.filter,
            state: view.prs.state,
            page: 1,
        };
        self.state.update_view(id, |v| {
            v.prs.list = Load::Loading;
            v.prs.loading_more = false;
        });
        let services = self.services.clone();
        let asked = query.clone();
        self.spawn_run(
            cx,
            async move { services.pull_requests_page(&entry, &asked).await },
            move |app, result, cx| {
                let mut reselect = None;
                app.state.update_view(id, |v| {
                    if v.prs.filter != query.filter || v.prs.state != query.state {
                        return;
                    }
                    v.prs.list = match result {
                        Ok(list) => {
                            reselect = v
                                .prs
                                .selected
                                .filter(|n| list.prs.iter().any(|p| p.number == *n));
                            Load::Ready(Arc::new(list))
                        }
                        Err(e) => Load::Failed(e),
                    };
                });
                if let Some(n) = reselect {
                    app.select_pull_request(id, n, cx);
                }
            },
        );
    }

    /// Appends the next page ("Load more" at the end of the list).
    pub fn load_more_pull_requests(&mut self, id: RepoId, cx: &mut Context<Self>) {
        let Some(entry) = self.state.entry(id) else {
            return;
        };
        let view = self.state.view(id);
        let Some(page) = view.prs.list.ready().and_then(|l| l.next_page) else {
            return;
        };
        if view.prs.loading_more {
            return;
        }
        let query = PrQuery {
            filter: view.prs.filter,
            state: view.prs.state,
            page,
        };
        self.state.update_view(id, |v| v.prs.loading_more = true);
        let services = self.services.clone();
        let asked = query.clone();
        self.spawn_run(
            cx,
            async move { services.pull_requests_page(&entry, &asked).await },
            move |app, result, cx| {
                let mut failed = None;
                app.state.update_view(id, |v| {
                    v.prs.loading_more = false;
                    if v.prs.filter != query.filter || v.prs.state != query.state {
                        return;
                    }
                    let Some(old) = v.prs.list.ready() else {
                        return;
                    };
                    match result {
                        Ok(more) => {
                            let mut list = (**old).clone();
                            for pr in more.prs {
                                if !list.prs.iter().any(|p| p.number == pr.number) {
                                    list.prs.push(pr);
                                }
                            }
                            list.next_page = more.next_page;
                            list.status_skipped |= more.status_skipped;
                            v.prs.list = Load::Ready(Arc::new(list));
                        }
                        Err(e) => failed = Some(e),
                    }
                });
                if let Some(e) = failed {
                    app.notify(e, true, cx);
                }
            },
        );
        cx.notify();
    }

    pub fn select_pull_request(&mut self, id: RepoId, number: u64, cx: &mut Context<Self>) {
        let Some(entry) = self.state.entry(id) else {
            return;
        };
        self.state.update_view(id, |v| {
            if v.prs.selected != Some(number) {
                v.prs.changes = Load::Idle;
                v.expanded.clear();
            }
            v.prs.selected = Some(number);
            v.prs.detail = Load::Loading;
        });
        self.load_pending_review(id, number, cx);
        let services = self.services.clone();
        self.spawn_run(
            cx,
            async move { services.pull_request(&entry, number).await },
            move |app, result, cx| {
                let mut load_files = false;
                app.state.update_view(id, |v| {
                    if v.prs.selected != Some(number) {
                        return;
                    }
                    let head_changed = match (&result, v.prs.detail.ready()) {
                        (Ok(new), Some(old)) => new.pr.head_sha != old.pr.head_sha,
                        _ => true,
                    };
                    v.prs.detail = match result {
                        Ok(d) => Load::Ready(Arc::new(d)),
                        Err(e) => Load::Failed(e),
                    };
                    if head_changed {
                        v.prs.changes = Load::Idle;
                    }
                    load_files = v.prs.tab == PrTab::Files && v.prs.changes == Load::Idle;
                });
                if load_files {
                    app.load_pr_changes(id, cx);
                }
            },
        );
        cx.notify();
    }

    pub fn set_pr_tab(&mut self, id: RepoId, tab: PrTab, cx: &mut Context<Self>) {
        self.state.update_view(id, |v| v.prs.tab = tab);
        let view = self.state.view(id);
        if tab == PrTab::Files
            && view.prs.changes == Load::Idle
            && view.prs.detail.ready().is_some()
        {
            self.load_pr_changes(id, cx);
        }
        cx.notify();
    }

    fn selected_pr(&self, id: RepoId) -> Option<PullRequest> {
        self.state.view(id).prs.detail.ready().map(|d| d.pr.clone())
    }

    /// Fetches the PR head and diffs it locally against the merge base.
    pub fn load_pr_changes(&mut self, id: RepoId, cx: &mut Context<Self>) {
        let (Some(entry), Some(pr)) = (self.state.entry(id), self.selected_pr(id)) else {
            return;
        };
        let profile = self.state.profile_of(&entry);
        self.state
            .update_view(id, |v| v.prs.changes = Load::Loading);
        let services = self.services.clone();
        let number = pr.number;
        self.spawn_run(
            cx,
            async move {
                services
                    .pull_request_changes(&entry, profile.as_ref(), &pr, None)
                    .await
            },
            move |app, result, _| {
                app.state.update_view(id, |v| {
                    if v.prs.selected == Some(number) {
                        v.prs.changes = match result {
                            Ok(c) => Load::Ready(Arc::new(c)),
                            Err(e) => Load::Failed(e),
                        };
                    }
                });
            },
        );
    }

    /// Runs a forge/git job under the repository's busy indicator, then `done`.
    pub(crate) fn pr_job<F, T>(
        &mut self,
        id: RepoId,
        label: &str,
        future: F,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) where
        F: std::future::Future<Output = Result<T, ferrumgit_application::AppError>>
            + Send
            + 'static,
        T: Send + 'static,
    {
        if self.state.is_busy(id) {
            self.notify(
                "Another operation is still running in this repository",
                true,
                cx,
            );
            return;
        }
        self.state.busy.insert(
            id,
            Busy {
                label: label.to_owned(),
                cancel: None,
            },
        );
        self.spawn_run(cx, future, move |app, result, cx| {
            app.state.busy.remove(&id);
            match result {
                Ok(value) => done(app, value, cx),
                Err(e) => app.notify(e, true, cx),
            }
        });
        cx.notify();
    }

    pub fn checkout_pull_request(&mut self, id: RepoId, cx: &mut Context<Self>) {
        let (Some(entry), Some(pr)) = (self.state.entry(id), self.selected_pr(id)) else {
            return;
        };
        let profile = self.state.profile_of(&entry);
        let services = self.services.clone();
        self.pr_job(
            id,
            "Checking out pull request",
            async move {
                services
                    .checkout_pull_request(&entry, profile.as_ref(), &pr, None)
                    .await
            },
            move |app, message, cx| {
                app.notify(message, false, cx);
                app.load(id, cx);
            },
            cx,
        );
    }

    pub fn create_pull_request(&mut self, new: NewPullRequest, cx: &mut Context<Self>) {
        let Some(entry) = self.state.active_entry() else {
            return;
        };
        let id = entry.id;
        let profile = self.state.profile_of(&entry);
        let services = self.services.clone();
        self.pr_job(
            id,
            "Creating pull request",
            async move {
                services
                    .create_pull_request(&entry, profile.as_ref(), new, None)
                    .await
            },
            move |app, pr, cx| {
                app.notify(format!("Created {}", pr.web_url), false, cx);
                app.load(id, cx);
                app.state.update_view(id, |v| {
                    v.page = Page::PullRequests;
                    v.prs.filter = PrFilter::All;
                    v.prs.state = PrStateFilter::Open;
                });
                app.load_pull_requests(id, cx);
                app.select_pull_request(id, pr.number, cx);
            },
            cx,
        );
    }

    /// Plain comment (`ReviewEvent::Comment`) or a review verdict.
    pub fn submit_review(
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
        let services = self.services.clone();
        self.pr_job(
            id,
            "Sending review",
            async move {
                match event {
                    ReviewEvent::Comment => {
                        services.comment_pull_request(&entry, number, &body).await
                    }
                    _ => {
                        services
                            .review_pull_request(&entry, number, event, &body)
                            .await
                    }
                }
            },
            move |app, (), cx| {
                let msg = match event {
                    ReviewEvent::Comment => "Comment posted",
                    ReviewEvent::Approve => "Approved",
                    ReviewEvent::RequestChanges => "Changes requested",
                };
                app.notify(msg, false, cx);
                app.select_pull_request(id, number, cx);
            },
            cx,
        );
    }

    /// Opens the comment composer on a diff line or in a thread of the
    /// selected pull request (replacing any draft elsewhere).
    pub fn start_review_draft(
        &mut self,
        target: DraftTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.state.active else { return };
        let Some(number) = self.state.view(id).prs.selected else {
            return;
        };
        if self
            .review_draft
            .as_ref()
            .is_some_and(|d| d.target == target && d.number == number)
        {
            return;
        }
        let placeholder = match target {
            DraftTarget::Line(_) => {
                "Comment on this line (Markdown; shift-click another line for a range)"
            }
            DraftTarget::Reply(_) => "Reply (Markdown)",
            DraftTarget::Edit(_) => "Edit the pending comment (Markdown)",
        };
        let input = cx.new(|cx| {
            TextInput::new(window, cx)
                .placeholder(placeholder)
                .multiline(3)
        });
        let sub = cx.subscribe(&input, |_, _, _, cx| cx.notify());
        self.review_subscription = Some(sub);
        input.update(cx, |input, cx| input.focus(window, cx));
        if let DraftTarget::Edit(comment) = &target
            && let Some(c) = self.state.view(id).prs.pending.get(comment)
        {
            let body = c.body.clone();
            input.update(cx, |input, cx| input.set_text(body, cx));
        }
        self.review_draft = Some(ReviewDraft {
            repo: id,
            number,
            target,
            start: None,
            input,
            sending: false,
        });
        cx.notify();
    }

    pub fn cancel_review_draft(&mut self, cx: &mut Context<Self>) {
        self.review_draft = None;
        self.review_subscription = None;
        cx.notify();
    }

    /// Posts the draft (new thread or reply), then reloads the pull request.
    pub fn send_review_draft(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.review_draft.as_mut() else {
            return;
        };
        let body = draft.input.read(cx).text().trim().to_owned();
        if body.is_empty() || draft.sending {
            return;
        }
        let (id, number) = (draft.repo, draft.number);
        let (Some(entry), Some(detail)) = (
            self.state.entry(id),
            self.state.view(id).prs.detail.ready().cloned(),
        ) else {
            return;
        };
        draft.sending = true;
        let line = draft.line_comment(body.clone());
        let thread = match &draft.target {
            DraftTarget::Reply(t) => Some(t.clone()),
            DraftTarget::Line(_) | DraftTarget::Edit(_) => None,
        };
        let services = self.services.clone();
        self.spawn_run(
            cx,
            async move {
                match (line, thread) {
                    (Some(c), _) => {
                        services
                            .comment_pull_request_line(&entry, &detail, &c)
                            .await
                    }
                    (None, Some(t)) => {
                        services
                            .reply_pull_request_thread(&entry, number, &t, &body)
                            .await
                    }
                    (None, None) => Ok(()),
                }
            },
            move |app, result, cx| match result {
                Ok(()) => {
                    app.review_draft = None;
                    app.review_subscription = None;
                    app.notify("Comment posted", false, cx);
                    app.select_pull_request(id, number, cx);
                }
                Err(e) => {
                    if let Some(d) = app.review_draft.as_mut() {
                        d.sending = false;
                    }
                    app.notify(e, true, cx);
                }
            },
        );
        cx.notify();
    }

    pub fn merge_pull_request(&mut self, number: u64, method: MergeMethod, cx: &mut Context<Self>) {
        let Some(entry) = self.state.active_entry() else {
            return;
        };
        let id = entry.id;
        let Some(sha) = self
            .selected_pr(id)
            .filter(|p| p.number == number)
            .map(|p| p.head_sha)
        else {
            return;
        };
        let services = self.services.clone();
        self.pr_job(
            id,
            "Merging",
            async move {
                services
                    .merge_pull_request(&entry, number, method, &sha)
                    .await
            },
            move |app, (), cx| {
                app.notify("Merged on the server. Pull to get the result.", false, cx);
                app.state.update_view(id, |v| {
                    v.prs.selected = None;
                    v.prs.detail = Load::Idle;
                });
                app.load_pull_requests(id, cx);
            },
            cx,
        );
    }

    /// Token from the onboarding dialog; reloads the page on success.
    pub fn save_forge_token(
        &mut self,
        id: RepoId,
        host: String,
        token: String,
        cx: &mut Context<Self>,
    ) {
        let services = self.services.clone();
        self.spawn_run(
            cx,
            async move { services.set_forge_token(&host, &token).await },
            move |app, result, cx| match result {
                Ok(()) => {
                    app.notify("Token saved in the keychain", false, cx);
                    app.load_forge_info(id, cx);
                }
                Err(e) => app.notify(e, true, cx),
            },
        );
    }

    pub fn use_gh_cli(&mut self, id: RepoId, host: String, cx: &mut Context<Self>) {
        let services = self.services.clone();
        self.spawn_run(
            cx,
            async move { services.use_gh_cli(&host).await },
            move |app, result, cx| match result {
                Ok(()) => {
                    app.notify("Using the GitHub CLI login", false, cx);
                    app.load_forge_info(id, cx);
                }
                Err(e) => app.notify(e, true, cx),
            },
        );
    }

    pub fn clear_forge_token(&mut self, id: RepoId, host: String, cx: &mut Context<Self>) {
        let services = self.services.clone();
        self.spawn_run(
            cx,
            async move { services.clear_forge_token(&host).await },
            move |app, result, cx| match result {
                Ok(()) => {
                    app.notify("Token removed", false, cx);
                    app.state.update_view(id, |v| v.prs = Default::default());
                    app.load_forge_info(id, cx);
                }
                Err(e) => app.notify(e, true, cx),
            },
        );
    }

    /// Saves forge overrides for a repository and re-detects.
    pub fn save_repo_forge(&mut self, id: RepoId, forge: RepoForge, cx: &mut Context<Self>) {
        let Some(entry) = self.state.entry(id) else {
            return;
        };
        let services = self.services.clone();
        self.spawn_run(
            cx,
            async move { services.set_repo_forge(entry, forge).await },
            move |app, result, cx| app.repo_forge_saved(id, result, None, cx),
        );
    }

    /// Stores the updated entry and re-detects (shared by the settings actions).
    fn repo_forge_saved(
        &mut self,
        id: RepoId,
        result: Result<RepoEntry, String>,
        done: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(entry) => {
                if let Some(slot) = self.state.repos.iter_mut().find(|r| r.id == entry.id) {
                    *slot = entry;
                }
                if let Some(done) = done {
                    self.notify(done, false, cx);
                }
                self.state.update_view(id, |v| v.prs = Default::default());
                self.load_forge_info(id, cx);
            }
            Err(e) => self.notify(e, true, cx),
        }
    }

    /// Saves a token used only for this repository (or with `None` removes it).
    pub fn save_repo_token(&mut self, id: RepoId, token: Option<String>, cx: &mut Context<Self>) {
        let Some(entry) = self.state.entry(id) else {
            return;
        };
        let services = self.services.clone();
        let done = if token.is_some() {
            "Token saved for this repository"
        } else {
            "Repository token removed"
        };
        self.spawn_run(
            cx,
            async move {
                match token {
                    Some(t) => services.set_repo_token(entry, &t).await,
                    None => services.clear_repo_token(entry).await,
                }
            },
            move |app, result, cx| app.repo_forge_saved(id, result, Some(done), cx),
        );
    }

    /// Lists the GitHub CLI's accounts on `host` into the open forge dialog.
    pub fn load_gh_accounts(&mut self, host: String, cx: &mut Context<Self>) {
        let services = self.services.clone();
        self.spawn_run(
            cx,
            async move { services.gh_accounts(&host).await },
            move |app, result, cx| {
                if let Some(DialogState::ForgeSettings(f)) = &mut app.dialog {
                    f.accounts = Some(result.unwrap_or_default());
                }
                cx.notify();
            },
        );
    }
}
