//! Extensions on disk, in `~/.ferrum/editor/extensions/`:
//!
//! - `installed/<id>/`: installed extensions (an `extension.toml` each).
//! - `work/<id>/`: the one folder an extension's code may write.
//! - `index/`: a clone of the registry (see `index`).
//! - `.staging/`: half-done installs; emptied at every load.
//! - `state.toml`: enabled or not, granted capabilities, pinned versions.
//! - `dev.toml`: folders installed for development (loaded in place).
//!
//! An extension is active when it is enabled, meets its `ferrum`
//! requirement and its capabilities are all granted.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::capabilities::Capabilities;
use super::manifest::{MANIFEST_FILE, Manifest};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionDirs {
    pub root: PathBuf,
    pub installed: PathBuf,
    pub work: PathBuf,
    pub index: PathBuf,
    pub staging: PathBuf,
    pub state: PathBuf,
    pub dev: PathBuf,
}

impl ExtensionDirs {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        Self {
            installed: root.join("installed"),
            work: root.join("work"),
            index: root.join("index"),
            staging: root.join(".staging"),
            state: root.join("state.toml"),
            dev: root.join("dev.toml"),
            root,
        }
    }

    pub fn installed_dir(&self, id: &str) -> PathBuf {
        self.installed.join(id)
    }

    /// The extension's writable folder (created on demand).
    pub fn work_dir(&self, id: &str) -> io::Result<PathBuf> {
        let dir = self.work.join(id);
        std::fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    /// Removes what an interrupted install left behind.
    pub fn clean_staging(&self) {
        let _ = std::fs::remove_dir_all(&self.staging);
    }
}

/// Writes `contents` to `path` through a temporary file and a rename.
pub(super) fn write_atomic(path: &Path, contents: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, contents)?;
    std::fs::rename(&tmp, path)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StateEntry {
    pub enabled: bool,
    pub granted: Capabilities,
    /// Updates stop at this version.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pinned: Option<String>,
}

impl Default for StateEntry {
    fn default() -> Self {
        Self {
            enabled: true,
            granted: Capabilities::default(),
            pinned: None,
        }
    }
}

/// `state.toml`: `[extensions.<id>]` tables.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExtensionState {
    pub extensions: BTreeMap<String, StateEntry>,
}

impl ExtensionState {
    /// The saved state; a broken file is reported and treated as empty
    /// (so nothing is active without a fresh grant).
    pub fn load(path: &Path) -> (Self, Option<String>) {
        match std::fs::read_to_string(path) {
            Ok(text) => match toml::from_str(&text) {
                Ok(state) => (state, None),
                Err(e) => (
                    Self::default(),
                    Some(format!("state.toml: {}", e.message())),
                ),
            },
            Err(_) => (Self::default(), None),
        }
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let text = toml::to_string(self).map_err(io::Error::other)?;
        write_atomic(path, &text)
    }

    pub fn entry(&self, id: &str) -> StateEntry {
        self.extensions.get(id).cloned().unwrap_or_default()
    }

    pub fn entry_mut(&mut self, id: &str) -> &mut StateEntry {
        self.extensions.entry(id.to_string()).or_default()
    }
}

/// `dev.toml`: `paths = ["/abs/folder", …]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DevExtensions {
    pub paths: Vec<PathBuf>,
}

impl DevExtensions {
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let text = toml::to_string(self).map_err(io::Error::other)?;
        write_atomic(path, &text)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Active,
    Disabled,
    /// Its `ferrum` requirement excludes this build.
    Incompatible,
    /// It asks for capabilities the user has not granted.
    NeedsPermission,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Installed {
    pub manifest: Manifest,
    pub dir: PathBuf,
    /// Loaded in place from a `dev.toml` folder.
    pub dev: bool,
    pub state: StateEntry,
    pub warnings: Vec<String>,
}

impl Installed {
    pub fn id(&self) -> &str {
        &self.manifest.id
    }

    /// Requested capabilities not granted yet.
    pub fn pending(&self) -> Capabilities {
        self.manifest.capabilities.widening(&self.state.granted)
    }

    pub fn status(&self) -> Status {
        if !self.state.enabled {
            Status::Disabled
        } else if !self.manifest.is_compatible() {
            Status::Incompatible
        } else if !self.pending().is_empty() {
            Status::NeedsPermission
        } else {
            Status::Active
        }
    }

    pub fn is_active(&self) -> bool {
        self.status() == Status::Active
    }
}

/// A folder that is not a usable extension.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Broken {
    pub dir: PathBuf,
    pub error: String,
}

#[derive(Debug, Clone)]
pub struct ExtensionStore {
    pub dirs: ExtensionDirs,
    pub state: ExtensionState,
    pub dev: DevExtensions,
    installed: Vec<Installed>,
    pub broken: Vec<Broken>,
    pub warnings: Vec<String>,
}

impl ExtensionStore {
    /// No extensions (no home folder).
    pub fn empty(dirs: ExtensionDirs) -> Self {
        Self {
            dirs,
            state: ExtensionState::default(),
            dev: DevExtensions::default(),
            installed: Vec::new(),
            broken: Vec::new(),
            warnings: Vec::new(),
        }
    }

    /// Scans `installed/` and the dev folders. A dev folder replaces an
    /// installed extension with the same id.
    pub fn load(dirs: ExtensionDirs) -> Self {
        dirs.clean_staging();
        let (state, warning) = ExtensionState::load(&dirs.state);
        let dev = DevExtensions::load(&dirs.dev);
        let mut store = Self::empty(dirs);
        store.warnings.extend(warning);
        store.state = state;
        store.dev = dev;
        let mut folders: Vec<PathBuf> = std::fs::read_dir(&store.dirs.installed)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        folders.sort();
        for dir in folders {
            store.add_folder(dir, false);
        }
        for dir in store.dev.paths.clone() {
            store.add_folder(dir, true);
        }
        store.installed.sort_by(|a, b| {
            a.manifest
                .name
                .to_lowercase()
                .cmp(&b.manifest.name.to_lowercase())
        });
        store
    }

    fn add_folder(&mut self, dir: PathBuf, dev: bool) {
        let (manifest, warnings) = match Manifest::load(&dir) {
            Ok(loaded) => loaded,
            Err(error) => {
                self.broken.push(Broken { dir, error });
                return;
            }
        };
        if !dev && dir.file_name().and_then(|n| n.to_str()) != Some(manifest.id.as_str()) {
            self.broken.push(Broken {
                error: format!("folder name differs from the id `{}`", manifest.id),
                dir,
            });
            return;
        }
        let state = self.state.entry(&manifest.id);
        self.installed.retain(|i| i.manifest.id != manifest.id);
        self.installed.push(Installed {
            manifest,
            dir,
            dev,
            state,
            warnings,
        });
    }

    /// Re-reads one installed folder (after an install or update); a dev
    /// folder with the same id keeps precedence.
    pub(super) fn reload_one(&mut self, dir: &Path) {
        let id = dir.file_name().map(|n| n.to_string_lossy().to_string());
        if self
            .installed
            .iter()
            .any(|i| i.dev && Some(i.manifest.id.as_str()) == id.as_deref())
        {
            return;
        }
        self.add_folder(dir.to_path_buf(), false);
        self.installed.sort_by(|a, b| {
            a.manifest
                .name
                .to_lowercase()
                .cmp(&b.manifest.name.to_lowercase())
        });
    }

    /// Every extension, by name.
    pub fn installed(&self) -> &[Installed] {
        &self.installed
    }

    pub fn active(&self) -> impl Iterator<Item = &Installed> {
        self.installed.iter().filter(|i| i.is_active())
    }

    pub fn get(&self, id: &str) -> Option<&Installed> {
        self.installed.iter().find(|i| i.manifest.id == id)
    }

    fn update_state(&mut self, id: &str, change: impl FnOnce(&mut StateEntry)) -> io::Result<()> {
        change(self.state.entry_mut(id));
        self.state.save(&self.dirs.state)?;
        let entry = self.state.entry(id);
        if let Some(installed) = self.installed.iter_mut().find(|i| i.manifest.id == id) {
            installed.state = entry;
        }
        Ok(())
    }

    pub fn set_enabled(&mut self, id: &str, enabled: bool) -> io::Result<()> {
        self.update_state(id, |entry| entry.enabled = enabled)
    }

    /// Grants `capabilities` (replacing the previous grant).
    pub fn grant(&mut self, id: &str, capabilities: Capabilities) -> io::Result<()> {
        self.update_state(id, |entry| entry.granted = capabilities)
    }

    pub fn pin(&mut self, id: &str, version: Option<String>) -> io::Result<()> {
        self.update_state(id, |entry| entry.pinned = version)
    }

    /// Adds a dev folder (validated) and returns its manifest.
    pub fn add_dev(&mut self, dir: &Path) -> Result<Manifest, String> {
        let dir = dir
            .canonicalize()
            .map_err(|e| format!("{}: {e}", dir.display()))?;
        if !dir.join(MANIFEST_FILE).is_file() {
            return Err(format!("{} has no {MANIFEST_FILE}", dir.display()));
        }
        let (manifest, _) = Manifest::load(&dir)?;
        if !self.dev.paths.contains(&dir) {
            self.dev.paths.push(dir.clone());
            self.dev.save(&self.dirs.dev).map_err(|e| e.to_string())?;
        }
        self.add_folder(dir, true);
        Ok(manifest)
    }

    /// Removes an extension: its folder (or its dev entry), its work
    /// folder and its state.
    pub fn uninstall(&mut self, id: &str) -> Result<(), String> {
        let installed = self
            .get(id)
            .cloned()
            .ok_or_else(|| format!("`{id}` is not installed"))?;
        if installed.dev {
            self.dev.paths.retain(|p| *p != installed.dir);
            self.dev.save(&self.dirs.dev).map_err(|e| e.to_string())?;
        } else {
            // Rename first so a failed delete never leaves half a folder
            // that still loads.
            std::fs::create_dir_all(&self.dirs.staging).map_err(|e| e.to_string())?;
            let trash = self.dirs.staging.join(format!("uninstall-{id}"));
            let _ = std::fs::remove_dir_all(&trash);
            std::fs::rename(&installed.dir, &trash).map_err(|e| e.to_string())?;
            let _ = std::fs::remove_dir_all(&trash);
        }
        let _ = std::fs::remove_dir_all(self.dirs.work.join(id));
        self.state.extensions.remove(id);
        self.state
            .save(&self.dirs.state)
            .map_err(|e| e.to_string())?;
        self.installed.retain(|i| i.manifest.id != id);
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::extensions::capabilities::WORKTREE_READ;

    pub(crate) fn write_extension(dir: &Path, id: &str, extra: &str) {
        std::fs::create_dir_all(dir).expect("mkdir");
        std::fs::write(
            dir.join(MANIFEST_FILE),
            format!(
                "id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\nschema = 1\nferrum = \"*\"\n{extra}"
            ),
        )
        .expect("write manifest");
    }

    #[test]
    fn layout_under_the_root() {
        let dirs = ExtensionDirs::new("/x/extensions");
        assert_eq!(
            dirs.installed_dir("a"),
            Path::new("/x/extensions/installed/a")
        );
        assert_eq!(dirs.state, Path::new("/x/extensions/state.toml"));
        assert_eq!(dirs.dev, Path::new("/x/extensions/dev.toml"));
        assert_eq!(dirs.index, Path::new("/x/extensions/index"));
        assert_eq!(dirs.work.join("a"), Path::new("/x/extensions/work/a"));
    }

    #[test]
    fn loads_enables_grants_and_uninstalls() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dirs = ExtensionDirs::new(tmp.path().join("extensions"));
        write_extension(&dirs.installed_dir("plain"), "plain", "");
        write_extension(
            &dirs.installed_dir("reader"),
            "reader",
            "[capabilities]\nfs = [\"worktree:read\"]",
        );
        write_extension(&dirs.installed_dir("wrong-name"), "other", "");
        std::fs::create_dir_all(dirs.installed_dir("empty")).expect("mkdir");
        std::fs::create_dir_all(dirs.staging.join("leftover")).expect("mkdir");

        let mut store = ExtensionStore::load(dirs.clone());
        assert!(!dirs.staging.exists(), "staging is cleaned");
        let ids: Vec<&str> = store.installed().iter().map(Installed::id).collect();
        assert_eq!(ids, ["plain", "reader"]);
        assert_eq!(store.broken.len(), 2);
        assert_eq!(
            store.get("plain").map(Installed::status),
            Some(Status::Active)
        );
        assert_eq!(
            store.get("reader").map(Installed::status),
            Some(Status::NeedsPermission)
        );

        let mut read = Capabilities::default();
        read.fs.insert(WORKTREE_READ.into());
        store.grant("reader", read).expect("grant");
        store.set_enabled("plain", false).expect("disable");
        let store2 = ExtensionStore::load(dirs.clone());
        assert_eq!(
            store2.get("reader").map(Installed::status),
            Some(Status::Active)
        );
        assert_eq!(
            store2.get("plain").map(Installed::status),
            Some(Status::Disabled)
        );
        assert_eq!(store2.active().count(), 1);

        // An update asking for more needs a new grant.
        write_extension(
            &dirs.installed_dir("reader"),
            "reader",
            "[capabilities]\nfs = [\"worktree:read\"]\nnetwork = [\"x.dev\"]",
        );
        let store3 = ExtensionStore::load(dirs.clone());
        let reader = store3.get("reader").expect("reader");
        assert_eq!(reader.status(), Status::NeedsPermission);
        assert_eq!(reader.pending().network.len(), 1);
        assert!(reader.pending().fs.is_empty());

        dirs.work_dir("plain").expect("work");
        store.uninstall("plain").expect("uninstall");
        assert!(!dirs.installed_dir("plain").exists());
        assert!(!dirs.work.join("plain").exists());
        assert!(store.get("plain").is_none());
        assert!(store.uninstall("plain").is_err());
        assert!(
            !ExtensionState::load(&dirs.state)
                .0
                .extensions
                .contains_key("plain")
        );
    }

    #[test]
    fn dev_folders_load_in_place_and_win() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dirs = ExtensionDirs::new(tmp.path().join("extensions"));
        write_extension(
            &dirs.installed_dir("ocean"),
            "ocean",
            "description = \"installed\"",
        );
        let dev = tmp.path().join("src/ocean");
        write_extension(&dev, "ocean", "description = \"dev\"");
        let mut store = ExtensionStore::load(dirs.clone());
        store.add_dev(&dev).expect("dev install");
        assert!(store.add_dev(&tmp.path().join("missing")).is_err());

        let store = ExtensionStore::load(dirs.clone());
        let ocean = store.get("ocean").expect("ocean");
        assert!(ocean.dev);
        assert_eq!(ocean.manifest.description, "dev");
        assert_eq!(store.installed().len(), 1);

        let mut store = store;
        store.uninstall("ocean").expect("remove dev");
        assert!(dev.exists(), "a dev folder is never deleted");
        assert!(DevExtensions::load(&dirs.dev).paths.is_empty());
    }

    #[test]
    fn broken_state_is_reported() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dirs = ExtensionDirs::new(tmp.path());
        std::fs::write(&dirs.state, "[extensions").expect("write");
        let store = ExtensionStore::load(dirs);
        assert_eq!(store.warnings.len(), 1);
    }
}
