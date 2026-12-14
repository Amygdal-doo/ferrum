//! Tabs driven by the mouse and keys: dragging a tab to reorder it, onto
//! another pane to move it there (closing the pane it leaves empty),
//! pinning, and the ⌄ list when the tabs don't fit.

use std::path::{Path, PathBuf};

use gpui::{
    Entity, Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext, point, px,
};

use crate::tests::{primary, workspace_window};
use crate::workspace::Workspace;

fn center(selector: &'static str, cx: &mut VisualTestContext) -> Point<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"))
        .center()
}

/// Presses on `from`, moves past the drag threshold, then releases on `to`.
fn drag(from: &'static str, to: &'static str, cx: &mut VisualTestContext) {
    let (start, end) = (center(from, cx), center(to, cx));
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        start + point(px(8.), px(0.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

fn titles(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<(Vec<String>, usize)> {
    workspace.read_with(cx, |w, cx| w.tab_titles(cx))
}

fn tabs(names: &[&str], pinned: usize) -> (Vec<String>, usize) {
    (names.iter().map(|n| n.to_string()).collect(), pinned)
}

fn open_files(
    workspace: &Entity<Workspace>,
    root: &Path,
    names: &[&str],
    cx: &mut VisualTestContext,
) {
    let paths: Vec<PathBuf> = names.iter().map(|n| root.join(n)).collect();
    for path in &paths {
        std::fs::write(path, "text\n").expect("write");
    }
    workspace.update_in(cx, |w, window, cx| {
        w.set_root(root.to_path_buf(), window, cx);
        for path in &paths {
            w.open_file(path, window, cx);
        }
    });
    cx.run_until_parked();
}

#[gpui::test]
fn tabs_reorder_pin_and_move_between_panes(cx: &mut TestAppContext) {
    let (workspace, cx) = workspace_window(cx);
    let dir = tempfile::tempdir().expect("tempdir");
    open_files(&workspace, dir.path(), &["a.txt", "b.txt", "c.txt"], cx);
    assert_eq!(
        titles(&workspace, cx),
        [tabs(&["a.txt", "b.txt", "c.txt"], 0)]
    );

    // Drag a.txt onto c.txt: it takes c.txt's place and is shown.
    drag("tab-0-0", "tab-0-2", cx);
    assert_eq!(
        titles(&workspace, cx),
        [tabs(&["b.txt", "c.txt", "a.txt"], 0)]
    );
    let active = workspace.read_with(cx, |w, cx| w.active_path(cx));
    assert!(active.is_some_and(|p| p.ends_with("a.txt")));

    // ⌘K ⇧Enter pins the active tab: it goes first.
    cx.simulate_keystrokes(&primary("cmd-k shift-enter"));
    assert_eq!(
        titles(&workspace, cx),
        [tabs(&["a.txt", "b.txt", "c.txt"], 1)]
    );
    // An unpinned tab can't be dragged in front of a pinned one.
    drag("tab-0-2", "tab-0-0", cx);
    assert_eq!(
        titles(&workspace, cx),
        [tabs(&["a.txt", "c.txt", "b.txt"], 1)]
    );
    // The same keys on the pinned tab unpin it.
    workspace.update_in(cx, |w, window, cx| {
        w.run_command("pane:previous-tab", window, cx);
    });
    assert!(
        workspace
            .read_with(cx, |w, cx| w.active_path(cx))
            .is_some_and(|p| p.ends_with("a.txt"))
    );
    cx.simulate_keystrokes(&primary("cmd-k shift-enter"));
    assert_eq!(
        titles(&workspace, cx),
        [tabs(&["a.txt", "c.txt", "b.txt"], 0)]
    );

    // Split right (the new pane shows a.txt too), then drag c.txt from
    // the left pane onto the right pane's content.
    cx.simulate_keystrokes(&primary("cmd-k right"));
    cx.run_until_parked();
    let ids = workspace.read_with(cx, |w, _| w.pane_ids());
    assert_eq!(ids, [0, 1]);
    drag("tab-0-1", "pane-1", cx);
    assert_eq!(
        titles(&workspace, cx),
        [tabs(&["a.txt", "b.txt"], 0), tabs(&["a.txt", "c.txt"], 0)]
    );
    assert_eq!(workspace.read_with(cx, |w, _| w.pane_position()), (1, 2));

    // Dropping a.txt on a pane that already shows it just shows it there;
    // moving the left pane's last tab away closes that pane.
    drag("tab-0-0", "tab-1-1", cx);
    assert_eq!(
        titles(&workspace, cx),
        [tabs(&["b.txt"], 0), tabs(&["a.txt", "c.txt"], 0)]
    );
    drag("tab-0-0", "tab-1-0", cx);
    assert_eq!(
        titles(&workspace, cx),
        [tabs(&["b.txt", "a.txt", "c.txt"], 0)]
    );
    assert_eq!(workspace.read_with(cx, |w, _| w.pane_ids()), [1]);
}

#[gpui::test]
fn tabs_that_do_not_fit_get_a_list(cx: &mut TestAppContext) {
    let (workspace, cx) = workspace_window(cx);
    let dir = tempfile::tempdir().expect("tempdir");
    open_files(&workspace, dir.path(), &["one.txt", "two.txt"], cx);
    assert!(cx.debug_bounds("tab-overflow-0").is_none(), "two tabs fit");

    let mut names: Vec<String> = (0..40).map(|i| format!("file_number_{i}.txt")).collect();
    names.push("zeta.txt".into());
    names.extend((40..50).map(|i| format!("file_number_{i}.txt")));
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    open_files(&workspace, dir.path(), &names, cx);
    // The ⌄ appears once a frame has measured the overflowing tabs.
    workspace.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    let button = center("tab-overflow-0", cx);
    cx.simulate_click(button, Modifiers::none());
    cx.run_until_parked();
    assert!(workspace.read_with(cx, |w, _| w.picker_open()));
    cx.simulate_input("zeta");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(!workspace.read_with(cx, |w, _| w.picker_open()));
    let active = workspace.read_with(cx, |w, cx| w.active_path(cx));
    assert!(active.is_some_and(|p| p.ends_with("zeta.txt")));
}
