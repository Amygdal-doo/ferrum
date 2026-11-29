//! Editing the typed command on a real zsh (headless GPUI window, private
//! in-process server, real PTY): Shift+arrows select, typing replaces.

use super::TermView;
use super::blocks_tests::{wait_for, zsh_view};
use crate::input::Action;
use ferrum_ui::gpui::{Keystroke, TestAppContext};
use ferrumterm_protocol::Input;

fn typed(t: &TermView) -> Option<(String, usize)> {
    t.typed_line()
        .map(|(_, line)| (line.text(0..line.len()), line.cursor))
}

fn key(t: &mut TermView, keys: &str) -> bool {
    t.edit_line(&Keystroke::parse(keys).expect("valid keystroke"))
}

#[gpui::test]
fn shift_arrows_select_and_typing_replaces(cx: &mut TestAppContext) {
    if !std::path::Path::new("/bin/zsh").exists() {
        return;
    }
    let home = tempfile::tempdir().expect("tempdir");
    let (term, cx, _) = zsh_view(cx, home.path(), false, "line-edit-test");

    // Nothing typed: Shift+Left is swallowed, not printed as `D`.
    assert!(term.update(cx, |t, _| key(t, "shift-left")));

    term.update(cx, |t, cx| {
        t.act(Action::Send(Input::Text("echo hello world".into())), cx);
    });
    wait_for(&term, cx, "the typed command", |t| {
        typed(t) == Some(("echo hello world".into(), 16))
    });

    // Shift+Option+Left selects the last word; typing replaces it.
    term.update(cx, |t, _| {
        assert!(key(t, "shift-alt-left"));
        assert_eq!(t.selection_text.as_deref(), Some("world"));
    });
    term.update(cx, |t, cx| {
        t.act(Action::Send(Input::Text("there".into())), cx);
        assert!(t.selection.is_none());
    });
    wait_for(&term, cx, "the word replaced", |t| {
        typed(t) == Some(("echo hello there".into(), 16))
    });

    // Shift+Left twice, then Shift+Up to the start; Backspace clears it all.
    term.update(cx, |t, _| {
        assert!(key(t, "shift-left"));
        assert!(key(t, "shift-left"));
        assert_eq!(t.selection_text.as_deref(), Some("re"));
        assert!(key(t, "shift-right"));
        assert_eq!(t.selection_text.as_deref(), Some("e"));
        assert!(key(t, "shift-up"));
        assert_eq!(t.selection_text.as_deref(), Some("echo hello there"));
        assert!(key(t, "backspace"));
    });
    wait_for(&term, cx, "the command deleted", |t| {
        typed(t) == Some((String::new(), 0))
    });

    // ⌘A then typing replaces the whole command.
    term.update(cx, |t, cx| {
        t.act(Action::Send(Input::Text("ls -la".into())), cx);
    });
    wait_for(&term, cx, "ls typed", |t| {
        typed(t) == Some(("ls -la".into(), 6))
    });
    term.update(cx, |t, cx| {
        assert!(t.select_all_line(cx));
        t.act(Action::Send(Input::Text("pwd".into())), cx);
    });
    wait_for(&term, cx, "ls replaced", |t| {
        typed(t) == Some(("pwd".into(), 3))
    });
}
