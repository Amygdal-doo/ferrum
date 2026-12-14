//! Symbols end to end: Go to Symbol in File (⌘R) with preview, Escape and
//! back, breadcrumbs and the Outline, Go to Symbol in Workspace (⌘T) —
//! against a scripted language server (hierarchical and flat
//! `documentSymbol` answers, `workspace/symbol`) and, without one, from the
//! tree-sitter outline; sticky scroll pinning scope headers and jumping to
//! them.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ferrumeditor_core::buffer::Point;
use ferrumeditor_core::config::LspServerConfig;
use gpui::{AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext};

use crate::editor::EditorView;
use crate::lsp_store::{GlobalLsp, LspStore};
use crate::picker::PickerKind;
use crate::settings::Settings;
use crate::tests::{init, primary};
use crate::workspace::Workspace;

const SYMBOL_SERVER: &str = r#"#!/usr/bin/env python3
import json, os, re, sys, urllib.parse

inp, out = sys.stdin.buffer, sys.stdout.buffer
docs = {}
root = "/"
KINDS = {"fn": 12, "struct": 23, "impl": 19, "mod": 2}

def path_of(uri):
    return urllib.parse.unquote(urllib.parse.urlparse(uri).path)

def rng(l0, c0, l1, c1):
    return {"start": {"line": l0, "character": c0}, "end": {"line": l1, "character": c1}}

def send(msg):
    body = json.dumps(msg).encode()
    out.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    out.flush()

def symbols(text):
    """Items at any indent; an item without a closing `}` on its line ends
    at the first `}` line with its indent."""
    lines = text.split("\n")
    top, stack = [], []
    for n, line in enumerate(lines):
        m = re.match(r"^( *)(fn|struct|impl|mod) (\w+)", line)
        if not m:
            continue
        indent, word, name = len(m.group(1)), m.group(2), m.group(3)
        end = n
        if not line.rstrip().endswith("}"):
            for k in range(n + 1, len(lines)):
                if lines[k] == " " * indent + "}":
                    end = k
                    break
        kind = 6 if word == "fn" and indent > 0 else KINDS[word]
        sym = {"name": ("impl " + name) if word == "impl" else name, "kind": kind,
               "range": rng(n, indent, end, len(lines[end])),
               "selectionRange": rng(n, m.start(3), n, m.end(3)), "children": []}
        while stack and stack[-1][0] >= indent:
            stack.pop()
        (stack[-1][1]["children"] if stack else top).append(sym)
        stack.append((indent, sym))
    return top

def flatten(syms, uri, container=None):
    out = []
    for s in syms:
        item = {"name": s["name"], "kind": s["kind"], "location": {"uri": uri, "range": s["range"]}}
        if container:
            item["containerName"] = container
        out.append(item)
        out.extend(flatten(s["children"], uri, s["name"]))
    return out

def project_files():
    uris = {path_of(u): u for u in docs}
    for name in sorted(os.listdir(root)):
        path = os.path.join(root, name)
        if name.endswith(".rs") and path not in uris:
            uris[path] = "file://" + urllib.parse.quote(path)
    return uris

def text_of(uri):
    if uri in docs:
        return docs[uri]
    with open(path_of(uri)) as f:
        return f.read()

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
    if method == "initialize":
        root = path_of(params["rootUri"])
        send({"jsonrpc": "2.0", "id": mid, "result": {"capabilities": {
            "textDocumentSync": 1, "documentSymbolProvider": True,
            "workspaceSymbolProvider": True}}})
    elif method == "textDocument/didOpen":
        docs[params["textDocument"]["uri"]] = params["textDocument"]["text"]
    elif method == "textDocument/didChange":
        docs[params["textDocument"]["uri"]] = params["contentChanges"][-1]["text"]
    elif method == "textDocument/documentSymbol":
        uri = params["textDocument"]["uri"]
        tree = symbols(text_of(uri))
        result = flatten(tree, uri) if uri.endswith("flat.rs") else tree
        send({"jsonrpc": "2.0", "id": mid, "result": result})
    elif method == "workspace/symbol":
        query = params["query"].lower()
        found = []
        for path, uri in project_files().items():
            for item in flatten(symbols(text_of(uri)), uri):
                if query in item["name"].lower():
                    found.append(item)
        send({"jsonrpc": "2.0", "id": mid, "result": found})
    elif method == "shutdown":
        send({"jsonrpc": "2.0", "id": mid, "result": None})
    elif method == "exit":
        sys.exit(0)
    elif mid is not None and method is not None:
        send({"jsonrpc": "2.0", "id": mid, "result": None})
"#;

const MAIN: &str = "struct Point {
    x: i32,
}

impl Point {
    fn new() -> Self {
        Point { x: 0 }
    }

    fn len(&self) -> i32 {
        self.x
    }
}

fn main() {
    let p = Point::new();
}
";

fn has_python() -> bool {
    std::process::Command::new("python3")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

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

fn active(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Entity<EditorView> {
    workspace
        .read_with(cx, |w, _| w.active_editor())
        .expect("an editor")
}

fn cursor(editor: &Entity<EditorView>, cx: &mut VisualTestContext) -> Point {
    editor.read_with(cx, |e, _| e.cursor_point())
}

/// (kind, labels, selected label) of the open picker.
fn picker_state(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> Option<(PickerKind, Vec<String>, Option<String>)> {
    let picker = workspace.read_with(cx, |w, _| w.picker())?;
    Some(picker.read_with(cx, |p, _| (p.kind(), p.labels(), p.selected_label())))
}

fn names_and_depths(
    editor: &Entity<EditorView>,
    cx: &mut VisualTestContext,
) -> Vec<(String, usize)> {
    editor.read_with(cx, |e, _| {
        e.symbols()
            .iter()
            .map(|s| (s.name.clone(), s.depth))
            .collect()
    })
}

fn chain(editor: &Entity<EditorView>, cx: &mut VisualTestContext) -> Vec<String> {
    editor.read_with(cx, |e, _| {
        let symbols = e.symbols();
        e.symbol_chain()
            .into_iter()
            .map(|i| symbols[i].name.clone())
            .collect()
    })
}

fn open_project<'a>(
    root: &Path,
    file: &Path,
    server: Option<PathBuf>,
    cx: &'a mut TestAppContext,
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    if let Some(server) = server {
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
    }
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let (root, file) = (root.to_path_buf(), file.to_path_buf());
    workspace.update_in(cx, |w, window, cx| {
        w.set_root(root, window, cx);
        w.open_file(&file, window, cx);
    });
    cx.run_until_parked();
    (workspace, cx)
}

fn write_server(dir: &Path) -> PathBuf {
    let path = dir.join("symbol-lsp.py");
    std::fs::write(&path, SYMBOL_SERVER).expect("write server");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    path
}

#[gpui::test]
fn symbols_from_the_language_server(cx: &mut TestAppContext) {
    if !has_python() {
        eprintln!("skipping: python3 is not installed");
        return;
    }
    cx.executor().allow_parking();
    init(cx);
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("canonical");
    let main = root.join("main.rs");
    std::fs::write(&main, MAIN).expect("write");
    std::fs::write(root.join("other.rs"), "fn helper_one() {}\n").expect("write");
    std::fs::write(root.join("flat.rs"), MAIN).expect("write");
    let server = write_server(&root);
    let (workspace, cx) = open_project(&root, &main, Some(server), cx);
    let editor = active(&workspace, cx);

    // Hierarchical documentSymbol, flattened in order with depths.
    wait_until(cx, "document symbols", |cx| {
        editor.read_with(cx, |e, _| e.symbols_from_server())
    });
    let expected: Vec<(String, usize)> = [
        ("Point", 0),
        ("impl Point", 0),
        ("new", 1),
        ("len", 1),
        ("main", 0),
    ]
    .iter()
    .map(|(n, d)| (n.to_string(), *d))
    .collect();
    assert_eq!(names_and_depths(&editor, cx), expected);

    // The breadcrumbs follow the caret.
    editor.update_in(cx, |e, window, cx| {
        e.state.go_to_point(10, 8);
        e.focus(window, cx);
    });
    assert_eq!(chain(&editor, cx), ["impl Point", "len"]);

    // ⌘R: every symbol in file order, starting on the caret's.
    cx.simulate_keystrokes(&primary("cmd-r"));
    let (kind, labels, selected) = picker_state(&workspace, cx).expect("picker");
    assert_eq!(kind, PickerKind::DocumentSymbols);
    assert_eq!(labels, ["Point", "impl Point", "new", "len", "main"]);
    assert_eq!(selected.as_deref(), Some("len"));
    // Moving the selection shows the symbol; Escape puts the caret back.
    cx.simulate_keystrokes("up");
    assert_eq!(cursor(&editor, cx), Point::new(5, 7));
    cx.simulate_keystrokes("escape");
    assert!(picker_state(&workspace, cx).is_none());
    assert_eq!(cursor(&editor, cx), Point::new(10, 8));

    // Typing filters; Enter goes there; back returns.
    cx.simulate_keystrokes(&primary("cmd-r"));
    cx.simulate_input("mai");
    let (_, labels, _) = picker_state(&workspace, cx).expect("picker");
    assert_eq!(labels, ["main"]);
    cx.simulate_keystrokes("enter");
    assert!(picker_state(&workspace, cx).is_none());
    assert_eq!(cursor(&editor, cx), Point::new(14, 3));
    cx.simulate_keystrokes("ctrl--");
    cx.run_until_parked();
    assert_eq!(cursor(&editor, cx), Point::new(10, 8));

    // A click on a breadcrumb symbol lists its level, starting on it.
    cx.run_until_parked();
    let crumb = cx
        .debug_bounds("crumb-symbol-3")
        .expect("the `len` breadcrumb");
    cx.simulate_click(crumb.center(), Modifiers::none());
    let (kind, labels, selected) = picker_state(&workspace, cx).expect("picker");
    assert_eq!(kind, PickerKind::DocumentSymbols);
    assert_eq!(labels, ["new", "len"]);
    assert_eq!(selected.as_deref(), Some("len"));
    cx.simulate_keystrokes("escape");

    // The Outline lists the symbols; a click goes to one.
    let row = cx
        .debug_bounds("outline-row-4")
        .expect("the outline's `main`");
    cx.simulate_click(row.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(cursor(&editor, cx), Point::new(14, 3));
    assert_eq!(chain(&editor, cx), ["main"]);

    // Edits ask again: a new function shows up.
    editor.update_in(cx, |e, window, cx| {
        e.state.go_to_point(16, 1);
        e.focus(window, cx);
    });
    cx.simulate_input("\nfn added() {}");
    wait_until(cx, "symbols after an edit", |cx| {
        names_and_depths(&editor, cx)
            .last()
            .map(|(n, _)| n.as_str())
            == Some("added")
    });

    // ⌘T: the server searches the project; Enter opens the file there.
    cx.simulate_keystrokes(&primary("cmd-t"));
    assert_eq!(
        picker_state(&workspace, cx).map(|(k, ..)| k),
        Some(PickerKind::WorkspaceSymbols)
    );
    cx.simulate_input("helper");
    wait_until(cx, "workspace symbols", |cx| {
        picker_state(&workspace, cx).is_some_and(|(_, labels, _)| labels == ["helper_one"])
    });
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let other = active(&workspace, cx);
    assert_eq!(
        other.read_with(cx, |e, _| e.path.clone()),
        Some(root.join("other.rs"))
    );
    // At the start of the location's range (the whole item here).
    assert_eq!(cursor(&other, cx), Point::new(0, 0));

    // A flat SymbolInformation[] answer nests by its ranges.
    let flat = root.join("flat.rs");
    workspace.update_in(cx, |w, window, cx| {
        w.open_file(&flat, window, cx);
    });
    let flat_editor = active(&workspace, cx);
    wait_until(cx, "flat symbols", |cx| {
        flat_editor.read_with(cx, |e, _| e.symbols_from_server())
    });
    assert_eq!(names_and_depths(&flat_editor, cx), expected);
}

const LONG: usize = 100;

fn long_rust() -> String {
    let mut text = String::from("fn first() {}\n\nimpl Thing {\n    fn long() {\n");
    for i in 0..LONG {
        text.push_str(&format!("        let a{i} = {i};\n"));
    }
    text.push_str("    }\n}\n");
    text
}

#[gpui::test]
fn syntax_symbols_and_sticky_scroll_without_a_server(cx: &mut TestAppContext) {
    init(cx);
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("canonical");
    let file = root.join("thing.rs");
    std::fs::write(&file, long_rust()).expect("write");
    let (workspace, cx) = open_project(&root, &file, None, cx);
    let editor = active(&workspace, cx);

    // Without a server the outline comes from the syntax tree.
    let expected: Vec<(String, usize)> = vec![
        ("first".into(), 0),
        ("impl Thing".into(), 0),
        ("long".into(), 1),
    ];
    assert_eq!(names_and_depths(&editor, cx), expected);
    assert!(!editor.read_with(cx, |e, _| e.symbols_from_server()));
    cx.simulate_keystrokes(&primary("cmd-r"));
    let (_, labels, _) = picker_state(&workspace, cx).expect("picker");
    assert_eq!(labels, ["first", "impl Thing", "long"]);
    cx.simulate_keystrokes("enter");
    assert_eq!(cursor(&editor, cx), Point::new(0, 3));
    assert!(cx.debug_bounds("crumb-file").is_some());

    // Scrolled into the function: `impl` and `fn long` are pinned.
    editor.update_in(cx, |e, _, cx| e.scroll_to_row_for_test(50, cx));
    cx.run_until_parked();
    assert_eq!(editor.read_with(cx, |e, _| e.pinned_rows()), vec![2, 3]);
    // A click on the pinned `fn long` goes there.
    let target = editor
        .read_with(cx, |e, _| e.sticky_line_center(1))
        .expect("second pinned line");
    cx.simulate_click(target, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(cursor(&editor, cx), Point::new(3, 4));
    // It is drawn where it was pinned: `impl` is now the top line, so
    // nothing is pinned.
    assert!(editor.read_with(cx, |e, _| e.pinned_rows()).is_empty());

    // Turned off for this editor; turned off breadcrumbs disappear.
    editor.update_in(cx, |e, window, cx| {
        e.scroll_to_row_for_test(50, cx);
        e.run_command("editor:toggle-sticky-scroll", window, cx);
    });
    cx.run_until_parked();
    assert!(editor.read_with(cx, |e, _| e.pinned_rows()).is_empty());
    workspace.update_in(cx, |w, window, cx| {
        w.run_command("breadcrumbs:toggle", window, cx)
    });
    cx.run_until_parked();
    assert!(!cx.update(|_, cx| cx.global::<Settings>().config.breadcrumbs));
    assert!(cx.debug_bounds("crumb-file").is_none());

    // ⌘T without a server lists the open files' symbols.
    cx.simulate_keystrokes(&primary("cmd-t"));
    cx.simulate_input("long");
    let (kind, labels, _) = picker_state(&workspace, cx).expect("picker");
    assert_eq!(kind, PickerKind::WorkspaceSymbols);
    assert_eq!(labels, ["long"]);
    cx.simulate_keystrokes("enter");
    assert_eq!(cursor(&editor, cx), Point::new(3, 7));
}
