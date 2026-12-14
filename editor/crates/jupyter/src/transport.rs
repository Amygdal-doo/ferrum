//! How messages reach a kernel. [`KernelTransport`] is the seam: the
//! ZeroMQ transport here talks to a local kernel directly; a Jupyter
//! server's websocket could be another.

use std::sync::Mutex as StdMutex;
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use tokio::sync::{Mutex, mpsc};
use tokio::task::JoinHandle;
use zeromq::util::PeerIdentity;
use zeromq::{
    DealerSendHalf, DealerSocket, ReqSocket, Socket as _, SocketOptions, SocketRecv,
    SocketSend as _, SubSocket, ZmqMessage,
};

use crate::connection::{Channel, ConnectionInfo};
use crate::error::{JupyterError, Result};
use crate::wire::{Message, Signer, WireError};

/// Something that arrived from the kernel.
#[derive(Debug, Clone, PartialEq)]
pub enum Inbound {
    Message(Channel, Box<Message>),
    /// A message that failed its signature check (or did not parse); it is
    /// dropped.
    Rejected(Channel, WireError),
    /// A channel stopped (the kernel went away).
    Closed(Channel),
}

#[async_trait]
pub trait KernelTransport: Send + Sync {
    /// Signs and sends a message on the shell, control or stdin channel.
    async fn send(&self, channel: Channel, message: Message) -> Result<()>;

    /// One heartbeat round trip; an error when the kernel does not answer
    /// within `timeout`.
    async fn heartbeat(&self, timeout: Duration) -> Result<()>;

    /// Everything the kernel sends (shell and control replies, IOPub,
    /// stdin requests), verified. Can be taken once.
    fn take_inbound(&self) -> Option<mpsc::UnboundedReceiver<Inbound>>;
}

/// The kernel's own ZeroMQ sockets: DEALER for shell, control and stdin,
/// SUB for IOPub and REQ for the heartbeat.
pub struct ZmqTransport {
    signer: Signer,
    shell: Mutex<DealerSendHalf>,
    control: Mutex<DealerSendHalf>,
    stdin: Mutex<DealerSendHalf>,
    heartbeat: Mutex<Option<ReqSocket>>,
    heartbeat_endpoint: String,
    inbound: StdMutex<Option<mpsc::UnboundedReceiver<Inbound>>>,
    readers: Vec<JoinHandle<()>>,
}

impl ZmqTransport {
    /// Connects to every channel of a kernel (waiting for it to listen).
    pub async fn connect(info: &ConnectionInfo) -> Result<Self> {
        let signer = info.signer()?;
        let (tx, rx) = mpsc::unbounded_channel();
        let mut readers = Vec::new();

        // Shell and stdin share one identity: a kernel sends `input_request`
        // to the identity the `execute_request` came from (as
        // jupyter_client does with its session id).
        let identity = PeerIdentity::try_from(uuid::Uuid::new_v4().to_string().into_bytes())?;
        let mut dealer = async |channel: Channel| -> Result<DealerSendHalf> {
            let mut options = SocketOptions::default();
            options.peer_identity(identity.clone());
            let mut socket = DealerSocket::with_options(options);
            socket.connect(&info.endpoint(channel)?).await?;
            let (send, recv) = socket.split();
            readers.push(spawn_reader(recv, channel, signer.clone(), tx.clone()));
            Ok(send)
        };
        let shell = dealer(Channel::Shell).await?;
        let control = dealer(Channel::Control).await?;
        let stdin = dealer(Channel::Stdin).await?;

        let mut iopub = SubSocket::new();
        iopub.connect(&info.endpoint(Channel::IoPub)?).await?;
        iopub.subscribe("").await?;
        readers.push(spawn_reader(iopub, Channel::IoPub, signer.clone(), tx));

        Ok(Self {
            signer,
            shell: Mutex::new(shell),
            control: Mutex::new(control),
            stdin: Mutex::new(stdin),
            heartbeat: Mutex::new(None),
            heartbeat_endpoint: info.endpoint(Channel::Heartbeat)?,
            inbound: StdMutex::new(Some(rx)),
            readers,
        })
    }
}

impl Drop for ZmqTransport {
    fn drop(&mut self) {
        for reader in &self.readers {
            reader.abort();
        }
    }
}

fn spawn_reader<S: SocketRecv + Send + 'static>(
    mut socket: S,
    channel: Channel,
    signer: Signer,
    tx: mpsc::UnboundedSender<Inbound>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let item = match socket.recv().await {
                Ok(message) => match Message::from_frames(message.into_vec(), &signer) {
                    Ok(message) => Inbound::Message(channel, Box::new(message)),
                    Err(error) => Inbound::Rejected(channel, error),
                },
                Err(_) => {
                    let _ = tx.send(Inbound::Closed(channel));
                    return;
                }
            };
            if tx.send(item).is_err() {
                return;
            }
        }
    })
}

/// A multipart ZeroMQ message from frames.
pub(crate) fn zmq_message(frames: Vec<Bytes>) -> Result<ZmqMessage> {
    ZmqMessage::try_from(frames).map_err(|e| JupyterError::Zmq(e.to_string()))
}

#[async_trait]
impl KernelTransport for ZmqTransport {
    async fn send(&self, channel: Channel, message: Message) -> Result<()> {
        let frames = zmq_message(message.to_frames(&self.signer)?)?;
        let socket = match channel {
            Channel::Shell => &self.shell,
            Channel::Control => &self.control,
            Channel::Stdin => &self.stdin,
            Channel::IoPub | Channel::Heartbeat => {
                return Err(JupyterError::Unsupported(format!("sending on {channel:?}")));
            }
        };
        socket.lock().await.send(frames).await?;
        Ok(())
    }

    async fn heartbeat(&self, timeout: Duration) -> Result<()> {
        let mut slot = self.heartbeat.lock().await;
        let round_trip = async {
            if slot.is_none() {
                let mut socket = ReqSocket::new();
                socket.connect(&self.heartbeat_endpoint).await?;
                *slot = Some(socket);
            }
            let Some(socket) = slot.as_mut() else {
                return Err(JupyterError::Closed);
            };
            socket.send(ZmqMessage::from("ping")).await?;
            socket.recv().await?;
            Ok(())
        };
        match tokio::time::timeout(timeout, round_trip).await {
            Ok(Ok(())) => Ok(()),
            failed => {
                // A REQ socket waiting for a reply cannot send again: start over.
                *slot = None;
                match failed {
                    Ok(Err(e)) => Err(e),
                    _ => Err(JupyterError::Timeout("the heartbeat")),
                }
            }
        }
    }

    fn take_inbound(&self) -> Option<mpsc::UnboundedReceiver<Inbound>> {
        self.inbound.lock().ok()?.take()
    }
}
