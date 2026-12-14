//! A language server started through a `RemoteHost` (loopback to the real
//! `ferrum-remote-server` binary), driven by the core's LSP client. This
//! binary is its own fake server: started with `--fake-lsp` it answers like
//! the pipe-based fake in `ferrumeditor_core::lsp::client`'s tests.

use std::io::BufReader;
use std::path::Path;

use ferrumeditor_core::lsp::transport::{read_message, write_message};
use ferrumeditor_core::lsp::{Client, Launch, ServerEvent};
use ferrumeditor_host::HostId;
use ferrumeditor_remote::{Loopback, RemoteHost};
use futures::StreamExt;
use futures::channel::mpsc::unbounded;
use futures::executor::block_on;
use serde_json::{Value, json};

fn main() {
    if std::env::args().any(|arg| arg == "--fake-lsp") {
        fake_lsp();
        return;
    }
    lsp_runs_through_the_remote_host();
    println!("test lsp_runs_through_the_remote_host ... ok");
    lsp_requests_fail_when_the_connection_drops();
    println!("test lsp_requests_fail_when_the_connection_drops ... ok");
}

/// Answers initialize, echoes `echo`, never answers `hang`, publishes
/// diagnostics after `didOpen`.
fn fake_lsp() {
    let mut input = BufReader::new(std::io::stdin());
    let mut out = std::io::stdout();
    while let Ok(Some(message)) = read_message(&mut input) {
        let reply = match message["method"].as_str().unwrap_or_default() {
            "initialize" => json!({"jsonrpc": "2.0", "id": 0,
                "result": {"capabilities": {"positionEncoding": "utf-8"}}}),
            "echo" => json!({"jsonrpc": "2.0", "id": message["id"], "result": message["params"]}),
            "textDocument/didOpen" => json!({"jsonrpc": "2.0",
                "method": "textDocument/publishDiagnostics",
                "params": {"uri": message["params"]["textDocument"]["uri"], "diagnostics": []}}),
            "exit" => break,
            _ => continue,
        };
        write_message(&mut out, &reply).expect("write");
    }
}

fn start(
    root: &Path,
) -> (
    RemoteHost,
    Client,
    futures::channel::mpsc::UnboundedReceiver<ServerEvent>,
) {
    let host = RemoteHost::connect(
        HostId::Ssh("loopback".into()),
        Loopback::binary(env!("CARGO_BIN_EXE_ferrum-remote-server")),
    )
    .expect("connect");
    let launch = Launch {
        program: std::env::current_exe().expect("current exe"),
        args: vec!["--fake-lsp".into()],
        path_env: None,
    };
    let (tx, rx) = unbounded();
    let client = Client::spawn_on(&host, "fake", &launch, root, None, tx).expect("spawn");
    (host, client, rx)
}

fn lsp_runs_through_the_remote_host() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (_host, client, mut events) = start(dir.path());
    client.notify(
        "textDocument/didOpen",
        json!({"textDocument": {"uri": "file:///remote/a.rs"}}),
    );
    assert_eq!(
        block_on(client.request("echo", json!({"x": 1}))),
        Ok(json!({"x": 1}))
    );
    assert!(client.is_ready());
    assert_eq!(block_on(events.next()), Some(ServerEvent::Ready));
    match block_on(events.next()) {
        Some(ServerEvent::Notification { method, params }) => {
            assert_eq!(method, "textDocument/publishDiagnostics");
            assert_eq!(params["uri"], "file:///remote/a.rs");
        }
        other => panic!("unexpected {other:?}"),
    }
}

fn lsp_requests_fail_when_the_connection_drops() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (host, client, _events) = start(dir.path());
    assert!(block_on(client.request("echo", Value::Null)).is_ok());
    let hanging = client.request("hang", Value::Null);
    host.disconnect();
    assert!(block_on(hanging).is_err());
    assert!(client.is_stopped());
}
