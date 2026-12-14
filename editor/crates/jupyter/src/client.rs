//! Talking to one running kernel: execute code and get its events, ask for
//! kernel info, interrupt, shut down and check the heartbeat. Replies and
//! IOPub messages are routed to the request they answer by the parent
//! header's `msg_id`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::connection::{Channel, ConnectionInfo};
use crate::error::{JupyterError, Result};
use crate::events::{ExecutionState, KernelEvent, KernelInfo, Reply};
use crate::transport::{Inbound, KernelTransport, ZmqTransport};
use crate::wire::Message;

/// How long one `kernel_info_request` waits while waiting for a kernel to
/// be ready.
const READY_ATTEMPT: Duration = Duration::from_millis(1000);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecuteOptions {
    pub silent: bool,
    pub store_history: bool,
    pub allow_stdin: bool,
    pub stop_on_error: bool,
}

impl Default for ExecuteOptions {
    fn default() -> Self {
        Self {
            silent: false,
            store_history: true,
            allow_stdin: false,
            stop_on_error: true,
        }
    }
}

enum Route {
    /// Every event, until both the reply and the `idle` status arrived.
    Tracked {
        events: mpsc::UnboundedSender<KernelEvent>,
        replied: bool,
        idle: bool,
    },
    /// Just the reply.
    Reply(oneshot::Sender<Message>),
}

type Routes = Arc<Mutex<HashMap<String, Route>>>;

/// A running request's events. Ends after the reply and the kernel going
/// idle (or when the kernel goes away).
pub struct Execution {
    pub msg_id: String,
    events: mpsc::UnboundedReceiver<KernelEvent>,
}

impl Execution {
    pub async fn next(&mut self) -> Option<KernelEvent> {
        self.events.recv().await
    }

    /// All events until the request is done.
    pub async fn collect(mut self) -> Vec<KernelEvent> {
        let mut all = Vec::new();
        while let Some(event) = self.events.recv().await {
            all.push(event);
        }
        all
    }
}

pub struct KernelClient {
    transport: Arc<dyn KernelTransport>,
    session: String,
    username: String,
    routes: Routes,
    status: watch::Receiver<ExecutionState>,
    rejected: Arc<AtomicU64>,
    last_input_request: Arc<Mutex<Option<Message>>>,
    dispatcher: JoinHandle<()>,
}

impl Drop for KernelClient {
    fn drop(&mut self) {
        self.dispatcher.abort();
    }
}

impl KernelClient {
    /// Connects to a kernel over ZeroMQ.
    pub async fn connect(info: &ConnectionInfo) -> Result<Self> {
        Self::new(Arc::new(ZmqTransport::connect(info).await?))
    }

    /// A client over any transport (whose inbound stream is not taken yet).
    pub fn new(transport: Arc<dyn KernelTransport>) -> Result<Self> {
        let inbound = transport.take_inbound().ok_or(JupyterError::Closed)?;
        let routes: Routes = Arc::default();
        let (status_tx, status) = watch::channel(ExecutionState::Starting);
        let rejected = Arc::new(AtomicU64::new(0));
        let last_input_request = Arc::new(Mutex::new(None));
        let dispatcher = tokio::spawn(dispatch(
            inbound,
            routes.clone(),
            status_tx,
            rejected.clone(),
            last_input_request.clone(),
        ));
        Ok(Self {
            transport,
            session: uuid::Uuid::new_v4().to_string(),
            username: std::env::var("USER")
                .or_else(|_| std::env::var("USERNAME"))
                .unwrap_or_else(|_| "ferrum".into()),
            routes,
            status,
            rejected,
            last_input_request,
            dispatcher,
        })
    }

    pub fn session(&self) -> &str {
        &self.session
    }

    /// The kernel's last reported execution state.
    pub fn status(&self) -> watch::Receiver<ExecutionState> {
        self.status.clone()
    }

    /// Messages dropped because their signature was wrong.
    pub fn rejected_messages(&self) -> u64 {
        self.rejected.load(Ordering::Relaxed)
    }

    fn message(&self, msg_type: &str, content: Value) -> Message {
        Message::new(msg_type, content, &self.session, &self.username)
    }

    fn lock_routes(&self) -> std::sync::MutexGuard<'_, HashMap<String, Route>> {
        self.routes.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Sends a request whose events are all wanted.
    async fn tracked(&self, channel: Channel, message: Message) -> Result<Execution> {
        let msg_id = message.msg_id().to_string();
        let (events, rx) = mpsc::unbounded_channel();
        let route = Route::Tracked {
            events,
            replied: false,
            idle: false,
        };
        self.lock_routes().insert(msg_id.clone(), route);
        if let Err(e) = self.transport.send(channel, message).await {
            self.lock_routes().remove(&msg_id);
            return Err(e);
        }
        Ok(Execution { msg_id, events: rx })
    }

    /// Runs code; the events stream ends once the kernel is done with it.
    pub async fn execute(&self, code: &str, options: ExecuteOptions) -> Result<Execution> {
        let message = self.message(
            "execute_request",
            json!({
                "code": code,
                "silent": options.silent,
                "store_history": options.store_history,
                "user_expressions": {},
                "allow_stdin": options.allow_stdin,
                "stop_on_error": options.stop_on_error,
            }),
        );
        self.tracked(Channel::Shell, message).await
    }

    /// Sends a request and waits for its reply.
    pub async fn request(
        &self,
        channel: Channel,
        msg_type: &str,
        content: Value,
        timeout: Duration,
    ) -> Result<Message> {
        let message = self.message(msg_type, content);
        let msg_id = message.msg_id().to_string();
        let (tx, rx) = oneshot::channel();
        self.lock_routes().insert(msg_id.clone(), Route::Reply(tx));
        let result = async {
            self.transport.send(channel, message).await?;
            match tokio::time::timeout(timeout, rx).await {
                Ok(Ok(reply)) => Ok(reply),
                Ok(Err(_)) => Err(JupyterError::Closed),
                Err(_) => Err(JupyterError::Timeout("a kernel reply")),
            }
        }
        .await;
        self.lock_routes().remove(&msg_id);
        result
    }

    pub async fn kernel_info(&self, timeout: Duration) -> Result<KernelInfo> {
        let reply = self
            .request(Channel::Shell, "kernel_info_request", json!({}), timeout)
            .await?;
        Ok(serde_json::from_value(reply.content)?)
    }

    /// Waits until the kernel answers `kernel_info` on shell *and* IOPub
    /// carries its status for it, so no output is missed on a fresh
    /// connection (a SUB socket only gets messages once subscribed).
    pub async fn wait_for_ready(&self, timeout: Duration) -> Result<KernelInfo> {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            let message = self.message("kernel_info_request", json!({}));
            let mut request = self.tracked(Channel::Shell, message).await?;
            let attempt = deadline.min(Instant::now() + READY_ATTEMPT);
            let mut reply = None;
            loop {
                match tokio::time::timeout_at(attempt, request.next()).await {
                    Ok(Some(KernelEvent::Reply(r))) => reply = Some(r),
                    Ok(Some(_)) => {}
                    // The stream ended: reply and idle both arrived.
                    Ok(None) => match reply {
                        Some(reply) => return Ok(serde_json::from_value(reply.content)?),
                        None => return Err(JupyterError::Closed),
                    },
                    Err(_) => break,
                }
            }
            self.lock_routes().remove(&request.msg_id);
        }
        Err(JupyterError::Timeout("the kernel to be ready"))
    }

    /// `interrupt_request` on the control channel (for kernels whose
    /// interrupt mode is `message`).
    pub async fn interrupt_request(&self, timeout: Duration) -> Result<Reply> {
        let reply = self
            .request(Channel::Control, "interrupt_request", json!({}), timeout)
            .await?;
        Ok(Reply::from_message(&reply))
    }

    pub async fn shutdown_request(&self, restart: bool, timeout: Duration) -> Result<Reply> {
        let reply = self
            .request(
                Channel::Control,
                "shutdown_request",
                json!({ "restart": restart }),
                timeout,
            )
            .await?;
        Ok(Reply::from_message(&reply))
    }

    pub async fn heartbeat(&self, timeout: Duration) -> Result<()> {
        self.transport.heartbeat(timeout).await
    }

    /// Answers the last `input_request`.
    pub async fn input_reply(&self, value: &str) -> Result<()> {
        let request = self
            .last_input_request
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .ok_or_else(|| JupyterError::Kernel("no input was requested".into()))?;
        let reply = Message::child_of(
            &request,
            "input_reply",
            json!({ "value": value }),
            &self.session,
        );
        self.transport.send(Channel::Stdin, reply).await
    }
}

fn is_reply(channel: Channel, message: &Message) -> bool {
    matches!(channel, Channel::Shell | Channel::Control) && message.msg_type().ends_with("_reply")
}

async fn dispatch(
    mut inbound: mpsc::UnboundedReceiver<Inbound>,
    routes: Routes,
    status: watch::Sender<ExecutionState>,
    rejected: Arc<AtomicU64>,
    last_input_request: Arc<Mutex<Option<Message>>>,
) {
    while let Some(item) = inbound.recv().await {
        let (channel, message) = match item {
            Inbound::Message(channel, message) => (channel, *message),
            Inbound::Rejected(..) => {
                rejected.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            Inbound::Closed(Channel::Shell | Channel::IoPub) => break,
            Inbound::Closed(_) => continue,
        };
        let event = if is_reply(channel, &message) {
            KernelEvent::Reply(Reply::from_message(&message))
        } else {
            KernelEvent::from_message(&message)
        };
        if channel == Channel::IoPub
            && let KernelEvent::Status(state) = event
        {
            status.send_replace(state);
        }
        if channel == Channel::Stdin && matches!(event, KernelEvent::InputRequest { .. }) {
            *last_input_request.lock().unwrap_or_else(|e| e.into_inner()) = Some(message.clone());
        }
        let Some(parent) = message.parent_msg_id().map(str::to_string) else {
            continue;
        };
        let mut routes = routes.lock().unwrap_or_else(|e| e.into_inner());
        match routes.get_mut(&parent) {
            Some(Route::Tracked {
                events,
                replied,
                idle,
            }) => {
                *replied |= matches!(event, KernelEvent::Reply(_));
                *idle |=
                    channel == Channel::IoPub && event == KernelEvent::Status(ExecutionState::Idle);
                let done = *replied && *idle;
                let _ = events.send(event);
                if done {
                    routes.remove(&parent);
                }
            }
            Some(Route::Reply(_)) if is_reply(channel, &message) => {
                if let Some(Route::Reply(tx)) = routes.remove(&parent) {
                    let _ = tx.send(message);
                }
            }
            _ => {}
        }
    }
    status.send_replace(ExecutionState::Dead);
    routes.lock().unwrap_or_else(|e| e.into_inner()).clear();
}
