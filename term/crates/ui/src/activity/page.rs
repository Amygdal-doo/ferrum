//! How the Activity page looks: cards for CPU, memory, disks and network,
//! a table of the terminals, then the agents' usage for the chosen period.

use ferrum_ui::components::{
    Clickable, Color, Icon, IconName, IconSize, Label, LabelCommon, LabelSize, StyledTypography,
    h_flex, v_flex,
};
use ferrum_ui::theme::ActiveTheme;
use gpui::{AnyElement, App, Context, Div, Hsla, IntoElement, div, prelude::*, px, rgb};

use super::report::{Period, Report, bytes, short};
use super::system::{Snapshot, uptime};
use super::usage::{Limit, Tool};
use crate::view::TermView;

fn tool_color(tool: Tool) -> Hsla {
    rgb(match tool {
        Tool::Claude => 0xd97757,
        Tool::Codex => 0x10a37f,
        Tool::Gemini => 0x4f8df5,
        Tool::OpenCode => 0xa78bfa,
    })
    .into()
}

/// Green below half, then yellow, then red.
fn load_color(fraction: f32) -> Hsla {
    rgb(match fraction {
        f if f < 0.5 => 0x4ade80,
        f if f < 0.8 => 0xfacc15,
        _ => 0xf87171,
    })
    .into()
}

fn bar(fraction: f32, color: Hsla, cx: &App) -> Div {
    div()
        .h(px(6.))
        .w_full()
        .rounded_full()
        .bg(cx.theme().colors().element_background)
        .child(
            div()
                .h_full()
                .rounded_full()
                .bg(color)
                .w(gpui::relative(fraction.clamp(0., 1.))),
        )
}

fn card(title: &'static str, icon: IconName, cx: &App) -> Div {
    let colors = cx.theme().colors();
    v_flex()
        .flex_1()
        .min_w(px(240.))
        .gap_2()
        .p_3()
        .rounded_lg()
        .border_1()
        .border_color(colors.border_variant)
        .bg(colors.surface_background)
        .child(
            h_flex()
                .gap_1p5()
                .child(Icon::new(icon).size(IconSize::Small).color(Color::Muted))
                .child(Label::new(title).size(LabelSize::Small).color(Color::Muted)),
        )
}

fn row(left: impl Into<gpui::SharedString>, right: impl Into<gpui::SharedString>) -> Div {
    h_flex()
        .justify_between()
        .gap_2()
        .child(Label::new(left).size(LabelSize::Small))
        .child(Label::new(right).size(LabelSize::Small).color(Color::Muted))
}

fn big(text: impl Into<gpui::SharedString>) -> impl IntoElement {
    div()
        .text_size(px(26.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(text.into())
}

fn section(title: &'static str) -> impl IntoElement {
    div()
        .pt_3()
        .child(Label::new(title).weight(gpui::FontWeight::SEMIBOLD))
}

fn cpu_card(s: &Snapshot, cx: &App) -> Div {
    let history = h_flex()
        .h(px(40.))
        .items_end()
        .gap(px(1.))
        .children(s.history.iter().map(|v| {
            div()
                .flex_1()
                .h(gpui::relative((v / 100.).clamp(0.02, 1.)))
                .bg(load_color(v / 100.))
                .rounded_t(px(1.))
        }));
    let cores =
        div()
            .grid()
            .grid_cols(2)
            .gap_x_4()
            .gap_y_1()
            .children(s.cores.iter().enumerate().map(|(i, v)| {
                h_flex()
                    .gap_2()
                    .child(
                        div().w(px(28.)).child(
                            Label::new(format!("C{i}"))
                                .size(LabelSize::XSmall)
                                .color(Color::Muted),
                        ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .child(bar(v / 100., load_color(v / 100.), cx)),
                    )
                    .child(
                        div()
                            .w(px(34.))
                            .child(Label::new(format!("{v:.0}%")).size(LabelSize::XSmall)),
                    )
            }));
    card("CPU", IconName::Cpu, cx)
        .child(
            h_flex()
                .justify_between()
                .items_end()
                .child(big(format!("{:.0}%", s.cpu)))
                .child(
                    Label::new(match s.cpu_ghz {
                        0. => s.cpu_name.clone(),
                        ghz => format!("{}  {ghz:.1} GHz", s.cpu_name),
                    })
                    .size(LabelSize::XSmall)
                    .color(Color::Muted),
                ),
        )
        .child(history)
        .child(cores)
        .child(row(
            format!("Load {:.2} {:.2} {:.2}", s.load[0], s.load[1], s.load[2]),
            format!("up {}", uptime(s.uptime_secs)),
        ))
}

fn memory_card(s: &Snapshot, cx: &App) -> Div {
    let used = s.memory_used as f32 / s.memory_total.max(1) as f32;
    let mut card = card("Memory", IconName::Layers, cx)
        .child(big(format!("{:.0}%", used * 100.)))
        .child(bar(used, load_color(used), cx))
        .child(row(
            format!("Used {}", bytes(s.memory_used)),
            format!("of {}", bytes(s.memory_total)),
        ))
        .child(row(
            "Available",
            bytes(s.memory_total.saturating_sub(s.memory_used)),
        ));
    if s.swap_total > 0 {
        let swap = s.swap_used as f32 / s.swap_total as f32;
        card = card
            .child(row(
                "Swap",
                format!("{} of {}", bytes(s.swap_used), bytes(s.swap_total)),
            ))
            .child(bar(swap, load_color(swap), cx));
    }
    card
}

fn disks_card(s: &Snapshot, cx: &App) -> Div {
    card("Disks & network", IconName::HardDrive, cx)
        .children(s.disks.iter().map(|(mount, used, total)| {
            let fraction = *used as f32 / (*total).max(1) as f32;
            v_flex()
                .gap_1()
                .child(row(
                    mount.clone(),
                    format!("{} free of {}", bytes(total - used), bytes(*total)),
                ))
                .child(bar(fraction, load_color(fraction), cx))
        }))
        .child(row("↓ Received", format!("{}/s", bytes(s.received))))
        .child(row("↑ Sent", format!("{}/s", bytes(s.sent))))
}

impl TermView {
    fn terminals_table(&self, s: &Snapshot, cx: &App) -> Div {
        let colors = cx.theme().colors();
        let mut table = v_flex()
            .rounded_lg()
            .border_1()
            .border_color(colors.border_variant)
            .bg(colors.surface_background);
        let header = |a: &'static str, b: &'static str, c: &'static str, d: &'static str| {
            h_flex()
                .px_3()
                .py_1p5()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Label::new(a).size(LabelSize::XSmall).color(Color::Muted)),
                )
                .child(
                    div()
                        .w(px(140.))
                        .child(Label::new(b).size(LabelSize::XSmall).color(Color::Muted)),
                )
                .child(
                    div()
                        .w(px(70.))
                        .child(Label::new(c).size(LabelSize::XSmall).color(Color::Muted)),
                )
                .child(
                    div()
                        .w(px(80.))
                        .child(Label::new(d).size(LabelSize::XSmall).color(Color::Muted)),
                )
        };
        table = table.child(header("Terminal", "Busiest program", "CPU", "Memory"));
        for session in &self.app.sessions {
            for w in &session.windows {
                for b in &w.blocks {
                    let Some(pid) = b.pid else { continue };
                    let (cpu, memory) = s.trees.get(&pid).copied().unwrap_or_default();
                    let program = s.busiest.get(&pid).cloned().unwrap_or_else(|| "—".into());
                    table = table.child(
                        h_flex()
                            .px_3()
                            .py_1()
                            .gap_2()
                            .border_t_1()
                            .border_color(colors.border_variant)
                            .child(
                                div().flex_1().min_w_0().truncate().child(
                                    Label::new(crate::sidebar::model::agent_title(w, b))
                                        .size(LabelSize::Small),
                                ),
                            )
                            .child(
                                div().w(px(140.)).truncate().child(
                                    Label::new(program)
                                        .size(LabelSize::Small)
                                        .color(Color::Muted),
                                ),
                            )
                            .child(
                                div()
                                    .w(px(70.))
                                    .child(Label::new(format!("{cpu:.0}%")).size(LabelSize::Small)),
                            )
                            .child(
                                div()
                                    .w(px(80.))
                                    .child(Label::new(bytes(memory)).size(LabelSize::Small)),
                            ),
                    );
                }
            }
        }
        table
    }

    fn period_picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors().clone();
        h_flex()
            .gap_0p5()
            .p_0p5()
            .rounded_md()
            .bg(colors.element_background)
            .children(Period::ALL.into_iter().map(|period| {
                let active = self.activity.period == period;
                div()
                    .id(period.label())
                    .px_2()
                    .py_0p5()
                    .rounded_sm()
                    .cursor_pointer()
                    .text_size(px(12.))
                    .when(active, |d| d.bg(colors.elevated_surface_background))
                    .text_color(if active {
                        colors.text
                    } else {
                        colors.text_muted
                    })
                    .child(period.label())
                    .on_click(
                        cx.listener(move |view, _, _, cx| view.set_activity_period(period, cx)),
                    )
            }))
    }

    pub(crate) fn render_activity(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.activity.shown {
            return None;
        }
        let colors = cx.theme().colors().clone();
        let mut page = v_flex()
            .id("activity-page")
            .absolute()
            .inset_0()
            .occlude()
            .overflow_y_scroll()
            .bg(colors.editor_background)
            .p_4()
            .gap_3()
            .font_ui(cx)
            .child(
                h_flex()
                    .gap_2()
                    .child(Icon::new(IconName::Activity).color(Color::Accent))
                    .child(Label::new("Activity").weight(gpui::FontWeight::SEMIBOLD))
                    .child(div().flex_1())
                    .child(
                        ferrum_ui::components::IconButton::new("close-activity", IconName::Close)
                            .on_click(cx.listener(|view, _, _, cx| view.toggle_activity(cx))),
                    ),
            );
        page = page.child(
            h_flex()
                .justify_between()
                .child(Label::new("AI usage").weight(gpui::FontWeight::SEMIBOLD))
                .child(self.period_picker(cx)),
        );
        page = match &self.activity.report {
            Some(report) => page.child(self.usage(report, cx)),
            None => page.child(
                Label::new("Reading the agents' logs…")
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            ),
        };
        match &self.activity.snapshot {
            Some(s) => {
                page = page
                    .child(section("Machine"))
                    .child(
                        h_flex()
                            .flex_wrap()
                            .items_start()
                            .gap_3()
                            .child(cpu_card(s, cx))
                            .child(memory_card(s, cx))
                            .child(disks_card(s, cx)),
                    )
                    .child(section("Terminals"))
                    .child(self.terminals_table(s, cx));
            }
            None => page = page.child(Label::new("Reading the machine…").color(Color::Muted)),
        }
        Some(page.into_any_element())
    }

    fn usage(&self, report: &Report, cx: &App) -> Div {
        let colors = cx.theme().colors();
        let limits = self
            .activity
            .scan
            .as_ref()
            .and_then(|s| s.codex_limits.clone());
        // Tools without usage in the period: one muted line, not empty cards.
        let (used, idle): (Vec<Tool>, Vec<Tool>) = Tool::ALL
            .into_iter()
            .partition(|t| report.tools.contains_key(t));
        let idle = (!idle.is_empty()).then(|| {
            h_flex()
                .gap_2()
                .children(
                    idle.iter()
                        .map(|tool| ferrum_ui::agent_logo(tool.logo(), px(14.), cx)),
                )
                .child(
                    Label::new(format!(
                        "{}: no usage {}",
                        idle.iter().map(|t| t.name()).collect::<Vec<_>>().join(", "),
                        match self.activity.period {
                            Period::Today => "today".to_owned(),
                            period => format!("in {}", period.label()),
                        }
                    ))
                    .size(LabelSize::Small)
                    .color(Color::Muted),
                )
        });
        let tools = h_flex()
            .flex_wrap()
            .items_start()
            .gap_3()
            .children(used.into_iter().map(|tool| {
                let total = report.tools.get(&tool).cloned().unwrap_or_default();
                let mut card = v_flex()
                    .flex_1()
                    .min_w(px(200.))
                    .gap_1()
                    .p_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(colors.border_variant)
                    .bg(colors.surface_background)
                    .child(
                        h_flex()
                            .gap_2()
                            .child(ferrum_ui::agent_logo(tool.logo(), px(18.), cx))
                            .child(Label::new(tool.name()).size(LabelSize::Small)),
                    )
                    .child(big(short(total.tokens.total())))
                    .child(row(
                        "Input / output",
                        format!(
                            "{} / {}",
                            short(total.tokens.input),
                            short(total.tokens.output)
                        ),
                    ))
                    .child(row(
                        "Cache read / write",
                        format!(
                            "{} / {}",
                            short(total.tokens.cache_read),
                            short(total.tokens.cache_write)
                        ),
                    ))
                    .child(row("Answers", total.messages.to_string()))
                    .child(row(
                        "Model",
                        total.top_model.clone().unwrap_or_else(|| "—".into()),
                    ));
                if tool == Tool::Codex
                    && let Some(limits) = &limits
                {
                    for limit in [limits.primary, limits.secondary].into_iter().flatten() {
                        card = card.child(limit_row(limit, cx));
                    }
                }
                card
            }));
        let mut usage = v_flex().gap_3().child(tools).children(idle);
        if report.days.len() > 1 {
            usage = usage.child(day_chart(report, cx));
        }
        let list = |title: &'static str, rows: Vec<(String, u64)>| {
            card(title, IconName::ChartLine, cx).children(
                rows.into_iter()
                    .take(8)
                    .map(|(name, n)| row(name, short(n))),
            )
        };
        usage.child(
            h_flex()
                .flex_wrap()
                .items_start()
                .gap_3()
                .child(list(
                    "Models",
                    report
                        .models
                        .iter()
                        .map(|(t, m, n)| (format!("{m} · {}", t.name()), *n))
                        .collect(),
                ))
                .child(list(
                    "Folders",
                    report
                        .projects
                        .iter()
                        .map(|(p, n)| (crate::sidebar::model::tilde(p), *n))
                        .collect(),
                )),
        )
    }
}

fn limit_row(limit: Limit, cx: &App) -> Div {
    let window = match limit.window_minutes {
        m if m >= 1440 => format!("{}-day limit", m / 1440),
        m if m >= 60 => format!("{}-hour limit", m / 60),
        m => format!("{m}-minute limit"),
    };
    // A window that reset since Codex last reported starts again at 0%.
    let reset = limit.resets_at < chrono::Utc::now().timestamp().max(0) as u64;
    let used = if reset { 0. } else { limit.used_percent };
    let resets = match chrono::DateTime::from_timestamp(limit.resets_at as i64, 0) {
        Some(_) if reset => "reset since".to_owned(),
        Some(t) => t
            .with_timezone(&chrono::Local)
            .format("resets %a %H:%M")
            .to_string(),
        None => String::new(),
    };
    let fraction = (used / 100.) as f32;
    v_flex()
        .gap_1()
        .pt_1()
        .child(row(format!("{window}: {used:.0}%"), resets))
        .child(bar(fraction, load_color(fraction), cx))
}

/// Tokens per day, stacked by tool.
fn day_chart(report: &Report, cx: &App) -> Div {
    let max = report.busiest_day().max(1) as f32;
    let colors = cx.theme().colors();
    let bars = h_flex()
        .h(px(120.))
        .items_end()
        .gap_1()
        .children(report.days.iter().map(|(day, tools)| {
            let total: u64 = tools.values().sum();
            v_flex()
                .id(gpui::SharedString::from(day.to_string()))
                .flex_1()
                .h(gpui::relative((total as f32 / max).max(0.01)))
                .rounded_t(px(2.))
                .overflow_hidden()
                .children(tools.iter().rev().map(|(tool, n)| {
                    div()
                        .w_full()
                        .flex_basis(gpui::relative(*n as f32 / total.max(1) as f32))
                        .bg(tool_color(*tool))
                }))
                .tooltip(ferrum_ui::components::Tooltip::text(format!(
                    "{}: {}",
                    day.format("%a %b %-d"),
                    short(total)
                )))
        }));
    let legend = h_flex()
        .gap_3()
        .children(report.tools.keys().copied().map(|tool| {
            h_flex()
                .gap_1()
                .child(div().size(px(8.)).rounded_full().bg(tool_color(tool)))
                .child(
                    Label::new(tool.name())
                        .size(LabelSize::XSmall)
                        .color(Color::Muted),
                )
        }));
    card("Tokens per day", IconName::ChartLine, cx)
        .child(bars)
        .child(
            h_flex()
                .justify_between()
                .child(
                    Label::new(
                        report
                            .days
                            .first()
                            .map(|d| d.0.format("%b %-d").to_string())
                            .unwrap_or_default(),
                    )
                    .size(LabelSize::XSmall)
                    .color(Color::Muted),
                )
                .child(legend)
                .child(
                    Label::new("today")
                        .size(LabelSize::XSmall)
                        .color(Color::Muted),
                ),
        )
        .border_color(colors.border_variant)
}
