//! Help around the caret from the language server: the lightbulb in the
//! gutter when code actions exist on the caret's line (a click opens the
//! Cmd+. picker), the other occurrences of the symbol at the caret
//! (`documentHighlight`), formatting the selection
//! (`rangeFormatting`) and formatting as you type (`onTypeFormatting`,
//! `format_on_type`).

use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use ferrumeditor_core::lsp::assist::{
    HighlightKind, formatting_options, on_type_triggers, parse_document_highlights,
};
use ferrumeditor_core::lsp::edit::parse_text_edits;
use ferrumeditor_core::lsp::features::parse_code_actions;
use ferrumeditor_core::lsp::position::{offset_to_position, range_to_offsets};
use ferrumeditor_core::lsp::sync::follow_edits;
use gpui::{Context, Task};
use serde_json::{Value, json};

use super::{EditorEvent, EditorView};
use crate::settings::Settings;

/// Pause after the caret settles before the lightbulb and the highlights
/// are asked for.
const CARET_DEBOUNCE: Duration = Duration::from_millis(250);

#[derive(Default)]
pub struct AssistState {
    /// (buffer version, caret, anchor) the caret requests were made for.
    caret: Option<(u64, usize, usize)>,
    /// Buffer row showing the lightbulb.
    pub bulb: Option<usize>,
    /// Other occurrences of the symbol at the caret (`true` = written).
    pub highlights: Arc<Vec<(Range<usize>, bool)>>,
    highlights_version: u64,
    caret_task: Option<Task<()>>,
    format_task: Option<Task<()>>,
}

impl EditorView {
    pub(super) fn clear_assist(&mut self) {
        self.assist = AssistState::default();
    }

    pub(super) fn follow_document_highlights(&mut self) {
        let buffer = self.state.buffer();
        let version = buffer.version();
        if !self.assist.highlights.is_empty() && self.assist.highlights_version != version {
            let moved: Vec<(Range<usize>, bool)> = buffer
                .edits_since(self.assist.highlights_version)
                .map(|edits| {
                    self.assist
                        .highlights
                        .iter()
                        .filter_map(|(r, w)| follow_edits(r.clone(), &edits).map(|r| (r, *w)))
                        .collect()
                })
                .unwrap_or_default();
            self.assist.highlights = Arc::new(moved);
        }
        self.assist.highlights_version = version;
    }

    /// When the caret moved or the text changed: hides what no longer
    /// applies, then asks again after a pause.
    pub(super) fn schedule_caret_requests(&mut self, cx: &mut Context<Self>) {
        let primary = self.state.primary();
        let version = self.state.buffer().version();
        let key = (version, primary.head, primary.anchor);
        if self.assist.caret == Some(key) {
            return;
        }
        self.assist.caret = Some(key);
        let head = primary.head;
        let row = self.state.buffer().row_of(head);
        if self.assist.bulb.is_some_and(|b| b != row) {
            self.assist.bulb = None;
            cx.notify();
        }
        if !self
            .assist
            .highlights
            .iter()
            .any(|(r, _)| r.start <= head && head <= r.end)
            && !self.assist.highlights.is_empty()
        {
            self.assist.highlights = Arc::default();
            cx.notify();
        }
        let wants_bulb = self.ready_server("codeActionProvider").is_some();
        let wants_highlights = self.ready_server("documentHighlightProvider").is_some();
        if !wants_bulb && !wants_highlights {
            self.assist.caret_task = None;
            return;
        }
        self.assist.caret_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CARET_DEBOUNCE).await;
            let requests = this
                .update(cx, |this, _| {
                    if this.assist.caret != Some(key) {
                        return None;
                    }
                    this.flush_lsp_changes();
                    let bulb = wants_bulb.then(|| this.code_actions_request()).flatten();
                    let highlights = if wants_highlights && primary.is_empty() {
                        this.ready_server("documentHighlightProvider")
                            .zip(this.position_params(head))
                            .map(|((client, _, encoding), params)| {
                                (
                                    client.request("textDocument/documentHighlight", params),
                                    encoding,
                                )
                            })
                    } else {
                        None
                    };
                    Some((bulb, highlights))
                })
                .ok()
                .flatten();
            let Some((bulb, highlights)) = requests else {
                return;
            };
            if let Some(request) = bulb {
                let result = request.await;
                this.update(cx, |this, cx| {
                    if this.assist.caret != Some(key) {
                        return;
                    }
                    let any = result
                        .as_ref()
                        .is_ok_and(|value| !parse_code_actions(value).is_empty());
                    let bulb = any.then_some(row);
                    if this.assist.bulb != bulb {
                        this.assist.bulb = bulb;
                        cx.notify();
                    }
                })
                .ok();
            }
            if let Some((request, encoding)) = highlights {
                let result = request.await;
                this.update(cx, |this, cx| {
                    if this.assist.caret != Some(key) {
                        return;
                    }
                    let buffer = this.state.buffer();
                    let list: Vec<(Range<usize>, bool)> = result
                        .map(|value| parse_document_highlights(&value))
                        .unwrap_or_default()
                        .into_iter()
                        .map(|(range, kind)| {
                            (
                                range_to_offsets(buffer, range, encoding),
                                kind == HighlightKind::Write,
                            )
                        })
                        .filter(|(range, _)| !range.is_empty())
                        .collect();
                    this.assist.highlights = Arc::new(list);
                    this.assist.highlights_version = version;
                    cx.notify();
                })
                .ok();
            }
        }));
    }

    /// `textDocument/codeAction` for the selection with the problems under
    /// it, as the lightbulb asks (automatic trigger).
    fn code_actions_request(
        &self,
    ) -> Option<impl std::future::Future<Output = Result<Value, String>> + use<>> {
        let (client, uri, encoding) = self.ready_server("codeActionProvider")?;
        let selection = self.state.primary();
        let (start, end) = (selection.start(), selection.end());
        let diagnostics: Vec<Value> = self
            .lsp
            .diagnostics
            .iter()
            .filter(|d| d.range.start <= end && start <= d.range.end && !d.raw.is_null())
            .map(|d| d.raw.clone())
            .collect();
        let buffer = self.state.buffer();
        Some(client.request(
            "textDocument/codeAction",
            json!({
                "textDocument": { "uri": uri },
                "range": {
                    "start": offset_to_position(buffer, start, encoding).to_json(),
                    "end": offset_to_position(buffer, end, encoding).to_json(),
                },
                "context": { "diagnostics": diagnostics, "triggerKind": 2 },
            }),
        ))
    }

    /// A click on the lightbulb: the Cmd+. picker.
    pub(super) fn lightbulb_clicked(&mut self, row: usize, cx: &mut Context<Self>) -> bool {
        if self.assist.bulb != Some(row) {
            return false;
        }
        self.show_code_actions(cx);
        true
    }

    // ----- Formatting a selection / while typing ---------------------------------------

    /// "Editor: Format Selection" (Cmd+K Cmd+F): the selection, or the
    /// caret's line when nothing is selected.
    pub(super) fn format_selection(&mut self, cx: &mut Context<Self>) {
        if !self.ready_for("documentRangeFormattingProvider", "format a selection", cx) {
            return;
        }
        let Some((client, uri, encoding)) = self.ready_server("documentRangeFormattingProvider")
        else {
            return;
        };
        let buffer = self.state.buffer();
        let selection = self.state.primary();
        let range = if selection.is_empty() {
            buffer.line_range(buffer.row_of(selection.head))
        } else {
            selection.range()
        };
        let settings = &self.state.settings;
        let request = client.request(
            "textDocument/rangeFormatting",
            json!({
                "textDocument": { "uri": uri },
                "range": {
                    "start": offset_to_position(buffer, range.start, encoding).to_json(),
                    "end": offset_to_position(buffer, range.end, encoding).to_json(),
                },
                "options": formatting_options(settings.tab_size, settings.soft_tabs),
            }),
        );
        let version = buffer.version();
        self.assist.format_task = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |this, cx| {
                if this.state.buffer().version() != version {
                    return;
                }
                let applied = result.and_then(|value| {
                    this.apply_lsp_edits(&parse_text_edits(&value), encoding, cx)
                });
                match applied {
                    Ok(0) => cx.emit(EditorEvent::Notice("Already formatted".to_string())),
                    Ok(_) => {}
                    Err(error) => {
                        cx.emit(EditorEvent::Notice(format!("Formatting failed: {error}")));
                    }
                }
            })
            .ok();
        }));
    }

    /// After typing (or Enter): the server formats around the caret when
    /// `typed` ends with one of its trigger characters.
    pub(super) fn format_on_type(&mut self, typed: &str, cx: &mut Context<Self>) {
        if !cx.global::<Settings>().config.format_on_type || self.state.selections().len() != 1 {
            return;
        }
        let Some(last) = typed.chars().next_back() else {
            return;
        };
        let Some((client, uri, encoding)) = self.ready_server("documentOnTypeFormattingProvider")
        else {
            return;
        };
        let triggers = client
            .capabilities()
            .map(|c| on_type_triggers(&c))
            .unwrap_or_default();
        if !triggers.iter().any(|t| t == &last.to_string()) {
            return;
        }
        self.flush_lsp_changes();
        let buffer = self.state.buffer();
        let head = self.state.primary().head;
        let settings = &self.state.settings;
        let request = client.request(
            "textDocument/onTypeFormatting",
            json!({
                "textDocument": { "uri": uri },
                "position": offset_to_position(buffer, head, encoding).to_json(),
                "ch": last.to_string(),
                "options": formatting_options(settings.tab_size, settings.soft_tabs),
            }),
        );
        let version = buffer.version();
        self.assist.format_task = Some(cx.spawn(async move |this, cx| {
            let Ok(value) = request.await else { return };
            this.update(cx, |this, cx| {
                // Typing meanwhile wins.
                if this.state.buffer().version() == version {
                    this.apply_lsp_edits(&parse_text_edits(&value), encoding, cx)
                        .ok();
                }
            })
            .ok();
        }));
    }
}

#[cfg(test)]
impl EditorView {
    /// The row showing the lightbulb.
    pub fn lightbulb_row(&self) -> Option<usize> {
        self.assist.bulb
    }

    /// The highlighted occurrences as (text, written).
    pub fn document_highlights(&self) -> Vec<(String, bool)> {
        self.assist
            .highlights
            .iter()
            .map(|(r, w)| (self.state.buffer().slice(r.clone()), *w))
            .collect()
    }
}
