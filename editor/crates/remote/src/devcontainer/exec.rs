//! Reaching a server inside a container: `docker exec -i -u <remoteUser>
//! <id> <path>/ferrum-remote-server --stdio`. The server is installed the
//! same way as over ssh, with `docker exec -i <id> sh -c '…cat > …'`.

use std::io;
use std::sync::Arc;

use ferrumeditor_host::HostId;

use super::plan::exec_args;
use super::run::Docker;
use crate::install::{InstallState, Installed, Installer, Probe, RemoteShell};
use crate::runner::Output;
use crate::transport::{Connection, Transport};
use crate::{Reinstall, child};

struct Inner {
    docker: Docker,
    container: String,
    user: Option<String>,
    installer: Installer,
    state: InstallState,
}

/// A [`Transport`] into a running container. Cheap to clone.
#[derive(Clone)]
pub struct DockerExecTransport {
    inner: Arc<Inner>,
}

impl DockerExecTransport {
    pub fn new(
        docker: Docker,
        container: impl Into<String>,
        user: Option<String>,
        installer: Installer,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                docker,
                container: container.into(),
                user,
                installer,
                state: InstallState::default(),
            }),
        }
    }

    pub fn host_id(&self) -> HostId {
        HostId::Container(self.inner.container.clone())
    }

    pub fn probe(&self) -> io::Result<Probe> {
        self.inner.installer.probe(self)
    }

    /// Installs (or reuses) the server; cached until [`Reinstall`].
    pub fn ensure_installed(&self) -> io::Result<Installed> {
        self.inner.state.ensure(&self.inner.installer, self)
    }

    /// `docker exec` arguments for `argv` as the remote user.
    pub fn exec_args(&self, interactive: bool, argv: &[String]) -> Vec<String> {
        exec_args(
            &self.inner.container,
            self.inner.user.as_deref(),
            None,
            interactive,
            argv,
        )
    }
}

impl RemoteShell for DockerExecTransport {
    fn sh(&self, script: &str, stdin: Option<Vec<u8>>) -> io::Result<Output> {
        let argv = ["sh".to_owned(), "-c".to_owned(), script.to_owned()];
        let mut invocation = self
            .inner
            .docker
            .invocation(self.exec_args(stdin.is_some(), &argv));
        invocation.stdin = stdin;
        self.inner.docker.runner.run(&invocation)
    }

    fn label(&self) -> String {
        let id = &self.inner.container;
        format!("container {}", id.get(..12).unwrap_or(id))
    }
}

impl Transport for DockerExecTransport {
    fn connect(&self) -> io::Result<Connection> {
        let installed = self.ensure_installed()?;
        let argv = [installed.path, "--stdio".to_owned()];
        let invocation = self.inner.docker.invocation(self.exec_args(true, &argv));
        child::spawn(&invocation, &self.label(), None)
    }
}

impl Reinstall for DockerExecTransport {
    fn reinstall(&self) -> io::Result<()> {
        self.inner.state.force();
        self.ensure_installed().map(|_| ())
    }
}
