//! Framing: `u32` body length, `u32` channel id (both big-endian), then the
//! body — like `ferrumterm_protocol::wire`, plus the channel. Channel
//! [`CONTROL`] bodies are JSON; on a pipe channel the body is raw bytes and
//! an empty body means end of stream.

use std::io::{self, Read, Write};

use crate::ChannelId;

/// Control messages (JSON).
pub const CONTROL: ChannelId = 0;

/// Largest accepted body. A file read travels in one frame (base64), so
/// this also caps the size of a file opened remotely (about 48 MiB).
pub const MAX_FRAME: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub channel: ChannelId,
    pub body: Vec<u8>,
}

/// Writes one frame and flushes.
pub fn write_frame(w: &mut impl Write, channel: ChannelId, body: &[u8]) -> io::Result<()> {
    if body.len() > MAX_FRAME {
        return Err(too_large(body.len()));
    }
    let len = u32::try_from(body.len()).map_err(|_| too_large(body.len()))?;
    let mut header = [0u8; 8];
    header[..4].copy_from_slice(&len.to_be_bytes());
    header[4..].copy_from_slice(&channel.to_be_bytes());
    w.write_all(&header)?;
    w.write_all(body)?;
    w.flush()
}

/// Reads one frame; `None` when the stream ended cleanly between frames.
pub fn read_frame(r: &mut impl Read) -> io::Result<Option<Frame>> {
    let mut header = [0u8; 8];
    let mut filled = 0;
    while filled < header.len() {
        match r.read(&mut header[filled..]) {
            Ok(0) if filled == 0 => return Ok(None),
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    let [a, b, c, d, e, f, g, h] = header;
    let len = u32::from_be_bytes([a, b, c, d]) as usize;
    let channel = u32::from_be_bytes([e, f, g, h]);
    if len > MAX_FRAME {
        return Err(too_large(len));
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body)?;
    Ok(Some(Frame { channel, body }))
}

fn too_large(len: usize) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("message too large ({len} bytes)"),
    )
}

/// Reads frames until the stream ends (handy for tests and simple loops).
pub struct FrameReader<R>(pub R);

impl<R: Read> Iterator for FrameReader<R> {
    type Item = io::Result<Frame>;

    fn next(&mut self) -> Option<Self::Item> {
        read_frame(&mut self.0).transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip_with_channels() {
        let mut bytes = Vec::new();
        write_frame(&mut bytes, CONTROL, b"{}").expect("write");
        write_frame(&mut bytes, 7, b"raw\0bytes").expect("write");
        write_frame(&mut bytes, 7, b"").expect("write");
        let frames: Vec<Frame> = FrameReader(bytes.as_slice())
            .collect::<io::Result<_>>()
            .expect("read");
        assert_eq!(
            frames,
            vec![
                Frame {
                    channel: 0,
                    body: b"{}".to_vec()
                },
                Frame {
                    channel: 7,
                    body: b"raw\0bytes".to_vec()
                },
                Frame {
                    channel: 7,
                    body: Vec::new()
                },
            ]
        );
    }

    #[test]
    fn rejects_oversize_and_truncated_frames() {
        let mut bytes = u32::MAX.to_be_bytes().to_vec();
        bytes.extend_from_slice(&0u32.to_be_bytes());
        let error = read_frame(&mut bytes.as_slice()).expect_err("too large");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);

        let mut bytes = Vec::new();
        write_frame(&mut bytes, 1, b"hello").expect("write");
        bytes.truncate(10);
        let error = read_frame(&mut bytes.as_slice()).expect_err("truncated");
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        let error = read_frame(&mut &bytes[..3]).expect_err("half a header");
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        assert!(read_frame(&mut &[][..]).expect("clean end").is_none());
    }
}
