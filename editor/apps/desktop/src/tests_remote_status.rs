//! A remote folder's connection in the window: the status bar item, the
//! banner and read-only editors while it is down, reconnecting by itself
//! and on click, and closing it. The "remote" machine is
//! ferrum-remote-server on a thread of this process (the loopback).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use ferrumeditor_core::host::HostId;
use ferrumeditor_core::session::RemoteTarget;
use gpui::{Entity, TestAppContext, VisualTestContext};

use crate::editor::EditorView;
use crate::tests_remote_open::{fake_connector, loopback, project, window_with};
use crate::workspace::{ConnState, Connected, Workspace};

/// A window with `<project>/app` open on "devbox", `src/main.rs` in a tab.
fn remote_window<'a>(
    user: &std::path::Path,
    root: &std::path::Path,
    cx: &'a mut TestAppContext,
) -> (
    Entity<Workspace>,
    Entity<EditorView>,
    &'a mut VisualTestContext,
) {
    let connector = fake_connector(root.to_path_buf(), Arc::new(Mutex::new(Vec::new())));
    let (workspace, cx) = window_with(connector, user, cx);
    let app = root.join("app");
    let editor = workspace.update_in(cx, |w, window, cx| {
        let connected = Connected {
            host: Arc::new(loopback(HostId::Ssh("devbox".into()))),
            folder: None,
            forward_ports: Vec::new(),
        };
        let target = RemoteTarget::Ssh {
            host: "devbox".into(),
        };
        w.adopt_remote(target, connected, app.clone(), window, cx);
        w.open_file(&app.join("src/main.rs"), window, cx)
    });
    cx.run_until_parked();
    (workspace, editor.expect("editor"), cx)
}

fn status(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Option<ConnState> {
    workspace.read_with(cx, |w, _| w.remote_status().map(|(_, state)| state))
}

fn tick(cx: &mut VisualTestContext, seconds: u64) {
    cx.executor().advance_clock(Duration::from_secs(seconds));
    cx.run_until_parked();
}

#[gpui::test]
fn the_status_item_names_the_machine(cx: &mut TestAppContext) {
    let (_dir, root) = project();
    let user = tempfile::tempdir().expect("user dir");
    let (workspace, _, cx) = remote_window(user.path(), &root, cx);
    assert_eq!(
        workspace.read_with(cx, |w, _| w.remote_status()),
        Some(("SSH: devbox".to_string(), ConnState::Connected))
    );
    assert!(cx.debug_bounds("status-remote").is_some());
    assert!(cx.debug_bounds("remote-banner").is_none());

    // Close Remote Connection: back to an empty local window.
    workspace.update_in(cx, |w, window, cx| {
        w.run_command("remote:close-connection", window, cx)
    });
    cx.run_until_parked();
    workspace.read_with(cx, |w, _| {
        assert!(w.remote_status().is_none());
        assert!(w.host.id().is_local());
        assert!(w.root.is_none());
        assert!(w.active_editor().is_none());
    });
    assert!(cx.debug_bounds("status-remote").is_none());
}

#[gpui::test]
fn a_lost_connection_makes_files_read_only_until_it_is_back(cx: &mut TestAppContext) {
    let (_dir, root) = project();
    let user = tempfile::tempdir().expect("user dir");
    let (workspace, editor, cx) = remote_window(user.path(), &root, cx);
    let host = workspace
        .read_with(cx, |w, _| w.remote_host())
        .expect("remote host");

    // The link drops: noticed within a second; the banner shows, editors
    // refuse edits and saves, and the first try is scheduled.
    host.disconnect();
    tick(cx, 1);
    assert_eq!(
        status(&workspace, cx),
        Some(ConnState::Reconnecting { attempt: 1 })
    );
    assert!(cx.debug_bounds("remote-banner").is_some());
    assert!(editor.read_with(cx, |e, _| e.is_offline()));
    editor.update_in(cx, |e, window, cx| e.focus(window, cx));
    cx.simulate_input("x");
    assert_eq!(
        editor.read_with(cx, |e, _| e.state.text()),
        "fn main() {}\n"
    );
    assert!(editor.update(cx, |e, cx| e.save(None, cx)).is_err());

    // One second later it reconnects by itself.
    tick(cx, 1);
    assert_eq!(status(&workspace, cx), Some(ConnState::Connected));
    assert!(host.is_connected());
    assert!(!editor.read_with(cx, |e, _| e.is_offline()));
    assert!(cx.debug_bounds("remote-banner").is_none());
    cx.simulate_input("// ");
    assert_eq!(
        editor.read_with(cx, |e, _| e.state.text()),
        "// fn main() {}\n"
    );
    workspace.update_in(cx, |w, window, cx| {
        w.save_editor(editor.clone(), false, None, window, cx)
    });
    cx.run_until_parked();
    assert_eq!(
        std::fs::read_to_string(root.join("app/src/main.rs")).expect("saved"),
        "// fn main() {}\n"
    );

    // Dropped again: the banner's Reconnect (remote:reconnect) does not
    // wait for the next try.
    host.disconnect();
    tick(cx, 1);
    assert!(matches!(
        status(&workspace, cx),
        Some(ConnState::Reconnecting { .. })
    ));
    workspace.update_in(cx, |w, window, cx| {
        w.run_command("remote:reconnect", window, cx)
    });
    cx.run_until_parked();
    assert_eq!(status(&workspace, cx), Some(ConnState::Connected));
    let log = workspace.read_with(cx, |w, _| w.remote_log_lines());
    assert!(
        log.iter()
            .filter(|l| l.starts_with("Reconnected to SSH: devbox"))
            .count()
            == 2,
        "{log:?}"
    );
}

#[gpui::test]
fn terminals_and_tasks_run_on_the_remote_machine(cx: &mut TestAppContext) {
    let (_dir, root) = project();
    std::fs::write(root.join("app/Makefile"), "build:\n\ttrue\n").expect("write");
    let user = tempfile::tempdir().expect("user dir");
    let (workspace, _, cx) = remote_window(user.path(), &root, cx);

    // The Term pane connects to the server's own terminals.
    let endpoint = workspace.read_with(cx, |w, _| w.term_options_for_host().endpoint);
    assert_eq!(endpoint.map(|e| e.label), Some("ssh:devbox".to_string()));

    // A task runs in a terminal tab, as on this machine.
    workspace.update_in(cx, |w, window, cx| {
        w.run_command("workspace:trust-folder", window, cx);
        w.run_command("tasks:build", window, cx);
    });
    cx.run_until_parked();
    let ran = workspace.read_with(cx, |w, _| w.tools().dry_run.clone().unwrap_or_default());
    assert!(ran.len() == 1 && ran[0].contains("make build"), "{ran:?}");
}

/// A line echo server on 127.0.0.1; its port.
fn echo_server() -> u16 {
    use std::io::{BufRead as _, Write as _};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut out = stream.try_clone().expect("clone");
                for line in std::io::BufReader::new(stream).lines() {
                    let Ok(line) = line else { break };
                    if writeln!(out, "echo:{line}").is_err() {
                        break;
                    }
                }
            });
        }
    });
    port
}

fn round_trip(port: u16, text: &str) -> String {
    use std::io::{BufRead as _, Write as _};
    let stream = std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("timeout");
    let mut out = stream.try_clone().expect("clone");
    writeln!(out, "{text}").expect("write");
    let mut line = String::new();
    std::io::BufReader::new(stream)
        .read_line(&mut line)
        .expect("read");
    line.trim_end().to_string()
}

/// The local port of a forward's label ("localhost:3000 → …").
fn local_port(label: &str) -> u16 {
    label
        .strip_prefix("localhost:")
        .and_then(|rest| rest.split(' ').next())
        .and_then(|p| p.parse().ok())
        .expect("local port")
}

#[gpui::test]
fn ports_forward_to_the_remote_side(cx: &mut TestAppContext) {
    let (_dir, root) = project();
    let user = tempfile::tempdir().expect("user dir");
    let (echo, other) = (echo_server(), echo_server());
    let connector = fake_connector(root.clone(), Arc::new(Mutex::new(Vec::new())));
    let (workspace, cx) = window_with(connector, user.path(), cx);

    // A dev container's forwardPorts start with the connection.
    workspace.update_in(cx, |w, window, cx| {
        let connected = Connected {
            host: Arc::new(loopback(HostId::Container("c0ffee".into()))),
            folder: None,
            forward_ports: vec![("127.0.0.1".into(), echo)],
        };
        let target = RemoteTarget::Container {
            local_folder: root.clone(),
        };
        w.adopt_remote(target, connected, root.join("app"), window, cx);
    });
    let labels = workspace.read_with(cx, |w, _| w.forward_labels());
    assert_eq!(labels.len(), 1);
    assert!(
        labels[0].ends_with(&format!("→ 127.0.0.1:{echo}")),
        "{labels:?}"
    );
    assert_eq!(round_trip(local_port(&labels[0]), "hi"), "echo:hi");

    // "Forward a Port…" adds one; a bad entry is refused.
    workspace.update_in(cx, |w, window, cx| {
        w.run_command("remote:forward-port", window, cx)
    });
    cx.run_until_parked();
    cx.simulate_input("not a port");
    cx.simulate_keystrokes("enter");
    assert!(workspace.read_with(cx, |w, _| w.has_dialog()));
    cx.simulate_keystrokes("escape");
    assert!(!workspace.read_with(cx, |w, _| w.has_dialog()));
    workspace.update_in(cx, |w, window, cx| {
        w.run_command("remote:forward-port", window, cx)
    });
    cx.run_until_parked();
    cx.simulate_input(&format!("127.0.0.1:{other}"));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(!workspace.read_with(cx, |w, _| w.has_dialog()));
    let labels = workspace.read_with(cx, |w, _| w.forward_labels());
    assert_eq!(labels.len(), 2, "{labels:?}");
    assert_eq!(round_trip(local_port(&labels[1]), "there"), "echo:there");

    // Stopping one (the status menu's entry) closes its listener.
    let first = local_port(&labels[0]);
    workspace.update(cx, |w, cx| w.stop_forward(0, cx));
    assert_eq!(workspace.read_with(cx, |w, _| w.forward_labels().len()), 1);
    std::thread::sleep(Duration::from_millis(100));
    assert!(std::net::TcpStream::connect(("127.0.0.1", first)).is_err());
}
