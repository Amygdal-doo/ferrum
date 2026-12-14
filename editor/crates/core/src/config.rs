//! `~/.ferrum/editor/config.toml`: editor settings with per-language
//! overrides. Unknown keys are reported as warnings, never fatal.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::editor::EditSettings;
use crate::language::Language;
use crate::whitespace::RenderWhitespace;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub font_family: String,
    pub font_size: f32,
    /// Line height as a multiple of the font size.
    pub line_height: f32,
    pub theme: String,
    pub tab_size: usize,
    pub soft_tabs: bool,
    pub soft_wrap: bool,
    pub show_line_numbers: bool,
    pub show_indent_guides: bool,
    /// A minimap of the file at the right of the text.
    pub minimap: bool,
    /// Who last changed the caret line, dimmed after its end (git blame).
    pub inline_blame: bool,
    /// The path and the symbols at the caret above the editor.
    pub breadcrumbs: bool,
    /// The header lines of the scopes around the top line pinned at the
    /// top of the editor while scrolling.
    pub sticky_scroll: bool,
    /// Vertical lines at these columns (`[80, 100]`).
    pub rulers: Vec<usize>,
    /// Spaces and tabs drawn as marks: `none`, `boundary` or `all`.
    pub render_whitespace: RenderWhitespace,
    pub highlight_current_line: bool,
    /// Colour `()[]{}` by nesting depth and draw the guide of the pair
    /// around the caret in its colour.
    pub bracket_pair_colorization: bool,
    /// The caret blinks (steady while typing and while the window is in
    /// the background).
    pub cursor_blink: bool,
    pub auto_close_brackets: bool,
    pub auto_indent: bool,
    pub trim_trailing_whitespace: bool,
    pub ensure_final_newline: bool,
    pub scroll_past_end: bool,
    pub restore_session: bool,
    /// Ask before reloading a file that changed on disk while it has
    /// unsaved edits (clean files always reload silently).
    pub confirm_reload_dirty: bool,
    /// Ask before trusting a newly opened folder: until it is trusted, its
    /// tasks, `.vscode/launch.json` and language server installs don't run.
    pub workspace_trust: bool,
    // Files: auto-save, hot exit and local history.
    /// When to save edited files by themselves (never untitled ones).
    pub auto_save: AutoSave,
    /// Pause after the last edit before `after_delay` saves.
    pub auto_save_delay_ms: u64,
    /// Quitting keeps unsaved buffers (untitled ones too) for the next
    /// launch instead of asking to save them.
    pub hot_exit: bool,
    /// Keep a snapshot of every saved file ("Local History: Show").
    pub local_history: bool,
    /// Snapshots kept per file.
    pub local_history_max_entries: usize,
    /// Icon theme for the tree view, tabs and finders (`ferrum` = built-in).
    pub icon_theme: String,
    pub show_file_icons: bool,
    /// Shell for the integrated terminal; empty = `$SHELL` as a login shell.
    pub terminal_shell: String,
    /// Suggest completions while typing (language server results plus
    /// words from open files). Ctrl+Space always asks.
    pub autocomplete: bool,
    /// AI Tab completions (ghost text from the ⌘K model after a pause in
    /// typing). Unset: on when that model has an API key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ai_completion: Option<bool>,
    /// Pause in typing, in milliseconds, before asking for an AI completion.
    pub ai_completion_delay_ms: u64,
    /// Format with the language server when saving (`core:save`): on by
    /// default for Rust, Go, TypeScript and JavaScript when the server can
    /// format; `false` turns it off everywhere, `[languages.<id>]
    /// format_on_save` decides per language.
    pub format_on_save: bool,
    /// Typing in an HTML / JSX tag name renames its matching tag (when the
    /// language server offers linked editing).
    pub linked_editing: bool,
    /// Code lenses from the language server ("▶ Run Test", "3 references")
    /// as small rows above the lines they belong to.
    pub code_lens: bool,
    /// Format with the language server as you type its trigger
    /// characters (`}`, `;`, Enter…), when it offers that.
    pub format_on_type: bool,
    /// Parameter names and inferred types from the language server, drawn
    /// muted between the characters ("Editor: Toggle Inlay Hints").
    pub inlay_hints: bool,
    /// Colours from the language server's semantic tokens over the
    /// tree-sitter ones.
    pub semantic_highlighting: bool,
    pub languages: BTreeMap<String, LanguageConfig>,
    pub lsp: LspConfig,
    /// `[[agents]]`: AI coding agents besides (or overriding) the built-in
    /// `claude`, `codex` and `gemini` presets.
    pub agents: Vec<AgentConfig>,
    /// Seconds without output after which a running agent shows as
    /// "waiting for input".
    pub agent_idle_seconds: u64,
    /// Zen mode (⌘K Z) hides the line numbers too.
    pub zen_hide_line_numbers: bool,
    /// Zen mode centres the text in a column of readable width.
    pub zen_center_layout: bool,
}

/// `auto_save`: when edited files save by themselves.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutoSave {
    #[default]
    Off,
    /// `auto_save_delay_ms` after the last edit.
    AfterDelay,
    /// When the editor loses focus (or the window does).
    OnFocusChange,
    /// When the window loses focus.
    OnWindowChange,
}

/// One `[[agents]]` entry. A `name` that matches a built-in preset
/// (`claude`, `codex`, `gemini`) changes that preset (e.g. adds `env`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentConfig {
    pub name: String,
    /// Program name (looked up on PATH) or path; default: `name`.
    pub command: Option<String>,
    pub args: Option<Vec<String>>,
    /// Extra environment, e.g. API keys. Never logged or shown.
    pub env: SecretEnv,
    /// How a starting prompt is passed: `"positional"`, a flag such as
    /// `"--message"`, or absent (not supported).
    pub prompt: Option<String>,
    /// Shown when the program is missing, e.g. `pipx install aider-chat`.
    pub install: Option<String>,
    pub enabled: Option<bool>,
}

/// Environment variables whose values are secrets: `Debug` prints the
/// names only, so they never end up in logs or panic messages.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SecretEnv(pub BTreeMap<String, String>);

impl std::fmt::Debug for SecretEnv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_map()
            .entries(self.0.keys().map(|k| (k, "••••")))
            .finish()
    }
}

/// `[lsp]`: language servers for completions, problems and go to
/// definition, with per-server overrides in `[lsp.<id>]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LspConfig {
    pub enabled: bool,
    /// Install a missing server when a file needs it.
    pub auto_install: bool,
    #[serde(flatten)]
    pub servers: BTreeMap<String, LspServerConfig>,
}

impl Default for LspConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            auto_install: true,
            servers: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LspServerConfig {
    pub enabled: Option<bool>,
    /// Program name (looked up on PATH) or path.
    pub command: Option<String>,
    pub args: Option<Vec<String>>,
    /// Sent as `initializationOptions`.
    pub initialization_options: Option<toml::Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LanguageConfig {
    pub tab_size: Option<usize>,
    pub soft_tabs: Option<bool>,
    pub soft_wrap: Option<bool>,
    pub format_on_save: Option<bool>,
    pub rulers: Option<Vec<usize>>,
    pub trim_trailing_whitespace: Option<bool>,
    pub ensure_final_newline: Option<bool>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            font_family: ".ZedMono".into(),
            font_size: 13.0,
            line_height: 1.5,
            theme: "ferrum-dark".into(),
            tab_size: 4,
            soft_tabs: true,
            soft_wrap: false,
            show_line_numbers: true,
            show_indent_guides: true,
            minimap: true,
            inline_blame: true,
            breadcrumbs: true,
            sticky_scroll: true,
            rulers: Vec::new(),
            render_whitespace: RenderWhitespace::None,
            highlight_current_line: true,
            bracket_pair_colorization: true,
            cursor_blink: true,
            auto_close_brackets: true,
            auto_indent: true,
            trim_trailing_whitespace: false,
            ensure_final_newline: false,
            scroll_past_end: true,
            restore_session: true,
            confirm_reload_dirty: true,
            workspace_trust: true,
            auto_save: AutoSave::Off,
            auto_save_delay_ms: 1000,
            hot_exit: true,
            local_history: true,
            local_history_max_entries: 50,
            icon_theme: crate::icons::BUILTIN_ICON_THEME.into(),
            show_file_icons: true,
            terminal_shell: String::new(),
            autocomplete: true,
            ai_completion: None,
            ai_completion_delay_ms: crate::ai_complete::DEFAULT_DELAY_MS,
            format_on_save: true,
            linked_editing: true,
            code_lens: true,
            format_on_type: false,
            inlay_hints: true,
            semantic_highlighting: true,
            languages: BTreeMap::new(),
            lsp: LspConfig::default(),
            agents: Vec::new(),
            agent_idle_seconds: 5,
            zen_hide_line_numbers: true,
            zen_center_layout: true,
        }
    }
}

const KNOWN_KEYS: &[&str] = &[
    "font_family",
    "font_size",
    "line_height",
    "theme",
    "tab_size",
    "soft_tabs",
    "soft_wrap",
    "show_line_numbers",
    "show_indent_guides",
    "minimap",
    "inline_blame",
    "breadcrumbs",
    "sticky_scroll",
    "rulers",
    "render_whitespace",
    "highlight_current_line",
    "bracket_pair_colorization",
    "cursor_blink",
    "auto_close_brackets",
    "auto_indent",
    "trim_trailing_whitespace",
    "ensure_final_newline",
    "scroll_past_end",
    "restore_session",
    "confirm_reload_dirty",
    "workspace_trust",
    "auto_save",
    "auto_save_delay_ms",
    "hot_exit",
    "local_history",
    "local_history_max_entries",
    "icon_theme",
    "show_file_icons",
    "terminal_shell",
    "autocomplete",
    "ai_completion",
    "ai_completion_delay_ms",
    "format_on_save",
    "linked_editing",
    "code_lens",
    "format_on_type",
    "inlay_hints",
    "semantic_highlighting",
    "languages",
    "lsp",
    "agents",
    "agent_idle_seconds",
    "zen_hide_line_numbers",
    "zen_center_layout",
];

impl Config {
    /// Parses and validates; returns the config plus warnings. Values out of
    /// range are clamped (with a warning).
    pub fn parse(source: &str) -> Result<(Self, Vec<String>), String> {
        let table: toml::Table = toml::from_str(source).map_err(|e| e.message().to_string())?;
        let mut warnings: Vec<String> = table
            .keys()
            .filter(|k| !KNOWN_KEYS.contains(&k.as_str()))
            .map(|k| format!("unknown setting `{k}`"))
            .collect();
        let mut config: Config = toml::Value::Table(table)
            .try_into()
            .map_err(|e: toml::de::Error| e.message().to_string())?;
        warnings.extend(config.check());
        Ok((config, warnings))
    }

    /// Warnings for values that parse but make no sense; values out of
    /// range are clamped.
    pub(crate) fn check(&mut self) -> Vec<String> {
        let config = self;
        let mut warnings = Vec::new();
        for language in config.languages.keys() {
            if Language::from_id(language).is_none() {
                warnings.push(format!("unknown language `{language}` in [languages]"));
            }
        }
        for id in config.lsp.servers.keys() {
            if crate::lsp::servers::server_by_id(id).is_none() {
                warnings.push(format!(
                    "unknown language server `{id}` in [lsp] (ids: {})",
                    crate::lsp::servers::SERVERS
                        .iter()
                        .map(|s| s.id)
                        .collect::<Vec<_>>()
                        .join(" ")
                ));
            }
        }
        for (i, agent) in config.agents.iter().enumerate() {
            if agent.name.trim().is_empty() {
                warnings.push(format!("[[agents]] entry {} has no `name`", i + 1));
            }
        }
        if config.agent_idle_seconds == 0 {
            warnings.push("agent_idle_seconds must be at least 1".to_string());
            config.agent_idle_seconds = 1;
        }
        if !(100..=600_000).contains(&config.auto_save_delay_ms) {
            warnings.push(format!(
                "auto_save_delay_ms {} out of range 100–600000",
                config.auto_save_delay_ms
            ));
            config.auto_save_delay_ms = config.auto_save_delay_ms.clamp(100, 600_000);
        }
        if !(1..=1000).contains(&config.local_history_max_entries) {
            warnings.push(format!(
                "local_history_max_entries {} out of range 1–1000",
                config.local_history_max_entries
            ));
            config.local_history_max_entries = config.local_history_max_entries.clamp(1, 1000);
        }
        if !(50..=5_000).contains(&config.ai_completion_delay_ms) {
            warnings.push(format!(
                "ai_completion_delay_ms {} out of range 50–5000",
                config.ai_completion_delay_ms
            ));
            config.ai_completion_delay_ms = config.ai_completion_delay_ms.clamp(50, 5_000);
        }
        if !(6.0..=72.0).contains(&config.font_size) {
            warnings.push(format!("font_size {} out of range 6–72", config.font_size));
            config.font_size = config.font_size.clamp(6.0, 72.0);
        }
        if !(1.0..=3.0).contains(&config.line_height) {
            warnings.push(format!(
                "line_height {} out of range 1–3",
                config.line_height
            ));
            config.line_height = config.line_height.clamp(1.0, 3.0);
        }
        if !(1..=16).contains(&config.tab_size) {
            warnings.push(format!("tab_size {} out of range 1–16", config.tab_size));
            config.tab_size = config.tab_size.clamp(1, 16);
        }
        let rulers = config.rulers.iter_mut().chain(
            config
                .languages
                .values_mut()
                .flat_map(|l| l.rulers.iter_mut().flatten()),
        );
        for column in rulers {
            if !(1..=1000).contains(column) {
                warnings.push(format!("ruler {column} out of range 1–1000"));
                *column = (*column).clamp(1, 1000);
            }
        }
        warnings
    }

    fn language(&self, language: Language) -> Option<&LanguageConfig> {
        self.languages
            .iter()
            .find(|(k, _)| Language::from_id(k) == Some(language))
            .map(|(_, v)| v)
    }

    /// Whether saving formats `language` (when its server can format).
    pub fn format_on_save_for(&self, language: Language) -> bool {
        if !self.format_on_save {
            return false;
        }
        self.language(language)
            .and_then(|l| l.format_on_save)
            .unwrap_or(matches!(
                language,
                Language::Rust
                    | Language::Go
                    | Language::TypeScript
                    | Language::Tsx
                    | Language::JavaScript
            ))
    }

    pub fn soft_wrap_for(&self, language: Language) -> bool {
        self.language(language)
            .and_then(|l| l.soft_wrap)
            .unwrap_or(self.soft_wrap)
    }

    /// Ruler columns for `language` (sorted, without repeats).
    pub fn rulers_for(&self, language: Language) -> Vec<usize> {
        let mut rulers = self
            .language(language)
            .and_then(|l| l.rulers.clone())
            .unwrap_or_else(|| self.rulers.clone());
        rulers.sort_unstable();
        rulers.dedup();
        rulers
    }

    pub fn trim_trailing_whitespace_for(&self, language: Language) -> bool {
        self.language(language)
            .and_then(|l| l.trim_trailing_whitespace)
            .unwrap_or(self.trim_trailing_whitespace)
    }

    pub fn ensure_final_newline_for(&self, language: Language) -> bool {
        self.language(language)
            .and_then(|l| l.ensure_final_newline)
            .unwrap_or(self.ensure_final_newline)
    }

    /// Editing settings for a buffer in `language`.
    pub fn edit_settings(&self, language: Language) -> EditSettings {
        let lang = self.language(language);
        EditSettings {
            tab_size: lang
                .and_then(|l| l.tab_size)
                .unwrap_or(self.tab_size)
                .clamp(1, 16),
            soft_tabs: lang.and_then(|l| l.soft_tabs).unwrap_or(self.soft_tabs),
            auto_close: self.auto_close_brackets,
            auto_indent: self.auto_indent,
        }
    }
}

/// Default `config.toml` written on first launch.
pub const DEFAULT_CONFIG_TOML: &str = r#"# FerrumIDE settings. Changes apply as soon as you save this file.
# Run "Application: Open Keymap" / "Open Snippets" / "Open Theme" from the
# command palette (Cmd+Shift+P) to customise the rest.

font_family = ".ZedMono"     # any installed monospace font, e.g. "Menlo"
font_size = 13
line_height = 1.5            # multiple of font_size
theme = "ferrum-dark"        # "ferrum-light", or any theme in themes/ ("Theme: Select")
icon_theme = "ferrum"        # built-in icons, or a folder in icon-themes/
show_file_icons = true
terminal_shell = ""          # empty: your login shell ($SHELL)
autocomplete = true          # suggestions while typing; Ctrl+Space always works
# ai_completion = true       # AI Tab completions; unset: on when the ⌘K model has a key
ai_completion_delay_ms = 300 # pause in typing before an AI completion is asked for
format_on_save = true        # Rust, Go, TS/JS by default (if the server formats); per language below
linked_editing = true        # typing in an HTML / JSX tag renames its closing tag
code_lens = true             # "▶ Run Test", "Debug", "3 references" above functions
format_on_type = false       # let the language server format after `}`, `;`, Enter…
inlay_hints = true           # parameter names / types from the language server ("Editor: Toggle Inlay Hints")
semantic_highlighting = true # language server colours over tree-sitter's

tab_size = 4
soft_tabs = true             # insert spaces for Tab
soft_wrap = false
show_line_numbers = true
show_indent_guides = true
minimap = true               # a map of the file at the right ("Editor: Toggle Minimap")
inline_blame = true          # author, date and summary of the caret line's last commit
breadcrumbs = true           # path and symbols at the caret above the editor
sticky_scroll = true         # pin the enclosing scopes' first lines while scrolling
rulers = []                  # vertical lines at these columns, e.g. [80, 100]
render_whitespace = "none"   # "boundary" (all but single spaces between words) or "all"
highlight_current_line = true
bracket_pair_colorization = true  # ()[]{} coloured by depth, the caret's pair guide in its colour
cursor_blink = true
auto_close_brackets = true
auto_indent = true
trim_trailing_whitespace = false
ensure_final_newline = false
scroll_past_end = true
restore_session = true
confirm_reload_dirty = true
workspace_trust = true       # ask before running a new folder's tasks / launch.json / server installs

# Files
auto_save = "off"            # "after_delay", "on_focus_change", "on_window_change"
auto_save_delay_ms = 1000    # pause after the last edit for "after_delay"
hot_exit = true              # quit without asking; unsaved files come back next launch
local_history = true         # a snapshot of every save ("Local History: Show")
local_history_max_entries = 50

# Zen mode (Cmd+K Z; Escape twice leaves it) hides the panes, tabs, status
# bar and minimap.
zen_hide_line_numbers = true
zen_center_layout = true     # the text in a centred column

# Per-language overrides (ids: rust javascript typescript tsx json toml yaml
# markdown python go html css shell text). Keys: tab_size, soft_tabs,
# soft_wrap, format_on_save, rulers, trim_trailing_whitespace,
# ensure_final_newline.
#
# A project can override these (and the [languages] / [lsp] sections) in
# .ferrum/editor.toml at its root ("Application: Open Project Config"); a
# project without one uses the matching keys of .vscode/settings.json.
[languages.markdown]
soft_wrap = true

[languages.go]
soft_tabs = false

[languages.yaml]
tab_size = 2

# Language servers give completions, problems (errors and warnings) and go
# to definition (F12 or Cmd+click). A missing one is installed the first time
# you open a file that needs it (into servers/ next to this file; Node.js or Go
# are downloaded too when you don't have them). Servers you installed yourself
# are used first.
# Server ids: rust typescript python go json css html toml yaml shell.
[lsp]
enabled = true
auto_install = true

# [lsp.python]
# command = "pylsp"          # program on PATH, or a full path
# args = []

# AI coding agents (Agents panel, Cmd+Alt+A): claude, codex and gemini are
# built in. Add your own, or give a built-in an API key (values are never
# shown or logged; you can also keep using each CLI's own login).
# [[agents]]
# name = "aider"
# command = "aider"
# args = ["--no-auto-commits"]
# prompt = "--message"       # "positional", a flag, or leave out
# env = { OPENAI_API_KEY = "sk-…" }
"#;

/// Sets top-level `key` to the string `value` in a config document,
/// keeping comments and layout (see [`set_value`]).
pub fn set_string_value(source: &str, key: &str, value: &str) -> String {
    set_value(source, key, &toml::Value::String(value.to_string()))
}

/// Sets top-level `key` to `true` / `false` (see [`set_value`]).
pub fn set_bool_value(source: &str, key: &str, value: bool) -> String {
    set_value(source, key, &toml::Value::Boolean(value))
}

/// Sets top-level `key` to `value` in a config document, keeping comments
/// and layout: the first `key = …` line before any table is rewritten (its
/// trailing comment kept), otherwise the line is added before the first
/// table.
pub fn set_value(source: &str, key: &str, value: &toml::Value) -> String {
    let quoted = value.to_string();
    let mut lines: Vec<String> = source.lines().map(str::to_string).collect();
    let first_table = lines
        .iter()
        .position(|l| l.trim_start().starts_with('['))
        .unwrap_or(lines.len());
    let existing = lines[..first_table].iter().position(|line| {
        let trimmed = line.trim_start();
        trimmed
            .strip_prefix(key)
            .is_some_and(|rest| rest.trim_start().starts_with('='))
    });
    match existing {
        Some(index) => {
            let line = &lines[index];
            let comment = line
                .find(" #")
                .filter(|at| line[..*at].matches('"').count().is_multiple_of(2))
                .map(|at| line[at..].to_string())
                .unwrap_or_default();
            let new_line = format!("{key} = {quoted}");
            let width = line.find(" #").map_or(0, |at| at.max(new_line.len()));
            lines[index] = if comment.is_empty() {
                new_line
            } else {
                format!("{new_line:<width$}{comment}")
            };
        }
        None => {
            let mut at = first_table;
            while at > 0 && lines[at - 1].trim().is_empty() {
                at -= 1;
            }
            lines.insert(at, format!("{key} = {quoted}"));
        }
    }
    let mut out = lines.join("\n");
    if source.ends_with('\n') || source.is_empty() {
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_file_parses_without_warnings() {
        let (config, warnings) = Config::parse(DEFAULT_CONFIG_TOML).expect("valid");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(config.font_size, 13.0);
        assert!(config.soft_wrap_for(Language::Markdown));
        assert!(!config.soft_wrap_for(Language::Rust));
        assert!(!config.edit_settings(Language::Go).soft_tabs);
        assert_eq!(config.edit_settings(Language::Yaml).tab_size, 2);
        assert_eq!(config.edit_settings(Language::Rust).tab_size, 4);
    }

    #[test]
    fn empty_file_gives_defaults() {
        let (config, warnings) = Config::parse("").expect("valid");
        assert_eq!(config, Config::default());
        assert!(warnings.is_empty());
    }

    #[test]
    fn bracket_colours_and_cursor_blink_turn_off() {
        assert!(Config::default().bracket_pair_colorization && Config::default().cursor_blink);
        let (config, warnings) =
            Config::parse("bracket_pair_colorization = false\ncursor_blink = false\n")
                .expect("valid");
        assert!(warnings.is_empty());
        assert!(!config.bracket_pair_colorization && !config.cursor_blink);
    }

    #[test]
    fn unknown_keys_and_ranges_warn() {
        let (config, warnings) = Config::parse(
            "tab_size = 99\nfont_size = 2\nwat = 1\n[languages.klingon]\ntab_size = 2",
        )
        .expect("valid");
        assert_eq!(config.tab_size, 16);
        assert_eq!(config.font_size, 6.0);
        assert_eq!(warnings.len(), 4);
    }

    #[test]
    fn zen_keys_parse() {
        let config = Config::default();
        assert!(config.zen_hide_line_numbers && config.zen_center_layout);
        let (config, warnings) =
            Config::parse("zen_hide_line_numbers = false\nzen_center_layout = false")
                .expect("valid");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(!config.zen_hide_line_numbers && !config.zen_center_layout);
    }

    #[test]
    fn type_errors_are_fatal() {
        assert!(Config::parse("tab_size = \"four\"").is_err());
        assert!(Config::parse("this is not toml").is_err());
    }

    #[test]
    fn format_on_save_defaults_and_overrides() {
        let config = Config::default();
        assert!(config.format_on_save_for(Language::Rust));
        assert!(config.format_on_save_for(Language::Tsx));
        assert!(!config.format_on_save_for(Language::Python));
        let (config, warnings) = Config::parse(
            "[languages.python]\nformat_on_save = true\n[languages.go]\nformat_on_save = false",
        )
        .expect("valid");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(config.format_on_save_for(Language::Python));
        assert!(!config.format_on_save_for(Language::Go));
        assert!(config.format_on_save_for(Language::Rust));
        let (off, _) = Config::parse("format_on_save = false").expect("valid");
        assert!(!off.format_on_save_for(Language::Rust));
        let (default, warnings) = Config::parse(DEFAULT_CONFIG_TOML).expect("valid");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(default.format_on_save);
    }

    #[test]
    fn lsp_overrides_parse_and_unknown_ids_warn() {
        let (config, warnings) = Config::parse(
            "[lsp]\nenabled = false\n[lsp.python]\ncommand = \"pylsp\"\nargs = [\"-v\"]\n[lsp.rust.initialization_options]\ncheck = { command = \"clippy\" }\n[lsp.cobol]\nenabled = true",
        )
        .expect("valid");
        assert!(!config.lsp.enabled);
        let python = &config.lsp.servers["python"];
        assert_eq!(python.command.as_deref(), Some("pylsp"));
        assert_eq!(python.args.as_deref(), Some(&["-v".to_string()][..]));
        assert!(config.lsp.servers["rust"].initialization_options.is_some());
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("cobol"));
        assert!(Config::default().lsp.enabled);
        assert!(Config::default().autocomplete);
        let defaults = Config::default();
        assert!(defaults.inlay_hints && defaults.semantic_highlighting && !defaults.format_on_type);
        let (off, warnings) = Config::parse(
            "inlay_hints = false\nsemantic_highlighting = false\nformat_on_type = true",
        )
        .expect("valid");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(!off.inlay_hints && !off.semantic_highlighting && off.format_on_type);
    }

    #[test]
    fn agents_parse_and_secrets_stay_hidden() {
        let (config, warnings) = Config::parse(
            "agent_idle_seconds = 9\n[[agents]]\nname = \"aider\"\ncommand = \"aider\"\nargs = [\"--no-auto-commits\"]\nenv = { OPENAI_API_KEY = \"sk-secret-123\" }\n[[agents]]\nname = \"\"",
        )
        .expect("valid");
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(config.agent_idle_seconds, 9);
        let aider = &config.agents[0];
        assert_eq!(
            aider.args.as_deref(),
            Some(&["--no-auto-commits".to_string()][..])
        );
        assert_eq!(aider.env.0["OPENAI_API_KEY"], "sk-secret-123");
        let debug = format!("{config:?}");
        assert!(debug.contains("OPENAI_API_KEY") && !debug.contains("sk-secret"));
        assert!(Config::default().agents.is_empty());
    }

    #[test]
    fn language_aliases_resolve() {
        let (config, _) = Config::parse("[languages.py]\ntab_size = 2").expect("valid");
        assert_eq!(config.edit_settings(Language::Python).tab_size, 2);
    }

    #[test]
    fn set_string_value_keeps_comments() {
        let doc = set_string_value(DEFAULT_CONFIG_TOML, "theme", "Night Owl");
        let (config, warnings) = Config::parse(&doc).expect("valid");
        assert!(warnings.is_empty());
        assert_eq!(config.theme, "Night Owl");
        let line = doc
            .lines()
            .find(|l| l.starts_with("theme ="))
            .expect("theme line");
        assert!(line.starts_with("theme = \"Night Owl\" ") && line.contains("# \"ferrum-light\""));
        assert!(doc.contains("[languages.markdown]"));
        let added = set_string_value(
            "tab_size = 2\n\n[languages.go]\nsoft_tabs = false\n",
            "icon_theme",
            "mono",
        );
        assert_eq!(
            added,
            "tab_size = 2\nicon_theme = \"mono\"\n\n[languages.go]\nsoft_tabs = false\n"
        );
        let (config, _) = Config::parse(&added).expect("valid");
        assert_eq!(config.icon_theme, "mono");
        assert_eq!(config.languages.len(), 1);
        assert_eq!(set_string_value("", "theme", "x"), "theme = \"x\"\n");
        let wrapped = set_bool_value(DEFAULT_CONFIG_TOML, "soft_wrap", true);
        let (config, warnings) = Config::parse(&wrapped).expect("valid");
        assert!(warnings.is_empty() && config.soft_wrap);
        assert!(wrapped.contains("minimap = true               # a map of the file"));
    }

    #[test]
    fn files_settings_parse_and_clamp() {
        let config = Config::default();
        assert_eq!(config.auto_save, AutoSave::Off);
        assert_eq!(config.auto_save_delay_ms, 1000);
        assert!(config.hot_exit && config.local_history);
        let (config, warnings) = Config::parse(
            "auto_save = \"after_delay\"\nauto_save_delay_ms = 5\nhot_exit = false\nlocal_history_max_entries = 0",
        )
        .expect("valid");
        assert_eq!(config.auto_save, AutoSave::AfterDelay);
        assert_eq!(config.auto_save_delay_ms, 100);
        assert_eq!(config.local_history_max_entries, 1);
        assert!(!config.hot_exit);
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        for (value, mode) in [
            ("on_focus_change", AutoSave::OnFocusChange),
            ("on_window_change", AutoSave::OnWindowChange),
            ("off", AutoSave::Off),
        ] {
            let (config, _) = Config::parse(&format!("auto_save = \"{value}\"")).expect("valid");
            assert_eq!(config.auto_save, mode);
        }
        assert!(Config::parse("auto_save = \"sometimes\"").is_err());
    }
}
