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
                "Replace in files",
                "⌘⇧H opens find in files with a replace field. Every result shows its line before and after, regex groups like $1 included; replace one match, one file or everything. Open files change as one undo step each.",
            ),
            Highlight::new(
                "Coloured bracket pairs",
                "Brackets take a colour per nesting level, skipping those in strings and comments, and the indent guide of the block around the caret takes its pair's colour. Turn it off with bracket_pair_colorization = false.",
            ),
            Highlight::new(
                "Tabs you can drag",
                "Drag a tab to reorder it or onto another pane to move it there. Pin tabs with ⌘K ⇧Enter, and when the tabs don't fit, the ⌄ after them lists them all.",
            ),
            Highlight::new(
                "Move files in the tree",
                "Drag a file or folder onto a folder in the tree to move it; open tabs follow, and FerrumIDE asks before replacing anything.",
            ),
            Highlight::new(
                "A blinking caret",
                "The caret blinks, stays on while you type and stops when the window is in the background (cursor_blink = false keeps it steady).",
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
