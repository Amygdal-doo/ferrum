//! "Application: Import from VS Code": the user settings, key bindings,
//! snippets and colour theme of VS Code (or Cursor, VSCodium, Windsurf)
//! written into `config.toml`, `keymap.toml`, `snippets.toml` and
//! `themes/`, with comments kept. Files that change are backed up first;
//! importing again with nothing new changes nothing. A Markdown report
//! lists what was imported and what was not.

pub mod keybindings;
pub mod profiles;
pub mod report;
pub mod settings;
pub mod snippets;

use std::path::{Path, PathBuf};

use crate::config::{Config, DEFAULT_CONFIG_TOML};
use crate::keymap::UserKeymap;
use crate::language::Language;
use crate::paths::UserFiles;
use crate::snippets::SnippetSet;
use crate::toml_doc::Doc;

pub use report::ImportReport;

/// Overrides the home folder the VS Code folders are looked up in
/// (tests, portable installs): `$FERRUM_VSCODE_HOME/Library/Application
/// Support/Code/User`, `$FERRUM_VSCODE_HOME/.vscode/extensions`, …
pub const HOME_ENV: &str = "FERRUM_VSCODE_HOME";

/// The report written next to the settings after each import.
pub const REPORT_FILE: &str = "vscode-import-report.md";

/// (shown name, folder under the config dir, extensions folder in home).
const APPS: &[(&str, &str, &str)] = &[
    ("VS Code", "Code", ".vscode"),
    ("Cursor", "Cursor", ".cursor"),
    ("VSCodium", "VSCodium", ".vscode-oss"),
    ("Windsurf", "Windsurf", ".windsurf"),
];

/// One editor's user folder to import from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub app: &'static str,
    /// `…/Code/User`: `settings.json`, `keybindings.json`, `snippets/`.
    pub user_dir: PathBuf,
    /// `~/.vscode/extensions`, where installed colour themes are.
    pub extensions_dir: PathBuf,
}

/// `$FERRUM_VSCODE_HOME`, else the home folder.
pub fn home() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(HOME_ENV).filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    Some(directories::BaseDirs::new()?.home_dir().to_path_buf())
}

/// Where VS Code-like editors keep their user folders under `home`.
fn config_base(home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else if cfg!(windows) {
        home.join("AppData/Roaming")
    } else {
        home.join(".config")
    }
}

/// The user folders that exist under `home`, VS Code first.
pub fn sources(home: &Path) -> Vec<Source> {
    let base = config_base(home);
    APPS.iter()
        .map(|(app, folder, extensions)| Source {
            app,
            user_dir: base.join(folder).join("User"),
            extensions_dir: home.join(extensions).join("extensions"),
        })
        .filter(|s| s.user_dir.is_dir())
        .collect()
}

/// A VS Code language id as ours (`typescriptreact` → `tsx`).
pub fn language_id(vscode: &str) -> Option<&'static str> {
    let ours = match vscode.trim() {
        "typescriptreact" => Language::Tsx,
        "javascriptreact" => Language::JavaScript,
        "shellscript" => Language::Bash,
        "jsonc" | "json5" => Language::Json,
        other => Language::from_id(other)?,
    };
    Some(ours.id())
}

/// VS Code's built-in themes (not in the extensions folder) → ours.
fn builtin_theme(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    let builtin = lower.starts_with("default ")
        || lower.starts_with("visual studio ")
        || matches!(
            lower.as_str(),
            "dark+" | "light+" | "dark modern" | "light modern"
        );
    if !builtin {
        return None;
    }
    Some(if lower.contains("light") {
        "ferrum-light"
    } else {
        "ferrum-dark"
    })
}

/// The installed extension that contributes the colour theme `name`
/// (its label or id); the newest version when several are installed.
pub fn find_theme_extension(extensions_dir: &Path, name: &str) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(extensions_dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    dirs.into_iter().rev().find(|dir| {
        let Ok(text) = std::fs::read_to_string(dir.join("package.json")) else {
            return false;
        };
        let Ok(manifest) = crate::theme::jsonc::parse(&text) else {
            return false;
        };
        manifest["contributes"]["themes"]
            .as_array()
            .is_some_and(|themes| {
                themes
                    .iter()
                    .any(|t| t["label"].as_str() == Some(name) || t["id"].as_str() == Some(name))
            })
    })
}

/// A file the import rewrites: what it held, what it will hold.
struct Planned {
    path: PathBuf,
    old: Option<String>,
    new: String,
}

/// Imports everything `source` has into `files`. Problems (unreadable or
/// invalid files) go into the report; the rest is still imported.
pub fn import(source: &Source, files: &UserFiles) -> ImportReport {
    let mut report = ImportReport::new(source);
    let mut planned = Vec::new();
    let read = |path: &Path| std::fs::read_to_string(path).ok();

    // settings.json (and its colour theme) → config.toml
    if let Some(text) = read(&source.user_dir.join("settings.json")) {
        match settings::map(&text) {
            Ok(mut mapped) => {
                if let Some(name) = mapped.color_theme.clone() {
                    match import_theme(source, &name, files) {
                        Ok((theme, note)) => {
                            mapped
                                .entries
                                .push((vec!["theme".into()], theme.clone().into()));
                            report.theme = Some(theme);
                            report.theme_note = note;
                        }
                        Err(problem) => report.theme_note = Some(problem),
                    }
                }
                let old = read(&files.config);
                let base = old
                    .clone()
                    .unwrap_or_else(|| DEFAULT_CONFIG_TOML.to_string());
                match plan(&files.config, old, &base, |doc| {
                    for (path, value) in &mapped.entries {
                        let path: Vec<&str> = path.iter().map(String::as_str).collect();
                        doc.set(&path, value);
                    }
                }) {
                    Ok(file) => match Config::parse(&file.new) {
                        Ok(_) => planned.push(file),
                        Err(error) => report.problems.push(format!("config.toml: {error}")),
                    },
                    Err(error) => report.problems.push(format!("config.toml: {error}")),
                }
                report.settings = Some(mapped);
            }
            Err(error) => report.problems.push(format!("settings.json: {error}")),
        }
    }

    // keybindings.json → keymap.toml
    if let Some(text) = read(&source.user_dir.join("keybindings.json")) {
        match keybindings::map(&text) {
            Ok(mapped) => {
                let old = read(&files.keymap);
                let base = old.clone().unwrap_or_default();
                match plan(&files.keymap, old, &base, |doc| {
                    for (keys, command) in &mapped.bindings {
                        doc.set(&["bindings", keys.as_str()], &command.as_str().into());
                    }
                }) {
                    Ok(file) => match UserKeymap::parse(&file.new) {
                        Ok(_) => planned.push(file),
                        Err(error) => report.problems.push(format!("keymap.toml: {error}")),
                    },
                    Err(error) => report.problems.push(format!("keymap.toml: {error}")),
                }
                report.keys = Some(mapped);
            }
            Err(error) => report.problems.push(format!("keybindings.json: {error}")),
        }
    }

    // snippets/ → snippets.toml
    let mapped = snippets::read_dir(&source.user_dir.join("snippets"));
    if !mapped.snippets.is_empty() || !mapped.skipped.is_empty() {
        let old = read(&files.snippets);
        let base = old.clone().unwrap_or_default();
        match plan(&files.snippets, old, &base, |doc| {
            for s in &mapped.snippets {
                let at = |key: &'static str| [s.language.as_str(), s.name.as_str(), key];
                doc.set(&at("prefix"), &s.prefix.as_str().into());
                doc.set(&at("body"), &s.body.as_str().into());
                match &s.description {
                    Some(d) => doc.set(&at("description"), &d.as_str().into()),
                    None => doc.remove(&at("description")),
                }
            }
        }) {
            Ok(file) => match SnippetSet::parse(&file.new) {
                Ok(_) => planned.push(file),
                Err(error) => report.problems.push(format!("snippets.toml: {error}")),
            },
            Err(error) => report.problems.push(format!("snippets.toml: {error}")),
        }
        report.snippets = Some(mapped);
    }

    write_planned(planned, files, &mut report);
    let text = report.to_markdown();
    let path = files.dir.join(REPORT_FILE);
    match std::fs::write(&path, text) {
        Ok(()) => report.report_file = Some(path),
        Err(error) => report.problems.push(format!("{}: {error}", path.display())),
    }
    report
}

/// Edits `base` with `edit`, for writing to `path`.
fn plan(
    path: &Path,
    old: Option<String>,
    base: &str,
    edit: impl FnOnce(&mut Doc),
) -> Result<Planned, String> {
    let mut doc = Doc::parse(base)?;
    edit(&mut doc);
    Ok(Planned {
        path: path.to_path_buf(),
        old,
        new: doc.to_string(),
    })
}

/// Writes the files that change, backing up what they held into
/// `backups/vscode-import-<seconds>/`.
fn write_planned(planned: Vec<Planned>, files: &UserFiles, report: &mut ImportReport) {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let backup_dir = files
        .dir
        .join("backups")
        .join(format!("vscode-import-{seconds}"));
    for file in planned {
        if file.old.as_deref() == Some(file.new.as_str()) {
            continue;
        }
        let name = file.path.file_name().unwrap_or_default().to_owned();
        if let Some(old) = &file.old {
            let backup = backup_dir.join(&name);
            let saved =
                std::fs::create_dir_all(&backup_dir).and_then(|()| std::fs::write(&backup, old));
            if let Err(error) = saved {
                // Never overwrite a file we could not back up.
                report
                    .problems
                    .push(format!("backing up {}: {error}", name.to_string_lossy()));
                continue;
            }
            report.backups.push(backup);
        }
        match crate::files::write_atomic(&file.path, file.new.as_bytes()) {
            Ok(()) => report.written.push(file.path),
            Err(error) => report
                .problems
                .push(format!("{}: {error}", file.path.display())),
        }
    }
}

/// Resolves `workbench.colorTheme`: a built-in VS Code theme becomes ours;
/// an installed extension's theme is converted into `themes/`. Returns the
/// theme name for `config.toml` and a note for the report.
fn import_theme(
    source: &Source,
    name: &str,
    files: &UserFiles,
) -> Result<(String, Option<String>), String> {
    if let Some(ours) = builtin_theme(name) {
        return Ok((
            ours.to_string(),
            Some(format!("“{name}” is built into VS Code; using {ours}")),
        ));
    }
    let extension = find_theme_extension(&source.extensions_dir, name).ok_or_else(|| {
        format!(
            "“{name}” was not found in {} (install it there, or use Theme: Import VS Code Theme…)",
            source.extensions_dir.display()
        )
    })?;
    let installed =
        crate::theme::import::install_extension_theme(&extension, name, &files.themes_dir)
            .map_err(|e| format!("“{name}”: {e}"))?;
    let note = (!installed.warnings.is_empty()).then(|| {
        format!(
            "{} colour{} of “{name}” could not be mapped",
            installed.warnings.len(),
            if installed.warnings.len() == 1 {
                ""
            } else {
                "s"
            }
        )
    });
    Ok((installed.name, note))
}

#[cfg(test)]
mod tests;
