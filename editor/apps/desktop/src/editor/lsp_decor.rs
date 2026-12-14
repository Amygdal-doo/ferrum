//! What the language server draws over the text — inlay hints here,
//! semantic tokens in `semantic`, the lightbulb and the other occurrences
//! of the symbol in `lsp_assist` — and when each is asked for. Prepaint
//! calls [`EditorView::schedule_lsp_decorations`] with the visible rows,
//! so hints follow scrolling and everything is asked again after edits
//! (debounced). Between an edit and the next answer, what is shown
//! follows the edits.

use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use ferrumeditor_core::lsp::features::has_capability;
use ferrumeditor_core::lsp::inlay::{hints_to_offsets, inlay_hint_params, parse_inlay_hints};
use ferrumeditor_core::lsp::sync::follow_edits;
use ferrumeditor_core::lsp::{Client, PositionEncoding};
use gpui::{Context, Task};

use super::EditorView;
use crate::settings::Settings;

/// Pause after typing before hints are asked again.
const INLAY_DEBOUNCE: Duration = Duration::from_millis(300);
/// Rows above and below the visible ones that hints are asked for.
const INLAY_MARGIN: usize = 100;

#[derive(Default)]
pub struct InlayState {
    /// Drawn at all ("Editor: Toggle Inlay Hints", `inlay_hints`).
    pub enabled: bool,
    /// (buffer offset, text) sorted by offset; they follow edits until the
    /// next answer.
    pub hints: Arc<Vec<(usize, String)>>,
    /// Buffer version `hints` are placed for.
    version: u64,
    /// Rows asked for and the buffer version asked at.
    requested: Option<(Range<usize>, u64)>,
    task: Option<Task<()>>,
}

impl InlayState {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            ..Default::default()
        }
    }
}

impl EditorView {
    /// The attached server when it is ready and offers `capability`.
    pub(super) fn ready_server(
        &self,
        capability: &str,
    ) -> Option<(Client, String, PositionEncoding)> {
        let doc = self.lsp.doc.as_ref()?;
        if !doc.ready || doc.client.is_stopped() {
            return None;
        }
        let capabilities = doc.client.capabilities()?;
        has_capability(&capabilities, capability).then(|| {
            (
                doc.client.clone(),
                doc.uri.clone(),
                doc.client.position_encoding(),
            )
        })
    }

    /// Prepaint: asks for whatever is missing or stale for the visible
    /// buffer rows.
    pub(super) fn schedule_lsp_decorations(
        &mut self,
        visible: Range<usize>,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self.lsp.doc.as_mut() else {
            return;
        };
        // A server that was ready before this file attached sends no
        // status change: notice it here.
        if !doc.ready {
            if !doc.client.is_ready() {
                return;
            }
            doc.ready = true;
        }
        self.schedule_inlay_hints(visible, cx);
        self.schedule_semantic_tokens(cx);
        self.schedule_caret_requests(cx);
    }

    /// After an edit: hints, tokens and highlights move with the text.
    pub(super) fn follow_lsp_decorations(&mut self) {
        let buffer = self.state.buffer();
        let version = buffer.version();
        if !self.inlays.hints.is_empty() && self.inlays.version != version {
            let edits = buffer.edits_since(self.inlays.version);
            let moved: Vec<(usize, String)> = edits
                .map(|edits| {
                    self.inlays
                        .hints
                        .iter()
                        .filter_map(|(at, text)| {
                            follow_edits(*at..*at, &edits).map(|r| (r.start, text.clone()))
                        })
                        .collect()
                })
                .unwrap_or_default();
            self.inlays.hints = Arc::new(moved);
        }
        self.inlays.version = version;
        self.follow_semantic_tokens();
        self.follow_document_highlights();
    }

    /// The document left its server (or the server went away).
    pub(super) fn clear_lsp_decorations(&mut self, cx: &mut Context<Self>) {
        self.inlays.hints = Arc::default();
        self.inlays.requested = None;
        self.inlays.task = None;
        self.clear_semantic_tokens();
        self.clear_assist();
        cx.notify();
    }

    /// `workspace/inlayHint/refresh` or `semanticTokens/refresh`: ask again.
    pub(super) fn invalidate_lsp_decorations(&mut self, cx: &mut Context<Self>) {
        self.inlays.requested = None;
        self.invalidate_semantic_tokens();
        cx.notify();
    }

    /// "Editor: Toggle Inlay Hints".
    pub(super) fn toggle_inlay_hints(&mut self, cx: &mut Context<Self>) {
        self.set_inlay_hints(!self.inlays.enabled, cx);
    }

    pub(super) fn set_inlay_hints(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.inlays.enabled == enabled {
            return;
        }
        self.inlays.enabled = enabled;
        self.inlays.hints = Arc::default();
        self.inlays.requested = None;
        self.inlays.task = None;
        cx.notify();
    }

    fn schedule_inlay_hints(&mut self, visible: Range<usize>, cx: &mut Context<Self>) {
        if !self.inlays.enabled {
            return;
        }
        let version = self.state.buffer().version();
        let edited = match &self.inlays.requested {
            Some((rows, asked)) if *asked == version => {
                if rows.start <= visible.start && visible.end <= rows.end {
                    return;
                }
                false
            }
            Some(_) => true,
            None => false,
        };
        if self.ready_server("inlayHintProvider").is_none() {
            return;
        }
        let line_count = self.state.buffer().line_count();
        let rows = visible.start.saturating_sub(INLAY_MARGIN)
            ..(visible.end + INLAY_MARGIN)
                .min(line_count)
                .max(visible.start + 1);
        self.inlays.requested = Some((rows.clone(), version));
        self.inlays.task = Some(cx.spawn(async move |this, cx| {
            if edited {
                cx.background_executor().timer(INLAY_DEBOUNCE).await;
            }
            let request = this
                .update(cx, |this, _| {
                    if this.state.buffer().version() != version {
                        // Typing went on: the next frame asks again.
                        return None;
                    }
                    this.flush_lsp_changes();
                    let (client, uri, encoding) = this.ready_server("inlayHintProvider")?;
                    let params = inlay_hint_params(&uri, this.state.buffer(), rows, encoding);
                    Some((client.request("textDocument/inlayHint", params), encoding))
                })
                .ok()
                .flatten();
            let Some((request, encoding)) = request else {
                return;
            };
            let result = request.await;
            this.update(cx, |this, cx| {
                if this.state.buffer().version() != version || !this.inlays.enabled {
                    return;
                }
                let Ok(value) = result else { return };
                let hints = parse_inlay_hints(&value);
                this.inlays.hints =
                    Arc::new(hints_to_offsets(this.state.buffer(), &hints, encoding));
                this.inlays.version = version;
                cx.notify();
            })
            .ok();
        }));
    }

    /// Hints in a row: those at buffer offsets `start..end` (and at `end`
    /// when the row ends its line).
    pub(super) fn inlays_in(
        &self,
        start: usize,
        end: usize,
        last_segment: bool,
    ) -> &[(usize, String)] {
        if !self.inlays.enabled {
            return &[];
        }
        let hints = self.inlays.hints.as_slice();
        let from = hints.partition_point(|(at, _)| *at < start);
        let to = hints.partition_point(|(at, _)| *at < end || (last_segment && *at == end));
        &hints[from..to.max(from)]
    }

    /// Re-reads `inlay_hints` after config.toml changed.
    pub(super) fn apply_inlay_setting(&mut self, cx: &mut Context<Self>) {
        let enabled = cx.global::<Settings>().config.inlay_hints;
        self.set_inlay_hints(enabled, cx);
    }
}

#[cfg(test)]
impl EditorView {
    /// The inlay hints as (buffer offset, text).
    pub fn inlay_hints(&self) -> Vec<(usize, String)> {
        self.inlays.hints.as_ref().clone()
    }
}
