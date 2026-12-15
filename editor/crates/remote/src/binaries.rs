//! Which `ferrum-remote-server` build to upload, and where the app keeps
//! them.
//!
//! The release ships one server per platform, in one directory:
//!
//! | Remote (`uname -sm`)        | File                                              |
//! |-----------------------------|---------------------------------------------------|
//! | `Linux x86_64`              | `ferrum-remote-server-x86_64-unknown-linux-musl`  |
//! | `Linux aarch64` / `arm64`   | `ferrum-remote-server-aarch64-unknown-linux-musl` |
//! | `Darwin x86_64`             | `ferrum-remote-server-x86_64-apple-darwin`        |
//! | `Darwin arm64`              | `ferrum-remote-server-aarch64-apple-darwin`       |
//!
//! The Linux builds are static (musl), so they run on any distribution and
//! in any container. The directory is `$FERRUM_REMOTE_SERVER_DIR` when set,
//! else the one holding the app's executable, except in a macOS app bundle:
//! there it is `Contents/Resources/remote-server`, since `codesign` can only
//! seal the Linux (ELF) builds as resources. A plain `ferrum-remote-server`
//! in the directory also serves this machine's own platform (a development
//! build next to the app).

use std::ffi::OsString;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

/// Overrides the directory holding the server binaries.
pub const SERVER_DIR_ENV: &str = "FERRUM_REMOTE_SERVER_DIR";

/// The server binary's name, on the remote side too.
pub const SERVER_NAME: &str = "ferrum-remote-server";

/// Where a macOS app bundle keeps the builds, relative to `Contents`.
pub const BUNDLE_DIR: &str = "Resources/remote-server";

/// A platform the server is built for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Platform {
    LinuxX86_64,
    LinuxAarch64,
    MacX86_64,
    MacAarch64,
}

impl Platform {
    pub const ALL: [Platform; 4] = [
        Platform::LinuxX86_64,
        Platform::LinuxAarch64,
        Platform::MacX86_64,
        Platform::MacAarch64,
    ];

    /// From `uname -sm` output (`Linux x86_64`, `Darwin arm64`).
    pub fn from_uname(text: &str) -> Option<Self> {
        let mut words = text.split_whitespace();
        let (os, arch) = (words.next()?, words.next()?);
        Self::from_parts(&os.to_ascii_lowercase(), arch)
    }

    fn from_parts(os: &str, arch: &str) -> Option<Self> {
        let arm = matches!(arch, "aarch64" | "arm64" | "armv8l" | "aarch64_be");
        let x86 = matches!(arch, "x86_64" | "amd64");
        match os {
            "linux" if x86 => Some(Self::LinuxX86_64),
            "linux" if arm => Some(Self::LinuxAarch64),
            "darwin" | "macos" if x86 => Some(Self::MacX86_64),
            "darwin" | "macos" if arm => Some(Self::MacAarch64),
            _ => None,
        }
    }

    /// This machine's platform (`None` on Windows and others).
    pub fn local() -> Option<Self> {
        Self::from_parts(std::env::consts::OS, std::env::consts::ARCH)
    }

    /// The Rust target the build comes from.
    pub fn triple(self) -> &'static str {
        match self {
            Self::LinuxX86_64 => "x86_64-unknown-linux-musl",
            Self::LinuxAarch64 => "aarch64-unknown-linux-musl",
            Self::MacX86_64 => "x86_64-apple-darwin",
            Self::MacAarch64 => "aarch64-apple-darwin",
        }
    }

    /// `ferrum-remote-server-<triple>`.
    pub fn file_name(self) -> String {
        format!("{SERVER_NAME}-{}", self.triple())
    }
}

impl fmt::Display for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::LinuxX86_64 => "Linux x86_64",
            Self::LinuxAarch64 => "Linux aarch64",
            Self::MacX86_64 => "macOS x86_64",
            Self::MacAarch64 => "macOS arm64",
        })
    }
}

/// The directory of server builds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerBinaries {
    pub dir: PathBuf,
}

impl ServerBinaries {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// From the real environment (see the module docs).
    pub fn locate() -> Option<Self> {
        Self::resolve(
            std::env::var_os(SERVER_DIR_ENV),
            std::env::current_exe().ok(),
        )
    }

    /// `env` (the override) when non-empty, else `exe`'s directory, or
    /// [`BUNDLE_DIR`] for an executable in a `.app`'s `Contents/MacOS`.
    pub fn resolve(env: Option<OsString>, exe: Option<PathBuf>) -> Option<Self> {
        if let Some(dir) = env.filter(|d| !d.is_empty()) {
            return Some(Self::new(dir));
        }
        let dir = exe?.parent()?.to_path_buf();
        let contents = dir.parent().filter(|contents| {
            dir.file_name() == Some("MacOS".as_ref())
                && contents.file_name() == Some("Contents".as_ref())
                && contents
                    .parent()
                    .and_then(Path::extension)
                    .is_some_and(|ext| ext == "app")
        });
        Some(match contents {
            Some(contents) => Self::new(contents.join(BUNDLE_DIR)),
            None => Self::new(dir),
        })
    }

    /// The build for `platform`, if present.
    pub fn for_platform(&self, platform: Platform) -> io::Result<PathBuf> {
        self.for_platform_with(platform, Platform::local(), Path::is_file)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    format!(
                        "no ferrum-remote-server for {platform}: expected {} in {}",
                        platform.file_name(),
                        self.dir.display()
                    ),
                )
            })
    }

    /// [`Self::for_platform`] with this machine's platform and the file
    /// check given.
    pub fn for_platform_with(
        &self,
        platform: Platform,
        local: Option<Platform>,
        exists: impl Fn(&Path) -> bool,
    ) -> Option<PathBuf> {
        let exact = self.dir.join(platform.file_name());
        if exists(&exact) {
            return Some(exact);
        }
        let plain = self.dir.join(SERVER_NAME);
        (local == Some(platform) && exists(&plain)).then_some(plain)
    }
}
