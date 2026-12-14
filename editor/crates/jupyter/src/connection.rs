//! Connection files: the ports and key a kernel listens on, written where
//! only the user can read them (mode 0600), and the kernel's command line
//! with `{connection_file}` filled in.

use std::io::Write as _;
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{JupyterError, Result};
use crate::wire::Signer;

/// The five sockets of a kernel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Channel {
    Shell,
    Control,
    IoPub,
    Stdin,
    Heartbeat,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionInfo {
    pub ip: String,
    pub transport: String,
    pub shell_port: u16,
    pub iopub_port: u16,
    pub stdin_port: u16,
    pub control_port: u16,
    pub hb_port: u16,
    pub key: String,
    pub signature_scheme: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kernel_name: Option<String>,
}

impl ConnectionInfo {
    /// Five free ports on 127.0.0.1 and a fresh random key. The ports are
    /// free now; another process could take one before the kernel binds it
    /// (the same race jupyter_client has).
    pub fn allocate(kernel_name: Option<&str>) -> Result<Self> {
        let listeners = (0..5)
            .map(|_| TcpListener::bind((Ipv4Addr::LOCALHOST, 0)))
            .collect::<std::io::Result<Vec<_>>>()?;
        let ports = listeners
            .iter()
            .map(|l| l.local_addr().map(|a| a.port()))
            .collect::<std::io::Result<Vec<_>>>()?;
        Ok(Self {
            ip: "127.0.0.1".into(),
            transport: "tcp".into(),
            shell_port: ports[0],
            iopub_port: ports[1],
            stdin_port: ports[2],
            control_port: ports[3],
            hb_port: ports[4],
            key: uuid::Uuid::new_v4().to_string(),
            signature_scheme: "hmac-sha256".into(),
            kernel_name: kernel_name.map(str::to_string),
        })
    }

    pub fn port(&self, channel: Channel) -> u16 {
        match channel {
            Channel::Shell => self.shell_port,
            Channel::Control => self.control_port,
            Channel::IoPub => self.iopub_port,
            Channel::Stdin => self.stdin_port,
            Channel::Heartbeat => self.hb_port,
        }
    }

    /// The ZeroMQ endpoint of a channel. Only TCP is supported.
    pub fn endpoint(&self, channel: Channel) -> Result<String> {
        if self.transport != "tcp" {
            return Err(JupyterError::Unsupported(format!(
                "transport `{}`",
                self.transport
            )));
        }
        Ok(format!("tcp://{}:{}", self.ip, self.port(channel)))
    }

    pub fn signer(&self) -> Result<Signer> {
        Ok(Signer::new(&self.signature_scheme, &self.key)?)
    }

    /// Writes `kernel-<id>.json` in `dir`, readable only by the user.
    pub fn write_file(&self, dir: &Path) -> Result<PathBuf> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join(format!("kernel-{}.json", uuid::Uuid::new_v4()));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&path)?;
        file.write_all(&serde_json::to_vec_pretty(self)?)?;
        Ok(path)
    }

    pub fn read_file(path: &Path) -> Result<Self> {
        Ok(serde_json::from_slice(&std::fs::read(path)?)?)
    }
}

/// The kernel's command line: `{connection_file}` and `{resource_dir}`
/// replaced.
pub fn expand_argv(
    argv: &[String],
    connection_file: &Path,
    resource_dir: Option<&Path>,
) -> Vec<String> {
    let connection_file = connection_file.to_string_lossy();
    let resource_dir = resource_dir.map(|d| d.to_string_lossy().into_owned());
    argv.iter()
        .map(|arg| {
            let arg = arg.replace("{connection_file}", &connection_file);
            match &resource_dir {
                Some(dir) => arg.replace("{resource_dir}", dir),
                None => arg,
            }
        })
        .collect()
}

/// Where Jupyter keeps connection files: `$JUPYTER_RUNTIME_DIR`, else the
/// platform's Jupyter runtime folder.
pub fn runtime_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("JUPYTER_RUNTIME_DIR") {
        return PathBuf::from(dir);
    }
    crate::discovery::user_data_dir()
        .map(|d| d.join("runtime"))
        .unwrap_or_else(|| std::env::temp_dir().join("jupyter-runtime"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allocates_distinct_ports_and_writes_a_private_file() {
        let info = ConnectionInfo::allocate(Some("python3")).expect("ports");
        let mut ports: Vec<_> = [
            Channel::Shell,
            Channel::Control,
            Channel::IoPub,
            Channel::Stdin,
            Channel::Heartbeat,
        ]
        .iter()
        .map(|c| info.port(*c))
        .collect();
        ports.sort_unstable();
        ports.dedup();
        assert_eq!(ports.len(), 5);
        assert_eq!(
            info.endpoint(Channel::Shell).expect("tcp"),
            format!("tcp://127.0.0.1:{}", info.shell_port)
        );

        let dir = tempfile::tempdir().expect("tempdir");
        let path = info.write_file(dir.path()).expect("written");
        assert_eq!(ConnectionInfo::read_file(&path).expect("read"), info);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).expect("meta").permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn expands_the_connection_file() {
        let argv = [
            "python",
            "-m",
            "ipykernel_launcher",
            "-f",
            "{connection_file}",
            "--rd={resource_dir}",
        ]
        .map(String::from);
        let out = expand_argv(&argv, Path::new("/run/k.json"), Some(Path::new("/k")));
        assert_eq!(out[4], "/run/k.json");
        assert_eq!(out[5], "--rd=/k");
    }

    #[test]
    fn other_transports_are_unsupported() {
        let mut info = ConnectionInfo::allocate(None).expect("ports");
        info.transport = "ipc".into();
        assert!(info.endpoint(Channel::Shell).is_err());
    }
}
