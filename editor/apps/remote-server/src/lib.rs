//! The other end of a `RemoteHost`: reads frames from the editor, runs each
//! request against this machine (`LocalHost` / `LocalFs`) on its own
//! thread, and writes the responses, watch events and process output back.
//!
//! Terminals: FerrumTerm's server runs embedded (`term`), and each
//! terminal is a tunnel to it (`tunnel`), as is each forwarded port.

mod ops;
mod procs;
pub mod term;
mod tunnel;

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};

use ferrumeditor_host::Watch;
use ferrumeditor_remote_proto::{
    CONTROL, ChannelId, ClientMsg, Hello, MAX_FRAME, REVISION, Request, RequestId, Response,
    ServerMsg, WatchId, decode_control, encode_control, read_frame, write_frame,
};

use procs::Processes;

/// One connection's state.
pub(crate) struct Server {
    out: Mutex<Box<dyn Write + Send>>,
    pub(crate) processes: Processes,
    /// Bytes for each piped stdin, fed to the process by its own thread.
    pub(crate) stdins: Mutex<HashMap<ChannelId, mpsc::Sender<Vec<u8>>>>,
    pub(crate) watches: Mutex<HashMap<WatchId, Box<dyn Watch>>>,
    /// Running searches, so `Cancel` can stop them.
    pub(crate) cancels: Mutex<HashMap<RequestId, Arc<AtomicBool>>>,
    pub(crate) closing: AtomicBool,
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Server {
    pub(crate) fn send(&self, msg: &ServerMsg) -> io::Result<()> {
        let body = encode_control(msg)?;
        write_frame(&mut *lock(&self.out), CONTROL, &body)
    }

    /// Answers request `id`. A response that cannot be encoded (a time
    /// before 1970) or is too large for a frame (a huge file) is answered
    /// with an error instead, so the client never waits forever.
    fn respond(&self, id: RequestId, result: io::Result<Response>) {
        let msg = ServerMsg::Response {
            id,
            result: result.map_err(Into::into),
        };
        let body = encode_control(&msg)
            .and_then(|body| {
                if body.len() > MAX_FRAME {
                    Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "too large to send from the remote host",
                    ))
                } else {
                    Ok(body)
                }
            })
            .or_else(|error| {
                encode_control(&ServerMsg::Response {
                    id,
                    result: Err(error.into()),
                })
            });
        if let Ok(body) = body {
            write_frame(&mut *lock(&self.out), CONTROL, &body).ok();
        }
    }

    /// Output of a process pipe; empty `bytes` ends the stream.
    pub(crate) fn send_stream(&self, channel: ChannelId, bytes: &[u8]) -> io::Result<()> {
        write_frame(&mut *lock(&self.out), channel, bytes)
    }
}

/// Serves one client until its stream ends. Fails when the client speaks
/// another protocol revision (after telling it ours).
pub fn serve(mut reader: impl Read, writer: impl Write + Send + 'static) -> io::Result<()> {
    let server = Arc::new(Server {
        out: Mutex::new(Box::new(writer)),
        processes: Processes::default(),
        stdins: Mutex::default(),
        watches: Mutex::default(),
        cancels: Mutex::default(),
        closing: AtomicBool::new(false),
    });
    let hello = match read_frame(&mut reader)? {
        Some(frame) if frame.channel == CONTROL => match decode_control(&frame.body)? {
            ClientMsg::Hello(hello) => hello,
            _ => return Err(invalid("expected hello")),
        },
        Some(_) => return Err(invalid("expected hello")),
        None => return Ok(()),
    };
    server.send(&ServerMsg::Hello(Hello::current()))?;
    if hello.revision != REVISION {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!(
                "client speaks protocol revision {}, this server {REVISION}",
                hello.revision
            ),
        ));
    }
    let result = read_loop(&server, &mut reader);
    shut_down(&server);
    result
}

fn read_loop(server: &Arc<Server>, reader: &mut impl Read) -> io::Result<()> {
    while let Some(frame) = read_frame(reader)? {
        if frame.channel != CONTROL {
            let mut stdins = lock(&server.stdins);
            if frame.body.is_empty() {
                stdins.remove(&frame.channel);
            } else if let Some(stdin) = stdins.get(&frame.channel) {
                stdin.send(frame.body).ok();
            }
            continue;
        }
        match decode_control::<ClientMsg>(&frame.body)? {
            ClientMsg::Hello(_) => {}
            ClientMsg::Cancel { id } => {
                if let Some(cancel) = lock(&server.cancels).get(&id) {
                    cancel.store(true, Ordering::Relaxed);
                }
            }
            ClientMsg::Request { id, req } => start_request(server, id, req),
        }
    }
    Ok(())
}

/// Registers what later frames refer to (a search's cancel flag, a
/// process's stdin) before the request's own thread starts, then runs it.
fn start_request(server: &Arc<Server>, id: RequestId, req: Request) {
    let mut stdin = None;
    let mut cancel = None;
    match &req {
        Request::Search { .. } => {
            let flag = Arc::new(AtomicBool::new(false));
            lock(&server.cancels).insert(id, flag.clone());
            cancel = Some(flag);
        }
        Request::Spawn { spec } => {
            if let Some(channel) = spec.stdin {
                let (tx, rx) = mpsc::channel();
                lock(&server.stdins).insert(channel, tx);
                stdin = Some(rx);
            }
        }
        // The client may send on the channel as soon as it is open.
        Request::Tunnel { channel, .. } => {
            let (tx, rx) = mpsc::channel();
            lock(&server.stdins).insert(*channel, tx);
            stdin = Some(rx);
        }
        _ => {}
    }
    let server = server.clone();
    let spawned = std::thread::Builder::new()
        .name(format!("remote-req-{id}"))
        .spawn({
            let server = server.clone();
            move || {
                let result = ops::handle(&server, req, cancel, stdin);
                lock(&server.cancels).remove(&id);
                server.respond(id, result);
            }
        });
    if let Err(error) = spawned {
        server.respond(id, Err(error));
    }
}

/// The client is gone: stop watching and kill what it started.
fn shut_down(server: &Server) {
    server.closing.store(true, Ordering::SeqCst);
    lock(&server.watches).clear();
    lock(&server.stdins).clear();
    for cancel in lock(&server.cancels).values() {
        cancel.store(true, Ordering::Relaxed);
    }
    server.processes.kill_all();
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}
