//! `~/.ferrum/default-apps.json`, shared by every app and the launcher:
//!
//! ```json
//! { "previous": { "editor": { "type:net.daringfireball.markdown": "com.apple.TextEdit" } },
//!   "terminal": "ghostty",
//!   "editor": "ferrumide" }
//! ```
//!
//! `previous` keeps, per app id and target, the handler that was the
//! default before a Ferrum app was made the default (`null`: none), so
//! "Restore previous" can put it back. `terminal` / `editor` are the
//! preferred apps for "Open in terminal / editor" buttons inside Ferrum.
//! Unknown fields are kept.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::preferred::{EditorChoice, TerminalChoice};

/// The file's name in `~/.ferrum`.
pub const FILE: &str = "default-apps.json";

/// See the module docs.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DefaultApps {
    /// App id → target key → previous handler id.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub previous: BTreeMap<String, BTreeMap<String, Option<String>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal: Option<TerminalChoice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub editor: Option<EditorChoice>,
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

impl DefaultApps {
    /// Reads `path`; empty when it is missing or invalid.
    #[must_use]
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Writes `path` atomically, creating its folder.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        let partial = path.with_extension("json.partial");
        std::fs::write(&partial, json)?;
        std::fs::rename(&partial, path)
    }

    /// Remembers `handler` as the default `app_id` replaced for
    /// `target_key`. The first one recorded is kept: making an app the
    /// default twice must not forget what was there before it.
    pub fn remember(&mut self, app_id: &str, target_key: &str, handler: Option<String>) {
        self.previous
            .entry(app_id.to_owned())
            .or_default()
            .entry(target_key.to_owned())
            .or_insert(handler);
    }

    /// What `app_id` replaced, by target key.
    #[must_use]
    pub fn previous_for(&self, app_id: &str) -> BTreeMap<String, Option<String>> {
        self.previous.get(app_id).cloned().unwrap_or_default()
    }

    /// Forgets what `app_id` replaced for `target_key`.
    pub fn forget(&mut self, app_id: &str, target_key: &str) {
        if let Some(map) = self.previous.get_mut(app_id) {
            map.remove(target_key);
            if map.is_empty() {
                self.previous.remove(app_id);
            }
        }
    }
}

/// `~/.ferrum/default-apps.json` (`$FERRUM_HOME` when set).
#[must_use]
pub fn default_path() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("FERRUM_HOME") {
        return Some(PathBuf::from(dir).join(FILE));
    }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    Some(Path::new(&home).join(".ferrum").join(FILE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_the_first_previous_handler_and_keeps_unknown_fields() {
        let dir = tempfile::tempdir().expect("tmp");
        let path = dir.path().join("nested").join(FILE);
        std::fs::create_dir_all(path.parent().expect("dir")).expect("mkdir");
        std::fs::write(&path, r#"{"future": 7, "terminal": "ghostty"}"#).expect("seed");
        let mut store = DefaultApps::load(&path);
        assert_eq!(store.terminal, Some(TerminalChoice::Ghostty));
        store.remember("editor", "type:a", Some("com.apple.TextEdit".into()));
        store.remember("editor", "type:a", Some("dev.ferrum.editor".into()));
        store.remember("editor", "scheme:x", None);
        store.save(&path).expect("save");
        let again = DefaultApps::load(&path);
        assert_eq!(
            again.previous_for("editor").get("type:a"),
            Some(&Some("com.apple.TextEdit".to_owned()))
        );
        assert_eq!(again.previous_for("editor").get("scheme:x"), Some(&None));
        assert_eq!(again.other.get("future"), Some(&serde_json::json!(7)));
        let mut again = again;
        again.forget("editor", "type:a");
        again.forget("editor", "scheme:x");
        assert!(again.previous.is_empty());
    }

    #[test]
    fn a_broken_file_reads_as_empty() {
        let dir = tempfile::tempdir().expect("tmp");
        let path = dir.path().join(FILE);
        std::fs::write(&path, "{nope").expect("write");
        assert_eq!(DefaultApps::load(&path), DefaultApps::default());
    }
}
