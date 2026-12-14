//! Default apps: every installed Ferrum app with the files and links it
//! opens, who opens them now and the same buttons as each app's Settings ›
//! Default Apps (`ferrum_ui::default_apps`), plus "Make Ferrum my default
//! for everything", which first lists exactly what will change.

use ferrum_defaults::Associations;
use ferrum_ui::prelude::*;
use ferrumlauncher_core::AppId;

use crate::app::{FerrumLauncher, Page};

/// One line of the confirmation: app, row, type and its current app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedChange {
    pub app: &'static str,
    pub row: String,
    pub target: String,
    pub from: Option<String>,
}

impl PlannedChange {
    #[must_use]
    pub fn line(&self) -> String {
        match &self.from {
            Some(from) => format!("{}: {} ({}), now {from}", self.app, self.row, self.target),
            None => format!(
                "{}: {} ({}), no default now",
                self.app, self.row, self.target
            ),
        }
    }
}

impl FerrumLauncher {
    /// Installed apps that open files or links.
    pub fn default_app_candidates(&self) -> Vec<&'static Associations> {
        ferrum_defaults::table::all()
            .iter()
            .filter(|a| AppId::new(a.app_id).is_some_and(|id| self.state.active(id).is_some()))
            .collect()
    }

    /// Shows what "Make Ferrum my default for everything" would change.
    pub fn plan_ferrum_everywhere(&mut self, cx: &mut Context<Self>) {
        let apps = self.default_app_candidates();
        let plan = ferrum_ui::default_apps::plan_all(&apps, cx)
            .into_iter()
            .map(|(app, change)| PlannedChange {
                app: app.name,
                row: change.row_title,
                target: change.target.label(),
                from: change.from,
            })
            .collect();
        self.default_apps_plan = Some(plan);
        cx.notify();
    }

    /// Carries out the confirmed plan.
    pub fn make_ferrum_default_everywhere(&mut self, cx: &mut Context<Self>) {
        self.default_apps_plan = None;
        for app in self.default_app_candidates() {
            ferrum_ui::default_apps::make_default(app, None, cx);
        }
        cx.notify();
    }

    fn render_plan(&self, plan: &[PlannedChange], cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors();
        v_flex()
            .gap_2()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(colors.border)
            .bg(colors.elevated_surface_background)
            .child(Label::new(if plan.is_empty() {
                "Ferrum is already the default for everything it opens.".to_owned()
            } else {
                format!("These {} defaults will change:", plan.len())
            }))
            .children(plan.iter().map(|change| {
                Label::new(change.line())
                    .size(LabelSize::Small)
                    .color(Color::Muted)
            }))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("defaults-confirm", "Make these changes")
                            .style(ButtonStyle::Filled)
                            .disabled(plan.is_empty())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.make_ferrum_default_everywhere(cx)
                            })),
                    )
                    .child(
                        Button::new("defaults-cancel", "Cancel")
                            .style(ButtonStyle::Subtle)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.default_apps_plan = None;
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }

    pub fn render_default_apps(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let apps = self.default_app_candidates();
        let plan = self.default_apps_plan.clone();
        let mut body = v_flex()
            .w_full()
            .max_w(px(760.))
            .px_6()
            .py_5()
            .gap_6()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        IconButton::new("defaults-back", IconName::ArrowLeft)
                            .tooltip(Tooltip::text("Back to the apps"))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.show_page(Page::Overview, cx)),
                            ),
                    )
                    .child(Label::new("Default apps").size(LabelSize::Large))
                    .child(div().flex_1())
                    .child(
                        Button::new(
                            "defaults-everything",
                            "Make Ferrum my default for everything",
                        )
                        .style(ButtonStyle::Filled)
                        .disabled(apps.is_empty())
                        .on_click(cx.listener(|this, _, _, cx| this.plan_ferrum_everywhere(cx))),
                    ),
            );
        if let Some(plan) = plan {
            body = body.child(self.render_plan(&plan, cx));
        }
        if apps.is_empty() {
            body = body.child(
                Label::new("Install FerrumIDE, FerrumTerm or another app that opens files to choose it here.")
                    .color(Color::Muted),
            );
        }
        for app in apps {
            body = body
                .child(
                    h_flex()
                        .gap_2()
                        .when_some(AppId::new(app.app_id), |row, id| {
                            row.child(self.logo(id, px(22.)))
                        })
                        .child(Label::new(app.name).size(LabelSize::Large)),
                )
                .children(ferrum_ui::default_apps::app_sections(app, cx));
        }
        body = body.child(ferrum_ui::default_apps::preferences_section(window, cx));
        v_flex()
            .id("default-apps")
            .size_full()
            .overflow_y_scroll()
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_lines_say_what_changes() {
        let change = PlannedChange {
            app: "FerrumIDE",
            row: "Markdown".into(),
            target: "net.daringfireball.markdown".into(),
            from: Some("TextEdit".into()),
        };
        assert_eq!(
            change.line(),
            "FerrumIDE: Markdown (net.daringfireball.markdown), now TextEdit"
        );
        let none = PlannedChange {
            from: None,
            ..change
        };
        assert!(none.line().ends_with("no default now"));
    }
}
