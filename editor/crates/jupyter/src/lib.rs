//! FerrumIDE Jupyter kernels, without a window: finding kernelspecs,
//! starting a kernel with a private connection file, the signed wire
//! protocol, and a client that runs code and streams back its events. The
//! transport is pure-Rust ZeroMQ behind [`KernelTransport`]; the notebook
//! model is `ferrumeditor-notebook`.

pub mod client;
pub mod connection;
pub mod discovery;
pub mod error;
pub mod events;
pub mod fake;
pub mod kernel;
pub mod transport;
pub mod wire;

pub use client::{ExecuteOptions, Execution, KernelClient};
pub use connection::{Channel, ConnectionInfo};
pub use discovery::{InterruptMode, KernelSpec, KernelSpecEntry, discover};
pub use error::{JupyterError, Result};
pub use events::{ExecutionState, KernelEvent, KernelInfo, Reply, ReplyStatus};
pub use kernel::RunningKernel;
pub use transport::{Inbound, KernelTransport, ZmqTransport};
pub use wire::{Message, Signer};
