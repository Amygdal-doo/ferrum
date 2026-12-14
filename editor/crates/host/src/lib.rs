//! The machine a FerrumIDE project lives on. Everything that touches the
//! project's files or starts a process for it (language servers, git, task
//! detection) goes through a [`Host`], so the same editor can work on this
//! machine ([`LocalHost`]), over SSH or inside a container.
//!
//! The API is blocking: callers run it on a background executor.
//!
//! This crate sits below `ferrumeditor-core` and depends on nothing of it.
//! The plain types the traits speak in (the search query and results, disk
//! stamps, directory entries) live here and core re-exports them, so a
//! remote server can run the very same [`LocalFs`] on the other side.

mod fs;
mod local;
mod login;
mod process;
pub mod query;
pub mod search;

#[cfg(feature = "test-support")]
pub mod conformance;

use std::collections::HashMap;
use std::fmt;
use std::io::{self, Read, Write};
use std::sync::Arc;

pub use fs::{DirEntryInfo, DiskStamp, Fs, Metadata, Watch, WatchCallback};
pub use local::{LocalFs, LocalHost, LocalProcess};
pub use login::login_shell_path;
pub use process::{ExitStatus, Output, Process, ProcessSpec, StdioMode};
pub use query::{FindError, SearchQuery};
pub use search::{FileMatch, LineMatch, ProjectSearchResult, SearchLimits};

/// Which machine a [`Host`] is.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum HostId {
    /// This machine.
    Local,
    /// An `ssh_config` alias (or `user@host`).
    Ssh(String),
    /// A container id or name.
    Container(String),
}

impl HostId {
    pub fn is_local(&self) -> bool {
        matches!(self, HostId::Local)
    }
}

impl fmt::Display for HostId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HostId::Local => f.write_str("local"),
            HostId::Ssh(alias) => write!(f, "ssh:{alias}"),
            HostId::Container(id) => write!(f, "container:{id}"),
        }
    }
}

/// Where a terminal for this host runs.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TerminalEndpoint {
    /// FerrumTerm's server on this machine (shared, or in this process).
    Local,
    /// A FerrumTerm server on the host, reached through a byte stream.
    Remote(TerminalConnector),
}

/// The two halves of a byte stream to a terminal server.
pub type TerminalStream = (Box<dyn Read + Send>, Box<dyn Write + Send>);

type Connect = dyn Fn() -> io::Result<TerminalStream> + Send + Sync;

/// Opens a connection to a host's FerrumTerm server (its client protocol
/// flows over the stream). Blocking.
#[derive(Clone)]
pub struct TerminalConnector {
    label: String,
    connect: Arc<Connect>,
}

impl TerminalConnector {
    pub fn new(
        label: impl Into<String>,
        connect: impl Fn() -> io::Result<TerminalStream> + Send + Sync + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            connect: Arc::new(connect),
        }
    }

    /// Names the host in messages.
    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn connect(&self) -> io::Result<TerminalStream> {
        (self.connect)()
    }
}

impl fmt::Debug for TerminalConnector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TerminalConnector({})", self.label)
    }
}

/// The same connector (clones of it), not two that reach the same host.
impl PartialEq for TerminalConnector {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.connect, &other.connect)
    }
}

impl Eq for TerminalConnector {}

/// A machine projects can be opened on.
pub trait Host: Send + Sync {
    fn id(&self) -> HostId;

    /// The host's file system.
    fn fs(&self) -> &dyn Fs;

    /// Starts a process on the host. Its stdio is piped unless `spec` says
    /// otherwise.
    fn spawn(&self, spec: &ProcessSpec) -> io::Result<Box<dyn Process>>;

    /// The environment of the user's login shell (an app started from the
    /// Dock has a minimal one). At least `PATH` when it could be found;
    /// empty when not. Slow: up to a few seconds.
    fn login_env(&self) -> HashMap<String, String>;

    fn terminal_endpoint(&self) -> TerminalEndpoint;

    /// Runs `spec` to the end and collects its output, like
    /// [`std::process::Command::output`].
    fn output(&self, spec: &ProcessSpec) -> io::Result<Output> {
        process::collect_output(self.spawn(spec)?)
    }
}
