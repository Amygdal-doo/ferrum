//! A [`Host`] on another machine: every `Fs` call and process is a request
//! to `ferrum-remote-server` over a [`Transport`] (see
//! `ferrumeditor_remote_proto` for the wire).
//!
//! When the connection drops, calls in flight and open process pipes fail
//! with an error (never hang), and later calls fail with `NotConnected`
//! until [`RemoteHost::reconnect`], which also restores every live watch.
//! Processes do not survive a reconnect: the server kills them when its
//! client goes away.
//!
//! Terminals ([`Host::terminal_endpoint`]) and forwarded ports
//! ([`RemoteHost::open_tunnel`]) are tunnels: a channel joined to a socket
//! on the server's side (its embedded FerrumTerm server, or a TCP port).
//!
//! Transports: [`Loopback`] (this machine), [`ssh::SshTransport`],
//! [`devcontainer::DockerExecTransport`] (see [`devcontainer::open`]). Those
//! that put the server on the other side themselves implement
//! [`Reinstall`]; [`connect_installing`] uses it to replace a server that
//! speaks another protocol revision.

pub mod askpass;
pub mod binaries;
mod child;
mod conn;
pub mod devcontainer;
mod forward;
mod fs;
pub mod install;
mod process;
pub mod runner;
pub mod ssh;
pub mod transport;
mod tunnel;

use std::collections::HashMap;
use std::fmt;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, mpsc};

use ferrumeditor_host::{
    Fs, Host, HostId, Process, ProcessSpec, TerminalConnector, TerminalEndpoint, WatchCallback,
};
pub use ferrumeditor_remote_proto::TunnelTarget;
use ferrumeditor_remote_proto::{Hello, Request, Response, WatchId};

pub use askpass::{Askpass, Prompt, askpass_main};
pub use binaries::{Platform, ServerBinaries};
use conn::{Conn, lock};
pub use forward::Forward;
pub use install::{Installed, Installer};
pub use ssh::{SshOptions, SshTarget, SshTransport};
pub use transport::{Connection, Loopback, Transport};
pub use tunnel::Tunnel;

/// The server speaks another protocol revision (re-install it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionMismatch {
    pub client: u32,
    pub server: u32,
    pub server_version: String,
}

impl fmt::Display for VersionMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the remote server {} speaks protocol revision {}, this editor {}",
            self.server_version, self.server, self.client
        )
    }
}

impl std::error::Error for VersionMismatch {}

/// The `VersionMismatch` inside an error from [`RemoteHost::connect`].
pub fn version_mismatch(error: &io::Error) -> Option<&VersionMismatch> {
    error.get_ref()?.downcast_ref()
}

/// A transport that installs the server itself.
pub trait Reinstall {
    /// Uploads the server again, even over a copy that looks current.
    fn reinstall(&self) -> io::Result<()>;
}

/// [`RemoteHost::connect`]; when the server speaks another protocol
/// revision, re-installs it once and connects again.
pub fn connect_installing<T>(id: HostId, transport: T) -> io::Result<RemoteHost>
where
    T: Transport + Reinstall + Clone + 'static,
{
    match RemoteHost::connect(id.clone(), transport.clone()) {
        Err(error) if version_mismatch(&error).is_some() => {
            transport.reinstall()?;
            RemoteHost::connect(id, transport)
        }
        result => result,
    }
}

pub(crate) fn unexpected<T>(response: Response) -> io::Result<T> {
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        format!("unexpected response from the remote server: {response:?}"),
    ))
}

pub(crate) struct WatchEntry {
    path: PathBuf,
    recursive: bool,
    callback: Arc<WatchCallback>,
}

pub(crate) struct Inner {
    id: HostId,
    transport: Box<dyn Transport>,
    conn: Mutex<Option<Arc<Conn>>>,
    watches: Mutex<HashMap<WatchId, WatchEntry>>,
    next_watch: AtomicU64,
    events: mpsc::Sender<(WatchId, Vec<PathBuf>)>,
}

impl Inner {
    fn conn(&self) -> io::Result<Arc<Conn>> {
        match &*lock(&self.conn) {
            Some(conn) if conn.is_alive() => Ok(conn.clone()),
            _ => Err(io::Error::new(
                io::ErrorKind::NotConnected,
                format!("not connected to {}", self.id),
            )),
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(conn) = lock(&self.conn).take() {
            conn.fail();
        }
    }
}

/// A machine reached through `ferrum-remote-server`.
pub struct RemoteHost {
    fs: fs::RemoteFs,
}

impl RemoteHost {
    /// Connects and checks the server's protocol revision (a mismatch is an
    /// `Unsupported` error carrying a [`VersionMismatch`]).
    pub fn connect(id: HostId, transport: impl Transport + 'static) -> io::Result<Self> {
        let (events, rx) = mpsc::channel();
        let inner = Arc::new(Inner {
            id,
            transport: Box::new(transport),
            conn: Mutex::new(None),
            watches: Mutex::default(),
            next_watch: AtomicU64::new(0),
            events,
        });
        let weak = Arc::downgrade(&inner);
        std::thread::Builder::new()
            .name("remote-watch".into())
            .spawn(move || {
                for (watch, paths) in rx {
                    let Some(inner) = weak.upgrade() else { break };
                    let callback = lock(&inner.watches)
                        .get(&watch)
                        .map(|entry| entry.callback.clone());
                    drop(inner);
                    if let Some(callback) = callback {
                        callback(paths);
                    }
                }
            })?;
        let host = Self {
            fs: fs::RemoteFs { inner },
        };
        host.open()?;
        Ok(host)
    }

    fn inner(&self) -> &Arc<Inner> {
        &self.fs.inner
    }

    fn open(&self) -> io::Result<Arc<Conn>> {
        let inner = self.inner();
        let conn = Conn::open(inner.transport.connect()?, inner.events.clone())?;
        *lock(&inner.conn) = Some(conn.clone());
        Ok(conn)
    }

    pub fn is_connected(&self) -> bool {
        self.inner().conn().is_ok()
    }

    /// The server's hello (its version and platform) while connected.
    pub fn server(&self) -> Option<Hello> {
        self.inner().conn().ok().map(|conn| conn.server.clone())
    }

    /// Drops the connection: calls in flight fail, processes on the server
    /// are killed.
    pub fn disconnect(&self) {
        if let Some(conn) = lock(&self.inner().conn).take() {
            conn.fail();
        }
    }

    /// Connects `target` on the server's side (a TCP port as the server
    /// sees it, or its terminal server) and carries its bytes both ways.
    pub fn open_tunnel(&self, target: TunnelTarget) -> io::Result<Tunnel> {
        tunnel::open(&self.inner().conn()?, target)
    }

    /// Forwards `127.0.0.1:local_port` on this machine (another free port
    /// when it is taken) to `host:port` as the remote side sees it.
    pub fn forward_port(&self, local_port: u16, host: &str, port: u16) -> io::Result<Forward> {
        forward::start(Arc::downgrade(self.inner()), local_port, host, port)
    }

    /// Opens a new connection (closing the old one) and restores every live
    /// watch. Watches the server refuses stay registered and are tried
    /// again on the next reconnect; the first such error is returned.
    pub fn reconnect(&self) -> io::Result<()> {
        self.disconnect();
        let conn = self.open()?;
        let watches: Vec<(WatchId, PathBuf, bool)> = lock(&self.inner().watches)
            .iter()
            .map(|(id, entry)| (*id, entry.path.clone(), entry.recursive))
            .collect();
        let mut first_error = None;
        for (watch, path, recursive) in watches {
            let result = conn.call(Request::Watch {
                watch,
                path,
                recursive,
            });
            if let Err(error) = result.and_then(|r| match r {
                Response::Unit => Ok(()),
                other => unexpected(other),
            }) {
                first_error.get_or_insert(error);
            }
        }
        first_error.map_or(Ok(()), Err)
    }
}

impl Host for RemoteHost {
    fn id(&self) -> HostId {
        self.inner().id.clone()
    }

    fn fs(&self) -> &dyn Fs {
        &self.fs
    }

    fn spawn(&self, spec: &ProcessSpec) -> io::Result<Box<dyn Process>> {
        process::spawn(&self.inner().conn()?, spec)
    }

    fn login_env(&self) -> HashMap<String, String> {
        match self.inner().conn().and_then(|c| c.call(Request::LoginEnv)) {
            Ok(Response::Env(env)) => env,
            _ => HashMap::new(),
        }
    }

    /// The server's embedded FerrumTerm server, each connection a tunnel
    /// of the current connection (so it works again after a reconnect).
    fn terminal_endpoint(&self) -> TerminalEndpoint {
        let weak = Arc::downgrade(self.inner());
        let label = self.inner().id.to_string();
        TerminalEndpoint::Remote(TerminalConnector::new(label, move || {
            let inner = weak.upgrade().ok_or_else(conn::lost)?;
            let tunnel = tunnel::open(&inner.conn()?, TunnelTarget::Terminal)?;
            Ok((tunnel.reader, tunnel.writer))
        }))
    }
}
