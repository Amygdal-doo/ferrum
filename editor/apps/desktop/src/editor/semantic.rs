//! Semantic highlighting: the server's semantic tokens (whole document,
//! by delta when it can) mapped onto the theme's syntax names and laid
//! over the tree-sitter highlights (`semantic_highlighting`).

use std::sync::Arc;
use std::time::Duration;

use ferrumeditor_core::highlight::{HighlightSpan, overlay};
use ferrumeditor_core::lsp::semantic::{
    Legend, supports_delta, tokens_from_answer, tokens_to_spans,
};
use ferrumeditor_core::lsp::sync::follow_edits;
use gpui::{Context, Task};
use serde_json::json;

use super::EditorView;
use crate::settings::Settings;

/// Pause after typing before tokens are asked again.
const SEMANTIC_DEBOUNCE: Duration = Duration::from_millis(400);

#[derive(Default)]
pub struct SemanticState {
    /// Token spans over the buffer; they follow edits until the next answer.
    spans: Arc<Vec<HighlightSpan>>,
    /// Buffer version `spans` are placed for.
    version: u64,
    /// The last answer's packed data and id, for `/full/delta`.
    data: Vec<u32>,
    result_id: Option<String>,
    /// Buffer version last asked for.
    requested: Option<u64>,
    task: Option<Task<()>>,
    /// Tree-sitter highlights with the tokens over them, drawn by prepaint.
    pub merged: Arc<Vec<HighlightSpan>>,
}

impl EditorView {
    /// The highlights to draw: tree-sitter's, with semantic tokens over
    /// them when there are any.
    pub(super) fn drawn_highlights(&self) -> Arc<Vec<HighlightSpan>> {
        if self.semantic.spans.is_empty() {
            self.highlights.clone()
        } else {
            self.semantic.merged.clone()
        }
    }

    /// Rebuilds the merged highlights (new tree-sitter spans or tokens).
    pub(super) fn merge_semantic_tokens(&mut self) {
        self.semantic.merged = if self.semantic.spans.is_empty() {
            Arc::default()
        } else {
            Arc::new(overlay(&self.highlights, &self.semantic.spans))
        };
    }

    pub(super) fn follow_semantic_tokens(&mut self) {
        let buffer = self.state.buffer();
        let version = buffer.version();
        if !self.semantic.spans.is_empty() && self.semantic.version != version {
            let moved: Vec<HighlightSpan> = buffer
                .edits_since(self.semantic.version)
                .map(|edits| {
                    self.semantic
                        .spans
                        .iter()
                        .filter_map(|s| {
                            follow_edits(s.range.clone(), &edits).map(|range| HighlightSpan {
                                range,
                                kind: s.kind,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            self.semantic.spans = Arc::new(moved);
        }
        self.semantic.version = version;
    }

    pub(super) fn clear_semantic_tokens(&mut self) {
        self.semantic = SemanticState::default();
    }

    pub(super) fn invalidate_semantic_tokens(&mut self) {
        self.semantic.requested = None;
    }

    /// Asks for the tokens when the buffer changed since the last answer
    /// (debounced after typing).
    pub(super) fn schedule_semantic_tokens(&mut self, cx: &mut Context<Self>) {
        let enabled = cx.global::<Settings>().config.semantic_highlighting;
        if !enabled {
            if !self.semantic.spans.is_empty() {
                self.clear_semantic_tokens();
                cx.notify();
            }
            return;
        }
        let version = self.state.buffer().version();
        if self.semantic.requested == Some(version) {
            return;
        }
        let edited = self.semantic.requested.is_some();
        let Some((client, _, _)) = self.ready_server("semanticTokensProvider") else {
            return;
        };
        let Some(legend) = client
            .capabilities()
            .as_ref()
            .and_then(Legend::from_capabilities)
        else {
            return;
        };
        self.semantic.requested = Some(version);
        self.semantic.task = Some(cx.spawn(async move |this, cx| {
            if edited {
                cx.background_executor().timer(SEMANTIC_DEBOUNCE).await;
            }
            let request = this
                .update(cx, |this, _| {
                    if this.state.buffer().version() != version {
                        return None;
                    }
                    this.flush_lsp_changes();
                    let (client, uri, encoding) = this.ready_server("semanticTokensProvider")?;
                    let delta = this
                        .semantic
                        .result_id
                        .clone()
                        .filter(|_| client.capabilities().is_some_and(|c| supports_delta(&c)));
                    let request = match delta {
                        Some(previous) => client.request(
                            "textDocument/semanticTokens/full/delta",
                            json!({ "textDocument": { "uri": uri }, "previousResultId": previous }),
                        ),
                        None => client.request(
                            "textDocument/semanticTokens/full",
                            json!({ "textDocument": { "uri": uri } }),
                        ),
                    };
                    // Positions in the answer are for this text.
                    Some((request, encoding, this.state.buffer().clone()))
                })
                .ok()
                .flatten();
            let Some((request, encoding, snapshot)) = request else {
                return;
            };
            let result = request.await;
            this.update(cx, |this, cx| {
                let Ok(value) = result else {
                    // A failed delta: start over with the whole document.
                    this.semantic.result_id = None;
                    return;
                };
                let Some((result_id, data)) = tokens_from_answer(&value, &this.semantic.data)
                else {
                    this.semantic.result_id = None;
                    return;
                };
                let spans = tokens_to_spans(&snapshot, &data, &legend, encoding);
                this.semantic.data = data;
                this.semantic.result_id = result_id;
                this.semantic.spans = Arc::new(spans);
                this.semantic.version = snapshot.version();
                // Typing since the request: move the tokens along.
                this.follow_semantic_tokens();
                this.merge_semantic_tokens();
                cx.notify();
            })
            .ok();
        }));
    }
}

#[cfg(test)]
impl EditorView {
    /// Semantic token spans as (text, highlight name).
    pub fn semantic_spans(&self) -> Vec<(String, &'static str)> {
        self.semantic
            .spans
            .iter()
            .map(|s| (self.state.buffer().slice(s.range.clone()), s.name()))
            .collect()
    }

    /// The highlight name drawn at `offset` (tree-sitter or semantic).
    pub fn drawn_highlight_at(&self, offset: usize) -> Option<&'static str> {
        self.drawn_highlights()
            .iter()
            .find(|s| s.range.start <= offset && offset < s.range.end)
            .map(|s| s.name())
    }
}
