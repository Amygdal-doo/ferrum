//! Editing help around the caret: expand / shrink selection (the server's
//! selection ranges, else the syntax tree), linked editing (typing in an
//! HTML / JSX tag name renames its partner) and Emmet abbreviations on Tab.

use std::ops::Range;
use std::time::Duration;

use ferrumeditor_core::emmet::{self, Syntax};
use ferrumeditor_core::language::Language;
use ferrumeditor_core::lsp::editing::{
    LinkedWord, expand_range, linked_mirror_edits, parse_linked_ranges, parse_selection_ranges,
    syntax_ranges, transform_ranges,
};
use ferrumeditor_core::lsp::features::has_capability;
use ferrumeditor_core::lsp::position::{offset_to_position, range_to_offsets};
use ferrumeditor_core::selection::Selection;
use gpui::{Context, Task};
use serde_json::{Value, json};

use super::lsp::identifier_at;
use super::{EditorEvent, EditorView, HIGHLIGHT_LIMIT};
use crate::settings::Settings;

/// Pause after the caret moves before asking for linked editing ranges.
const LINKED_DELAY: Duration = Duration::from_millis(60);

/// Linked editing ranges and the buffer version they are for.
struct Linked {
    ranges: Vec<Range<usize>>,
    version: u64,
    word: LinkedWord,
}

/// The linked ranges just before an edit, to mirror it afterwards.
pub(super) struct LinkedBefore {
    ranges: Vec<Range<usize>>,
    version: u64,
}

#[derive(Default)]
pub struct LspEditing {
    /// Selections before each expand, for shrinking back.
    selection_stack: Vec<Vec<Selection>>,
    /// The selections the last expand (or shrink) left.
    expanded: Vec<Selection>,
    selection_task: Option<Task<()>>,
    linked: Option<Linked>,
    /// (buffer version, caret) linked ranges were last looked up for.
    linked_key: Option<(u64, usize)>,
    linked_task: Option<Task<()>>,
}

impl EditorView {
    fn server_offers(&self, capability: &str) -> bool {
        self.lsp.doc.as_ref().is_some_and(|d| {
            d.client.is_ready()
                && d.client
                    .capabilities()
                    .is_some_and(|c| has_capability(&c, capability))
        })
    }

    // ----- Expand / shrink selection -------------------------------------------

    /// ⌃⇧⌘→: each selection grows to the next enclosing syntax node.
    pub(super) fn expand_selection(&mut self, cx: &mut Context<Self>) {
        let selections = self.state.selections().to_vec();
        if selections != self.editing.expanded {
            self.editing.selection_stack.clear();
        }
        if !self.server_offers("selectionRangeProvider") {
            let grown = self.syntax_expand(&selections);
            self.apply_expanded(selections, grown, cx);
            return;
        }
        self.flush_lsp_changes();
        let Some(doc) = self.lsp.doc.as_ref() else {
            return;
        };
        let encoding = doc.client.position_encoding();
        let buffer = self.state.buffer();
        let positions: Vec<Value> = selections
            .iter()
            .map(|s| offset_to_position(buffer, s.start(), encoding).to_json())
            .collect();
        let request = doc.client.request(
            "textDocument/selectionRange",
            json!({ "textDocument": { "uri": doc.uri }, "positions": positions }),
        );
        let version = buffer.version();
        self.editing.selection_task = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |this, cx| {
                if this.state.buffer().version() != version
                    || this.state.selections() != selections.as_slice()
                {
                    return;
                }
                let chains = result
                    .map(|v| parse_selection_ranges(&v))
                    .unwrap_or_default();
                let buffer = this.state.buffer();
                let mut grown = Vec::with_capacity(selections.len());
                for (i, selection) in selections.iter().enumerate() {
                    let chain: Vec<Range<usize>> = chains
                        .get(i)
                        .map(|c| {
                            c.iter()
                                .map(|r| range_to_offsets(buffer, *r, encoding))
                                .collect()
                        })
                        .unwrap_or_default();
                    let next = expand_range(&chain, &selection.range())
                        .or_else(|| this.syntax_expand_one(selection));
                    grown.push(next.map_or(*selection, |r| Selection::new(r.start, r.end)));
                }
                this.apply_expanded(selections, grown, cx);
            })
            .ok();
        }));
    }

    /// ⌃⇧⌘←: back to the selections before the last expand.
    pub(super) fn shrink_selection(&mut self, cx: &mut Context<Self>) {
        if self.state.selections() != self.editing.expanded.as_slice() {
            self.editing.selection_stack.clear();
            return;
        }
        let Some(previous) = self.editing.selection_stack.pop() else {
            return;
        };
        self.state.set_selections(previous);
        self.editing.expanded = self.state.selections().to_vec();
        self.request_autoscroll();
        cx.emit(EditorEvent::SelectionsChanged);
        cx.notify();
    }

    fn apply_expanded(
        &mut self,
        before: Vec<Selection>,
        grown: Vec<Selection>,
        cx: &mut Context<Self>,
    ) {
        if grown == before {
            return;
        }
        self.editing.selection_stack.push(before);
        self.state.set_selections(grown);
        self.editing.expanded = self.state.selections().to_vec();
        self.request_autoscroll();
        cx.emit(EditorEvent::SelectionsChanged);
        cx.notify();
    }

    fn syntax_expand(&self, selections: &[Selection]) -> Vec<Selection> {
        selections
            .iter()
            .map(|s| {
                self.syntax_expand_one(s)
                    .map_or(*s, |r| Selection::new(r.start, r.end))
            })
            .collect()
    }

    /// The next range around `selection` from the syntax tree, or word →
    /// line → document without one.
    fn syntax_expand_one(&self, selection: &Selection) -> Option<Range<usize>> {
        let buffer = self.state.buffer();
        let current = selection.range();
        let mut chain = if buffer.len() <= HIGHLIGHT_LIMIT {
            syntax_ranges(self.state.language, &self.state.text(), current.clone())
        } else {
            Vec::new()
        };
        if chain.is_empty() {
            let row = buffer.row_of(current.start);
            chain = vec![
                identifier_at(buffer, current.start),
                buffer.line_range(row),
                0..buffer.len(),
            ];
        }
        expand_range(&chain, &current)
    }

    // ----- Linked editing ------------------------------------------------------

    /// Called each frame: when the caret moved, asks the server for the
    /// linked ranges around it (unless it is still inside the known ones).
    pub(super) fn track_linked_editing(&mut self, cx: &mut Context<Self>) {
        let selections = self.state.selections();
        let head = self.state.primary().head;
        let key = (self.state.buffer().version(), head);
        if self.editing.linked_key == Some(key) {
            return;
        }
        let single = selections.len() == 1 && selections[0].is_empty();
        if !single
            || !cx.global::<Settings>().config.linked_editing
            || !self.server_offers("linkedEditingRangeProvider")
        {
            // Not remembered: a server that becomes ready asks next frame.
            self.editing.linked = None;
            self.editing.linked_task = None;
            return;
        }
        self.editing.linked_key = Some(key);
        if self
            .current_linked_ranges()
            .is_some_and(|ranges| ranges.iter().any(|r| r.start <= head && head <= r.end))
        {
            return;
        }
        self.editing.linked = None;
        self.editing.linked_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LINKED_DELAY).await;
            this.update(cx, |this, cx| this.request_linked_ranges(head, cx))
                .ok();
        }));
    }

    fn request_linked_ranges(&mut self, head: usize, cx: &mut Context<Self>) {
        self.flush_lsp_changes();
        let (Some(params), Some(doc)) = (self.position_params(head), self.lsp.doc.as_ref()) else {
            return;
        };
        let encoding = doc.client.position_encoding();
        let version = self.state.buffer().version();
        let request = doc
            .client
            .request("textDocument/linkedEditingRange", params);
        self.editing.linked_task =
            Some(cx.spawn(async move |this, cx| {
                let result = request.await;
                this.update(cx, |this, _| {
                    if this.state.buffer().version() != version {
                        return;
                    }
                    this.editing.linked = result.ok().as_ref().and_then(parse_linked_ranges).map(
                        |(ranges, pattern)| {
                            let buffer = this.state.buffer();
                            Linked {
                                ranges: ranges
                                    .iter()
                                    .map(|r| range_to_offsets(buffer, *r, encoding))
                                    .collect(),
                                version,
                                word: LinkedWord::new(pattern.as_deref()),
                            }
                        },
                    );
                })
                .ok();
            }));
    }

    /// The linked ranges moved over the edits made since they were found.
    fn current_linked_ranges(&mut self) -> Option<Vec<Range<usize>>> {
        let buffer = self.state.buffer();
        let linked = self.editing.linked.as_mut()?;
        if linked.version != buffer.version() {
            match buffer.edits_since(linked.version) {
                Some(edits) => {
                    linked.ranges = transform_ranges(&linked.ranges, &edits);
                    linked.version = buffer.version();
                }
                None => {
                    self.editing.linked = None;
                    return None;
                }
            }
        }
        Some(linked.ranges.clone())
    }

    /// Before typing or deleting: the linked ranges, when the edit is about
    /// to happen inside one of them.
    pub(super) fn linked_before_edit(&mut self) -> Option<LinkedBefore> {
        let selections = self.state.selections();
        if selections.len() != 1 {
            return None;
        }
        let selection = selections[0];
        let ranges = self.current_linked_ranges()?;
        ranges
            .iter()
            .any(|r| r.start <= selection.start() && selection.end() <= r.end)
            .then(|| LinkedBefore {
                ranges,
                version: self.state.buffer().version(),
            })
    }

    /// After the edit: makes the same change in the other linked ranges
    /// (or stops linking when the name stopped being one).
    pub(super) fn mirror_linked_edit(
        &mut self,
        before: Option<LinkedBefore>,
        cx: &mut Context<Self>,
    ) {
        let Some(before) = before else {
            return;
        };
        let buffer = self.state.buffer();
        let Some(edits) = buffer.edits_since(before.version) else {
            return;
        };
        let [(edit, new_len)] = edits.as_slice() else {
            return;
        };
        let inserted = buffer.slice(edit.start..edit.start + new_len);
        let Some(mirror) = linked_mirror_edits(&before.ranges, edit, &inserted) else {
            return;
        };
        let after = transform_ranges(&before.ranges, &edits);
        let Some(source) = after
            .iter()
            .find(|r| r.start <= edit.start && edit.start + new_len <= r.end)
        else {
            return;
        };
        let accepted = self
            .editing
            .linked
            .as_ref()
            .is_some_and(|l| l.word.accepts(&buffer.slice(source.clone())));
        if !accepted {
            self.editing.linked = None;
            return;
        }
        if mirror.is_empty() {
            return;
        }
        self.state.replace_ranges(mirror);
        self.after_edit(cx);
    }

    // ----- Emmet ------------------------------------------------------------------

    /// The Emmet syntax of this file, if it has one.
    fn emmet_syntax(&self) -> Option<Syntax> {
        let jsx_file = self
            .path
            .as_deref()
            .and_then(|p| p.extension())
            .is_some_and(|e| e.eq_ignore_ascii_case("jsx"));
        match self.state.language {
            Language::Html => Some(Syntax::Html),
            Language::Css => Some(Syntax::Css),
            Language::Tsx => Some(Syntax::Jsx),
            Language::JavaScript if jsx_file => Some(Syntax::Jsx),
            _ => None,
        }
    }

    /// Tab: expands the Emmet abbreviation before the caret. False (doing
    /// nothing) when there is none, several carets, a selection, or a
    /// snippet in progress.
    pub(super) fn expand_emmet(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(syntax) = self.emmet_syntax() else {
            return false;
        };
        let selections = self.state.selections();
        if selections.len() != 1
            || !selections[0].is_empty()
            || self.state.snippet_session().is_some()
        {
            return false;
        }
        let head = selections[0].head;
        let buffer = self.state.buffer();
        // CSS needs the text before the line to know it is inside a rule.
        let from = match syntax {
            Syntax::Css => 0,
            _ => buffer.line_start(buffer.row_of(head)),
        };
        let before = buffer.slice(from..head);
        let indent = self.state.settings.indent_unit();
        let Some((len, body)) = emmet::expand_at(&before, syntax, &indent) else {
            return false;
        };
        self.state.insert_snippet(head - len..head, &body);
        self.completion = None;
        self.after_edit(cx);
        self.request_autoscroll();
        cx.emit(EditorEvent::SelectionsChanged);
        cx.notify();
        true
    }
}

#[cfg(test)]
impl EditorView {
    /// The linked ranges known at the caret.
    pub fn linked_ranges(&mut self) -> Option<Vec<Range<usize>>> {
        self.current_linked_ranges()
    }
}
