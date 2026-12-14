//! How a [`crate::RemoteHost`] reaches its server: anything that yields a
//! byte stream each way. SSH and `docker exec -i` come later; [`Loopback`]
//! runs the server on this machine (tests, and trying the remote path
//! without a remote).

use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;

/// One live connection to a server.
pub struct Connection {
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
    /// Ends the connection for good (e.g. kills the `ssh` process). Called
    /// once, after the writer was dropped; must make `reader` reach its end.
    pub close: Box<dyn FnOnce() + Send>,
}

/// Opens connections to a server, starting it when need be. Called again
/// by [`crate::RemoteHost::reconnect`].
pub trait Transport: Send + Sync {
    fn connect(&self) -> io::Result<Connection>;
}

/// The serve function of `ferrum-remote-server` (its `serve`).
pub type ServeFn = Arc<dyn Fn(Box<dyn Read + Send>, Box<dyn Write + Send>) + Send + Sync + 'static>;

/// A server on this machine.
#[derive(Clone)]
pub enum Loopback {
    /// Starts `<binary> --stdio` per connection.
    Binary(PathBuf),
    /// Runs the server on a thread of this process over pipes.
    InProcess(ServeFn),
}

impl Loopback {
    pub fn binary(path: impl Into<PathBuf>) -> Self {
        Self::Binary(path.into())
    }

    pub fn in_process(
        serve: impl Fn(Box<dyn Read + Send>, Box<dyn Write + Send>) + Send + Sync + 'static,
    ) -> Self {
        Self::InProcess(Arc::new(serve))
    }
}

impl Transport for Loopback {
    fn connect(&self) -> io::Result<Connection> {
        match self {
            Loopback::Binary(path) => {
                let mut child = Command::new(path)
                    .arg("--stdio")
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::inherit())
                    .spawn()?;
                let (Some(writer), Some(reader)) = (child.stdin.take(), child.stdout.take()) else {
                    child.kill().ok();
                    child.wait().ok();
                    return Err(io::Error::other("server pipes missing"));
                };
                Ok(Connection {
                    reader: Box::new(reader),
                    writer: Box::new(writer),
                    close: Box::new(move || {
                        // Its stdin is closed; it exits by itself, or is made to.
                        std::thread::spawn(move || {
                            std::thread::sleep(std::time::Duration::from_millis(200));
                            child.kill().ok();
                            child.wait().ok();
                        });
                    }),
                })
            }
            Loopback::InProcess(serve) => {
                let (client_read, server_write) = io::pipe()?;
                let (server_read, client_write) = io::pipe()?;
                let serve = serve.clone();
                std::thread::Builder::new()
                    .name("remote-loopback".into())
                    .spawn(move || serve(Box::new(server_read), Box::new(server_write)))?;
                Ok(Connection {
                    reader: Box::new(client_read),
                    writer: Box::new(client_write),
                    // Dropping the writer ends the server, which closes ours.
                    close: Box::new(|| {}),
                })
            }
        }
    }
}
