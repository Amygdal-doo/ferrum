//! Against a real ipykernel (libzmq on the other side). Needs Python with
//! ipykernel installed:
//!
//! ```sh
//! FERRUM_TEST_PYTHON=/path/to/venv/bin/python \
//!     cargo test -p ferrumeditor-jupyter --test real_ipykernel -- --ignored
//! ```

use std::collections::BTreeMap;
use std::time::Duration;

use ferrumeditor_jupyter::discovery::SpecSource;
use ferrumeditor_jupyter::{
    ExecuteOptions, InterruptMode, KernelClient, KernelEvent, KernelSpec, KernelSpecEntry,
    ReplyStatus, RunningKernel,
};
use ferrumeditor_notebook::{OutputArea, OutputKind};

const TIMEOUT: Duration = Duration::from_secs(60);

fn ipykernel(interrupt_mode: InterruptMode) -> KernelSpecEntry {
    let python = std::env::var("FERRUM_TEST_PYTHON").unwrap_or_else(|_| "python3".into());
    KernelSpecEntry {
        name: "python3".into(),
        resource_dir: None,
        spec: KernelSpec {
            argv: [
                &python,
                "-m",
                "ipykernel_launcher",
                "-f",
                "{connection_file}",
            ]
            .map(|s| s.to_string())
            .to_vec(),
            display_name: "Python 3".into(),
            language: "python".into(),
            interrupt_mode,
            env: BTreeMap::new(),
            metadata: serde_json::Value::Null,
        },
        source: SpecSource::Directory,
    }
}

/// Runs code and returns its outputs as a notebook cell would hold them,
/// and the reply status.
async fn run(client: &KernelClient, code: &str) -> (Vec<OutputKind>, Option<ReplyStatus>) {
    let execution = client
        .execute(code, ExecuteOptions::default())
        .await
        .expect("sent");
    let events = tokio::time::timeout(TIMEOUT, execution.collect())
        .await
        .expect("finishes");
    let mut area = OutputArea::default();
    let mut status = None;
    for event in events {
        match event {
            KernelEvent::Output { output, display_id } => area.push(output, display_id.as_deref()),
            KernelEvent::ClearOutput { wait } => area.clear(wait),
            KernelEvent::Reply(reply) => status = Some(reply.status),
            _ => {}
        }
    }
    let outputs = area.into_outputs().into_iter().map(|o| o.kind).collect();
    (outputs, status)
}

async fn exercise(interrupt_mode: InterruptMode) {
    let runtime = tempfile::tempdir().expect("runtime dir");
    let cwd = std::env::temp_dir();
    let mut kernel = RunningKernel::start(ipykernel(interrupt_mode), &cwd, runtime.path(), TIMEOUT)
        .await
        .unwrap_or_else(|e| panic!("ipykernel did not start: {e}"));
    assert_eq!(kernel.info().language_info.name, "python");
    kernel.client().heartbeat(TIMEOUT).await.expect("heartbeat");

    let (outputs, status) = run(kernel.client(), "print('hi', flush=True)\nprint('there')").await;
    assert_eq!(status, Some(ReplyStatus::Ok));
    let [OutputKind::Stream { text, .. }] = &outputs[..] else {
        panic!("{outputs:?}");
    };
    assert_eq!(text.text(), "hi\nthere\n");

    let (outputs, _) = run(kernel.client(), "1+1").await;
    let [OutputKind::ExecuteResult { data, .. }] = &outputs[..] else {
        panic!("{outputs:?}");
    };
    assert_eq!(data.text("text/plain").as_deref(), Some("2"));

    let (outputs, status) = run(kernel.client(), "1/0").await;
    assert_eq!(status, Some(ReplyStatus::Error));
    assert!(
        matches!(&outputs[..], [OutputKind::Error { ename, .. }] if ename == "ZeroDivisionError")
    );

    // Interrupt a long cell.
    let execution = kernel
        .client()
        .execute("import time\ntime.sleep(30)", ExecuteOptions::default())
        .await
        .expect("sent");
    tokio::time::sleep(Duration::from_millis(500)).await;
    kernel.interrupt(TIMEOUT).await.expect("interrupt");
    let events = tokio::time::timeout(Duration::from_secs(10), execution.collect())
        .await
        .expect("interrupted well before 30 s");
    assert!(events.iter().any(|e| matches!(
        e,
        KernelEvent::Output { output, .. }
            if matches!(&output.kind, OutputKind::Error { ename, .. } if ename == "KeyboardInterrupt")
    )));

    // Restart: state is gone, the kernel answers again.
    run(kernel.client(), "x = 5").await;
    kernel.restart(TIMEOUT).await.expect("restart");
    let (outputs, status) = run(kernel.client(), "x").await;
    assert_eq!(status, Some(ReplyStatus::Error), "{outputs:?}");

    let file = kernel.connection_file().to_path_buf();
    kernel.shutdown(TIMEOUT).await.expect("shutdown");
    assert!(!file.exists());
}

#[tokio::test]
#[ignore = "needs Python with ipykernel (set FERRUM_TEST_PYTHON)"]
async fn real_ipykernel_with_signal_interrupt() {
    exercise(InterruptMode::Signal).await;
}

#[tokio::test]
#[ignore = "needs Python with ipykernel (set FERRUM_TEST_PYTHON)"]
async fn real_ipykernel_with_message_interrupt() {
    exercise(InterruptMode::Message).await;
}
