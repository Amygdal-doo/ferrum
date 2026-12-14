//! The client against an in-process kernel on real ZeroMQ sockets.

use std::time::Duration;

use ferrumeditor_jupyter::fake::FakeKernel;
use ferrumeditor_jupyter::{
    ExecuteOptions, ExecutionState, KernelClient, KernelEvent, ReplyStatus,
};
use ferrumeditor_notebook::{OutputKind, Rich};

const TIMEOUT: Duration = Duration::from_secs(10);

async fn connect() -> (FakeKernel, KernelClient) {
    let kernel = FakeKernel::start().await.expect("fake kernel");
    let client = KernelClient::connect(&kernel.connection)
        .await
        .expect("connects");
    let info = client.wait_for_ready(TIMEOUT).await.expect("ready");
    assert_eq!(info.implementation, "fake");
    assert_eq!(info.language_info.name, "python");
    (kernel, client)
}

async fn run(client: &KernelClient, code: &str) -> Vec<KernelEvent> {
    let execution = client
        .execute(code, ExecuteOptions::default())
        .await
        .expect("sent");
    tokio::time::timeout(TIMEOUT, execution.collect())
        .await
        .expect("finishes")
}

fn outputs(events: &[KernelEvent]) -> Vec<&OutputKind> {
    events
        .iter()
        .filter_map(|e| match e {
            KernelEvent::Output { output, .. } => Some(&output.kind),
            _ => None,
        })
        .collect()
}

fn reply_status(events: &[KernelEvent]) -> Option<ReplyStatus> {
    events.iter().find_map(|e| match e {
        KernelEvent::Reply(r) => Some(r.status),
        _ => None,
    })
}

#[tokio::test]
async fn stream_output_and_lifecycle_events() {
    let (_kernel, client) = connect().await;
    let events = run(&client, "print('hi')").await;
    // Shell and IOPub are separate sockets: the reply may come before the
    // IOPub messages, but busy comes before idle.
    let busy = events
        .iter()
        .position(|e| *e == KernelEvent::Status(ExecutionState::Busy));
    let idle = events
        .iter()
        .position(|e| *e == KernelEvent::Status(ExecutionState::Idle));
    assert!(busy.is_some() && busy < idle, "{events:?}");
    assert!(events.iter().any(|e| matches!(
        e,
        KernelEvent::ExecuteInput { code, execution_count: Some(_) } if code == "print('hi')"
    )));
    let [OutputKind::Stream { name, text }] = outputs(&events)[..] else {
        panic!("one stream: {events:?}");
    };
    assert_eq!((name.as_str(), text.text().as_str()), ("stdout", "hi\n"));
    assert_eq!(reply_status(&events), Some(ReplyStatus::Ok));
    assert_eq!(*client.status().borrow(), ExecutionState::Idle);
}

#[tokio::test]
async fn display_data_png() {
    let (_kernel, client) = connect().await;
    let events = run(&client, "display_png").await;
    let Some(KernelEvent::Output { output, display_id }) = events
        .iter()
        .find(|e| matches!(e, KernelEvent::Output { .. }))
    else {
        panic!("display: {events:?}");
    };
    assert_eq!(display_id.as_deref(), Some("img"));
    let Some(Rich::Image { mime, bytes }) = output.render() else {
        panic!("image");
    };
    assert_eq!(mime, "image/png");
    assert!(bytes.starts_with(b"\x89PNG"));
}

#[tokio::test]
async fn execute_result_and_counts() {
    let (_kernel, client) = connect().await;
    let first = run(&client, "1+1").await;
    let second = run(&client, "1+1").await;
    let count = |events: &[KernelEvent]| {
        events.iter().find_map(|e| match e {
            KernelEvent::Reply(r) => r.execution_count,
            _ => None,
        })
    };
    assert_eq!(count(&second), count(&first).map(|c| c + 1));
    let [OutputKind::ExecuteResult { data, .. }] = outputs(&second)[..] else {
        panic!("result");
    };
    assert_eq!(data.text("text/plain").as_deref(), Some("2"));
}

#[tokio::test]
async fn error_traceback() {
    let (_kernel, client) = connect().await;
    let events = run(&client, "1/0").await;
    let [
        OutputKind::Error {
            ename,
            evalue,
            traceback,
        },
    ] = outputs(&events)[..]
    else {
        panic!("error");
    };
    assert_eq!(
        (ename.as_str(), evalue.as_str()),
        ("ZeroDivisionError", "division by zero")
    );
    assert!(traceback[0].contains("\u{1b}[0;31m"));
    assert_eq!(reply_status(&events), Some(ReplyStatus::Error));
}

#[tokio::test]
async fn interrupting_a_long_cell() {
    let (_kernel, client) = connect().await;
    let execution = client
        .execute("sleep", ExecuteOptions::default())
        .await
        .expect("sent");
    tokio::time::sleep(Duration::from_millis(200)).await;
    let reply = client
        .interrupt_request(TIMEOUT)
        .await
        .expect("interrupted");
    assert_eq!(reply.status, ReplyStatus::Ok);
    let events = tokio::time::timeout(Duration::from_secs(5), execution.collect())
        .await
        .expect("stops well before the 30 s sleep");
    let [OutputKind::Error { ename, .. }] = outputs(&events)[..] else {
        panic!("KeyboardInterrupt: {events:?}");
    };
    assert_eq!(ename, "KeyboardInterrupt");
    // The kernel is usable afterwards.
    assert_eq!(
        reply_status(&run(&client, "1+1").await),
        Some(ReplyStatus::Ok)
    );
}

#[tokio::test]
async fn bad_signature_is_rejected() {
    let (_kernel, client) = connect().await;
    let events = run(&client, "bad_signature").await;
    assert!(
        outputs(&events).is_empty(),
        "forged output got through: {events:?}"
    );
    assert_eq!(reply_status(&events), Some(ReplyStatus::Ok));
    assert!(client.rejected_messages() >= 1);
}

#[tokio::test]
async fn input_request_round_trip() {
    let (_kernel, client) = connect().await;
    let options = ExecuteOptions {
        allow_stdin: true,
        ..ExecuteOptions::default()
    };
    let mut execution = client.execute("input", options).await.expect("sent");
    let mut events = Vec::new();
    while let Some(event) = tokio::time::timeout(TIMEOUT, execution.next())
        .await
        .expect("event")
    {
        if matches!(event, KernelEvent::InputRequest { .. }) {
            client.input_reply("42").await.expect("answered");
        }
        events.push(event);
    }
    let [OutputKind::Stream { text, .. }] = outputs(&events)[..] else {
        panic!("echo: {events:?}");
    };
    assert_eq!(text.text(), "got 42\n");
}

#[tokio::test]
async fn heartbeat_and_shutdown() {
    let (kernel, client) = connect().await;
    client.heartbeat(TIMEOUT).await.expect("beats");
    let reply = client
        .shutdown_request(false, TIMEOUT)
        .await
        .expect("reply");
    assert_eq!(reply.status, ReplyStatus::Ok);
    drop(kernel);
    assert!(client.heartbeat(Duration::from_millis(300)).await.is_err());
}
