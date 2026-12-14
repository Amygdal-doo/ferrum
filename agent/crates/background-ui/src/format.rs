//! How a task's numbers read on a dashboard row.

use chrono::{DateTime, Utc};
use ferrumagent_background::{BackgroundTask, TaskStatus};

/// How long the task has run (or ran): `45s`, `3m 05s`, `2h 10m`. A queued
/// task counts from its launch.
pub fn elapsed(task: &BackgroundTask, now: DateTime<Utc>) -> String {
    let from = task.started.unwrap_or(task.created);
    let to = if task.status.is_active() || task.status == TaskStatus::Queued {
        now
    } else {
        task.finished.unwrap_or(task.updated)
    };
    duration((to - from).num_seconds().max(0))
}

fn duration(seconds: i64) -> String {
    match seconds {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m {:02}s", s / 60, s % 60),
        s => format!("{}h {:02}m", s / 3600, (s % 3600) / 60),
    }
}

/// Tokens in and out (`12.3k`), or `—` while unknown.
pub fn tokens(task: &BackgroundTask) -> String {
    let total = task.usage.input_tokens + task.usage.output_tokens;
    match total {
        0 => "—".into(),
        n if n < 1000 => format!("{n} tok"),
        n if n < 1_000_000 => format!("{:.1}k tok", n as f64 / 1000.),
        n => format!("{:.1}M tok", n as f64 / 1_000_000.),
    }
}

/// `+12 −3`, or `—` before the diff was read.
pub fn totals(totals: Option<(usize, usize)>) -> String {
    match totals {
        Some((add, del)) => format!("+{add} −{del}"),
        None => "—".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_and_counts() {
        assert_eq!(duration(0), "0s");
        assert_eq!(duration(65), "1m 05s");
        assert_eq!(duration(2 * 3600 + 600), "2h 10m");
        assert_eq!(totals(None), "—");
        assert_eq!(totals(Some((12, 3))), "+12 −3");
    }
}
