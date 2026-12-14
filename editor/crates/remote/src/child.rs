//! A server reached through a local child process (`ssh … --stdio`,
//! `docker exec -i … --stdio`): its stdin and stdout are the connection.
//! What the child prints on stderr is kept, so when the stream ends early
//! ("Permission denied (publickey)", "No such container") the caller sees
//! that text instead of a bare end of file.

use std::io::{self, Read};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use crate::conn::lock;
use crate::runner::Invocation;
use crate::transport::Connection;

/// Kept from the child's stderr (the end of it).
const STDERR_TAIL: usize = 4096;

#[derive(Default)]
struct Stderr {
    text: Vec<u8>,
    done: bool,
}

type Shared = Arc<(Mutex<Stderr>, Condvar)>;

/// Starts `invocation` with piped stdio; `keep` lives as long as the
/// connection (e.g. the askpass listener ssh may call during login).
pub(crate) fn spawn(
    invocation: &Invocation,
    label: &str,
    keep: Option<Box<dyn Send>>,
) -> io::Result<Connection> {
    let mut command = Command::new(&invocation.program);
    command
        .args(&invocation.args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in &invocation.env {
        command.env(key, value);
    }
    let mut child = command.spawn().map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("could not run {}: {e}", invocation.program.display()),
        )
    })?;
    let (Some(writer), Some(reader), Some(mut stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        kill(child);
        return Err(io::Error::other(format!("{label}: pipes missing")));
    };
    let shared: Shared = Arc::default();
    let collector = shared.clone();
    std::thread::Builder::new()
        .name("remote-stderr".into())
        .spawn(move || {
            let mut buf = [0u8; 1024];
            loop {
                match stderr.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let mut state = lock(&collector.0);
                        state.text.extend_from_slice(&buf[..n]);
                        let excess = state.text.len().saturating_sub(STDERR_TAIL);
                        state.text.drain(..excess);
                    }
                }
            }
            lock(&collector.0).done = true;
            collector.1.notify_all();
        })?;
    Ok(Connection {
        reader: Box::new(StderrOnEof {
            inner: reader,
            stderr: shared,
            label: label.to_owned(),
        }),
        writer: Box::new(writer),
        close: Box::new(move || {
            drop(keep);
            std::thread::spawn(move || {
                // Its stdin is closed; it exits by itself, or is made to.
                std::thread::sleep(Duration::from_millis(200));
                kill(child);
            });
        }),
    })
}

fn kill(mut child: Child) {
    child.kill().ok();
    child.wait().ok();
}

/// The child's stdout; at its end, the child's stderr (if it said
/// anything) becomes the error.
struct StderrOnEof<R> {
    inner: R,
    stderr: Shared,
    label: String,
}

impl<R: Read> Read for StderrOnEof<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n > 0 || buf.is_empty() {
            return Ok(n);
        }
        let (mutex, done) = &*self.stderr;
        let state = done
            .wait_timeout_while(lock(mutex), Duration::from_secs(2), |s| !s.done)
            .map_or_else(|e| e.into_inner().0, |(guard, _)| guard);
        let text = String::from_utf8_lossy(&state.text).trim().to_owned();
        if text.is_empty() {
            Ok(0)
        } else {
            Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!("{}: {text}", self.label),
            ))
        }
    }
}
