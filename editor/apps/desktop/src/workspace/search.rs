//! Search Everywhere (Shift twice) and Find in files (⌘⇧F) in the shared
//! search modal: files, commands, settings and text across the project
//! (every root folder of a multi-root workspace, labelled by root).
//! Find in files' Semantic toggle ranks chunks of the codebase index
//! (`ferrumagent_index`) instead, the index the agent's `codebase_search`
//! uses; file changes keep it current.

use std::path::PathBuf;
use std::sync::Arc;

use ferrum_ui::prelude::*;
use ferrum_ui::search::{
    SearchCategory, SearchEvent, SearchItem, SearchModal, SearchMode, TextHit, TextMatcher,
    TextSearcher,
};
use ferrumeditor_core::find::SearchQuery;
use ferrumeditor_core::host::Host;
use ferrumeditor_core::keymap::display_keys;
use ferrumeditor_core::project_search::{SearchLimits, search_roots_with};
use ferrumeditor_core::workspace_file::WorkspaceRoot;

use super::Workspace;
use crate::settings::Settings;

const MAC: bool = cfg!(target_os = "macos");
/// Prefix of command ids, so they are told from file paths.
const COMMAND: &str = "command:";

impl Workspace {
    /// Opens the search modal (or closes it when it is already open in the
    /// same mode).
    pub(super) fn toggle_search(
        &mut self,
        mode: SearchMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(search) = self.search.take()
            && search.read(cx).mode() == mode
        {
            self.focus_active(window, cx);
            cx.notify();
            return;
        }
        if self.root.is_some() && self.file_list.is_none() {
            self.load_file_list(cx);
        }
        let mut items = Vec::new();
        if mode == SearchMode::Everywhere {
            items = self.search_file_items();
            items.extend(self.search_command_items(cx));
        }
        let searcher = (!self.roots.is_empty())
            .then(|| project_searcher(self.host.clone(), self.roots.clone()));
        if mode == SearchMode::FindInFiles && searcher.is_none() {
            self.info("Open a folder first (⌘⇧O)", cx);
            return;
        }
        let prefill = self
            .active_editor()
            .and_then(|e| e.read(cx).selected_text())
            .filter(|t| !t.contains('\n'));
        // The codebase index reads this machine's files.
        let semantic = (mode == SearchMode::FindInFiles && self.host.id().is_local())
            .then(|| self.root.clone().map(semantic_searcher))
            .flatten();
        let search = cx.new(|cx| {
            let modal = SearchModal::new(mode, "Files", items, searcher, window, cx);
            match semantic {
                Some(semantic) => modal.semantic_searcher(semantic),
                None => modal,
            }
        });
        if let Some(text) = prefill {
            search.update(cx, |s, cx| s.set_query(&text, window, cx));
        }
        let subscription = cx.subscribe_in(&search, window, Self::on_search_event);
        self._subscriptions.push(subscription);
        self.search = Some(search);
        cx.notify();
    }

    /// Hands a finished file walk to an open Search Everywhere.
    pub(super) fn refresh_search_files(&mut self, cx: &mut Context<Self>) {
        let Some(search) = self.search.clone() else {
            return;
        };
        if search.read(cx).mode() != SearchMode::Everywhere {
            return;
        }
        let mut items = self.search_file_items();
        items.extend(self.search_command_items(cx));
        search.update(cx, |s, cx| s.set_items(items, cx));
    }

    fn search_file_items(&self) -> Vec<SearchItem> {
        let Some(files) = self.file_list.clone() else {
            return Vec::new();
        };
        files
            .iter()
            .map(|file| {
                let item = SearchItem::new(
                    SearchCategory::Items,
                    file.relative.clone(),
                    file.path.to_string_lossy().to_string(),
                )
                .icon(IconName::File);
                match &file.root {
                    Some(root) => item.detail(root.clone()),
                    None => item,
                }
            })
            .collect()
    }

    fn search_command_items(&self, cx: &App) -> Vec<SearchItem> {
        let settings = cx.global::<Settings>();
        settings
            .commands
            .iter()
            .filter(|c| {
                !c.name.starts_with("editor:move-") && !c.name.starts_with("editor:select-to")
            })
            .map(|c| {
                let mut item = SearchItem::new(
                    SearchCategory::Actions,
                    c.title(),
                    format!("{COMMAND}{}", c.name),
                );
                if let Some(keys) = settings.keymap.keys_for(&c.name).first() {
                    item = item.keys(display_keys(keys, MAC));
                }
                item
            })
            .collect()
    }

    /// Re-indexes changed project files, once the code index is in use.
    pub(super) fn update_code_index(&self, paths: &[PathBuf], cx: &mut Context<Self>) {
        let Some(root) = self.root.clone().filter(|_| self.host.id().is_local()) else {
            return;
        };
        let Some(index) = ferrumagent_index::loaded(&root) else {
            return;
        };
        let paths: Vec<PathBuf> = paths
            .iter()
            .filter(|p| p.starts_with(&root))
            .filter(|p| !p.components().any(|c| c.as_os_str() == ".git"))
            .cloned()
            .collect();
        if paths.is_empty() {
            return;
        }
        cx.background_executor()
            .spawn(async move {
                index
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .update_paths(&paths);
            })
            .detach();
    }

    fn on_search_event(
        &mut self,
        _: &Entity<SearchModal>,
        event: &SearchEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search = None;
        self.focus_active(window, cx);
        cx.notify();
        match event {
            SearchEvent::Open(item) => match item.id.strip_prefix(COMMAND) {
                Some(command) => self.run_command(command, window, cx),
                None => {
                    let path = PathBuf::from(item.id.as_ref());
                    self.open_file_at(&path, None, None, window, cx);
                }
            },
            SearchEvent::OpenHit(hit) => {
                let path = PathBuf::from(hit.source.as_ref());
                self.open_file_at(&path, Some(hit.line), Some(hit.column), window, cx);
            }
            SearchEvent::Dismissed => {}
        }
    }
}

/// Text search over the roots' files (respecting `.gitignore`); with
/// several roots each file reads `root/path`.
fn project_searcher(host: Arc<dyn Host>, roots: Vec<WorkspaceRoot>) -> TextSearcher {
    Arc::new(move |query, cancel, limit| {
        let matcher = TextMatcher::new(query)?;
        let search = SearchQuery {
            pattern: query.text.clone(),
            case_sensitive: query.case_sensitive,
            whole_word: query.whole_word,
            regex: query.regex,
        };
        let limits = SearchLimits {
            max_results: limit,
            ..SearchLimits::default()
        };
        let allow = |rel: &std::path::Path| matcher.allows(&rel.to_string_lossy());
        let found = search_roots_with(
            host.fs(),
            &roots,
            &search,
            &limits,
            cancel,
            &allow,
            &Default::default(),
        )
        .map_err(|e| anyhow::anyhow!("{e}"))?;
        let multi = roots.len() > 1;
        let mut hits = Vec::new();
        let files = found.into_iter().flat_map(|r| {
            let (root, label) = (r.root, r.label);
            let files = r.result.files.into_iter();
            files.map(move |file| (root.clone(), label.clone(), file))
        });
        for (root, root_label, file) in files {
            let relative = file
                .path
                .strip_prefix(&root)
                .unwrap_or(&file.path)
                .to_string_lossy()
                .to_string();
            let label = if multi {
                format!("{root_label}/{relative}")
            } else {
                relative
            };
            let source = file.path.to_string_lossy().to_string();
            for m in file.matches {
                hits.push(TextHit {
                    source: source.clone().into(),
                    source_label: label.clone().into(),
                    line: m.line,
                    column: m.byte_range.start + m.line_offset,
                    preview: m.line_text.into(),
                    range: m.byte_range,
                });
            }
        }
        Ok(hits)
    })
}

/// Ranked chunks of the codebase index, each shown at its best line.
pub(crate) fn semantic_searcher(root: PathBuf) -> TextSearcher {
    Arc::new(move |query, cancel, limit| {
        // Only the mask applies: case, whole word and regex are text options.
        let mask = TextMatcher::new(&ferrum_ui::search::TextQuery {
            text: "-".into(),
            mask: query.mask.clone(),
            ..Default::default()
        })?;
        let ranked = ferrumagent_index::search_project(&root, &query.text, limit * 2);
        let mut hits = Vec::new();
        for hit in ranked {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) || hits.len() >= limit {
                break;
            }
            if !mask.allows(&hit.path) {
                continue;
            }
            let path = root.join(&hit.path);
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let (line, preview, range) = ferrumagent_index::best_line(&text, &hit, &query.text);
            let what = hit
                .symbol
                .as_deref()
                .map_or(String::new(), |s| format!(" · {s}"));
            hits.push(TextHit {
                source: path.to_string_lossy().to_string().into(),
                source_label: format!("{}:{}-{}{what}", hit.path, hit.start_line + 1, hit.end_line)
                    .into(),
                line,
                column: range.start,
                preview: preview.chars().take(300).collect::<String>().into(),
                range,
            });
        }
        Ok(hits)
    })
}

#[cfg(test)]
impl Workspace {
    /// What Find in files (text) lists for `text`: (where, line text).
    pub fn text_search(&self, text: &str) -> anyhow::Result<Vec<(String, String)>> {
        let query = ferrum_ui::search::TextQuery {
            text: text.into(),
            ..Default::default()
        };
        let hits = project_searcher(self.host.clone(), self.roots.clone())(
            &query,
            &std::sync::atomic::AtomicBool::new(false),
            100,
        )?;
        Ok(hits
            .into_iter()
            .map(|h| (h.source_label.to_string(), h.preview.to_string()))
            .collect())
    }

    /// The Search Everywhere file items: (title, detail).
    pub fn search_files(&self) -> Vec<(String, String)> {
        self.search_file_items()
            .into_iter()
            .map(|i| (i.title.to_string(), i.detail.to_string()))
            .collect()
    }

    /// What Find in files' Semantic toggle lists for `text` (and `mask`).
    pub fn semantic_search(&self, text: &str, mask: &str) -> anyhow::Result<Vec<TextHit>> {
        let root = self
            .root
            .clone()
            .ok_or_else(|| anyhow::anyhow!("no folder"))?;
        let query = ferrum_ui::search::TextQuery {
            text: text.into(),
            mask: mask.into(),
            ..Default::default()
        };
        semantic_searcher(root)(&query, &std::sync::atomic::AtomicBool::new(false), 20)
    }
}
