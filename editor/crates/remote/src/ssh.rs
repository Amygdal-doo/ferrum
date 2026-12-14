//! Reaching a server through the system `ssh` (OpenSSH, an external
//! process: the user's `~/.ssh/config`, agent, ProxyJump and keys all
//! apply).
//!
//! Arguments come from `ferrumterm-net`, as FerrumTerm's ssh tabs do.
//! Probing and uploading go through a ControlMaster socket under the
//! Ferrum user dir (`~/.ferrum/editor/remote/cm/%C`) so they share one
//! login; it is an optimisation only: Windows OpenSSH has none, and a
//! socket that fails is dropped and the command retried without it. The
//! `--stdio` connection itself never uses the master, so it lives and dies
//! on its own.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use ferrumeditor_host::HostId;
use ferrumterm_net::ssh_config::ConfigHost;
use ferrumterm_net::{Host, HostSource, SavedHost};

use crate::askpass::{Askpass, AskpassSession as Session};
use crate::conn::lock;
use crate::install::{Installed, Installer, Probe, RemoteShell, shell_quote};
use crate::runner::{Invocation, Output, Runner, SystemRunner};
use crate::transport::{Connection, Transport};
use crate::{Reinstall, child};

/// A machine to reach with ssh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshTarget {
    pub host: Host,
}

impl SshTarget {
    /// An `~/.ssh/config` alias, or `user@host` (ssh applies the config).
    pub fn alias(alias: impl Into<String>) -> Self {
        let alias = alias.into();
        Self {
            host: Host {
                name: alias.clone(),
                source: HostSource::SshConfig(ConfigHost {
                    alias,
                    ..ConfigHost::default()
                }),
            },
        }
    }

    /// A host saved in FerrumTerm (explicit port, key, jump host).
    pub fn saved(host: SavedHost) -> Self {
        Self {
            host: Host {
                name: host.name.clone(),
                source: HostSource::Saved(host),
            },
        }
    }

    pub fn host_id(&self) -> HostId {
        HostId::Ssh(self.host.name.clone())
    }
}

/// Options every ssh run gets. Without askpass, `BatchMode` keeps ssh from
/// waiting on a prompt nobody sees.
pub fn common_options(batch: bool) -> Vec<String> {
    let mut args: Vec<String> = [
        "-T",
        "-o",
        "ConnectTimeout=15",
        "-o",
        "ServerAliveInterval=15",
        "-o",
        "ServerAliveCountMax=3",
    ]
    .map(String::from)
    .to_vec();
    if batch {
        args.extend(["-o".into(), "BatchMode=yes".into()]);
    }
    args
}

/// Shares one login between probe and upload, kept 60 s after the last.
pub fn control_options(dir: &Path) -> Vec<String> {
    vec![
        "-o".into(),
        "ControlMaster=auto".into(),
        "-o".into(),
        format!("ControlPath={}", dir.join("%C").display()),
        "-o".into(),
        "ControlPersist=60".into(),
    ]
}

/// `ssh <options> [control] <destination> <command>`.
pub fn ssh_args(
    ssh: &str,
    host: &Host,
    control: Option<&Path>,
    batch: bool,
    command: &str,
) -> io::Result<Vec<String>> {
    let mut args = vec![ssh.to_owned()];
    args.extend(common_options(batch));
    if let Some(dir) = control {
        args.extend(control_options(dir));
    }
    args.extend(
        ferrumterm_net::args::destination(host)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?,
    );
    args.push(command.to_owned());
    Ok(args)
}

/// The remote command running `script` in `sh` (the login shell may be
/// fish or anything else; it only has to pass one quoted word on).
pub fn sh_command(script: &str) -> String {
    format!("sh -c {}", shell_quote(script))
}

/// `<Ferrum user dir>/remote/cm` (`$FERRUM_EDITOR_HOME` or
/// `~/.ferrum/editor`); `None` on Windows or when the socket path would be
/// too long for a Unix socket.
pub fn default_control_dir() -> Option<PathBuf> {
    control_dir_for(
        std::env::var_os("FERRUM_EDITOR_HOME"),
        std::env::var_os("HOME"),
    )
}

pub fn control_dir_for(editor_home: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    if cfg!(windows) {
        return None;
    }
    let base = match editor_home.filter(|h| !h.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(home.filter(|h| !h.is_empty())?)
            .join(".ferrum")
            .join("editor"),
    };
    let dir = base.join("remote").join("cm");
    // %C is 40 hex digits; sun_path holds 104 bytes on macOS.
    (dir.as_os_str().len() + 41 < 100).then_some(dir)
}

/// How to run ssh.
#[derive(Clone)]
pub struct SshOptions {
    /// The ssh program.
    pub ssh: String,
    /// ControlMaster directory for probe and upload (`None`: off).
    pub control_dir: Option<PathBuf>,
    pub askpass: Option<Askpass>,
    pub runner: Arc<dyn Runner>,
}

impl Default for SshOptions {
    fn default() -> Self {
        Self {
            ssh: ferrumterm_net::args::ssh_binary(),
            control_dir: default_control_dir(),
            askpass: None,
            runner: Arc::new(SystemRunner),
        }
    }
}

struct Inner {
    target: SshTarget,
    installer: Installer,
    options: SshOptions,
    control: Mutex<Option<PathBuf>>,
    installed: Mutex<Option<Installed>>,
    force: AtomicBool,
}

/// A [`Transport`] that installs the server over ssh when needed, then
/// runs `ssh <host> '<server> --stdio'` per connection. Cheap to clone.
#[derive(Clone)]
pub struct SshTransport {
    inner: Arc<Inner>,
}

impl SshTransport {
    pub fn new(target: SshTarget, installer: Installer, options: SshOptions) -> Self {
        let control = options.control_dir.clone();
        Self {
            inner: Arc::new(Inner {
                target,
                installer,
                options,
                control: Mutex::new(control),
                installed: Mutex::default(),
                force: AtomicBool::new(false),
            }),
        }
    }

    pub fn target(&self) -> &SshTarget {
        &self.inner.target
    }

    /// The platform, home and installed copy on the remote side.
    pub fn probe(&self) -> io::Result<Probe> {
        self.inner.installer.probe(self)
    }

    /// Installs (or reuses) the server; cached until [`Reinstall`].
    pub fn ensure_installed(&self) -> io::Result<Installed> {
        let force = self.inner.force.swap(false, Ordering::SeqCst);
        if !force && let Some(installed) = lock(&self.inner.installed).clone() {
            return Ok(installed);
        }
        match self.inner.installer.ensure(self, force) {
            Ok(installed) => {
                *lock(&self.inner.installed) = Some(installed.clone());
                Ok(installed)
            }
            Err(error) => {
                self.inner.force.fetch_or(force, Ordering::SeqCst);
                Err(error)
            }
        }
    }

    /// The askpass session for one ssh run (`None`: batch mode).
    fn session(&self) -> Option<Session> {
        self.inner
            .options
            .askpass
            .as_ref()
            .and_then(|a| Session::start(a).ok())
    }

    /// The control directory, created private; dropped when it can't be.
    fn control(&self) -> Option<PathBuf> {
        let mut control = lock(&self.inner.control);
        let dir = control.clone()?;
        if prepare_private_dir(&dir).is_err() {
            *control = None;
        }
        control.clone()
    }

    fn invocation(
        &self,
        control: Option<&Path>,
        session: Option<&Session>,
        command: &str,
    ) -> io::Result<Invocation> {
        let options = &self.inner.options;
        let mut invocation = Invocation::new(
            &options.ssh,
            ssh_args(
                &options.ssh,
                &self.inner.target.host,
                control,
                session.is_none(),
                command,
            )?
            .split_off(1),
        );
        if let Some(session) = session {
            invocation.env = session.env().to_vec();
        }
        Ok(invocation)
    }

    /// The `--stdio` command line for `path` (for tests and logs).
    pub fn stdio_invocation(&self, path: &str) -> io::Result<Invocation> {
        self.invocation(None, None, &stdio_command(path))
    }
}

fn stdio_command(path: &str) -> String {
    format!("{} --stdio", shell_quote(path))
}

fn prepare_private_dir(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// ssh's complaints about the control socket, not the host.
fn control_trouble(output: &Output) -> bool {
    let stderr = String::from_utf8_lossy(&output.stderr).to_lowercase();
    !output.success
        && [
            "controlpath",
            "control socket",
            "controlsocket",
            "mux_",
            "unix_listener",
        ]
        .iter()
        .any(|s| stderr.contains(s))
}

impl RemoteShell for SshTransport {
    fn sh(&self, script: &str, stdin: Option<Vec<u8>>) -> io::Result<Output> {
        let session = self.session();
        let command = sh_command(script);
        let control = self.control();
        let mut invocation = self.invocation(control.as_deref(), session.as_ref(), &command)?;
        invocation.stdin = stdin;
        let output = self.inner.options.runner.run(&invocation)?;
        if control.is_none() || !control_trouble(&output) {
            return Ok(output);
        }
        *lock(&self.inner.control) = None;
        let mut retry = self.invocation(None, session.as_ref(), &command)?;
        retry.stdin = invocation.stdin;
        self.inner.options.runner.run(&retry)
    }

    fn label(&self) -> String {
        format!("ssh {}", self.inner.target.host.name)
    }
}

impl Transport for SshTransport {
    fn connect(&self) -> io::Result<Connection> {
        let installed = self.ensure_installed()?;
        let session = self.session();
        let invocation =
            self.invocation(None, session.as_ref(), &stdio_command(&installed.path))?;
        let keep = session.map(|s| Box::new(s) as Box<dyn Send>);
        child::spawn(&invocation, &self.label(), keep)
    }
}

impl Reinstall for SshTransport {
    fn reinstall(&self) -> io::Result<()> {
        self.inner.force.store(true, Ordering::SeqCst);
        self.ensure_installed().map(|_| ())
    }
}
