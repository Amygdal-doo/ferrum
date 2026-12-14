//! Workspace trust: the folders the user trusts, in
//! `~/.ferrum/editor/trusted.json` (`{ "folders": ["/abs/path", …] }`).
//! Trusting a folder trusts everything inside it. Until a project is
//! trusted, FerrumIDE does not run what the project itself defines: task
//! auto-detection (`tasks.json`, `package.json` scripts, Makefiles…),
//! `.vscode/launch.json` configurations, and automatic language server
//! installs. The `workspace_trust` setting (on by default) turns this off.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrustStore {
    folders: Vec<PathBuf>,
}

impl TrustStore {
    /// The trusted folders saved at `store` (none when it is missing or
    /// unreadable).
    pub fn load(store: &Path) -> Self {
        let folders = std::fs::read_to_string(store)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|doc| doc["folders"].as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .collect();
        Self { folders }
    }

    pub fn save(&self, store: &Path) -> std::io::Result<()> {
        if let Some(parent) = store.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let folders: Vec<String> = self
            .folders
            .iter()
            .map(|f| f.to_string_lossy().to_string())
            .collect();
        let text = serde_json::to_string_pretty(&json!({ "folders": folders }))
            .map_err(std::io::Error::other)?;
        crate::files::write_atomic(store, text.as_bytes())
    }

    pub fn folders(&self) -> &[PathBuf] {
        &self.folders
    }

    /// Whether `folder` or one of its parents is trusted.
    pub fn is_trusted(&self, folder: &Path) -> bool {
        let folder = normalize(folder);
        self.folders.iter().any(|f| folder.starts_with(f))
    }

    /// The trusted folder that covers `folder`, if any.
    pub fn covering(&self, folder: &Path) -> Option<&Path> {
        let folder = normalize(folder);
        self.folders
            .iter()
            .find(|f| folder.starts_with(f))
            .map(PathBuf::as_path)
    }

    /// Trusts `folder` (and so everything inside it). Returns `false`
    /// when it already was.
    pub fn trust(&mut self, folder: &Path) -> bool {
        if self.is_trusted(folder) {
            return false;
        }
        let folder = normalize(folder);
        // Folders inside it no longer need their own entry.
        self.folders.retain(|f| !f.starts_with(&folder));
        self.folders.push(folder);
        self.folders.sort();
        true
    }

    /// Stops trusting `folder` and the folders inside it. A trusted
    /// parent still covers it: see [`Self::covering`].
    pub fn untrust(&mut self, folder: &Path) -> bool {
        let folder = normalize(folder);
        let before = self.folders.len();
        self.folders.retain(|f| !f.starts_with(&folder));
        self.folders.len() != before
    }
}

fn normalize(folder: &Path) -> PathBuf {
    folder
        .canonicalize()
        .unwrap_or_else(|_| folder.to_path_buf())
}

/// Whether the project at `folder` may run its own tasks, launch
/// configurations and server installs: always when trust is off
/// (`enabled` false) or there is no project / no place to keep the list.
pub fn allowed(enabled: bool, store: Option<&Path>, folder: Option<&Path>) -> bool {
    match (enabled, store, folder) {
        (true, Some(store), Some(folder)) => TrustStore::load(store).is_trusted(folder),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parents_cover_children_and_the_list_persists() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical");
        let work = root.join("work");
        let app = work.join("app");
        std::fs::create_dir_all(&app).expect("mkdir");
        let store = root.join("editor/trusted.json");

        let mut trust = TrustStore::load(&store);
        assert!(!trust.is_trusted(&app));
        assert!(trust.trust(&app));
        assert!(!trust.trust(&app), "already trusted");
        assert!(trust.is_trusted(&app.join("src")));
        assert!(!trust.is_trusted(&work));
        // Trusting the parent replaces the child's entry.
        assert!(trust.trust(&work));
        assert_eq!(trust.folders(), std::slice::from_ref(&work));
        assert_eq!(trust.covering(&app), Some(work.as_path()));
        trust.save(&store).expect("save");

        let loaded = TrustStore::load(&store);
        assert_eq!(loaded, trust);
        assert!(allowed(true, Some(&store), Some(&app)));
        assert!(!allowed(true, Some(&store), Some(&root.join("other"))));
        assert!(allowed(false, Some(&store), Some(&root.join("other"))));
        assert!(allowed(true, None, Some(&app)));
        assert!(allowed(true, Some(&store), None));

        let mut loaded = loaded;
        assert!(!loaded.untrust(&app), "only the parent is listed");
        assert!(loaded.is_trusted(&app));
        assert!(loaded.untrust(&work));
        assert!(!loaded.is_trusted(&app));
        assert!(
            TrustStore::load(&root.join("missing.json"))
                .folders()
                .is_empty()
        );
    }
}
