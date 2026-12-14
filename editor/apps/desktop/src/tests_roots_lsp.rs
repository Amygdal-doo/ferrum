//! Language servers across the roots of a multi-root workspace, with a
//! scripted server (a small Python program) that logs what it is sent: a
//! server that follows workspace folder changes gets the new root by
//! `workspace/didChangeWorkspaceFolders`; one that doesn't is started again
//! for it. Removing a root takes it from its servers, a server left
//! without roots stops, and roots are counted across windows.

use std::path::{Path, PathBuf};

use ferrumeditor_core::config::LspServerConfig;
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};

use crate::lsp_store::{GlobalLsp, LspStore};
use crate::settings::Settings;
use crate::tests::init;
use crate::tests_lsp::{has_python, wait_until};
use crate::workspace::{Root, Workspace};

/// Logs `method <json params>` per message to argv[1]; argv[2] = "yes"
/// says it follows workspace folder changes.
const FOLDER_SERVER: &str = r#"#!/usr/bin/env python3
import json, sys

inp, out = sys.stdin.buffer, sys.stdout.buffer
log = open(sys.argv[1], "a")
folders = sys.argv[2] == "yes"

def send(msg):
    body = json.dumps(msg).encode()
    out.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    out.flush()

while True:
    length = None
    while True:
        line = inp.readline()
        if not line:
            sys.exit(0)
        line = line.strip()
        if not line:
            break
        if line.lower().startswith(b"content-length:"):
            length = int(line.split(b":")[1])
    msg = json.loads(inp.read(length))
    method, mid = msg.get("method"), msg.get("id")
    log.write("%s %s\n" % (method, json.dumps(msg.get("params"))))
    log.flush()
    if method == "initialize":
        caps = {"textDocumentSync": 1}
        if folders:
            caps["workspace"] = {"workspaceFolders": {"supported": True, "changeNotifications": True}}
        send({"jsonrpc": "2.0", "id": mid, "result": {"capabilities": caps}})
    elif method == "shutdown":
        send({"jsonrpc": "2.0", "id": mid, "result": None})
    elif method == "exit":
        sys.exit(0)
"#;

struct Setup {
    _dir: tempfile::TempDir,
    log: PathBuf,
    a: PathBuf,
    b: PathBuf,
    c: PathBuf,
}

/// Three Rust projects and the server, configured for Rust.
fn setup(cx: &mut TestAppContext, follows: bool) -> Setup {
    cx.executor().allow_parking();
    init(cx);
    let dir = tempfile::tempdir().expect("tempdir");
    let base = dir.path().canonicalize().expect("canonical");
    let [a, b, c] = ["a", "b", "c"].map(|name| {
        let root = base.join(name);
        std::fs::create_dir_all(&root).expect("mkdir");
        std::fs::write(root.join("main.rs"), "fn main() {}\n").expect("write");
        root
    });
    let server = base.join("folder-lsp.py");
    std::fs::write(&server, FOLDER_SERVER).expect("write");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    let log = base.join("lsp.log");
    let mode = if follows { "yes" } else { "no" };
    cx.update(|cx| {
        cx.global_mut::<Settings>().config.lsp.servers.insert(
            "rust".into(),
            LspServerConfig {
                command: Some(server.to_string_lossy().to_string()),
                args: Some(vec![log.to_string_lossy().to_string(), mode.into()]),
                ..Default::default()
            },
        );
        let path = std::env::var("PATH").unwrap_or_default();
        let store = cx.new(|_| LspStore::with_path(path));
        cx.set_global(GlobalLsp(store));
    });
    Setup {
        _dir: dir,
        log,
        a,
        b,
        c,
    }
}

/// The logged messages named `method`, with their params.
fn logged(log: &Path, method: &str) -> Vec<String> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.strip_prefix(&format!("{method} ")).map(str::to_string))
        .collect()
}

fn servers(cx: &mut VisualTestContext) -> Vec<(Vec<PathBuf>, bool)> {
    cx.update(|_, cx| {
        let store = LspStore::global(cx).expect("store");
        store.read(cx).server_roots()
    })
}

fn open(workspace: &Entity<Workspace>, path: &Path, cx: &mut VisualTestContext) {
    workspace.update_in(cx, |w, window, cx| {
        w.open_file(path, window, cx);
    });
}

/// A window on roots `a` and `b` with `a/main.rs` open and its server ready.
fn window_with_server<'a>(
    s: &Setup,
    cx: &'a mut TestAppContext,
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    workspace.update_in(cx, |w, window, cx| {
        w.set_roots(vec![Root::new(&s.a), Root::new(&s.b)], window, cx)
    });
    open(&workspace, &s.a.join("main.rs"), cx);
    wait_until(cx, "server ready", |cx| {
        servers(cx).first().is_some_and(|(_, ready)| *ready)
    });
    (workspace, cx)
}

#[gpui::test]
fn a_server_that_follows_folders_gets_new_roots(cx: &mut TestAppContext) {
    if !has_python() {
        eprintln!("skipping: python3 is not installed");
        return;
    }
    let s = setup(cx, true);
    let (workspace, cx) = window_with_server(&s, cx);
    assert_eq!(servers(cx), vec![(vec![s.a.clone()], true)]);
    // A file of the second root: the same server, told of the folder.
    open(&workspace, &s.b.join("main.rs"), cx);
    wait_until(cx, "folder added", |_| {
        !logged(&s.log, "workspace/didChangeWorkspaceFolders").is_empty()
    });
    assert_eq!(logged(&s.log, "initialize").len(), 1);
    assert_eq!(servers(cx), vec![(vec![s.a.clone(), s.b.clone()], true)]);
    let change = &logged(&s.log, "workspace/didChangeWorkspaceFolders")[0];
    assert!(change.contains("/b\""), "{change}");
    // A folder added to the window is sent at once.
    workspace.update_in(cx, |w, window, cx| w.add_root(s.c.clone(), window, cx));
    wait_until(cx, "second change", |_| {
        logged(&s.log, "workspace/didChangeWorkspaceFolders").len() == 2
    });
    assert_eq!(
        servers(cx)[0].0,
        vec![s.a.clone(), s.b.clone(), s.c.clone()]
    );
    // A removed one is taken back; the server keeps running.
    workspace.update_in(cx, |w, window, cx| w.remove_root(&s.b, window, cx));
    wait_until(cx, "removal", |_| {
        logged(&s.log, "workspace/didChangeWorkspaceFolders").len() == 3
    });
    let removal = &logged(&s.log, "workspace/didChangeWorkspaceFolders")[2];
    assert!(removal.contains("\"removed\": [{\"uri\""), "{removal}");
    assert_eq!(servers(cx), vec![(vec![s.a.clone(), s.c.clone()], true)]);
    assert_eq!(logged(&s.log, "initialize").len(), 1);
}

#[gpui::test]
fn a_server_without_folder_support_starts_again_per_root(cx: &mut TestAppContext) {
    if !has_python() {
        eprintln!("skipping: python3 is not installed");
        return;
    }
    let s = setup(cx, false);
    let (workspace, cx) = window_with_server(&s, cx);
    open(&workspace, &s.b.join("main.rs"), cx);
    wait_until(cx, "second server", |_| {
        logged(&s.log, "initialize").len() == 2
    });
    assert!(logged(&s.log, "workspace/didChangeWorkspaceFolders").is_empty());
    let roots: Vec<Vec<PathBuf>> = servers(cx).into_iter().map(|(r, _)| r).collect();
    assert_eq!(roots, vec![vec![s.a.clone()], vec![s.b.clone()]]);
    // Each one says its own folder.
    let second = &logged(&s.log, "initialize")[1];
    assert!(second.contains("/b\""), "{second}");
    // Removing `b` stops its server…
    workspace.update_in(cx, |w, window, cx| w.remove_root(&s.b, window, cx));
    let roots: Vec<Vec<PathBuf>> = servers(cx).into_iter().map(|(r, _)| r).collect();
    assert_eq!(roots, vec![vec![s.a.clone()]]);
}

#[gpui::test]
fn roots_are_counted_across_windows(cx: &mut TestAppContext) {
    if !has_python() {
        eprintln!("skipping: python3 is not installed");
        return;
    }
    let s = setup(cx, false);
    let (workspace, cx) = window_with_server(&s, cx);
    open(&workspace, &s.b.join("main.rs"), cx);
    wait_until(cx, "second server", |cx| servers(cx).len() == 2);
    // Another window also has `b`: removing it here keeps its server.
    let other = cx.update(|_, cx| cx.new(|_| ()).entity_id());
    cx.update(|_, cx| {
        let store = LspStore::global(cx).expect("store");
        store.update(cx, |store, cx| {
            store.set_window_projects(other, vec![s.b.clone()], cx)
        });
    });
    workspace.update_in(cx, |w, window, cx| w.remove_root(&s.b, window, cx));
    assert_eq!(servers(cx).len(), 2);
    let projects = cx.update(|_, cx| LspStore::global(cx).expect("store").read(cx).projects());
    assert_eq!(projects, vec![s.a.clone(), s.b.clone()]);
    // When that window lets go, the server goes.
    cx.update(|_, cx| {
        let store = LspStore::global(cx).expect("store");
        store.update(cx, |store, cx| {
            store.set_window_projects(other, Vec::new(), cx)
        });
    });
    let roots: Vec<Vec<PathBuf>> = servers(cx).into_iter().map(|(r, _)| r).collect();
    assert_eq!(roots, vec![vec![s.a.clone()]]);
}
