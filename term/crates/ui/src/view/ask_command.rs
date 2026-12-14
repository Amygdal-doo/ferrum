//! ⌘K in the command editor: describe what you want in words, the model of
//! "Models and API keys" (its default, else Anthropic's) answers with one
//! shell command, and the command goes into the editor for you to read,
//! change and run with ⏎ yourself — it never runs on its own
//! (`ferrumagent_core::shell_command`). Escape or ⌘K again closes the
//! prompt; what was typed in the editor is sent along to be changed.

use std::sync::{Arc, Mutex};

use super::TermView;
use ferrum_ui::components::{
    Color, Icon, IconName, IconSize, Label, LabelCommon, LabelSize, h_flex,
};
use ferrum_ui::gpui::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable, Global, IntoElement,
    KeyDownEvent, Keystroke, Modifiers, Subscription, Task, Window, div, prelude::*,
};
use ferrum_ui::theme::ActiveTheme;
use ferrum_ui::{TextInput, TextInputEvent};
use ferrumagent_ui::core::models::ModelStore;
use ferrumagent_ui::core::settings::AgentSettings;
use ferrumagent_ui::core::shell_command::{self, ShellAsk};
use ferrumterm_protocol::BlockId;

/// Terminal rows the prompt adds to the editor's card.
pub(super) const ASK_ROWS: f32 = 1.7;
const PLACEHOLDER: &str = "Describe a command… (⏎ ask, Esc close)";

/// Providers and keys of "Models and API keys" (`~/.ferrum/agent`); tests
/// install one with a scripted provider.
pub struct AskModels(pub ModelStore);

impl Global for AskModels {}

fn model_store(cx: &mut App) -> ModelStore {
    if let Some(models) = cx.try_global::<AskModels>() {
        return models.0.clone();
    }
    let store = ModelStore::new(
        ferrumagent_ui::core::paths::agent_home(),
        ferrumagent_ui::core::secrets::default_store(),
        Arc::new(Mutex::new(AgentSettings::default())),
        None,
        Vec::new(),
    );
    cx.set_global(AskModels(store.clone()));
    store
}

/// ⌘K (Ctrl+K off macOS) on its own.
pub(super) fn is_ask_key(keystroke: &Keystroke) -> bool {
    keystroke.key == "k" && keystroke.modifiers == Modifiers::secondary_key()
}

/// The open prompt over a pane's editor.
pub(crate) struct AskCommand {
    pub(super) block: BlockId,
    input: Entity<TextInput>,
    running: Option<Task<()>>,
    error: Option<String>,
    /// `provider/model`, shown while it works.
    model: String,
    _subscription: Subscription,
}

impl TermView {
    /// Whether `block`'s editor has the prompt open.
    pub(super) fn asking(&self, block: BlockId) -> bool {
        self.input.ask.as_ref().is_some_and(|a| a.block == block)
    }

    /// The key handler of the editor's card: ⌘K opens (or closes) the
    /// prompt, Escape closes it.
    pub(super) fn ask_key(
        &mut self,
        block: BlockId,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if is_ask_key(&event.keystroke) {
            if self.asking(block) {
                self.close_ask(window, cx);
            } else {
                self.open_ask(block, window, cx);
            }
            cx.stop_propagation();
        } else if event.keystroke.key == "escape" && self.asking(block) {
            self.close_ask(window, cx);
            cx.stop_propagation();
        }
    }

    pub(crate) fn open_ask(&mut self, block: BlockId, window: &mut Window, cx: &mut Context<Self>) {
        let store = model_store(cx);
        let (provider, model) = shell_command::pick_model(None, &store);
        let input = cx.new(|cx| TextInput::new(window, cx).placeholder(PLACEHOLDER));
        input.update(cx, |input, cx| input.focus(window, cx));
        let subscription = cx.subscribe_in(&input, window, move |view, _, event, window, cx| {
            if *event == TextInputEvent::Submit {
                view.submit_ask(window, cx);
            }
        });
        self.input.completion = None;
        self.input.ask = Some(AskCommand {
            block,
            input,
            running: None,
            error: None,
            model: format!("{provider}/{model}"),
            _subscription: subscription,
        });
        cx.notify();
    }

    pub(crate) fn close_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ask) = self.input.ask.take() else {
            return;
        };
        if let Some(editor) = self.input.editors.get(&ask.block) {
            let handle = editor.focus_handle(cx);
            window.focus(&handle, cx);
        }
        cx.notify();
    }

    /// ⏎ in the prompt: asks the model; its command replaces the editor's
    /// text (not run).
    pub(crate) fn submit_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ask) = self.input.ask.as_ref() else {
            return;
        };
        let instruction = ask.input.read(cx).text().trim().to_string();
        if instruction.is_empty() || ask.running.is_some() {
            return;
        }
        let block = ask.block;
        let request = ShellAsk::here(
            &instruction,
            &self.pane_folder(block),
            &self.input_text(block, cx),
        );
        let (provider, model) = ask
            .model
            .split_once('/')
            .map(|(p, m)| (p.to_string(), m.to_string()))
            .unwrap_or_default();
        let answer = shell_command::run(model_store(cx), provider, model, request);
        let task = cx.spawn_in(window, async move |view, cx| {
            let answer = answer.await;
            view.update_in(cx, |view, window, cx| {
                view.ask_answer(block, answer, window, cx);
            })
            .ok();
        });
        if let Some(ask) = self.input.ask.as_mut() {
            ask.error = None;
            ask.running = Some(task);
        }
        cx.notify();
    }

    fn ask_answer(
        &mut self,
        block: BlockId,
        answer: Result<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ask) = self.input.ask.as_mut().filter(|a| a.block == block) else {
            return;
        };
        ask.running = None;
        match answer {
            Ok(command) => {
                self.with_input(block, cx, |e, cx| e.set_text(command, cx));
                self.input.history.reset();
                self.close_ask(window, cx);
            }
            Err(error) => {
                ask.error = Some(error);
                cx.notify();
            }
        }
    }

    /// The prompt's row in `block`'s card, when open there.
    pub(super) fn ask_row(&self, block: BlockId, cx: &Context<Self>) -> Option<AnyElement> {
        let ask = self.input.ask.as_ref().filter(|a| a.block == block)?;
        let colors = cx.theme().colors();
        let (status, color) = match (&ask.error, &ask.running) {
            (Some(error), _) => (error.clone(), Color::Error),
            (None, Some(_)) => (format!("Asking {}…", ask.model), Color::Muted),
            (None, None) => (ask.model.clone(), Color::Muted),
        };
        Some(
            h_flex()
                .id(("term-ask", block.0))
                .gap_1p5()
                .px_1()
                .rounded_sm()
                .bg(colors.element_background)
                .border_1()
                .border_color(colors.border_focused)
                .child(
                    Icon::new(IconName::Sparkle)
                        .size(IconSize::XSmall)
                        .color(Color::Accent),
                )
                .child(div().flex_1().min_w_0().child(ask.input.clone()))
                .child(
                    Label::new(status)
                        .size(LabelSize::XSmall)
                        .color(color)
                        .truncate(),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::blocks_tests::{commands, wait_for, zsh_view};
    use super::*;
    use ferrum_ui::gpui::TestAppContext;
    use ferrumagent_ui::core::provider::mock::MockProvider;
    use ferrumagent_ui::core::provider::{Part, Provider};
    use ferrumagent_ui::core::secrets::MemoryStore;

    #[gpui::test]
    fn the_answer_goes_into_the_editor_and_does_not_run(cx: &mut TestAppContext) {
        if !std::path::Path::new("/bin/zsh").exists() {
            return;
        }
        let home = tempfile::tempdir().expect("tempdir");
        let (term, cx, block) = zsh_view(cx, home.path(), false, "ask-command-test");
        wait_for(&term, cx, "the editor", |t| {
            t.input.heights.contains_key(&block)
        });
        let mock = MockProvider::new();
        mock.push_text("```sh\n$ echo asked-for\n```");
        mock.push_text("");
        let store = ModelStore::new(
            home.path().join("agent"),
            Arc::new(MemoryStore::default()),
            Arc::new(Mutex::new(AgentSettings::default())),
            Some(Arc::new(mock.clone()) as Arc<dyn Provider>),
            Vec::new(),
        );
        cx.update(|_, cx| cx.set_global(AskModels(store)));

        term.update_in(cx, |t, window, cx| {
            t.with_input(block, cx, |e, cx| e.set_text("ls", cx));
            t.open_ask(block, window, cx);
            assert!(t.asking(block));
            let input = t.input.ask.as_ref().expect("open").input.clone();
            input.update(cx, |i, cx| i.set_text("print asked-for", cx));
            t.submit_ask(window, cx);
        });
        wait_for(&term, cx, "the answer", |t| !t.asking(block));
        term.read_with(cx, |t, cx| {
            assert_eq!(
                t.input.editors_text(block, cx).as_deref(),
                Some("echo asked-for")
            );
            assert!(!commands(t).iter().any(|c| c.command.contains("asked-for")));
        });
        let Part::Text { text } = &mock.requests()[0].messages[0].parts[0] else {
            panic!("text prompt");
        };
        assert!(text.contains("Command typed so far: ls"), "{text}");
        assert!(text.ends_with("Request: print asked-for"), "{text}");

        // No command: the prompt stays open with the error.
        term.update_in(cx, |t, window, cx| {
            t.open_ask(block, window, cx);
            let input = t.input.ask.as_ref().expect("open").input.clone();
            input.update(cx, |i, cx| i.set_text("nothing", cx));
            t.submit_ask(window, cx);
        });
        wait_for(&term, cx, "the error", |t| {
            t.input.ask.as_ref().is_some_and(|a| a.error.is_some())
        });
        term.update_in(cx, |t, window, cx| t.close_ask(window, cx));
        term.read_with(cx, |t, cx| {
            assert!(!t.asking(block));
            assert_eq!(
                t.input.editors_text(block, cx).as_deref(),
                Some("echo asked-for")
            );
        });
    }

    #[test]
    fn the_ask_key_is_command_k_alone() {
        let key = |s: &str| Keystroke::parse(s).expect("keystroke");
        let secondary = if cfg!(target_os = "macos") {
            "cmd-k"
        } else {
            "ctrl-k"
        };
        assert!(is_ask_key(&key(secondary)));
        assert!(!is_ask_key(&key("k")));
        assert!(!is_ask_key(&key(&format!("shift-{secondary}"))));
        assert!(!is_ask_key(&key("cmd-l")));
    }
}
