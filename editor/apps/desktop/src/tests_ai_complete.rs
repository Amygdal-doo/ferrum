//! AI Tab completions against a fake source: the pause before asking,
//! ghost text accepted with Tab or word by word with ⌘→, alternatives
//! cycled with ⌥] / ⌥[, Escape, typing through a suggestion, requests
//! cancelled by more typing, and every case where none may be asked for.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ferrumeditor_core::ai_complete::{CompletionSource, FimRequest};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use gpui::{Entity, TestAppContext, VisualTestContext};

use crate::editor::{AiCompletionSource, EditorView, ai_completions_enabled};
use crate::settings::Settings;
use crate::tests::{init, primary};

const TEXT: &str = "fn main() {\n    let x\n}\n";

/// Answers from a script; `hold` keeps requests pending until dropped.
#[derive(Default)]
struct Fake {
    answers: Mutex<VecDeque<Vec<String>>>,
    requests: Mutex<Vec<FimRequest>>,
    configured: AtomicBool,
    hold: AtomicBool,
    dropped: Arc<AtomicUsize>,
}

struct DropFlag(Arc<AtomicUsize>);

impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

impl CompletionSource for Fake {
    fn configured(&self) -> bool {
        self.configured.load(Ordering::SeqCst)
    }

    fn complete(&self, request: FimRequest) -> BoxFuture<'static, Result<Vec<String>, String>> {
        self.requests.lock().expect("requests").push(request);
        let answer = self
            .answers
            .lock()
            .expect("answers")
            .pop_front()
            .unwrap_or_default();
        if self.hold.load(Ordering::SeqCst) {
            let flag = DropFlag(self.dropped.clone());
            return async move {
                let _flag = flag;
                futures::future::pending::<()>().await;
                Ok(answer)
            }
            .boxed();
        }
        async move { Ok(answer) }.boxed()
    }
}

impl Fake {
    fn answer(&self, alternatives: &[&str]) {
        self.answers
            .lock()
            .expect("answers")
            .push_back(alternatives.iter().map(|a| a.to_string()).collect());
    }

    fn count(&self) -> usize {
        self.requests.lock().expect("requests").len()
    }
}

fn setup(
    setting: Option<bool>,
    cx: &mut TestAppContext,
) -> (Entity<EditorView>, Arc<Fake>, &mut VisualTestContext) {
    init(cx);
    let fake = Arc::new(Fake::default());
    fake.configured.store(true, Ordering::SeqCst);
    let source = fake.clone();
    cx.update(|cx| {
        cx.set_global(AiCompletionSource(source));
        cx.global_mut::<Settings>().config.ai_completion = setting;
    });
    let (editor, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(TEXT, Some(PathBuf::from("/nowhere/main.rs")), window, cx)
    });
    editor.update_in(cx, |e, window, cx| {
        e.state.go_to_point(1, 9);
        e.focus(window, cx);
    });
    cx.run_until_parked();
    (editor, fake, cx)
}

fn text(editor: &Entity<EditorView>, cx: &mut VisualTestContext) -> String {
    editor.read_with(cx, |e, _| e.state.text())
}

fn ghost(editor: &Entity<EditorView>, cx: &mut VisualTestContext) -> Option<String> {
    editor.read_with(cx, |e, cx| e.ghost_text(cx))
}

/// Lets the typing pause (300 ms by default) pass.
fn pause(cx: &mut VisualTestContext) {
    cx.executor().advance_clock(Duration::from_millis(350));
    cx.run_until_parked();
}

#[gpui::test]
fn tab_accepts_after_the_pause(cx: &mut TestAppContext) {
    let (editor, fake, cx) = setup(Some(true), cx);
    fake.answer(&["= 42;"]);
    cx.simulate_input(" ");
    cx.executor().advance_clock(Duration::from_millis(100));
    cx.run_until_parked();
    assert_eq!(fake.count(), 0, "asked before the pause");
    pause(cx);
    assert_eq!(ghost(&editor, cx).as_deref(), Some("= 42;"));
    let request = fake.requests.lock().expect("requests")[0].clone();
    assert!(request.prefix.ends_with("    let x "), "{request:?}");
    assert!(request.suffix.starts_with("\n}"), "{request:?}");
    assert_eq!(request.path, Some(PathBuf::from("/nowhere/main.rs")));
    // The ghost text is drawn without touching the buffer.
    cx.run_until_parked();
    assert_eq!(text(&editor, cx), "fn main() {\n    let x \n}\n");

    cx.simulate_keystrokes("tab");
    assert_eq!(text(&editor, cx), "fn main() {\n    let x = 42;\n}\n");
    assert_eq!(ghost(&editor, cx), None);
    // One undo step.
    cx.simulate_keystrokes(&primary("cmd-z"));
    assert_eq!(text(&editor, cx), "fn main() {\n    let x \n}\n");
}

#[gpui::test]
fn words_alternatives_typing_through_and_escape(cx: &mut TestAppContext) {
    let (editor, fake, cx) = setup(Some(true), cx);
    fake.answer(&["= 42;", "= 7;"]);
    cx.simulate_input(" ");
    pause(cx);
    assert_eq!(ghost(&editor, cx).as_deref(), Some("= 42;"));

    // Typing its start keeps it, without asking again.
    cx.simulate_input("=");
    pause(cx);
    assert_eq!(ghost(&editor, cx).as_deref(), Some(" 42;"));
    assert_eq!(fake.count(), 1);

    cx.simulate_keystrokes("alt-]");
    assert_eq!(ghost(&editor, cx).as_deref(), Some(" 7;"));
    cx.simulate_keystrokes("alt-]");
    assert_eq!(ghost(&editor, cx).as_deref(), Some(" 42;"));
    cx.simulate_keystrokes("alt-[");
    assert_eq!(ghost(&editor, cx).as_deref(), Some(" 7;"));

    // ⌘→ takes the next word.
    cx.simulate_keystrokes(&primary("cmd-right"));
    assert_eq!(text(&editor, cx), "fn main() {\n    let x = 7\n}\n");
    assert_eq!(ghost(&editor, cx).as_deref(), Some(";"));

    cx.simulate_keystrokes("escape");
    assert_eq!(ghost(&editor, cx), None);
    assert_eq!(text(&editor, cx), "fn main() {\n    let x = 7\n}\n");

    // Typing something else asks again.
    fake.answer(&["8;"]);
    cx.simulate_input("+ ");
    pause(cx);
    assert_eq!(ghost(&editor, cx).as_deref(), Some("8;"));
    // Moving away hides it.
    cx.simulate_keystrokes("up");
    assert_eq!(ghost(&editor, cx), None);
}

#[gpui::test]
fn more_typing_cancels_the_request_in_flight(cx: &mut TestAppContext) {
    let (editor, fake, cx) = setup(Some(true), cx);
    fake.hold.store(true, Ordering::SeqCst);
    cx.simulate_input(" ");
    cx.executor().advance_clock(Duration::from_millis(100));
    cx.simulate_input("=");
    pause(cx);
    // One request, for the text after the last key.
    assert_eq!(fake.count(), 1);
    assert!(
        fake.requests.lock().expect("requests")[0]
            .prefix
            .ends_with("let x =")
    );
    assert!(editor.read_with(cx, |e, _| e.ghost_pending()));
    assert_eq!(fake.dropped.load(Ordering::SeqCst), 0);
    cx.simulate_input(" ");
    cx.run_until_parked();
    assert_eq!(fake.dropped.load(Ordering::SeqCst), 1, "not cancelled");
    assert_eq!(ghost(&editor, cx), None);
}

#[gpui::test]
fn never_asked_while_something_else_is_going_on(cx: &mut TestAppContext) {
    let (editor, fake, cx) = setup(Some(true), cx);

    // Several cursors.
    cx.simulate_keystrokes("ctrl-shift-down");
    cx.simulate_input(" ");
    pause(cx);
    assert_eq!(fake.count(), 0);
    cx.simulate_keystrokes("escape");

    // Snippet tab stops.
    editor.update_in(cx, |e, _, _| {
        e.state.go_to_point(1, 9);
        let at = e.state.primary().head;
        e.state.insert_snippet(at..at, "f($1, $2)");
    });
    cx.simulate_input("a");
    pause(cx);
    assert_eq!(fake.count(), 0);
    editor.update_in(cx, |e, _, _| e.state.end_snippet());

    // The completion menu (words of the file).
    editor.update_in(cx, |e, window, cx| {
        e.state.go_to_point(2, 1);
        e.run_command("editor:newline", window, cx);
    });
    cx.simulate_input("ma");
    pause(cx);
    assert!(editor.read_with(cx, |e, _| e.completion_labels()).is_some());
    assert_eq!(fake.count(), 0);
    cx.simulate_keystrokes("escape");

    // Turned off.
    cx.update(|_, cx| cx.global_mut::<Settings>().config.ai_completion = Some(false));
    cx.simulate_input(" x");
    pause(cx);
    assert_eq!(fake.count(), 0);
}

#[gpui::test]
fn unset_follows_whether_the_model_has_a_key(cx: &mut TestAppContext) {
    let (editor, fake, cx) = setup(None, cx);
    fake.configured.store(false, Ordering::SeqCst);
    cx.simulate_input(" ");
    pause(cx);
    assert_eq!(fake.count(), 0, "asked without a key");
    assert!(!cx.update(|_, cx| ai_completions_enabled(cx)));
    assert_eq!(ghost(&editor, cx), None);

    // Turned on by hand (no config file in tests): asks even so.
    let on = cx.update(|_, cx| crate::editor::toggle_ai_completions(cx));
    assert_eq!(on, Ok(true));
    fake.answer(&["= 1;"]);
    cx.simulate_input("y");
    pause(cx);
    assert_eq!(fake.count(), 1);
    assert_eq!(ghost(&editor, cx).as_deref(), Some("= 1;"));
    assert_eq!(
        cx.update(|_, cx| crate::editor::toggle_ai_completions(cx)),
        Ok(false)
    );
    assert_eq!(ghost(&editor, cx), None);
}

#[gpui::test]
fn unset_with_a_key_is_on(cx: &mut TestAppContext) {
    let (editor, fake, cx) = setup(None, cx);
    fake.answer(&["= 2;"]);
    cx.simulate_input(" ");
    pause(cx);
    assert!(cx.update(|_, cx| ai_completions_enabled(cx)));
    assert_eq!(ghost(&editor, cx).as_deref(), Some("= 2;"));
}

#[gpui::test]
fn multi_line_ghost_in_the_middle_of_a_line_paints(cx: &mut TestAppContext) {
    let (editor, fake, cx) = setup(Some(true), cx);
    editor.update_in(cx, |e, _, _| e.state.go_to_point(1, 8));
    fake.answer(&["a {\n        b();\n    }"]);
    cx.simulate_input("y");
    pause(cx);
    assert_eq!(
        ghost(&editor, cx).as_deref(),
        Some("a {\n        b();\n    }")
    );
    // Drawn over the text, which stays as it was.
    editor.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert_eq!(text(&editor, cx), "fn main() {\n    let yx\n}\n");
    cx.simulate_keystrokes("tab");
    assert_eq!(
        text(&editor, cx),
        "fn main() {\n    let ya {\n        b();\n    }x\n}\n"
    );
}
