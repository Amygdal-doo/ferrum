//! Git in the editor, headless, on a temporary repository: stepping
//! through changes (⌥F5), the gutter's hunk popover with revert and stage,
//! inline blame following edits, and Compare with HEAD as a diff tab.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};

use crate::editor::EditorView;
use crate::tests::{init, workspace_window};

const BASE: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n";
const CHANGED: &str = "1\nTWO\n3\n4\n5\n6\n7\n8\n9\nTEN\n";

fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["-c", "user.name=Ada", "-c", "user.email=ada@example.com"])
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("git");
    assert!(output.status.success(), "git {args:?}");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// A repository with `a.txt` committed as BASE and changed to CHANGED on
/// disk; `None` without git.
fn repo() -> Option<(tempfile::TempDir, PathBuf)> {
    Command::new("git").arg("--version").output().ok()?;
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("canonical");
    std::fs::write(root.join("a.txt"), BASE).expect("write");
    git(&root, &["init", "-q"]);
    git(&root, &["add", "a.txt"]);
    git(&root, &["commit", "-q", "-m", "init"]);
    std::fs::write(root.join("a.txt"), CHANGED).expect("write");
    Some((dir, root))
}

fn editor_on(
    file: PathBuf,
    cx: &mut TestAppContext,
) -> (Entity<EditorView>, &mut VisualTestContext) {
    init(cx);
    let text = std::fs::read_to_string(&file).expect("read");
    let (editor, cx) =
        cx.add_window_view(|window, cx| EditorView::new(&text, Some(file), window, cx));
    editor.update_in(cx, |e, window, cx| e.focus(window, cx));
    cx.run_until_parked();
    (editor, cx)
}

fn row(editor: &Entity<EditorView>, cx: &mut VisualTestContext) -> usize {
    editor.read_with(cx, |e, _| e.cursor_point().row)
}

#[gpui::test]
fn changes_step_revert_and_stage(cx: &mut TestAppContext) {
    let Some((_dir, root)) = repo() else {
        return;
    };
    let (editor, cx) = editor_on(root.join("a.txt"), cx);

    // ⌥F5 / ⇧⌥F5 step through the two changes, wrapping.
    cx.simulate_keystrokes("alt-f5");
    assert_eq!(row(&editor, cx), 1);
    cx.simulate_keystrokes("alt-f5");
    assert_eq!(row(&editor, cx), 9);
    cx.simulate_keystrokes("alt-f5");
    assert_eq!(row(&editor, cx), 1);
    cx.simulate_keystrokes("shift-alt-f5");
    assert_eq!(row(&editor, cx), 9);

    // A click on the change marker opens the popover with HEAD's line.
    let marker = editor
        .read_with(cx, |e, _| e.change_marker_point(9))
        .expect("row 9 on screen");
    cx.simulate_click(marker, Modifiers::none());
    cx.run_until_parked();
    let old = editor.read_with(cx, |e, _| e.hunk_popover().map(|h| h.old_lines.clone()));
    assert_eq!(old, Some(vec!["10".to_string()]));
    // No breakpoint toggled, no line selected: just the popover.
    assert_eq!(
        editor.read_with(cx, |e, _| e.debug_marks.breakpoints.len()),
        0
    );

    // Revert puts "10" back as one undo step and closes the popover.
    editor.update_in(cx, |e, window, cx| {
        e.run_command("editor:revert-hunk", window, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        editor.read_with(cx, |e, _| e.state.text()),
        "1\nTWO\n3\n4\n5\n6\n7\n8\n9\n10\n"
    );
    assert!(editor.read_with(cx, |e, _| e.hunk_popover().is_none()));
    editor.update_in(cx, |e, window, cx| {
        e.run_command("editor:undo", window, cx);
    });
    assert_eq!(editor.read_with(cx, |e, _| e.state.text()), CHANGED);

    // Stage the first change (the caret's) into the index only.
    editor.update_in(cx, |e, window, cx| {
        e.state.go_to_point(1, 0);
        e.run_command("editor:show-hunk", window, cx);
        assert!(e.hunk_popover().is_some());
        e.run_command("editor:stage-hunk", window, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        git(&root, &["show", ":a.txt"]),
        "1\nTWO\n3\n4\n5\n6\n7\n8\n9\n10\n"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("a.txt")).expect("read"),
        CHANGED
    );
}

#[gpui::test]
fn inline_blame_follows_edits_and_the_setting(cx: &mut TestAppContext) {
    let Some((_dir, root)) = repo() else {
        return;
    };
    let (editor, cx) = editor_on(root.join("a.txt"), cx);
    let blame = |editor: &Entity<EditorView>, cx: &mut VisualTestContext| {
        editor.read_with(cx, |e, _| e.inline_blame_text())
    };
    let committed = blame(&editor, cx).expect("blame of line 1");
    assert!(committed.starts_with("Ada, "), "{committed}");
    assert!(committed.ends_with("• init"), "{committed}");
    editor.update_in(cx, |e, _, _| e.state.go_to_point(1, 0));
    assert_eq!(
        blame(&editor, cx).as_deref(),
        Some("You • Uncommitted changes")
    );

    // A line typed above: the old first line keeps its commit.
    editor.update_in(cx, |e, _, _| e.state.go_to_point(0, 0));
    cx.simulate_keystrokes("enter");
    // Past the diff's debounce, which maps the blame onto the edit.
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    editor.update_in(cx, |e, _, _| e.state.go_to_point(0, 0));
    assert_eq!(
        blame(&editor, cx).as_deref(),
        Some("You • Uncommitted changes")
    );
    editor.update_in(cx, |e, _, _| e.state.go_to_point(1, 0));
    assert_eq!(blame(&editor, cx), Some(committed));

    // `inline_blame = false` drops it.
    editor.update_in(cx, |e, _, cx| {
        cx.global_mut::<crate::settings::Settings>()
            .config
            .inline_blame = false;
        e.apply_settings(cx);
    });
    assert_eq!(blame(&editor, cx), None);
}

#[gpui::test]
fn compare_with_head_opens_a_diff_tab(cx: &mut TestAppContext) {
    let Some((_dir, root)) = repo() else {
        return;
    };
    let (workspace, cx) = workspace_window(cx);
    workspace.update_in(cx, |w, window, cx| {
        w.set_root(root.clone(), window, cx);
        w.open_file(&root.join("a.txt"), window, cx);
    });
    cx.run_until_parked();
    workspace.update_in(cx, |w, window, cx| {
        w.run_command("git:compare-with-head", window, cx)
    });
    cx.run_until_parked();
    let diff = workspace
        .read_with(cx, |w, _| w.active_diff())
        .expect("a diff tab");
    diff.read_with(cx, |d, _| {
        assert_eq!(d.title().as_ref(), "a.txt ↔ HEAD");
        assert_eq!(d.diff().change_starts, vec![1, 9]);
        assert_eq!((d.diff().added, d.diff().removed), (2, 2));
    });
    // ↓ walks the changes.
    diff.update(cx, |d, cx| d.go_to_change(true, cx));
    diff.update(cx, |d, cx| d.go_to_change(true, cx));
    assert_eq!(diff.read_with(cx, |d, _| d.current_change()), Some(1));

    // Comparing two files from the palette needs a dialog; the tree's
    // selection against the active file does not.
    std::fs::write(root.join("b.txt"), BASE).expect("write");
    let editor_tab = workspace.read_with(cx, |w, _| w.active_pane_tab_count());
    workspace.update_in(cx, |w, window, cx| {
        w.open_file(&root.join("a.txt"), window, cx);
        if let Some(tree) = w.tree() {
            tree.update(cx, |t, cx| {
                t.refresh(cx);
                t.reveal(&root.join("b.txt"), cx);
            });
        }
        w.run_command("git:compare-selected-files", window, cx);
    });
    cx.run_until_parked();
    let diff = workspace
        .read_with(cx, |w, _| w.active_diff())
        .expect("a second diff tab");
    assert_eq!(
        diff.read_with(cx, |d, _| d.title().to_string()),
        "a.txt ↔ b.txt"
    );
    assert_eq!(
        workspace.read_with(cx, |w, _| w.active_pane_tab_count()),
        editor_tab + 1
    );
}
