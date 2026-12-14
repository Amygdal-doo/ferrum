//! Local history (snapshots on save, the timeline picker, read-only
//! snapshot tabs, Restore), auto-save and hot exit. Every test keeps its
//! user folder in a temp dir.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ferrumeditor_core::config::AutoSave;
use gpui::{Entity, TestAppContext, VisualTestContext};

use crate::editor::{EditorView, local_history};
use crate::settings::Settings;
use crate::tests::init_with_user_dir;
use crate::workspace::Workspace;

fn workspace_with_file<'a>(
    home: &Path,
    file: &Path,
    contents: &str,
    cx: &'a mut TestAppContext,
) -> (
    Entity<Workspace>,
    Entity<EditorView>,
    &'a mut VisualTestContext,
) {
    init_with_user_dir(cx, home);
    std::fs::write(file, contents).expect("write");
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let path = file.to_path_buf();
    let editor = workspace
        .update_in(cx, |w, window, cx| w.open_file(&path, window, cx))
        .expect("editor");
    cx.run_until_parked();
    (workspace, editor, cx)
}

fn save(workspace: &Entity<Workspace>, editor: &Entity<EditorView>, cx: &mut VisualTestContext) {
    let editor = editor.clone();
    workspace.update_in(cx, |w, window, cx| {
        w.save_editor(editor, false, None, window, cx)
    });
    cx.run_until_parked();
}

fn set_text(editor: &Entity<EditorView>, text: &str, cx: &mut VisualTestContext) {
    editor.update(cx, |e, cx| e.restore_unsaved(text, cx));
}

/// Focus listeners run when the window draws.
fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();
}

fn canonical(dir: &tempfile::TempDir) -> PathBuf {
    dir.path().canonicalize().expect("canonical")
}

#[gpui::test]
fn saves_keep_snapshots_to_open_and_restore(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().expect("tempdir");
    let project = tempfile::tempdir().expect("tempdir");
    let file = canonical(&project).join("notes.txt");
    let (workspace, editor, cx) = workspace_with_file(home.path(), &file, "one\n", cx);
    set_text(&editor, "two\n", cx);
    save(&workspace, &editor, cx);
    set_text(&editor, "three\n", cx);
    save(&workspace, &editor, cx);
    // Saving unchanged contents adds nothing.
    save(&workspace, &editor, cx);
    let history = cx.update(|_, cx| local_history(cx)).expect("history on");
    let snapshots = history.list(&file);
    assert_eq!(snapshots.len(), 2);
    assert_eq!(snapshots[0].read().expect("read"), b"three\n");
    assert!(
        snapshots[0]
            .file
            .starts_with(home.path().join("editor/history"))
    );

    // The timeline lists them newest first; Enter opens the selected one.
    workspace.update_in(cx, |w, window, cx| {
        w.run_command("local-history:show", window, cx)
    });
    cx.run_until_parked();
    assert!(workspace.read_with(cx, |w, _| w.picker_open()));
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    let view = workspace
        .read_with(cx, |w, _| w.active_editor())
        .expect("snapshot tab");
    view.read_with(cx, |v, _| {
        assert!(v.read_only());
        assert!(!v.is_dirty());
        assert_eq!(v.state.text(), "two\n");
        assert!(v.title().starts_with("notes.txt ("));
    });
    // Read-only: typing and editing commands change nothing, saving refuses.
    cx.simulate_input("x");
    cx.simulate_keystrokes("backspace enter");
    view.read_with(cx, |v, _| assert_eq!(v.state.text(), "two\n"));
    assert!(
        view.update(cx, |v, cx| v.save(Some(file.clone()), cx))
            .is_err()
    );
    assert_eq!(std::fs::read_to_string(&file).expect("read"), "three\n");

    // Restore: the file's editor gets the old text as an unsaved edit and
    // the snapshot tab closes.
    workspace.update_in(cx, |w, window, cx| {
        w.run_command("local-history:restore", window, cx)
    });
    cx.run_until_parked();
    let restored = workspace
        .read_with(cx, |w, _| w.active_editor())
        .expect("file tab");
    assert!(restored == editor);
    editor.read_with(cx, |e, _| {
        assert_eq!(e.state.text(), "two\n");
        assert!(e.is_dirty());
    });
    workspace.read_with(cx, |w, cx| {
        assert!(w.all_editors().iter().all(|e| !e.read(cx).read_only()));
    });
    // Undo brings back what was there.
    editor.update_in(cx, |e, window, cx| e.run_command("editor:undo", window, cx));
    editor.read_with(cx, |e, _| assert_eq!(e.state.text(), "three\n"));
}

#[gpui::test]
fn local_history_off_keeps_nothing(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().expect("tempdir");
    let project = tempfile::tempdir().expect("tempdir");
    let file = canonical(&project).join("a.txt");
    let (workspace, editor, cx) = workspace_with_file(home.path(), &file, "a", cx);
    cx.update(|_, cx| cx.global_mut::<Settings>().config.local_history = false);
    set_text(&editor, "b", cx);
    save(&workspace, &editor, cx);
    assert!(!home.path().join("editor/history").exists());
    workspace.update_in(cx, |w, window, cx| {
        w.run_command("local-history:show", window, cx)
    });
    assert!(!workspace.read_with(cx, |w, _| w.picker_open()));
}

#[gpui::test]
fn auto_save_after_delay_skips_untitled(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().expect("tempdir");
    let project = tempfile::tempdir().expect("tempdir");
    let file = canonical(&project).join("a.txt");
    let (workspace, editor, cx) = workspace_with_file(home.path(), &file, "a", cx);
    cx.update(|_, cx| {
        let config = &mut cx.global_mut::<Settings>().config;
        config.auto_save = AutoSave::AfterDelay;
        config.auto_save_delay_ms = 500;
    });
    set_text(&editor, "ab", cx);
    cx.executor().advance_clock(Duration::from_millis(200));
    cx.run_until_parked();
    // Another edit restarts the pause.
    set_text(&editor, "abc", cx);
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&file).expect("read"), "a");
    cx.executor().advance_clock(Duration::from_millis(200));
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&file).expect("read"), "abc");
    assert!(!editor.read_with(cx, |e, _| e.is_dirty()));

    // An untitled buffer never auto-saves (and nothing prompts for a path).
    workspace.update_in(cx, |w, window, cx| w.new_file(window, cx));
    cx.simulate_input("draft");
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    let untitled = workspace
        .read_with(cx, |w, _| w.active_editor())
        .expect("untitled");
    untitled.read_with(cx, |e, _| assert!(e.path.is_none() && e.is_dirty()));
    assert!(!cx.did_prompt_for_new_path());
}

#[gpui::test]
fn auto_save_on_focus_and_window_change(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().expect("tempdir");
    let project = tempfile::tempdir().expect("tempdir");
    let root = canonical(&project);
    let (a, b) = (root.join("a.txt"), root.join("b.txt"));
    std::fs::write(&b, "b").expect("write");
    let (workspace, editor, cx) = workspace_with_file(home.path(), &a, "a", cx);
    cx.update(|_, cx| cx.global_mut::<Settings>().config.auto_save = AutoSave::OnFocusChange);
    // Focus events need an active window.
    cx.update(|window, _| window.activate_window());
    editor.update_in(cx, |e, window, cx| e.focus(window, cx));
    draw(cx);
    cx.simulate_input("1");
    assert_eq!(std::fs::read_to_string(&a).expect("read"), "a");
    // Focus moves to another file: the first one saves.
    let other = workspace
        .update_in(cx, |w, window, cx| w.open_file(&b, window, cx))
        .expect("editor");
    draw(cx);
    assert_eq!(std::fs::read_to_string(&a).expect("read"), "1a");

    // on_window_change: leaving the window saves; focus changes don't.
    cx.update(|_, cx| cx.global_mut::<Settings>().config.auto_save = AutoSave::OnWindowChange);
    other.update_in(cx, |e, window, cx| e.focus(window, cx));
    draw(cx);
    cx.simulate_input("2");
    editor.update_in(cx, |e, window, cx| e.focus(window, cx));
    draw(cx);
    assert_eq!(std::fs::read_to_string(&b).expect("read"), "b");
    cx.deactivate_window();
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&b).expect("read"), "2b");
}

#[gpui::test]
fn hot_exit_brings_back_unsaved_buffers(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().expect("tempdir");
    let project = tempfile::tempdir().expect("tempdir");
    let root = canonical(&project);
    let file = root.join("a.txt");
    let (first, editor, cx) = workspace_with_file(home.path(), &file, "saved\n", cx);
    set_text(&editor, "edited\n", cx);
    first.update_in(cx, |w, window, cx| w.new_file(window, cx));
    cx.simulate_input("scratch");
    // A clean file is kept as a plain tab.
    let clean = root.join("clean.txt");
    std::fs::write(&clean, "clean").expect("write");
    first.update_in(cx, |w, window, cx| {
        w.open_file(&clean, window, cx);
    });
    let kept = first.read_with(cx, |w, cx| w.save_session_hot(&[], cx));
    assert!(kept);
    assert!(cx.update(|_, cx| Workspace::unsaved_session_pending(cx)));
    assert_eq!(std::fs::read_to_string(&file).expect("read"), "saved\n");
    assert!(home.path().join("editor/backups/0.txt").exists());

    let (second, cx) = cx.add_window_view(Workspace::new);
    assert!(second.update_in(cx, |w, window, cx| w.restore_session(window, cx)));
    cx.run_until_parked();
    let editors = second.read_with(cx, |w, _| w.all_editors());
    assert_eq!(editors.len(), 3);
    let state = |e: &Entity<EditorView>, cx: &mut VisualTestContext| {
        e.read_with(cx, |e, _| (e.path.clone(), e.state.text(), e.is_dirty()))
    };
    assert_eq!(
        state(&editors[0], cx),
        (Some(file.clone()), "edited\n".to_string(), true)
    );
    assert_eq!(state(&editors[1], cx), (None, "scratch".to_string(), true));
    assert_eq!(
        state(&editors[2], cx),
        (Some(clean.clone()), "clean".to_string(), false)
    );
    // Restored once only.
    assert!(!cx.update(|_, cx| Workspace::unsaved_session_pending(cx)));
}

#[gpui::test]
fn without_hot_exit_quitting_still_asks(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().expect("tempdir");
    let project = tempfile::tempdir().expect("tempdir");
    let file = canonical(&project).join("a.txt");
    let (workspace, editor, cx) = workspace_with_file(home.path(), &file, "a", cx);
    cx.update(|_, cx| cx.global_mut::<Settings>().config.hot_exit = false);
    set_text(&editor, "b", cx);
    workspace.update_in(cx, |w, window, cx| w.quit(window, cx));
    cx.run_until_parked();
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert!(!cx.update(|_, cx| Workspace::unsaved_session_pending(cx)));
}
