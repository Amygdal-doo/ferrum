//! Extensions: folders with an `extension.toml` ([`manifest`]) that add
//! themes, icon themes, snippets and commands made of existing commands.
//! Languages and language servers are read but not activated yet; code
//! (WASM) comes later.
//!
//! [`store`] keeps them on disk with their enabled state and the
//! capabilities the user granted ([`capabilities`]). [`index`] reads the
//! registry and [`install`] downloads, verifies and unpacks.
//! [`Contributions`] collects what the active extensions add, for the
//! theme, icon theme and snippet loaders and the command catalogue
//! ([`ExtensionCommands`]).

pub mod capabilities;
pub mod index;
pub mod install;
pub mod manifest;
pub mod store;

use std::path::{Path, PathBuf};

use crate::commands::{CommandInfo, CommandSource};
use crate::icons::IconThemeRegistry;
use crate::icons::manifest::MANIFEST as ICON_MANIFEST;
use crate::language::Language;
use crate::snippets::{Snippet, SnippetSet};
use crate::theme::registry::{ThemeRegistry, is_theme_file};
use crate::vscode_import::snippets::{MappedSnippets, convert_file};
use manifest::{LanguageContribution, LanguageServerContribution};
use store::ExtensionStore;

/// A command contributed by an extension: running it runs `run` in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionCommand {
    pub info: CommandInfo,
    pub extension: String,
    pub title: Option<String>,
    pub run: Vec<String>,
}

/// The commands of every active extension, as a [`CommandSource`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExtensionCommands {
    commands: Vec<ExtensionCommand>,
}

impl ExtensionCommands {
    pub fn get(&self, name: &str) -> Option<&ExtensionCommand> {
        self.commands.iter().find(|c| c.info.name == name)
    }

    pub fn iter(&self) -> impl Iterator<Item = &ExtensionCommand> {
        self.commands.iter()
    }

    pub fn len(&self) -> usize {
        self.commands.len()
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// Warnings for commands that run names missing from `known`.
    pub fn check_targets(&self, known: &[CommandInfo]) -> Vec<String> {
        let mut warnings = Vec::new();
        for command in &self.commands {
            for target in &command.run {
                if !known.iter().any(|k| k.name == *target) {
                    warnings.push(format!(
                        "extensions/{}: `{}` runs unknown command `{target}`",
                        command.extension, command.info.name
                    ));
                }
            }
        }
        warnings
    }
}

impl CommandSource for ExtensionCommands {
    fn commands(&self) -> Vec<CommandInfo> {
        self.commands.iter().map(|c| c.info.clone()).collect()
    }
}

/// What the active extensions add. Paths are absolute.
#[derive(Debug, Clone, Default)]
pub struct Contributions {
    /// (label for warnings, theme file).
    pub themes: Vec<(String, PathBuf)>,
    /// (label, icon theme folder).
    pub icon_themes: Vec<(String, PathBuf)>,
    /// (label, snippet file, language for a VS Code `.json`).
    pub snippets: Vec<(String, PathBuf, Option<String>)>,
    pub commands: ExtensionCommands,
    /// Stored for the language table (not used yet): (extension id, …).
    pub languages: Vec<(String, LanguageContribution)>,
    pub language_servers: Vec<(String, LanguageServerContribution)>,
}

impl Contributions {
    /// Everything the active extensions of `store` contribute.
    pub fn collect(store: &ExtensionStore) -> Self {
        let mut out = Self::default();
        for ext in store.active() {
            let id = &ext.manifest.id;
            let label = |path: &Path| {
                let rel = path.strip_prefix(&ext.dir).unwrap_or(path);
                format!("extensions/{id}/{}", rel.display())
            };
            for theme in &ext.manifest.themes {
                for path in expand(&ext.dir.join(theme), is_theme_file) {
                    out.themes.push((label(&path), path));
                }
            }
            for icons in &ext.manifest.icon_themes {
                let dir = ext.dir.join(icons);
                if dir.join(ICON_MANIFEST).is_file() {
                    out.icon_themes.push((label(&dir), dir));
                } else {
                    // A folder of icon theme folders.
                    for sub in sorted_entries(&dir) {
                        if sub.join(ICON_MANIFEST).is_file() {
                            out.icon_themes.push((label(&sub), sub));
                        }
                    }
                }
            }
            for snippets in &ext.manifest.snippets {
                let language = snippets.language().map(str::to_string);
                for path in expand(&ext.dir.join(snippets.path()), is_snippet_file) {
                    out.snippets.push((label(&path), path, language.clone()));
                }
            }
            for command in &ext.manifest.commands {
                if out.commands.get(&command.name).is_some() {
                    continue;
                }
                out.commands.commands.push(ExtensionCommand {
                    info: CommandInfo {
                        name: command.name.clone(),
                        scope: command.scope,
                        default_keys: command.keys.clone(),
                    },
                    extension: id.clone(),
                    title: command.title.clone(),
                    run: command.run.clone(),
                });
            }
            out.languages.extend(
                ext.manifest
                    .languages
                    .iter()
                    .map(|l| (id.clone(), l.clone())),
            );
            out.language_servers.extend(
                ext.manifest
                    .language_servers
                    .iter()
                    .map(|s| (id.clone(), s.clone())),
            );
        }
        out
    }

    /// Adds the themes and icon themes to the registries; returns warnings.
    pub fn apply_themes(
        &self,
        themes: &mut ThemeRegistry,
        icon_themes: &mut IconThemeRegistry,
    ) -> Vec<String> {
        let mut warnings = themes.add_files(&self.themes);
        warnings.extend(icon_themes.add_dirs(&self.icon_themes));
        warnings
    }

    /// The contributed snippets: `snippets.toml`-format files, VS Code
    /// `<language>.json` / `.code-snippets` files.
    pub fn snippets(&self) -> (SnippetSet, Vec<String>) {
        let mut set = SnippetSet::default();
        let mut warnings = Vec::new();
        for (label, path, language) in &self.snippets {
            match load_snippet_file(path, language.as_deref()) {
                Ok((loaded, notes)) => {
                    set.extend(loaded);
                    warnings.extend(notes.into_iter().map(|n| format!("{label}: {n}")));
                }
                Err(error) => warnings.push(format!("{label}: {error}")),
            }
        }
        (set, warnings)
    }
}

fn sorted_entries(dir: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect();
    paths.sort();
    paths
}

/// `path` itself, or the matching files of a folder.
fn expand(path: &Path, matches: fn(&Path) -> bool) -> Vec<PathBuf> {
    if path.is_dir() {
        sorted_entries(path)
            .into_iter()
            .filter(|p| p.is_file() && matches(p))
            .collect()
    } else if path.is_file() {
        vec![path.to_path_buf()]
    } else {
        Vec::new()
    }
}

fn is_snippet_file(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    !name.starts_with('.')
        && (name.ends_with(".toml") || name.ends_with(".json") || name.ends_with(".code-snippets"))
}

/// Our language id for a VS Code or FerrumIDE one.
fn snippet_language(id: &str) -> Option<&'static str> {
    crate::vscode_import::language_id(id).or_else(|| Language::from_id(id).map(Language::id))
}

/// One snippet file: TOML in our format, or VS Code JSON (language from
/// `language`, else the file stem; `.code-snippets` use their scopes).
fn load_snippet_file(
    path: &Path,
    language: Option<&str>,
) -> Result<(SnippetSet, Vec<String>), String> {
    let source = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".toml") {
        return SnippetSet::parse(&source).map(|set| (set, Vec::new()));
    }
    let language = if lower.ends_with(".code-snippets") {
        None
    } else {
        let id = language
            .map(str::to_string)
            .or_else(|| path.file_stem().map(|s| s.to_string_lossy().to_string()))
            .unwrap_or_default();
        Some(snippet_language(&id).ok_or_else(|| format!("no language `{id}` here"))?)
    };
    let mut mapped = MappedSnippets::default();
    convert_file(&name, &source, language, &mut mapped)?;
    let mut set = SnippetSet::default();
    for converted in mapped.snippets {
        set.add(
            &converted.language,
            Snippet {
                name: converted.name,
                prefix: converted.prefix,
                body: converted.body,
                description: converted.description,
            },
        );
    }
    let mut notes = mapped.skipped;
    notes.extend(mapped.notes);
    Ok((set, notes))
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_install;
