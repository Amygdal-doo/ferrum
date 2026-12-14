//! A pending pull request review: draft line comments and a summary kept
//! locally (per repository and pull request) until the user submits them
//! all at once. AI findings land here too, marked with their severity, and
//! stay hints until the user accepts or edits them.

use serde::{Deserialize, Serialize};

/// How serious an AI finding is, most serious first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Blocker,
    Major,
    Minor,
    Nit,
}

impl Severity {
    pub const ALL: [Self; 4] = [Self::Blocker, Self::Major, Self::Minor, Self::Nit];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Blocker => "Blocker",
            Self::Major => "Major",
            Self::Minor => "Minor",
            Self::Nit => "Nit",
        }
    }

    /// `blocker`, `major`, … (also `critical`/`high`/`medium`/`low`, which
    /// models sometimes answer instead).
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "blocker" | "critical" => Some(Self::Blocker),
            "major" | "high" => Some(Self::Major),
            "minor" | "medium" => Some(Self::Minor),
            "nit" | "low" | "trivial" | "info" => Some(Self::Nit),
            _ => None,
        }
    }
}

/// Where an AI hint came from.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AiHint {
    pub severity: Option<Severity>,
    pub title: String,
    /// The reviewer, e.g. `anthropic/claude-sonnet-5-5` or `acp:claude-code`.
    pub reviewer: String,
}

/// A draft comment on a line, or a range of lines, of a pull request's diff.
/// Removed lines have only `old_line`, added lines only `new_line`,
/// unchanged lines both (as in [`crate::DiffLine`]). A range starts at
/// `start_*` and ends at the line.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DraftComment {
    /// Unique within its review.
    pub id: String,
    pub path: String,
    pub old_line: Option<u64>,
    pub new_line: Option<u64>,
    pub start_old_line: Option<u64>,
    pub start_new_line: Option<u64>,
    /// Markdown.
    pub body: String,
    /// Set for AI findings.
    pub ai: Option<AiHint>,
    /// Goes out on submit. User comments are accepted when written; AI
    /// hints when the user accepts or edits them.
    pub accepted: bool,
}

impl DraftComment {
    /// Whether the comment ends on this diff line.
    #[must_use]
    pub fn is_on(&self, path: &str, old_line: Option<u64>, new_line: Option<u64>) -> bool {
        self.path == path && self.old_line == old_line && self.new_line == new_line
    }

    /// `path:12` or `path:10-12` (new side; old side for removed lines).
    #[must_use]
    pub fn location(&self) -> String {
        let end = self.new_line.or(self.old_line).unwrap_or(0);
        match self.start_new_line.or(self.start_old_line) {
            Some(start) if start != end => format!("{}:{start}-{end}", self.path),
            _ => format!("{}:{end}", self.path),
        }
    }

    #[must_use]
    pub fn is_range(&self) -> bool {
        self.start_old_line.is_some() || self.start_new_line.is_some()
    }
}

/// Everything the user prepared for one review of one pull request.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PendingReview {
    /// The review's summary (Markdown).
    pub body: String,
    pub comments: Vec<DraftComment>,
    /// The PR head the comments were written against.
    pub head_sha: String,
    /// Counter for comment ids.
    pub next_id: u64,
}

impl PendingReview {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.body.trim().is_empty() && self.comments.is_empty()
    }

    /// Adds `comment` with a fresh id and returns the id.
    pub fn add(&mut self, mut comment: DraftComment) -> String {
        self.next_id += 1;
        comment.id = format!("c{}", self.next_id);
        let id = comment.id.clone();
        self.comments.push(comment);
        id
    }

    #[must_use]
    pub fn get(&self, id: &str) -> Option<&DraftComment> {
        self.comments.iter().find(|c| c.id == id)
    }

    /// Replaces the body of comment `id` (editing accepts an AI hint).
    pub fn edit(&mut self, id: &str, body: String) -> bool {
        match self.comments.iter_mut().find(|c| c.id == id) {
            Some(c) => {
                c.body = body;
                c.accepted = true;
                true
            }
            None => false,
        }
    }

    pub fn accept(&mut self, id: &str) -> bool {
        match self.comments.iter_mut().find(|c| c.id == id) {
            Some(c) => {
                c.accepted = true;
                true
            }
            None => false,
        }
    }

    pub fn accept_all(&mut self) {
        for c in &mut self.comments {
            c.accepted = true;
        }
    }

    pub fn delete(&mut self, id: &str) -> bool {
        let before = self.comments.len();
        self.comments.retain(|c| c.id != id);
        self.comments.len() != before
    }

    /// Comments that go out on submit.
    pub fn accepted(&self) -> impl Iterator<Item = &DraftComment> {
        self.comments.iter().filter(|c| c.accepted)
    }

    /// AI hints not accepted yet (left out on submit).
    #[must_use]
    pub fn unaccepted(&self) -> usize {
        self.comments.iter().filter(|c| !c.accepted).count()
    }

    /// Drops AI hints that were not accepted (before a new AI run).
    pub fn drop_unaccepted_hints(&mut self) {
        self.comments.retain(|c| c.accepted || c.ai.is_none());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(path: &str, new: u64) -> DraftComment {
        DraftComment {
            path: path.into(),
            new_line: Some(new),
            body: "x".into(),
            accepted: true,
            ..DraftComment::default()
        }
    }

    #[test]
    fn edits_accepts_and_deletes_by_id() {
        let mut r = PendingReview::default();
        assert!(r.is_empty());
        let a = r.add(line("a.rs", 3));
        let b = r.add(DraftComment {
            accepted: false,
            ai: Some(AiHint::default()),
            ..line("b.rs", 9)
        });
        assert_ne!(a, b);
        assert_eq!(r.accepted().count(), 1);
        assert_eq!(r.unaccepted(), 1);
        assert!(r.edit(&b, "better".into()));
        assert_eq!(r.get(&b).map(|c| c.accepted), Some(true));
        assert!(r.delete(&a));
        assert!(!r.delete(&a));
        assert_eq!(r.comments.len(), 1);
        // Ids are never reused.
        let c = r.add(line("c.rs", 1));
        assert_ne!(c, a);
    }

    #[test]
    fn drops_only_unaccepted_hints() {
        let mut r = PendingReview::default();
        r.add(line("mine.rs", 1));
        let kept = r.add(DraftComment {
            ai: Some(AiHint::default()),
            ..line("kept.rs", 2)
        });
        r.add(DraftComment {
            ai: Some(AiHint::default()),
            accepted: false,
            ..line("hint.rs", 3)
        });
        r.drop_unaccepted_hints();
        let paths: Vec<&str> = r.comments.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(paths, ["mine.rs", "kept.rs"]);
        assert!(r.get(&kept).is_some());
    }

    #[test]
    fn locations_and_severities() {
        let mut c = line("src/a.rs", 12);
        assert_eq!(c.location(), "src/a.rs:12");
        c.start_new_line = Some(10);
        assert_eq!(c.location(), "src/a.rs:10-12");
        assert!(c.is_range());
        assert!(c.is_on("src/a.rs", None, Some(12)));
        assert_eq!(Severity::parse(" Critical "), Some(Severity::Blocker));
        assert_eq!(Severity::parse("nit"), Some(Severity::Nit));
        assert_eq!(Severity::parse("whatever"), None);
        assert!(Severity::Blocker < Severity::Nit);
    }

    #[test]
    fn old_records_keep_loading() {
        let r: PendingReview =
            serde_json::from_str(r#"{"comments":[{"path":"a","new_line":1}]}"#).expect("parse");
        assert_eq!(r.comments[0].path, "a");
        assert!(!r.comments[0].accepted);
        let s = serde_json::to_string(&Severity::Major).expect("ser");
        assert_eq!(s, "\"major\"");
    }
}
