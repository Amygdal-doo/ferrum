//! Project-wide replace in the find-in-files panel, driven by keys and
//! clicks: a regex query with a group, the before / after previews,
//! Replace on one match, Replace All in one file, Replace All everywhere —
//! the open file as one undo step, files that are not open on disk.

use gpui::{Modifiers, TestAppContext, VisualTestContext};

use crate::tests::{primary, workspace_window};

fn click(selector: &'static str, cx: &mut VisualTestContext) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

fn read(path: &std::path::Path) -> String {
    std::fs::read_to_string(path).expect("read")
}

#[gpui::test]
fn replace_in_files_previews_and_replaces(cx: &mut TestAppContext) {
    let (workspace, cx) = workspace_window(cx);
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("canonical");
    let (a, b, c) = (root.join("a.rs"), root.join("b.rs"), root.join("c.rs"));
    std::fs::write(&a, "let old_name = 1;\n").expect("write");
    std::fs::write(&b, "fn old_name() {}\n").expect("write");
    std::fs::write(&c, "old_name old_name\n").expect("write");
    workspace.update_in(cx, |w, window, cx| {
        w.set_root(root.clone(), window, cx);
        w.open_file(&a, window, cx);
        w.run_command("find-in-files:show-panel", window, cx);
    });
    cx.run_until_parked();
    let panel = workspace.read_with(cx, |w, _| w.project_find().clone());

    // A regex query with a group, searched with Enter.
    cx.simulate_input(r"old_(\w+)");
    click("pf-regex", cx);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        panel.read_with(cx, |p, _| p.status()).as_ref(),
        "4 results in 3 files"
    );

    // ⌘⇧H opens the replace field; the previews follow the typing.
    cx.simulate_keystrokes(&primary("cmd-shift-h"));
    cx.run_until_parked();
    assert!(panel.read_with(cx, |p, _| p.replace_open()));
    cx.simulate_input("new_$1");
    cx.run_until_parked();
    assert_eq!(
        panel.read_with(cx, |p, _| p.previews()),
        vec![
            "let new_name = 1;",
            "fn new_name() {}",
            "new_name old_name",
            "old_name new_name",
        ]
    );

    // Rows: a.rs (0) and its match (1), b.rs (2, 3), c.rs (4, 5, 6).
    // Replace only the second match of c.rs (not open: saved on disk).
    click("pf-replace-row-6", cx);
    assert_eq!(read(&c), "old_name new_name\n");
    assert_eq!(
        workspace
            .read_with(cx, |w, _| w.notice_message())
            .as_deref(),
        Some("Replaced 1 match in 1 file (1 not open, saved directly)")
    );
    assert_eq!(
        panel.read_with(cx, |p, _| p.status()).as_ref(),
        "3 results in 3 files"
    );

    // Replace All in b.rs only.
    click("pf-replace-row-2", cx);
    assert_eq!(read(&b), "fn new_name() {}\n");
    assert_eq!(read(&c), "old_name new_name\n");

    // Replace All: the open a.rs in its editor, c.rs on disk.
    click("pf-replace-all", cx);
    assert_eq!(
        workspace
            .read_with(cx, |w, _| w.notice_message())
            .as_deref(),
        Some("Replaced 2 matches in 2 files (1 not open, saved directly)")
    );
    assert_eq!(read(&c), "new_name new_name\n");
    // The open file changed in the buffer, not on disk, as one undo step.
    assert_eq!(read(&a), "let old_name = 1;\n");
    let editor = workspace
        .read_with(cx, |w, _| w.active_editor())
        .expect("a.rs open");
    editor.read_with(cx, |e, _| {
        assert_eq!(e.state.text(), "let new_name = 1;\n");
        assert!(e.is_dirty());
    });
    editor.update_in(cx, |e, window, cx| e.focus(window, cx));
    cx.simulate_keystrokes(&primary("cmd-z"));
    editor.read_with(cx, |e, _| assert_eq!(e.state.text(), "let old_name = 1;\n"));
}
