//! Tunnels: a channel of the connection joined to a socket on this
//! machine, the embedded terminal server's ([`crate::term`]) or a TCP
//! port (port forwarding). Bytes the client sends on the channel are
//! written to the socket by one thread; another sends what the socket
//! says back on the same channel, and an empty frame when it closes.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::os::unix::net::UnixStream;
use std::sync::atomic::Ordering;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use ferrumeditor_remote_proto::{ChannelId, TunnelTarget};

use crate::{Server, lock};

/// Bytes read from the socket per frame.
const CHUNK: usize = 64 * 1024;

/// How long a TCP connect may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

enum Socket {
    Tcp(TcpStream),
    Unix(UnixStream),
}

impl Socket {
    fn try_clone(&self) -> io::Result<Self> {
        Ok(match self {
            Self::Tcp(s) => Self::Tcp(s.try_clone()?),
            Self::Unix(s) => Self::Unix(s.try_clone()?),
        })
    }

    fn shutdown(&self, how: Shutdown) {
        match self {
            Self::Tcp(s) => s.shutdown(how).ok(),
            Self::Unix(s) => s.shutdown(how).ok(),
        };
    }
}

impl Read for Socket {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(s) => s.read(buf),
            Self::Unix(s) => s.read(buf),
        }
    }
}

impl Write for Socket {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(s) => s.write(buf),
            Self::Unix(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Tcp(s) => s.flush(),
            Self::Unix(s) => s.flush(),
        }
    }
}

fn connect(target: &TunnelTarget) -> io::Result<Socket> {
    match target {
        TunnelTarget::Terminal => Ok(Socket::Unix(UnixStream::connect(crate::term::socket()?)?)),
        TunnelTarget::Tcp { host, port } => {
            let mut last = None;
            for addr in (host.as_str(), *port).to_socket_addrs()? {
                match TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) {
                    Ok(stream) => {
                        stream.set_nodelay(true).ok();
                        return Ok(Socket::Tcp(stream));
                    }
                    Err(error) => last = Some(error),
                }
            }
            Err(last.unwrap_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, format!("{host} has no address"))
            }))
        }
    }
}

/// Connects `target` and starts copying both ways on `channel`.
/// `incoming` holds what the client sends on the channel.
pub(crate) fn open(
    server: &Arc<Server>,
    channel: ChannelId,
    target: &TunnelTarget,
    incoming: mpsc::Receiver<Vec<u8>>,
) -> io::Result<()> {
    let socket = connect(target)?;
    let mut writer = socket.try_clone()?;
    let watcher = server.clone();
    std::thread::Builder::new()
        .name(format!("remote-tunnel-in-{channel}"))
        .spawn(move || {
            for bytes in incoming {
                if writer.write_all(&bytes).is_err() {
                    break;
                }
            }
            // The client ended its side, or went away altogether.
            let gone = watcher.closing.load(Ordering::SeqCst);
            writer.shutdown(if gone {
                Shutdown::Both
            } else {
                Shutdown::Write
            });
        })?;
    let server = server.clone();
    let mut reader = socket;
    std::thread::Builder::new()
        .name(format!("remote-tunnel-out-{channel}"))
        .spawn(move || {
            let mut buf = vec![0u8; CHUNK];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if server.send_stream(channel, &buf[..n]).is_err() {
                            break;
                        }
                    }
                }
            }
            server.send_stream(channel, &[]).ok();
            lock(&server.stdins).remove(&channel);
        })?;
    Ok(())
}
