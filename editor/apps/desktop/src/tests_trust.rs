//! Workspace trust (banner, blocked tasks, trusting a folder or its
//! parent), editing a breakpoint's condition / hit count / log message,
//! and Find in files' Semantic search over the codebase index.

use std::path::PathBuf;

use ferrumeditor_core::dap::BreakpointKind;
use gpui::TestAppContext;

use crate::tests::{init, init_with_user_dir};
use crate::workspace::Workspace;

fn project(dir: &std::path::Path) -> PathBuf {
    let root = dir.join("work/app");
    std::fs::create_dir_all(root.join("src")).expect("mkdir");
    std::fs::write(root.join("Makefile"), "build:\n\techo hi\n").expect("write");
    std::fs::write(
        root.join("src/main.rs"),
        "fn main() {\n    let total = 1;\n    println!(\"{total}\");\n}\n",
    )
    .expect("write");
    root.canonicalize().expect("canonical")
}

#[gpui::test]
fn untrusted_folders_block_tasks_until_trusted(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().expect("tempdir");
    init_with_user_dir(cx, home.path());
    let root = project(home.path());
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    workspace.update_in(cx, |w, window, cx| w.set_root(root.clone(), window, cx));
    let state = workspace.read_with(cx, |w, _| w.trust_state());
    assert!(state.untrusted && state.banner, "a new folder asks");

    workspace.update_in(cx, |w, window, cx| w.run_command("tasks:build", window, cx));
    let notice = workspace
        .read_with(cx, |w, _| w.notice_message())
        .expect("notice");
    assert!(notice.contains("not trusted"), "{notice}");
    workspace.update_in(cx, |w, window, cx| w.run_command("debug:start", window, cx));
    assert!(!workspace.read_with(cx, |w, _| w.picker_open()));

    // Trusting the parent covers this folder (and is saved).
    workspace.update_in(cx, |w, window, cx| {
        w.run_command("workspace:trust-parent-folder", window, cx)
    });
    let state = workspace.read_with(cx, |w, _| w.trust_state());
    assert!(!state.untrusted && !state.banner);
    let saved = std::fs::read_to_string(home.path().join("editor/trusted.json")).expect("saved");
    assert!(saved.contains(&root.parent().expect("parent").to_string_lossy().to_string()));
    workspace.update_in(cx, |w, window, cx| w.run_command("tasks:run", window, cx));
    assert!(
        workspace.read_with(cx, |w, _| w.picker_open()),
        "tasks listed"
    );

    workspace.update_in(cx, |w, window, cx| {
        w.run_command("workspace:untrust-folder", window, cx)
    });
    assert!(
        !workspace.read_with(cx, |w, _| w.trust_state()).untrusted,
        "still trusted through the parent"
    );
}

#[gpui::test]
fn workspace_trust_can_be_turned_off(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(home.path().join("editor")).expect("mkdir");
    std::fs::write(
        home.path().join("editor/config.toml"),
        "workspace_trust = false\n",
    )
    .expect("write");
    init_with_user_dir(cx, home.path());
    let root = project(home.path());
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    workspace.update_in(cx, |w, window, cx| w.set_root(root.clone(), window, cx));
    assert!(!workspace.read_with(cx, |w, _| w.trust_state()).banner);
}

#[gpui::test]
fn breakpoint_editor_sets_conditions_and_logpoints(cx: &mut TestAppContext) {
    init(cx);
    let dir = tempfile::tempdir().expect("tempdir");
    let root = project(dir.path());
    let source = root.join("src/main.rs");
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    workspace.update_in(cx, |w, window, cx| {
        w.set_root(root.clone(), window, cx);
        w.open_file_at(&source, Some(1), None, window, cx);
        w.run_command("debug:edit-breakpoint", window, cx);
    });
    let [condition, _, _] = workspace
        .read_with(cx, |w, _| w.breakpoint_editor_inputs())
        .expect("editor open");
    condition.update(cx, |i, cx| i.set_text("total > 0", cx));
    workspace.update_in(cx, |w, window, cx| w.save_breakpoint_editor(window, cx));
    let debugger = workspace.read_with(cx, |w, _| w.debugger().clone());
    let options = debugger
        .read_with(cx, |d, _| d.breakpoints.get(&source, 2).cloned())
        .expect("set");
    assert_eq!(options.condition.as_deref(), Some("total > 0"));
    let editor = workspace
        .read_with(cx, |w, _| w.active_editor())
        .expect("editor");
    let marks = editor.read_with(cx, |e, _| e.debug_marks.breakpoints.clone());
    assert_eq!(marks.len(), 1);
    assert_eq!(
        (marks[0].line, marks[0].kind),
        (1, BreakpointKind::Conditional)
    );

    // Editing again shows the condition; a log message makes a logpoint.
    workspace.update_in(cx, |w, window, cx| {
        w.run_command("debug:edit-breakpoint", window, cx)
    });
    let [condition, _, _] = workspace
        .read_with(cx, |w, _| w.breakpoint_editor_inputs())
        .expect("editor open");
    assert_eq!(
        condition.read_with(cx, |i, _| i.text().to_string()),
        "total > 0"
    );
    let [_, _, log2] = workspace
        .read_with(cx, |w, _| w.breakpoint_editor_inputs())
        .expect("editor open");
    log2.update(cx, |i, cx| i.set_text("total={total}", cx));
    workspace.update_in(cx, |w, window, cx| w.save_breakpoint_editor(window, cx));
    let marks = editor.read_with(cx, |e, _| e.debug_marks.breakpoints.clone());
    assert_eq!(marks[0].kind, BreakpointKind::Logpoint);
    assert!(!workspace.read_with(cx, |w, _| w.has_dialog()));
}

#[gpui::test]
fn semantic_search_ranks_chunks_and_follows_changes(cx: &mut TestAppContext) {
    init(cx);
    let dir = tempfile::tempdir().expect("tempdir");
    let root = project(dir.path());
    std::fs::write(
        root.join("src/config.rs"),
        "pub fn load_settings(path: &str) -> String {\n    path.to_string()\n}\n",
    )
    .expect("write");
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    workspace.update_in(cx, |w, window, cx| w.set_root(root.clone(), window, cx));
    let hits = workspace
        .read_with(cx, |w, _| w.semantic_search("load settings", ""))
        .expect("search");
    assert_eq!(
        hits[0].source_label.as_ref(),
        "src/config.rs:1-3 · load_settings"
    );
    assert_eq!(hits[0].line, 0);
    assert_eq!(&hits[0].preview[hits[0].range.clone()], "load_settings");
    let masked = workspace
        .read_with(cx, |w, _| w.semantic_search("load settings", "*.py"))
        .expect("search");
    assert!(masked.is_empty());

    // A saved change reaches the index through the file watcher.
    let changed = root.join("src/config.rs");
    std::fs::write(&changed, "pub fn read_preferences() {}\n").expect("write");
    workspace.update_in(cx, |w, window, cx| {
        w.on_fs_changes(vec![changed.clone()], window, cx)
    });
    cx.run_until_parked();
    let hits = workspace
        .read_with(cx, |w, _| w.semantic_search("preferences", ""))
        .expect("search");
    assert_eq!(hits[0].source.as_ref(), changed.to_string_lossy());
}
