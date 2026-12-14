//! Expand / shrink selection, Emmet on Tab, and with a scripted language
//! server: selection ranges, linked editing of tag names, document links
//! and code lenses (resolved, drawn as rows, Run going to the workspace).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ferrumeditor_core::config::LspServerConfig;
use ferrumeditor_core::lsp::lens::LensAction;
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};

use crate::editor::{EditorEvent, EditorView};
use crate::lsp_store::{GlobalLsp, LspStore};
use crate::settings::Settings;
use crate::tests::init;
use crate::workspace::Workspace;

const FAKE_SERVER: &str = r#"#!/usr/bin/env python3
import json, re, sys

inp, out = sys.stdin.buffer, sys.stdout.buffer
docs = {}
last_uri = None

def send(msg):
    body = json.dumps(msg).encode()
    out.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    out.flush()

def pos(line, ch):
    return {"line": line, "character": ch}

def rng(l0, c0, l1, c1):
    return {"start": pos(l0, c0), "end": pos(l1, c1)}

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
    uri = (params.get("textDocument") or {}).get("uri") or last_uri
    last_uri = uri
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {"capabilities": {
            "textDocumentSync": 1, "selectionRangeProvider": True,
            "linkedEditingRangeProvider": True,
            "documentLinkProvider": {"resolveProvider": True},
            "codeLensProvider": {"resolveProvider": True}}}})
    elif method == "textDocument/didOpen":
        docs[uri] = params["textDocument"]["text"]
    elif method == "textDocument/didChange":
        docs[uri] = params["contentChanges"][-1]["text"]
    elif method == "textDocument/selectionRange":
        # The whole line first, then the document: unlike the syntax tree.
        lines = docs[uri].split("\n")
        result = []
        for p in params["positions"]:
            n = p["line"]
            result.append({"range": rng(n, 0, n, len(lines[n])),
                           "parent": {"range": rng(0, 0, len(lines) - 1, len(lines[-1]))}})
        send({"jsonrpc": "2.0", "id": mid, "result": result})
    elif method == "textDocument/linkedEditingRange":
        n = params["position"]["line"]
        text = docs[uri].split("\n")[n]
        m = re.match(r"<(\w*)>.*</(\w*)>", text)
        result = None
        if m:
            result = {"ranges": [rng(n, m.start(1), n, m.end(1)), rng(n, m.start(2), n, m.end(2))],
                      "wordPattern": "[a-z0-9]+"}
        send({"jsonrpc": "2.0", "id": mid, "result": result})
    elif method == "textDocument/documentLink":
        links = []
        for n, text in enumerate(docs[uri].split("\n")):
            for m in re.finditer(r"https://\S+", text):
                links.append({"range": rng(n, m.start(), n, m.end()), "target": m.group(0)})
            for m in re.finditer(r"see\.rs", text):
                links.append({"range": rng(n, m.start(), n, m.end()), "data": n})
        send({"jsonrpc": "2.0", "id": mid, "result": links})
    elif method == "documentLink/resolve":
        item = dict(params)
        item["target"] = uri.rsplit("/", 1)[0] + "/see.rs#L2"
        send({"jsonrpc": "2.0", "id": mid, "result": item})
    elif method == "textDocument/codeLens":
        lenses = []
        for n, text in enumerate(docs[uri].split("\n")):
            if text.startswith("fn "):
                lenses.append({"range": rng(n, 0, n, 2), "data": n})
                lenses.append({"range": rng(n, 0, n, 2), "command": {
                    "title": "Run Test", "command": "rust-analyzer.runSingle", "arguments": [{
                        "label": "test it", "kind": "cargo",
                        "args": {"workspaceRoot": "/w", "cargoArgs": ["test", "--lib"],
                                 "executableArgs": ["it", "--exact"]}}]}})
        send({"jsonrpc": "2.0", "id": mid, "result": lenses})
    elif method == "codeLens/resolve":
        item = dict(params)
        item["command"] = {"title": "%d references" % (item["data"] + 1), "command": ""}
        send({"jsonrpc": "2.0", "id": mid, "result": item})
    elif method == "shutdown":
        send({"jsonrpc": "2.0", "id": mid, "result": None})
    elif method == "exit":
        sys.exit(0)
    elif mid is not None and method is not None:
        send({"jsonrpc": "2.0", "id": mid, "result": None})
"#;

fn has_python() -> bool {
    std::process::Command::new("python3")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn write_server(dir: &Path) -> PathBuf {
    let path = dir.join("fake-lsp.py");
    std::fs::write(&path, FAKE_SERVER).expect("write server");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    path
}

fn wait_until(
    cx: &mut VisualTestContext,
    what: &str,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) {
    for _ in 0..1000 {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        cx.executor().advance_clock(Duration::from_millis(50));
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {what}");
}

fn editor_for<'a>(
    text: &str,
    path: &str,
    cx: &'a mut TestAppContext,
) -> (Entity<EditorView>, &'a mut VisualTestContext) {
    init(cx);
    let text = text.to_string();
    let path = PathBuf::from(path);
    let (editor, cx) =
        cx.add_window_view(move |window, cx| EditorView::new(&text, Some(path), window, cx));
    editor.update_in(cx, |editor, window, cx| editor.focus(window, cx));
    cx.run_until_parked();
    (editor, cx)
}

fn text(editor: &Entity<EditorView>, cx: &mut VisualTestContext) -> String {
    editor.read_with(cx, |e, _| e.state.text())
}

fn selected(editor: &Entity<EditorView>, cx: &mut VisualTestContext) -> String {
    editor.read_with(cx, |e, _| e.state.selected_texts().join("|"))
}

#[gpui::test]
fn emmet_expands_on_tab_in_html(cx: &mut TestAppContext) {
    let (editor, cx) = editor_for("<body>\n    \n</body>", "/tmp/ferrum-emmet/index.html", cx);
    editor.update(cx, |e, _| e.state.go_to_point(1, 4));
    cx.simulate_input("ul>li.item$*2");
    cx.simulate_keystrokes("tab");
    assert_eq!(
        text(&editor, cx),
        "<body>\n    <ul>\n        <li class=\"item1\"></li>\n        <li class=\"item2\"></li>\n    </ul>\n</body>"
    );
    // The caret waits in the first item; Tab moves to the next.
    assert_eq!(editor.read_with(cx, |e, _| e.cursor_point().row), 2);
    cx.simulate_keystrokes("tab");
    assert_eq!(editor.read_with(cx, |e, _| e.cursor_point().row), 3);
    // Not an abbreviation: Tab indents as usual.
    editor.update(cx, |e, _| e.state.go_to_point(0, 6));
    cx.simulate_input(" hello");
    cx.simulate_keystrokes("tab");
    assert!(text(&editor, cx).starts_with("<body> hello "));
}

#[gpui::test]
fn emmet_expands_css_inside_rules(cx: &mut TestAppContext) {
    let (editor, cx) = editor_for(".a {\n  \n}", "/tmp/ferrum-emmet/site.css", cx);
    editor.update(cx, |e, _| e.state.go_to_point(1, 2));
    cx.simulate_input("p10-20");
    cx.simulate_keystrokes("tab");
    assert_eq!(text(&editor, cx), ".a {\n  padding: 10px 20px;\n}");
}

#[gpui::test]
fn expand_and_shrink_selection_follow_the_syntax_tree(cx: &mut TestAppContext) {
    let source = "fn main() {\n    let x = add(1, 22);\n}\n";
    let (editor, cx) = editor_for(source, "/tmp/ferrum-select/main.rs", cx);
    editor.update(cx, |e, _| e.state.go_to_point(1, 20));
    let expand = "ctrl-shift-cmd-right";
    let shrink = "ctrl-shift-cmd-left";
    let (expand, shrink) = if crate::settings::MAC {
        (expand.to_string(), shrink.to_string())
    } else {
        (
            expand.replace("cmd-", "ctrl-"),
            shrink.replace("cmd-", "ctrl-"),
        )
    };
    cx.simulate_keystrokes(&expand);
    assert_eq!(selected(&editor, cx), "22");
    cx.simulate_keystrokes(&expand);
    assert_eq!(selected(&editor, cx), "1, 22");
    cx.simulate_keystrokes(&expand);
    assert_eq!(selected(&editor, cx), "(1, 22)");
    cx.simulate_keystrokes(&expand);
    assert_eq!(selected(&editor, cx), "add(1, 22)");
    cx.simulate_keystrokes(&shrink);
    assert_eq!(selected(&editor, cx), "(1, 22)");
    cx.simulate_keystrokes(&shrink);
    cx.simulate_keystrokes(&shrink);
    assert_eq!(selected(&editor, cx), "22");
    cx.simulate_keystrokes(&shrink);
    assert_eq!(selected(&editor, cx), "");
    // Shrinking further does nothing.
    cx.simulate_keystrokes(&shrink);
    assert_eq!(editor.read_with(cx, |e, _| e.cursor_point().col), 20);
}

#[gpui::test]
fn server_selection_links_linked_editing_and_code_lenses(cx: &mut TestAppContext) {
    if !has_python() {
        eprintln!("skipping: python3 is not installed");
        return;
    }
    cx.executor().allow_parking();
    init(cx);
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("canonical");
    let server = write_server(&root);
    let rust = root.join("lib.rs");
    std::fs::write(
        &rust,
        "// docs: https://example.com/x and see.rs\nfn it() {}\n\nfn other() {}\n",
    )
    .expect("write");
    std::fs::write(root.join("see.rs"), "a\nb\n").expect("write");
    let html = root.join("page.html");
    std::fs::write(&html, "<p>\n<div>hi</div>\n</p>\n").expect("write");
    cx.update(|cx| {
        let settings = cx.global_mut::<Settings>();
        for id in ["rust", "html"] {
            settings.config.lsp.servers.insert(
                id.into(),
                LspServerConfig {
                    command: Some(server.to_string_lossy().to_string()),
                    ..Default::default()
                },
            );
        }
        let path = std::env::var("PATH").unwrap_or_default();
        let store = cx.new(|_| LspStore::with_path(path));
        cx.set_global(GlobalLsp(store));
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    workspace.update_in(cx, |w, window, cx| {
        w.set_root(root.clone(), window, cx);
        w.open_file(&rust, window, cx);
    });
    let editor = workspace
        .read_with(cx, |w, _| w.active_editor())
        .expect("editor");
    let lens_events = Arc::new(Mutex::new(Vec::new()));
    let seen = lens_events.clone();
    cx.update(|_, cx| {
        cx.subscribe(&editor, move |_, event: &EditorEvent, _| {
            if let EditorEvent::RunLens(action) = event {
                seen.lock().expect("lock").push(action.clone());
            }
        })
        .detach();
    });

    // Code lenses arrive, unresolved ones get their titles.
    wait_until(cx, "code lenses", |cx| {
        editor.read_with(cx, |e, _| {
            e.lens_titles()
                .iter()
                .filter(|(_, t)| t.ends_with("references"))
                .count()
                == 2
        })
    });
    editor.read_with(cx, |e, _| {
        let titles = e.lens_titles();
        assert!(titles.contains(&(1, "2 references".to_string())));
        assert!(titles.contains(&(1, "Run Test".to_string())));
        assert!(titles.contains(&(3, "4 references".to_string())));
        // Each lens line gets a row above it.
        assert_eq!(e.display_map.row_count(), 5 + 2);
        assert_eq!(e.display_map.block_at(1), Some(1));
    });
    // Clicking "Run Test" hands a cargo task to the workspace.
    editor.update(cx, |e, cx| {
        let index = e
            .lens_titles()
            .iter()
            .position(|(_, t)| t == "Run Test")
            .expect("run lens");
        e.click_lens(index, cx);
    });
    cx.run_until_parked();
    match lens_events.lock().expect("lock").first() {
        Some(LensAction::Run(task)) => {
            assert_eq!(task.command, "cargo test --lib -- it --exact");
        }
        other => panic!("unexpected {other:?}"),
    }

    // Document links: a URL, and one resolved on click into a file jump.
    wait_until(cx, "document links", |cx| {
        editor.read_with(cx, |e, _| e.link_ranges().len() == 2)
    });
    let see = editor.read_with(cx, |e, _| e.link_ranges()[1].start);
    editor.update(cx, |e, cx| e.click_link_at(see + 1, cx));
    wait_until(cx, "see.rs opened", |cx| {
        workspace.read_with(cx, |w, cx| {
            w.active_editor()
                .is_some_and(|e| e.read(cx).path.as_deref() == Some(root.join("see.rs").as_path()))
        })
    });
    let opened = workspace
        .read_with(cx, |w, _| w.active_editor())
        .expect("see.rs");
    assert_eq!(opened.read_with(cx, |e, _| e.cursor_point().row), 1);

    // The server's selection ranges win over the syntax tree.
    workspace.update_in(cx, |w, window, cx| w.open_file(&rust, window, cx));
    editor.update_in(cx, |e, window, cx| {
        e.state.go_to_point(1, 4);
        e.focus(window, cx);
        e.run_command("editor:expand-selection", window, cx);
    });
    wait_until(cx, "server selection", |cx| {
        selected(&editor, cx) == "fn it() {}"
    });

    // Linked editing: typing in the opening tag renames the closing one.
    workspace.update_in(cx, |w, window, cx| w.open_file(&html, window, cx));
    let page = workspace
        .read_with(cx, |w, _| w.active_editor())
        .expect("page");
    page.update_in(cx, |e, window, cx| {
        e.state.go_to_point(1, 4);
        e.focus(window, cx);
    });
    wait_until(cx, "linked ranges", |cx| {
        page.update(cx, |e, _| e.linked_ranges().is_some())
    });
    cx.simulate_input("x");
    assert_eq!(text(&page, cx), "<p>\n<divx>hi</divx>\n</p>\n");
    cx.simulate_keystrokes("backspace backspace");
    assert_eq!(text(&page, cx), "<p>\n<di>hi</di>\n</p>\n");
    // A space ends the name: no longer linked.
    cx.simulate_input(" ");
    assert_eq!(text(&page, cx), "<p>\n<di >hi</di>\n</p>\n");
}
