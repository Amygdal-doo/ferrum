//! FerrumIDE's release notes, newest first (shown once after an update; see
//! `ferrum_ui::whats_new`). Add the next release on top before tagging it;
//! a highlight may carry a PNG (`Highlight::new(..).image(include_bytes!(..))`).

use ferrum_ui::whats_new::{Highlight, Release};

pub const RELEASES: &[Release] = &[Release {
    version: "0.23.0",
    date: "Dec 4",
    highlights: &[
        Highlight::new(
            "Local history, auto-save and hot exit",
            "Every save keeps a snapshot: Local History: Show lists the file's versions to open read-only and restore. auto_save saves by itself after a pause or when focus leaves, and quitting keeps unsaved files for next time.",
        ),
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
}];
