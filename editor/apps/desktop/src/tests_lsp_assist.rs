//! End to end with a scripted language server that takes range changes
//! (UTF-16 positions): incremental sync checked against the server's copy
//! of the text, inlay hints (drawn between the characters without moving
//! the caret math), semantic tokens by full answer and delta, document
//! highlights, the lightbulb and its click, format selection and format
//! on type.

use std::path::Path;

use ferrumeditor_core::config::LspServerConfig;
use gpui::{AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext, point, px};
use serde_json::{Value, json};

use crate::editor::EditorView;
use crate::lsp_store::{GlobalLsp, LspStore};
use crate::settings::Settings;
use crate::tests::{init, primary};
use crate::tests_lsp::{active, has_python, line, wait_until};
use crate::workspace::Workspace;

const ASSIST_SERVER: &str = r#"#!/usr/bin/env python3
import json, re, sys

inp, out = sys.stdin.buffer, sys.stdout.buffer
docs = {}
stats = {"incremental": 0, "full": 0, "deltas": 0}
tokens = {}
result = [0]

def send(msg):
    body = json.dumps(msg).encode()
    out.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    out.flush()

def units(s):
    return sum(2 if ord(c) > 0xFFFF else 1 for c in s)

def offset(text, pos):
    lines = text.split("\n")
    at = sum(len(l) + 1 for l in lines[:pos["line"]])
    line = lines[pos["line"]] if pos["line"] < len(lines) else ""
    i, u = 0, 0
    while i < len(line) and u < pos["character"]:
        u += 2 if ord(line[i]) > 0xFFFF else 1
        i += 1
    return at + i

def rng(line, start, end):
    return {"start": {"line": line, "character": start}, "end": {"line": line, "character": end}}

def lines_of(uri):
    return docs[uri].split("\n")

def semantic(uri):
    data, prev_line, prev_start = [], 0, 0
    for n, line in enumerate(lines_of(uri)):
        for m in re.finditer(r"\bhelper\b", line):
            start = units(line[:m.start()])
            data += [n - prev_line, start - prev_start if n == prev_line else start, 6, 0, 0]
            prev_line, prev_start = n, start
    return data

while True:
    length = None
    while True:
        header = inp.readline()
        if not header:
            sys.exit(0)
        header = header.strip()
        if not header:
            break
        if header.lower().startswith(b"content-length:"):
            length = int(header.split(b":")[1])
    msg = json.loads(inp.read(length))
    method, params, mid = msg.get("method"), msg.get("params") or {}, msg.get("id")
    uri = (params.get("textDocument") or {}).get("uri")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {"capabilities": {
            "textDocumentSync": {"openClose": True, "change": 2},
            "inlayHintProvider": True,
            "semanticTokensProvider": {"full": {"delta": True},
                "legend": {"tokenTypes": ["function"], "tokenModifiers": []}},
            "documentHighlightProvider": True,
            "codeActionProvider": True,
            "documentRangeFormattingProvider": True,
            "documentOnTypeFormattingProvider": {"firstTriggerCharacter": ";"}}}})
    elif method == "textDocument/didOpen":
        docs[uri] = params["textDocument"]["text"]
    elif method == "textDocument/didChange":
        for change in params["contentChanges"]:
            if "range" in change:
                stats["incremental"] += 1
                text = docs[uri]
                a, b = offset(text, change["range"]["start"]), offset(text, change["range"]["end"])
                docs[uri] = text[:a] + change["text"] + text[b:]
            else:
                stats["full"] += 1
                docs[uri] = change["text"]
    elif method == "fake/text":
        reply = dict(stats)
        reply["text"] = docs[params["uri"]]
        send({"jsonrpc": "2.0", "id": mid, "result": reply})
    elif method == "textDocument/inlayHint":
        hints = []
        for n, line in enumerate(lines_of(uri)):
            for m in re.finditer(r"\blet (\S+) =", line):
                hints.append({"position": {"line": n, "character": units(line[:m.end(1)])},
                              "label": ": i32", "kind": 1})
        send({"jsonrpc": "2.0", "id": mid, "result": hints})
    elif method == "textDocument/semanticTokens/full":
        result[0] += 1
        tokens[uri] = semantic(uri)
        send({"jsonrpc": "2.0", "id": mid, "result": {"resultId": str(result[0]), "data": tokens[uri]}})
    elif method == "textDocument/semanticTokens/full/delta":
        stats["deltas"] += 1
        result[0] += 1
        previous = tokens.get(uri, [])
        tokens[uri] = semantic(uri)
        send({"jsonrpc": "2.0", "id": mid, "result": {"resultId": str(result[0]), "edits": [
            {"start": 0, "deleteCount": len(previous), "data": tokens[uri]}]}})
    elif method == "textDocument/documentHighlight":
        pos = params["position"]
        line = lines_of(uri)[pos["line"]]
        word = None
        for m in re.finditer(r"\w+", line):
            if units(line[:m.start()]) <= pos["character"] <= units(line[:m.end()]):
                word = m.group(0)
        found = []
        if word:
            for n, text in enumerate(lines_of(uri)):
                for m in re.finditer(r"\b%s\b" % re.escape(word), text):
                    s = units(text[:m.start()])
                    found.append({"range": rng(n, s, s + units(word)), "kind": 3 if n == 0 else 2})
        send({"jsonrpc": "2.0", "id": mid, "result": found})
    elif method == "textDocument/codeAction":
        n = params["range"]["start"]["line"]
        actions = []
        if "fixme" in lines_of(uri)[n]:
            actions.append({"title": "Fix it", "kind": "quickfix",
                            "edit": {"changes": {uri: [{"range": rng(n, 0, 0), "newText": "// fixed\n"}]}}})
        send({"jsonrpc": "2.0", "id": mid, "result": actions})
    elif method == "textDocument/rangeFormatting":
        r = params["range"]
        last = r["end"]["line"] - (1 if r["end"]["character"] == 0 and r["end"]["line"] > r["start"]["line"] else 0)
        edits = []
        for n in range(r["start"]["line"], last + 1):
            line = lines_of(uri)[n]
            stripped = line.rstrip(" ")
            if stripped != line:
                edits.append({"range": rng(n, units(stripped), units(line)), "newText": ""})
        send({"jsonrpc": "2.0", "id": mid, "result": edits})
    elif method == "textDocument/onTypeFormatting":
        n = params["position"]["line"]
        line = lines_of(uri)[n]
        indent = line[:len(line) - len(line.lstrip(" "))]
        tidy = indent + re.sub(r" {2,}", " ", line[len(indent):])
        edits = [] if params["ch"] != ";" or tidy == line else [
            {"range": rng(n, 0, units(line)), "newText": tidy}]
        send({"jsonrpc": "2.0", "id": mid, "result": edits})
    elif method == "exit":
        sys.exit(0)
    elif mid is not None and method:
        send({"jsonrpc": "2.0", "id": mid, "result": None})
"#;

fn open_with_assist_server<'a>(
    root: &Path,
    file: &Path,
    cx: &'a mut TestAppContext,
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    let server = root.join("assist-lsp.py");
    std::fs::write(&server, ASSIST_SERVER).expect("write server");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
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
    let (root, file) = (root.to_path_buf(), file.to_path_buf());
    workspace.update_in(cx, |w, window, cx| {
        w.set_root(root, window, cx);
        w.open_file(&file, window, cx);
    });
    (workspace, cx)
}

/// The scripted server's copy of the file and its sync counters.
fn server_state(editor: &Entity<EditorView>, file: &Path, cx: &mut VisualTestContext) -> Value {
    let client = editor
        .read_with(cx, |e, _| e.lsp_client())
        .expect("a server");
    let uri = ferrumeditor_core::lsp::path_to_uri(file);
    futures::executor::block_on(client.request("fake/text", json!({ "uri": uri })))
        .expect("fake/text")
}

fn type_at(
    editor: &Entity<EditorView>,
    row: usize,
    col: usize,
    text: &str,
    cx: &mut VisualTestContext,
) {
    editor.update_in(cx, |e, window, cx| {
        e.state.go_to_point(row, col);
        e.focus(window, cx);
    });
    cx.simulate_input(text);
}

#[gpui::test]
fn incremental_sync_hints_tokens_highlights_lightbulb_and_formatting(cx: &mut TestAppContext) {
    if !has_python() {
        eprintln!("skipping: python3 is not installed");
        return;
    }
    cx.executor().allow_parking();
    init(cx);
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("canonical");
    let file = root.join("main.rs");
    std::fs::write(
        &file,
        "fn helper() {}\nfn main() {\n    let 😀a = helper();\n    let b = 2;   \n    // fixme\n}\n",
    )
    .expect("write");
    let (workspace, cx) = open_with_assist_server(&root, &file, cx);
    let editor = active(&workspace, cx);
    wait_until(cx, "the server", |cx| {
        editor.read_with(cx, |e, _| e.server_ready())
    });

    // Inlay hints arrive for the visible rows, after `😀a` and `b`.
    let row_start = |row: usize, cx: &mut VisualTestContext| {
        editor.read_with(cx, |e, _| e.state.buffer().line_start(row))
    };
    let (a_end, b_end) = (row_start(2, cx) + 13, row_start(3, cx) + 9);
    wait_until(cx, "inlay hints", |cx| {
        editor.read_with(cx, |e, _| e.inlay_hints().len() == 2)
    });
    assert_eq!(
        editor.read_with(cx, |e, _| e.inlay_hints()),
        vec![(a_end, ": i32".to_string()), (b_end, ": i32".to_string())]
    );
    // Drawn between the characters: every caret slot of the row maps to
    // an x and back to itself, and the text after the hint moves right.
    cx.run_until_parked();
    editor.read_with(cx, |e, _| {
        let layout = e.layout().expect("drawn");
        let row = layout
            .rows
            .iter()
            .find(|r| r.buffer_row == 2)
            .expect("row 2 on screen");
        assert_eq!(row.inlays, vec![(13, 5)]);
        let start = row.line_start;
        let end = start + e.state.buffer().line_len(2);
        let mut offset = start;
        while offset <= end {
            assert_eq!(row.offset_for_x(row.x_for_offset(offset)), offset);
            offset = e.state.buffer().next_char_offset(offset).max(offset + 1);
        }
        let gap = row.x_for_offset(a_end + 1) - row.x_for_offset(a_end);
        assert!(gap > layout.char_width * 4., "{gap:?}");
        // A click on the hint puts the caret where it sits.
        let mid = row.x_for_offset(a_end) + layout.char_width * 2.;
        assert_eq!(row.offset_for_x(mid), a_end);
    });

    // Semantic tokens colour both `helper`s as functions.
    wait_until(cx, "semantic tokens", |cx| {
        editor.read_with(cx, |e, _| e.semantic_spans().len() == 2)
    });
    editor.read_with(cx, |e, _| {
        assert!(
            e.semantic_spans()
                .iter()
                .all(|(text, name)| text == "helper" && *name == "function")
        );
        let call = e.state.buffer().line_start(2) + 16;
        assert_eq!(e.drawn_highlight_at(call), Some("function"));
    });

    // Typing sends range changes (UTF-16 positions after the emoji); the
    // server's copy stays equal to the buffer.
    type_at(&editor, 2, 13, "😀z", cx);
    type_at(&editor, 3, 13, "0", cx);
    type_at(&editor, 0, 0, "\n", cx);
    editor.update_in(cx, |e, window, cx| {
        e.state.go_to_point(0, 0);
        e.run_command("editor:delete", window, cx);
    });
    let text = editor.read_with(cx, |e, _| e.state.text());
    wait_until(cx, "the server's copy", |cx| {
        server_state(&editor, &file, cx)["text"] == text.as_str()
    });
    let state = server_state(&editor, &file, cx);
    assert!(state["incremental"].as_u64() > Some(0), "{state}");
    assert_eq!(state["full"], 0, "{state}");
    assert_eq!(line(&editor, 2, cx), "    let 😀a😀z = helper();");
    // Hints are asked again for the edited text; tokens come by delta.
    let az_end = row_start(2, cx) + 18;
    wait_until(cx, "hints after the edit", |cx| {
        editor.read_with(cx, |e, _| {
            e.inlay_hints().first().map(|h| h.0) == Some(az_end)
        })
    });
    wait_until(cx, "a semantic delta", |cx| {
        server_state(&editor, &file, cx)["deltas"].as_u64() > Some(0)
    });
    wait_until(cx, "tokens after the edit", |cx| {
        editor.read_with(cx, |e, _| e.semantic_spans().len() == 2)
    });

    // The caret on `helper`: both occurrences are highlighted, the
    // definition as written.
    editor.update_in(cx, |e, window, cx| {
        e.state.go_to_point(2, 22);
        e.focus(window, cx);
        cx.notify();
    });
    wait_until(cx, "document highlights", |cx| {
        editor.read_with(cx, |e, _| e.document_highlights().len() == 2)
    });
    assert_eq!(
        editor.read_with(cx, |e, _| e.document_highlights()),
        vec![("helper".to_string(), true), ("helper".to_string(), false)]
    );

    // The lightbulb shows on the `fixme` line only; a click opens the
    // code action picker.
    editor.update_in(cx, |e, _, cx| {
        e.state.go_to_point(4, 6);
        cx.notify();
    });
    wait_until(cx, "the lightbulb", |cx| {
        editor.read_with(cx, |e, _| e.lightbulb_row() == Some(4))
    });
    assert!(editor.read_with(cx, |e, _| e.document_highlights().is_empty()));
    editor.update_in(cx, |e, _, cx| {
        e.state.go_to_point(1, 0);
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(editor.read_with(cx, |e, _| e.lightbulb_row()), None);
    editor.update_in(cx, |e, _, cx| {
        e.state.go_to_point(4, 2);
        cx.notify();
    });
    wait_until(cx, "the lightbulb again", |cx| {
        editor.read_with(cx, |e, _| e.lightbulb_row() == Some(4))
    });
    cx.run_until_parked();
    let bulb = editor.read_with(cx, |e, _| {
        let layout = e.layout().expect("drawn");
        let row = layout
            .rows
            .iter()
            .find(|r| r.buffer_row == 4)
            .expect("row 4");
        point(
            layout.bounds.left() + px(6.),
            row.top + layout.line_height / 2.,
        )
    });
    cx.simulate_click(bulb, Modifiers::none());
    wait_until(cx, "code action picker", |cx| {
        workspace.read_with(cx, |w, _| w.picker_open())
    });
    cx.simulate_keystrokes("enter");
    wait_until(cx, "the fix", |cx| line(&editor, 4, cx) == "// fixed");
    // The click did not set a breakpoint.
    editor.read_with(cx, |e, _| assert!(e.debug_marks.breakpoints.is_empty()));

    // Format selection (Cmd+K Cmd+F) on the caret's line: trailing spaces go.
    assert_eq!(line(&editor, 3, cx), "    let b = 20;   ");
    editor.update_in(cx, |e, window, cx| {
        e.state.go_to_point(3, 4);
        e.focus(window, cx);
    });
    cx.simulate_keystrokes(&primary("cmd-k cmd-f"));
    wait_until(cx, "format selection", |cx| {
        line(&editor, 3, cx) == "    let b = 20;"
    });

    // Format on type, once turned on: `;` tidies the line.
    cx.update(|_, cx| cx.global_mut::<Settings>().config.format_on_type = true);
    assert_eq!(line(&editor, 5, cx), "    // fixme");
    type_at(&editor, 5, 12, "\n", cx);
    cx.simulate_input("    let  c  =  3");
    assert_eq!(line(&editor, 6, cx), "    let  c  =  3");
    cx.simulate_input(";");
    wait_until(cx, "format on type", |cx| {
        line(&editor, 6, cx) == "    let c = 3;"
    });

    // Toggling hints off clears them; on again asks for them.
    editor.update_in(cx, |e, window, cx| {
        e.run_command("editor:toggle-inlay-hints", window, cx);
    });
    editor.read_with(cx, |e, _| {
        assert!(!e.inlay_hints_enabled() && e.inlay_hints().is_empty());
    });
    cx.run_until_parked();
    let row = editor.read_with(cx, |e, _| {
        e.layout().and_then(|l| {
            l.rows
                .iter()
                .find(|r| r.buffer_row == 2)
                .map(|r| r.inlays.clone())
        })
    });
    assert_eq!(row, Some(Vec::new()));
    editor.update_in(cx, |e, window, cx| {
        e.run_command("editor:toggle-inlay-hints", window, cx);
    });
    wait_until(cx, "hints back", |cx| {
        editor.read_with(cx, |e, _| e.inlay_hints().len() == 3)
    });

    // A second file on the server that is already running gets its hints
    // too (no status change announces it).
    let other = root.join("other.rs");
    std::fs::write(&other, "fn other() {\n    let q = 1;\n}\n").expect("write");
    workspace.update_in(cx, |w, window, cx| {
        w.open_file(&other, window, cx);
    });
    let second = active(&workspace, cx);
    wait_until(cx, "hints in the second file", |cx| {
        second.read_with(cx, |e, _| {
            e.inlay_hints() == vec![(22, ": i32".to_string())]
        })
    });
}
