//! A tunnel: one channel carrying a socket's bytes both ways, connected on
//! the server's side (its embedded terminal server, or a TCP port).

use std::io::{Read, Write};
use std::sync::Arc;

use ferrumeditor_remote_proto::{Request, Response, TunnelTarget};

use crate::conn::{Conn, lost};
use crate::process::{RemoteReader, RemoteStdin};
use crate::unexpected;

/// The two halves of a tunnel. Dropping the writer ends the client's side
/// (the socket's write half closes); the reader ends when the server's
/// side closes, and fails when the connection is lost.
pub struct Tunnel {
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
}

pub(crate) fn open(conn: &Arc<Conn>, target: TunnelTarget) -> std::io::Result<Tunnel> {
    let channel = conn.new_channel();
    let rx = conn.open_stream(channel);
    match conn.call(Request::Tunnel { channel, target }) {
        Ok(Response::Unit) => {}
        other => {
            conn.close_stream(channel);
            return Err(other.and_then(unexpected::<()>).err().unwrap_or_else(lost));
        }
    }
    Ok(Tunnel {
        reader: Box::new(RemoteReader::new(rx)),
        writer: Box::new(RemoteStdin {
            conn: conn.clone(),
            channel,
        }),
    })
}
