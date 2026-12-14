//! ssh's prompts in a dialog. The app binary is ssh's `SSH_ASKPASS`
//! (`ferrumeditor_remote::askpass_main` in `main`); the prompt reaches
//! [`askpass_handler`] on a background thread, which hands it to the UI
//! and waits for the answer: a yes/no for an unknown host key, a masked
//! field for a password or key passphrase. Answers go straight back to
//! ssh: they are never logged or stored.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use ferrum_ui::components::{Button, ButtonCommon, ButtonStyle, Clickable};
use ferrum_ui::prelude::*;
use ferrum_ui::{Modal, TextInput, TextInputEvent};
use ferrumeditor_remote::Prompt;
use ferrumeditor_remote::askpass::AskpassHandler;

use super::super::{Dialog, Workspace};

/// How long ssh waits for an answer before giving up.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(300);

/// A prompt waiting in the UI.
pub(crate) struct AskRequest {
    pub prompt: Prompt,
    pub reply: mpsc::Sender<Option<String>>,
}

/// Prompts from background threads, picked up by the UI. Polled: a
/// thread outside the app must not wake the app's executor itself.
#[derive(Clone, Default)]
struct AskpassBridge(Arc<Mutex<VecDeque<AskRequest>>>);

impl gpui::Global for AskpassBridge {}

/// How often the UI looks for prompts.
const POLL: Duration = Duration::from_millis(100);

/// Starts showing ssh prompts in the front-most workspace window.
pub(crate) fn init_askpass(cx: &mut App) {
    let bridge = AskpassBridge::default();
    let queue = bridge.0.clone();
    cx.set_global(bridge);
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(POLL).await;
            let waiting: Vec<AskRequest> = queue
                .lock()
                .map(|mut q| q.drain(..).collect())
                .unwrap_or_default();
            for request in waiting {
                cx.update(|cx| present(request, cx));
            }
        }
    })
    .detach();
}

/// Answers prompts through the dialog; `None` before [`init_askpass`].
pub(crate) fn askpass_handler(cx: &App) -> Option<AskpassHandler> {
    let queue = cx.try_global::<AskpassBridge>()?.0.clone();
    Some(Arc::new(move |prompt: &Prompt| {
        let (reply, answer) = mpsc::channel();
        queue.lock().ok()?.push_back(AskRequest {
            prompt: prompt.clone(),
            reply,
        });
        answer.recv_timeout(ANSWER_TIMEOUT).ok().flatten()
    }))
}

fn present(request: AskRequest, cx: &mut App) {
    let mut windows = crate::windows::all(cx);
    if let Some(stack) = cx.window_stack() {
        windows.sort_by_key(|(handle, _)| {
            stack
                .iter()
                .position(|h| h.window_id() == handle.window_id())
                .unwrap_or(usize::MAX)
        });
    }
    let Some((handle, workspace)) = windows.into_iter().next() else {
        request.reply.send(None).ok();
        return;
    };
    handle
        .update(cx, |_, window, cx| {
            workspace.update(cx, |w, cx| w.show_askpass(request, window, cx));
        })
        .ok();
}

/// The open prompt: dropping it (Cancel, Escape) answers "no answer".
pub(crate) struct AskpassDialog {
    prompt: Prompt,
    input: Option<Entity<TextInput>>,
    reply: mpsc::Sender<Option<String>>,
    _subscription: Option<Subscription>,
}

impl Workspace {
    pub(crate) fn show_askpass(
        &mut self,
        request: AskRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let AskRequest { prompt, reply } = request;
        let (input, subscription) = if prompt.confirm {
            (None, None)
        } else {
            let input = cx.new(|cx| TextInput::new(window, cx).masked(true));
            input.update(cx, |input, cx| input.focus(window, cx));
            let subscription =
                cx.subscribe_in(&input, window, |this: &mut Self, _, event, window, cx| {
                    if *event == TextInputEvent::Submit {
                        this.answer_askpass(true, window, cx);
                    }
                });
            (Some(input), Some(subscription))
        };
        cx.activate(true);
        window.activate_window();
        self.dialog = Some(Dialog::Askpass(Box::new(AskpassDialog {
            prompt,
            input,
            reply,
            _subscription: subscription,
        })));
        cx.notify();
    }

    /// OK / Yes (`accept`), or Cancel / No.
    pub(crate) fn answer_askpass(
        &mut self,
        accept: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Dialog::Askpass(dialog)) = self.dialog.take() else {
            return;
        };
        let answer = match (&dialog.input, accept) {
            (_, false) => None,
            (Some(input), true) => Some(input.read(cx).text().to_string()),
            (None, true) => Some("yes".to_string()),
        };
        dialog.reply.send(answer).ok();
        self.focus_active(window, cx);
        cx.notify();
    }

    pub(in crate::workspace) fn render_askpass(
        &self,
        dialog: &AskpassDialog,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (yes, no) = if dialog.prompt.confirm {
            ("Connect", "Cancel")
        } else {
            ("OK", "Cancel")
        };
        let title = if dialog.prompt.confirm {
            "Unknown host key"
        } else {
            "SSH"
        };
        Modal::new(title)
            .width(px(560.))
            .on_dismiss(cx.listener(|this, _, window, cx| this.answer_askpass(false, window, cx)))
            .child(
                div()
                    .debug_selector(|| "askpass-prompt".into())
                    .child(Label::new(dialog.prompt.text.clone()).size(LabelSize::Small)),
            )
            .when_some(dialog.input.clone(), |modal, input| {
                modal.child(
                    div()
                        .on_action(
                            cx.listener(|this, _: &ferrum_ui::menu::Cancel, window, cx| {
                                this.answer_askpass(false, window, cx)
                            }),
                        )
                        .child(input),
                )
            })
            .footer(Button::new("askpass-cancel", no).on_click(
                cx.listener(|this, _, window, cx| this.answer_askpass(false, window, cx)),
            ))
            .footer(
                Button::new("askpass-ok", yes)
                    .style(ButtonStyle::Filled)
                    .on_click(
                        cx.listener(|this, _, window, cx| this.answer_askpass(true, window, cx)),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
impl Workspace {
    /// The open ssh prompt's text, and whether it asks for a secret.
    pub fn askpass_prompt(&self) -> Option<(String, bool)> {
        match &self.dialog {
            Some(Dialog::Askpass(dialog)) => {
                Some((dialog.prompt.text.clone(), dialog.input.is_some()))
            }
            _ => None,
        }
    }
}
