//! AI code review of a pull request, in the spirit of a careful human
//! reviewer (and of Claude Code's `/review`): the PR's diff goes to a model
//! — or to an external ACP agent working in a checkout of the PR — in parts
//! that fit the prompt budget, with a prompt that asks for correctness bugs
//! first, then security, performance and maintainability, high-confidence
//! findings only, each on a line of the new side, as JSON. Findings are
//! checked against the diff's hunks (moved onto the nearest line when just
//! outside one, dropped otherwise) and become draft comments of the pending
//! review, marked as AI hints. Nothing is posted here.

use crate::ai::{ACP_PREFIX, MAX_PROMPT_BYTES, ask_with, pick_model};
use crate::{AppError, AppResult, AppServices, PrChanges};
use ferrumgit_domain::{AiHint, DiffLine, DraftComment, FileDiff, LineKind, RepoEntry, Severity};
use ferrumgit_forge::PrDetail;
use ferrumgit_git::CancellationToken;
use serde_json::Value;
use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Duration;

/// Answer budget of one review call (findings with suggestions are long).
pub const REVIEW_MAX_TOKENS: u32 = 8_192;
/// How long one part of a review may take.
pub const REVIEW_TIMEOUT: Duration = Duration::from_secs(300);
/// Findings at most this many lines outside a hunk are moved onto its
/// nearest line; farther ones are dropped.
pub const MOVE_WINDOW: u64 = 3;

pub const REVIEW_SYSTEM: &str = "You are a careful, senior code reviewer reviewing a pull \
request. Review only the changes shown (lines marked + or -, with their context); do not \
review code the pull request does not touch.\n\
Look, in this order of priority, for:\n\
1. Correctness bugs: wrong logic, off-by-one errors, unhandled errors or edge cases, broken \
invariants, race conditions, resource leaks, API misuse, behaviour that contradicts the \
pull request's stated intent.\n\
2. Security problems: injection, missing validation or authorization, secrets in code, \
unsafe deserialization, path traversal.\n\
3. Performance problems with real impact: needless work in hot paths, quadratic loops over \
large data, blocking calls on async or UI threads.\n\
4. Maintainability, only when it matters: misleading names, duplicated logic, missing \
tests for risky changes.\n\
Report only findings you are confident about and that a maintainer would want fixed. No \
praise, no style nits a formatter or linter would catch, no speculation about code you \
cannot see. It is fine to report nothing.\n\
Each finding must point at one line of the NEW version of a file, using the new-side line \
number shown in the diff (the second number column), on a line that appears in the diff \
(added or context, not removed). Use end_line for a range of consecutive lines in the same \
hunk. When the fix is a small, exact replacement of those lines, give the replacement code \
in `suggestion` (the full new text of lines line..end_line, no fences).\n\
Answer with JSON only, no prose and no code fences, in exactly this shape:\n\
{\"summary\": \"two or three sentences on the change and its main risks\", \
\"findings\": [{\"path\": \"src/file.rs\", \"line\": 42, \"end_line\": 44, \
\"severity\": \"blocker|major|minor|nit\", \"title\": \"short title\", \
\"body\": \"what is wrong, why it matters and how to fix it (Markdown)\", \
\"suggestion\": \"optional replacement code\"}]}\n\
Severity: blocker = must not merge (bug, data loss, security hole); major = should be \
fixed before merging; minor = worth fixing; nit = optional polish.";

/// A finding as the reviewer reported it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub path: String,
    pub line: u64,
    pub end_line: Option<u64>,
    pub severity: Severity,
    pub title: String,
    pub body: String,
    pub suggestion: Option<String>,
}

/// A reviewer's parsed answer for one part of the diff.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReviewAnswer {
    pub summary: String,
    pub findings: Vec<Finding>,
    /// Entries of `findings` that could not be read (no path or line).
    pub unreadable: usize,
}

/// Part of a diff that fits one prompt.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DiffChunk {
    pub paths: Vec<String>,
    pub text: String,
}

/// How far a review got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReviewProgress {
    /// Parts answered so far.
    pub done: usize,
    pub total: usize,
}

pub type ProgressFn = Arc<dyn Fn(ReviewProgress) + Send + Sync>;

/// The result of an AI review: hints for the pending review.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AiReview {
    /// For the review's summary.
    pub summary: String,
    /// Draft comments (AI hints, not accepted yet), most severe first.
    pub comments: Vec<DraftComment>,
    /// Findings moved onto the nearest line of a hunk.
    pub moved: usize,
    /// Findings dropped: not on a changed file, or too far from any hunk.
    pub dropped: usize,
    /// Findings that could not be read.
    pub unreadable: usize,
    /// Parts of the diff whose answer was unusable, with why.
    pub failed_parts: Vec<String>,
    /// Parts the diff was sent in.
    pub parts: usize,
    /// `provider/model` or `acp:<agent>`.
    pub reviewer: String,
}

fn number(n: Option<u32>) -> String {
    n.map_or_else(|| " ".repeat(5), |n| format!("{n:>5}"))
}

fn render_line(out: &mut String, l: &DiffLine) {
    let marker = match l.kind {
        LineKind::Added => '+',
        LineKind::Removed => '-',
        LineKind::Context => ' ',
        LineKind::NoNewline => '\\',
    };
    let _ = writeln!(
        out,
        "{} {} {marker}{}",
        number(l.old_no),
        number(l.new_no),
        l.content
    );
}

fn file_title(f: &FileDiff) -> String {
    let mut title = format!("### {}", f.path);
    if let Some(old) = &f.old_path {
        let _ = write!(title, " (renamed from {old})");
    }
    title.push('\n');
    title
}

/// Files that can be reviewed: text, with a new side.
fn reviewable(f: &FileDiff) -> bool {
    !f.binary && !f.hunks.is_empty() && f.change != ferrumgit_domain::ChangeKind::Deleted
}

/// One file's diff with old and new line numbers in front of every line,
/// so a reviewer can cite new-side lines.
#[must_use]
pub fn render_file(f: &FileDiff) -> String {
    let mut out = file_title(f);
    for h in &f.hunks {
        out.push_str(&h.header);
        out.push('\n');
        for l in &h.lines {
            render_line(&mut out, l);
        }
    }
    out
}

/// Splits the reviewable files into parts of at most about `budget` bytes:
/// whole files where they fit, else hunk by hunk (the file title repeated),
/// a single hunk larger than the budget cut with a note.
#[must_use]
pub fn chunk_diff(files: &[FileDiff], budget: usize) -> Vec<DiffChunk> {
    let budget = budget.max(256);
    // Pieces: (path, text) each within the budget.
    let mut pieces: Vec<(String, String)> = Vec::new();
    for f in files.iter().filter(|f| reviewable(f)) {
        let whole = render_file(f);
        if whole.len() <= budget {
            pieces.push((f.path.clone(), whole));
            continue;
        }
        let title = file_title(f);
        for h in &f.hunks {
            let mut text = format!("{title}{}\n", h.header);
            for (i, l) in h.lines.iter().enumerate() {
                let mut line = String::new();
                render_line(&mut line, l);
                if text.len() + line.len() > budget.saturating_sub(64) {
                    let _ = writeln!(
                        text,
                        "… ({} more lines of this hunk not shown)",
                        h.lines.len() - i
                    );
                    break;
                }
                text.push_str(&line);
            }
            pieces.push((f.path.clone(), text));
        }
    }
    let mut chunks: Vec<DiffChunk> = Vec::new();
    for (path, text) in pieces {
        match chunks.last_mut() {
            Some(c) if c.text.len() + text.len() < budget => {
                if c.paths.last() != Some(&path) {
                    c.paths.push(path);
                }
                c.text.push('\n');
                c.text.push_str(&text);
            }
            _ => chunks.push(DiffChunk {
                paths: vec![path],
                text,
            }),
        }
    }
    chunks
}

/// The prompt for one part of the diff.
#[must_use]
pub fn review_prompt(pr: &PrDetail, chunk: &DiffChunk, part: usize, parts: usize) -> String {
    let mut p = format!(
        "Review pull request #{}: \"{}\" ({} into {}).\n",
        pr.pr.number, pr.pr.title, pr.pr.head_branch, pr.pr.base_branch
    );
    let description = pr.body.trim();
    if !description.is_empty() {
        let cut: String = description.chars().take(4_000).collect();
        let _ = write!(p, "\nDescription:\n{cut}\n");
    }
    if parts > 1 {
        let _ = write!(
            p,
            "\nThe diff is long, so it comes in {parts} parts; this is part {part} ({}). \
             Review this part only.\n",
            chunk.paths.join(", ")
        );
    }
    let _ = write!(
        p,
        "\nEach diff line shows: old line number, new line number, then +, - or a space and \
         the code. Cite the NEW line number.\n\n{}",
        chunk.text
    );
    p
}

/// The JSON in a model's answer — the object, or an array when it comes
/// first; code fences and text around it are ignored.
fn json_slice(answer: &str) -> Option<&str> {
    let object = answer.find('{');
    let array = answer.find('[');
    let (open, close) = match (object, array) {
        (Some(o), Some(a)) if a < o => ('[', ']'),
        (None, Some(_)) => ('[', ']'),
        _ => ('{', '}'),
    };
    let start = answer.find(open)?;
    let end = answer.rfind(close)?;
    (end > start).then(|| &answer[start..=end])
}

fn as_line(v: &Value) -> Option<u64> {
    v.as_u64()
        .or_else(|| v.as_f64().filter(|f| *f >= 1.0).map(|f| f as u64))
        .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
        .filter(|n| *n > 0)
}

fn as_text(v: &Value) -> String {
    v.as_str().unwrap_or_default().trim().to_owned()
}

/// `a/src/x.rs`, `./src/x.rs` → `src/x.rs`.
fn clean_path(path: &str) -> String {
    let p = path.trim();
    let p = p
        .strip_prefix("b/")
        .or_else(|| p.strip_prefix("a/"))
        .unwrap_or(p);
    p.trim_start_matches("./").to_owned()
}

/// A suggestion without the fences models sometimes add.
fn clean_suggestion(s: &str) -> Option<String> {
    let mut text = s.trim_end_matches(['\n', '\r']).to_owned();
    if text.trim_start().starts_with("```") {
        let inner = text.trim_start().split_once('\n').map_or("", |(_, r)| r);
        text = inner
            .trim_end()
            .trim_end_matches("```")
            .trim_end()
            .to_owned();
    }
    (!text.trim().is_empty()).then_some(text)
}

/// Reads a reviewer's answer: `{summary, findings: [...]}` (a bare array of
/// findings is accepted too). Unreadable findings are counted, not fatal;
/// an answer without a JSON object is an error.
pub fn parse_review(answer: &str) -> Result<ReviewAnswer, String> {
    let trimmed = answer.trim();
    let value: Value = match json_slice(trimmed).map(serde_json::from_str::<Value>) {
        Some(Ok(v)) => v,
        _ => {
            let shown: String = trimmed.chars().take(120).collect();
            return Err(if trimmed.is_empty() {
                "The reviewer gave no answer.".to_owned()
            } else {
                format!("The reviewer's answer was not the JSON asked for: “{shown}”")
            });
        }
    };
    let (summary, items) = match &value {
        Value::Array(items) => (String::new(), items.clone()),
        Value::Object(map) => (
            map.get("summary").map(as_text).unwrap_or_default(),
            map.get("findings")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
        ),
        _ => return Err("The reviewer's answer was not a JSON object.".to_owned()),
    };
    let mut out = ReviewAnswer {
        summary,
        ..ReviewAnswer::default()
    };
    for item in &items {
        let path = item.get("path").map(as_text).map(|p| clean_path(&p));
        let line = item.get("line").and_then(as_line);
        let (Some(path), Some(line)) = (path.filter(|p| !p.is_empty()), line) else {
            out.unreadable += 1;
            continue;
        };
        let title = item.get("title").map(as_text).unwrap_or_default();
        let body = item.get("body").map(as_text).unwrap_or_default();
        if title.is_empty() && body.is_empty() {
            out.unreadable += 1;
            continue;
        }
        out.findings.push(Finding {
            path,
            line,
            end_line: item.get("end_line").and_then(as_line).filter(|e| *e > line),
            severity: item
                .get("severity")
                .and_then(Value::as_str)
                .and_then(Severity::parse)
                .unwrap_or(Severity::Minor),
            title,
            body,
            suggestion: item
                .get("suggestion")
                .and_then(Value::as_str)
                .and_then(clean_suggestion),
        });
    }
    Ok(out)
}

/// The comment text posted for a finding: severity and title, the
/// explanation, and a GitHub/GitLab ```suggestion block when there is one.
#[must_use]
pub fn finding_body(f: &Finding) -> String {
    let mut body = if f.title.is_empty() {
        format!("**{}**", f.severity.label())
    } else {
        format!("**{}:** {}", f.severity.label(), f.title)
    };
    if !f.body.is_empty() {
        body.push_str("\n\n");
        body.push_str(&f.body);
    }
    if let Some(s) = &f.suggestion {
        let _ = write!(body, "\n\n```suggestion\n{s}\n```");
    }
    body
}

/// Findings placed on the diff.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Placed {
    pub comments: Vec<DraftComment>,
    pub moved: usize,
    pub dropped: usize,
}

/// New-side lines (added or context) of hunk `h`: `(new, old)`.
fn new_side(f: &FileDiff, h: usize) -> Vec<(u64, Option<u64>)> {
    f.hunks[h]
        .lines
        .iter()
        .filter(|l| matches!(l.kind, LineKind::Added | LineKind::Context))
        .filter_map(|l| Some((u64::from(l.new_no?), l.old_no.map(u64::from))))
        .collect()
}

/// Puts findings on lines of the diff's new side: kept when the line is in
/// a hunk, moved onto the nearest line when it is inside a hunk's range or
/// at most [`MOVE_WINDOW`] lines outside, dropped otherwise (also when the
/// file is not in the diff). A range must stay within the line's hunk.
#[must_use]
pub fn place_findings(mut findings: Vec<Finding>, files: &[FileDiff], reviewer: &str) -> Placed {
    findings.sort_by(|a, b| (a.severity, &a.path, a.line).cmp(&(b.severity, &b.path, b.line)));
    let mut out = Placed::default();
    let mut seen: Vec<(String, u64, String)> = Vec::new();
    for f in findings {
        let Some(file) = files.iter().find(|d| d.path == f.path && reviewable(d)) else {
            out.dropped += 1;
            continue;
        };
        // The nearest new-side line, by hunk.
        let mut best: Option<(u64, usize, (u64, Option<u64>))> = None;
        for h in 0..file.hunks.len() {
            let hunk = &file.hunks[h];
            let (lo, hi) = (
                u64::from(hunk.new_start),
                u64::from(hunk.new_start) + u64::from(hunk.new_lines.max(1)) - 1,
            );
            for cand in new_side(file, h) {
                let distance = cand.0.abs_diff(f.line);
                let inside = (lo..=hi).contains(&f.line);
                if (distance <= MOVE_WINDOW || inside) && best.is_none_or(|(d, _, _)| distance < d)
                {
                    best = Some((distance, h, cand));
                }
            }
        }
        let Some((distance, hunk, (new, old))) = best else {
            out.dropped += 1;
            continue;
        };
        if distance > 0 {
            out.moved += 1;
        }
        let key = (f.path.clone(), new, f.title.clone());
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        // A range ends on a later new-side line of the same hunk; it
        // starts on the placed line.
        let end = f.end_line.and_then(|e| {
            new_side(file, hunk)
                .into_iter()
                .filter(|(n, _)| *n > new && *n <= e)
                .max_by_key(|(n, _)| *n)
        });
        let mut c = DraftComment {
            path: f.path.clone(),
            body: finding_body(&f),
            ai: Some(AiHint {
                severity: Some(f.severity),
                title: f.title.clone(),
                reviewer: reviewer.to_owned(),
            }),
            accepted: false,
            ..DraftComment::default()
        };
        match end {
            Some((end_new, end_old)) => {
                c.new_line = Some(end_new);
                c.old_line = end_old;
                c.start_new_line = Some(new);
                c.start_old_line = old;
            }
            None => {
                c.new_line = Some(new);
                c.old_line = old;
            }
        }
        out.comments.push(c);
    }
    out
}

/// Joins the parts' summaries.
fn join_summaries(summaries: Vec<String>) -> String {
    let parts: Vec<String> = summaries
        .into_iter()
        .filter(|s| !s.trim().is_empty())
        .collect();
    parts.join("\n\n")
}

/// Answers one prompt; the ACP path keeps one agent session for all parts.
enum Reviewer {
    Model {
        provider: Arc<dyn ferrumagent_core::provider::Provider>,
        model: String,
    },
    Acp(Box<crate::acp_review::AcpReviewer>),
}

impl Reviewer {
    async fn ask(&self, prompt: String, cancel: &CancellationToken) -> Result<String, String> {
        match self {
            Self::Model { provider, model } => {
                let call = ask_with(
                    provider.as_ref(),
                    model,
                    REVIEW_SYSTEM,
                    prompt,
                    REVIEW_MAX_TOKENS,
                    REVIEW_TIMEOUT,
                );
                cancel
                    .run_until_cancelled(call)
                    .await
                    .unwrap_or_else(|| Err(CANCELLED.to_owned()))
            }
            Self::Acp(agent) => agent.ask(prompt, cancel).await,
        }
    }

    async fn finish(self) {
        if let Self::Acp(agent) = self {
            agent.shutdown().await;
        }
    }
}

/// The error text of a cancelled review.
pub const CANCELLED: &str = "Review cancelled.";

impl AppServices {
    /// Reviews the pull request's changes with `reviewer` (`provider/model`,
    /// `acp:<agent>`, or `None` for the agent's default model) and returns
    /// hints for the pending review. Posts nothing. An ACP agent works in a
    /// temporary worktree of the PR head (removed afterwards) so it can read
    /// the code around the diff.
    pub async fn ai_review_pull_request(
        &self,
        entry: &RepoEntry,
        detail: &PrDetail,
        changes: &PrChanges,
        reviewer: Option<String>,
        cancel: CancellationToken,
        progress: ProgressFn,
    ) -> AppResult<AiReview> {
        let chunks = chunk_diff(&changes.files, MAX_PROMPT_BYTES);
        if chunks.is_empty() {
            return Err(AppError::Invalid(
                "This pull request has no text changes to review.".into(),
            ));
        }
        let total = chunks.len();
        progress(ReviewProgress { done: 0, total });
        let (key, reviewer, worktree) = match reviewer.as_deref() {
            Some(k) if k.starts_with(ACP_PREFIX) => {
                let agent_id = &k[ACP_PREFIX.len()..];
                let (agent, tree) = self.acp_reviewer(entry, detail, agent_id).await?;
                (k.to_owned(), agent, Some(tree))
            }
            wanted => {
                let (key, provider, model) = self.review_model(wanted).await?;
                (key, Reviewer::Model { provider, model }, None)
            }
        };
        tracing::info!(reviewer = %key, parts = total, "AI review");
        let mut summaries = Vec::new();
        let mut findings = Vec::new();
        let mut unreadable = 0;
        let mut failed_parts = Vec::new();
        let mut outcome = Ok(());
        for (i, chunk) in chunks.iter().enumerate() {
            if cancel.is_cancelled() {
                outcome = Err(AppError::Invalid(CANCELLED.into()));
                break;
            }
            let prompt = review_prompt(detail, chunk, i + 1, total);
            match reviewer.ask(prompt, &cancel).await {
                Err(e) if cancel.is_cancelled() || e == CANCELLED => {
                    outcome = Err(AppError::Invalid(CANCELLED.into()));
                    break;
                }
                // A provider error (key, network, limit) fails the review.
                Err(e) => {
                    outcome = Err(AppError::Invalid(e));
                    break;
                }
                Ok(answer) => match parse_review(&answer) {
                    Ok(a) => {
                        summaries.push(a.summary);
                        findings.extend(a.findings);
                        unreadable += a.unreadable;
                    }
                    Err(e) => failed_parts.push(format!("part {}: {e}", i + 1)),
                },
            }
            progress(ReviewProgress { done: i + 1, total });
        }
        reviewer.finish().await;
        if let Some(tree) = worktree {
            self.drop_review_worktree(entry, &tree).await;
        }
        outcome?;
        if failed_parts.len() == total {
            return Err(AppError::Invalid(failed_parts.join("; ")));
        }
        let placed = place_findings(findings, &changes.files, &key);
        Ok(AiReview {
            summary: join_summaries(summaries),
            comments: placed.comments,
            moved: placed.moved,
            dropped: placed.dropped,
            unreadable,
            failed_parts,
            parts: total,
            reviewer: key,
        })
    }

    /// The chosen (or default) model and its provider.
    async fn review_model(
        &self,
        wanted: Option<&str>,
    ) -> AppResult<(
        String,
        Arc<dyn ferrumagent_core::provider::Provider>,
        String,
    )> {
        let store = self.model_store();
        let wanted = wanted.map(str::to_owned);
        tokio::task::spawn_blocking(move || {
            let chosen = pick_model(&store, wanted.as_deref()).ok_or_else(|| {
                "No AI model is set up: add a provider key in the agent's Models and API keys."
                    .to_owned()
            })?;
            let (provider_id, model) = chosen
                .key
                .split_once('/')
                .map(|(p, m)| (p.to_owned(), m.to_owned()))
                .unwrap_or_else(|| (chosen.key.clone(), String::new()));
            let provider = store.provider(&provider_id)?;
            Ok::<_, String>((chosen.key, provider, model))
        })
        .await
        .map_err(|e| AppError::Invalid(e.to_string()))?
        .map_err(AppError::Invalid)
    }

    /// Starts ACP agent `agent_id` in a fresh worktree of the PR head.
    async fn acp_reviewer(
        &self,
        entry: &RepoEntry,
        detail: &PrDetail,
        agent_id: &str,
    ) -> AppResult<(Reviewer, std::path::PathBuf)> {
        let agent = self
            .model_store()
            .acp_agents()
            .iter()
            .find(|a| a.id == agent_id)
            .cloned()
            .ok_or_else(|| AppError::Invalid(format!("Unknown agent “{agent_id}”.")))?;
        let repo = self.repo(&entry.path).await?;
        let head = ferrumgit_forge::checkout::local_head_ref(detail.pr.number);
        let rev = if repo.rev_exists(&head).await {
            head
        } else {
            detail.pr.head_sha.clone()
        };
        let tree = std::env::temp_dir().join(format!(
            "ferrumgit-review-{}-{}",
            entry.id, detail.pr.number
        ));
        repo.add_detached_worktree(&tree, &rev).await?;
        match crate::acp_review::AcpReviewer::start(&agent, &tree).await {
            Ok(a) => Ok((Reviewer::Acp(Box::new(a)), tree)),
            Err(e) => {
                self.drop_review_worktree(entry, &tree).await;
                Err(AppError::Invalid(e))
            }
        }
    }

    async fn drop_review_worktree(&self, entry: &RepoEntry, tree: &std::path::Path) {
        match self.repo(&entry.path).await {
            Ok(repo) => {
                if let Err(e) = repo.remove_worktree(tree).await {
                    tracing::warn!(error = %e, "could not remove the review worktree");
                }
            }
            Err(e) => tracing::warn!(error = %e, "could not remove the review worktree"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrumgit_domain::Hunk;

    fn line(kind: LineKind, old: Option<u32>, new: Option<u32>, text: &str) -> DiffLine {
        DiffLine {
            kind,
            content: text.into(),
            old_no: old,
            new_no: new,
        }
    }

    /// `src/a.rs`: one hunk at new lines 10..=15 (11 and 12 added, old 11 removed).
    fn file_a() -> FileDiff {
        use LineKind::{Added, Context, Removed};
        FileDiff {
            path: "src/a.rs".into(),
            hunks: vec![
                Hunk {
                    header: "@@ -10,5 +10,6 @@ fn main()".into(),
                    old_start: 10,
                    old_lines: 5,
                    new_start: 10,
                    new_lines: 6,
                    lines: vec![
                        line(Context, Some(10), Some(10), "let a = 1;"),
                        line(Removed, Some(11), None, "let b = 2;"),
                        line(Added, None, Some(11), "let b = 3;"),
                        line(Added, None, Some(12), "let c = b;"),
                        line(Context, Some(12), Some(13), "println!();"),
                        line(Context, Some(13), Some(14), "x();"),
                        line(Context, Some(14), Some(15), "}"),
                    ],
                },
                Hunk {
                    header: "@@ -40,2 +41,3 @@".into(),
                    old_start: 40,
                    old_lines: 2,
                    new_start: 41,
                    new_lines: 3,
                    lines: vec![
                        line(Context, Some(40), Some(41), "a"),
                        line(Added, None, Some(42), "b"),
                        line(Context, Some(41), Some(43), "c"),
                    ],
                },
            ],
            additions: 3,
            deletions: 1,
            ..FileDiff::default()
        }
    }

    fn finding(path: &str, line: u64, end: Option<u64>) -> Finding {
        Finding {
            path: path.into(),
            line,
            end_line: end,
            severity: Severity::Major,
            title: "T".into(),
            body: "B".into(),
            suggestion: None,
        }
    }

    #[test]
    fn keeps_moves_and_drops_findings_by_the_hunks() {
        let files = [file_a()];
        let placed = place_findings(
            vec![
                finding("src/a.rs", 12, None), // added line: kept
                finding("src/a.rs", 17, None), // 2 past the hunk: moved to 15
                finding("src/a.rs", 30, None), // between hunks, far: dropped
                finding("src/b.rs", 1, None),  // not in the diff: dropped
                finding("src/a.rs", 13, None), // context line: kept, both numbers
            ],
            &files,
            "m/x",
        );
        let lines: Vec<(Option<u64>, Option<u64>)> = placed
            .comments
            .iter()
            .map(|c| (c.old_line, c.new_line))
            .collect();
        assert_eq!(
            lines,
            [(None, Some(12)), (Some(12), Some(13)), (Some(14), Some(15))]
        );
        assert_eq!((placed.moved, placed.dropped), (1, 2));
        let c = &placed.comments[0];
        assert!(!c.accepted, "AI findings are hints until accepted");
        assert_eq!(c.ai.as_ref().map(|a| a.reviewer.as_str()), Some("m/x"));
        assert_eq!(
            c.ai.as_ref().and_then(|a| a.severity),
            Some(Severity::Major)
        );
    }

    #[test]
    fn ranges_stay_in_one_hunk() {
        let files = [file_a()];
        let placed = place_findings(
            vec![
                finding("src/a.rs", 11, Some(13)),
                // The end is past the hunk: cut at the hunk's last line.
                finding("src/a.rs", 14, Some(42)),
            ],
            &files,
            "m",
        );
        let r = &placed.comments[0];
        assert_eq!((r.start_new_line, r.new_line), (Some(11), Some(13)));
        assert_eq!((r.start_old_line, r.old_line), (None, Some(12)));
        let cut = &placed.comments[1];
        assert_eq!((cut.start_new_line, cut.new_line), (Some(14), Some(15)));
        assert_eq!(placed.moved, 0);
    }

    #[test]
    fn a_line_on_the_removed_side_moves_to_the_new_side() {
        // Line 11 exists on the new side (added); the old 11 was removed.
        let files = [file_a()];
        let placed = place_findings(vec![finding("src/a.rs", 11, None)], &files, "m");
        assert_eq!(placed.comments[0].new_line, Some(11));
        assert_eq!(placed.comments[0].old_line, None);
    }

    #[test]
    fn parses_answers_and_tolerates_messy_output() {
        let answer = "Here you go:\n```json\n{\"summary\": \"Adds caching.\", \"findings\": [\
            {\"path\": \"b/src/a.rs\", \"line\": \"12\", \"end_line\": 11, \"severity\": \"HIGH\", \
             \"title\": \"Wrong var\", \"body\": \"Uses b.\", \"suggestion\": \"```rust\\nlet c = a;\\n```\"},\
            {\"path\": \"src/a.rs\", \"severity\": \"nit\", \"title\": \"no line\"},\
            {\"line\": 3, \"title\": \"no path\"},\
            {\"path\": \"src/a.rs\", \"line\": 14, \"severity\": \"weird\", \"body\": \"x\"}\
        ]}\n```\nThanks!";
        let a = parse_review(answer).expect("parsed");
        assert_eq!(a.summary, "Adds caching.");
        assert_eq!(a.unreadable, 2);
        assert_eq!(a.findings.len(), 2);
        let f = &a.findings[0];
        assert_eq!(
            (f.path.as_str(), f.line, f.end_line),
            ("src/a.rs", 12, None)
        );
        assert_eq!(f.severity, Severity::Major);
        assert_eq!(f.suggestion.as_deref(), Some("let c = a;"));
        assert_eq!(a.findings[1].severity, Severity::Minor, "unknown → minor");

        // A bare array works; nothing to report is fine.
        let bare = parse_review("[{\"path\":\"x\",\"line\":1,\"title\":\"t\"}]").expect("array");
        assert_eq!(bare.findings.len(), 1);
        let none = parse_review("{\"summary\":\"Fine.\",\"findings\":[]}").expect("empty");
        assert!(none.findings.is_empty());
        // Not JSON at all, truncated JSON, or nothing.
        assert!(parse_review("Looks good to me!").is_err());
        assert!(parse_review("{\"summary\": \"cut off\", \"findings\": [{\"pa").is_err());
        assert!(parse_review("   ").is_err());
    }

    #[test]
    fn finding_bodies_carry_suggestions() {
        let mut f = finding("a", 1, None);
        f.suggestion = Some("let x = 1;".into());
        let body = finding_body(&f);
        assert!(body.starts_with("**Major:** T\n\nB"), "{body}");
        assert!(body.ends_with("```suggestion\nlet x = 1;\n```"), "{body}");
    }

    #[test]
    fn chunks_by_file_then_by_hunk_within_the_budget() {
        let a = file_a();
        let text = render_file(&a);
        assert!(text.starts_with("### src/a.rs\n@@ -10,5 +10,6 @@"));
        assert!(text.contains("         11 +let b = 3;"), "{text}");
        assert!(text.contains("   11       -let b = 2;"), "{text}");

        let mut b = file_a();
        b.path = "src/b.rs".into();
        let deleted = FileDiff {
            path: "gone.rs".into(),
            change: ferrumgit_domain::ChangeKind::Deleted,
            ..file_a()
        };
        let binary = FileDiff {
            path: "logo.png".into(),
            binary: true,
            ..FileDiff::default()
        };
        let files = [a.clone(), b, deleted, binary];
        // Everything fits: one part, without deleted and binary files.
        let one = chunk_diff(&files, 100_000);
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].paths, ["src/a.rs", "src/b.rs"]);
        assert!(!one[0].text.contains("gone.rs") && !one[0].text.contains("logo.png"));
        // A budget of about one file: one part per file.
        let per_file = chunk_diff(&files, text.len() + 10);
        assert_eq!(per_file.len(), 2);
        // Smaller than a file: hunk by hunk, the title repeated.
        let per_hunk = chunk_diff(&[a], 256);
        assert!(per_hunk.len() >= 2, "{per_hunk:?}");
        assert!(per_hunk.iter().all(|c| c.text.starts_with("### src/a.rs")));
        assert!(per_hunk.iter().all(|c| c.text.len() <= 256));
        assert!(
            per_hunk
                .iter()
                .any(|c| c.text.contains("@@ -40,2 +41,3 @@"))
        );
    }

    #[test]
    fn a_huge_hunk_is_cut_with_a_note() {
        let mut big = file_a();
        big.hunks.truncate(1);
        for i in 0..200 {
            big.hunks[0].lines.push(line(
                LineKind::Added,
                None,
                Some(100 + i),
                "some fairly long line of code here",
            ));
        }
        let chunks = chunk_diff(&[big], 1_000);
        assert_eq!(chunks.len(), 1);
        assert!(chunks[0].text.len() <= 1_000);
        assert!(chunks[0].text.contains("more lines of this hunk not shown"));
    }

    #[test]
    fn prompts_name_the_part_and_the_numbering() {
        let pr = PrDetail {
            pr: ferrumgit_forge::PullRequest {
                number: 7,
                title: "Cache".into(),
                head_branch: "cache".into(),
                base_branch: "main".into(),
                ..Default::default()
            },
            body: "Adds a cache.".into(),
            ..PrDetail::default()
        };
        let chunk = DiffChunk {
            paths: vec!["src/a.rs".into()],
            text: "### src/a.rs\n".into(),
        };
        let p = review_prompt(&pr, &chunk, 2, 3);
        assert!(p.contains("#7") && p.contains("Adds a cache."));
        assert!(p.contains("part 2 (src/a.rs)") && p.contains("NEW line number"));
        assert!(!review_prompt(&pr, &chunk, 1, 1).contains("parts"));
        assert!(REVIEW_SYSTEM.contains("Correctness") && REVIEW_SYSTEM.contains("JSON only"));
    }
}
