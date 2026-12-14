//! Installing: download a `.tar.gz` (https, or `file://` for local
//! registries), check its sha256, unpack it into `.staging/`, validate
//! the manifest, then — once the user has granted its capabilities —
//! rename it into `installed/<id>` in one step. Anything that fails, or
//! a [`Staged`] install that is dropped, leaves `installed/` untouched.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha256};

use super::capabilities::Capabilities;
use super::index::IndexVersion;
use super::manifest::{MANIFEST_FILE, Manifest, safe_relative};
use super::store::{ExtensionDirs, ExtensionStore};

/// Downloads above this size are refused.
pub const MAX_DOWNLOAD_BYTES: u64 = 64 * 1024 * 1024;
/// Unpacked archives above this size are refused.
pub const MAX_UNPACKED_BYTES: u64 = 256 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(120);

/// The bytes at `url`: `https://` through reqwest (rustls), `file://`
/// from disk. Blocking: call it off the UI thread.
pub fn download(url: &str) -> Result<Vec<u8>, String> {
    if let Some(path) = url.strip_prefix("file://") {
        let size = std::fs::metadata(path)
            .map_err(|e| format!("{path}: {e}"))?
            .len();
        if size > MAX_DOWNLOAD_BYTES {
            return Err("the download is too large".into());
        }
        return std::fs::read(path).map_err(|e| format!("{path}: {e}"));
    }
    if !url.starts_with("https://") {
        return Err(format!("`{url}` is not an https:// URL"));
    }
    let client = reqwest::blocking::Client::builder()
        .timeout(TIMEOUT)
        .user_agent(concat!("FerrumIDE/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())?;
    let response = client
        .get(url)
        .send()
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())?;
    if response.content_length().unwrap_or(0) > MAX_DOWNLOAD_BYTES {
        return Err("the download is too large".into());
    }
    let mut bytes = Vec::new();
    response
        .take(MAX_DOWNLOAD_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_DOWNLOAD_BYTES {
        return Err("the download is too large".into());
    }
    Ok(bytes)
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub fn verify_sha256(bytes: &[u8], expected: &str) -> Result<(), String> {
    let actual = sha256_hex(bytes);
    if actual.eq_ignore_ascii_case(expected.trim()) {
        Ok(())
    } else {
        Err(format!(
            "checksum mismatch: expected {expected}, got {actual}; not installed"
        ))
    }
}

/// A unique folder in `.staging/`.
fn staging_dir(dirs: &ExtensionDirs, prefix: &str) -> Result<PathBuf, String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or_default();
    let dir = dirs
        .staging
        .join(format!("{prefix}-{}-{nanos}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

/// An unpacked, validated extension waiting for [`Staged::commit`].
/// Dropping it deletes it.
#[derive(Debug)]
pub struct Staged {
    dir: PathBuf,
    /// The folder with `extension.toml` (`dir` or its one subfolder).
    root: PathBuf,
    pub manifest: Manifest,
    pub warnings: Vec<String>,
}

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Unpacks `.tar.gz` bytes into `dir`: files and folders only, paths
/// inside `dir`, at most [`MAX_UNPACKED_BYTES`].
fn unpack(bytes: &[u8], dir: &Path) -> Result<(), String> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(bytes));
    let mut total = 0u64;
    for entry in archive.entries().map_err(|e| format!("archive: {e}"))? {
        let mut entry = entry.map_err(|e| format!("archive: {e}"))?;
        let kind = entry.header().entry_type();
        if !(kind.is_file() || kind.is_dir()) {
            // Links, pax headers and devices are skipped.
            continue;
        }
        let path = entry
            .path()
            .map_err(|e| format!("archive: {e}"))?
            .into_owned();
        if !safe_relative(&path.to_string_lossy()) {
            return Err(format!("archive: `{}` leaves the folder", path.display()));
        }
        total += entry.size();
        if total > MAX_UNPACKED_BYTES {
            return Err("archive: too large once unpacked".into());
        }
        entry
            .unpack_in(dir)
            .map_err(|e| format!("archive: {}: {e}", path.display()))?;
    }
    Ok(())
}

/// Unpacks and validates an archive. `expected_id` (from the index) must
/// match the manifest's id.
pub fn stage(
    dirs: &ExtensionDirs,
    bytes: &[u8],
    expected_id: Option<&str>,
) -> Result<Staged, String> {
    let dir = staging_dir(dirs, "install")?;
    let result = stage_in(&dir, bytes, expected_id);
    match result {
        Ok((root, manifest, warnings)) => Ok(Staged {
            dir,
            root,
            manifest,
            warnings,
        }),
        Err(error) => {
            let _ = std::fs::remove_dir_all(&dir);
            Err(error)
        }
    }
}

fn stage_in(
    dir: &Path,
    bytes: &[u8],
    expected_id: Option<&str>,
) -> Result<(PathBuf, Manifest, Vec<String>), String> {
    unpack(bytes, dir)?;
    let root = if dir.join(MANIFEST_FILE).is_file() {
        dir.to_path_buf()
    } else {
        // A release tarball's single top folder (`ocean-1.2.0/`).
        let subs: Vec<PathBuf> = std::fs::read_dir(dir)
            .map_err(|e| e.to_string())?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        match subs.as_slice() {
            [only] if only.join(MANIFEST_FILE).is_file() => only.clone(),
            _ => return Err(format!("the archive has no {MANIFEST_FILE}")),
        }
    };
    let (manifest, warnings) = Manifest::load(&root)?;
    if let Some(id) = expected_id
        && manifest.id != id
    {
        return Err(format!(
            "the archive is extension `{}`, not `{id}`",
            manifest.id
        ));
    }
    if !manifest.is_compatible() {
        return Err(format!(
            "{} {} needs FerrumIDE {}",
            manifest.name, manifest.version, manifest.ferrum
        ));
    }
    Ok((root, manifest, warnings))
}

/// Downloads `version` of `id`, checks its sha256 and stages it.
pub fn fetch(dirs: &ExtensionDirs, id: &str, version: &IndexVersion) -> Result<Staged, String> {
    let bytes = download(&version.url)?;
    verify_sha256(&bytes, &version.sha256)?;
    stage(dirs, &bytes, Some(id))
}

impl Staged {
    /// What the extension asks for.
    pub fn requested(&self) -> &Capabilities {
        &self.manifest.capabilities
    }

    /// What it asks for beyond `store`'s current grant (all of it on a
    /// first install).
    pub fn needs_grant(&self, store: &ExtensionStore) -> Capabilities {
        let granted = store.state.entry(&self.manifest.id).granted;
        self.manifest.capabilities.widening(&granted)
    }

    /// Moves the extension into `installed/<id>` (replacing an older
    /// version) and records `grant`. A failure restores the old version.
    pub fn commit(self, store: &mut ExtensionStore, grant: Capabilities) -> Result<(), String> {
        let id = self.manifest.id.clone();
        let target = store.dirs.installed_dir(&id);
        std::fs::create_dir_all(&store.dirs.installed).map_err(|e| e.to_string())?;
        let old = if target.exists() {
            let old = staging_dir(&store.dirs, "replaced")?.join(&id);
            std::fs::rename(&target, &old).map_err(|e| e.to_string())?;
            Some(old)
        } else {
            None
        };
        if let Err(error) = std::fs::rename(&self.root, &target) {
            if let Some(old) = &old {
                let _ = std::fs::rename(old, &target);
            }
            return Err(error.to_string());
        }
        if let Some(old) = old.as_ref().and_then(|o| o.parent()) {
            let _ = std::fs::remove_dir_all(old);
        }
        store.grant(&id, grant).map_err(|e| e.to_string())?;
        store.reload_one(&target);
        Ok(())
    }
}
