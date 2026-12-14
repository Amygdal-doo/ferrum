//! Symbols at the window level: Go to Symbol in File (⌘R; the editor
//! follows the selected row, Escape puts it back), Go to Symbol in
//! Workspace (⌘T; asks the project's language servers as you type, else
//! lists the open files' symbols). The breadcrumbs above each editor and
//! the Outline under the tree view are drawn in `outline`.

use std::time::Duration;

use ferrum_ui::prelude::*;
use ferrumeditor_core::lsp::symbols::{WorkspaceSymbol, parse_workspace_symbols};
use ferrumeditor_core::lsp::{Position, PositionEncoding, uri_to_path};
use ferrumeditor_core::selection::Selection;
use ferrumeditor_core::symbols::{Symbol, kind_badge, kind_label, sibling_scope};
use gpui::{Hsla, UniformListScrollHandle};
use serde_json::json;

use super::Workspace;
use super::lsp::{NavEntry, location_payload};
use crate::editor::EditorView;
use crate::lsp_store::LspStore;
use crate::picker::{PickerItem, PickerKind};
use crate::registry::CommandRegistry;
use crate::settings::Settings;

/// Pause after typing before the language servers are asked.
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(120);

/// Where the editor was when Go to Symbol in File opened (restored when
/// it is dismissed).
pub(super) struct SymbolPreview {
    editor: Entity<EditorView>,
    selections: Vec<Selection>,
    scroll_line: usize,
}

/// Window state for symbols: the picker's preview, the workspace search,
/// the Outline section.
pub(super) struct SymbolUi {
    pub(super) preview: Option<SymbolPreview>,
    search: Option<Task<()>>,
    /// The Outline section under the tree view is shown.
    pub(super) outline_shown: bool,
    pub(super) outline_scroll: UniformListScrollHandle,
    /// The outline row last scrolled to (it follows the caret).
    pub(super) outline_current: Option<(gpui::EntityId, usize)>,
}

impl Default for SymbolUi {
    fn default() -> Self {
        Self {
            preview: None,
            search: None,
            outline_shown: true,
            outline_scroll: UniformListScrollHandle::new(),
            outline_current: None,
        }
    }
}

pub(super) fn register(r: &mut CommandRegistry) {
    r.register("symbols:go-to-symbol-in-file", |w, window, cx| {
        w.open_document_symbols(None, None, window, cx)
    });
    r.register("symbols:go-to-symbol-in-workspace", |w, window, cx| {
        w.open_workspace_symbols(window, cx)
    });
    r.register("outline:toggle", |w, _, cx| {
        w.symbol_ui.outline_shown = !w.symbol_ui.outline_shown;
        if w.symbol_ui.outline_shown && (w.root.is_none() || !w.tree_visible) {
            w.info(
                "The outline is under the tree view (open a folder, ⌘\\)",
                cx,
            );
        }
        cx.notify();
    });
    r.register("breadcrumbs:toggle", |w, _, cx| {
        let on = !cx.global::<Settings>().config.breadcrumbs;
        if let Err(error) = crate::settings_page::set_bool("breadcrumbs", on, cx) {
            w.error(error, cx);
        }
        cx.notify();
    });
}

/// The badge letter and its colour for a symbol kind.
pub(super) fn badge(kind: u32, cx: &App) -> (&'static str, Hsla) {
    let (letter, token) = kind_badge(kind);
    let theme = &cx.global::<Settings>().theme;
    let color = theme
        .syntax(token)
        .unwrap_or_else(|| theme.ui("text_muted"));
    (letter, crate::theme_apply::hsla(color))
}

/// "offset:index" → the offset.
fn payload_offset(payload: &str) -> Option<usize> {
    payload.split(':').next()?.parse().ok()
}

fn symbol_payload(symbols: &[Symbol], index: usize) -> String {
    format!("{}:{index}", symbols[index].selection.start)
}

impl Workspace {
    // ----- Go to Symbol in File ----------------------------------------------

    /// Opens the file's symbols in a picker: all of them, or, from a
    /// breadcrumb, the level of symbol `scope` (it starts selected).
    pub(super) fn open_document_symbols(
        &mut self,
        editor: Option<Entity<EditorView>>,
        scope: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = editor.or_else(|| self.active_editor()) else {
            self.info("Open a file to go to its symbols", cx);
            return;
        };
        if let Some(picker) = &self.picker {
            let same = picker.read(cx).kind() == PickerKind::DocumentSymbols;
            self.close_picker(window, cx);
            if same && scope.is_none() {
                return;
            }
        }
        let (symbols, chain, buffer_rows) = {
            let e = editor.read(cx);
            let symbols = e.symbols();
            let rows: Vec<usize> = symbols
                .iter()
                .map(|s| {
                    e.state
                        .buffer()
                        .row_of(s.selection.start.min(e.state.buffer().len()))
                })
                .collect();
            (symbols, e.symbol_chain(), rows)
        };
        let range = scope
            .filter(|i| *i < symbols.len())
            .map_or(0..symbols.len(), |i| sibling_scope(&symbols, i));
        let base = symbols[range.clone()]
            .iter()
            .map(|s| s.depth)
            .min()
            .unwrap_or(0);
        self.location_items = range
            .clone()
            .map(|i| {
                let s = &symbols[i];
                let mut item = PickerItem::new(
                    s.name.clone(),
                    format!("{} · {}", kind_label(s.kind), buffer_rows[i] + 1),
                    symbol_payload(&symbols, i),
                );
                item.indent = s.depth - base;
                item.badge = Some(badge(s.kind, cx));
                item
            })
            .collect();
        let preview = {
            let e = editor.read(cx);
            SymbolPreview {
                editor: editor.clone(),
                selections: e.state.selections().to_vec(),
                scroll_line: e.scroll_line(),
            }
        };
        self.toggle_picker(PickerKind::DocumentSymbols, window, cx);
        let Some(picker) = self.picker.clone() else {
            return;
        };
        self.symbol_ui.preview = Some(preview);
        // Start on the clicked breadcrumb, else the symbol at the caret.
        let start = scope
            .or_else(|| chain.last().copied())
            .filter(|i| range.contains(i));
        if let Some(index) = start {
            let payload = symbol_payload(&symbols, index);
            picker.update(cx, |picker, cx| picker.select_payload(&payload, cx));
        }
    }

    /// The selected row moved: show that symbol.
    pub(super) fn preview_symbol(&mut self, payload: &str, cx: &mut Context<Self>) {
        let (Some(preview), Some(offset)) = (&self.symbol_ui.preview, payload_offset(payload))
        else {
            return;
        };
        preview
            .editor
            .update(cx, |e, cx| e.go_to_offset(offset, cx));
    }

    /// Enter: go there for good (back returns to where the picker opened).
    pub(super) fn confirm_symbol(
        &mut self,
        preview: Option<SymbolPreview>,
        payload: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(preview), Some(offset)) = (preview, payload_offset(payload)) else {
            return;
        };
        let editor = preview.editor;
        let place = editor.read(cx).path.clone().map(|path| NavEntry {
            path,
            offset: preview.selections.first().map_or(0, |s| s.head),
        });
        if let Some(place) = place {
            self.push_place(place);
        }
        editor.update(cx, |e, cx| {
            e.go_to_offset(offset, cx);
            e.focus(window, cx);
        });
    }

    /// Escape: the editor goes back to where it was.
    pub(super) fn restore_symbol_preview(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = self.symbol_ui.preview.take() else {
            return;
        };
        preview.editor.update(cx, |e, cx| {
            e.state.set_selections(preview.selections);
            e.set_scroll_line(preview.scroll_line);
            cx.notify();
        });
    }

    // ----- Go to Symbol in Workspace -----------------------------------------

    pub(super) fn open_workspace_symbols(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.root.is_none() && self.all_editors().is_empty() {
            self.info("Open a folder first (⌘⇧O)", cx);
            return;
        }
        let reopen = self
            .picker
            .as_ref()
            .is_some_and(|p| p.read(cx).kind() != PickerKind::WorkspaceSymbols);
        if reopen {
            self.close_picker(window, cx);
        }
        self.location_items = self.open_file_symbol_items(cx);
        self.toggle_picker(PickerKind::WorkspaceSymbols, window, cx);
        if self.picker.is_some() {
            self.search_workspace_symbols(String::new(), cx);
        } else {
            self.symbol_ui.search = None;
        }
    }

    /// Asks every ready server that can for symbols matching `query`; their
    /// answers replace the picker's rows. Without such a server the open
    /// files' symbols stay.
    pub(super) fn search_workspace_symbols(&mut self, query: String, cx: &mut Context<Self>) {
        let clients = LspStore::global(cx)
            .map(|store| store.read(cx).symbol_clients())
            .unwrap_or_default();
        if clients.is_empty() {
            return;
        }
        self.symbol_ui.search = Some(cx.spawn(async move |this, cx| {
            if !query.is_empty() {
                cx.background_executor().timer(SEARCH_DEBOUNCE).await;
            }
            let requests: Vec<_> = clients
                .iter()
                .map(|client| {
                    (
                        client.position_encoding(),
                        client.request("workspace/symbol", json!({ "query": query })),
                    )
                })
                .collect();
            let mut found: Vec<(PositionEncoding, Vec<WorkspaceSymbol>)> = Vec::new();
            for (encoding, request) in requests {
                if let Ok(value) = request.await {
                    found.push((encoding, parse_workspace_symbols(&value)));
                }
            }
            this.update(cx, |this, cx| {
                let items = this.workspace_symbol_items(&found, cx);
                if let Some(picker) = this.picker.clone()
                    && picker.read(cx).kind() == PickerKind::WorkspaceSymbols
                {
                    picker.update(cx, |picker, cx| picker.set_items(items, cx));
                }
            })
            .ok();
        }));
    }

    fn workspace_symbol_items(
        &self,
        found: &[(PositionEncoding, Vec<WorkspaceSymbol>)],
        cx: &App,
    ) -> Vec<PickerItem> {
        let mut items = Vec::new();
        for (encoding, symbols) in found {
            for symbol in symbols {
                let Some(path) = uri_to_path(&symbol.uri) else {
                    continue;
                };
                let position = symbol.range.map_or(Position::new(0, 0), |r| r.start);
                let mut detail = format!("{}:{}", self.relative(&path), position.line + 1);
                if let Some(container) = &symbol.container {
                    detail = format!("{container} · {detail}");
                }
                let mut item = PickerItem::new(
                    symbol.name.clone(),
                    detail,
                    location_payload(&path, position, *encoding),
                );
                item.badge = Some(badge(symbol.kind, cx));
                items.push(item);
            }
        }
        items
    }

    /// Symbols of the open files (for projects without a server that
    /// searches symbols).
    fn open_file_symbol_items(&self, cx: &App) -> Vec<PickerItem> {
        let mut items = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for editor in self.all_editors() {
            let e = editor.read(cx);
            let Some(path) = e.path.clone() else {
                continue;
            };
            if !seen.insert(path.clone()) {
                continue;
            }
            let buffer = e.state.buffer();
            for symbol in e.symbols().iter() {
                let offset = symbol.selection.start.min(buffer.len());
                let row = buffer.row_of(offset);
                let column = offset - buffer.line_start(row);
                let mut item = PickerItem::new(
                    symbol.name.clone(),
                    format!("{}:{}", self.relative(&path), row + 1),
                    location_payload(
                        &path,
                        Position::new(row as u32, column as u32),
                        PositionEncoding::Utf8,
                    ),
                );
                item.badge = Some(badge(symbol.kind, cx));
                items.push(item);
            }
        }
        items
    }
}
