//! FerrumTerm's release notes, newest first (shown once after an update;
//! see `ferrum_ui::whats_new`). Add the next release on top before tagging
//! it; a highlight may carry a PNG from `assets/whats-new/`.

use ferrum_ui::whats_new::{Highlight, Release};

pub const RELEASES: &[Release] = &[Release {
    version: "0.29.0",
    date: "Dec 4",
    highlights: &[
        Highlight::new(
            "Activity",
            "The Activity toggle in the pane header shows the machine (CPU per core, memory, disks, network), what each terminal's programs use, and how many tokens Claude Code, Codex, Gemini CLI and opencode used today, this week or this month: per model, per folder, per day, with Codex's rate limits.",
        )
        .image(include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/whats-new/activity.png"
        ))),
        Highlight::new(
            "Tabs follow the program",
            "A tab running Vim reads Vim, with Vim's icon and green, and the header takes the same colour; it goes back to the shell's name when Vim exits. The same for htop, lazygit, cargo, npm and more. The + menu opens your editor (Vim) in a new tab.",
        ),
        Highlight::new(
            "The running light",
            "While a command runs or an agent works, a light travels round its tab and sidebar row. Plain shells no longer carry a default icon.",
        ),
        Highlight::new(
            "Look settings",
            "Settings › Terminal › Look: sessions and folders marked with colour dots or letters, pane gaps (none, small, normal), and a sidebar button that hides the sidebar or folds it to a rail of your tabs.",
        ),
        Highlight::new(
            "What's new",
            "After an update FerrumTerm shows what changed, once. The app menu's What's New… shows it again.",
        ),
        Highlight::new(
            "⌘K: a command from words",
            "In the command editor ⌘K opens a prompt: describe what you want and the model of Models and API keys writes the command into the editor. Read it, change it, then press ⏎ — it never runs on its own.",
        ),
    ],
    fixed: &[],
}];
