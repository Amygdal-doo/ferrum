//! The registry: a git repository with one `extensions/<id>.toml` per
//! extension, cloned into `extensions/index/` with the system `git`:
//!
//! ```toml
//! name = "Ocean"
//! description = "A blue theme"
//! repository = "https://github.com/ada/ocean"
//!
//! [[versions]]
//! version = "1.2.0"
//! ferrum = ">=0.1"
//! url = "https://github.com/ada/ocean/releases/download/v1.2.0/ocean.tar.gz"
//! sha256 = "…"                     # of the .tar.gz
//! [versions.capabilities]          # optional: shown before download
//! fs = ["worktree:read"]
//! ```

use std::path::Path;
use std::process::Command;

use semver::{Version, VersionReq};
use serde::Deserialize;

use super::capabilities::Capabilities;
use super::manifest::{compatible, valid_id};
use super::store::ExtensionStore;

/// The registry cloned when none is configured.
pub const DEFAULT_INDEX_URL: &str = "https://github.com/Amygdal-doo/ferrum-extensions.git";
/// Overrides the registry URL (tests, mirrors).
pub const INDEX_ENV: &str = "FERRUM_EXTENSIONS_INDEX";

/// `$FERRUM_EXTENSIONS_INDEX`, else [`DEFAULT_INDEX_URL`].
pub fn index_url() -> String {
    std::env::var(INDEX_ENV)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_INDEX_URL.to_string())
}

#[derive(Debug, Clone, PartialEq)]
pub struct IndexVersion {
    pub version: Version,
    pub ferrum: VersionReq,
    pub url: String,
    pub sha256: String,
    pub capabilities: Capabilities,
}

impl IndexVersion {
    pub fn is_compatible(&self) -> bool {
        compatible(&self.ferrum)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct IndexEntry {
    pub id: String,
    pub name: String,
    pub description: String,
    pub repository: Option<String>,
    /// Newest first.
    pub versions: Vec<IndexVersion>,
}

impl IndexEntry {
    /// The newest version this build can run.
    pub fn latest_compatible(&self) -> Option<&IndexVersion> {
        self.versions.iter().find(|v| v.is_compatible())
    }
}

#[derive(Debug, Deserialize)]
struct RawVersion {
    version: String,
    ferrum: String,
    url: String,
    sha256: String,
    #[serde(default)]
    capabilities: Capabilities,
}

#[derive(Debug, Deserialize)]
struct RawEntry {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    repository: Option<String>,
    #[serde(default)]
    versions: Vec<RawVersion>,
}

fn is_sha256(hex: &str) -> bool {
    hex.len() == 64 && hex.chars().all(|c| c.is_ascii_hexdigit())
}

/// Parses `extensions/<id>.toml`.
pub fn parse_entry(id: &str, source: &str) -> Result<IndexEntry, String> {
    if !valid_id(id) {
        return Err(format!("`{id}` is not a valid extension id"));
    }
    let raw: RawEntry = toml::from_str(source).map_err(|e| e.message().to_string())?;
    let mut versions = Vec::new();
    for v in raw.versions {
        let version =
            Version::parse(&v.version).map_err(|e| format!("version `{}`: {e}", v.version))?;
        let ferrum =
            VersionReq::parse(&v.ferrum).map_err(|e| format!("ferrum `{}`: {e}", v.ferrum))?;
        if !is_sha256(&v.sha256) {
            return Err(format!("version {version}: sha256 is not 64 hex digits"));
        }
        if !(v.url.starts_with("https://") || v.url.starts_with("file://")) {
            return Err(format!("version {version}: url must be https://"));
        }
        versions.push(IndexVersion {
            version,
            ferrum,
            url: v.url,
            sha256: v.sha256.to_ascii_lowercase(),
            capabilities: v.capabilities,
        });
    }
    versions.sort_by(|a, b| b.version.cmp(&a.version));
    Ok(IndexEntry {
        id: id.to_string(),
        name: raw.name,
        description: raw.description,
        repository: raw.repository,
        versions,
    })
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Index {
    entries: Vec<IndexEntry>,
    pub warnings: Vec<String>,
}

impl Index {
    /// Reads `<dir>/extensions/*.toml` (a missing folder is an empty index).
    pub fn load(dir: &Path) -> Self {
        let mut index = Self::default();
        let mut paths: Vec<_> = std::fs::read_dir(dir.join("extensions"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "toml"))
            .collect();
        paths.sort();
        for path in paths {
            let id = path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            let parsed = std::fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|source| parse_entry(&id, &source));
            match parsed {
                Ok(entry) => index.entries.push(entry),
                Err(error) => index.warnings.push(format!("index/{id}.toml: {error}")),
            }
        }
        index
    }

    pub fn entries(&self) -> &[IndexEntry] {
        &self.entries
    }

    pub fn get(&self, id: &str) -> Option<&IndexEntry> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// Entries whose id, name or description contain every word of
    /// `query` (case-insensitive).
    pub fn search(&self, query: &str) -> Vec<&IndexEntry> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        self.entries
            .iter()
            .filter(|e| {
                let text = format!("{} {} {}", e.id, e.name, e.description).to_lowercase();
                words.iter().all(|w| text.contains(w))
            })
            .collect()
    }

    /// Newer compatible versions of installed (not dev, not pinned)
    /// extensions.
    pub fn updates(&self, store: &ExtensionStore) -> Vec<Update> {
        store
            .installed()
            .iter()
            .filter(|i| !i.dev && i.state.pinned.is_none())
            .filter_map(|i| {
                let latest = self.get(i.id())?.latest_compatible()?;
                (latest.version > i.manifest.version).then(|| Update {
                    id: i.id().to_string(),
                    installed: i.manifest.version.clone(),
                    available: latest.clone(),
                })
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Update {
    pub id: String,
    pub installed: Version,
    pub available: IndexVersion,
}

fn git(args: &[&str], dir: Option<&Path>) -> Result<(), String> {
    let mut command = Command::new("git");
    if let Some(dir) = dir {
        command.arg("-C").arg(dir);
    }
    let output = command
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|e| format!("git: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "git {}: {}",
            args.first().copied().unwrap_or_default(),
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

/// Clones the registry at `url` into `dir`, or brings an existing clone
/// up to date (shallow; local changes are dropped). A failed first clone
/// leaves no folder behind.
pub fn sync(url: &str, dir: &Path) -> Result<(), String> {
    if dir.join(".git").exists() {
        git(&["fetch", "--depth", "1", "--quiet", url], Some(dir))?;
        return git(&["reset", "--hard", "--quiet", "FETCH_HEAD"], Some(dir));
    }
    let parent = dir.parent().ok_or("index folder has no parent")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let tmp = parent.join(".index-clone");
    let _ = std::fs::remove_dir_all(&tmp);
    let tmp_arg = tmp.to_string_lossy().to_string();
    if let Err(error) = git(&["clone", "--depth", "1", "--quiet", url, &tmp_arg], None) {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(error);
    }
    let _ = std::fs::remove_dir_all(dir);
    std::fs::rename(&tmp, dir).map_err(|e| e.to_string())
}
