//! The Activity page (the pane header's Activity toggle): the machine (CPU
//! per core, memory, disks, network), what each terminal's programs use,
//! and the coding agents' token usage (Claude Code, Codex, Gemini CLI,
//! opencode) today, this week or this month, with Codex's rate limits. It
//! covers the terminals while shown; sampling stops when it is hidden.

mod page;
pub(crate) mod report;
pub(crate) mod system;
pub(crate) mod usage;
#[cfg(test)]
mod usage_tests;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{AppContext as _, Context, Task};

use crate::view::TermView;
use report::{Period, Report};
use system::{Sampler, Snapshot};
use usage::{Scan, Scanner};

/// How often the machine is sampled while the page shows.
const SAMPLE_EVERY: Duration = Duration::from_secs(2);
/// How often the agents' logs are read again (only changed files are).
const SCAN_EVERY: Duration = Duration::from_secs(60);

pub(crate) struct Activity {
    pub(crate) shown: bool,
    pub(crate) period: Period,
    pub(crate) snapshot: Option<Snapshot>,
    pub(crate) scan: Option<Arc<Scan>>,
    /// The report of `scan` for `period`.
    pub(crate) report: Option<Report>,
    sampler: Arc<Mutex<Sampler>>,
    scanner: Arc<Mutex<Scanner>>,
    _ticker: Option<Task<()>>,
}

impl Default for Activity {
    fn default() -> Self {
        Self {
            shown: false,
            period: Period::Today,
            snapshot: None,
            scan: None,
            report: None,
            sampler: Arc::default(),
            scanner: Arc::default(),
            _ticker: None,
        }
    }
}

impl Activity {
    fn refresh_report(&mut self) {
        let today = chrono::Local::now().date_naive();
        self.report = self
            .scan
            .as_ref()
            .map(|scan| Report::new(&scan.records, self.period, today));
    }
}

impl TermView {
    pub(crate) fn toggle_activity(&mut self, cx: &mut Context<Self>) {
        let activity = &mut self.activity;
        activity.shown = !activity.shown;
        if !activity.shown {
            activity._ticker = None;
            cx.notify();
            return;
        }
        let (sampler, scanner) = (activity.sampler.clone(), activity.scanner.clone());
        activity._ticker = Some(cx.spawn(async move |this, cx| {
            let mut last_scan: Option<std::time::Instant> = None;
            loop {
                let Ok(roots) = this.update(cx, |view, _| view.shell_pids()) else {
                    return;
                };
                let sampler = sampler.clone();
                let snapshot = cx
                    .background_spawn(async move {
                        let mut sampler = sampler.lock().unwrap_or_else(|e| e.into_inner());
                        sampler.sample(&roots)
                    })
                    .await;
                if this
                    .update(cx, |view, cx| {
                        view.activity.snapshot = Some(snapshot);
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
                if last_scan.is_none_or(|t| t.elapsed() >= SCAN_EVERY) {
                    last_scan = Some(std::time::Instant::now());
                    let scanner = scanner.clone();
                    let scan = cx
                        .background_spawn(async move {
                            let home = std::env::var_os("HOME").map(std::path::PathBuf::from)?;
                            let mut scanner = scanner.lock().unwrap_or_else(|e| e.into_inner());
                            Some(scanner.scan(&home))
                        })
                        .await;
                    let updated = this.update(cx, |view, cx| {
                        view.activity.scan = scan.map(Arc::new);
                        view.activity.refresh_report();
                        cx.notify();
                    });
                    if updated.is_err() {
                        return;
                    }
                }
                cx.background_executor().timer(SAMPLE_EVERY).await;
            }
        }));
        cx.notify();
    }

    pub(crate) fn set_activity_period(&mut self, period: Period, cx: &mut Context<Self>) {
        self.activity.period = period;
        self.activity.refresh_report();
        cx.notify();
    }

    /// The shell of every terminal in every session.
    fn shell_pids(&self) -> Vec<u32> {
        self.app
            .sessions
            .iter()
            .flat_map(|s| &s.windows)
            .flat_map(|w| &w.blocks)
            .filter_map(|b| b.pid)
            .collect()
    }

    /// The Activity toggle for the pane header.
    pub(crate) fn activity_toggle(&self, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        use ferrum_ui::components::{Clickable, IconName, Toggleable};
        ferrum_ui::title_button(
            "toggle-activity",
            IconName::Activity,
            "Activity: the machine, your terminals and AI usage",
        )
        .toggle_state(self.activity.shown)
        .on_click(cx.listener(|view, _, _, cx| view.toggle_activity(cx)))
    }
}
