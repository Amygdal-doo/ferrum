//! Profiles: named sets of `config.toml`, `keymap.toml`, `snippets.toml`
//! and `theme.toml` in `profiles/<name>/` under the editor folder, each
//! with a `profile.toml`. The Default profile is the files in the editor
//! folder itself, so nothing moves. A profile can read some of its files
//! from Default instead (`use_default = ["keymap"]`). Themes, the session,
//! breakpoints and language servers are shared by every profile.

mod transfer;

use std::io;
use std::path::{Path, PathBuf};

use crate::commands::CommandInfo;
use crate::paths::UserFiles;

pub use transfer::{EXPORT_EXTENSION, Imported, export, import, import_file, import_vscode};

/// The profile that is the editor folder's own files.
pub const DEFAULT_PROFILE: &str = "Default";

/// Each profile's description, next to its files.
pub const MANIFEST_FILE: &str = "profile.toml";

const MAX_NAME_CHARS: usize = 64;

/// The files a profile has its own copy of (or reads from Default).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileKind {
    Config,
    Keymap,
    Snippets,
    Theme,
}

impl FileKind {
    pub const ALL: [FileKind; 4] = [Self::Config, Self::Keymap, Self::Snippets, Self::Theme];

    /// The name in `use_default` and in exported profiles.
    pub fn id(self) -> &'static str {
        match self {
            Self::Config => "config",
            Self::Keymap => "keymap",
            Self::Snippets => "snippets",
            Self::Theme => "theme",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.id() == id.trim())
    }

    pub fn path(self, files: &UserFiles) -> &Path {
        match self {
            Self::Config => &files.config,
            Self::Keymap => &files.keymap,
            Self::Snippets => &files.snippets,
            Self::Theme => &files.theme,
        }
    }

    fn path_mut(self, files: &mut UserFiles) -> &mut PathBuf {
        match self {
            Self::Config => &mut files.config,
            Self::Keymap => &mut files.keymap,
            Self::Snippets => &mut files.snippets,
            Self::Theme => &mut files.theme,
        }
    }
}

/// One named profile (never Default).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub dir: PathBuf,
    /// Files read from the Default profile instead of `dir`.
    pub use_default: Vec<FileKind>,
    /// Reserved for per-profile extensions; kept as written.
    pub extensions: Vec<String>,
    /// Problems in `profile.toml` (unreadable, unknown keys); the profile
    /// still loads with what could be read.
    pub warnings: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    #[error("{0}")]
    InvalidName(String),
    #[error("there is no profile named “{0}”")]
    NotFound(String),
    #[error("a profile named “{0}” already exists")]
    Exists(String),
    #[error("{0}")]
    Invalid(String),
    #[error(transparent)]
    Io(#[from] io::Error),
}

pub type Result<T> = std::result::Result<T, ProfileError>;

pub fn is_default(name: &str) -> bool {
    name.trim().eq_ignore_ascii_case(DEFAULT_PROFILE)
}

/// `name` trimmed, if it can name a profile folder: not empty, not
/// Default, at most 64 characters, no path separators, `..`, leading dot
/// or characters some file systems refuse.
pub fn validate_name(name: &str) -> Result<String> {
    let name = name.trim();
    let bad = |why: &str| Err(ProfileError::InvalidName(why.to_string()));
    if name.is_empty() {
        return bad("a profile needs a name");
    }
    if is_default(name) {
        return bad("“Default” is the profile of the editor folder's own files");
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return bad("a profile name can be at most 64 characters");
    }
    if let Some(c) = name.chars().find(|&c| refused(c)) {
        return Err(ProfileError::InvalidName(format!(
            "a profile name can't contain “{}”",
            c.escape_default()
        )));
    }
    if name.starts_with('.') || name.ends_with('.') || name.contains("..") {
        return bad("a profile name can't start or end with “.” or contain “..”");
    }
    Ok(name.to_string())
}

/// Path separators, control characters and what Windows refuses.
fn refused(c: char) -> bool {
    c.is_control() || matches!(c, '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*')
}

/// The folder of the profile called `name`, ignoring case (the file
/// system may).
fn find(root: &UserFiles, name: &str) -> Option<(String, PathBuf)> {
    let wanted = name.trim().to_lowercase();
    std::fs::read_dir(&root.profiles_dir)
        .ok()?
        .flatten()
        .filter(|e| e.path().is_dir())
        .find_map(|e| {
            let found = e.file_name().to_str()?.to_string();
            (found.to_lowercase() == wanted).then(|| (found, e.path()))
        })
}

fn taken(root: &UserFiles, name: &str) -> bool {
    is_default(name) || find(root, name).is_some()
}

/// `wanted`, or `wanted 2`, `wanted 3`, … if a profile has that name.
pub fn unique_name(root: &UserFiles, wanted: &str) -> String {
    let wanted = wanted.trim();
    if !taken(root, wanted) {
        return wanted.to_string();
    }
    (2..)
        .map(|n| format!("{wanted} {n}"))
        .find(|name| !taken(root, name))
        .unwrap_or_default()
}

/// The named profiles, sorted by name. Folders whose names could not be
/// a profile's are skipped.
pub fn list(root: &UserFiles) -> Vec<Profile> {
    let Ok(entries) = std::fs::read_dir(&root.profiles_dir) else {
        return Vec::new();
    };
    let mut profiles: Vec<Profile> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_string();
            validate_name(&name).ok().filter(|valid| *valid == name)?;
            Some(read(name, e.path()))
        })
        .collect();
    profiles.sort_by_key(|p| p.name.to_lowercase());
    profiles
}

/// The profile called `name` (any case).
pub fn load(root: &UserFiles, name: &str) -> Result<Profile> {
    let (name, dir) = find(root, name).ok_or_else(|| ProfileError::NotFound(name.into()))?;
    Ok(read(name, dir))
}

/// The files `name` reads: Default's for Default, else its own, with
/// those in `use_default` taken from Default.
pub fn user_files(root: &UserFiles, name: &str) -> Result<UserFiles> {
    if is_default(name) {
        return Ok(root.clone());
    }
    let profile = load(root, name)?;
    let mut files = root.for_profile(&profile.name);
    for kind in profile.use_default {
        *kind.path_mut(&mut files) = kind.path(root).to_path_buf();
    }
    Ok(files)
}

/// A new profile with the documented default files.
pub fn create_empty(
    root: &UserFiles,
    name: &str,
    commands: &[CommandInfo],
    mac: bool,
) -> Result<Profile> {
    let profile = create(root, name, &[], &[])?;
    root.for_profile(&profile.name)
        .ensure_defaults(commands, mac)?;
    Ok(profile)
}

/// A new profile with a copy of the files `current` reads (a profile's
/// `user_files`, or the root for Default).
pub fn create_from(root: &UserFiles, current: &UserFiles, name: &str) -> Result<Profile> {
    let profile = create(root, name, &[], &[])?;
    let files = root.for_profile(&profile.name);
    for kind in FileKind::ALL {
        let from = kind.path(current);
        if from.is_file() {
            std::fs::copy(from, kind.path(&files))?;
        }
    }
    Ok(profile)
}

/// Deletes the profile's folder. Default can't be deleted.
pub fn delete(root: &UserFiles, name: &str) -> Result<()> {
    if is_default(name) {
        return Err(ProfileError::InvalidName(
            "the Default profile can't be deleted".into(),
        ));
    }
    let (_, dir) = find(root, name).ok_or_else(|| ProfileError::NotFound(name.into()))?;
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// Renames the profile (its folder and `profile.toml`); changing only
/// the case is allowed.
pub fn rename(root: &UserFiles, old: &str, new: &str) -> Result<Profile> {
    if is_default(old) {
        return Err(ProfileError::InvalidName(
            "the Default profile can't be renamed".into(),
        ));
    }
    let (old_name, old_dir) = find(root, old).ok_or_else(|| ProfileError::NotFound(old.into()))?;
    let new = validate_name(new)?;
    if let Some((other, _)) = find(root, &new)
        && other != old_name
    {
        return Err(ProfileError::Exists(other));
    }
    let new_dir = root.profiles_dir.join(&new);
    std::fs::rename(&old_dir, &new_dir)?;
    let manifest = new_dir.join(MANIFEST_FILE);
    let text = std::fs::read_to_string(&manifest).unwrap_or_default();
    let updated = match crate::toml_doc::Doc::parse(&text) {
        Ok(mut doc) => {
            doc.set(&["name"], &new.as_str().into());
            doc.to_string()
        }
        Err(_) => manifest_text(&new, &[], &[]),
    };
    crate::files::write_atomic(&manifest, updated.as_bytes())?;
    Ok(read(new, new_dir))
}

/// Makes the profile folder and its `profile.toml`.
fn create(
    root: &UserFiles,
    name: &str,
    use_default: &[FileKind],
    extensions: &[String],
) -> Result<Profile> {
    let name = validate_name(name)?;
    if let Some((existing, _)) = find(root, &name) {
        return Err(ProfileError::Exists(existing));
    }
    let dir = root.profiles_dir.join(&name);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(
        dir.join(MANIFEST_FILE),
        manifest_text(&name, use_default, extensions),
    )?;
    Ok(read(name, dir))
}

fn toml_strings<'a>(items: impl IntoIterator<Item = &'a str>) -> String {
    let items: Vec<String> = items
        .into_iter()
        .map(|s| toml::Value::from(s).to_string())
        .collect();
    format!("[{}]", items.join(", "))
}

fn manifest_text(name: &str, use_default: &[FileKind], extensions: &[String]) -> String {
    format!(
        "# A FerrumIDE profile. Its config.toml, keymap.toml, snippets.toml and\n\
         # theme.toml are in this folder; those listed in use_default are read\n\
         # from the Default profile (the editor folder) instead.\n\
         name = {}\n\
         # Any of \"config\", \"keymap\", \"snippets\", \"theme\".\n\
         use_default = {}\n\
         # Reserved for per-profile extensions.\n\
         extensions = {}\n",
        toml::Value::from(name),
        toml_strings(use_default.iter().map(|k| k.id())),
        toml_strings(extensions.iter().map(String::as_str)),
    )
}

/// Reads `dir/profile.toml` leniently; the folder name is the name.
fn read(name: String, dir: PathBuf) -> Profile {
    let mut profile = Profile {
        name,
        use_default: Vec::new(),
        extensions: Vec::new(),
        warnings: Vec::new(),
        dir,
    };
    let path = profile.dir.join(MANIFEST_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return profile,
        Err(error) => {
            profile.warnings.push(format!("{MANIFEST_FILE}: {error}"));
            return profile;
        }
    };
    match toml::from_str::<toml::Table>(&text) {
        Ok(table) => {
            let (use_default, extensions) = read_lists(&table, &[], &mut profile.warnings);
            profile.use_default = use_default;
            profile.extensions = extensions;
        }
        Err(error) => profile
            .warnings
            .push(format!("{MANIFEST_FILE}: {}", error.message())),
    }
    profile
}

/// `use_default` and `extensions` of a manifest (or exported profile),
/// with warnings for unknown keys (`known` beside `name`, `use_default`
/// and `extensions`) and kinds.
fn read_lists(
    table: &toml::Table,
    known: &[&str],
    warnings: &mut Vec<String>,
) -> (Vec<FileKind>, Vec<String>) {
    for key in table.keys() {
        if !["name", "use_default", "extensions"].contains(&key.as_str())
            && !known.contains(&key.as_str())
        {
            warnings.push(format!("unknown key `{key}`"));
        }
    }
    let strings = |key: &str, warnings: &mut Vec<String>| -> Vec<String> {
        match table.get(key) {
            None => Vec::new(),
            Some(toml::Value::Array(items)) => items
                .iter()
                .filter_map(|item| {
                    let s = item.as_str().map(str::to_string);
                    if s.is_none() {
                        warnings.push(format!("`{key}` must list strings"));
                    }
                    s
                })
                .collect(),
            Some(_) => {
                warnings.push(format!("`{key}` must be a list"));
                Vec::new()
            }
        }
    };
    let mut use_default = Vec::new();
    for id in strings("use_default", warnings) {
        match FileKind::from_id(&id) {
            Some(kind) if !use_default.contains(&kind) => use_default.push(kind),
            Some(_) => {}
            None => warnings.push(format!("unknown file “{id}” in `use_default`")),
        }
    }
    (use_default, strings("extensions", warnings))
}

#[cfg(test)]
mod tests;
