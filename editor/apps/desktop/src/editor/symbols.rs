//! The file's symbols for Go to Symbol, the breadcrumbs and the outline:
//! the language server's (`textDocument/documentSymbol`, refreshed after
//! edits) when it has them, else the tree-sitter outline computed with the
//! highlighting (`background`).

use std::sync::Arc;
use std::time::Duration;

use ferrumeditor_core::lsp::features::has_capability;
use ferrumeditor_core::lsp::symbols::parse_document_symbols;
use ferrumeditor_core::symbols::{Symbol, chain_at};
use gpui::{Context, Task};
use serde_json::json;

use super::{EditorEvent, EditorView};

/// Pause after an edit before asking the server again.
const SYMBOLS_DEBOUNCE: Duration = Duration::from_millis(300);

#[derive(Default)]
pub struct SymbolState {
    /// From the syntax tree (every file with a grammar).
    pub(super) syntax: Arc<Vec<Symbol>>,
    /// From the language server, once it answered for this file.
    lsp: Option<Arc<Vec<Symbol>>>,
    /// Buffer version `lsp` was computed for.
    lsp_version: Option<u64>,
    task: Option<Task<()>>,
}

impl EditorView {
    /// The file's symbols in document order (see [`Symbol::depth`]).
    pub fn symbols(&self) -> Arc<Vec<Symbol>> {
        self.symbols
            .lsp
            .clone()
            .unwrap_or_else(|| self.symbols.syntax.clone())
    }

    /// Whether the symbols come from the language server.
    pub fn symbols_from_server(&self) -> bool {
        self.symbols.lsp.is_some()
    }

    /// Indexes into [`Self::symbols`] of the symbols around the caret,
    /// outermost first.
    pub fn symbol_chain(&self) -> Vec<usize> {
        chain_at(&self.symbols(), self.state.primary().head)
    }

    /// Puts the caret on a symbol's name and scrolls to it.
    pub fn go_to_offset(&mut self, offset: usize, cx: &mut Context<Self>) {
        let buffer = self.state.buffer();
        let offset = buffer.clip(offset.min(buffer.len()));
        let row = buffer.row_of(offset);
        self.state.set_cursor(offset);
        self.scroll_to_line(row, cx);
        cx.emit(EditorEvent::SelectionsChanged);
    }

    pub(super) fn set_syntax_symbols(&mut self, symbols: Vec<Symbol>, cx: &mut Context<Self>) {
        if *self.symbols.syntax != symbols {
            self.symbols.syntax = Arc::new(symbols);
            if self.symbols.lsp.is_none() {
                cx.emit(EditorEvent::SymbolsChanged);
            }
        }
    }

    /// Forgets the server's symbols (the file left its server).
    pub(super) fn clear_lsp_symbols(&mut self) {
        self.symbols.lsp = None;
        self.symbols.lsp_version = None;
        self.symbols.task = None;
    }

    /// Asks the language server for the file's symbols, after a pause when
    /// `debounce`. Does nothing without a server that has them.
    pub(super) fn schedule_symbols(&mut self, debounce: bool, cx: &mut Context<Self>) {
        let Some(doc) = self.lsp.doc.as_ref() else {
            return;
        };
        let Some(capabilities) = doc.client.capabilities() else {
            // Not initialised yet: `LspEvent::Status` brings us back.
            return;
        };
        if !has_capability(&capabilities, "documentSymbolProvider") {
            if self.symbols.lsp.take().is_some() {
                cx.emit(EditorEvent::SymbolsChanged);
            }
            return;
        }
        let version = self.state.buffer().version();
        if self.symbols.lsp_version == Some(version) {
            return;
        }
        let client = doc.client.clone();
        let uri = doc.uri.clone();
        self.symbols.task = Some(cx.spawn(async move |this, cx| {
            if debounce {
                cx.background_executor().timer(SYMBOLS_DEBOUNCE).await;
            }
            let Ok(request) = this.update(cx, |this, _| {
                this.flush_lsp_changes();
                client.request(
                    "textDocument/documentSymbol",
                    json!({ "textDocument": { "uri": uri } }),
                )
            }) else {
                return;
            };
            let Ok(value) = request.await else {
                return;
            };
            this.update(cx, |this, cx| {
                // An edit while the server worked: its offsets are stale and
                // the next request is on its way.
                if this.state.buffer().version() != version {
                    return;
                }
                let encoding = this.encoding();
                let parsed = parse_document_symbols(&value, this.state.buffer(), encoding);
                this.symbols.lsp_version = Some(version);
                this.symbols.lsp = parsed.map(Arc::new);
                cx.emit(EditorEvent::SymbolsChanged);
                cx.notify();
            })
            .ok();
        }));
    }

    /// The server's symbols are wanted but not there yet (a server that
    /// just became ready).
    pub(super) fn wants_lsp_symbols(&self) -> bool {
        self.lsp.doc.is_some() && self.symbols.lsp_version.is_none() && self.symbols.task.is_none()
    }
}
