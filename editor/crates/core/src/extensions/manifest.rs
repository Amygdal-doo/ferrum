//! `extension.toml`, schema 1:
//!
//! ```toml
//! id = "ocean"                      # lower case, digits and `-`
//! name = "Ocean"
//! version = "1.2.0"                 # semver
//! schema = 1
//! ferrum = ">=0.1"                  # semver requirement on FerrumIDE
//! description = "A blue theme, snippets and a command"
//! authors = ["Ada <ada@example.com>"]
//! repository = "https://github.com/ada/ocean"
//! license = "MIT"
//! wasm = "extension.wasm"          # code: a ferrum:extension component
//! themes = ["themes"]               # files or folders: Ferrum .toml, VS Code .json
//! icon_themes = ["icons/ocean"]     # folders with a theme.toml
//! snippets = ["snippets.toml", { path = "rust.json", language = "rust" }]
//!
//! [capabilities]                    # see `capabilities`
//! fs = ["worktree:read"]
//!
//! [[commands]]                      # new commands made of existing ones
//! name = "ocean:save-formatted"     # in the extension's namespace
//! run = ["editor:format-document", "core:save"]
//! keys = ["cmd-k cmd-o"]
//! scope = "editor"                  # workspace (default), editor, tree-view, terminal
//!
//! [[commands]]                      # no `run`: the extension's code runs it
//! name = "ocean:count-lines"        # (`run-command`; needs `wasm`)
//!
//! [[languages]]
//! id = "ocean-lang"
//! name = "Ocean"
//! extensions = ["ocn"]              # and/or file_names = ["Oceanfile"]
//! grammar = "grammars/tree-sitter-ocean.wasm"
//! queries = "queries/ocean"         # highlights.scm, injections.scm, …
//! configuration = "language-configuration.json"   # VS Code; or:
//! line_comment = "#"
//! block_comment = ["(*", "*)"]
//!
//! [[language_servers]]              # its command must be in capabilities.process
//! id = "ocean-ls"
//! command = "ocean-ls"
//! args = ["--stdio"]
//! languages = ["ocean-lang"]
//! root_markers = ["ocean.toml"]
//! ```
//!
//! Paths are relative to the extension folder and may not leave it.

use std::path::{Component, Path};

use semver::{Version, VersionReq};
use serde::Deserialize;

use super::capabilities::Capabilities;
use crate::commands::Scope;

pub const MANIFEST_FILE: &str = "extension.toml";
/// The manifest schema this build reads.
pub const SCHEMA: u32 = 1;
/// The version `ferrum = "…"` requirements are checked against.
pub const FERRUM_VERSION: &str = env!("CARGO_PKG_VERSION");

const KNOWN_KEYS: &[&str] = &[
    "id",
    "name",
    "version",
    "schema",
    "ferrum",
    "description",
    "authors",
    "repository",
    "license",
    "wasm",
    "capabilities",
    "themes",
    "icon_themes",
    "snippets",
    "commands",
    "languages",
    "language_servers",
    "slash_commands",
    "formatters",
];

#[derive(Debug, Clone, PartialEq)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: Version,
    pub schema: u32,
    pub ferrum: VersionReq,
    pub description: String,
    pub authors: Vec<String>,
    pub repository: Option<String>,
    pub license: Option<String>,
    pub wasm: Option<String>,
    pub capabilities: Capabilities,
    pub themes: Vec<String>,
    pub icon_themes: Vec<String>,
    pub snippets: Vec<SnippetContribution>,
    pub commands: Vec<CommandContribution>,
    pub languages: Vec<LanguageContribution>,
    pub language_servers: Vec<LanguageServerContribution>,
    /// Kept as written; activated with the WASM host.
    pub slash_commands: Vec<toml::Table>,
    pub formatters: Vec<toml::Table>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum SnippetContribution {
    /// `.toml` in `snippets.toml`'s format, `.code-snippets`, or a VS Code
    /// `<language>.json`.
    Path(String),
    /// A VS Code `.json` snippet file for `language`.
    Language { path: String, language: String },
}

impl SnippetContribution {
    pub fn path(&self) -> &str {
        match self {
            SnippetContribution::Path(path) | SnippetContribution::Language { path, .. } => path,
        }
    }

    pub fn language(&self) -> Option<&str> {
        match self {
            SnippetContribution::Path(_) => None,
            SnippetContribution::Language { language, .. } => Some(language),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

impl OneOrMany {
    fn into_vec(self) -> Vec<String> {
        match self {
            OneOrMany::One(one) => vec![one],
            OneOrMany::Many(many) => many,
        }
    }
}

/// A command that runs existing commands in order, or (no `run`) the
/// extension's code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandContribution {
    pub name: String,
    pub title: Option<String>,
    pub run: Vec<String>,
    pub keys: Vec<String>,
    pub scope: Scope,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCommand {
    name: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    run: Option<OneOrMany>,
    #[serde(default)]
    keys: Option<OneOrMany>,
    #[serde(default)]
    scope: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct LanguageContribution {
    pub id: String,
    pub name: String,
    pub extensions: Vec<String>,
    pub file_names: Vec<String>,
    /// A tree-sitter grammar compiled to WASM.
    pub grammar: Option<String>,
    /// The name its `tree_sitter_<name>` symbol uses (default: the file
    /// name without `tree-sitter-` and `.wasm`).
    pub grammar_name: Option<String>,
    /// Folder of `highlights.scm`, `folds.scm`…
    pub queries: Option<String>,
    pub line_comment: Option<String>,
    pub block_comment: Option<Vec<String>>,
    /// A VS Code `language-configuration.json`.
    pub configuration: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct LanguageServerContribution {
    pub id: String,
    pub name: String,
    /// A program name (needs the `process` capability).
    pub command: String,
    pub args: Vec<String>,
    pub languages: Vec<String>,
    /// Files marking a project root, nearest first.
    pub root_markers: Vec<String>,
    pub initialization_options: Option<toml::Value>,
}

#[derive(Debug, Deserialize)]
struct RawManifest {
    id: String,
    name: String,
    version: String,
    schema: u32,
    ferrum: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    authors: Vec<String>,
    #[serde(default)]
    repository: Option<String>,
    #[serde(default)]
    license: Option<String>,
    #[serde(default)]
    wasm: Option<String>,
    #[serde(default)]
    capabilities: Capabilities,
    #[serde(default)]
    themes: Vec<String>,
    #[serde(default)]
    icon_themes: Vec<String>,
    #[serde(default)]
    snippets: Vec<SnippetContribution>,
    #[serde(default)]
    commands: Vec<RawCommand>,
    #[serde(default)]
    languages: Vec<LanguageContribution>,
    #[serde(default)]
    language_servers: Vec<LanguageServerContribution>,
    #[serde(default)]
    slash_commands: Vec<toml::Table>,
    #[serde(default)]
    formatters: Vec<toml::Table>,
}

/// Lower-case ASCII letters, digits and `-`, starting with a letter.
pub fn valid_id(id: &str) -> bool {
    id.len() <= 64
        && id.starts_with(|c: char| c.is_ascii_lowercase())
        && !id.ends_with('-')
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// A relative path that stays inside the extension folder.
pub fn safe_relative(path: &str) -> bool {
    let path = Path::new(path);
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

fn parse_scope(scope: Option<&str>) -> Result<Scope, String> {
    Ok(match scope.unwrap_or("workspace") {
        "workspace" => Scope::Workspace,
        "editor" => Scope::Editor,
        "tree-view" => Scope::TreeView,
        "terminal" => Scope::Terminal,
        other => return Err(format!("unknown scope `{other}`")),
    })
}

fn valid_command_name(name: &str) -> bool {
    name.split_once(':').is_some_and(|(ns, cmd)| {
        !ns.is_empty()
            && !cmd.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == ':')
            && !cmd.contains(':')
    })
}

impl Manifest {
    /// Parses and validates a manifest. Errors make it unusable; the
    /// warnings (unknown keys) do not.
    pub fn parse(source: &str) -> Result<(Self, Vec<String>), String> {
        let table: toml::Table = toml::from_str(source).map_err(|e| e.message().to_string())?;
        let warnings: Vec<String> = table
            .keys()
            .filter(|k| !KNOWN_KEYS.contains(&k.as_str()))
            .map(|k| format!("unknown key `{k}`"))
            .collect();
        let raw: RawManifest = table
            .try_into()
            .map_err(|e: toml::de::Error| e.message().to_string())?;
        let mut errors = Vec::new();
        if raw.schema != SCHEMA {
            return Err(format!(
                "schema {} is not supported (this FerrumIDE reads schema {SCHEMA})",
                raw.schema
            ));
        }
        if !valid_id(&raw.id) {
            errors.push(format!(
                "id `{}` must be lower case letters, digits and `-`",
                raw.id
            ));
        }
        if raw.name.trim().is_empty() {
            errors.push("name is empty".to_string());
        }
        let version = Version::parse(&raw.version)
            .map_err(|e| errors.push(format!("version `{}`: {e}", raw.version)))
            .ok();
        let ferrum = VersionReq::parse(&raw.ferrum)
            .map_err(|e| errors.push(format!("ferrum `{}`: {e}", raw.ferrum)))
            .ok();
        errors.extend(raw.capabilities.validate());
        let mut paths: Vec<&str> = raw
            .themes
            .iter()
            .chain(&raw.icon_themes)
            .map(String::as_str)
            .chain(raw.snippets.iter().map(SnippetContribution::path))
            .chain(raw.wasm.as_deref())
            .collect();
        for language in &raw.languages {
            paths.extend(language.grammar.as_deref());
            paths.extend(language.queries.as_deref());
            paths.extend(language.configuration.as_deref());
            if !valid_id(&language.id) {
                errors.push(format!("languages: id `{}` is not valid", language.id));
            }
        }
        for path in paths {
            if !safe_relative(path) {
                errors.push(format!(
                    "path `{path}` must be relative, inside the extension"
                ));
            }
        }
        for server in &raw.language_servers {
            if server.command.is_empty() || server.command.contains(['/', '\\']) {
                errors.push(format!(
                    "language_servers: `{}` needs a program name as its command",
                    server.id
                ));
            } else if !raw.capabilities.allows_process(&server.command) {
                errors.push(format!(
                    "language_servers: `{}` runs `{}`, missing from capabilities.process",
                    server.id, server.command
                ));
            }
        }
        let mut commands = Vec::new();
        for command in raw.commands {
            let name = command.name;
            let namespace = name.split_once(':').map(|(ns, _)| ns);
            if !valid_command_name(&name) || namespace != Some(raw.id.as_str()) {
                errors.push(format!(
                    "commands: `{name}` must be named `{}:<command>`",
                    raw.id
                ));
                continue;
            }
            let run = match command.run {
                Some(run) => {
                    let run = run.into_vec();
                    if run.is_empty() {
                        errors.push(format!("commands: `{name}` runs nothing"));
                    }
                    run
                }
                None if raw.wasm.is_some() => Vec::new(),
                None => {
                    errors.push(format!(
                        "commands: `{name}` needs `run` (the extension has no `wasm`)"
                    ));
                    Vec::new()
                }
            };
            for target in &run {
                if !valid_command_name(target) {
                    errors.push(format!("commands: `{name}` runs `{target}`, not a command"));
                } else if target.split_once(':').map(|(ns, _)| ns) == namespace {
                    errors.push(format!(
                        "commands: `{name}` runs `{target}`; an extension command can only run \
                         built-in commands"
                    ));
                }
            }
            let mut keys = Vec::new();
            for key in command.keys.map(OneOrMany::into_vec).unwrap_or_default() {
                match crate::keymap::normalize_keys(&key) {
                    Ok(key) => keys.push(key),
                    Err(error) => errors.push(format!("commands: `{name}` keys `{key}`: {error}")),
                }
            }
            match parse_scope(command.scope.as_deref()) {
                Ok(scope) => commands.push(CommandContribution {
                    name,
                    title: command.title.filter(|t| !t.trim().is_empty()),
                    run,
                    keys,
                    scope,
                }),
                Err(error) => errors.push(format!("commands: `{name}`: {error}")),
            }
        }
        let (Some(version), Some(ferrum)) = (version, ferrum) else {
            return Err(errors.join("; "));
        };
        if !errors.is_empty() {
            return Err(errors.join("; "));
        }
        Ok((
            Manifest {
                id: raw.id,
                name: raw.name.trim().to_string(),
                version,
                schema: raw.schema,
                ferrum,
                description: raw.description.trim().to_string(),
                authors: raw.authors,
                repository: raw.repository,
                license: raw.license,
                wasm: raw.wasm,
                capabilities: raw.capabilities,
                themes: raw.themes,
                icon_themes: raw.icon_themes,
                snippets: raw.snippets,
                commands,
                languages: raw.languages,
                language_servers: raw.language_servers,
                slash_commands: raw.slash_commands,
                formatters: raw.formatters,
            },
            warnings,
        ))
    }

    /// Reads `dir/extension.toml`; also warns about contributed files that
    /// are missing.
    pub fn load(dir: &Path) -> Result<(Self, Vec<String>), String> {
        let path = dir.join(MANIFEST_FILE);
        let source = std::fs::read_to_string(&path).map_err(|e| format!("{MANIFEST_FILE}: {e}"))?;
        let (manifest, mut warnings) = Self::parse(&source)?;
        for path in manifest.contributed_paths() {
            if !dir.join(path).exists() {
                warnings.push(format!("`{path}` is missing"));
            }
        }
        Ok((manifest, warnings))
    }

    fn contributed_paths(&self) -> impl Iterator<Item = &str> {
        self.themes
            .iter()
            .chain(&self.icon_themes)
            .map(String::as_str)
            .chain(self.snippets.iter().map(SnippetContribution::path))
    }

    /// Whether this build of FerrumIDE meets `ferrum = "…"`.
    pub fn is_compatible(&self) -> bool {
        compatible(&self.ferrum)
    }
}

/// Whether this build meets a `ferrum` requirement.
pub fn compatible(requirement: &VersionReq) -> bool {
    Version::parse(FERRUM_VERSION).is_ok_and(|v| requirement.matches(&v))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = r##"
id = "ocean"
name = "Ocean"
version = "1.2.0"
schema = 1
ferrum = ">=0.1"
description = "Blue"
themes = ["themes"]
icon_themes = ["icons/ocean"]
snippets = ["snippets.toml", { path = "rust.json", language = "rust" }]
future_key = 1

[capabilities]
fs = ["worktree:read"]
process = ["ocean-ls"]

[[commands]]
name = "ocean:save-formatted"
title = "Save Formatted"
run = ["editor:format-document", "core:save"]
keys = "cmd-k cmd-o"
scope = "editor"

[[commands]]
name = "ocean:find"
run = "find-and-replace:show"

[[languages]]
id = "ocean-lang"
name = "Ocean"
extensions = ["ocn"]
grammar = "grammars/ocean.wasm"
line_comment = "# "

[[language_servers]]
id = "ocean-ls"
name = "Ocean LS"
command = "ocean-ls"
languages = ["ocean-lang"]
"##;

    #[test]
    fn parses_a_full_manifest() {
        let (m, warnings) = Manifest::parse(FULL).expect("valid");
        assert_eq!(warnings, ["unknown key `future_key`"]);
        assert_eq!(m.id, "ocean");
        assert_eq!(m.version, Version::new(1, 2, 0));
        assert!(m.is_compatible());
        assert!(m.capabilities.can_read_worktree());
        assert_eq!(m.snippets[1].language(), Some("rust"));
        assert_eq!(m.commands.len(), 2);
        assert_eq!(m.commands[0].keys, ["cmd-k cmd-o"]);
        assert_eq!(m.commands[0].scope, Scope::Editor);
        assert_eq!(m.commands[1].run, ["find-and-replace:show"]);
        assert_eq!(m.commands[1].scope, Scope::Workspace);
        assert_eq!(m.languages[0].extensions, ["ocn"]);
        assert_eq!(m.language_servers[0].command, "ocean-ls");
    }

    fn minimal(extra: &str) -> String {
        format!(
            "id = \"x\"\nname = \"X\"\nversion = \"0.1.0\"\nschema = 1\nferrum = \"*\"\n{extra}"
        )
    }

    #[test]
    fn rejects_bad_manifests() {
        let cases = [
            (
                "id = \"Bad_Id\"\nname = \"X\"\nversion = \"1.0.0\"\nschema = 1\nferrum = \"*\"",
                "id",
            ),
            (
                "id = \"x\"\nname = \"X\"\nversion = \"one\"\nschema = 1\nferrum = \"*\"",
                "version",
            ),
            (
                "id = \"x\"\nname = \"X\"\nversion = \"1.0.0\"\nschema = 2\nferrum = \"*\"",
                "schema 2",
            ),
            (
                "id = \"x\"\nname = \"X\"\nversion = \"1.0.0\"\nschema = 1\nferrum = \"~>1\"",
                "ferrum",
            ),
            (
                "id = \"x\"\nname = \"X\"\nversion = \"1.0.0\"\nschema = 1",
                "ferrum",
            ),
        ];
        for (source, needle) in cases {
            let error = Manifest::parse(source).expect_err(source);
            assert!(error.contains(needle), "{error}");
        }
        let bad = [
            "themes = [\"../outside\"]",
            "snippets = [\"/etc/passwd\"]",
            "[capabilities]\nfs = [\"home:write\"]",
            "[[commands]]\nname = \"other:cmd\"\nrun = \"core:save\"",
            "[[commands]]\nname = \"x:loop\"\nrun = \"x:loop\"",
            "[[commands]]\nname = \"x:empty\"\nrun = []",
            "[[commands]]\nname = \"x:code\"",
            "[[commands]]\nname = \"x:scope\"\nrun = \"core:save\"\nscope = \"nowhere\"",
            "[[commands]]\nname = \"x:keys\"\nrun = \"core:save\"\nkeys = \"cmd-nope-z\"",
            "[[language_servers]]\nid = \"ls\"\ncommand = \"ls-server\"",
        ];
        for extra in bad {
            assert!(Manifest::parse(&minimal(extra)).is_err(), "{extra}");
        }
        assert!(Manifest::parse(&minimal("")).is_ok());
        let (code, _) = Manifest::parse(&minimal(
            "wasm = \"ext.wasm\"\n[[commands]]\nname = \"x:code\"",
        ))
        .expect("a code command");
        assert!(code.commands[0].run.is_empty());
    }

    #[test]
    fn checks_the_ferrum_requirement() {
        let (m, _) = Manifest::parse(&minimal("").replace("\"*\"", "\">=99\"")).expect("valid");
        assert!(!m.is_compatible());
    }

    #[test]
    fn load_warns_about_missing_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join(MANIFEST_FILE),
            minimal("themes = [\"themes/ocean.toml\"]"),
        )
        .expect("write");
        let (_, warnings) = Manifest::load(dir.path()).expect("valid");
        assert_eq!(warnings, ["`themes/ocean.toml` is missing"]);
        assert!(Manifest::load(&dir.path().join("nope")).is_err());
    }

    #[test]
    fn ids_and_paths() {
        assert!(valid_id("ocean-2"));
        assert!(!valid_id("2ocean"));
        assert!(!valid_id("ocean-"));
        assert!(!valid_id(""));
        assert!(safe_relative("a/b.toml"));
        assert!(safe_relative("./a"));
        assert!(!safe_relative("../a"));
        assert!(!safe_relative("/a"));
        assert!(!safe_relative(""));
    }
}
