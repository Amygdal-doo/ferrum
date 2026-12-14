//! An in-process kernel for tests, on the same ZeroMQ sockets a real
//! kernel binds (ROUTER shell/control/stdin, PUB IOPub, REP heartbeat).
//! What it does depends on the code it is asked to run:
//!
//! | code             | does                                                  |
//! |------------------|-------------------------------------------------------|
//! | `print('hi')`    | `hi\n` on stdout                                      |
//! | `display_png`    | `display_data` with a PNG and text                    |
//! | `1+1`            | `execute_result` `2`                                  |
//! | `1/0`            | a `ZeroDivisionError`                                 |
//! | `sleep`          | runs until interrupted, then a `KeyboardInterrupt`    |
//! | `bad_signature`  | a stdout stream signed with the wrong key, then `ok`  |
//! | `input`          | asks for input on stdin and prints it                 |
//! | anything else    | nothing                                               |

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{Value, json};
use tokio::sync::{Mutex, Notify};
use tokio::task::JoinHandle;
use zeromq::{
    Endpoint, PubSocket, RepSocket, RouterSocket, Socket as _, SocketRecv as _, SocketSend as _,
};

use crate::connection::ConnectionInfo;
use crate::error::{JupyterError, Result};
use crate::transport::zmq_message;
use crate::wire::{Message, Signer};

/// A 1×1 PNG.
pub const PNG_BASE64: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";

pub struct FakeKernel {
    pub connection: ConnectionInfo,
    tasks: Vec<JoinHandle<()>>,
}

impl Drop for FakeKernel {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

struct State {
    signer: Signer,
    iopub: Mutex<PubSocket>,
    stdin: Mutex<RouterSocket>,
    interrupt: Notify,
    count: Mutex<u64>,
}

async fn bind<S: zeromq::Socket>(socket: &mut S) -> Result<u16> {
    match socket.bind("tcp://127.0.0.1:0").await? {
        Endpoint::Tcp(_, port) => Ok(port),
        other => Err(JupyterError::Zmq(format!("bound to {other}"))),
    }
}

impl FakeKernel {
    pub async fn start() -> Result<Self> {
        let mut shell = RouterSocket::new();
        let mut control = RouterSocket::new();
        let mut stdin = RouterSocket::new();
        let mut iopub = PubSocket::new();
        let mut hb = RepSocket::new();
        let connection = ConnectionInfo {
            ip: "127.0.0.1".into(),
            transport: "tcp".into(),
            shell_port: bind(&mut shell).await?,
            iopub_port: bind(&mut iopub).await?,
            stdin_port: bind(&mut stdin).await?,
            control_port: bind(&mut control).await?,
            hb_port: bind(&mut hb).await?,
            key: uuid::Uuid::new_v4().to_string(),
            signature_scheme: "hmac-sha256".into(),
            kernel_name: Some("fake".into()),
        };
        let state = Arc::new(State {
            signer: connection.signer()?,
            iopub: Mutex::new(iopub),
            stdin: Mutex::new(stdin),
            interrupt: Notify::new(),
            count: Mutex::new(0),
        });
        let (control_tx, mut control_rx) = control.split();
        let control_tx = Arc::new(Mutex::new(control_tx));
        let (shell_tx, mut shell_rx) = shell.split();
        let shell_tx = Arc::new(Mutex::new(shell_tx));

        let shell_task = {
            let state = state.clone();
            tokio::spawn(async move {
                while let Ok(frames) = shell_rx.recv().await {
                    let Ok(request) = Message::from_frames(frames.into_vec(), &state.signer) else {
                        continue;
                    };
                    let reply = state.handle_shell(&request).await;
                    let _ = state.send(&shell_tx, &request, reply).await;
                }
            })
        };
        let control_task = {
            let state = state.clone();
            tokio::spawn(async move {
                while let Ok(frames) = control_rx.recv().await {
                    let Ok(request) = Message::from_frames(frames.into_vec(), &state.signer) else {
                        continue;
                    };
                    let reply = match request.msg_type() {
                        "interrupt_request" => {
                            state.interrupt.notify_one();
                            ("interrupt_reply", json!({"status": "ok"}))
                        }
                        "shutdown_request" => (
                            "shutdown_reply",
                            json!({"status": "ok", "restart": request.content["restart"]}),
                        ),
                        _ => continue,
                    };
                    let _ = state.send(&control_tx, &request, reply).await;
                }
            })
        };
        let hb_task = tokio::spawn(async move {
            while let Ok(ping) = hb.recv().await {
                if hb.send(ping).await.is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            connection,
            tasks: vec![shell_task, control_task, hb_task],
        })
    }
}

impl State {
    async fn send(
        &self,
        socket: &Mutex<zeromq::RouterSendHalf>,
        request: &Message,
        (msg_type, content): (&str, Value),
    ) -> Result<()> {
        let reply = Message::child_of(request, msg_type, content, "fake-kernel");
        let frames = zmq_message(reply.to_frames(&self.signer)?)?;
        socket.lock().await.send(frames).await?;
        Ok(())
    }

    async fn publish_signed(
        &self,
        parent: &Message,
        msg_type: &str,
        content: Value,
        signer: &Signer,
    ) {
        let mut message = Message::child_of(parent, msg_type, content, "fake-kernel");
        message.identities = vec![Bytes::from(format!("kernel.fake.{msg_type}"))];
        if let Ok(frames) = message
            .to_frames(signer)
            .map_err(JupyterError::from)
            .and_then(zmq_message)
        {
            let _ = self.iopub.lock().await.send(frames).await;
        }
    }

    async fn publish(&self, parent: &Message, msg_type: &str, content: Value) {
        self.publish_signed(parent, msg_type, content, &self.signer)
            .await;
    }

    async fn handle_shell(&self, request: &Message) -> (&'static str, Value) {
        self.publish(request, "status", json!({"execution_state": "busy"}))
            .await;
        let reply = match request.msg_type() {
            "kernel_info_request" => (
                "kernel_info_reply",
                json!({
                    "status": "ok", "protocol_version": "5.3", "implementation": "fake",
                    "implementation_version": "0.1", "banner": "Fake kernel",
                    "language_info": {"name": "python", "version": "3.12", "mimetype": "text/x-python",
                        "file_extension": ".py"},
                }),
            ),
            "execute_request" => self.execute(request).await,
            _ => ("error_reply", json!({"status": "error"})),
        };
        self.publish(request, "status", json!({"execution_state": "idle"}))
            .await;
        reply
    }

    async fn execute(&self, request: &Message) -> (&'static str, Value) {
        let count = {
            let mut count = self.count.lock().await;
            *count += 1;
            *count
        };
        let code = request.content["code"].as_str().unwrap_or("").to_string();
        self.publish(
            request,
            "execute_input",
            json!({"code": code, "execution_count": count}),
        )
        .await;
        let error = |ename: &str, evalue: &str| {
            json!({"ename": ename, "evalue": evalue,
                "traceback": [format!("\u{1b}[0;31m{ename}\u{1b}[0m: {evalue}")]})
        };
        let failure = match code.as_str() {
            "print('hi')" => {
                self.publish(request, "stream", json!({"name": "stdout", "text": "hi\n"}))
                    .await;
                None
            }
            "display_png" => {
                let data = json!({"image/png": PNG_BASE64, "text/plain": "<Image>"});
                let content =
                    json!({"data": data, "metadata": {}, "transient": {"display_id": "img"}});
                self.publish(request, "display_data", content).await;
                None
            }
            "1+1" => {
                let content =
                    json!({"data": {"text/plain": "2"}, "metadata": {}, "execution_count": count});
                self.publish(request, "execute_result", content).await;
                None
            }
            "1/0" => Some(error("ZeroDivisionError", "division by zero")),
            "sleep" => {
                let interrupted = tokio::select! {
                    _ = self.interrupt.notified() => true,
                    _ = tokio::time::sleep(Duration::from_secs(30)) => false,
                };
                interrupted.then(|| error("KeyboardInterrupt", ""))
            }
            "bad_signature" => {
                let forged = Signer::new("hmac-sha256", "not-the-key").ok();
                if let Some(forged) = forged {
                    let content = json!({"name": "stdout", "text": "forged\n"});
                    self.publish_signed(request, "stream", content, &forged)
                        .await;
                }
                None
            }
            "input" => {
                let text = self.ask_input(request).await.unwrap_or_default();
                self.publish(
                    request,
                    "stream",
                    json!({"name": "stdout", "text": format!("got {text}\n")}),
                )
                .await;
                None
            }
            _ => None,
        };
        match failure {
            Some(error) => {
                self.publish(request, "error", error.clone()).await;
                let mut content = error;
                content["status"] = json!("error");
                content["execution_count"] = json!(count);
                ("execute_reply", content)
            }
            None => (
                "execute_reply",
                json!({"status": "ok", "execution_count": count, "user_expressions": {}}),
            ),
        }
    }

    /// Sends `input_request` to the requester's identity on stdin and
    /// waits for the answer.
    async fn ask_input(&self, request: &Message) -> Option<String> {
        let mut stdin = self.stdin.lock().await;
        let ask = Message::child_of(
            request,
            "input_request",
            json!({"prompt": "? ", "password": false}),
            "fake-kernel",
        );
        stdin
            .send(zmq_message(ask.to_frames(&self.signer).ok()?).ok()?)
            .await
            .ok()?;
        let frames = tokio::time::timeout(Duration::from_secs(10), stdin.recv())
            .await
            .ok()?
            .ok()?;
        let reply = Message::from_frames(frames.into_vec(), &self.signer).ok()?;
        reply.content["value"].as_str().map(str::to_string)
    }
}
