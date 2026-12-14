//! End to end with a scripted language server (a small Python program):
//! Peek Definition / References (the popup, ↑↓, Enter, Escape), go to
//! implementation and type definition, and the call hierarchy panel
//! (callers loaded as nodes open, Enter goes to the call site).

use std::path::{Path, PathBuf};
use std::time::Duration;

use ferrumeditor_core::buffer::Point;
use ferrumeditor_core::config::LspServerConfig;
use ferrumeditor_core::lsp::hierarchy::HierarchyKind;
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};

use crate::editor::EditorView;
use crate::lsp_store::{GlobalLsp, LspStore};
use crate::settings::Settings;
use crate::tests::{init, primary};
use crate::workspace::Workspace;

const NAV_SERVER: &str = r#"#!/usr/bin/env python3
import json, re, sys, urllib.parse

inp, out = sys.stdin.buffer, sys.stdout.buffer
docs = {}

def send(msg):
    body = json.dumps(msg).encode()
    out.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    out.flush()

def rng(line, start, end):
    return {"start": {"line": line, "character": start}, "end": {"line": line, "character": end}}

def word_at(uri, pos):
    line = docs[uri].split("\n")[pos["line"]]
    for m in re.finditer(r"\w+", line):
        if m.start() <= pos["character"] <= m.end():
            return m.group(0)
    return None

def functions(uri):
    """name -> (line, [(callee, line, start, end)])"""
    fns, cur = {}, None
    for n, line in enumerate(docs[uri].split("\n")):
        m = re.match(r"fn (\w+)", line)
        if m:
            cur = m.group(1)
            fns[cur] = (n, [])
        elif cur is not None:
            for c in re.finditer(r"(\w+)\(\)", line):
                fns[cur][1].append((c.group(1), n, c.start(), c.start() + len(c.group(1))))
        if cur is not None and (line.startswith("}") or line.endswith("{}")):
            cur = None
    return fns

def item(uri, name):
    line = functions(uri)[name][0]
    return {"name": name, "kind": 12, "uri": uri, "detail": "fn %s()" % name,
            "range": rng(line, 0, 10), "selectionRange": rng(line, 3, 3 + len(name)), "data": name}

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
    method, params, mid = msg.get("method"), msg.get("params") or {}, msg.get("id")
    doc = params.get("textDocument", {}).get("uri")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {"capabilities": {
            "textDocumentSync": 1, "definitionProvider": True, "referencesProvider": True,
            "implementationProvider": True, "typeDefinitionProvider": True,
            "callHierarchyProvider": True}}})
    elif method == "textDocument/didOpen":
        docs[doc] = params["textDocument"]["text"]
    elif method == "textDocument/didChange":
        docs[doc] = params["contentChanges"][-1]["text"]
    elif method == "textDocument/definition":
        name = word_at(doc, params["position"])
        line = functions(doc)[name][0]
        send({"jsonrpc": "2.0", "id": mid, "result": {"uri": doc, "range": rng(line, 3, 3 + len(name))}})
    elif method == "textDocument/references":
        name = word_at(doc, params["position"])
        found = []
        for n, text in enumerate(docs[doc].split("\n")):
            for m in re.finditer(r"\b%s\b" % name, text):
                found.append({"uri": doc, "range": rng(n, m.start(), m.end())})
        send({"jsonrpc": "2.0", "id": mid, "result": found})
    elif method == "textDocument/implementation":
        send({"jsonrpc": "2.0", "id": mid, "result": [{"targetUri": doc,
            "targetRange": rng(4, 0, 12), "targetSelectionRange": rng(4, 3, 8)}]})
    elif method == "textDocument/typeDefinition":
        send({"jsonrpc": "2.0", "id": mid, "result": {"uri": doc, "range": rng(1, 3, 7)}})
    elif method == "textDocument/prepareCallHierarchy":
        name = word_at(doc, params["position"])
        send({"jsonrpc": "2.0", "id": mid,
              "result": [item(doc, name)] if name in functions(doc) else None})
    elif method == "callHierarchy/incomingCalls":
        uri, name = params["item"]["uri"], params["item"]["data"]
        calls = []
        for caller, (_, body) in functions(uri).items():
            sites = [rng(l, s, e) for (callee, l, s, e) in body if callee == name]
            if sites:
                calls.append({"from": item(uri, caller), "fromRanges": sites})
        send({"jsonrpc": "2.0", "id": mid, "result": calls})
    elif method == "callHierarchy/outgoingCalls":
        uri, name = params["item"]["uri"], params["item"]["data"]
        body = functions(uri)[name][1]
        send({"jsonrpc": "2.0", "id": mid, "result": [
            {"to": item(uri, callee), "fromRanges": [rng(l, s, e)]} for (callee, l, s, e) in body]})
    elif method == "shutdown":
        send({"jsonrpc": "2.0", "id": mid, "result": None})
    elif method == "exit":
        sys.exit(0)
    elif mid is not None and method is not None:
        send({"jsonrpc": "2.0", "id": mid, "result": None})
"#;

const SOURCE: &str =
    "fn helper() {}\nfn main() {\n    helper();\n}\nfn other() {\n    helper();\n    main();\n}\n";

fn has_python() -> bool {
    std::process::Command::new("python3")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn write_server(dir: &Path) -> PathBuf {
    let path = dir.join("nav-lsp.py");
    std::fs::write(&path, NAV_SERVER).expect("write server");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    path
}

/// Runs the app until `done` or a few seconds pass (the server answers
/// from real threads).
fn wait_until(
    cx: &mut VisualTestContext,
    what: &str,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) {
    for _ in 0..400 {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        cx.executor().advance_clock(Duration::from_millis(50));
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {what}");
}

fn cursor(editor: &Entity<EditorView>, cx: &mut VisualTestContext) -> Point {
    editor.read_with(cx, |e, _| e.cursor_point())
}

fn put_caret(editor: &Entity<EditorView>, row: usize, col: usize, cx: &mut VisualTestContext) {
    editor.update_in(cx, |e, window, cx| {
        e.state.go_to_point(row, col);
        e.focus(window, cx);
    });
}

#[gpui::test]
fn peek_implementation_and_call_hierarchy(cx: &mut TestAppContext) {
    if !has_python() {
        eprintln!("skipping: python3 is not installed");
        return;
    }
    cx.executor().allow_parking();
    init(cx);
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("canonical");
    let server = write_server(&root);
    let file = root.join("main.rs");
    std::fs::write(&file, SOURCE).expect("write");
    cx.update(|cx| {
        let settings = cx.global_mut::<Settings>();
        settings.config.lsp.servers.insert(
            "rust".into(),
            LspServerConfig {
                command: Some(server.to_string_lossy().to_string()),
                ..Default::default()
            },
        );
        let path = std::env::var("PATH").unwrap_or_default();
        let store = cx.new(|_| LspStore::with_path(path));
        cx.set_global(GlobalLsp(store));
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    workspace.update_in(cx, |w, window, cx| {
        w.set_root(root.clone(), window, cx);
        w.open_file(&file, window, cx);
    });
    let editor = workspace
        .read_with(cx, |w, _| w.active_editor())
        .expect("an editor");
    wait_until(cx, "the server", |cx| {
        editor.read_with(cx, |e, _| e.server_ready())
    });

    // Alt+F12 peeks the definition under the line; Escape closes it and
    // the caret stays.
    put_caret(&editor, 2, 6, cx);
    cx.simulate_keystrokes("alt-f12");
    wait_until(cx, "peek definition", |cx| {
        editor.read_with(cx, |e, _| e.peek_state().is_some())
    });
    assert_eq!(
        editor.read_with(cx, |e, _| e.peek_state()),
        Some(("1 definition of `helper`".to_string(), 0, 1))
    );
    cx.simulate_keystrokes("escape");
    assert!(editor.read_with(cx, |e, _| e.peek_state().is_none()));
    assert_eq!(cursor(&editor, cx), Point::new(2, 6));

    // Shift+F12 peeks the references; ↓ picks the second, Enter opens it.
    cx.simulate_keystrokes("shift-f12");
    wait_until(cx, "peek references", |cx| {
        editor.read_with(cx, |e, _| e.peek_state().is_some())
    });
    assert_eq!(
        editor.read_with(cx, |e, _| e.peek_state()),
        Some(("3 references of `helper`".to_string(), 0, 3))
    );
    cx.simulate_keystrokes("down down");
    assert_eq!(
        editor.read_with(cx, |e, _| e.peek_state().map(|p| p.1)),
        Some(2)
    );
    cx.simulate_keystrokes("enter");
    wait_until(cx, "peek opens the place", |cx| {
        cursor(&editor, cx) == Point::new(5, 4)
    });
    assert!(editor.read_with(cx, |e, _| e.peek_state().is_none()));
    // The jump is in the history.
    workspace.update_in(cx, |w, window, cx| {
        w.run_command("navigation:back", window, cx)
    });
    assert_eq!(cursor(&editor, cx), Point::new(2, 6));

    // ⌘F12 goes to the implementation (a LocationLink); type definition
    // from the palette.
    put_caret(&editor, 0, 4, cx);
    cx.simulate_keystrokes(&primary("cmd-f12"));
    wait_until(cx, "implementation", |cx| {
        cursor(&editor, cx) == Point::new(4, 3)
    });
    workspace.update_in(cx, |w, window, cx| {
        w.run_command("editor:go-to-type-definition", window, cx)
    });
    wait_until(cx, "type definition", |cx| {
        cursor(&editor, cx) == Point::new(1, 3)
    });

    // Alt+Shift+H: the callers of `helper`, loaded at once; → loads the
    // callers of `main`; Enter goes to where `main` calls `helper`.
    put_caret(&editor, 0, 4, cx);
    cx.simulate_keystrokes("alt-shift-h");
    let rows = |cx: &mut VisualTestContext| {
        workspace.read_with(cx, |w, cx| w.hierarchy_rows(cx).map(|(_, rows)| rows))
    };
    wait_until(cx, "call hierarchy", |cx| {
        rows(cx).is_some_and(|r| r.len() == 3)
    });
    assert_eq!(
        workspace.read_with(cx, |w, cx| w.hierarchy_rows(cx).map(|(kind, _)| kind)),
        Some(HierarchyKind::IncomingCalls)
    );
    assert_eq!(rows(cx).expect("rows"), ["helper", "  main", "  other"]);
    cx.simulate_keystrokes("down right");
    wait_until(cx, "callers of main", |cx| {
        rows(cx).is_some_and(|r| r.len() == 4)
    });
    assert_eq!(
        rows(cx).expect("rows"),
        ["helper", "  main", "    other", "  other"]
    );
    cx.simulate_keystrokes("enter");
    wait_until(cx, "the call site", |cx| {
        cursor(&editor, cx) == Point::new(2, 4)
    });
}
