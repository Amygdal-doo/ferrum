//! The forge-neutral client trait and its constructor.

use crate::api::Api;
use crate::error::ForgeResult;
use crate::model::{
    MergeMethod, NewLineComment, NewPullRequest, NewReview, PrDetail, PrFilter, PrQuery,
    PullRequest, ReviewEvent,
};
use crate::remote::ForgeRepo;
use crate::{github::GitHub, gitlab::GitLab};
use async_trait::async_trait;
use ferrumgit_domain::ForgeKind;

/// A page of pull requests plus who is asking.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PrList {
    /// Login / username of the token's owner.
    pub viewer: String,
    pub prs: Vec<PullRequest>,
    /// Review / CI status was skipped for some entries to save rate limit.
    pub status_skipped: bool,
    /// The next page to ask for (from GitHub's `Link` / GitLab's
    /// `x-next-page` header); `None` on the last page.
    pub next_page: Option<u32>,
}

/// Lists enrich at most this many entries with review / CI status.
pub const STATUS_LOOKUPS: usize = 20;

#[async_trait]
pub trait Forge: Send + Sync {
    fn repo(&self) -> &ForgeRepo;

    /// Login (GitHub) / username (GitLab) of the token's owner; also validates the token.
    async fn viewer(&self) -> ForgeResult<String>;

    /// Open pull / merge requests, newest activity first (the first page).
    async fn list(&self, filter: PrFilter) -> ForgeResult<PrList> {
        self.list_page(&PrQuery {
            filter,
            ..PrQuery::default()
        })
        .await
    }

    /// One page of pull / merge requests in a state, newest activity first.
    async fn list_page(&self, query: &PrQuery) -> ForgeResult<PrList>;

    async fn detail(&self, number: u64) -> ForgeResult<PrDetail>;

    async fn create(&self, new: &NewPullRequest) -> ForgeResult<PullRequest>;

    async fn comment(&self, number: u64, body: &str) -> ForgeResult<()>;

    async fn review(&self, number: u64, event: ReviewEvent, body: &str) -> ForgeResult<()>;

    /// Starts a thread on a diff line of `pr` (its detail, as loaded).
    async fn line_comment(&self, pr: &PrDetail, comment: &NewLineComment) -> ForgeResult<()>;

    /// Replies in the review thread `thread` (a [`crate::ReviewThread::id`]).
    async fn reply(&self, number: u64, thread: &str, body: &str) -> ForgeResult<()>;

    /// Posts a whole review at once: the summary, every line comment and
    /// the verdict (GitHub: one review; GitLab: draft notes published
    /// together, then approve / unapprove).
    async fn submit_review(&self, pr: &PrDetail, review: &NewReview) -> ForgeResult<()>;

    /// Merges with `method`, only if the head is still `head_sha`.
    async fn merge(&self, number: u64, method: MergeMethod, head_sha: &str) -> ForgeResult<()>;
}

/// A client for `repo` over `api`.
#[must_use]
pub fn client(repo: ForgeRepo, api: Api) -> Box<dyn Forge> {
    match repo.kind {
        ForgeKind::GitHub => Box::new(GitHub::new(repo, api)),
        ForgeKind::GitLab => Box::new(GitLab::new(repo, api)),
    }
}

/// Validates a review before sending: GitHub and GitLab need text for
/// "comment" and "request changes".
pub(crate) fn check_review_body(event: ReviewEvent, body: &str) -> ForgeResult<()> {
    if event != ReviewEvent::Approve && body.trim().is_empty() {
        return Err(crate::ForgeError::Invalid(format!(
            "Write a comment to {}.",
            match event {
                ReviewEvent::RequestChanges => "request changes",
                _ => "comment",
            }
        )));
    }
    Ok(())
}

/// A line comment needs text and a line.
pub(crate) fn check_line_comment(c: &NewLineComment) -> ForgeResult<()> {
    check_review_body(ReviewEvent::Comment, &c.body)?;
    if c.path.is_empty() || c.anchor().is_none() {
        return Err(crate::ForgeError::Invalid(
            "Choose a line to comment on.".into(),
        ));
    }
    Ok(())
}

/// A batched review needs a summary for "request changes", and text or
/// comments for "comment"; every comment needs text and a line.
pub(crate) fn check_review(review: &NewReview) -> ForgeResult<()> {
    let bad = |m: &str| Err(crate::ForgeError::Invalid(m.to_owned()));
    if review.event == ReviewEvent::RequestChanges && review.body.trim().is_empty() {
        return bad("Write a summary to request changes.");
    }
    if review.event == ReviewEvent::Comment
        && review.body.trim().is_empty()
        && review.comments.is_empty()
    {
        return bad("Add a comment or a summary first.");
    }
    review.comments.iter().try_for_each(check_line_comment)
}

/// The page number in the `rel="next"` URL of a GitHub `Link` header.
#[must_use]
pub fn next_page_from_link(link: &str) -> Option<u32> {
    link.split(',').find_map(|part| {
        let (url, rels) = part.split_once(';')?;
        if !rels.contains("rel=\"next\"") {
            return None;
        }
        let url = url.trim().trim_start_matches('<').trim_end_matches('>');
        let query = url.split_once('?')?.1;
        query
            .split('&')
            .find_map(|kv| kv.strip_prefix("page="))
            .and_then(|n| n.parse().ok())
    })
}

pub(crate) fn check_new(new: &NewPullRequest) -> ForgeResult<()> {
    let bad = |m: &str| Err(crate::ForgeError::Invalid(m.to_owned()));
    if new.title.trim().is_empty() {
        return bad("Enter a title.");
    }
    if new.head.trim().is_empty() {
        return bad("Check out the branch to propose first (HEAD is detached).");
    }
    if new.base.trim().is_empty() {
        return bad("Choose a base branch.");
    }
    if new.head == new.base {
        return bad("The base branch must differ from the current branch.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_next_page_from_link_headers() {
        let link = "<https://api.github.com/repositories/1/pulls?state=all&per_page=50&page=3>; rel=\"next\", <https://api.github.com/repositories/1/pulls?state=all&per_page=50&page=9>; rel=\"last\"";
        assert_eq!(next_page_from_link(link), Some(3));
        let last = "<https://api.github.com/x?page=1>; rel=\"first\", <https://api.github.com/x?page=8>; rel=\"prev\"";
        assert_eq!(next_page_from_link(last), None);
        assert_eq!(next_page_from_link(""), None);
    }

    #[test]
    fn batched_reviews_need_text_where_forges_do() {
        let review = |event, body: &str, comments: Vec<NewLineComment>| NewReview {
            event,
            body: body.into(),
            comments,
        };
        let line = NewLineComment {
            path: "a.rs".into(),
            new_line: Some(3),
            body: "why?".into(),
            ..NewLineComment::default()
        };
        assert!(check_review(&review(ReviewEvent::Approve, "", vec![])).is_ok());
        assert!(check_review(&review(ReviewEvent::Comment, "", vec![])).is_err());
        assert!(check_review(&review(ReviewEvent::Comment, "", vec![line.clone()])).is_ok());
        assert!(
            check_review(&review(
                ReviewEvent::RequestChanges,
                " ",
                vec![line.clone()]
            ))
            .is_err()
        );
        let blank = NewLineComment {
            body: "  ".into(),
            ..line
        };
        assert!(check_review(&review(ReviewEvent::Approve, "", vec![blank])).is_err());
    }
}
