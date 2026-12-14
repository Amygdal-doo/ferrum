//! VS Code's profiles: `User/globalStorage/storage.json` lists them under
//! `userDataProfiles` (`name`, `location`, `useDefaultFlags`); each one's
//! settings, key bindings and snippets are in `User/profiles/<location>/`.
//! Read loosely: a profile with no name or no folder is skipped.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::Source;

/// One VS Code profile that has a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VsCodeProfile {
    pub name: String,
    /// `User/profiles/<location>`: `settings.json`, `keybindings.json`,
    /// `snippets/`, as in `User/` itself.
    pub dir: PathBuf,
    /// `useDefaultFlags`: what the profile reads from VS Code's default
    /// profile (`settings`, `keybindings`, `snippets`, `extensions`, …).
    pub use_default: Vec<String>,
}

impl VsCodeProfile {
    /// The profile as a source for `vscode_import::import`; colour themes
    /// still come from `source`'s extensions folder.
    pub fn source(&self, source: &Source) -> Source {
        Source {
            app: source.app,
            user_dir: self.dir.clone(),
            extensions_dir: source.extensions_dir.clone(),
        }
    }
}

/// The profiles of the editor whose user folder is `user_dir`, in the
/// order VS Code lists them; none without a readable `storage.json`.
pub fn list(user_dir: &Path) -> Vec<VsCodeProfile> {
    let path = user_dir.join("globalStorage/storage.json");
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(storage) = crate::theme::jsonc::parse(&text) else {
        return Vec::new();
    };
    let Some(profiles) = storage["userDataProfiles"].as_array() else {
        return Vec::new();
    };
    profiles
        .iter()
        .filter_map(|p| {
            let name = p["name"].as_str()?.trim();
            if name.is_empty() {
                return None;
            }
            let dir = profile_dir(user_dir, &p["location"])?;
            let use_default = p["useDefaultFlags"]
                .as_object()
                .map(|flags| {
                    flags
                        .iter()
                        .filter(|(_, on)| on.as_bool() == Some(true))
                        .map(|(kind, _)| kind.clone())
                        .collect()
                })
                .unwrap_or_default();
            Some(VsCodeProfile {
                name: name.to_string(),
                dir,
                use_default,
            })
        })
        .collect()
}

/// `location` is the folder name under `User/profiles/` in current VS
/// Code; older ones stored a URI (`{ "fsPath": … }` or `file://…`).
fn profile_dir(user_dir: &Path, location: &Value) -> Option<PathBuf> {
    let text = match location {
        Value::String(s) => s.clone(),
        Value::Object(uri) => uri
            .get("fsPath")
            .or_else(|| uri.get("path"))?
            .as_str()?
            .to_string(),
        _ => return None,
    };
    let text = text.trim();
    let path = match text.strip_prefix("file://") {
        Some(_) => url::Url::parse(text).ok()?.to_file_path().ok()?,
        None => PathBuf::from(text),
    };
    let profiles = user_dir.join("profiles");
    let candidates = [
        path.is_absolute().then(|| path.clone()),
        path.file_name().map(|n| profiles.join(n)),
    ];
    candidates.into_iter().flatten().find(|dir| dir.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_profiles_loosely() {
        let user = tempfile::tempdir().expect("tempdir");
        for dir in ["-6a1b2c3d", "-7e8f", "abs"] {
            std::fs::create_dir_all(user.path().join("profiles").join(dir)).expect("mkdir");
        }
        let absolute = user.path().join("profiles/abs");
        let storage = serde_json::json!({
            "theme": "vs-dark",
            "userDataProfiles": [
                { "name": "Work", "location": "-6a1b2c3d",
                  "useDefaultFlags": { "keybindings": true, "snippets": false } },
                { "name": "Old", "location": { "$mid": 1, "fsPath": "/elsewhere/profiles/-7e8f",
                  "scheme": "file" } },
                { "name": "Uri", "location": url::Url::from_file_path(&absolute)
                    .map(|u| u.to_string()).unwrap_or_default() },
                { "name": "Gone", "location": "-missing" },
                { "name": "  ", "location": "-6a1b2c3d" },
                { "location": "-6a1b2c3d" },
                "junk",
            ],
        });
        std::fs::create_dir_all(user.path().join("globalStorage")).expect("mkdir");
        std::fs::write(
            user.path().join("globalStorage/storage.json"),
            storage.to_string(),
        )
        .expect("write");
        let found = list(user.path());
        let names: Vec<&str> = found.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, vec!["Work", "Old", "Uri"]);
        assert_eq!(found[0].dir, user.path().join("profiles/-6a1b2c3d"));
        assert_eq!(found[0].use_default, vec!["keybindings".to_string()]);
        assert_eq!(found[1].dir, user.path().join("profiles/-7e8f"));
        assert_eq!(found[2].dir, absolute);
    }

    #[test]
    fn no_storage_no_profiles() {
        let user = tempfile::tempdir().expect("tempdir");
        assert!(list(user.path()).is_empty());
        std::fs::create_dir_all(user.path().join("globalStorage")).expect("mkdir");
        std::fs::write(user.path().join("globalStorage/storage.json"), "{ nope").expect("write");
        assert!(list(user.path()).is_empty());
    }
}
