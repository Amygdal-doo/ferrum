//! The launch dialog: the task's prompt, the agent (the Agent pane's
//! choices), the branch to start from and an optional title.

use std::path::PathBuf;

use ferrum_ui::components::ContextMenu;
use ferrum_ui::prelude::*;
use ferrumagent_background::LaunchRequest;
use ferrumagent_core::session::{AgentChoice, AgentOption};

use crate::dashboard::AgentsDashboard;
use crate::model::default_repo;

pub(crate) struct LaunchDialog {
    /// `None`: no project is open.
    pub repo: Option<PathBuf>,
    pub prompt: Entity<TextInput>,
    pub title: Entity<TextInput>,
    pub base: Entity<TextInput>,
    /// `None`: the user's default agent.
    pub agent: Option<AgentChoice>,
    pub options: Vec<AgentOption>,
    pub error: Option<String>,
    pub launching: bool,
}

/// The logo of an agent key (`provider/model` or `acp:<id>`).
fn logo(choice: &AgentChoice) -> Option<ferrum_ui::AgentLogo> {
    match choice {
        AgentChoice::Native { provider, model } => {
            ferrum_ui::AgentLogo::for_provider_model(provider, model)
        }
        AgentChoice::Acp { agent } => ferrum_ui::AgentLogo::for_program(agent).or_else(|| {
            ferrum_ui::AgentLogo::for_program(agent.split(['-', ' ']).next().unwrap_or(agent))
        }),
    }
}

impl AgentsDashboard {
    /// New task: opens the launch dialog on the host's project.
    pub fn open_launch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let repo = default_repo(self.project.as_deref(), self.model.read(cx).tasks());
        let input = |placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| TextInput::new(window, cx).placeholder(placeholder))
        };
        let prompt = cx.new(|cx| {
            TextInput::new(window, cx)
                .placeholder("What should the agent do? It works on its own branch.")
                .multiline(4)
        });
        let title = input("Title (optional: from the prompt)", window, cx);
        let base = input("Base branch (default: the checked-out one)", window, cx);
        let options = repo
            .as_deref()
            .map(|r| self.model.read(cx).agent_options(r))
            .unwrap_or_default();
        if let Some(repo) = repo.clone() {
            let base = base.downgrade();
            cx.spawn(async move |_, cx| {
                let current = cx
                    .background_spawn(async move {
                        ferrumagent_background::git::base_of(&repo).map(|b| b.ref_name)
                    })
                    .await;
                if let Some(branch) = current.ok().filter(|b| b != "HEAD") {
                    base.update(cx, |input, cx| {
                        if input.is_empty() {
                            input.set_text(branch, cx);
                        }
                    })
                    .ok();
                }
            })
            .detach();
        }
        let subscription = cx.subscribe(&prompt, |this, _, event: &TextInputEvent, cx| {
            if *event == TextInputEvent::Submit {
                this.submit_launch(cx);
            }
        });
        // The dialog's inputs live as long as it does; the subscription
        // ends with the input.
        subscription.detach();
        prompt.update(cx, |p, cx| p.focus(window, cx));
        self.launch = Some(LaunchDialog {
            error: repo
                .is_none()
                .then(|| "Open a project first: tasks run in its git repository.".into()),
            repo,
            prompt,
            title,
            base,
            agent: None,
            options,
            launching: false,
        });
        cx.notify();
    }

    pub fn close_launch(&mut self, cx: &mut Context<Self>) {
        self.launch = None;
        cx.notify();
    }

    pub fn set_launch_agent(&mut self, agent: Option<AgentChoice>, cx: &mut Context<Self>) {
        if let Some(dialog) = &mut self.launch {
            dialog.agent = agent;
        }
        cx.notify();
    }

    /// Launch: queues the task and shows it.
    pub fn submit_launch(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.launch else {
            return;
        };
        if dialog.launching {
            return;
        }
        let Some(repo) = dialog.repo.clone() else {
            return;
        };
        let prompt = dialog.prompt.read(cx).text().trim().to_string();
        if prompt.is_empty() {
            dialog.error = Some("Describe the task first.".into());
            cx.notify();
            return;
        }
        let text = |input: &Entity<TextInput>| {
            Some(input.read(cx).text().trim().to_string()).filter(|t| !t.is_empty())
        };
        let request = LaunchRequest {
            repo,
            prompt,
            title: text(&dialog.title),
            agent: dialog.agent.clone(),
            base: text(&dialog.base),
        };
        dialog.launching = true;
        dialog.error = None;
        let this = cx.entity().downgrade();
        self.model.update(cx, |m, cx| {
            m.launch(
                request,
                move |result, cx| {
                    this.update(cx, |this, cx| match result {
                        Ok(task) => {
                            this.launch = None;
                            this.open_task(&task.id, cx);
                        }
                        Err(e) => {
                            if let Some(dialog) = &mut this.launch {
                                dialog.launching = false;
                                dialog.error = Some(e);
                            }
                            cx.notify();
                        }
                    })
                    .ok();
                },
                cx,
            )
        });
        cx.notify();
    }

    fn agent_menu(
        &self,
        options: Vec<AgentOption>,
        cx: &mut Context<Self>,
    ) -> impl Fn(&mut Window, &mut App) -> Option<Entity<ContextMenu>> + 'static {
        let this = cx.entity().downgrade();
        move |window, cx| {
            let this = this.clone();
            let options = options.clone();
            Some(ContextMenu::build(window, cx, move |mut menu, _, _| {
                let pick = |choice: Option<AgentChoice>| {
                    let this = this.clone();
                    move |_: &mut Window, cx: &mut App| {
                        this.update(cx, |this, cx| this.set_launch_agent(choice.clone(), cx))
                            .ok();
                    }
                };
                menu = menu.entry("Default agent", None, pick(None));
                let mut group = String::new();
                for option in options {
                    if option.group != group {
                        menu = menu.separator().header(option.group.clone());
                        group = option.group.clone();
                    }
                    if !option.enabled {
                        menu = menu.disabled_entry(option.label.clone());
                        continue;
                    }
                    menu = menu
                        .entry(
                            option.label.clone(),
                            None,
                            pick(Some(option.choice.clone())),
                        )
                        .with_logo(logo(&option.choice));
                }
                menu
            }))
        }
    }

    pub(crate) fn render_launch(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dialog = self.launch.as_ref()?;
        let colors = cx.theme().colors().clone();
        let agent_label = match &dialog.agent {
            None => "Default agent".to_string(),
            Some(choice) => dialog
                .options
                .iter()
                .find(|o| &o.choice == choice)
                .map_or_else(|| choice.key(), |o| o.label.clone()),
        };
        let field = |label: &'static str, input: AnyElement| {
            v_flex()
                .gap_0p5()
                .child(
                    Label::new(label)
                        .size(LabelSize::XSmall)
                        .color(Color::Muted),
                )
                .child(
                    div()
                        .rounded_md()
                        .border_1()
                        .border_color(colors.border_variant)
                        .px_2()
                        .py_1()
                        .child(input),
                )
        };
        let can_launch = dialog.repo.is_some() && !dialog.launching;
        let modal = Modal::new("New background task")
            .width(px(460.))
            .on_dismiss(cx.listener(|this, _, _, cx| this.close_launch(cx)))
            .child(field("Task", dialog.prompt.clone().into_any_element()))
            .child(
                v_flex()
                    .gap_0p5()
                    .child(
                        Label::new("Agent")
                            .size(LabelSize::XSmall)
                            .color(Color::Muted),
                    )
                    .child(
                        PopoverMenu::new("agents-launch-agent")
                            .trigger(
                                Button::new("agents-launch-agent-button", agent_label)
                                    .style(ButtonStyle::Outlined)
                                    .label_size(LabelSize::Small)
                                    .end_icon(
                                        Icon::new(IconName::ChevronDown).size(IconSize::XSmall),
                                    ),
                            )
                            .menu(self.agent_menu(dialog.options.clone(), cx)),
                    ),
            )
            .child(field("Base branch", dialog.base.clone().into_any_element()))
            .child(field("Title", dialog.title.clone().into_any_element()))
            .when_some(dialog.repo.clone(), |modal, repo| {
                modal.child(
                    Label::new(format!("In {}", repo.display()))
                        .size(LabelSize::XSmall)
                        .color(Color::Muted)
                        .single_line()
                        .truncate(),
                )
            })
            .when_some(dialog.error.clone(), |modal, error| {
                modal.child(
                    Label::new(error)
                        .size(LabelSize::XSmall)
                        .color(Color::Error),
                )
            })
            .footer(
                Button::new("agents-launch-cancel", "Cancel")
                    .style(ButtonStyle::Subtle)
                    .on_click(cx.listener(|this, _, _, cx| this.close_launch(cx))),
            )
            .footer(
                Button::new(
                    "agents-launch-submit",
                    if dialog.launching {
                        "Launching…"
                    } else {
                        "Launch"
                    },
                )
                .style(ButtonStyle::Filled)
                .disabled(!can_launch)
                .on_click(cx.listener(|this, _, _, cx| this.submit_launch(cx))),
            );
        Some(modal.into_any_element())
    }
}
