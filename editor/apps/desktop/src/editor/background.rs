//! Background work for an editor: tree-sitter highlighting (with the
//! foldable regions, the outline and the bracket pairs), git line marks,
//! hunks and the blame's line map, debounced and computed off the main
//! thread on a snapshot.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use ferrumeditor_core::{bracket_pairs, folding, git, git_blame, git_hunks, highlight, symbols};
use gpui::Context;

use super::{EditorView, HIGHLIGHT_LIMIT};

const HIGHLIGHT_DEBOUNCE: Duration = Duration::from_millis(20);
const GIT_DEBOUNCE: Duration = Duration::from_millis(250);

impl EditorView {
    pub(crate) fn schedule_highlight(&mut self, cx: &mut Context<Self>) {
        let version = self.state.buffer().version();
        if self.highlight_version == Some(version) {
            return;
        }
        let language = self.state.language;
        if !highlight::supports(language) || self.state.buffer().len() > HIGHLIGHT_LIMIT {
            self.highlights = Arc::default();
            self.brackets = Arc::default();
            self.merge_semantic_tokens();
            self.fold_regions = Arc::default();
            self.set_syntax_symbols(Vec::new(), cx);
            self.highlight_version = Some(version);
            self.highlight_task = None;
            return;
        }
        self.highlight_cancel.store(1, Ordering::Relaxed);
        let cancel = Arc::new(AtomicUsize::new(0));
        self.highlight_cancel = cancel.clone();
        let text = self.state.text();
        let first = self.highlight_version.is_none();
        self.highlight_task = Some(cx.spawn(async move |this, cx| {
            if !first {
                cx.background_executor().timer(HIGHLIGHT_DEBOUNCE).await;
            }
            let flag = cancel.clone();
            let (spans, regions, outline, brackets) = cx
                .background_executor()
                .spawn(async move {
                    let spans = highlight::highlight(language, &text, Some(&flag));
                    let tree = highlight::parse_tree(language, &text);
                    let regions = tree
                        .as_ref()
                        .map(|t| folding::fold_regions_in(t, &text))
                        .unwrap_or_default();
                    let outline = tree
                        .as_ref()
                        .map(|t| symbols::outline_in(t, language, &text))
                        .unwrap_or_default();
                    let brackets = bracket_pairs::bracket_pairs(&text, &spans);
                    (spans, regions, outline, brackets)
                })
                .await;
            if cancel.load(Ordering::Relaxed) != 0 {
                return;
            }
            this.update(cx, |this, cx| {
                this.highlights = Arc::new(spans);
                this.brackets = Arc::new(brackets);
                this.merge_semantic_tokens();
                this.fold_regions = Arc::new(regions);
                this.set_syntax_symbols(outline, cx);
                this.highlight_version = Some(version);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Reads the file's HEAD version (if it is tracked) and recomputes marks.
    pub(crate) fn load_git_base(&mut self, cx: &mut Context<Self>) {
        let (Some(repo), Some(path)) = (self.git_repo.clone(), self.path.clone()) else {
            self.git_base = None;
            self.git_marks = Arc::default();
            self.git_ui = Default::default();
            return;
        };
        let host = self.host.clone();
        self.git_task = Some(cx.spawn(async move |this, cx| {
            let base = cx
                .background_executor()
                .spawn(async move { git::head_contents_with(&*host, &repo, &path) })
                .await;
            this.update(cx, |this, cx| {
                this.git_base = base.map(Arc::new);
                this.git_version = None;
                this.schedule_git_diff(cx);
                this.load_blame(cx);
            })
            .ok();
        }));
    }

    pub(crate) fn schedule_git_diff(&mut self, cx: &mut Context<Self>) {
        let Some(base) = self.git_base.clone() else {
            if !self.git_marks.is_empty() || self.git_ui.popover.is_some() {
                self.git_marks = Arc::default();
                self.git_ui.hunks = Arc::default();
                self.git_ui.popover = None;
                cx.notify();
            }
            return;
        };
        let version = self.state.buffer().version();
        if self.git_version == Some(version) {
            return;
        }
        // A popover's hunk may no longer match the text.
        self.git_ui.popover = None;
        let text = self.state.text();
        let immediate = self.git_version.is_none();
        let blamed = self.git_ui.blame.map_source(version);
        self.git_task = Some(cx.spawn(async move |this, cx| {
            if !immediate {
                cx.background_executor().timer(GIT_DEBOUNCE).await;
            }
            let (marks, hunks, blame_map) = cx
                .background_executor()
                .spawn(async move {
                    let blame_map = blamed.map(|blamed| {
                        git_blame::line_map(&blamed, &text, super::blame::DIRTY_LIMIT)
                    });
                    (
                        git::diff_marks(&base, &text),
                        git_hunks::diff_hunks(&base, &text),
                        blame_map,
                    )
                })
                .await;
            this.update(cx, |this, cx| {
                this.git_marks = Arc::new(marks);
                this.git_ui.hunks = Arc::new(hunks);
                if let Some(map) = blame_map {
                    this.git_ui.blame.set_map(map);
                }
                this.git_version = Some(version);
                cx.notify();
            })
            .ok();
        }));
    }
}
