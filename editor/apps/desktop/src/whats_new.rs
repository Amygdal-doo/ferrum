//! FerrumIDE's release notes, newest first (shown once after an update; see
//! `ferrum_ui::whats_new`). Add the next release on top before tagging it;
//! a highlight may carry a PNG (`Highlight::new(..).image(include_bytes!(..))`).

use ferrum_ui::whats_new::{Highlight, Release};

pub const RELEASES: &[Release] = &[
    Release {
        version: "0.24.0",
        date: "Dec 14",
        highlights: &[
            Highlight::new(
                "Go to Symbol",
                "⌘R lists the file's functions, types and sections; moving through the list shows each one, Escape goes back. ⌘T searches the whole project through its language servers (⌘P still finds files).",
            ),
            Highlight::new(
                "Breadcrumbs and Outline",
                "Above the editor, the file's path and the symbols around the caret; click one to pick among its neighbours. The Outline under the tree view lists the file's symbols and follows the caret. Files without a language server get them from the syntax tree.",
            ),
            Highlight::new(
                "Sticky scroll",
                "The first lines of the function, impl or class you are scrolling through stay pinned at the top; click one to jump to it. Settings › Editor turns it and the breadcrumbs off.",
            ),
        ],
        fixed: &[],
    },
    Release {
        version: "0.23.0",
        date: "Dec 4",
        highlights: &[
            Highlight::new(
                "What's new",
                "After an update FerrumIDE shows what changed, once. The app menu's What's New… shows it again.",
            ),
            Highlight::new(
                "Terminal tabs follow the program",
                "A terminal tab running Vim, htop or a build takes the program's name and colour, and a light travels round it while a command or agent works.",
            ),
            Highlight::new(
                "Activity in the terminal",
                "The terminal's Activity toggle shows the machine (CPU per core, memory, disks, network), what each terminal uses, and the tokens Claude Code, Codex, Gemini CLI and opencode used today, this week or this month.",
            ),
        ],
        fixed: &[],
    },
];
