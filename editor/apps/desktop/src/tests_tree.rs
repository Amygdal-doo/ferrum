//! Moving files in the tree view by dragging: into a folder (an open tab
//! follows), asking before replacing a name that is already there.

use gpui::{Modifiers, MouseButton, Point, TestAppContext, VisualTestContext, point, px};

use crate::tests::workspace_window;

fn center(selector: &'static str, cx: &mut VisualTestContext) -> Point<gpui::Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"))
        .center()
}

fn drag(from: &'static str, to: &'static str, cx: &mut VisualTestContext) {
    let (start, end) = (center(from, cx), center(to, cx));
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        start + point(px(0.), px(8.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn dragging_in_the_tree_moves_files(cx: &mut TestAppContext) {
    let (workspace, cx) = workspace_window(cx);
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("canonical");
    std::fs::create_dir_all(root.join("dest")).expect("mkdir");
    std::fs::write(root.join("dest/b.txt"), "old b\n").expect("write");
    std::fs::write(root.join("a.txt"), "a\n").expect("write");
    std::fs::write(root.join("b.txt"), "new b\n").expect("write");
    workspace.update_in(cx, |w, window, cx| {
        w.set_root(root.clone(), window, cx);
        w.open_file(&root.join("a.txt"), window, cx);
    });
    cx.run_until_parked();

    // Rows: dest/ (0), a.txt (1), b.txt (2). a.txt onto dest/: moved, and
    // its open tab points at the new place.
    drag("tree-entry-1", "tree-entry-0", cx);
    assert!(!root.join("a.txt").exists());
    assert_eq!(
        std::fs::read_to_string(root.join("dest/a.txt")).expect("moved"),
        "a\n"
    );
    let editor = workspace
        .read_with(cx, |w, _| w.active_editor())
        .expect("tab still open");
    editor.read_with(cx, |e, _| {
        assert_eq!(e.path.as_deref(), Some(root.join("dest/a.txt").as_path()))
    });

    // Rows now: dest/ (0, expanded by the reveal), its a.txt (1) and
    // b.txt (2), then b.txt (3). b.txt onto dest's a.txt: into dest/,
    // where a b.txt exists — asked first; Cancel keeps both.
    drag("tree-entry-3", "tree-entry-1", cx);
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert!(root.join("b.txt").exists());
    assert_eq!(
        std::fs::read_to_string(root.join("dest/b.txt")).expect("kept"),
        "old b\n"
    );
    // Again, and Replace.
    drag("tree-entry-3", "tree-entry-0", cx);
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Replace");
    cx.run_until_parked();
    assert!(!root.join("b.txt").exists());
    assert_eq!(
        std::fs::read_to_string(root.join("dest/b.txt")).expect("replaced"),
        "new b\n"
    );

    // A folder can't go into itself: nothing happens but a notice.
    drag("tree-entry-0", "tree-entry-1", cx);
    assert!(root.join("dest/a.txt").exists());
    assert_eq!(
        workspace
            .read_with(cx, |w, _| w.notice_message())
            .as_deref(),
        Some("A folder can't move into itself")
    );
}
