//! Putting `ferrum-remote-server` on the other side: probe the platform and
//! any installed copy, then upload over the same channel when needed.
//!
//! The server lives in `~/.ferrum/remote/<version>/ferrum-remote-server`
//! (one directory per editor version, so versions never overwrite each
//! other). Upload streams the binary to `cat` into a temporary file, checks
//! its sha256 there (`sha256sum`, else `shasum -a 256`; skipped when the
//! remote has neither), and renames it into place. A copy whose sha256
//! matches, or (without a sha tool) whose `--version` matches, is reused.

use std::io;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use sha2::{Digest, Sha256};

use crate::binaries::{Platform, SERVER_NAME, ServerBinaries};
use crate::conn::lock;
use crate::runner::Output;

/// Runs a POSIX `sh` script on the target, with optional stdin.
pub trait RemoteShell {
    fn sh(&self, script: &str, stdin: Option<Vec<u8>>) -> io::Result<Output>;
    /// Names the target in messages (`ssh box`, `container 3f2a…`).
    fn label(&self) -> String;
}

/// What the probe found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    /// `uname -sm` as printed.
    pub uname: String,
    pub platform: Option<Platform>,
    pub home: String,
    /// sha256 of the installed copy (`Some("")` when the remote has no tool).
    pub installed_sha256: Option<String>,
    /// The installed copy's `--version` line.
    pub installed_version: Option<String>,
}

/// Where the server ended up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub path: String,
    pub platform: Platform,
    /// False when an existing copy was reused.
    pub uploaded: bool,
}

/// `'text'` for `sh`.
pub fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `<home>/.ferrum/remote/<version>`.
pub fn install_dir(home: &str, version: &str) -> String {
    format!("{}/.ferrum/remote/{version}", home.trim_end_matches('/'))
}

/// What `--version` prints for `version` at this protocol revision.
pub fn version_line(version: &str) -> String {
    format!(
        "{SERVER_NAME} {version} (protocol revision {})",
        ferrumeditor_remote_proto::REVISION
    )
}

const SHA_OF: &str = r#"( (sha256sum "$1" || shasum -a 256 "$1") 2>/dev/null | cut -d' ' -f1 )"#;

/// Prints `uname -sm`, `home:<dir>` and, for an installed copy,
/// `sha256:<hex>` and `version:<line>`.
pub fn probe_script(version: &str) -> String {
    format!(
        r#"sha() {{ {SHA_OF}; }}
uname -sm
h="${{HOME:-/tmp}}"
printf 'home:%s\n' "$h"
f="$h/.ferrum/remote/{version}/{SERVER_NAME}"
if [ -x "$f" ]; then
  printf 'sha256:%s\n' "$(sha "$f")"
  printf 'version:%s\n' "$("$f" --version 2>/dev/null)"
fi
"#
    )
}

pub fn parse_probe(text: &str) -> io::Result<Probe> {
    let mut lines = text.lines();
    let uname = lines.next().unwrap_or_default().trim().to_owned();
    let mut probe = Probe {
        platform: Platform::from_uname(&uname),
        uname,
        home: String::new(),
        installed_sha256: None,
        installed_version: None,
    };
    for line in lines {
        if let Some(home) = line.strip_prefix("home:") {
            probe.home = home.trim().to_owned();
        } else if let Some(sha) = line.strip_prefix("sha256:") {
            probe.installed_sha256 = Some(sha.trim().to_owned());
        } else if let Some(version) = line.strip_prefix("version:") {
            probe.installed_version = Some(version.trim().to_owned());
        }
    }
    if probe.uname.is_empty() || !probe.home.starts_with('/') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unexpected probe output: {}", text.trim()),
        ));
    }
    Ok(probe)
}

/// Reads stdin into `<dir>/<server>.tmp.<pid>`, checks it against
/// `sha256`, makes it executable and moves it into place. Prints
/// `sha256:<hex>` (empty without a sha tool).
pub fn upload_script(dir: &str, sha256: &str) -> String {
    let dir = shell_quote(dir);
    format!(
        r#"set -e
sha() {{ {SHA_OF}; }}
d={dir}
mkdir -p "$d"
t="$d/{SERVER_NAME}.tmp.$$"
cat > "$t"
s="$(sha "$t")"
if [ -n "$s" ] && [ "$s" != '{sha256}' ]; then
  rm -f "$t"
  echo "checksum mismatch after upload: $s" >&2
  exit 3
fi
chmod +x "$t"
mv -f "$t" "$d/{SERVER_NAME}"
printf 'sha256:%s\n' "$s"
"#
    )
}

/// Installs the server for one editor version from a set of builds.
#[derive(Debug, Clone)]
pub struct Installer {
    pub version: String,
    pub binaries: ServerBinaries,
}

impl Installer {
    /// This editor's version.
    pub fn new(binaries: ServerBinaries) -> Self {
        Self::with_version(env!("CARGO_PKG_VERSION"), binaries)
    }

    pub fn with_version(version: impl Into<String>, binaries: ServerBinaries) -> Self {
        Self {
            version: version.into(),
            binaries,
        }
    }

    fn check_version(&self) -> io::Result<()> {
        let ok = !self.version.is_empty()
            && self
                .version
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+' | '_'));
        if ok {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid server version “{}”", self.version),
            ))
        }
    }

    pub fn probe(&self, shell: &dyn RemoteShell) -> io::Result<Probe> {
        self.check_version()?;
        let out = shell
            .sh(&probe_script(&self.version), None)?
            .check(&format!("probing {}", shell.label()))?;
        parse_probe(&out)
    }

    /// Makes sure the server is installed and returns its path. `force`
    /// uploads even over a matching copy (after a protocol mismatch).
    pub fn ensure(&self, shell: &dyn RemoteShell, force: bool) -> io::Result<Installed> {
        let probe = self.probe(shell)?;
        let platform = probe.platform.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                format!(
                    "{} runs {}, which ferrum-remote-server is not built for",
                    shell.label(),
                    probe.uname
                ),
            )
        })?;
        let local: PathBuf = self.binaries.for_platform(platform)?;
        let bytes = std::fs::read(&local)
            .map_err(|e| io::Error::new(e.kind(), format!("reading {}: {e}", local.display())))?;
        let sha = sha256_hex(&bytes);
        let dir = install_dir(&probe.home, &self.version);
        let path = format!("{dir}/{SERVER_NAME}");
        let reusable = match probe.installed_sha256.as_deref() {
            Some("") => probe.installed_version.as_deref() == Some(&version_line(&self.version)),
            Some(installed) => installed == sha,
            None => false,
        };
        if reusable && !force {
            return Ok(Installed {
                path,
                platform,
                uploaded: false,
            });
        }
        let out = shell
            .sh(&upload_script(&dir, &sha), Some(bytes))?
            .check(&format!("uploading the server to {}", shell.label()))?;
        let reported = out
            .lines()
            .find_map(|l| l.strip_prefix("sha256:"))
            .unwrap_or_default()
            .trim();
        if !reported.is_empty() && reported != sha {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("checksum mismatch after upload to {}", shell.label()),
            ));
        }
        Ok(Installed {
            path,
            platform,
            uploaded: true,
        })
    }
}

/// A transport's installed server, kept between connections until a
/// reinstall is forced.
#[derive(Default)]
pub(crate) struct InstallState {
    installed: Mutex<Option<Installed>>,
    force: AtomicBool,
}

impl InstallState {
    pub(crate) fn ensure(
        &self,
        installer: &Installer,
        shell: &dyn RemoteShell,
    ) -> io::Result<Installed> {
        let force = self.force.swap(false, Ordering::SeqCst);
        if !force && let Some(installed) = lock(&self.installed).clone() {
            return Ok(installed);
        }
        match installer.ensure(shell, force) {
            Ok(installed) => {
                *lock(&self.installed) = Some(installed.clone());
                Ok(installed)
            }
            Err(error) => {
                self.force.fetch_or(force, Ordering::SeqCst);
                Err(error)
            }
        }
    }

    /// The next [`Self::ensure`] uploads.
    pub(crate) fn force(&self) {
        self.force.store(true, Ordering::SeqCst);
    }
}
