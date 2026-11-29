//! The command editor on a real zsh (headless GPUI window, private
//! in-process server, real PTY).

use super::TermView;
use super::blocks_tests::{commands, wait_for, zsh_view};
use ferrum_ui::gpui::TestAppContext;
use ferrumterm_protocol::{BlockId, Input};

fn shell_line(t: &TermView) -> Option<String> {
    t.typed_line().map(|(_, l)| l.text(0..l.len()))
}

fn editor_text(t: &TermView, block: BlockId, cx: &ferrum_ui::gpui::App) -> String {
    t.input.editors_text(block, cx).unwrap_or_default()
}

#[gpui::test]
fn commands_run_from_the_editor(cx: &mut TestAppContext) {
    if !std::path::Path::new("/bin/zsh").exists() {
        return;
    }
    let home = tempfile::tempdir().expect("tempdir");
    let (term, cx, block) = zsh_view(cx, home.path(), false, "input-editor-test");
    wait_for(&term, cx, "the editor", |t| {
        t.input.heights.contains_key(&block)
    });

    // The prompt is not painted: the editor stands in for it.
    term.read_with(cx, |t, _| {
        let frame = t.app.frames.get(&block).expect("frame");
        let prompt = crate::line_edit::waiting_command(frame).expect("at a prompt");
        let rows = t.row_maps.get(&block).expect("painted");
        assert!(!rows.contains(&prompt.top), "{rows:?} has the prompt");
    });

    // Typed in the editor, run with ⏎.
    term.update(cx, |t, cx| {
        t.with_input(block, cx, |e, cx| e.set_text("echo from-editor", cx));
        t.run_input(block, cx);
        assert_eq!(editor_text(t, block, cx), "");
    });
    wait_for(&term, cx, "the command run", |t| {
        commands(t)
            .iter()
            .any(|c| c.command == "echo from-editor" && c.exit == Some(0))
    });
    wait_for(&term, cx, "the editor back", |t| {
        t.input.heights.contains_key(&block)
    });

    // ↑ brings it back.
    term.update(cx, |t, cx| {
        t.input_history(block, true, cx);
        assert_eq!(editor_text(t, block, cx), "echo from-editor");
    });

    // Tab hands the command to the shell's line...
    term.update_in(cx, |t, window, cx| {
        t.with_input(block, cx, |e, cx| e.set_text("echo tab", cx));
        t.hand_to_shell(block, "Tab", window, cx);
    });
    wait_for(&term, cx, "the command in the shell's line", |t| {
        !t.input_active(block) && shell_line(t).is_some_and(|l| l.starts_with("echo tab"))
    });
    // ...until the line is cleared there.
    term.update(cx, |t, _| {
        t.send_keys(block, vec![Input::Key("C-u".into())])
    });
    wait_for(&term, cx, "the editor back after clearing", |t| {
        t.input_active(block)
    });
}
