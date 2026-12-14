//! A task's page: its header and buttons (Stop, Resume, Retry, Apply ▾,
//! Create PR, Discard, Clean up), the permission prompts it waits on, a
//! follow-up box once it is done, and two tabs: the live log and the
//! review of its branch diff (read-only; see `diff.rs`).

use chrono::Utc;
use ferrum_ui::components::ContextMenu;
use ferrum_ui::prelude::*;
use ferrum_ui::theme::theme_settings;
use ferrumagent_background::{ApplyMode, BackgroundTask, LogEntry, LogKind, TaskStatus};
use ferrumagent_core::permissions::Decision;
use ferrumagent_core::review::LineKind;
use ferrumagent_core::thread::ThreadEvent;
use gpui::Anchor;

use crate::dashboard::{AgentsDashboard, Tab, status_mark};
use crate::{diff, format};

/// Lines of a file's diff drawn before "N more lines".
const DIFF_LINES: usize = 400;
/// Setup output lines shown per command.
const SETUP_LINES: usize = 12;

impl AgentsDashboard {
    pub(crate) fn render_detail(
        &mut self,
        id: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let (task, totals, busy, denied, permissions, has_worktree) = {
            let model = self.model.read(cx);
            let task = model.task(id).cloned().expect("a task");
            let has_worktree = task.worktree.exists();
            (
                task,
                model.totals(id),
                model.busy(id),
                model.was_denied(id),
                model.permissions(id).to_vec(),
                has_worktree,
            )
        };
        let meta = format!(
            "{} → {} · {} · {} · {}",
            task.branch,
            task.base_ref,
            format::elapsed(&task, Utc::now()),
            format::tokens(&task),
            format::totals(totals)
        );
        let header = h_flex()
            .flex_none()
            .px_2()
            .py_1()
            .gap_1p5()
            .border_b_1()
            .border_color(colors.border_variant)
            .child(
                IconButton::new("agents-back", IconName::ArrowLeft)
                    .icon_size(IconSize::Small)
                    .tooltip(Tooltip::text("All tasks"))
                    .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
            )
            .child(ferrumagent_ui::thread_logo(
                task.agent.as_deref().unwrap_or(""),
                px(18.),
                cx,
            ))
            .child(
                div().flex_1().min_w_0().child(
                    Label::new(task.title.clone())
                        .size(LabelSize::Small)
                        .single_line()
                        .truncate(),
                ),
            )
            .child(status_mark(task.status, cx))
            .child(
                Label::new(task.status.label())
                    .size(LabelSize::XSmall)
                    .color(Color::Muted),
            );
        let mut top = v_flex()
            .flex_none()
            .px_3()
            .py_2()
            .gap_2()
            .child(
                Label::new(meta)
                    .size(LabelSize::XSmall)
                    .color(Color::Muted)
                    .single_line()
                    .truncate(),
            )
            .child(self.render_actions(&task, busy, has_worktree, cx));
        if let Some(error) = task
            .error
            .clone()
            .filter(|_| task.status == TaskStatus::Failed)
        {
            top = top.child(
                Label::new(error)
                    .size(LabelSize::XSmall)
                    .color(Color::Error),
            );
        }
        if let Some(url) = task.pr_url.clone() {
            top = top.child(
                Button::new("agents-pr-link", url.clone())
                    .style(ButtonStyle::Transparent)
                    .label_size(LabelSize::XSmall)
                    .color(Color::Accent)
                    .end_icon(Icon::new(IconName::ArrowUpRight).size(IconSize::XSmall))
                    .on_click(move |_, _, cx| cx.open_url(&url)),
            );
        }
        for (i, request) in permissions.iter().enumerate() {
            let request_id = request.id;
            top = top.child(
                v_flex()
                    .p_2()
                    .gap_1()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().status().warning)
                    .child(
                        Label::new(ferrumagent_core::status::permission_summary(request))
                            .size(LabelSize::Small),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .child(div().flex_1())
                            .child(
                                Button::new(("agents-deny", i), "Deny")
                                    .style(ButtonStyle::Subtle)
                                    .label_size(LabelSize::XSmall)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.respond(request_id, Decision::Deny, cx)
                                    })),
                            )
                            .child(
                                Button::new(("agents-allow", i), "Allow")
                                    .style(ButtonStyle::Filled)
                                    .label_size(LabelSize::XSmall)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.respond(request_id, Decision::AllowOnce, cx)
                                    })),
                            ),
                    ),
            );
        }
        if task.status == TaskStatus::Done && busy.is_none() {
            top = top.child(self.render_follow_up(denied, cx));
        }
        let tabs = h_flex()
            .flex_none()
            .px_2()
            .gap_1()
            .border_b_1()
            .border_color(colors.border_variant)
            .child(
                Button::new("agents-tab-log", "Log")
                    .style(ButtonStyle::Subtle)
                    .label_size(LabelSize::XSmall)
                    .toggle_state(self.tab == Tab::Log)
                    .on_click(cx.listener(|this, _, _, cx| this.set_tab(Tab::Log, cx))),
            )
            .child(
                Button::new(
                    "agents-tab-review",
                    format!("Review {}", format::totals(totals)),
                )
                .style(ButtonStyle::Subtle)
                .label_size(LabelSize::XSmall)
                .toggle_state(self.tab == Tab::Review)
                .on_click(cx.listener(|this, _, _, cx| this.set_tab(Tab::Review, cx))),
            );
        let content = match self.tab {
            Tab::Log => self.render_log(&task, cx),
            Tab::Review => self.render_review(&task, cx),
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .child(header)
            .child(top)
            .child(tabs)
            .child(content)
            .into_any_element()
    }

    fn render_actions(
        &self,
        task: &BackgroundTask,
        busy: Option<&'static str>,
        has_worktree: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let status = task.status;
        let button = |id: &'static str, label: &'static str, icon: IconName| {
            Button::new(id, label)
                .style(ButtonStyle::Outlined)
                .label_size(LabelSize::XSmall)
                .start_icon(Icon::new(icon).size(IconSize::XSmall))
                .disabled(busy.is_some())
        };
        let mut row = h_flex().gap_1().flex_wrap();
        if let Some(busy) = busy {
            return row
                .child(Label::new(busy).size(LabelSize::XSmall).color(Color::Muted))
                .into_any_element();
        }
        if status.is_active() || status == TaskStatus::Queued {
            row = row.child(
                button("agents-stop", "Stop", IconName::Stop)
                    .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
            );
        }
        if status.can_resume() {
            row = row.child(
                button("agents-resume", "Resume", IconName::PlayFilled)
                    .on_click(cx.listener(|this, _, _, cx| this.resume(cx))),
            );
        }
        if status.can_retry() {
            row = row.child(
                button("agents-retry", "Retry", IconName::RotateCw)
                    .tooltip(Tooltip::text("Start over from the base commit"))
                    .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
            );
        }
        if status == TaskStatus::Done {
            let this = cx.entity().downgrade();
            row = row
                .child(
                    PopoverMenu::new("agents-apply-menu")
                        .trigger(
                            Button::new("agents-apply", "Apply")
                                .style(ButtonStyle::Filled)
                                .label_size(LabelSize::XSmall)
                                .start_icon(Icon::new(IconName::GitMerge).size(IconSize::XSmall))
                                .end_icon(Icon::new(IconName::ChevronDown).size(IconSize::XSmall)),
                        )
                        .anchor(Anchor::TopLeft)
                        .menu(move |window, cx| {
                            let this = this.clone();
                            Some(ContextMenu::build(window, cx, move |mut menu, _, _| {
                                for (label, mode) in [
                                    ("Merge (merge commit)", ApplyMode::Merge),
                                    ("Squash into one commit", ApplyMode::Squash),
                                    ("Cherry-pick the commits", ApplyMode::CherryPick),
                                ] {
                                    let this = this.clone();
                                    menu = menu.entry(label, None, move |_, cx| {
                                        this.update(cx, |this, cx| this.apply(mode, cx)).ok();
                                    });
                                }
                                menu
                            }))
                        }),
                )
                .child(
                    button("agents-create-pr", "Create PR", IconName::GitBranch)
                        .tooltip(Tooltip::text(
                            "Push the branch to origin and open a pull request",
                        ))
                        .on_click(cx.listener(|this, _, _, cx| this.create_pr(cx))),
                );
        }
        if status == TaskStatus::Applied && has_worktree {
            row = row.child(
                button("agents-clean-up", "Clean up worktree", IconName::Trash)
                    .on_click(cx.listener(|this, _, _, cx| this.clean_up(cx))),
            );
        }
        if matches!(status, TaskStatus::Applied | TaskStatus::Discarded) {
            row = row.child(
                button("agents-forget", "Remove from list", IconName::Close)
                    .on_click(cx.listener(|this, _, _, cx| this.forget(cx))),
            );
        }
        if !status.is_active() && !matches!(status, TaskStatus::Queued | TaskStatus::Discarded) {
            row = row.child(
                button("agents-discard", "Discard", IconName::Trash)
                    .color(Color::Error)
                    .on_click(cx.listener(|this, _, _, cx| this.ask_discard(cx))),
            );
        }
        row.into_any_element()
    }

    fn render_follow_up(&self, denied: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme().colors();
        let hint = if denied {
            "You denied a permission, so the agent stopped. Send a follow-up to carry on."
        } else {
            "Ask for more in the same thread and worktree."
        };
        v_flex()
            .gap_1()
            .child(Label::new(hint).size(LabelSize::XSmall).color(Color::Muted))
            .child(
                div()
                    .rounded_md()
                    .border_1()
                    .border_color(colors.border_variant)
                    .px_2()
                    .py_1()
                    .child(self.follow_up.clone()),
            )
            .child(
                h_flex().child(div().flex_1()).child(
                    Button::new("agents-send-follow-up", "Send follow-up")
                        .style(ButtonStyle::Filled)
                        .label_size(LabelSize::XSmall)
                        .on_click(cx.listener(|this, _, _, cx| this.send_follow_up(cx))),
                ),
            )
    }

    fn render_log(&mut self, task: &BackgroundTask, cx: &mut Context<Self>) -> AnyElement {
        let (entries, streaming) = self.model.update(cx, |m, _| {
            (
                m.log(&task.id).to_vec(),
                m.streaming(&task.id).map(str::to_string),
            )
        });
        let mono = theme_settings(cx).buffer_font.family.clone();
        let mut list = v_flex()
            .id("agents-log")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_3()
            .py_2()
            .gap_1p5();
        if entries.is_empty() && streaming.is_none() {
            list = list.child(
                Label::new("Nothing yet.")
                    .size(LabelSize::XSmall)
                    .color(Color::Muted),
            );
        }
        for (i, entry) in entries.iter().enumerate() {
            if let Some(element) = log_line(i, entry, &mono, cx) {
                list = list.child(element);
            }
        }
        if let Some(text) = streaming {
            list = list.child(ferrum_ui::markdown::render("agents-streaming", &text, cx));
        }
        list.into_any_element()
    }

    fn render_review(&self, task: &BackgroundTask, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let mono = theme_settings(cx).buffer_font.family.clone();
        let list = v_flex()
            .id("agents-review")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_2()
            .py_2()
            .gap_2();
        let files = match self.model.read(cx).diff(&task.id) {
            None => {
                return list
                    .child(
                        Label::new("Reading the diff…")
                            .size(LabelSize::XSmall)
                            .color(Color::Muted),
                    )
                    .into_any_element();
            }
            Some(Err(e)) => {
                return list
                    .child(
                        Label::new(e.clone())
                            .size(LabelSize::XSmall)
                            .color(Color::Error),
                    )
                    .into_any_element();
            }
            Some(Ok(d)) => diff::parse(&d.patch),
        };
        if files.is_empty() {
            return list
                .child(
                    Label::new("No changes on this branch.")
                        .size(LabelSize::XSmall)
                        .color(Color::Muted),
                )
                .into_any_element();
        }
        let status = cx.theme().status().clone();
        list.children(files.into_iter().enumerate().map(|(f, file)| {
            let mut shown = 0;
            let mut lines = v_flex()
                .id(("agents-diff-lines", f))
                .overflow_x_scroll()
                .font_family(mono.clone())
                .text_xs();
            for hunk in &file.hunks {
                lines = lines.child(
                    div()
                        .px_1()
                        .text_color(colors.text_muted)
                        .bg(colors.surface_background)
                        .child(hunk.header.clone()),
                );
                for (kind, text) in &hunk.lines {
                    if shown >= DIFF_LINES {
                        break;
                    }
                    shown += 1;
                    let (sign, bg) = match kind {
                        LineKind::Added => ("+", Some(status.created.opacity(0.15))),
                        LineKind::Removed => ("-", Some(status.deleted.opacity(0.15))),
                        LineKind::Context => (" ", None),
                    };
                    lines = lines.child(
                        div()
                            .px_1()
                            .whitespace_nowrap()
                            .when_some(bg, |d, bg| d.bg(bg))
                            .child(format!("{sign} {text}")),
                    );
                }
            }
            let total: usize = file.hunks.iter().map(|h| h.lines.len()).sum();
            v_flex()
                .rounded_sm()
                .border_1()
                .border_color(colors.border_variant)
                .bg(colors.editor_background)
                .overflow_hidden()
                .child(
                    h_flex()
                        .px_2()
                        .py_0p5()
                        .gap_1()
                        .border_b_1()
                        .border_color(colors.border_variant)
                        .child(
                            div().flex_1().min_w_0().child(
                                Label::new(file.path.clone())
                                    .size(LabelSize::XSmall)
                                    .single_line()
                                    .truncate(),
                            ),
                        )
                        .child(
                            Label::new(format!("+{}", file.additions))
                                .size(LabelSize::XSmall)
                                .color(Color::Created),
                        )
                        .child(
                            Label::new(format!("−{}", file.deletions))
                                .size(LabelSize::XSmall)
                                .color(Color::Deleted),
                        ),
                )
                .when(file.binary, |this| {
                    this.child(
                        div().px_2().py_1().child(
                            Label::new("Binary file")
                                .size(LabelSize::XSmall)
                                .color(Color::Muted),
                        ),
                    )
                })
                .child(lines)
                .when(total > shown, |this| {
                    this.child(
                        div().px_2().py_0p5().child(
                            Label::new(format!("{} more lines", total - shown))
                                .size(LabelSize::XSmall)
                                .color(Color::Muted),
                        ),
                    )
                })
        }))
        .into_any_element()
    }

    pub(crate) fn render_confirm_discard(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = self.confirm_discard.as_ref()?;
        let task = self.model.read(cx).task(id)?.clone();
        Some(
            Modal::new("Discard this task?")
                .width(px(380.))
                .on_dismiss(cx.listener(|this, _, _, cx| this.cancel_discard(cx)))
                .child(
                    Label::new(format!(
                        "Deletes the worktree and the branch {}. Changes not applied anywhere are lost.",
                        task.branch
                    ))
                    .size(LabelSize::Small),
                )
                .footer(
                    Button::new("agents-discard-cancel", "Cancel")
                        .style(ButtonStyle::Subtle)
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_discard(cx))),
                )
                .footer(
                    Button::new("agents-discard-confirm", "Discard")
                        .style(ButtonStyle::Tinted(ferrum_ui::components::TintColor::Error))
                        .on_click(cx.listener(|this, _, _, cx| this.confirm_discard(cx))),
                )
                .into_any_element(),
        )
    }
}

/// One log line, or `None` for events the log leaves out.
fn log_line(i: usize, entry: &LogEntry, mono: &SharedString, cx: &App) -> Option<AnyElement> {
    let muted = |text: String| {
        Label::new(text)
            .size(LabelSize::XSmall)
            .color(Color::Muted)
            .into_any_element()
    };
    let error = |text: String| {
        Label::new(text)
            .size(LabelSize::XSmall)
            .color(Color::Error)
            .into_any_element()
    };
    Some(match &entry.kind {
        LogKind::Status { status } => muted(format!("● {}", status.label())),
        LogKind::Setup {
            command,
            exit_code,
            output,
        } => {
            let tail: Vec<&str> = output.lines().rev().take(SETUP_LINES).collect();
            let tail: Vec<&str> = tail.into_iter().rev().collect();
            v_flex()
                .child(muted(format!(
                    "$ {command}  ({})",
                    exit_code.map_or("did not finish".into(), |c| format!("exit {c}"))
                )))
                .when(!tail.is_empty(), |this| {
                    this.child(
                        div()
                            .font_family(mono.clone())
                            .text_xs()
                            .text_color(cx.theme().colors().text_muted)
                            .child(tail.join("\n")),
                    )
                })
                .into_any_element()
        }
        LogKind::Text { text } => ferrum_ui::markdown::render(format!("agents-log-{i}"), text, cx),
        LogKind::Thinking { text } => muted(ferrumagent_core::status::one_line(text, 120)),
        LogKind::Thread { event } => match event {
            ThreadEvent::ToolCallStarted(call) => Label::new(format!("▸ {}", call.title))
                .size(LabelSize::XSmall)
                .into_any_element(),
            ThreadEvent::ToolCallUpdated {
                is_error: Some(true),
                output,
                ..
            } => error(ferrumagent_core::status::one_line(
                output.as_deref().unwrap_or("The tool failed."),
                160,
            )),
            ThreadEvent::Error(e) => error(e.clone()),
            ThreadEvent::PlanEntries(entries) => v_flex()
                .children(entries.iter().map(|e| {
                    let mark = match e.status.as_str() {
                        "completed" => "☑",
                        "in_progress" => "▣",
                        _ => "☐",
                    };
                    muted(format!("{mark} {}", e.content))
                }))
                .into_any_element(),
            _ => return None,
        },
        LogKind::Permission { request, allowed } => {
            let summary = ferrumagent_core::status::permission_summary(request);
            match allowed {
                Some(true) => muted(format!("Allowed: {summary}")),
                Some(false) => muted(format!("Denied: {summary}")),
                None => Label::new(format!("Waiting for you: {summary}"))
                    .size(LabelSize::XSmall)
                    .color(Color::Warning)
                    .into_any_element(),
            }
        }
        LogKind::Commit { sha } => muted(format!("Committed {}", sha.get(..8).unwrap_or(sha))),
        LogKind::Notice { message } => muted(message.clone()),
        LogKind::Error { message } => error(message.clone()),
    })
}
