//! Context for the Agent pane, headless: a build problem offers "Add to
//! Chat" and "Fix with Agent" in the ⌘. menu (no language server needed),
//! *Agents: Manage Docs* creates and opens `.ferrum/docs.toml`, and the
//! chat's `@#name` finds the project's definitions in the syntax tree.

use ferrumagent_ui::core::context::Mention;
use ferrumeditor_core::tool_layout::ToolKind;
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};

use crate::lsp_store::{GlobalLsp, LspStore};
use crate::tests::{init_with_user_dir, primary};
use crate::workspace::Workspace;

fn wait_until(
    cx: &mut VisualTestContext,
    what: &str,
    done: impl Fn(&mut VisualTestContext) -> bool,
) {
    for _ in 0..400 {
        if done(cx) {
            return;
        }
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("timed out waiting for {what}");
}

fn pick(label: &str, cx: &mut VisualTestContext, workspace: &Entity<Workspace>) {
    cx.simulate_keystrokes(&primary("cmd-."));
    cx.run_until_parked();
    assert!(
        workspace.read_with(cx, |w, _| w.picker_open()),
        "the ⌘. menu"
    );
    cx.simulate_input(label);
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
}

#[gpui::test]
fn problems_go_to_the_agent_and_docs_are_managed(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().expect("home");
    init_with_user_dir(cx, home.path());
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("canonical");
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"demo\"\n").expect("write");
    std::fs::create_dir_all(root.join("src")).expect("mkdir");
    let main = root.join("src/main.rs");
    std::fs::write(
        &main,
        "fn main() {\n    let x: u8 = \"a\";\n}\n\nfn parse_config() {}\n",
    )
    .expect("write");
    cx.update(|cx| {
        let store = cx.new(|_| LspStore::with_path(String::new()));
        cx.set_global(GlobalLsp(store));
    });
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    workspace.update_in(cx, |w, window, cx| {
        w.set_root(root.clone(), window, cx);
        // Tasks only run in trusted folders.
        w.run_command("workspace:trust-folder", window, cx);
        w.open_file(&main, window, cx);
    });
    cx.run_until_parked();
    // A build problem on line 2.
    workspace.update_in(cx, |w, window, cx| w.run_command("tasks:build", window, cx));
    cx.run_until_parked();
    workspace.update(cx, |w, cx| {
        w.finish_last_task(
            "error[E0308]: mismatched types\n --> src/main.rs:2:17\n",
            101,
            cx,
        )
    });
    cx.run_until_parked();
    let editor = workspace.read_with(cx, |w, _| w.active_editor().expect("editor"));
    wait_until(cx, "the build problem", |cx| {
        editor.read_with(cx, |e, _| !e.lsp.diagnostics.is_empty())
    });
    editor.update_in(cx, |e, window, cx| {
        e.state.go_to_point(1, 16);
        e.focus(window, cx);
    });
    let problem = editor
        .read_with(cx, |e, _| e.problem_for_agent(Some(&root)))
        .expect("a problem under the caret");
    assert_eq!(
        (problem.path.as_str(), problem.start_line),
        ("src/main.rs", 2)
    );
    assert_eq!(problem.severity, "error");
    assert!(problem.code.contains("let x: u8"));

    // Add to Chat: the code as a chip, the problem in the composer.
    pick("Add to Chat", cx, &workspace);
    assert!(workspace.read_with(cx, |w, _| w.tool_open(ToolKind::Agent)));
    let chat = workspace.read_with(cx, |w, _| w.tools().chat.clone().expect("chat"));
    chat.read_with(cx, |chat, _| {
        assert!(
            chat.mentions().iter().any(|m| matches!(
                m,
                Mention::Selection { path, start_line: 1, .. } if path == "src/main.rs"
            )),
            "{:?}",
            chat.mentions()
        );
        assert!(chat.has_symbol_search());
    });

    // Fix with Agent: a new thread starts with the whole request.
    editor.update_in(cx, |e, window, cx| e.focus(window, cx));
    pick("Fix with Agent", cx, &workspace);
    wait_until(cx, "the fix request sent", |cx| {
        chat.read_with(cx, |chat, _| {
            format!("{:?}", chat.thread().messages).contains("Fix this error in src/main.rs:2")
        })
    });

    // Manage Docs creates the list and opens it.
    workspace.update_in(cx, |w, window, cx| {
        w.run_command("agents:manage-docs", window, cx)
    });
    cx.run_until_parked();
    let docs = root.join(".ferrum/docs.toml");
    assert!(
        std::fs::read_to_string(&docs)
            .expect("docs")
            .contains("@docs:<name>")
    );
    let opened = workspace.read_with(cx, |w, cx| {
        w.active_editor().and_then(|e| e.read(cx).path.clone())
    });
    assert_eq!(opened, Some(docs));

    // @#name without a language server: the syntax tree.
    let search = ferrumeditor_core::outline::ProjectOutline::new(&root);
    let hits = search.search("parse_conf", 5);
    assert_eq!(
        (hits[0].path.as_str(), hits[0].start_line),
        ("src/main.rs", 5)
    );
}
