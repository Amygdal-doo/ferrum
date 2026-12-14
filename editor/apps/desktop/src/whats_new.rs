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
                "Inlay hints and semantic colours",
                "Parameter names and inferred types from the language server appear muted between the characters (View → Toggle Inlay Hints), and its semantic tokens colour the code over the syntax highlighting.",
            ),
            Highlight::new(
                "Lightbulb and symbol highlights",
                "A lightbulb in the gutter shows when code actions exist on the caret's line; click it for the fixes. The other uses of the symbol under the caret are highlighted.",
            ),
            Highlight::new(
                "Format selection and as you type",
                "Cmd+K Cmd+F formats the selection (or the line). Turn on format_on_type to let the server tidy a line after `;`, `}` or Enter. Edits now reach the server as small changes instead of the whole file.",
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
