//! The Problems pane (a tool pane, ⇧⌘M): every diagnostic from the
//! language servers and the last task, grouped by file with counts, a
//! severity filter (errors / warnings / info), a text filter, and a click
//! that opens the place. It follows the language servers live. The
//! "Go to problem…" picker (⌃⇧M) stays for keyboard use.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ferrum_ui::components::{Button, IconName, IconSize};
use ferrum_ui::prelude::*;
use ferrum_ui::{TextInput, TextInputEvent};
use ferrumeditor_core::lsp::{Diagnostic, Position, PositionEncoding, Severity};
use gpui::ScrollHandle;

use crate::lsp_store::LspStore;

#[derive(Debug, Clone, PartialEq)]
pub enum ProblemsPanelEvent {
    /// Open the file at a diagnostic's start.
    Open {
        path: PathBuf,
        position: Position,
        encoding: PositionEncoding,
    },
}

/// Which problems are listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProblemFilter {
    pub errors: bool,
    pub warnings: bool,
    /// Information and hints.
    pub info: bool,
    /// Matches the message, its source and code, and the file's path.
    pub text: String,
}

impl Default for ProblemFilter {
    fn default() -> Self {
        Self {
            errors: true,
            warnings: true,
            info: true,
            text: String::new(),
        }
    }
}

impl ProblemFilter {
    fn shows(&self, severity: Severity) -> bool {
        match severity {
            Severity::Error => self.errors,
            Severity::Warning => self.warnings,
            Severity::Information | Severity::Hint => self.info,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProblemRow {
    pub severity: Severity,
    /// The message's first line.
    pub message: String,
    /// "rustc E0308", when the server says.
    pub origin: String,
    pub position: Position,
    pub encoding: PositionEncoding,
}

/// One file's problems that pass the filter, with counts per severity.
#[derive(Debug, Clone, PartialEq)]
pub struct FileProblems {
    pub path: PathBuf,
    /// Relative to the project folder when inside it.
    pub relative: String,
    pub rows: Vec<ProblemRow>,
    pub errors: usize,
    pub warnings: usize,
    pub info: usize,
}

/// (errors, warnings, info) before filtering, for the filter buttons.
pub fn severity_counts<'a>(
    all: impl IntoIterator<Item = (&'a PathBuf, PositionEncoding, &'a Arc<Vec<Diagnostic>>)>,
) -> (usize, usize, usize) {
    let mut counts = (0, 0, 0);
    for (_, _, list) in all {
        for d in list.iter() {
            match d.severity {
                Severity::Error => counts.0 += 1,
                Severity::Warning => counts.1 += 1,
                Severity::Information | Severity::Hint => counts.2 += 1,
            }
        }
    }
    counts
}

/// Groups diagnostics by file (paths in order; problems by position),
/// keeping those `filter` shows. Files with none left are dropped.
pub fn group_problems<'a>(
    all: impl IntoIterator<Item = (&'a PathBuf, PositionEncoding, &'a Arc<Vec<Diagnostic>>)>,
    root: Option<&Path>,
    filter: &ProblemFilter,
) -> Vec<FileProblems> {
    let query = filter.text.trim().to_lowercase();
    let mut files: BTreeMap<PathBuf, FileProblems> = BTreeMap::new();
    for (path, encoding, list) in all {
        let relative = root
            .and_then(|root| path.strip_prefix(root).ok())
            .unwrap_or(path)
            .to_string_lossy()
            .to_string();
        for d in list.iter().filter(|d| filter.shows(d.severity)) {
            let message = d.message.lines().next().unwrap_or_default().to_string();
            let origin = [d.source.as_deref(), d.code.as_deref()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" ");
            if !query.is_empty()
                && ![&message, &origin, &relative]
                    .iter()
                    .any(|text| text.to_lowercase().contains(&query))
            {
                continue;
            }
            let file = files.entry(path.clone()).or_insert_with(|| FileProblems {
                path: path.clone(),
                relative: relative.clone(),
                rows: Vec::new(),
                errors: 0,
                warnings: 0,
                info: 0,
            });
            match d.severity {
                Severity::Error => file.errors += 1,
                Severity::Warning => file.warnings += 1,
                Severity::Information | Severity::Hint => file.info += 1,
            }
            file.rows.push(ProblemRow {
                severity: d.severity,
                message,
                origin,
                position: d.range.start,
                encoding,
            });
        }
    }
    let mut out: Vec<FileProblems> = files.into_values().collect();
    for file in &mut out {
        file.rows
            .sort_by_key(|r| (r.position.line, r.position.character, r.severity));
    }
    out
}

fn severity_icon(severity: Severity) -> Icon {
    let (icon, color) = match severity {
        Severity::Error => (IconName::XCircle, Color::Error),
        Severity::Warning => (IconName::Warning, Color::Warning),
        Severity::Information | Severity::Hint => (IconName::Info, Color::Accent),
    };
    Icon::new(icon).size(IconSize::XSmall).color(color)
}

pub struct ProblemsPanel {
    focus_handle: FocusHandle,
    input: Entity<TextInput>,
    filter: ProblemFilter,
    root: Option<PathBuf>,
    /// Files whose problems are folded away.
    collapsed: HashSet<PathBuf>,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ProblemsPanelEvent> for ProblemsPanel {}

impl ProblemsPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new(window, cx).placeholder("Filter problems…"));
        let mut subscriptions =
            vec![
                cx.subscribe_in(&input, window, |this, input, event, _, cx| {
                    if *event == TextInputEvent::Changed {
                        this.filter.text = input.read(cx).text().to_string();
                        cx.notify();
                    }
                }),
            ];
        // Live: redraw whenever the servers (or a task) report problems.
        if let Some(store) = LspStore::global(cx) {
            subscriptions.push(cx.observe(&store, |_, _, cx| cx.notify()));
        }
        Self {
            focus_handle: cx.focus_handle(),
            input,
            filter: ProblemFilter::default(),
            root: None,
            collapsed: HashSet::new(),
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    pub fn set_root(&mut self, root: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.root != root {
            self.root = root;
            cx.notify();
        }
    }

    pub fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }

    #[cfg(test)]
    pub fn filter(&self) -> &ProblemFilter {
        &self.filter
    }

    #[cfg(test)]
    pub fn set_filter(&mut self, filter: ProblemFilter, cx: &mut Context<Self>) {
        if filter.text != self.filter.text {
            let text = filter.text.clone();
            self.input.update(cx, |i, cx| i.set_text(text, cx));
        }
        self.filter = filter;
        cx.notify();
    }

    /// The listed problems, as drawn.
    pub fn groups(&self, cx: &App) -> Vec<FileProblems> {
        LspStore::global(cx).map_or_else(Vec::new, |store| {
            group_problems(
                store.read(cx).all_diagnostics(),
                self.root.as_deref(),
                &self.filter,
            )
        })
    }

    fn counts(&self, cx: &App) -> (usize, usize, usize) {
        LspStore::global(cx).map_or((0, 0, 0), |store| {
            severity_counts(store.read(cx).all_diagnostics())
        })
    }

    pub fn open(&mut self, path: &Path, row: &ProblemRow, cx: &mut Context<Self>) {
        cx.emit(ProblemsPanelEvent::Open {
            path: path.to_path_buf(),
            position: row.position,
            encoding: row.encoding,
        });
    }

    fn toggle_file(&mut self, path: &Path, cx: &mut Context<Self>) {
        if !self.collapsed.remove(path) {
            self.collapsed.insert(path.to_path_buf());
        }
        cx.notify();
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (errors, warnings, info) = self.counts(cx);
        let toggle = |id: &'static str,
                      icon: IconName,
                      color: Color,
                      count: usize,
                      on: bool,
                      flip: fn(&mut ProblemFilter),
                      cx: &mut Context<Self>| {
            Button::new(id, count.to_string())
                .start_icon(Icon::new(icon).size(IconSize::XSmall).color(if on {
                    color
                } else {
                    Color::Muted
                }))
                .toggle_state(on)
                .tooltip(Tooltip::text(match id {
                    "problems-errors" => "Show errors",
                    "problems-warnings" => "Show warnings",
                    _ => "Show information and hints",
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    flip(&mut this.filter);
                    cx.notify();
                }))
        };
        h_flex()
            .flex_none()
            .h(px(32.))
            .px_1()
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().colors().border_variant)
            .child(div().flex_1().min_w_0().child(self.input.clone()))
            .child(toggle(
                "problems-errors",
                IconName::XCircle,
                Color::Error,
                errors,
                self.filter.errors,
                |f| f.errors = !f.errors,
                cx,
            ))
            .child(toggle(
                "problems-warnings",
                IconName::Warning,
                Color::Warning,
                warnings,
                self.filter.warnings,
                |f| f.warnings = !f.warnings,
                cx,
            ))
            .child(toggle(
                "problems-info",
                IconName::Info,
                Color::Accent,
                info,
                self.filter.info,
                |f| f.info = !f.info,
                cx,
            ))
    }

    fn file_rows(&self, groups: Vec<FileProblems>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let colors = cx.theme().colors().clone();
        let mut out = Vec::new();
        let mut index = 0usize;
        for (i, file) in groups.into_iter().enumerate() {
            let folded = self.collapsed.contains(&file.path);
            let path = file.path.clone();
            let mut counts = h_flex().gap_2().flex_none();
            for (n, severity) in [
                (file.errors, Severity::Error),
                (file.warnings, Severity::Warning),
                (file.info, Severity::Information),
            ] {
                if n > 0 {
                    counts = counts.child(
                        h_flex()
                            .gap_0p5()
                            .child(severity_icon(severity))
                            .child(Label::new(n.to_string()).size(LabelSize::XSmall)),
                    );
                }
            }
            let name = file
                .path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| file.relative.clone());
            out.push(
                h_flex()
                    .id(("problems-file", i))
                    .debug_selector(move || format!("problems-file-{i}"))
                    .h(px(24.))
                    .px_1()
                    .gap_1()
                    .cursor_pointer()
                    .hover(|s| s.bg(colors.element_hover))
                    .child(
                        Icon::new(if folded {
                            IconName::ChevronRight
                        } else {
                            IconName::ChevronDown
                        })
                        .size(IconSize::XSmall)
                        .color(Color::Muted),
                    )
                    .child(Label::new(name).size(LabelSize::Small))
                    .child(
                        div().min_w_0().flex_1().child(
                            Label::new(file.relative.clone())
                                .size(LabelSize::XSmall)
                                .color(Color::Muted)
                                .truncate(),
                        ),
                    )
                    .child(counts)
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_file(&path, cx)))
                    .into_any_element(),
            );
            if folded {
                index += file.rows.len();
                continue;
            }
            for row in file.rows {
                let n = index;
                index += 1;
                let path = file.path.clone();
                let at = format!(
                    "[Ln {}, Col {}]",
                    row.position.line + 1,
                    row.position.character + 1
                );
                out.push(
                    h_flex()
                        .id(("problem", n))
                        .debug_selector(move || format!("problem-{n}"))
                        .h(px(22.))
                        .pl(px(24.))
                        .pr_1()
                        .gap_1p5()
                        .cursor_pointer()
                        .hover(|s| s.bg(colors.element_hover))
                        .child(severity_icon(row.severity))
                        .child(
                            div().min_w_0().flex_shrink(1.).child(
                                Label::new(row.message.clone())
                                    .size(LabelSize::Small)
                                    .truncate(),
                            ),
                        )
                        .when(!row.origin.is_empty(), |d| {
                            d.child(
                                Label::new(row.origin.clone())
                                    .size(LabelSize::XSmall)
                                    .color(Color::Muted),
                            )
                        })
                        .child(Label::new(at).size(LabelSize::XSmall).color(Color::Muted))
                        .on_click(cx.listener(move |this, _, _, cx| this.open(&path, &row, cx)))
                        .into_any_element(),
                );
            }
        }
        out
    }
}

impl Focusable for ProblemsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ProblemsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let groups = self.groups(cx);
        let empty = groups.is_empty();
        let any = self.counts(cx) != (0, 0, 0);
        let rows = self.file_rows(groups, cx);
        v_flex()
            .id("problems-panel")
            .track_focus(&self.focus_handle)
            .key_context("FerrumProblems")
            .size_full()
            .child(self.toolbar(cx))
            .child(
                div()
                    .id("problems-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .py_0p5()
                    .when(empty, |d| {
                        d.child(
                            div().p_3().child(
                                Label::new(if any {
                                    "No problems match the filter."
                                } else {
                                    "No problems have been detected."
                                })
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                            ),
                        )
                    })
                    .children(rows),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrumeditor_core::lsp::LspRange;

    fn diagnostic(severity: Severity, line: u32, message: &str) -> Diagnostic {
        let at = Position::new(line, 2);
        Diagnostic {
            range: LspRange { start: at, end: at },
            severity,
            message: message.to_string(),
            source: Some("rustc".into()),
            code: None,
            raw: serde_json::Value::Null,
        }
    }

    #[test]
    fn groups_by_file_with_counts_and_filters() {
        let root = PathBuf::from("/p");
        let a = root.join("src/a.rs");
        let b = root.join("src/b.rs");
        let a_list = Arc::new(vec![
            diagnostic(Severity::Warning, 9, "unused variable"),
            diagnostic(Severity::Error, 2, "mismatched types\nexpected u8"),
            diagnostic(Severity::Hint, 4, "consider this"),
        ]);
        let b_list = Arc::new(vec![diagnostic(Severity::Information, 0, "note")]);
        let all = || {
            vec![
                (&b, PositionEncoding::Utf16, &b_list),
                (&a, PositionEncoding::Utf8, &a_list),
            ]
        };
        assert_eq!(severity_counts(all()), (1, 1, 2));
        let groups = group_problems(all(), Some(&root), &ProblemFilter::default());
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].relative, "src/a.rs");
        assert_eq!(
            (groups[0].errors, groups[0].warnings, groups[0].info),
            (1, 1, 1)
        );
        let lines: Vec<u32> = groups[0].rows.iter().map(|r| r.position.line).collect();
        assert_eq!(lines, [2, 4, 9], "by position");
        assert_eq!(groups[0].rows[0].message, "mismatched types");
        assert_eq!(groups[0].rows[0].origin, "rustc");
        assert_eq!(groups[0].rows[0].encoding, PositionEncoding::Utf8);

        // Errors only: b.rs has none left and goes.
        let errors = ProblemFilter {
            warnings: false,
            info: false,
            ..Default::default()
        };
        let groups = group_problems(all(), Some(&root), &errors);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].rows.len(), 1);

        // Text matches the message, the source and the path.
        let text = |text: &str| ProblemFilter {
            text: text.into(),
            ..Default::default()
        };
        assert_eq!(
            group_problems(all(), Some(&root), &text("UNUSED"))[0]
                .rows
                .len(),
            1
        );
        assert_eq!(group_problems(all(), Some(&root), &text("b.rs")).len(), 1);
        assert_eq!(group_problems(all(), Some(&root), &text("rustc")).len(), 2);
        assert!(group_problems(all(), Some(&root), &text("nothing")).is_empty());
        // Outside the project: the full path.
        let groups = group_problems(all(), None, &ProblemFilter::default());
        assert_eq!(groups[0].relative, "/p/src/a.rs");
    }
}
