//! FerrumGIT's release notes, newest first (shown once after an update; see
//! `ferrum_ui::whats_new`). Add the next release on top before tagging it;
//! a highlight may carry a PNG (`Highlight::new(..).image(include_bytes!(..))`).

use ferrum_ui::whats_new::{Highlight, Release};

pub const RELEASES: &[Release] = &[
    Release {
        version: "0.12.1",
        date: "Dec 15",
        highlights: &[Highlight::new(
            "An account or token per repository",
            "Repository settings → Token & forge picks which GitHub CLI account a repository uses, or saves a token for that repository only.",
        )],
        fixed: &[
            "Pull requests work for remotes that use an SSH host alias from ~/.ssh/config, like git@work.github.com",
            "With several GitHub CLI accounts on one host, pull requests use the account that can see the repository and remember it; when none can, the error names the accounts tried and how to add the right one",
        ],
    },
    Release {
        version: "0.12.0",
        date: "Dec 14",
        highlights: &[
            Highlight::new(
                "What's new",
                "After an update FerrumGIT shows what changed, once. The app menu's What's New… shows it again.",
            ),
            Highlight::new(
                "Every pull request",
                "Open, closed, merged or all, combined with Mine and Review requested; Load more pages through the whole list, and a search box filters it by title, author, branch, number or label.",
            ),
            Highlight::new(
                "Pending reviews",
                "Add to review keeps line comments (shift-click for a range) until you submit them all at once as Comment, Approve or Request changes. They survive a restart; Discard asks first.",
            ),
            Highlight::new(
                "Review with AI",
                "A model, or Claude Code, Codex or Gemini CLI reading a checkout of the pull request, reviews the diff for bugs first, then security, performance and maintainability. Findings arrive as hints on their lines, with severity and suggestions, for you to edit, accept or delete. Nothing is posted until you submit.",
            ),
        ],
        fixed: &[],
    },
];
