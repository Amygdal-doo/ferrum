//! Project-wide replace from the find-in-files panel. Open files are
//! edited through their editor (one undo step each, left unsaved like any
//! edit); files that are not open are rewritten on disk atomically and the
//! language servers are told. A notice gives the counts, and the panel
//! searches again so the results show what is left.

use std::path::PathBuf;

use ferrum_ui::prelude::*;
use ferrumeditor_core::find::SearchQuery;
use ferrumeditor_core::project_replace::{ReplaceTarget, replace_on_disk_with};

use super::Workspace;
use crate::lsp_store::LspStore;

/// What a replace changed.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ReplaceSummary {
    pub matches: usize,
    pub files: usize,
    /// Files rewritten on disk (not open).
    pub on_disk: Vec<PathBuf>,
    pub errors: Vec<String>,
}

impl ReplaceSummary {
    /// "Replaced 3 matches in 2 files (1 not open, saved directly)".
    pub fn message(&self) -> String {
        let plural = |n: usize| if n == 1 { "" } else { "s" };
        let mut message = format!(
            "Replaced {} match{} in {} file{}",
            self.matches,
            if self.matches == 1 { "" } else { "es" },
            self.files,
            plural(self.files)
        );
        if !self.on_disk.is_empty() {
            message.push_str(&format!(
                " ({} not open, saved directly)",
                self.on_disk.len()
            ));
        }
        if let Some(first) = self.errors.first() {
            message.push_str(&format!(
                "; {} file{} failed: {first}",
                self.errors.len(),
                plural(self.errors.len())
            ));
        }
        message
    }
}

impl Workspace {
    pub(super) fn replace_in_files(
        &mut self,
        query: &SearchQuery,
        replacement: &str,
        files: &[PathBuf],
        target: ReplaceTarget,
        cx: &mut Context<Self>,
    ) -> ReplaceSummary {
        let mut summary = ReplaceSummary::default();
        let compiled = match query.compile() {
            Ok(compiled) => compiled,
            Err(error) => {
                summary.errors.push(error.to_string());
                return summary;
            }
        };
        for path in files {
            let replaced = if let Some(editor) = self.editor_for(path, cx) {
                editor.update(cx, |e, cx| {
                    e.replace_matches(&compiled, replacement, target, cx)
                })
            } else {
                match replace_on_disk_with(self.host.fs(), path, &compiled, replacement, target) {
                    Ok(count) => {
                        if count > 0 {
                            summary.on_disk.push(path.clone());
                        }
                        count
                    }
                    Err(error) => {
                        summary.errors.push(error);
                        continue;
                    }
                }
            };
            if replaced > 0 {
                summary.matches += replaced;
                summary.files += 1;
            }
        }
        if let Some(store) = LspStore::global(cx) {
            store.read(cx).files_changed(&summary.on_disk);
        }
        cx.notify();
        summary
    }

    /// The panel asked for a replace: do it, report, search again.
    pub(super) fn replace_from_panel(
        &mut self,
        query: &SearchQuery,
        replacement: &str,
        files: &[PathBuf],
        target: ReplaceTarget,
        cx: &mut Context<Self>,
    ) {
        let summary = self.replace_in_files(query, replacement, files, target, cx);
        if summary.matches == 0 && summary.errors.is_empty() {
            self.info("Nothing to replace: the results are out of date", cx);
        } else if summary.errors.is_empty() {
            self.info(summary.message(), cx);
        } else {
            self.error(summary.message(), cx);
        }
        self.project_find.update(cx, |panel, cx| panel.search(cx));
    }

    /// Path → text of every open file with unsaved edits.
    pub(super) fn dirty_buffers(&self, cx: &App) -> std::collections::HashMap<PathBuf, String> {
        self.all_editors()
            .into_iter()
            .filter_map(|editor| {
                let editor = editor.read(cx);
                let path = editor.path.clone()?;
                editor.is_dirty().then(|| (path, editor.state.text()))
            })
            .collect()
    }

    /// `find-in-files:replace`: the panel with its replace field focused.
    pub(super) fn show_project_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prefill = self
            .active_editor()
            .and_then(|e| e.read(cx).selected_text());
        self.project_find_visible = true;
        self.project_find
            .update(cx, |pf, cx| pf.focus_replace(prefill, window, cx));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_messages() {
        let summary = ReplaceSummary {
            matches: 3,
            files: 2,
            on_disk: vec![PathBuf::from("/a")],
            errors: Vec::new(),
        };
        assert_eq!(
            summary.message(),
            "Replaced 3 matches in 2 files (1 not open, saved directly)"
        );
        let one = ReplaceSummary {
            matches: 1,
            files: 1,
            on_disk: Vec::new(),
            errors: vec!["/b: denied".into()],
        };
        assert_eq!(
            one.message(),
            "Replaced 1 match in 1 file; 1 file failed: /b: denied"
        );
    }
}
