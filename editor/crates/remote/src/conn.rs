//! One connection: the handshake, a reader thread that routes responses to
//! their callers and pipe bytes to their streams, and the failure path —
//! when the stream ends every call in flight fails and every open pipe
//! reports the loss.

use std::collections::HashMap;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::time::Duration;

use ferrumeditor_remote_proto::{
    CONTROL, ChannelId, ClientMsg, Hello, MAX_FRAME, REVISION, Request, RequestId, Response,
    ServerMsg, WatchId, decode_control, encode_control, read_frame, write_frame,
};

use crate::VersionMismatch;
use crate::transport::Connection;

/// Watch events, handed to the host's dispatcher thread (never run on the
/// reader thread: a callback may call back into the host).
pub(crate) type EventSink = mpsc::Sender<(WatchId, Vec<PathBuf>)>;

/// What a pipe's reader receives.
pub(crate) enum Chunk {
    Data(Vec<u8>),
    End,
    /// The connection dropped before the stream ended.
    Lost,
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn lost() -> io::Error {
    io::Error::new(
        io::ErrorKind::NotConnected,
        "the connection to the remote host was lost",
    )
}

pub(crate) struct Conn {
    writer: Mutex<Option<Box<dyn Write + Send>>>,
    close: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    pending: Mutex<HashMap<RequestId, mpsc::Sender<io::Result<Response>>>>,
    streams: Mutex<HashMap<ChannelId, mpsc::Sender<Chunk>>>,
    next_id: AtomicU64,
    next_channel: AtomicU32,
    alive: AtomicBool,
    pub(crate) server: Hello,
}

impl Conn {
    /// Says hello, checks the server's revision and starts reading.
    pub(crate) fn open(connection: Connection, events: EventSink) -> io::Result<Arc<Self>> {
        let Connection {
            mut reader,
            mut writer,
            close,
        } = connection;
        let handshake = (|| {
            write_frame(
                &mut writer,
                CONTROL,
                &encode_control(&ClientMsg::Hello(Hello::current()))?,
            )?;
            match read_frame(&mut reader)? {
                Some(frame) if frame.channel == CONTROL => {
                    match decode_control::<ServerMsg>(&frame.body)? {
                        ServerMsg::Hello(hello) => Ok(hello),
                        _ => Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "the server did not say hello",
                        )),
                    }
                }
                Some(_) => Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "the server did not say hello",
                )),
                None => Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "the server closed the connection during the handshake",
                )),
            }
        })();
        let server = match handshake {
            Ok(hello) if hello.revision == REVISION => hello,
            Ok(hello) => {
                drop(writer);
                close();
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    VersionMismatch {
                        client: REVISION,
                        server: hello.revision,
                        server_version: hello.version,
                    },
                ));
            }
            Err(error) => {
                drop(writer);
                close();
                return Err(error);
            }
        };
        let conn = Arc::new(Self {
            writer: Mutex::new(Some(writer)),
            close: Mutex::new(Some(close)),
            pending: Mutex::default(),
            streams: Mutex::default(),
            next_id: AtomicU64::new(1),
            next_channel: AtomicU32::new(1),
            alive: AtomicBool::new(true),
            server,
        });
        let reader_conn = conn.clone();
        std::thread::Builder::new()
            .name("remote-read".into())
            .spawn(move || {
                let conn = reader_conn;
                while let Ok(Some(frame)) = read_frame(&mut reader) {
                    if conn.route(frame.channel, frame.body, &events).is_err() {
                        break;
                    }
                }
                conn.fail();
            })?;
        Ok(conn)
    }

    pub(crate) fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    fn route(&self, channel: ChannelId, body: Vec<u8>, events: &EventSink) -> io::Result<()> {
        if channel != CONTROL {
            let mut streams = lock(&self.streams);
            if body.is_empty() {
                if let Some(stream) = streams.remove(&channel) {
                    stream.send(Chunk::End).ok();
                }
            } else if let Some(stream) = streams.get(&channel) {
                stream.send(Chunk::Data(body)).ok();
            }
            return Ok(());
        }
        match decode_control::<ServerMsg>(&body)? {
            ServerMsg::Response { id, result } => {
                if let Some(reply) = lock(&self.pending).remove(&id) {
                    reply.send(result.map_err(Into::into)).ok();
                }
            }
            ServerMsg::Changed { watch, paths } => {
                events.send((watch, paths)).ok();
            }
            ServerMsg::Hello(_) => {}
        }
        Ok(())
    }

    /// Marks the connection dead: calls in flight fail, pipes report the
    /// loss, the transport is closed.
    pub(crate) fn fail(&self) {
        self.alive.store(false, Ordering::SeqCst);
        drop(lock(&self.writer).take());
        if let Some(close) = lock(&self.close).take() {
            close();
        }
        lock(&self.pending).clear();
        for (_, stream) in lock(&self.streams).drain() {
            stream.send(Chunk::Lost).ok();
        }
    }

    fn write(&self, channel: ChannelId, body: &[u8]) -> io::Result<()> {
        // Refused before writing, so a huge file fails alone.
        if body.len() > MAX_FRAME {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "too large to send to the remote host",
            ));
        }
        let result = match lock(&self.writer).as_mut() {
            Some(writer) => write_frame(writer, channel, body),
            None => return Err(lost()),
        };
        if result.is_err() {
            self.fail();
            return Err(lost());
        }
        Ok(())
    }

    fn send(&self, msg: &ClientMsg) -> io::Result<()> {
        self.write(CONTROL, &encode_control(msg)?)
    }

    fn start(&self, req: Request) -> io::Result<(RequestId, mpsc::Receiver<io::Result<Response>>)> {
        if !self.is_alive() {
            return Err(lost());
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        lock(&self.pending).insert(id, tx);
        if let Err(error) = self.send(&ClientMsg::Request { id, req }) {
            lock(&self.pending).remove(&id);
            return Err(error);
        }
        // `fail` may have run between the check and the insert.
        if !self.is_alive() {
            lock(&self.pending).remove(&id);
        }
        Ok((id, rx))
    }

    /// Sends `req` and waits for its response.
    pub(crate) fn call(&self, req: Request) -> io::Result<Response> {
        let (_, rx) = self.start(req)?;
        rx.recv().unwrap_or_else(|_| Err(lost()))
    }

    /// [`Conn::call`], telling the server to stop once `cancel` is set.
    pub(crate) fn call_cancellable(
        &self,
        req: Request,
        cancel: &AtomicBool,
    ) -> io::Result<Response> {
        let (id, rx) = self.start(req)?;
        let mut cancelled = false;
        loop {
            match rx.recv_timeout(Duration::from_millis(25)) {
                Ok(result) => return result,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(lost()),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if !cancelled && cancel.load(Ordering::Relaxed) {
                        cancelled = true;
                        self.send(&ClientMsg::Cancel { id })?;
                    }
                }
            }
        }
    }

    /// Sends `req` without waiting (its response is ignored).
    pub(crate) fn notify(&self, req: Request) {
        if self.is_alive() {
            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            self.send(&ClientMsg::Request { id, req }).ok();
        }
    }

    pub(crate) fn new_channel(&self) -> ChannelId {
        self.next_channel.fetch_add(1, Ordering::Relaxed)
    }

    /// Receives what the server sends on `channel` (register before the
    /// request that makes it send).
    pub(crate) fn open_stream(&self, channel: ChannelId) -> mpsc::Receiver<Chunk> {
        let (tx, rx) = mpsc::channel();
        if self.is_alive() {
            lock(&self.streams).insert(channel, tx);
        } else {
            tx.send(Chunk::Lost).ok();
        }
        rx
    }

    pub(crate) fn close_stream(&self, channel: ChannelId) {
        lock(&self.streams).remove(&channel);
    }

    /// Bytes for a process's stdin; empty `bytes` closes it.
    pub(crate) fn send_stream(&self, channel: ChannelId, bytes: &[u8]) -> io::Result<()> {
        self.write(channel, bytes)
    }
}
