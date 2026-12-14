//! Making a connection: [`RemoteConnector`] (a global, so tests put a
//! loopback one in its place) turns a [`RemoteTarget`] into a connected
//! `RemoteHost` on a background thread, reporting progress lines that go
//! to the notice and the connection log.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use ferrum_ui::prelude::*;
use ferrumeditor_core::host::Host;
use ferrumeditor_core::session::{RemoteTarget, Session};
use ferrumeditor_remote::devcontainer::{self, Docker};
use ferrumeditor_remote::ssh::{self, SshOptions, SshTarget, SshTransport};
use ferrumeditor_remote::{
    Askpass, Installer, RemoteHost, ServerBinaries, askpass::AskpassHandler, connect_installing,
};
use futures::StreamExt as _;

use super::super::Workspace;

/// A connection that is up.
pub(crate) struct Connected {
    pub host: Arc<RemoteHost>,
    /// Where to open without asking (a container's workspace folder), or
    /// what to offer first (the remote home over SSH).
    pub folder: Option<PathBuf>,
    /// Ports to forward: (host as seen from the remote side, port).
    pub forward_ports: Vec<(String, u16)>,
}

/// Connects to a target, calling `progress` with one line per step.
/// Blocking; runs on a background thread.
pub(crate) type ConnectFn =
    Arc<dyn Fn(&RemoteTarget, &mut dyn FnMut(&str)) -> io::Result<Connected> + Send + Sync>;

/// How the app reaches remote machines.
#[derive(Clone)]
pub(crate) struct RemoteConnector {
    pub connect: ConnectFn,
    /// `~/.ssh/config` hosts: (alias, address) for the host picker.
    pub hosts: Arc<dyn Fn() -> Vec<(String, String)> + Send + Sync>,
}

impl gpui::Global for RemoteConnector {}

impl RemoteConnector {
    /// The installed connector, else the system one (ssh and docker).
    /// Tests that install none can't reach anything.
    pub(crate) fn global(cx: &App) -> Self {
        if let Some(connector) = cx.try_global::<Self>() {
            return connector.clone();
        }
        if cfg!(test) {
            return Self {
                connect: Arc::new(|_, _| Err(io::Error::other("no remote connector in tests"))),
                hosts: Arc::new(Vec::new),
            };
        }
        Self::system(super::askpass_handler(cx))
    }

    /// The system `ssh` (prompts answered by `askpass`) and `docker`.
    fn system(askpass: Option<AskpassHandler>) -> Self {
        Self {
            connect: Arc::new(move |target, progress| match target {
                RemoteTarget::Ssh { host } => connect_ssh(host, askpass.clone(), progress),
                RemoteTarget::Container { local_folder } => {
                    connect_container(local_folder, progress)
                }
            }),
            hosts: Arc::new(|| {
                ssh::config_hosts()
                    .into_iter()
                    .map(|h| {
                        let address = match (&h.user, &h.hostname) {
                            (Some(user), Some(name)) => format!("{user}@{name}"),
                            (None, Some(name)) => name.clone(),
                            _ => String::new(),
                        };
                        (h.alias, address)
                    })
                    .collect()
            }),
        }
    }
}

fn installer() -> io::Result<Installer> {
    let binaries = ServerBinaries::locate().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "the ferrum-remote-server builds were not found next to the app",
        )
    })?;
    Ok(Installer::new(binaries))
}

/// The remote side's home (its login environment's `HOME`).
fn home_of(host: &RemoteHost) -> Option<PathBuf> {
    host.login_env()
        .get("HOME")
        .filter(|h| h.starts_with('/'))
        .map(PathBuf::from)
        .or_else(|| host.fs().canonicalize(std::path::Path::new(".")).ok())
}

fn connect_ssh(
    host: &str,
    askpass: Option<AskpassHandler>,
    progress: &mut dyn FnMut(&str),
) -> io::Result<Connected> {
    let options = SshOptions {
        askpass: askpass.and_then(|handler| {
            std::env::current_exe().ok().map(|exe| Askpass {
                program: exe,
                handler,
            })
        }),
        ..SshOptions::default()
    };
    let transport = SshTransport::new(SshTarget::alias(host), installer()?, options);
    progress(&format!("Checking ferrum-remote-server on {host}…"));
    let installed = transport.ensure_installed()?;
    if installed.uploaded {
        progress(&format!(
            "Installed ferrum-remote-server ({}) at {}",
            installed.platform, installed.path
        ));
    }
    progress("Starting the server…");
    let remote = connect_installing(transport.target().host_id(), transport)?;
    let folder = home_of(&remote);
    Ok(Connected {
        host: Arc::new(remote),
        folder,
        forward_ports: Vec::new(),
    })
}

fn connect_container(
    folder: &std::path::Path,
    progress: &mut dyn FnMut(&str),
) -> io::Result<Connected> {
    let docker = Docker::detect()?;
    let forward_ports = devcontainer::load(folder)
        .map(|(_, config)| {
            config
                .forward_ports
                .into_iter()
                .map(|p| (p.host.unwrap_or_else(|| "127.0.0.1".into()), p.port))
                .collect()
        })
        .unwrap_or_default();
    let (remote, running) = devcontainer::open(folder, &docker, installer()?, progress)?;
    for warning in &running.warnings {
        progress(&format!("Warning: {warning}"));
    }
    Ok(Connected {
        host: Arc::new(remote),
        folder: Some(PathBuf::from(&running.workspace_folder)),
        forward_ports,
    })
}

/// What to do once connected.
pub(crate) enum AfterConnect {
    /// Ask which folder to open (SSH).
    AskFolder,
    /// Open this folder.
    Open(PathBuf),
    /// Open the connection's own folder (a container's workspace folder).
    Default,
    /// Bring back a saved session's folder and tabs in this window.
    Restore(PathBuf, Box<Session>),
}

impl Workspace {
    /// Connects to `target` off the UI thread, showing its progress.
    pub(crate) fn connect_remote(
        &mut self,
        target: RemoteTarget,
        then: AfterConnect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.remote.connecting.is_some() {
            self.info("Already connecting…", cx);
            return;
        }
        let connector = RemoteConnector::global(cx);
        let label = target.label();
        self.remote_log(format!("Connecting to {label}…"));
        self.info(format!("Connecting to {label}…"), cx);
        let (lines, mut progress_rx) = futures::channel::mpsc::unbounded::<String>();
        let job_target = target.clone();
        let job = cx.background_executor().spawn(async move {
            let mut progress = |line: &str| {
                lines.unbounded_send(line.to_string()).ok();
            };
            (connector.connect)(&job_target, &mut progress)
        });
        // Progress lines while it works (ends when the job drops its sender).
        cx.spawn(async move |this, cx| {
            while let Some(line) = progress_rx.next().await {
                let updated = this.update(cx, |this, cx| {
                    this.remote_log(line.clone());
                    this.info(line, cx);
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
        self.remote.connecting = Some(cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            this.update_in(cx, |this, window, cx| {
                this.remote.connecting = None;
                this.connected(target, then, result, window, cx);
            })
            .ok();
        }));
        cx.notify();
    }

    fn connected(
        &mut self,
        target: RemoteTarget,
        then: AfterConnect,
        result: io::Result<Connected>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let connected = match result {
            Ok(connected) => connected,
            Err(error) => {
                let message = format!("Could not connect to {}: {error}", target.label());
                self.remote_log(message.clone());
                self.error(message, cx);
                return;
            }
        };
        match then {
            AfterConnect::AskFolder => self.ask_remote_folder(target, connected, window, cx),
            AfterConnect::Open(path) => self.attach_remote(target, connected, path, window, cx),
            AfterConnect::Default => {
                let path = connected
                    .folder
                    .clone()
                    .unwrap_or_else(|| PathBuf::from("/"));
                self.attach_remote(target, connected, path, window, cx);
            }
            AfterConnect::Restore(path, saved) => {
                self.adopt_remote(target, connected, path, window, cx);
                self.restore_layout(&saved, window, cx);
            }
        }
    }
}
