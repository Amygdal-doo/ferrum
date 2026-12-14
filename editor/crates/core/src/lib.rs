//! FerrumIDE core: everything that does not need a window. The text
//! buffer, multi-cursor editing, undo, motions, search, syntax highlighting,
//! git line marks, the language server and debug adapter clients, AI agent
//! snapshots and diff review, the user's config / keymap / theme /
//! snippets, per-project settings and the VS Code import all live here
//! and are unit-tested without GPUI.

pub mod agents;
pub mod ai_complete;
pub mod bracket_pairs;
pub mod buffer;
pub mod cli;
pub mod commands;
pub mod completion;
pub mod config;
pub mod dap;
pub mod display;
pub mod editor;
pub mod emmet;
pub mod ext_language;
pub mod extensions;
pub mod file_tree;
pub mod files;
pub mod find;
pub mod folding;
pub mod fuzzy;
pub mod git;
pub mod git_blame;
pub mod git_hunks;
pub mod highlight;
pub mod history;
pub mod icons;
pub mod images;
pub mod inline_edit;
pub mod keymap;
pub mod keymap_edit;
pub mod language;
pub mod local_history;
pub mod lsp;
pub mod markdown;
pub mod outline;
pub mod paths;
pub mod profiles;
pub mod project_config;
pub mod project_replace;
pub mod project_search;
pub mod selection;
pub mod session;
pub mod side_diff;
pub mod snippets;
pub mod symbols;
pub mod tasks;
pub mod terminal;
pub mod text;
pub mod theme;
pub mod toml_doc;
pub mod tool_layout;
pub mod trust;
pub mod vscode_import;
pub mod wasm_grammar;
pub mod whitespace;
pub mod workspace_file;

/// The machine a project lives on (files, search, processes): see
/// `ferrumeditor_host`.
pub use ferrumeditor_host as host;
