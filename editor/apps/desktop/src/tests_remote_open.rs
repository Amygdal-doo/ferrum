//! Opening remote folders: the host picker, the connection made off the
//! UI thread, the folder prompt, session restore and the recent list, and
//! ssh's prompts in a dialog. A fake connector stands in for ssh and
//! docker: it serves the "remote" machine with ferrum-remote-server on a
//! thread of this process (the in-process loopback), over temp folders.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ferrumeditor_core::host::HostId;
use ferrumeditor_core::session::RemoteTarget;
use ferrumeditor_remote::{Loopback, Prompt, RemoteHost};
use gpui::{Entity, TestAppContext, VisualTestContext};

use crate::workspace::{Connected, RemoteConnector, Workspace};

/// A RemoteHost served in this process.
pub(crate) fn loopback(id: HostId) -> RemoteHost {
    RemoteHost::connect(
        id,
        Loopback::in_process(|reader, writer| {
            ferrum_remote_server::serve(reader, writer).ok();
        }),
    )
    .expect("connect to the in-process server")
}

/// Connects every target over the loopback; `home` is the remote home.
/// Records the targets it was asked for.
pub(crate) fn fake_connector(
    home: PathBuf,
    asked: Arc<Mutex<Vec<RemoteTarget>>>,
) -> RemoteConnector {
    RemoteConnector {
        connect: Arc::new(move |target, progress| {
            asked.lock().expect("lock").push(target.clone());
            progress("Starting the server…");
            let id = match target {
                RemoteTarget::Ssh { host } => HostId::Ssh(host.clone()),
                RemoteTarget::Container { .. } => HostId::Container("c0ffee".into()),
            };
            Ok(Connected {
                host: Arc::new(loopback(id)),
                folder: Some(home.clone()),
                forward_ports: Vec::new(),
            })
        }),
        hosts: Arc::new(|| vec![("devbox".into(), "me@10.0.0.2".into())]),
    }
}

/// A canonical temp project with `src/main.rs`.
pub(crate) fn project() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("canonical");
    std::fs::create_dir_all(root.join("app/src")).expect("mkdir");
    std::fs::write(root.join("app/src/main.rs"), "fn main() {}\n").expect("write");
    (dir, root)
}

/// Runs the executor until `done`, letting real threads (the server,
/// ssh's prompt) make progress in between.
pub(crate) fn wait_for(
    cx: &mut VisualTestContext,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) -> bool {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        if done(cx) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

pub(crate) fn window_with<'a>(
    connector: RemoteConnector,
    user_dir: &Path,
    cx: &'a mut TestAppContext,
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    crate::tests::init_with_user_dir(cx, user_dir);
    cx.update(|cx| cx.set_global(connector));
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();
    (workspace, cx)
}

#[gpui::test]
fn open_remote_folder_over_ssh(cx: &mut TestAppContext) {
    let (_dir, root) = project();
    let user = tempfile::tempdir().expect("user dir");
    let asked = Arc::new(Mutex::new(Vec::new()));
    let connector = fake_connector(root.clone(), asked.clone());
    let (workspace, cx) = window_with(connector, user.path(), cx);

    // The picker lists the ssh config's hosts; typed text is a host too.
    workspace.update_in(cx, |w, window, cx| {
        w.run_command("remote:open-ssh-folder", window, cx)
    });
    cx.run_until_parked();
    let picker = workspace.read_with(cx, |w, _| w.picker()).expect("picker");
    assert_eq!(
        picker.read_with(cx, |p, _| p.labels_and_details()),
        vec![("devbox".to_string(), "me@10.0.0.2".to_string())]
    );
    cx.simulate_input("me@other-box");
    cx.simulate_keystrokes("enter");

    // Connected off the UI thread; the folder prompt offers the home.
    assert!(wait_for(cx, |cx| workspace
        .read_with(cx, |w, _| w.remote_folder_input())
        .is_some()));
    assert_eq!(
        *asked.lock().expect("lock"),
        vec![RemoteTarget::Ssh {
            host: "me@other-box".into()
        }]
    );
    let input = workspace
        .read_with(cx, |w, _| w.remote_folder_input())
        .expect("folder prompt");
    assert_eq!(
        input.read_with(cx, |i, _| i.text().to_string()),
        root.display().to_string()
    );
    let log = workspace.read_with(cx, |w, _| w.remote_log_lines());
    assert!(log.iter().any(|l| l == "Starting the server…"), "{log:?}");

    // A file is refused; the folder opens in this (empty) window.
    let file = root.join("app/src/main.rs");
    input.update(cx, |i, cx| i.set_text(file.display().to_string(), cx));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(workspace.read_with(cx, |w, _| w.remote_folder_pending()));
    let app = root.join("app");
    input.update(cx, |i, cx| i.set_text(app.display().to_string(), cx));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    workspace.read_with(cx, |w, _| {
        assert_eq!(w.host.id(), HostId::Ssh("me@other-box".into()));
        assert_eq!(w.root.as_deref(), Some(app.as_path()));
        assert!(!w.has_dialog());
    });
    let tree = workspace.read_with(cx, |w, _| w.tree()).expect("tree");
    assert_eq!(
        tree.read_with(cx, |t, _| t.rows())
            .into_iter()
            .map(|(name, _)| name)
            .collect::<Vec<_>>(),
        vec!["src"]
    );

    // Remembered as a recent remote folder, offered in the picker next time.
    let recent = cx.update(|_, cx| Workspace::recent_remote(cx));
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].path, app);
}

#[gpui::test]
fn a_remote_folder_comes_back_with_the_session(cx: &mut TestAppContext) {
    let (_dir, root) = project();
    let user = tempfile::tempdir().expect("user dir");
    let asked = Arc::new(Mutex::new(Vec::new()));
    let connector = fake_connector(root.clone(), asked.clone());
    let (first, cx) = window_with(connector, user.path(), cx);
    let app = root.join("app");
    let target = RemoteTarget::Ssh {
        host: "devbox".into(),
    };
    first.update_in(cx, |w, window, cx| {
        let connected = Connected {
            host: Arc::new(loopback(HostId::Ssh("devbox".into()))),
            folder: None,
            forward_ports: Vec::new(),
        };
        w.adopt_remote(target.clone(), connected, app.clone(), window, cx);
        w.open_file_at(&app.join("src/main.rs"), Some(1), Some(4), window, cx);
        w.save_session(cx);
    });
    let saved = ferrumeditor_core::session::load(&user.path().join("editor/session.json"));
    assert_eq!(saved.folder, None, "a remote path is not a local folder");
    assert_eq!(saved.remote.as_ref().map(|r| &r.path), Some(&app));

    // A new window restores it: connects again (through the connector),
    // then opens the folder and its tab there.
    let (second, cx) = cx.add_window_view(Workspace::new);
    let restored = second.update_in(cx, |w, window, cx| w.restore_session(window, cx));
    assert!(restored);
    assert!(wait_for(cx, |cx| second.read_with(cx, |w, _| w.root.is_some())));
    assert_eq!(*asked.lock().expect("lock"), vec![target]);
    second.read_with(cx, |w, _| {
        assert_eq!(w.host.id(), HostId::Ssh("devbox".into()));
        assert_eq!(w.root.as_deref(), Some(app.as_path()));
    });
    let editor = second
        .read_with(cx, |w, _| w.active_editor())
        .expect("restored tab");
    editor.read_with(cx, |e, _| {
        assert_eq!(e.state.text(), "fn main() {}\n");
        assert_eq!(e.host.id(), HostId::Ssh("devbox".into()));
    });
}

#[gpui::test]
fn ssh_prompts_open_a_dialog(cx: &mut TestAppContext) {
    crate::tests::init(cx);
    cx.update(|cx| {
        crate::workspace::init_askpass(cx);
        crate::windows::open_window(Vec::new(), cx);
    });
    cx.run_until_parked();
    let (handle, workspace) = cx.update(|cx| crate::windows::all(cx)[0].clone());
    let cx = &mut VisualTestContext::from_window(handle, cx);
    let handler = cx
        .update(|_, cx| crate::workspace::askpass_handler(cx))
        .expect("askpass is set up");

    // A password: a masked field; its answer goes back to ssh.
    let ask = handler.clone();
    let password = std::thread::spawn(move || ask(&Prompt::new("me@devbox's password: ")));
    assert!(wait_for(cx, |cx| workspace
        .read_with(cx, |w, _| w.askpass_prompt())
        .is_some()));
    assert_eq!(
        workspace.read_with(cx, |w, _| w.askpass_prompt()),
        Some(("me@devbox's password: ".to_string(), true))
    );
    cx.simulate_input("hunter2");
    cx.simulate_keystrokes("enter");
    assert_eq!(
        password.join().expect("thread"),
        Some("hunter2".to_string())
    );
    assert!(workspace.read_with(cx, |w, _| w.askpass_prompt()).is_none());

    // An unknown host key: Connect answers yes, Cancel (or Escape) no.
    let ask = handler.clone();
    let key = std::thread::spawn(move || {
        ask(&Prompt::new(
            "Are you sure you want to continue connecting (yes/no/[fingerprint])?",
        ))
    });
    assert!(wait_for(cx, |cx| workspace
        .read_with(cx, |w, _| w.askpass_prompt())
        .is_some_and(|(_, secret)| !secret)));
    workspace.update_in(cx, |w, window, cx| w.answer_askpass(true, window, cx));
    assert_eq!(key.join().expect("thread"), Some("yes".to_string()));

    let ask = handler;
    let refused = std::thread::spawn(move || ask(&Prompt::new("Enter passphrase for key: ")));
    assert!(wait_for(cx, |cx| workspace
        .read_with(cx, |w, _| w.askpass_prompt())
        .is_some()));
    workspace.update_in(cx, |w, window, cx| w.answer_askpass(false, window, cx));
    assert_eq!(refused.join().expect("thread"), None);
}
