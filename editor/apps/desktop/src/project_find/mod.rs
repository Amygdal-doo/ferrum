//! Find in files: a bottom panel with a query, options, an optional
//! replace field and a results list grouped by file. The search runs on a
//! background thread and can be cancelled by starting another. With the
//! replace field open every result shows its line before and after the
//! replace, and Replace / Replace All (per match, per file, everywhere) ask
//! the workspace to make the edits (see `workspace/replace.rs`). Rendering
//! is in `render`. A multi-root workspace searches every root folder, in
//! order, each file shown under its root's label.

mod render;

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ferrum_ui::prelude::*;
use ferrum_ui::{TextInput, TextInputEvent};
use ferrumeditor_core::find::{CompiledQuery, SearchQuery};
use ferrumeditor_core::project_replace::{ReplaceTarget, preview_line};
use ferrumeditor_core::host::{Host, LocalHost};
use ferrumeditor_core::project_search::{ProjectSearchResult, SearchLimits, search_roots_with};
use ferrumeditor_core::workspace_file::{self, WorkspaceRoot};

/// Texts of open files with unsaved edits (path → text), searched instead
/// of what is on disk.
pub type OpenBuffers = std::rc::Rc<dyn Fn(&App) -> HashMap<PathBuf, String>>;

pub enum ProjectFindEvent {
    /// Open `path` at 0-based line / byte column.
    Open {
        path: PathBuf,
        line: usize,
        column: usize,
    },
    /// Replace `target` of `query` with `replacement` in `files`.
    Replace {
        query: SearchQuery,
        replacement: String,
        files: Vec<PathBuf>,
        target: ReplaceTarget,
    },
    Close,
}

/// One row of the flattened results list.
#[derive(Clone)]
enum Row {
    File {
        path: PathBuf,
        count: usize,
    },
    Match {
        path: PathBuf,
        line: usize,
        column: usize,
        text: SharedString,
        range: Range<usize>,
        /// With the replace field open: the line after the replace and the
        /// replacement's range in it.
        preview: Option<(SharedString, Range<usize>)>,
    },
}

pub struct ProjectFind {
    pub input: Entity<TextInput>,
    pub replace: Entity<TextInput>,
    replace_open: bool,
    /// The folders searched (the workspace's roots).
    roots: Vec<WorkspaceRoot>,
    /// The machine they are on.
    host: Arc<dyn Host>,
    case_sensitive: bool,
    whole_word: bool,
    regex: bool,
    /// The last search's results and query (none for references, which
    /// cannot be replaced).
    result: Option<(ProjectSearchResult, Option<SearchQuery>)>,
    rows: Arc<Vec<Row>>,
    status: SharedString,
    cancel: Arc<AtomicBool>,
    task: Option<Task<()>>,
    open_buffers: Option<OpenBuffers>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ProjectFindEvent> for ProjectFind {}

impl ProjectFind {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            TextInput::new(window, cx)
                .placeholder("Find in files (Enter to search)")
                .monospace()
        });
        let replace = cx.new(|cx| {
            TextInput::new(window, cx)
                .placeholder("Replace (Enter to preview, $1 for regex groups)")
                .monospace()
        });
        let subscriptions = vec![
            cx.subscribe(&input, |this: &mut Self, _, event, cx| {
                if *event == TextInputEvent::Submit {
                    this.search(cx);
                }
            }),
            cx.subscribe(&replace, |this: &mut Self, _, event, cx| match event {
                TextInputEvent::Submit => this.search(cx),
                TextInputEvent::Changed => this.rebuild_rows(cx),
                TextInputEvent::Blurred => {}
            }),
        ];
        Self {
            input,
            replace,
            replace_open: false,
            roots: Vec::new(),
            host: Arc::new(LocalHost),
            case_sensitive: false,
            whole_word: false,
            regex: false,
            result: None,
            rows: Arc::default(),
            status: "Type a query and press Enter".into(),
            cancel: Arc::default(),
            task: None,
            open_buffers: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn set_open_buffers(&mut self, open_buffers: OpenBuffers) {
        self.open_buffers = Some(open_buffers);
    }

    pub fn set_roots(
        &mut self,
        host: Arc<dyn Host>,
        roots: Vec<WorkspaceRoot>,
        cx: &mut Context<Self>,
    ) {
        self.host = host;
        self.roots = roots;
        cx.notify();
    }

    pub fn focus(&mut self, prefill: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            if let Some(text) = prefill.filter(|t| !t.contains('\n') && !t.is_empty()) {
                input.set_text(text, cx);
            }
            let len = input.text().len();
            input.select_range(0..len, cx);
            input.focus(window, cx);
        });
    }

    /// Opens the replace field and focuses it (the query keeps its text,
    /// or takes `prefill`).
    pub fn focus_replace(
        &mut self,
        prefill: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(text) = prefill.filter(|t| !t.contains('\n') && !t.is_empty()) {
            self.input.update(cx, |input, cx| input.set_text(text, cx));
        }
        self.replace_open = true;
        self.rebuild_rows(cx);
        self.replace.update(cx, |input, cx| {
            let len = input.text().len();
            input.select_range(0..len, cx);
            input.focus(window, cx);
        });
    }

    fn query(&self, cx: &App) -> SearchQuery {
        SearchQuery {
            pattern: self.input.read(cx).text().to_string(),
            case_sensitive: self.case_sensitive,
            whole_word: self.whole_word,
            regex: self.regex,
        }
    }

    pub fn search(&mut self, cx: &mut Context<Self>) {
        if self.roots.is_empty() {
            self.status = "Open a folder to search in files".into();
            cx.notify();
            return;
        }
        let roots = self.roots.clone();
        let host = self.host.clone();
        let query = self.query(cx);
        self.cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        self.status = "Searching…".into();
        cx.notify();
        self.task = Some(cx.spawn(async move |this, cx| {
            let searched = query.clone();
            // Read here, not in `search`: a caller may be updating the
            // workspace the provider reads.
            let buffers = this
                .update(cx, |this, cx| {
                    this.open_buffers
                        .clone()
                        .map(|read| read(cx))
                        .unwrap_or_default()
                })
                .unwrap_or_default();
            let result = cx
                .background_executor()
                .spawn(async move {
                    search_roots_with(
                        host.fs(),
                        &roots,
                        &query,
                        &SearchLimits::default(),
                        &cancel,
                        &|_| true,
                        &buffers,
                    )
                    .map(merge_roots)
                })
                .await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(result) if !result.cancelled => {
                        let status = summary(&result);
                        this.result = Some((result, Some(searched)));
                        this.status = status.into();
                        this.rebuild_rows(cx);
                    }
                    Ok(_) => {}
                    Err(error) => {
                        this.result = None;
                        this.rows = Arc::default();
                        this.status = error.to_string().into();
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// The query of the shown results, compiled, with the replacement —
    /// when the replace field is open and the results can be replaced.
    fn replacing(&self, cx: &App) -> Option<(SearchQuery, CompiledQuery, String)> {
        if !self.replace_open {
            return None;
        }
        let query = self.result.as_ref()?.1.clone()?;
        let compiled = query.compile().ok()?;
        Some((query, compiled, self.replace.read(cx).text().to_string()))
    }

    /// Flattens the results (with replace previews) into rows.
    fn rebuild_rows(&mut self, cx: &mut Context<Self>) {
        let replacing = self.replacing(cx);
        let mut rows = Vec::new();
        if let Some((result, _)) = &self.result {
            for file in &result.files {
                rows.push(Row::File {
                    path: file.path.clone(),
                    count: file.matches.len(),
                });
                for m in &file.matches {
                    let preview = replacing.as_ref().map(|(_, compiled, replacement)| {
                        let (text, range) = preview_line(m, compiled, replacement);
                        (SharedString::from(text), range)
                    });
                    rows.push(Row::Match {
                        path: file.path.clone(),
                        line: m.line,
                        column: m.byte_range.start + m.line_offset,
                        text: m.line_text.clone().into(),
                        range: m.byte_range.clone(),
                        preview,
                    });
                }
            }
        }
        self.rows = Arc::new(rows);
        cx.notify();
    }

    /// Shows results found elsewhere (find all references) with `status`.
    pub fn show_results(
        &mut self,
        result: ProjectSearchResult,
        status: String,
        cx: &mut Context<Self>,
    ) {
        self.cancel.store(true, Ordering::Relaxed);
        self.task = None;
        self.result = Some((result, None));
        self.rebuild_rows(cx);
        self.status = status.into();
        cx.notify();
    }

    fn toggle(&mut self, which: u8, cx: &mut Context<Self>) {
        match which {
            0 => self.case_sensitive = !self.case_sensitive,
            1 => self.whole_word = !self.whole_word,
            _ => self.regex = !self.regex,
        }
        cx.notify();
    }

    fn toggle_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.replace_open {
            self.replace_open = false;
            self.rebuild_rows(cx);
        } else {
            self.focus_replace(None, window, cx);
        }
    }

    /// Asks the workspace to replace `target` in `files` (every file of
    /// the results when `files` is `None`).
    fn request_replace(
        &mut self,
        files: Option<Vec<PathBuf>>,
        target: ReplaceTarget,
        cx: &mut Context<Self>,
    ) {
        let Some((query, _, replacement)) = self.replacing(cx) else {
            return;
        };
        let files = files.unwrap_or_else(|| {
            self.result
                .as_ref()
                .map(|(r, _)| r.files.iter().map(|f| f.path.clone()).collect())
                .unwrap_or_default()
        });
        if files.is_empty() {
            return;
        }
        cx.emit(ProjectFindEvent::Replace {
            query,
            replacement,
            files,
            target,
        });
    }

    /// `path` as shown: relative to its root, after the root's label when
    /// there are several (`api/src/main.rs`).
    fn relative(&self, path: &Path) -> String {
        let labels = workspace_file::labels(&self.roots);
        let Some((root, label)) = self
            .roots
            .iter()
            .zip(labels)
            .filter(|(root, _)| path.starts_with(&root.path))
            .max_by_key(|(root, _)| root.path.components().count())
        else {
            return path.to_string_lossy().to_string();
        };
        let relative = path
            .strip_prefix(&root.path)
            .unwrap_or(path)
            .to_string_lossy()
            .to_string();
        if self.roots.len() > 1 {
            format!("{label}/{relative}")
        } else {
            relative
        }
    }
}

/// The roots' results as one, files grouped by root in root order.
fn merge_roots(found: Vec<ferrumeditor_core::project_search::RootMatches>) -> ProjectSearchResult {
    let mut all = ProjectSearchResult::default();
    for root in found {
        all.files.extend(root.result.files);
        all.total_matches += root.result.total_matches;
        all.files_searched += root.result.files_searched;
        all.truncated |= root.result.truncated;
        all.cancelled |= root.result.cancelled;
    }
    all
}

/// "3 results in 2 files".
fn summary(result: &ProjectSearchResult) -> String {
    format!(
        "{} result{} in {} file{}{}",
        result.total_matches,
        if result.total_matches == 1 { "" } else { "s" },
        result.files.len(),
        if result.files.len() == 1 { "" } else { "s" },
        if result.truncated {
            " (limit reached)"
        } else {
            ""
        }
    )
}

#[cfg(test)]
impl ProjectFind {
    pub fn result_rows(&self) -> usize {
        self.rows.len()
    }

    pub fn status(&self) -> SharedString {
        self.status.clone()
    }

    /// The "after" text of every match row (with the replace field open).
    pub fn previews(&self) -> Vec<String> {
        self.rows
            .iter()
            .filter_map(|r| match r {
                Row::Match { preview, .. } => preview.as_ref().map(|(t, _)| t.to_string()),
                Row::File { .. } => None,
            })
            .collect()
    }

    pub fn replace_open(&self) -> bool {
        self.replace_open
    }

    /// The file rows as shown, in order.
    pub fn file_labels(&self) -> Vec<String> {
        self.rows
            .iter()
            .filter_map(|r| match r {
                Row::File { path, .. } => Some(self.relative(path)),
                Row::Match { .. } => None,
            })
            .collect()
    }

    /// Emits an open event for the first match row.
    pub fn open_first_match(&mut self, cx: &mut Context<Self>) {
        if let Some(Row::Match {
            path, line, column, ..
        }) = self
            .rows
            .iter()
            .find(|r| matches!(r, Row::Match { .. }))
            .cloned()
        {
            cx.emit(ProjectFindEvent::Open { path, line, column });
        }
    }
}
