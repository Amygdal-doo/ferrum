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
