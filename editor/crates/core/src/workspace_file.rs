//! Multi-root workspaces: a file listing project folders (roots) and
//! settings shared by them. FerrumIDE writes `.ferrum-workspace` (TOML);
//! it reads that as TOML or JSON, and VS Code's `.code-workspace` (JSON
//! with comments and trailing commas).
//!
//! ```toml
//! [[folders]]
//! path = "api"          # relative to the workspace file
//! [[folders]]
//! path = "../web"
//! name = "Web app"
//!
//! [settings]            # the per-project keys of config.toml
//! tab_size = 2
//! ```
//!
//! A `.code-workspace` has the same `folders` (`path`, `name`) and its
//! `settings` are VS Code's, mapped as for `.vscode/settings.json`. Paths
//! are made absolute, duplicates dropped; missing folders are kept with a
//! warning (they may appear later).

use std::io;
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

/// The extension of FerrumIDE's workspace files.
pub const EXTENSION: &str = "ferrum-workspace";
/// The extension of VS Code's workspace files.
pub const VSCODE_EXTENSION: &str = "code-workspace";

/// One folder of a workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceRoot {
    /// Absolute.
    pub path: PathBuf,
    /// The name to show instead of the folder's.
    pub name: Option<String>,
}

impl WorkspaceRoot {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            name: None,
        }
    }

    /// The name, else the folder's name.
    pub fn label(&self) -> String {
        self.name.clone().unwrap_or_else(|| folder_name(&self.path))
    }
}

/// A workspace file as read.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorkspaceFile {
    pub path: PathBuf,
    pub roots: Vec<WorkspaceRoot>,
    /// Per-project settings for every root (`project_config::PROJECT_KEYS`),
    /// laid under each root's own `.ferrum/editor.toml`.
    pub settings: toml::Table,
    /// What was odd: unknown or bad entries, missing folders, duplicates.
    pub warnings: Vec<String>,
}

impl WorkspaceFile {
    pub fn root_paths(&self) -> Vec<PathBuf> {
        self.roots.iter().map(|r| r.path.clone()).collect()
    }
}

/// Whether `path` names a workspace file (by extension).
pub fn is_workspace_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e == EXTENSION || e == VSCODE_EXTENSION)
}

/// Reads a `.ferrum-workspace` or `.code-workspace`.
pub fn read(path: &Path) -> Result<WorkspaceFile, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    parse(path, &text)
}

/// Parses `text` as the workspace file at `path` (whose folder relative
/// paths are taken from, and whose extension says whose settings these
/// are).
pub fn parse(path: &Path, text: &str) -> Result<WorkspaceFile, String> {
    let vscode = path.extension().and_then(|e| e.to_str()) == Some(VSCODE_EXTENSION);
    let json = vscode || text.trim_start().starts_with('{');
    let value: Value = if json {
        crate::theme::jsonc::parse(text)?
    } else {
        let table: toml::Table = toml::from_str(text).map_err(|e| e.message().to_string())?;
        serde_json::to_value(table).map_err(|e| e.to_string())?
    };
    let Some(object) = value.as_object() else {
        return Err("a workspace file must be an object with `folders`".into());
    };
    let base = path.parent().unwrap_or(Path::new("."));
    let mut file = WorkspaceFile {
        path: path.to_path_buf(),
        ..WorkspaceFile::default()
    };
    for key in object.keys() {
        // VS Code's own sections we have no use for are fine.
        let known = ["folders", "settings"];
        let vscode_only = ["extensions", "launch", "tasks", "remoteAuthority"];
        if !known.contains(&key.as_str()) && !(vscode && vscode_only.contains(&key.as_str())) {
            file.warnings.push(format!("unknown key `{key}`"));
        }
    }
    match &value["folders"] {
        Value::Array(folders) => {
            for folder in folders {
                read_folder(folder, base, &mut file);
            }
        }
        Value::Null => {}
        _ => file.warnings.push("`folders` must be a list".into()),
    }
    match &value["settings"] {
        Value::Null => {}
        settings @ Value::Object(_) => {
            let (table, warnings) = if vscode {
                match crate::project_config::from_vscode(&settings.to_string()) {
                    Ok(table) => (table, Vec::new()),
                    Err(error) => (toml::Table::new(), vec![error]),
                }
            } else {
                ferrum_settings(settings)
            };
            file.settings = table;
            file.warnings
                .extend(warnings.into_iter().map(|w| format!("settings: {w}")));
        }
        _ => file.warnings.push("`settings` must be a table".into()),
    }
    Ok(file)
}

/// One `folders` entry: `{ path, name? }` (or a `file://` `uri`).
fn read_folder(folder: &Value, base: &Path, file: &mut WorkspaceFile) {
    let path = match (folder["path"].as_str(), folder["uri"].as_str()) {
        (Some(path), _) => PathBuf::from(path),
        (None, Some(uri)) => match crate::lsp::uri_to_path(uri) {
            Some(path) => path,
            None => {
                file.warnings
                    .push(format!("folder `{uri}` is not on this machine"));
                return;
            }
        },
        (None, None) => {
            file.warnings.push("a folder without a `path`".into());
            return;
        }
    };
    let path = normalize(&base.join(path));
    if file.roots.iter().any(|r| r.path == path) {
        file.warnings
            .push(format!("{} is listed twice", path.display()));
        return;
    }
    if !path.is_dir() {
        file.warnings
            .push(format!("{} is not a folder", path.display()));
    }
    let name = folder["name"]
        .as_str()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_string);
    file.roots.push(WorkspaceRoot { path, name });
}

/// FerrumIDE settings (JSON from either syntax) checked like a project's
/// `.ferrum/editor.toml`.
fn ferrum_settings(settings: &Value) -> (toml::Table, Vec<String>) {
    let table = match toml::Value::try_from(settings) {
        Ok(toml::Value::Table(table)) => table,
        Ok(_) => return (toml::Table::new(), vec!["must be a table".into()]),
        Err(error) => return (toml::Table::new(), vec![error.to_string()]),
    };
    let text = toml::to_string(&table).unwrap_or_default();
    crate::project_config::parse(&text).unwrap_or_else(|error| (toml::Table::new(), vec![error]))
}

/// Writes a `.ferrum-workspace` at `path`: the roots (relative to its
/// folder when they can be) and `settings`.
pub fn write(path: &Path, roots: &[WorkspaceRoot], settings: &toml::Table) -> io::Result<()> {
    let base = normalize(path.parent().unwrap_or(Path::new(".")));
    let folders: Vec<toml::Value> = roots
        .iter()
        .map(|root| {
            let mut folder = toml::Table::new();
            let shown = relative_to(&normalize(&root.path), &base).unwrap_or(root.path.clone());
            folder.insert("path".into(), shown.to_string_lossy().to_string().into());
            if let Some(name) = &root.name {
                folder.insert("name".into(), name.clone().into());
            }
            toml::Value::Table(folder)
        })
        .collect();
    let mut table = toml::Table::new();
    table.insert("folders".into(), toml::Value::Array(folders));
    if !settings.is_empty() {
        table.insert("settings".into(), toml::Value::Table(settings.clone()));
    }
    let text = toml::to_string(&table).map_err(io::Error::other)?;
    let text = format!(
        "# A FerrumIDE workspace: its folders (relative to this file) and\n\
         # per-project settings for all of them.\n{text}"
    );
    crate::files::write_atomic(path, text.as_bytes())
}

/// A label per root, unique: the name (or folder name), with the parent
/// folder's name added where two would read the same.
pub fn labels(roots: &[WorkspaceRoot]) -> Vec<String> {
    let base: Vec<String> = roots.iter().map(WorkspaceRoot::label).collect();
    let mut labels: Vec<String> = base
        .iter()
        .zip(roots)
        .map(|(label, root)| {
            let clash = base.iter().filter(|other| *other == label).count() > 1;
            match root.path.parent().filter(|_| clash) {
                Some(parent) => format!("{label} ({})", folder_name(parent)),
                None => label.clone(),
            }
        })
        .collect();
    // Still the same (same parent names): number them.
    for i in 0..labels.len() {
        let same = labels[..i].iter().filter(|l| **l == labels[i]).count();
        if same > 0 {
            labels[i] = format!("{} {}", labels[i], same + 1);
        }
    }
    labels
}

fn folder_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.to_string_lossy().to_string(),
        |n| n.to_string_lossy().to_string(),
    )
}

/// `path` with `.` and `..` resolved without touching the disk.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// `path` relative to `base` (both absolute and normalized), with `..`
/// as needed; `None` when they share no root (other drives).
fn relative_to(path: &Path, base: &Path) -> Option<PathBuf> {
    let path: Vec<Component> = path.components().collect();
    let base: Vec<Component> = base.components().collect();
    if path.first() != base.first() {
        return None;
    }
    let common = path.iter().zip(&base).take_while(|(a, b)| a == b).count();
    let mut out = PathBuf::new();
    for _ in common..base.len() {
        out.push("..");
    }
    for component in &path[common..] {
        out.push(component);
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    Some(out)
}

#[cfg(test)]
mod tests;
