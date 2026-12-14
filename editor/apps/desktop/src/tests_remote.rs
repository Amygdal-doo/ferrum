//! A project opened through a `RemoteHost`: ferrum-remote-server runs on
//! a thread of this process (the in-process loopback transport) and every
//! file the workspace reads, writes, lists, searches and watches goes over
//! the protocol to it. The files live in a temp folder; nothing leaves
//! this machine.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ferrumeditor_core::host::{Host, HostId};
use ferrumeditor_remote::{Loopback, RemoteHost};
use gpui::{Entity, TestAppContext, VisualTestContext};

use crate::tests::workspace_window;
use crate::workspace::Workspace;

fn loopback_host() -> Arc<dyn Host> {
    let host = RemoteHost::connect(
        HostId::Ssh("loopback".into()),
        Loopback::in_process(|reader, writer| {
            ferrum_remote_server::serve(reader, writer).ok();
        }),
    )
    .expect("connect to the in-process server");
    Arc::new(host)
}

/// A canonical temp project: `src/main.rs` and `README.md`.
fn project() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("canonical");
    std::fs::create_dir_all(root.join("src")).expect("mkdir");
    std::fs::write(root.join("src/main.rs"), "fn main() {\n    // needle\n}\n").expect("write");
    std::fs::write(root.join("README.md"), "# Remote\n").expect("write");
    (dir, root)
}

fn rows(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<String> {
    let tree = workspace.read_with(cx, |w, _| w.tree()).expect("tree");
    tree.read_with(cx, |t, _| t.rows())
        .into_iter()
        .map(|(name, _)| name)
        .collect()
}

/// Lets the watcher's timer run until `done` holds (events come from the
/// server's own threads, in real time).
fn wait_for(
    cx: &mut VisualTestContext,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) -> bool {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        cx.executor().advance_clock(Duration::from_millis(300));
        cx.run_until_parked();
        if done(cx) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

fn open_remote<'a>(
    root: &Path,
    cx: &'a mut TestAppContext,
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    let (workspace, cx) = workspace_window(cx);
    let host = loopback_host();
    workspace.update_in(cx, |w, window, cx| {
        w.set_host(host, window, cx);
        w.set_root(root.to_path_buf(), window, cx);
    });
    cx.run_until_parked();
    (workspace, cx)
}

#[gpui::test]
fn a_remote_project_lists_opens_saves_and_searches(cx: &mut TestAppContext) {
    let (_dir, root) = project();
    let (workspace, cx) = open_remote(&root, cx);

    // The tree lists the remote folder.
    assert_eq!(rows(&workspace, cx), vec!["src", "README.md"]);

    // Opened, edited and saved through the remote file system.
    let file = root.join("src/main.rs");
    let editor = workspace
        .update_in(cx, |w, window, cx| w.open_file(&file, window, cx))
        .expect("editor");
    editor.read_with(cx, |e, _| {
        assert_eq!(e.host.id(), HostId::Ssh("loopback".into()));
        assert_eq!(e.state.text(), "fn main() {\n    // needle\n}\n");
        assert!(e.disk_stamp.is_some());
    });
    editor.update(cx, |e, cx| e.restore_unsaved("fn main() {}\n", cx));
    workspace.update_in(cx, |w, window, cx| {
        w.save_editor(editor.clone(), false, None, window, cx)
    });
    cx.run_until_parked();
    assert_eq!(
        std::fs::read_to_string(&file).expect("saved"),
        "fn main() {}\n"
    );
    editor.read_with(cx, |e, _| {
        assert!(!e.is_dirty());
        assert_eq!(
            e.disk_stamp,
            ferrumeditor_core::files::disk_stamp(&file),
            "the stamp comes from the remote side's metadata"
        );
    });

    // Find in files searches the remote files.
    let hits = workspace
        .read_with(cx, |w, _| w.text_search("Remote"))
        .expect("search");
    assert_eq!(
        hits,
        vec![("README.md".to_string(), "# Remote".to_string())]
    );

    // Features of this machine only say so.
    workspace.update_in(cx, |w, window, cx| w.open_folder_dialog(window, cx));
    let notice = workspace.read_with(cx, |w, _| w.notice_message());
    assert!(
        notice
            .as_deref()
            .is_some_and(|n| n.contains("local projects only") && n.contains("ssh:loopback")),
        "{notice:?}"
    );
}

#[gpui::test]
fn a_remote_watch_refreshes_the_tree(cx: &mut TestAppContext) {
    let (_dir, root) = project();
    let (workspace, cx) = open_remote(&root, cx);
    assert_eq!(rows(&workspace, cx), vec!["src", "README.md"]);

    // Watching starts on the background executor; give the server a
    // moment to have it in place before the change.
    cx.run_until_parked();
    std::thread::sleep(Duration::from_millis(300));
    std::fs::write(root.join("added.txt"), "new\n").expect("write");
    let refreshed = wait_for(cx, |cx| rows(&workspace, cx).contains(&"added.txt".into()));
    assert!(
        refreshed,
        "the tree shows the new file: {:?}",
        rows(&workspace, cx)
    );
}
