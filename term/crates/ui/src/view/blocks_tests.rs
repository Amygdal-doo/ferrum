//! Command blocks on a real zsh with FerrumTerm's shell integration:
//! headless GPUI window, private in-process server, real PTY.

use super::TermView;
use crate::TermViewOptions;
use crate::blocks::Jump;
use ferrum_ui::gpui::{
    Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, TestAppContext,
    VisualTestContext, Window, div, px, size,
};
use ferrumterm_protocol::{BlockId, CommandMark, Input, Request, Spawn};

#[test]
fn a_failed_commands_context_names_it_and_its_exit_code() {
    let command = CommandMark {
        command: "cargo test".into(),
        exit: Some(101),
        ..CommandMark::default()
    };
    let (mention, question) =
        crate::agent_pane::failed_command_context(&command, Some("/code/app"), "error[E0425]");
    let ferrumagent_ui::core::context::Mention::Terminal { title, text } = mention else {
        panic!("a terminal mention");
    };
    assert_eq!(title, "`cargo test` exited with 101");
    assert_eq!(
        text,
        "In /code/app:\n$ cargo test\nerror[E0425]\n[exit code 101]"
    );
    assert!(question.starts_with("`cargo test` failed with exit code 101"));
}
use std::time::{Duration, Instant};

struct Host {
    term: Entity<TermView>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.term.clone())
    }
}

pub(super) fn wait_for(
    term: &Entity<TermView>,
    cx: &mut VisualTestContext,
    what: &str,
    done: impl Fn(&TermView) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        if term.read_with(cx, |t, _| done(t)) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        cx.executor().advance_clock(Duration::from_millis(100));
        std::thread::sleep(Duration::from_millis(25));
    }
}

pub(super) fn commands(t: &TermView) -> Vec<CommandMark> {
    t.app
        .focused()
        .and_then(|b| t.app.frames.get(&b))
        .map(|f| f.commands.clone())
        .unwrap_or_default()
}

fn typed(t: &mut TermView, block: BlockId, line: &str) {
    t.app.send(Request::Input {
        target: Some(block.to_string()),
        input: vec![Input::Text(line.into()), Input::Key("Enter".into())],
    });
}

/// A view (with the Agent pane when `agent`) whose focused tab is an
/// interactive zsh in the empty `home`: only FerrumTerm's integration.
/// `session` names its session (one per test).
pub(super) fn zsh_view<'a>(
    cx: &'a mut TestAppContext,
    home: &std::path::Path,
    agent: bool,
    session: &str,
) -> (Entity<TermView>, &'a mut VisualTestContext, BlockId) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        ferrum_ui::init_for_tests(cx);
        crate::init(cx);
        if agent {
            ferrumagent_ui::init(cx);
        }
    });
    std::fs::write(home.join(".zshrc"), "PS1='%# '\n").expect("zshrc");
    let options = TermViewOptions {
        show_sidebar: false,
        ..TermViewOptions::default()
    }
    .cwd(home)
    .session_name(session)
    .attach_to_server(false)
    .agent(agent.then(|| home.join("agent")));
    let (host, cx) = cx.add_window_view(|window, cx| Host {
        term: TermView::new(options, window, cx),
    });
    cx.simulate_resize(size(px(900.), px(600.)));
    let term = host.read_with(cx, |host, _| host.term.clone());
    wait_for(&term, cx, "a session and a grid", |t| {
        t.tab_count() == 1 && t.visible_grid().is_some()
    });
    // A tab with an interactive zsh in an empty home: only our integration.
    term.update(cx, |t, _| {
        let session = t.app.session().map(|s| s.id.to_string());
        t.app.send(Request::NewWindow {
            session,
            name: Some("zsh".into()),
            spawn: Spawn {
                command: vec!["/bin/zsh".into(), "-i".into()],
                env: vec![("HOME".into(), home.display().to_string())],
                ..Spawn::default()
            },
        });
    });
    // The zsh tab shown (not the first tab's login shell, which may have
    // the integration too) and its first prompt marked.
    wait_for(&term, cx, "the zsh prompt", |t| {
        t.tab_count() == 2
            && t.app.window().is_some_and(|w| w.name == "zsh")
            && commands(t).len() == 1
    });
    let block = term.read_with(cx, |t, _| t.app.focused().expect("focused"));
    (term, cx, block)
}

#[gpui::test]
fn commands_copy_and_jump(cx: &mut TestAppContext) {
    if !std::path::Path::new("/bin/zsh").exists() {
        return;
    }
    let home = tempfile::tempdir().expect("tempdir");
    let (term, cx, block) = zsh_view(cx, home.path(), false, "blocks-test");
    term.update(cx, |t, _| {
        typed(t, block, "echo one; false");
        typed(t, block, "printf 'a\\nb\\nc\\n'");
    });
    wait_for(&term, cx, "two finished commands", |t| {
        let c = commands(t);
        c.len() == 3 && c[1].exit.is_some()
    });
    let marks = term.read_with(cx, |t, _| commands(t));
    assert_eq!(
        (marks[0].command.as_str(), marks[0].exit, marks[0].output),
        ("echo one; false", Some(1), Some(1))
    );
    assert_eq!(
        (marks[1].command.as_str(), marks[1].exit),
        ("printf 'a\\nb\\nc\\n'", Some(0))
    );
    let printf = marks[1].clone();
    let output_rows = printf.bottom - printf.output.expect("output") + 1;
    assert_eq!(output_rows, 3);

    // The pointer over its output: its toolbar.
    let (x, y) = term.read_with(cx, |t, _| {
        let &(_, x, y, _, _) = t.app.panes.iter().find(|p| p.0 == block).expect("pane");
        let cell = f32::from(t.metrics.expect("metrics").cell_height);
        // Where the row is drawn (output may grow from the bottom).
        let at = t
            .row_maps
            .get(&block)
            .and_then(|rows| rows.iter().position(|r| *r == printf.bottom))
            .unwrap_or(usize::from(printf.bottom));
        (x + 20., y + cell * (at as f32 + 0.5))
    });
    term.update(cx, |t, _| {
        assert!(t.hover_command(x, y));
        assert_eq!(t.hovered_command, Some((block, printf.id)));
    });

    // Copy its output (from the server).
    term.update(cx, |t, _| t.copy_output(block, printf.id));
    let mut copied = None;
    for _ in 0..100 {
        cx.run_until_parked();
        copied = cx.read_from_clipboard().and_then(|c| c.text());
        if copied.as_deref() == Some("a\nb\nc") {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert_eq!(copied.as_deref(), Some("a\nb\nc"));

    // A long output: ⌘↑ scrolls back to where it starts, ⌘↓ to the bottom.
    term.update(cx, |t, _| typed(t, block, "seq 1 80"));
    wait_for(&term, cx, "seq to finish", |t| {
        commands(t)
            .iter()
            .any(|m| m.command == "seq 1 80" && m.exit == Some(0))
    });
    let offset = |t: &TermView| t.app.frames.get(&block).map_or(0, |f| f.display_offset);
    term.update(cx, |t, cx| t.jump_command(Jump::Previous, cx));
    wait_for(&term, cx, "the scroll to seq", |t| {
        let top = commands(t).first().cloned();
        offset(t) > 0
            && top.is_some_and(|m| m.command == "seq 1 80" && m.starts && m.top == 0)
            && t.selected_command.is_some()
    });
    term.update(cx, |t, cx| t.jump_command(Jump::Next, cx));
    wait_for(&term, cx, "the scroll back down", |t| offset(t) == 0);
}

#[gpui::test]
fn ask_agent_attaches_a_failed_command(cx: &mut TestAppContext) {
    if !std::path::Path::new("/bin/zsh").exists() {
        return;
    }
    let home = tempfile::tempdir().expect("tempdir");
    let (term, cx, block) = zsh_view(cx, home.path(), true, "ask-agent-test");
    term.update(cx, |t, _| {
        typed(t, block, "echo boom; exit-code() { return 3 }; exit-code")
    });
    wait_for(&term, cx, "the failed command", |t| {
        commands(t).first().is_some_and(|m| m.exit == Some(3))
    });
    let failed = term.read_with(cx, |t, _| commands(t)[0].clone());
    cx.update(|window, cx| {
        term.update(cx, |t, cx| {
            t.ask_agent_about_command(block, failed.id, window, cx)
        });
    });
    let chat = term.read_with(cx, |t, _| {
        assert!(t.agent_shown(), "the Agent pane opens");
        t.agent_chat().expect("a chat")
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        cx.run_until_parked();
        let attached = chat.read_with(cx, |chat, _| chat.mentions().to_vec());
        if let Some(ferrumagent_ui::core::context::Mention::Terminal { title, text }) =
            attached.first()
        {
            assert!(title.contains("exited with 3"), "{title}");
            assert!(text.contains("$ echo boom; exit-code"), "{text}");
            assert!(text.contains("boom\n[exit code 3]"), "{text}");
            break;
        }
        assert!(Instant::now() < deadline, "the output was never attached");
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[gpui::test]
fn scrolls_through_a_long_output(cx: &mut TestAppContext) {
    if !std::path::Path::new("/bin/zsh").exists() {
        return;
    }
    let home = tempfile::tempdir().expect("tempdir");
    let (term, cx, block) = zsh_view(cx, home.path(), false, "scroll-test");
    term.update(cx, |t, _| {
        typed(t, block, "seq 1 500");
        typed(t, block, "echo after");
    });
    wait_for(&term, cx, "both commands", |t| {
        commands(t)
            .iter()
            .any(|m| m.command == "echo after" && m.exit == Some(0))
    });
    let offset = |t: &TermView| t.app.frames.get(&block).map_or(0, |f| f.display_offset);
    // The text of the rows painted (not under the editor).
    let painted = |t: &TermView| -> Vec<String> {
        let (Some(frame), Some(rows)) = (t.app.frames.get(&block), t.row_maps.get(&block)) else {
            return Vec::new();
        };
        rows.iter()
            .filter(|r| **r != crate::blocks::BLANK)
            .map(|r| frame.line_text(usize::from(*r)).trim().to_owned())
            .collect()
    };

    // The wheel: 200 lines back, only numbers from the output show, in
    // order (none hidden or repeated).
    term.update(cx, |t, cx| {
        t.app.scroll(200);
        cx.notify();
    });
    wait_for(&term, cx, "the scroll back", |t| {
        let numbers: Vec<u32> = painted(t).iter().filter_map(|l| l.parse().ok()).collect();
        offset(t) == 200
            && numbers.len() > 10
            && numbers.len() == painted(t).len()
            && numbers.windows(2).all(|w| w[1] == w[0] + 1)
    });
    // Further back than there is: stops at the oldest line.
    term.update(cx, |t, cx| {
        t.app.scroll(100_000);
        cx.notify();
    });
    wait_for(&term, cx, "the top of the scrollback", |t| {
        offset(t) > 200 && painted(t).iter().any(|l| l == "1")
    });
    // And back down to the prompt.
    term.update(cx, |t, cx| {
        t.app.scroll(-100_000);
        cx.notify();
    });
    wait_for(&term, cx, "the bottom again", |t| {
        offset(t) == 0 && painted(t).iter().any(|l| l == "after")
    });

    // ⋮ › Scroll to top of block: `seq 1 500` and its first numbers show.
    let seq = term.read_with(cx, |t, _| {
        commands(t)
            .into_iter()
            .find(|m| m.command == "seq 1 500")
            .expect("seq")
            .id
    });
    term.update(cx, |t, cx| t.jump_in(block, Jump::Top(seq), cx));
    wait_for(&term, cx, "the top of seq", |t| {
        let p = painted(t);
        p.iter().any(|l| l.ends_with("seq 1 500")) && p.iter().any(|l| l == "1")
    });
    // ⋮ › Scroll to bottom of block (from its top): 500 shows above the
    // editor, the start of seq no more.
    term.update(cx, |t, cx| t.jump_in(block, Jump::Bottom(seq), cx));
    wait_for(&term, cx, "the bottom of seq", |t| {
        let p = painted(t);
        p.iter().any(|l| l == "500") && !p.iter().any(|l| l == "1")
    });
}
