//! What the Default Apps page and the launcher do: read the state of an
//! app's rows, make it the default (remembering what it replaced), and
//! restore that. Platform work goes through [`Handlers`].

use std::path::Path;

use crate::handlers::{Handlers, Platform, SetOutcome, Target, scheme_target, targets_for};
use crate::store::DefaultApps;
use crate::table::Associations;

/// One row: a document type, a URL scheme, or (Linux, FerrumTerm) the
/// default terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The doc type id, `scheme:<s>` or `terminal`.
    pub id: String,
    pub group: &'static str,
    pub title: String,
    /// `.md, .markdown` / `ssh://`.
    pub detail: String,
    /// Whether "Make default" is offered (not for folders, executables).
    pub settable: bool,
    pub targets: Vec<Target>,
}

/// The rows of `app` on the handlers' platform.
pub fn rows(app: &Associations, handlers: &dyn Handlers) -> Vec<Row> {
    let platform = handlers.platform();
    let mut rows: Vec<Row> = app
        .docs
        .iter()
        .map(|doc| {
            let exts: Vec<String> = doc.extensions().map(|e| format!(".{e}")).collect();
            Row {
                id: doc.id.to_owned(),
                group: doc.group,
                title: doc.name.to_owned(),
                detail: if exts.is_empty() {
                    "Listed in Open With".to_owned()
                } else {
                    exts.join(", ")
                },
                settable: doc.settable,
                targets: if doc.settable {
                    targets_for(doc, handlers)
                } else {
                    Vec::new()
                },
            }
        })
        .collect();
    for scheme in app.schemes {
        rows.push(Row {
            id: format!("scheme:{}", scheme.scheme),
            group: "Links",
            title: scheme.name.to_owned(),
            detail: format!("{}://", scheme.scheme),
            settable: true,
            targets: vec![scheme_target(scheme.scheme, platform)],
        });
    }
    if app.app_id == "term" && platform == Platform::Linux {
        rows.push(Row {
            id: "terminal".to_owned(),
            group: "Terminal",
            title: "Default terminal".to_owned(),
            detail: "xdg-terminal-exec (~/.config/xdg-terminals.list)".to_owned(),
            settable: true,
            targets: vec![Target::Terminal],
        });
    }
    rows
}

/// Who handles a row now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowState {
    /// The app is the default for every target.
    Ours,
    /// Another app (or several, comma-separated) is, for some targets.
    Other(String),
    /// Nothing is, or the system doesn't say (Windows).
    Unknown,
}

/// The state of `row`.
pub fn row_state(app: &Associations, row: &Row, handlers: &dyn Handlers) -> RowState {
    if row.targets.is_empty() {
        return RowState::Unknown;
    }
    let ours = handlers.app_handler_id(app);
    let mut others: Vec<String> = Vec::new();
    let mut known = false;
    for target in &row.targets {
        match handlers.current(target) {
            Some(handler) if handler.id.eq_ignore_ascii_case(&ours) => known = true,
            Some(handler) => {
                known = true;
                if !others.contains(&handler.name) {
                    others.push(handler.name);
                }
            }
            None => {}
        }
    }
    match (known, others.is_empty()) {
        (_, false) => RowState::Other(others.join(", ")),
        (true, true) => RowState::Ours,
        (false, true) => RowState::Unknown,
    }
}

/// What a make-default or restore did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// Targets set (or handed to macOS).
    pub changed: Vec<Target>,
    /// Windows: Settings opened instead.
    pub opened_settings: bool,
    /// Targets that failed, with the reason.
    pub failed: Vec<(Target, String)>,
    /// Restore: targets that had no previous default to go back to.
    pub skipped: Vec<Target>,
}

impl Report {
    /// One line for a notice.
    #[must_use]
    pub fn summary(&self, app_name: &str) -> String {
        if self.opened_settings {
            return format!(
                "Windows Settings opened: choose {app_name} under Default apps (Windows doesn't let apps set it themselves)."
            );
        }
        let mut parts = Vec::new();
        if !self.changed.is_empty() {
            parts.push(format!("{} type(s) changed", self.changed.len()));
        }
        if !self.skipped.is_empty() {
            parts.push(format!(
                "{} had no previous default to restore",
                self.skipped.len()
            ));
        }
        if let Some((_, reason)) = self.failed.first() {
            parts.push(format!("{} failed: {reason}", self.failed.len()));
        }
        if parts.is_empty() {
            "Nothing to change.".to_owned()
        } else {
            format!("{}.", parts.join("; "))
        }
    }
}

/// One change "Make … default" would make, for a confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub row_title: String,
    pub target: Target,
    /// The current default's name, if any.
    pub from: Option<String>,
}

/// The changes making `app` the default for `row_ids` (all settable rows
/// when `None`) would make: targets it isn't the default for yet.
pub fn plan(app: &Associations, row_ids: Option<&[&str]>, handlers: &dyn Handlers) -> Vec<Change> {
    let ours = handlers.app_handler_id(app);
    let mut out = Vec::new();
    for row in rows(app, handlers)
        .into_iter()
        .filter(|r| r.settable && row_ids.is_none_or(|ids| ids.contains(&r.id.as_str())))
    {
        for target in &row.targets {
            let current = handlers.current(target);
            if current
                .as_ref()
                .is_some_and(|h| h.id.eq_ignore_ascii_case(&ours))
            {
                continue;
            }
            out.push(Change {
                row_title: row.title.clone(),
                target: target.clone(),
                from: current.map(|h| h.name),
            });
        }
    }
    out
}

/// Makes `app` the default for `row_ids` (all settable rows when `None`),
/// remembering each replaced handler in the store at `store_path`.
pub fn make_default(
    app: &Associations,
    row_ids: Option<&[&str]>,
    handlers: &dyn Handlers,
    store_path: &Path,
) -> Report {
    let mut report = Report::default();
    if handlers.platform() == Platform::Windows {
        match handlers.set(
            &Target::Scheme(String::new()),
            &handlers.app_handler_id(app),
        ) {
            Ok(_) => report.opened_settings = true,
            Err(e) => report.failed.push((Target::Scheme(String::new()), e)),
        }
        return report;
    }
    let ours = handlers.app_handler_id(app);
    let mut store = DefaultApps::load(store_path);
    for change in plan(app, row_ids, handlers) {
        let previous = handlers.current(&change.target).map(|h| h.id);
        match handlers.set(&change.target, &ours) {
            Ok(SetOutcome::Requested) => {
                store.remember(app.app_id, &change.target.key(), previous);
                report.changed.push(change.target);
            }
            Ok(SetOutcome::OpenedSettings) => report.opened_settings = true,
            Err(e) => report.failed.push((change.target, e)),
        }
    }
    if !report.changed.is_empty()
        && let Err(e) = store.save(store_path)
    {
        report
            .failed
            .push((Target::Terminal, format!("could not save: {e}")));
    }
    report
}

/// Puts back the defaults `app` replaced (those still pointing at it),
/// and forgets them.
pub fn restore(app: &Associations, handlers: &dyn Handlers, store_path: &Path) -> Report {
    let mut report = Report::default();
    let ours = handlers.app_handler_id(app);
    let mut store = DefaultApps::load(store_path);
    for (key, previous) in store.previous_for(app.app_id) {
        let Some(target) = Target::from_key(&key) else {
            store.forget(app.app_id, &key);
            continue;
        };
        let still_ours = handlers
            .current(&target)
            .is_some_and(|h| h.id.eq_ignore_ascii_case(&ours));
        match previous {
            // The user moved on to another app since: leave it.
            _ if !still_ours => store.forget(app.app_id, &key),
            None => report.skipped.push(target),
            Some(handler) => match handlers.set(&target, &handler) {
                Ok(_) => {
                    store.forget(app.app_id, &key);
                    report.changed.push(target);
                }
                Err(e) => report.failed.push((target, e)),
            },
        }
    }
    if let Err(e) = store.save(store_path) {
        report
            .failed
            .push((Target::Terminal, format!("could not save: {e}")));
    }
    report
}

/// Whether there is anything to restore for `app`.
#[must_use]
pub fn can_restore(app: &Associations, store_path: &Path) -> bool {
    DefaultApps::load(store_path)
        .previous
        .get(app.app_id)
        .is_some_and(|m| m.values().any(Option::is_some))
}
