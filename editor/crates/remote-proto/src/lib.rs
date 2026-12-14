//! The wire protocol between a `RemoteHost` (in the editor) and
//! `ferrum-remote-server` (on the other machine, talking over stdio).
//!
//! One byte stream carries every channel ([`frame`]): channel 0 holds JSON
//! control messages ([`ClientMsg`] / [`ServerMsg`]), every other channel is
//! the raw bytes of one process pipe or of one tunnel (both ways). The client sends [`Hello`] first and
//! the server answers with its own; when the [`REVISION`]s differ both sides
//! give up (the client then re-installs a matching server).
//!
//! Everything is blocking `std::io`: the editor runs host calls on a
//! background executor already, and the server is one thread per request.

pub mod b64;
mod error;
pub mod frame;
mod msg;

pub use error::{RemoteError, RemoteErrorKind};
pub use frame::{CONTROL, Frame, FrameReader, MAX_FRAME, read_frame, write_frame};
pub use msg::{
    ClientMsg, Hello, Request, Response, ServerMsg, TunnelTarget, WireSpec, decode_control,
    encode_control,
};

/// Bumped on every incompatible change to the messages or the framing.
pub const REVISION: u32 = 2;

/// One request and its response (chosen by the client, unique per
/// connection).
pub type RequestId = u64;

/// A channel of the multiplexed stream (0 is [`CONTROL`]). Process pipe
/// channels are chosen by the client.
pub type ChannelId = u32;

/// A running process on the server (chosen by the server).
pub type ProcessId = u64;

/// A watch (chosen by the client, so it survives a reconnect).
pub type WatchId = u64;
