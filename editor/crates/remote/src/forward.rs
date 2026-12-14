//! Port forwarding: a listener on this machine's loopback; every
//! connection it accepts becomes a tunnel to `host:port` as the remote side
//! sees it (`localhost` there, or a compose service's name). Tunnels open
//! on the host's current connection, so a forward keeps working across a
//! reconnect.

use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

use ferrumeditor_remote_proto::TunnelTarget;

use crate::conn::lost;
use crate::{Inner, tunnel};

/// Bytes copied at a time.
const CHUNK: usize = 64 * 1024;

/// A forwarded port; stops listening when dropped (connections already
/// made run until either side closes).
pub struct Forward {
    local: SocketAddr,
    host: String,
    port: u16,
    stop: Arc<AtomicBool>,
}

impl Forward {
    /// The local address to connect to.
    pub fn local(&self) -> SocketAddr {
        self.local
    }

    /// Where it leads, as the remote side sees it.
    pub fn remote(&self) -> (&str, u16) {
        (&self.host, self.port)
    }
}

impl Drop for Forward {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wakes the accept loop so it sees the flag.
        TcpStream::connect(self.local).ok();
    }
}

/// Listens on `127.0.0.1:local_port` (another free port when that one is
/// taken; `0` picks one) and tunnels each connection to `host:port`.
pub(crate) fn start(
    inner: Weak<Inner>,
    local_port: u16,
    host: &str,
    port: u16,
) -> io::Result<Forward> {
    let listener = TcpListener::bind(("127.0.0.1", local_port))
        .or_else(|_| TcpListener::bind(("127.0.0.1", 0)))?;
    let local = listener.local_addr()?;
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let target = TunnelTarget::Tcp {
        host: host.to_owned(),
        port,
    };
    std::thread::Builder::new()
        .name(format!("remote-forward-{}", local.port()))
        .spawn(move || {
            for stream in listener.incoming() {
                if flag.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                let inner = inner.clone();
                let target = target.clone();
                std::thread::spawn(move || {
                    // Refused (or the connection is down): the local client
                    // sees its connection close.
                    serve(&inner, target, stream).ok();
                });
            }
        })?;
    Ok(Forward {
        local,
        host: host.to_owned(),
        port,
        stop,
    })
}

fn serve(inner: &Weak<Inner>, target: TunnelTarget, stream: TcpStream) -> io::Result<()> {
    let inner = inner.upgrade().ok_or_else(lost)?;
    let tunnel = tunnel::open(&inner.conn()?, target)?;
    drop(inner);
    stream.set_nodelay(true).ok();
    let mut upstream = stream.try_clone()?;
    let mut writer = tunnel.writer;
    std::thread::spawn(move || {
        copy(&mut upstream, &mut writer);
        // Dropping the writer ends the remote side's input.
        drop(writer);
    });
    let mut downstream = stream;
    let mut reader = tunnel.reader;
    copy(&mut reader, &mut downstream);
    downstream.shutdown(Shutdown::Write).ok();
    Ok(())
}

fn copy(from: &mut dyn Read, to: &mut dyn Write) {
    let mut buf = vec![0u8; CHUNK];
    loop {
        match from.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if to.write_all(&buf[..n]).and_then(|()| to.flush()).is_err() {
                    break;
                }
            }
        }
    }
}
