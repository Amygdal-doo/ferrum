//! Errors from talking to a kernel.

use crate::wire::WireError;

#[derive(Debug, thiserror::Error)]
pub enum JupyterError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("ZeroMQ: {0}")]
    Zmq(String),
    #[error(transparent)]
    Wire(#[from] WireError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("timed out waiting for {0}")]
    Timeout(&'static str),
    #[error("the kernel connection is closed")]
    Closed,
    #[error("kernel: {0}")]
    Kernel(String),
    #[error("not supported: {0}")]
    Unsupported(String),
}

impl From<zeromq::ZmqError> for JupyterError {
    fn from(e: zeromq::ZmqError) -> Self {
        Self::Zmq(e.to_string())
    }
}

pub type Result<T, E = JupyterError> = std::result::Result<T, E>;
