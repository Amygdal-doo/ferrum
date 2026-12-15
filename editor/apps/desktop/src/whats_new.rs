//! FerrumIDE's release notes, newest first (shown once after an update; see
//! `ferrum_ui::whats_new`). Add the next release on top before tagging it;
//! a highlight may carry a PNG (`Highlight::new(..).image(include_bytes!(..))`).

use ferrum_ui::whats_new::{Highlight, Release};

pub const RELEASES: &[Release] = &[
    Release {
        version: "0.24.1",
        date: "Dec 15",
        highlights: &[Highlight::new(
            "Remote server included",
            "FerrumIDE now ships the small server it installs on the other machine, for Linux (x86_64 and ARM, static, so any distribution or container works, Alpine included) and macOS (Intel and Apple Silicon). Nothing to build or download: the first connection uploads the right one.",
        )],
        fixed: &[],
    },
    Release {
        version: "0.24.0",
        date: "Dec 14",
        highlights: &[
            Highlight::new(
                "Extensions with code",
                "Extensions can run code: WebAssembly in a sandbox that reaches only what you granted (the project's files, listed hosts, named programs) and stops if it runs too long or uses too much memory. Their commands run in the background; write one in Rust with the ferrumeditor-extension-api crate.",
            ),
            Highlight::new(
                "Languages from extensions",
                "Extensions can add languages: a tree-sitter grammar compiled to WebAssembly with its highlight queries, the file extensions it opens, comments and brackets (VS Code language-configuration.json works), and a language server for it if you let the extension run that program.",
            ),
            Highlight::new(
                "Multi-root workspaces",
                "Open several folders in one window: File › Add Folder to Workspace… adds one, the tree shows each under a header with its git branch, and quick open, find in files, tasks, git and language servers work across them all. Save Workspace As… keeps them in a .ferrum-workspace file; VS Code's .code-workspace files open too, from File › Open Workspace… or the command line.",
            ),
            Highlight::new(
                "Remote: SSH and Dev Containers",
                "File › Open Remote Folder (SSH)… opens a folder on any host of your ~/.ssh/config (or user@host), and Reopen in Container opens the folder's dev container. Files, the tree, search, git, language servers, terminals and tasks all run on that machine; ports forward to it. The status bar shows the connection: when it drops, files turn read-only and it reconnects by itself.",
            ),
            Highlight::new(
                "Run notebook cells",
                "Notebooks run on a Jupyter kernel (the one the notebook names, or pick one): Shift-Enter runs a cell and moves on, ⌘Enter runs it in place, and the toolbar has Run All, Interrupt, Restart and Clear Outputs with the kernel's state. Outputs are saved with the notebook.",
            ),
            Highlight::new(
                "Jupyter notebooks",
                "Open an .ipynb and its cells are editors in the notebook's language, Markdown cells render (double-click or Enter to edit) and outputs show under them: coloured text, images and errors. Add, delete, move and retype cells; saving keeps every byte you did not change.",
            ),
            Highlight::new(
                "Profiles",
                "Keep separate settings, key bindings, snippets and theme overrides for work, teaching or streaming. Each window has its own profile: Profiles: Switch… changes this window's (new windows take it too), Profiles: Switch All Windows… every window's, and the status bar names it; make profiles empty or from the current one, export and import them as .ferrum-profile files, or bring your VS Code profiles over.",
            ),
            Highlight::new(
                "Extensions",
                "Extensions: Open (⇧⌘X) browses the extension registry and installs themes, icon themes, snippets and commands, VS Code theme and snippet files included. You see what an extension may do before it is installed, and again if an update asks for more. Dev extensions load from a folder in place.",
            ),
            Highlight::new(
                "Local history, auto-save and hot exit",
                "Every save keeps a snapshot: Local History: Show lists the file's versions to open read-only and restore. auto_save saves by itself after a pause or when focus leaves, and quitting keeps unsaved files for next time.",
            ),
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
            Highlight::new(
                "Import from VS Code",
                "Application: Import from VS Code… brings your settings, key bindings, snippets and colour theme from VS Code, Cursor, VSCodium or Windsurf. Your files are backed up first, and a report shows what could not be imported. It is offered once on first launch.",
            ),
            Highlight::new(
                "Settings per project",
                "A .ferrum/editor.toml at a project's root sets tab size, wrapping, formatting, rulers and language settings for that project only (Application: Open Project Config). Without one, the matching keys of .vscode/settings.json are used.",
            ),
            Highlight::new(
                "Rulers and whitespace",
                "rulers = [80, 100] draws lines at those columns; render_whitespace = \"boundary\" or \"all\" shows spaces and tabs.",
            ),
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
            Highlight::new(
                "Make FerrumIDE your default",
                "Finder offers FerrumIDE in Open With for Markdown, text, config files and source code. Settings › Default Apps shows who opens each type and makes FerrumIDE the default for one or all of them; Restore previous gives them back.",
            ),
            Highlight::new(
                "Your terminal and editor",
                "Settings › Default Apps › Inside Ferrum picks the terminal (FerrumTerm, Ghostty, iTerm, Terminal, Warp) and editor (FerrumIDE, VS Code, Zed, Cursor) Ferrum's Open in terminal / editor buttons use.",
            ),
            Highlight::new(
                "Code index, smarter breakpoints, trusted folders",
                "Find in files' Semantic toggle (and the agent's codebase_search) ranks functions and classes from a local index. Right-click a breakpoint for a condition, hit count or log message. New folders ask to be trusted before their tasks or launch.json run.",
            ),
            Highlight::new(
                "Peek and call hierarchy",
                "⌥F12 / ⇧F12 peek a definition or the references under the line, ⌘F12 goes to the implementation, and ⌥⇧H shows who calls a function (or what it calls) in a panel.",
            ),
            Highlight::new(
                "AI Tab completions",
                "Pause while typing and the ⌘K model suggests what comes next as dimmed text at the caret: Tab takes it, ⌘→ its next word, ⌥] and ⌥[ show alternatives. The sparkles in the status bar turn it off.",
            ),
            Highlight::new(
                "Problems pane, Zen mode and Keyboard Shortcuts",
                "⇧⌘M opens every problem grouped by file, with severity and text filters. ⌘K Z hides everything but the text (Escape twice to leave). ⌘K ⌘S edits key bindings in a searchable table: record new keys, remove or reset them, and see which commands clash.",
            ),
            Highlight::new(
                "Git in the editor",
                "Who last changed the caret line shows dimmed after it (hover for the commit). Click a change marker in the gutter to see what HEAD had and revert or stage that hunk; ⌥F5 / ⇧⌥F5 step through changes; Compare with HEAD opens a side-by-side diff.",
            ),
            Highlight::new(
                "Smarter editing with language servers",
                "Expand and shrink the selection (⌃⇧⌘→ / ⌃⇧⌘←), rename an HTML or JSX tag and its partner as you type, ⌘-click links, click \"▶ Run Test\" or \"Debug\" above a Rust test, and expand Emmet abbreviations like ul>li*3 or m10 with Tab.",
            ),
            Highlight::new(
                "More context for the agent",
                "In the Agent pane @#name attaches a function or type's definition, and @docs:name a documentation page you list with Agents: Manage Docs. ⌘. on a problem offers Fix with Agent and Add to Chat. An opt-in web_search tool asks before it searches.",
            ),
            Highlight::new(
                "Background agents",
                "Agents: Background New hands a task to an agent that works in its own git worktree and branch while you keep editing. The Background Agents pane lists them by status with their log, permission prompts and diff; merge, squash or cherry-pick the result, or open a pull request.",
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
