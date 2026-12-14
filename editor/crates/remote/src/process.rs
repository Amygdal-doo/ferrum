//! A process on the server; its pipes are channels of the connection it
//! was started on (after a reconnect it is gone with that connection).

use std::io::{self, Read, Write};
use std::sync::{Arc, mpsc};

use ferrumeditor_host::{ExitStatus, Process, ProcessSpec};
use ferrumeditor_remote_proto::{ChannelId, ProcessId, Request, Response, WireSpec};

use crate::conn::{Chunk, Conn, lost};
use crate::unexpected;

/// Most bytes sent per stdin frame.
const STDIN_CHUNK: usize = 256 * 1024;

pub(crate) fn spawn(conn: &Arc<Conn>, spec: &ProcessSpec) -> io::Result<Box<dyn Process>> {
    let wire = WireSpec::new(spec, || conn.new_channel());
    let stdout = wire.stdout.map(|c| (c, conn.open_stream(c)));
    let stderr = wire.stderr.map(|c| (c, conn.open_stream(c)));
    let process = match conn.call(Request::Spawn { spec: wire.clone() }) {
        Ok(Response::Spawned { process }) => process,
        other => {
            for channel in [wire.stdout, wire.stderr].into_iter().flatten() {
                conn.close_stream(channel);
            }
            return Err(other.and_then(unexpected::<()>).err().unwrap_or_else(lost));
        }
    };
    let reader = |stream: Option<(ChannelId, mpsc::Receiver<Chunk>)>| {
        stream.map(|(_, rx)| Box::new(RemoteReader::new(rx)) as Box<dyn Read + Send>)
    };
    Ok(Box::new(RemoteProcess {
        conn: conn.clone(),
        process,
        stdin: wire.stdin.map(|channel| RemoteStdin {
            conn: conn.clone(),
            channel,
        }),
        stdout: reader(stdout),
        stderr: reader(stderr),
    }))
}

struct RemoteProcess {
    conn: Arc<Conn>,
    process: ProcessId,
    stdin: Option<RemoteStdin>,
    stdout: Option<Box<dyn Read + Send>>,
    stderr: Option<Box<dyn Read + Send>>,
}

impl Process for RemoteProcess {
    fn take_stdin(&mut self) -> Option<Box<dyn Write + Send>> {
        self.stdin
            .take()
            .map(|s| Box::new(s) as Box<dyn Write + Send>)
    }

    fn take_stdout(&mut self) -> Option<Box<dyn Read + Send>> {
        self.stdout.take()
    }

    fn take_stderr(&mut self) -> Option<Box<dyn Read + Send>> {
        self.stderr.take()
    }

    fn kill(&mut self) -> io::Result<()> {
        match self.conn.call(Request::Kill {
            process: self.process,
        })? {
            Response::Unit => Ok(()),
            other => unexpected(other),
        }
    }

    fn wait(&mut self) -> io::Result<ExitStatus> {
        drop(self.stdin.take());
        match self.conn.call(Request::Wait {
            process: self.process,
        })? {
            Response::Exited(status) => Ok(status),
            other => unexpected(other),
        }
    }
}

impl Drop for RemoteProcess {
    fn drop(&mut self) {
        self.conn.notify(Request::Release {
            process: self.process,
        });
    }
}

/// Writes go out as frames on the stdin channel; dropping it sends the
/// end of the stream.
pub(crate) struct RemoteStdin {
    pub(crate) conn: Arc<Conn>,
    pub(crate) channel: ChannelId,
}

impl Write for RemoteStdin {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let n = buf.len().min(STDIN_CHUNK);
        self.conn.send_stream(self.channel, &buf[..n])?;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for RemoteStdin {
    fn drop(&mut self) {
        if self.conn.is_alive() {
            self.conn.send_stream(self.channel, &[]).ok();
        }
    }
}

/// What the server sends on a channel.
pub(crate) struct RemoteReader {
    rx: mpsc::Receiver<Chunk>,
    buf: Vec<u8>,
    pos: usize,
    done: bool,
}

impl RemoteReader {
    pub(crate) fn new(rx: mpsc::Receiver<Chunk>) -> Self {
        Self {
            rx,
            buf: Vec::new(),
            pos: 0,
            done: false,
        }
    }
}

impl Read for RemoteReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        while self.pos >= self.buf.len() {
            if self.done {
                return Ok(0);
            }
            match self.rx.recv() {
                Ok(Chunk::Data(bytes)) => {
                    self.buf = bytes;
                    self.pos = 0;
                }
                Ok(Chunk::End) => self.done = true,
                Ok(Chunk::Lost) | Err(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::ConnectionAborted,
                        "the connection to the remote host was lost",
                    ));
                }
            }
        }
        let n = out.len().min(self.buf.len() - self.pos);
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}
