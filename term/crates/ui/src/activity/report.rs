//! What the Activity page shows of the agents' usage over a period: totals
//! per tool, tokens per day (stacked by tool) and the busiest models and
//! folders.

use std::collections::{BTreeMap, HashMap};

use chrono::NaiveDate;

use super::usage::{Record, Tokens, Tool};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Period {
    Today,
    Week,
    Month,
}

impl Period {
    pub const ALL: [Self; 3] = [Self::Today, Self::Week, Self::Month];

    pub fn label(self) -> &'static str {
        match self {
            Self::Today => "Today",
            Self::Week => "7 days",
            Self::Month => "30 days",
        }
    }

    /// Days covered, today included.
    pub fn days(self) -> u64 {
        match self {
            Self::Today => 1,
            Self::Week => 7,
            Self::Month => 30,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ToolTotal {
    pub tokens: Tokens,
    pub messages: u64,
    /// The model with the most tokens.
    pub top_model: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Report {
    pub tools: BTreeMap<Tool, ToolTotal>,
    /// Every day of the period, oldest first, with each tool's tokens.
    pub days: Vec<(NaiveDate, BTreeMap<Tool, u64>)>,
    /// (tool, model, tokens), most first.
    pub models: Vec<(Tool, String, u64)>,
    /// (folder, tokens), most first.
    pub projects: Vec<(String, u64)>,
    pub total: Tokens,
}

impl Report {
    pub fn new(records: &[Record], period: Period, today: NaiveDate) -> Self {
        let first = today - chrono::Days::new(period.days() - 1);
        let mut report = Report {
            days: (0..period.days())
                .map(|i| (first + chrono::Days::new(i), BTreeMap::new()))
                .collect(),
            ..Report::default()
        };
        let mut models: HashMap<(Tool, &str), u64> = HashMap::new();
        let mut projects: HashMap<&str, u64> = HashMap::new();
        for r in records.iter().filter(|r| r.day >= first && r.day <= today) {
            let total = r.tokens.total();
            let tool = report.tools.entry(r.tool).or_default();
            tool.tokens.add(&r.tokens);
            tool.messages += 1;
            report.total.add(&r.tokens);
            let index = (r.day - first).num_days() as usize;
            *report.days[index].1.entry(r.tool).or_default() += total;
            *models.entry((r.tool, &r.model)).or_default() += total;
            if !r.project.is_empty() {
                *projects.entry(&r.project).or_default() += total;
            }
        }
        let mut models: Vec<_> = models
            .into_iter()
            .map(|((tool, model), n)| (tool, model.to_owned(), n))
            .collect();
        models.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(&b.1)));
        for (tool, total) in report.tools.iter_mut() {
            total.top_model = models.iter().find(|m| m.0 == *tool).map(|m| m.1.clone());
        }
        let mut projects: Vec<_> = projects
            .into_iter()
            .map(|(p, n)| (p.to_owned(), n))
            .collect();
        projects.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        report.models = models;
        report.projects = projects;
        report
    }

    /// The largest day's tokens (the chart's scale).
    pub fn busiest_day(&self) -> u64 {
        self.days
            .iter()
            .map(|(_, tools)| tools.values().sum::<u64>())
            .max()
            .unwrap_or(0)
    }
}

/// `1234567` → `1.2M`.
pub fn short(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{:.1}K", n as f64 / 1e3),
        1_000_000..1_000_000_000 => format!("{:.1}M", n as f64 / 1e6),
        _ => format!("{:.2}B", n as f64 / 1e9),
    }
}

/// Bytes as `15.6 GiB`.
pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = n as f64;
    let mut unit = 0;
    while value >= 1024. && unit + 1 < UNITS.len() {
        value /= 1024.;
        unit += 1;
    }
    if unit == 0 {
        format!("{n} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}
