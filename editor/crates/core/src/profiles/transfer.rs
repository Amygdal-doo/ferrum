//! Moving profiles between machines: one `.ferrum-profile` TOML file
//! holding the manifest and each file's text verbatim. And making a
//! profile from one of VS Code's.

use std::path::Path;

use super::{FileKind, Profile, ProfileError, Result, create, is_default, read_lists};
use crate::paths::UserFiles;
use crate::vscode_import::profiles::VsCodeProfile;
use crate::vscode_import::{self, ImportReport, Source};

/// The extension of exported profiles.
pub const EXPORT_EXTENSION: &str = "ferrum-profile";

/// The export format this version writes and reads.
const FORMAT: i64 = 1;

/// A profile made from an exported one, and what was odd about the file.
#[derive(Debug, Clone)]
pub struct Imported {
    pub profile: Profile,
    pub warnings: Vec<String>,
}

/// The profile `name` (Default too) as `.ferrum-profile` text: its
/// manifest and the files it has of its own, byte for byte.
pub fn export(root: &UserFiles, name: &str) -> Result<String> {
    let (name, files, profile) = if is_default(name) {
        (super::DEFAULT_PROFILE.to_string(), root.clone(), None)
    } else {
        let profile = super::load(root, name)?;
        (
            profile.name.clone(),
            root.for_profile(&profile.name),
            Some(profile),
        )
    };
    let use_default = profile.as_ref().map_or(&[][..], |p| &p.use_default[..]);
    let extensions = profile.as_ref().map_or(&[][..], |p| &p.extensions[..]);
    let mut texts = toml::Table::new();
    for kind in FileKind::ALL {
        if use_default.contains(&kind) {
            continue;
        }
        match std::fs::read_to_string(kind.path(&files)) {
            Ok(text) => {
                texts.insert(kind.id().into(), text.into());
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    let mut table = toml::Table::new();
    table.insert("format".into(), FORMAT.into());
    table.insert("name".into(), name.into());
    table.insert(
        "use_default".into(),
        use_default
            .iter()
            .map(|k| k.id())
            .collect::<Vec<_>>()
            .into(),
    );
    table.insert("extensions".into(), extensions.to_vec().into());
    table.insert("files".into(), texts.into());
    let body = toml::to_string(&table).map_err(|e| ProfileError::Invalid(e.to_string()))?;
    Ok(format!(
        "# A FerrumIDE profile. Import it with Profiles: Import Profile…\n{body}"
    ))
}

/// Makes a profile from `.ferrum-profile` text. Its name gets a number if
/// taken (an exported Default becomes “Default 2”); unknown keys and
/// files are skipped with a warning. Files it lacks are left for the
/// editor to write with their defaults.
pub fn import(root: &UserFiles, text: &str) -> Result<Imported> {
    let table: toml::Table = toml::from_str(text)
        .map_err(|e| ProfileError::Invalid(format!("not a profile: {}", e.message())))?;
    let mut warnings = Vec::new();
    match table.get("format").and_then(toml::Value::as_integer) {
        Some(format) if format > FORMAT => warnings.push(format!(
            "made by a newer FerrumIDE (format {format}); some of it may be skipped"
        )),
        _ => {}
    }
    let name = table
        .get("name")
        .and_then(toml::Value::as_str)
        .ok_or_else(|| ProfileError::Invalid("not a profile: it has no `name`".into()))?;
    let name = if is_default(name) {
        super::DEFAULT_PROFILE.to_string()
    } else {
        super::validate_name(name)?
    };
    let (use_default, extensions) = read_lists(&table, &["format", "files"], &mut warnings);

    // Check everything before making the folder.
    let mut texts = Vec::new();
    match table.get("files") {
        None => {}
        Some(toml::Value::Table(files)) => {
            for (key, value) in files {
                match (FileKind::from_id(key), value.as_str()) {
                    (Some(kind), Some(text)) => {
                        if let Some(problem) = check(kind, text) {
                            warnings.push(format!("{}: {problem}", file_name(kind)));
                        }
                        texts.push((kind, text));
                    }
                    (Some(_), None) => warnings.push(format!("`files.{key}` must be text")),
                    (None, _) => warnings.push(format!("unknown file `files.{key}`")),
                }
            }
        }
        Some(_) => warnings.push("`files` must be a table".into()),
    }

    let name = super::unique_name(root, &name);
    let profile = create(root, &name, &use_default, &extensions)?;
    let files = root.for_profile(&profile.name);
    for (kind, text) in texts {
        if let Err(error) = std::fs::write(kind.path(&files), text) {
            // Leave no half-made profile behind.
            let _ = std::fs::remove_dir_all(&profile.dir);
            return Err(error.into());
        }
    }
    Ok(Imported { profile, warnings })
}

/// `import` from a `.ferrum-profile` file.
pub fn import_file(root: &UserFiles, path: &Path) -> Result<Imported> {
    import(root, &std::fs::read_to_string(path)?)
}

/// Makes a profile from the VS Code profile `vscode` of `source` (see
/// `vscode_import::profiles::list`): its settings, key bindings, snippets
/// and colour theme imported as by `vscode_import::import`. What it
/// reads from VS Code's default profile reads from Default here.
pub fn import_vscode(
    root: &UserFiles,
    source: &Source,
    vscode: &VsCodeProfile,
) -> Result<(Profile, ImportReport)> {
    let use_default: Vec<FileKind> = vscode
        .use_default
        .iter()
        .filter_map(|flag| match flag.as_str() {
            "settings" => Some(FileKind::Config),
            "keybindings" => Some(FileKind::Keymap),
            "snippets" => Some(FileKind::Snippets),
            _ => None,
        })
        .collect();
    let name = super::unique_name(root, &usable_name(&vscode.name));
    let profile = create(root, &name, &use_default, &[])?;
    let report = vscode_import::import(&vscode.source(source), &root.for_profile(&profile.name));
    Ok((profile, report))
}

/// A VS Code profile name (which may hold `/` and the like) as one of ours.
fn usable_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if super::refused(c) { '-' } else { c })
        .take(super::MAX_NAME_CHARS - 4)
        .collect();
    let mut cleaned = cleaned.trim().to_string();
    while cleaned.contains("..") {
        cleaned = cleaned.replace("..", ".");
    }
    let cleaned = cleaned.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if is_default(cleaned) || super::validate_name(cleaned).is_ok() {
        cleaned.to_string()
    } else {
        "VS Code".to_string()
    }
}

fn file_name(kind: FileKind) -> String {
    format!("{}.toml", kind.id())
}

/// Why `text` would not load as `kind`, if it would not.
fn check(kind: FileKind, text: &str) -> Option<String> {
    match kind {
        FileKind::Config => crate::config::Config::parse(text).err(),
        FileKind::Keymap => crate::keymap::UserKeymap::parse(text).err(),
        FileKind::Snippets => crate::snippets::SnippetSet::parse(text).err(),
        FileKind::Theme => crate::theme::ThemeOverrides::parse(text).err(),
    }
}
