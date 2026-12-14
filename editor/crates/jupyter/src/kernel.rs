//! A kernel process we started: launch it from a kernelspec, interrupt it
//! (SIGINT through `kill -INT`, or an `interrupt_request`), restart it and
//! shut it down. The last lines it wrote to stderr are kept for errors.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt as _, BufReader};
use tokio::process::{Child, Command};

use crate::client::KernelClient;
use crate::connection::{ConnectionInfo, expand_argv};
use crate::discovery::{InterruptMode, KernelSpecEntry};
use crate::error::{JupyterError, Result};
use crate::events::KernelInfo;

/// Stderr lines kept.
const STDERR_LINES: usize = 50;

pub struct RunningKernel {
    entry: KernelSpecEntry,
    cwd: PathBuf,
    runtime_dir: PathBuf,
    child: Child,
    connection: ConnectionInfo,
    connection_file: PathBuf,
    client: KernelClient,
    info: KernelInfo,
    stderr: Arc<Mutex<VecDeque<String>>>,
}

impl RunningKernel {
    /// Starts the kernel in `cwd`, writes its connection file to
    /// `runtime_dir`, connects and waits (up to `timeout`) until it answers.
    pub async fn start(
        entry: KernelSpecEntry,
        cwd: &Path,
        runtime_dir: &Path,
        timeout: Duration,
    ) -> Result<Self> {
        let connection = ConnectionInfo::allocate(Some(&entry.name))?;
        let connection_file = connection.write_file(runtime_dir)?;
        let argv = expand_argv(
            &entry.spec.argv,
            &connection_file,
            entry.resource_dir.as_deref(),
        );
        let Some((program, args)) = argv.split_first() else {
            let _ = std::fs::remove_file(&connection_file);
            return Err(JupyterError::Kernel(
                "the kernelspec has an empty argv".into(),
            ));
        };
        let mut child = match Command::new(program)
            .args(args)
            .envs(&entry.spec.env)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
        {
            Ok(child) => child,
            Err(e) => {
                let _ = std::fs::remove_file(&connection_file);
                return Err(e.into());
            }
        };
        let stderr = Arc::new(Mutex::new(VecDeque::new()));
        if let Some(pipe) = child.stderr.take() {
            let lines = stderr.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(pipe).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    let mut lines = lines.lock().unwrap_or_else(|e| e.into_inner());
                    if lines.len() == STDERR_LINES {
                        lines.pop_front();
                    }
                    lines.push_back(line);
                }
            });
        }

        let ready = async {
            let client = KernelClient::connect(&connection).await?;
            let info = client.wait_for_ready(timeout).await?;
            Ok::<_, JupyterError>((client, info))
        };
        let exited = async {
            let status = child.wait().await;
            Err::<(KernelClient, KernelInfo), _>(status)
        };
        let started = tokio::select! {
            ready = tokio::time::timeout(timeout, ready) => ready,
            Err(status) = exited => {
                let _ = std::fs::remove_file(&connection_file);
                let tail = stderr.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect::<Vec<_>>().join("\n");
                let status = status.map(|s| s.to_string()).unwrap_or_else(|e| e.to_string());
                return Err(JupyterError::Kernel(format!("the kernel exited ({status}): {tail}")));
            }
        };
        let (client, info) = match started {
            Ok(Ok(ready)) => ready,
            failed => {
                let _ = child.start_kill();
                let _ = std::fs::remove_file(&connection_file);
                return Err(match failed {
                    Ok(Err(e)) => e,
                    _ => JupyterError::Timeout("the kernel to start"),
                });
            }
        };
        Ok(Self {
            entry,
            cwd: cwd.to_path_buf(),
            runtime_dir: runtime_dir.to_path_buf(),
            child,
            connection,
            connection_file,
            client,
            info,
            stderr,
        })
    }

    pub fn client(&self) -> &KernelClient {
        &self.client
    }

    pub fn info(&self) -> &KernelInfo {
        &self.info
    }

    pub fn spec(&self) -> &KernelSpecEntry {
        &self.entry
    }

    pub fn connection(&self) -> &ConnectionInfo {
        &self.connection
    }

    pub fn connection_file(&self) -> &Path {
        &self.connection_file
    }

    pub fn pid(&self) -> Option<u32> {
        self.child.id()
    }

    /// The last lines the kernel wrote to stderr.
    pub fn stderr_tail(&self) -> Vec<String> {
        self.stderr
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    /// Interrupts the running cell, the way the kernelspec asks.
    pub async fn interrupt(&self, timeout: Duration) -> Result<()> {
        match (self.entry.spec.interrupt_mode, self.pid()) {
            (InterruptMode::Signal, Some(pid)) if cfg!(unix) => send_sigint(pid).await,
            // Windows kernels in signal mode wait on an event handle from
            // the launcher, which needs Win32 calls; ask by message instead.
            _ => self.client.interrupt_request(timeout).await.map(|_| ()),
        }
    }

    /// Shuts the kernel down and starts it again (fresh ports), with the
    /// same spec and folder.
    pub async fn restart(&mut self, timeout: Duration) -> Result<()> {
        self.stop(true, timeout).await;
        let fresh = Self::start(self.entry.clone(), &self.cwd, &self.runtime_dir, timeout).await?;
        let old = std::mem::replace(self, fresh);
        drop(old);
        Ok(())
    }

    /// Asks the kernel to shut down, then kills it if it has not exited
    /// within `timeout`.
    pub async fn shutdown(mut self, timeout: Duration) -> Result<()> {
        self.stop(false, timeout).await;
        Ok(())
    }

    async fn stop(&mut self, restart: bool, timeout: Duration) {
        let _ = self.client.shutdown_request(restart, timeout).await;
        if tokio::time::timeout(timeout, self.child.wait())
            .await
            .is_err()
        {
            let _ = self.child.kill().await;
        }
        let _ = std::fs::remove_file(&self.connection_file);
    }
}

impl Drop for RunningKernel {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
        let _ = std::fs::remove_file(&self.connection_file);
    }
}

/// SIGINT to a process, through `kill -INT` (no unsafe `libc::kill`).
pub async fn send_sigint(pid: u32) -> Result<()> {
    let status = Command::new("kill")
        .args(["-INT", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await?;
    if status.success() {
        Ok(())
    } else {
        Err(JupyterError::Kernel(format!(
            "kill -INT {pid} failed ({status})"
        )))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn sigint_stops_a_process() {
        let mut child = Command::new("sleep").arg("30").spawn().expect("sleep");
        send_sigint(child.id().expect("pid")).await.expect("kill");
        let status = tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await
            .expect("exits")
            .expect("status");
        use std::os::unix::process::ExitStatusExt as _;
        assert_eq!(status.signal(), Some(2));
    }
}
