//! Pull / merge requests: forge detection from remotes, REST calls through
//! the token [`crate::forge_auth`] picks, and the git side (PR refs, diffs,
//! checkout).

use crate::{AppError, AppResult, AppServices};
use ferrumgit_domain::{
    FileDiff, PendingReview, Profile, RepoEntry, RepoForge, RepoId, RepoOp, TokenSource,
};
use ferrumgit_forge::auth::{TokenHelp, token_help};
use ferrumgit_forge::checkout::{
    CheckoutPlan, checkout_plan, local_base_ref, local_head_ref, sanitize_branch,
};
use ferrumgit_forge::{
    ForgeError, ForgeRepo, MergeMethod, NewLineComment, NewPullRequest, NewReview, PrDetail,
    PrFilter, PrList, PrQuery, PullRequest, ReviewEvent, resolve,
};
use ferrumgit_git::CancellationToken;

/// What the pull requests panel needs to know before listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeInfo {
    pub repo: ForgeRepo,
    pub token_source: TokenSource,
    /// A token is available from the selected source.
    pub has_token: bool,
    pub help: TokenHelp,
    /// The GitHub CLI account this repository uses (chosen or remembered).
    pub account: Option<String>,
    /// This repository uses its own token from the keychain.
    pub repo_token: bool,
}

/// A pull request's changes, diffed locally against the merge base.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PrChanges {
    pub files: Vec<FileDiff>,
    pub truncated: bool,
    pub merge_base: String,
}

impl AppServices {
    /// The forge project for `entry`, from its remotes and overrides. URLs
    /// rewritten by `url.<base>.insteadOf` are tried as configured too.
    pub async fn forge_repo(&self, entry: &RepoEntry) -> AppResult<ForgeRepo> {
        let repo = self.repo(&entry.path).await?;
        let pairs: Vec<(String, String)> = repo
            .remotes()
            .await?
            .into_iter()
            .map(|r| (r.name, r.fetch_url))
            .collect();
        match resolve(&pairs, &entry.forge) {
            Err(ForgeError::NotDetected) => {
                let configured = repo.configured_remote_urls().await?;
                Ok(resolve(&configured, &entry.forge)?)
            }
            other => Ok(other?),
        }
    }

    /// Forge, token source and onboarding text for `entry`.
    pub async fn forge_info(&self, entry: &RepoEntry) -> AppResult<ForgeInfo> {
        let repo = self.forge_repo(entry).await?;
        let token_source = self.token_source(&repo.host, repo.kind).await?;
        let cred = self.forge_cred(&repo, &entry.forge).await?;
        Ok(ForgeInfo {
            help: token_help(&repo),
            repo,
            token_source,
            has_token: cred.is_some(),
            account: cred.as_ref().and_then(|c| c.via.login().map(str::to_owned)),
            repo_token: cred.is_some_and(|c| c.via == crate::forge_auth::Via::RepoToken),
        })
    }

    /// Saves per-repository forge overrides (remote, forge type, API URL,
    /// `gh` account; the own-token flag is kept as it is).
    pub async fn set_repo_forge(
        &self,
        mut entry: RepoEntry,
        forge: RepoForge,
    ) -> AppResult<RepoEntry> {
        entry.forge = RepoForge {
            remote: forge.remote.trim().to_owned(),
            kind: forge.kind,
            api_url: forge.api_url.trim().trim_end_matches('/').to_owned(),
            account: forge.account.trim().to_owned(),
            own_token: entry.forge.own_token,
        };
        if !entry.forge.api_url.is_empty()
            && !entry.forge.api_url.starts_with("https://")
            && !entry.forge.api_url.starts_with("http://")
        {
            return Err(AppError::Invalid(
                "The API URL must start with https:// (or http://).".into(),
            ));
        }
        self.store.save_repo(&entry).await?;
        Ok(entry)
    }

    pub async fn pull_requests(&self, entry: &RepoEntry, filter: PrFilter) -> AppResult<PrList> {
        self.forge_call(entry, |f| async move { f.list(filter).await })
            .await
    }

    /// One page of pull requests in a state, with the viewer's filter.
    pub async fn pull_requests_page(
        &self,
        entry: &RepoEntry,
        query: &PrQuery,
    ) -> AppResult<PrList> {
        self.forge_call(entry, |f| async move { f.list_page(query).await })
            .await
    }

    /// The pending review of pull request `number` (empty when there is none).
    pub async fn pending_review(&self, repo: RepoId, number: u64) -> AppResult<PendingReview> {
        Ok(self.store.load_pending_review(repo, number).await?)
    }

    /// Keeps a pending review across restarts (an empty one is deleted).
    pub async fn save_pending_review(
        &self,
        repo: RepoId,
        number: u64,
        review: &PendingReview,
    ) -> AppResult<()> {
        Ok(self.store.save_pending_review(repo, number, review).await?)
    }

    pub async fn discard_pending_review(&self, repo: RepoId, number: u64) -> AppResult<()> {
        Ok(self.store.delete_pending_review(repo, number).await?)
    }

    /// Submits the pending review with `event`: its summary and the
    /// accepted comments (AI hints not accepted are left out), in one go.
    /// On success the pending review is deleted; returns how many comments
    /// were posted.
    pub async fn submit_pending_review(
        &self,
        entry: &RepoEntry,
        pr: &PrDetail,
        event: ReviewEvent,
        review: &PendingReview,
    ) -> AppResult<usize> {
        let new = NewReview {
            event,
            body: review.body.trim().to_owned(),
            comments: review.accepted().map(NewLineComment::from).collect(),
        };
        let posted = new.comments.len();
        let new = &new;
        self.forge_call(entry, |f| async move { f.submit_review(pr, new).await })
            .await?;
        self.store
            .delete_pending_review(entry.id, pr.pr.number)
            .await?;
        Ok(posted)
    }

    pub async fn pull_request(&self, entry: &RepoEntry, number: u64) -> AppResult<PrDetail> {
        self.forge_call(entry, |f| async move { f.detail(number).await })
            .await
    }

    pub async fn comment_pull_request(
        &self,
        entry: &RepoEntry,
        number: u64,
        body: &str,
    ) -> AppResult<()> {
        self.forge_call(entry, |f| async move { f.comment(number, body).await })
            .await
    }

    pub async fn review_pull_request(
        &self,
        entry: &RepoEntry,
        number: u64,
        event: ReviewEvent,
        body: &str,
    ) -> AppResult<()> {
        self.forge_call(
            entry,
            |f| async move { f.review(number, event, body).await },
        )
        .await
    }

    /// Starts a review thread on a diff line of `pr`.
    pub async fn comment_pull_request_line(
        &self,
        entry: &RepoEntry,
        pr: &PrDetail,
        comment: &NewLineComment,
    ) -> AppResult<()> {
        self.forge_call(entry, |f| async move { f.line_comment(pr, comment).await })
            .await
    }

    /// Replies in a review thread.
    pub async fn reply_pull_request_thread(
        &self,
        entry: &RepoEntry,
        number: u64,
        thread: &str,
        body: &str,
    ) -> AppResult<()> {
        self.forge_call(
            entry,
            |f| async move { f.reply(number, thread, body).await },
        )
        .await
    }

    /// Merges on the forge if the head is still `head_sha`.
    pub async fn merge_pull_request(
        &self,
        entry: &RepoEntry,
        number: u64,
        method: MergeMethod,
        head_sha: &str,
    ) -> AppResult<()> {
        self.forge_call(
            entry,
            |f| async move { f.merge(number, method, head_sha).await },
        )
        .await
    }

    /// Fetches the PR head and base into `refs/ferrumgit/pr/<n>/…` and diffs
    /// the head against its merge base with the base branch.
    pub async fn pull_request_changes(
        &self,
        entry: &RepoEntry,
        profile: Option<&Profile>,
        pr: &PullRequest,
        cancel: Option<CancellationToken>,
    ) -> AppResult<PrChanges> {
        let fr = self.forge_repo(entry).await?;
        if sanitize_branch(&pr.base_branch) != pr.base_branch || pr.base_branch.is_empty() {
            return Err(AppError::Invalid(format!(
                "unsupported base branch name {:?}",
                pr.base_branch
            )));
        }
        let (head, base) = (local_head_ref(pr.number), local_base_ref(pr.number));
        let specs = [
            format!("+{}:{head}", fr.head_ref(pr.number)),
            format!("+refs/heads/{}:{base}", pr.base_branch),
        ];
        self.fetch_pr_refs(entry, profile, &fr.remote, &specs, cancel)
            .await?;
        let repo = self.repo(&entry.path).await?;
        let merge_base = repo.merge_base(&base, &head).await?;
        let (files, truncated) = repo.diff_range(&merge_base, &head).await?;
        Ok(PrChanges {
            files,
            truncated,
            merge_base,
        })
    }

    async fn fetch_pr_refs(
        &self,
        entry: &RepoEntry,
        profile: Option<&Profile>,
        remote: &str,
        specs: &[String],
        cancel: Option<CancellationToken>,
    ) -> AppResult<()> {
        let net = self.net_env(profile).await?;
        let repo = self.repo(&entry.path).await?;
        repo.fetch_refspecs(remote, specs, Some(net), cancel)
            .await
            .map_err(|e| e.with_ssh_hint().into())
    }

    /// Checks out a pull request: same-project branches are tracked under
    /// their own name, forks get `pr-<n>-<branch>` at the PR head. An
    /// existing local branch is fast-forwarded when possible. Returns a summary.
    pub async fn checkout_pull_request(
        &self,
        entry: &RepoEntry,
        profile: Option<&Profile>,
        pr: &PullRequest,
        cancel: Option<CancellationToken>,
    ) -> AppResult<String> {
        let fr = self.forge_repo(entry).await?;
        let repo = self.repo(&entry.path).await?;
        let locals: Vec<String> = repo
            .refs()
            .await?
            .into_iter()
            .filter(|r| r.is(ferrumgit_domain::RefKind::LocalBranch))
            .map(|r| r.name)
            .collect();
        let plan = checkout_plan(pr, &fr.remote, &locals);
        let head = local_head_ref(pr.number);
        let mut specs = vec![format!("+{}:{head}", fr.head_ref(pr.number))];
        if let CheckoutPlan::Track { local, .. } = &plan {
            specs.push(format!(
                "+refs/heads/{local}:refs/remotes/{}/{local}",
                fr.remote
            ));
        }
        self.fetch_pr_refs(entry, profile, &fr.remote, &specs, cancel)
            .await?;
        let (op, ff_from) = match &plan {
            CheckoutPlan::Track {
                remote_branch,
                local,
                exists: false,
            } => (
                RepoOp::CheckoutRemote {
                    remote_branch: remote_branch.clone(),
                    local: local.clone(),
                },
                None,
            ),
            CheckoutPlan::Track {
                remote_branch,
                local,
                exists: true,
            } => (RepoOp::Checkout(local.clone()), Some(remote_branch.clone())),
            CheckoutPlan::Fork {
                local,
                exists: false,
            } => (
                RepoOp::CreateBranch {
                    name: local.clone(),
                    start: Some(head.clone()),
                    checkout: true,
                },
                None,
            ),
            CheckoutPlan::Fork {
                local,
                exists: true,
            } => (RepoOp::Checkout(local.clone()), Some(head.clone())),
        };
        self.run_op(entry, profile, &op, None).await?;
        let local = plan.local().to_owned();
        if let Some(rev) = ff_from
            && let Err(e) = repo.merge_ff_only(&rev).await
        {
            tracing::debug!(error = %e, "PR branch could not be fast-forwarded");
            return Ok(format!(
                "Checked out {local}; it has diverged from the pull request, so it was not updated."
            ));
        }
        Ok(format!("Checked out {local}"))
    }

    /// Creates a pull / merge request from the current branch, pushing it
    /// first when it has no upstream or unpushed commits.
    pub async fn create_pull_request(
        &self,
        entry: &RepoEntry,
        profile: Option<&Profile>,
        mut new: NewPullRequest,
        cancel: Option<CancellationToken>,
    ) -> AppResult<PullRequest> {
        let fr = self.forge_repo(entry).await?;
        let status = self.repo(&entry.path).await?.status().await?;
        let Some(branch) = status.branch.head.clone() else {
            return Err(AppError::Invalid(
                "HEAD is detached; check out the branch to propose first.".into(),
            ));
        };
        new.head = branch;
        // Validate before pushing anything.
        if new.title.trim().is_empty() {
            return Err(AppError::Invalid("Enter a title.".into()));
        }
        if new.base.trim().is_empty() || new.base == new.head {
            return Err(AppError::Invalid(
                "Choose a base branch other than the current one.".into(),
            ));
        }
        // A token is needed anyway; fail before pushing if there is none.
        self.require_token(entry).await?;
        if status.branch.upstream.is_none() || status.branch.ahead > 0 {
            let remote = status.branch.upstream.is_none().then(|| fr.remote.clone());
            self.run_op(
                entry,
                profile,
                &RepoOp::Push {
                    remote,
                    force_with_lease: false,
                },
                cancel,
            )
            .await?;
        }
        let new = &new;
        self.forge_call(entry, |f| async move { f.create(new).await })
            .await
    }
}
