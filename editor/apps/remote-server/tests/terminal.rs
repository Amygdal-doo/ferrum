//! Terminals through a `RemoteHost`: the server's embedded FerrumTerm
//! server, reached on a tunnel of the connection and driven with
//! FerrumTerm's own client, as the editor's Terminal pane does. The server
//! runs on this machine (its binary, or a thread of this process).

use std::time::Duration;

use ferrumeditor_host::{Host, HostId, TerminalEndpoint};
use ferrumeditor_remote::{Loopback, RemoteHost};
use ferrumterm_client::Client;
use ferrumterm_protocol::{Input, Request, Response, Spawn};

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("runtime")
}

async fn capture(client: &Client, target: &str) -> String {
    match client
        .request(Request::Capture {
            target: Some(target.into()),
            scrollback: false,
            unwrapped: false,
        })
        .await
        .expect("capture")
    {
        Response::Text { text } => text,
        other => panic!("{other:?}"),
    }
}

async fn eventually(client: &Client, target: &str, needle: &str) {
    for _ in 0..400 {
        if capture(client, target).await.contains(needle) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!(
        "{needle:?} never appeared: {:?}",
        capture(client, target).await
    );
}

/// Connects to the host's terminals.
async fn terminals(host: &RemoteHost) -> Client {
    let TerminalEndpoint::Remote(connector) = host.terminal_endpoint() else {
        panic!("a remote host's terminals are remote");
    };
    let (reader, writer) = tokio::task::spawn_blocking(move || connector.connect())
        .await
        .expect("join")
        .expect("terminal tunnel");
    let (client, _events) = Client::connect_io(reader, writer, "loopback", "test")
        .await
        .expect("hello from the terminal server");
    client
}

/// Starts `cat` in session `name`, types a line and waits for its echo.
async fn echo(client: &Client, name: &str, text: &str) {
    let created = client
        .request(Request::NewSession {
            name: Some(name.into()),
            spawn: Spawn {
                command: vec!["/bin/sh".into(), "-c".into(), "cat".into()],
                ..Spawn::default()
            },
        })
        .await
        .expect("new session");
    assert!(matches!(created, Response::Created { .. }), "{created:?}");
    client
        .request(Request::Input {
            target: Some(name.into()),
            input: vec![Input::Text(text.into()), Input::Key("Enter".into())],
        })
        .await
        .expect("input");
    eventually(client, name, &format!("{text}\n{text}")).await;
}

#[test]
fn a_terminal_on_the_server_echoes() {
    let host = RemoteHost::connect(
        HostId::Ssh("loopback".into()),
        Loopback::binary(env!("CARGO_BIN_EXE_ferrum-remote-server")),
    )
    .expect("connect");
    runtime().block_on(async {
        let client = terminals(&host).await;
        echo(&client, "remote", "remote-echo").await;
    });
}

#[test]
fn terminals_open_again_after_a_reconnect() {
    let host = RemoteHost::connect(
        HostId::Ssh("loopback".into()),
        Loopback::in_process(|reader, writer| {
            ferrum_remote_server::serve(reader, writer).ok();
        }),
    )
    .expect("connect");
    let rt = runtime();
    let endpoint = host.terminal_endpoint();
    rt.block_on(async {
        let client = terminals(&host).await;
        echo(&client, "before", "one").await;
    });
    host.disconnect();
    let TerminalEndpoint::Remote(connector) = &endpoint else {
        panic!("remote");
    };
    assert!(connector.connect().is_err(), "no tunnel while disconnected");
    host.reconnect().expect("reconnect");
    // The connector made before the drop works on the new connection.
    rt.block_on(async {
        let connector = connector.clone();
        let (reader, writer) = tokio::task::spawn_blocking(move || connector.connect())
            .await
            .expect("join")
            .expect("terminal tunnel after reconnecting");
        let (client, _events) = Client::connect_io(reader, writer, "loopback", "test")
            .await
            .expect("hello");
        echo(&client, "after", "two").await;
    });
}
