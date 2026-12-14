//! [`AgentsDashboard`]: the list of background tasks in sections by
//! status, and one task's page (see `detail.rs`) in its place when the
//! user opens it. Every button calls a method here, which hands the work
//! to the [`BackgroundAgents`] model.

use std::path::PathBuf;

use chrono::Utc;
use ferrum_ui::prelude::*;
use ferrumagent_background::{ApplyMode, BackgroundTask, TaskStatus};
use ferrumagent_core::permissions::Decision;
use gpui::{Animation, AnimationExt, Transformation, percentage};

use crate::format;
use crate::launch::LaunchDialog;
use crate::model::{AgentsEvent, BackgroundAgents};

/// What the dashboard asks of its host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DashboardEvent {
    /// A notification about a task was clicked: show the dashboard.
    Reveal,
}

/// The task page's tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Log,
    Review,
}

pub struct AgentsDashboard {
    pub(crate) model: Entity<BackgroundAgents>,
    /// Where new tasks run (the host's project).
    pub(crate) project: Option<PathBuf>,
    pub(crate) selected: Option<String>,
    pub(crate) tab: Tab,
    pub(crate) launch: Option<LaunchDialog>,
    /// The task Discard waits to be confirmed for.
    pub(crate) confirm_discard: Option<String>,
    pub(crate) follow_up: Entity<TextInput>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DashboardEvent> for AgentsDashboard {}

impl Focusable for AgentsDashboard {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl AgentsDashboard {
    pub fn new(
        model: Entity<BackgroundAgents>,
        project: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let follow_up = cx.new(|cx| {
            TextInput::new(window, cx)
                .placeholder("Tell the agent what to do next…")
                .multiline(2)
        });
        let subscriptions = vec![
            cx.observe(&model, |_, _, cx| cx.notify()),
            cx.subscribe(&model, |this, _, event: &AgentsEvent, cx| match event {
                AgentsEvent::OpenTask(id) => {
                    this.open_task(id, cx);
                    cx.emit(DashboardEvent::Reveal);
                }
            }),
            cx.subscribe(&follow_up, |this, _, event: &TextInputEvent, cx| {
                if *event == TextInputEvent::Submit {
                    this.send_follow_up(cx);
                }
            }),
        ];
        Self {
            model,
            project,
            selected: None,
            tab: Tab::Log,
            launch: None,
            confirm_discard: None,
            follow_up,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    pub fn model(&self) -> &Entity<BackgroundAgents> {
        &self.model
    }

    /// The host opened another project: new tasks launch there.
    pub fn set_project(&mut self, project: Option<PathBuf>, cx: &mut Context<Self>) {
        self.project = project;
        cx.notify();
    }

    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    pub fn tab(&self) -> Tab {
        self.tab
    }

    /// Whether the launch dialog is open.
    pub fn launch_open(&self) -> bool {
        self.launch.is_some()
    }

    pub fn project(&self) -> Option<&std::path::Path> {
        self.project.as_deref()
    }

    pub fn open_task(&mut self, id: &str, cx: &mut Context<Self>) {
        self.selected = Some(id.to_string());
        self.tab = Tab::Log;
        self.model.update(cx, |m, cx| {
            m.log(id);
            m.refresh_diff(id, cx);
        });
        cx.notify();
    }

    pub fn back(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        self.confirm_discard = None;
        cx.notify();
    }

    pub fn set_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        cx.notify();
    }

    fn with_selected(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut BackgroundAgents, &str, &mut Context<BackgroundAgents>),
    ) {
        if let Some(id) = self.selected.clone() {
            self.model.update(cx, |m, cx| f(m, &id, cx));
        }
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        self.with_selected(cx, |m, id, cx| m.stop(id, cx));
    }

    pub fn resume(&mut self, cx: &mut Context<Self>) {
        self.with_selected(cx, |m, id, cx| m.resume(id, cx));
    }

    pub fn retry(&mut self, cx: &mut Context<Self>) {
        self.with_selected(cx, |m, id, cx| m.retry(id, cx));
    }

    pub fn apply(&mut self, mode: ApplyMode, cx: &mut Context<Self>) {
        self.with_selected(cx, |m, id, cx| m.apply(id, mode, cx));
    }

    /// The Create PR button: the only way a pull request is opened.
    pub fn create_pr(&mut self, cx: &mut Context<Self>) {
        self.with_selected(cx, |m, id, cx| m.create_pr(id, cx));
    }

    /// The Discard button: asks first.
    pub fn ask_discard(&mut self, cx: &mut Context<Self>) {
        self.confirm_discard = self.selected.clone();
        cx.notify();
    }

    pub fn cancel_discard(&mut self, cx: &mut Context<Self>) {
        self.confirm_discard = None;
        cx.notify();
    }

    pub fn confirm_discard(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.confirm_discard.take() {
            self.model.update(cx, |m, cx| m.discard(&id, cx));
        }
        cx.notify();
    }

    pub fn clean_up(&mut self, cx: &mut Context<Self>) {
        self.with_selected(cx, |m, id, cx| m.clean_up(id, cx));
    }

    pub fn forget(&mut self, cx: &mut Context<Self>) {
        self.with_selected(cx, |m, id, cx| m.forget(id, cx));
        self.back(cx);
    }

    pub fn respond(&mut self, request: u64, decision: Decision, cx: &mut Context<Self>) {
        self.with_selected(cx, |m, id, cx| m.respond(id, request, decision, cx));
    }

    /// Send follow-up: continues the task with the text typed.
    pub fn send_follow_up(&mut self, cx: &mut Context<Self>) {
        let text = self.follow_up.read(cx).text().trim().to_string();
        let Some(id) = self.selected.clone() else {
            return;
        };
        if text.is_empty() {
            return;
        }
        let sent = self.model.update(cx, |m, cx| m.follow_up(&id, &text, cx));
        if sent {
            self.follow_up
                .update(cx, |input, cx| input.set_text("", cx));
        }
    }

    // ----- Rendering ------------------------------------------------------

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let model = self.model.read(cx);
        let groups = model.groups();
        if groups.is_empty() {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .p_4()
                .child(empty_state(
                    "No background agents",
                    "Launch a task: an agent works on it in its own git worktree and branch while you keep working.",
                ))
                .into_any_element();
        }
        let now = Utc::now();
        let mut list = v_flex()
            .id("agents-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .pb_2();
        for (status, tasks) in groups {
            list = list.child(h_flex().pt_2().child(section_header(format!(
                "{} · {}",
                status.label(),
                tasks.len()
            ))));
            for task in tasks {
                list = list.child(self.render_row(task, model.totals(&task.id), now, cx));
            }
        }
        list.into_any_element()
    }

    fn render_row(
        &self,
        task: &BackgroundTask,
        totals: Option<(usize, usize)>,
        now: chrono::DateTime<Utc>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = cx.theme().colors();
        let id = task.id.clone();
        let meta = format!(
            "{} · {} · {}",
            format::elapsed(task, now),
            format::tokens(task),
            format::totals(totals)
        );
        h_flex()
            .id(gpui::ElementId::Name(
                format!("agents-row-{}", task.id).into(),
            ))
            .mx_1()
            .px_2()
            .py_1()
            .gap_2()
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(colors.ghost_element_hover))
            .on_click(cx.listener(move |this, _, _, cx| this.open_task(&id, cx)))
            .child(ferrumagent_ui::thread_logo(
                task.agent.as_deref().unwrap_or(""),
                px(18.),
                cx,
            ))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        Label::new(task.title.clone())
                            .size(LabelSize::Small)
                            .single_line()
                            .truncate(),
                    )
                    .child(
                        Label::new(meta)
                            .size(LabelSize::XSmall)
                            .color(Color::Muted)
                            .single_line(),
                    ),
            )
            .child(status_mark(task.status, cx))
    }
}

/// The right-hand mark of a row: a spinner while working, ⚠ when it needs
/// the user, a dot otherwise (blue done, red failed, grey the rest).
pub(crate) fn status_mark(status: TaskStatus, cx: &App) -> AnyElement {
    let dot = |color: gpui::Hsla| div().flex_none().size(px(7.)).rounded_full().bg(color);
    match status {
        TaskStatus::NeedsInput => Icon::new(IconName::Warning)
            .size(IconSize::XSmall)
            .color(Color::Warning)
            .into_any_element(),
        TaskStatus::Running | TaskStatus::SettingUp => Icon::new(IconName::LoadCircle)
            .size(IconSize::XSmall)
            .color(Color::Accent)
            .with_animation(
                "agents-working",
                Animation::new(std::time::Duration::from_secs(1)).repeat(),
                |icon, delta| icon.transform(Transformation::rotate(percentage(delta))),
            )
            .into_any_element(),
        TaskStatus::Done => dot(Color::Accent.color(cx)).into_any_element(),
        TaskStatus::Failed => dot(Color::Error.color(cx)).into_any_element(),
        TaskStatus::Applied => dot(Color::Success.color(cx)).into_any_element(),
        _ => dot(Color::Muted.color(cx)).into_any_element(),
    }
}

impl Render for AgentsDashboard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors().clone();
        let selected = self
            .selected
            .clone()
            .filter(|id| self.model.read(cx).task(id).is_some());
        let body = match &selected {
            Some(id) => self.render_detail(id, window, cx),
            None => self.render_list(cx),
        };
        let header = (selected.is_none()).then(|| {
            let active = self
                .model
                .read(cx)
                .tasks()
                .iter()
                .filter(|t| t.status.is_active())
                .count();
            h_flex()
                .flex_none()
                .px_2()
                .py_1()
                .gap_1()
                .border_b_1()
                .border_color(colors.border_variant)
                .child(
                    Icon::new(IconName::Bot)
                        .size(IconSize::Small)
                        .color(Color::Muted),
                )
                .child(Label::new("Background agents").size(LabelSize::Small))
                .when(active > 0, |row| {
                    row.child(
                        Label::new(format!("{active} running"))
                            .size(LabelSize::XSmall)
                            .color(Color::Muted),
                    )
                })
                .child(div().flex_1())
                .child(
                    Button::new("agents-new", "New task")
                        .style(ButtonStyle::Filled)
                        .label_size(LabelSize::XSmall)
                        .start_icon(Icon::new(IconName::Plus).size(IconSize::XSmall))
                        .on_click(cx.listener(|this, _, window, cx| this.open_launch(window, cx))),
                )
        });
        let notice = self.model.read(cx).notice().cloned().map(|notice| {
            let model = self.model.downgrade();
            render_notice(
                &notice,
                move |_, _, cx| {
                    model.update(cx, |m, cx| m.dismiss_notice(cx)).ok();
                },
                cx,
            )
        });
        let dialog = self.render_launch(cx);
        let confirm = self.render_confirm_discard(cx);
        v_flex()
            .id("agents-dashboard")
            .track_focus(&self.focus)
            .key_context("FerrumAgents")
            .relative()
            .size_full()
            .bg(colors.panel_background)
            .text_color(colors.text)
            .font_ui(cx)
            .children(header)
            .child(body)
            .children(notice)
            .children(dialog)
            .children(confirm)
    }
}
