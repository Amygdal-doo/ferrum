//! `io::Error`s across the wire: the kind survives, so a remote
//! `NotFound` is still `NotFound` to the editor.

use std::io;

use serde::{Deserialize, Serialize};

/// The `io::ErrorKind`s the editor tells apart; anything else is `Other`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteErrorKind {
    NotFound,
    PermissionDenied,
    AlreadyExists,
    InvalidInput,
    InvalidData,
    NotADirectory,
    IsADirectory,
    DirectoryNotEmpty,
    ReadOnlyFilesystem,
    TimedOut,
    Interrupted,
    UnexpectedEof,
    BrokenPipe,
    WouldBlock,
    Unsupported,
    NotConnected,
    ConnectionAborted,
    ConnectionReset,
    Other,
}

impl From<io::ErrorKind> for RemoteErrorKind {
    fn from(kind: io::ErrorKind) -> Self {
        use io::ErrorKind as K;
        match kind {
            K::NotFound => Self::NotFound,
            K::PermissionDenied => Self::PermissionDenied,
            K::AlreadyExists => Self::AlreadyExists,
            K::InvalidInput => Self::InvalidInput,
            K::InvalidData => Self::InvalidData,
            K::NotADirectory => Self::NotADirectory,
            K::IsADirectory => Self::IsADirectory,
            K::DirectoryNotEmpty => Self::DirectoryNotEmpty,
            K::ReadOnlyFilesystem => Self::ReadOnlyFilesystem,
            K::TimedOut => Self::TimedOut,
            K::Interrupted => Self::Interrupted,
            K::UnexpectedEof => Self::UnexpectedEof,
            K::BrokenPipe => Self::BrokenPipe,
            K::WouldBlock => Self::WouldBlock,
            K::Unsupported => Self::Unsupported,
            K::NotConnected => Self::NotConnected,
            K::ConnectionAborted => Self::ConnectionAborted,
            K::ConnectionReset => Self::ConnectionReset,
            _ => Self::Other,
        }
    }
}

impl From<RemoteErrorKind> for io::ErrorKind {
    fn from(kind: RemoteErrorKind) -> Self {
        use RemoteErrorKind as K;
        match kind {
            K::NotFound => Self::NotFound,
            K::PermissionDenied => Self::PermissionDenied,
            K::AlreadyExists => Self::AlreadyExists,
            K::InvalidInput => Self::InvalidInput,
            K::InvalidData => Self::InvalidData,
            K::NotADirectory => Self::NotADirectory,
            K::IsADirectory => Self::IsADirectory,
            K::DirectoryNotEmpty => Self::DirectoryNotEmpty,
            K::ReadOnlyFilesystem => Self::ReadOnlyFilesystem,
            K::TimedOut => Self::TimedOut,
            K::Interrupted => Self::Interrupted,
            K::UnexpectedEof => Self::UnexpectedEof,
            K::BrokenPipe => Self::BrokenPipe,
            K::WouldBlock => Self::WouldBlock,
            K::Unsupported => Self::Unsupported,
            K::NotConnected => Self::NotConnected,
            K::ConnectionAborted => Self::ConnectionAborted,
            K::ConnectionReset => Self::ConnectionReset,
            K::Other => Self::Other,
        }
    }
}

/// A failed request: the server's `io::Error`, kind and message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteError {
    pub kind: RemoteErrorKind,
    pub message: String,
}

impl RemoteError {
    pub fn new(kind: io::ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            message: message.into(),
        }
    }
}

impl From<&io::Error> for RemoteError {
    fn from(error: &io::Error) -> Self {
        Self::new(error.kind(), error.to_string())
    }
}

impl From<io::Error> for RemoteError {
    fn from(error: io::Error) -> Self {
        Self::from(&error)
    }
}

impl From<RemoteError> for io::Error {
    fn from(error: RemoteError) -> Self {
        io::Error::new(error.kind.into(), error.message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_survive_the_round_trip() {
        for kind in [
            io::ErrorKind::NotFound,
            io::ErrorKind::AlreadyExists,
            io::ErrorKind::PermissionDenied,
            io::ErrorKind::InvalidData,
            io::ErrorKind::NotConnected,
            io::ErrorKind::IsADirectory,
        ] {
            let wire = RemoteError::from(io::Error::new(kind, "boom"));
            let json = serde_json::to_string(&wire).expect("json");
            let back: RemoteError = serde_json::from_str(&json).expect("json");
            let error = io::Error::from(back);
            assert_eq!(error.kind(), kind);
            assert_eq!(error.to_string(), "boom");
        }
        let odd = RemoteError::from(io::Error::from(io::ErrorKind::OutOfMemory));
        assert_eq!(odd.kind, RemoteErrorKind::Other);
    }
}
