//! Navigation beyond go to definition: go to implementation and type
//! definition, Peek Definition / References (an inline popup under the
//! caret line: ↑↓ pick a place, Enter opens it, Escape closes) and the
//! call / type hierarchy roots the workspace's hierarchy panel grows from.

use ferrumeditor_core::lsp::hierarchy::{HierarchyKind, parse_hierarchy_items};
use ferrumeditor_core::lsp::peek::PeekList;
use ferrumeditor_core::lsp::types::parse_locations;
use ferrumeditor_core::lsp::{Client, Location, PositionEncoding, path_to_uri};
use gpui::{Context, Task};
use serde_json::json;

use super::lsp::identifier_at;
use super::{EditorEvent, EditorView};

/// The peek popup under the caret line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeekPopup {
    pub list: PeekList,
    pub encoding: PositionEncoding,
    /// Buffer offset whose line the popup hangs under.
    pub anchor: usize,
    /// Buffer version it was opened at (an edit makes it stale).
    version: u64,
}

/// Which peek.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PeekKind {
    Definition,
    References,
}

#[derive(Default)]
pub struct LspNav {
    pub peek: Option<PeekPopup>,
    nav_task: Option<Task<()>>,
    peek_task: Option<Task<()>>,
    hierarchy_task: Option<Task<()>>,
}

impl EditorView {
    /// The language server of this file, for requests made elsewhere
    /// (the hierarchy panel expanding nodes).
    pub(crate) fn server_client(&self) -> Option<Client> {
        self.lsp.doc.as_ref().map(|d| d.client.clone())
    }

    /// Go to implementation / type definition: one place opens, several
    /// go to the locations picker.
    pub(super) fn go_to_locations(
        &mut self,
        method: &'static str,
        capability: &str,
        what: &'static str,
        cx: &mut Context<Self>,
    ) {
        if !self.ready_for(capability, &format!("go to {what}s"), cx) {
            return;
        }
        let head = self.state.primary().head;
        let (Some(params), Some(doc)) = (self.position_params(head), self.lsp.doc.as_ref()) else {
            return;
        };
        let encoding = doc.client.position_encoding();
        let request = doc.client.request(method, params);
        self.actions.nav.nav_task = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |_, cx| match result.map(|v| parse_locations(&v)) {
                Ok(locations) if locations.is_empty() => {
                    cx.emit(EditorEvent::Notice(format!("No {what} found")));
                }
                Ok(locations) => cx.emit(EditorEvent::Navigate {
                    locations,
                    encoding,
                }),
                Err(error) => cx.emit(EditorEvent::Notice(format!("Go to {what} failed: {error}"))),
            })
            .ok();
        }));
    }

    // ----- Peek ---------------------------------------------------------------

    /// ⌥F12 / ⇧F12: asks for the places, then the workspace reads their
    /// snippets and calls [`Self::show_peek`].
    pub(super) fn peek(&mut self, kind: PeekKind, cx: &mut Context<Self>) {
        let (method, capability, what) = match kind {
            PeekKind::Definition => (
                "textDocument/definition",
                "definitionProvider",
                "find definitions",
            ),
            PeekKind::References => (
                "textDocument/references",
                "referencesProvider",
                "find references",
            ),
        };
        if !self.ready_for(capability, what, cx) {
            return;
        }
        let head = self.state.primary().head;
        let symbol = self
            .state
            .buffer()
            .slice(identifier_at(self.state.buffer(), head));
        let (Some(mut params), Some(doc)) = (self.position_params(head), self.lsp.doc.as_ref())
        else {
            return;
        };
        if kind == PeekKind::References {
            params["context"] = json!({ "includeDeclaration": true });
        }
        let encoding = doc.client.position_encoding();
        let request = doc.client.request(method, params);
        self.actions.nav.peek_task = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |_, cx| match result.map(|v| parse_locations(&v)) {
                Ok(locations) if locations.is_empty() => cx.emit(EditorEvent::Notice(match kind {
                    PeekKind::Definition => "No definition found".to_string(),
                    PeekKind::References => "No references found".to_string(),
                })),
                Ok(locations) => {
                    let title = peek_title(kind, locations.len(), &symbol);
                    cx.emit(EditorEvent::Peek {
                        locations,
                        encoding,
                        title,
                    });
                }
                Err(error) => cx.emit(EditorEvent::Notice(format!("Peek failed: {error}"))),
            })
            .ok();
        }));
    }

    /// Opens the peek popup under the caret line.
    pub fn show_peek(
        &mut self,
        list: PeekList,
        encoding: PositionEncoding,
        cx: &mut Context<Self>,
    ) {
        if list.entries.is_empty() {
            return;
        }
        self.hide_hover(cx);
        self.completion = None;
        self.actions.nav.peek = Some(PeekPopup {
            list,
            encoding,
            anchor: self.state.primary().head,
            version: self.state.buffer().version(),
        });
        cx.notify();
    }

    pub(super) fn close_peek(&mut self, cx: &mut Context<Self>) {
        if self.actions.nav.peek.take().is_some() {
            cx.notify();
        }
    }

    /// The open peek, unless an edit made it stale.
    pub(super) fn live_peek(&self) -> Option<&PeekPopup> {
        self.actions
            .nav
            .peek
            .as_ref()
            .filter(|p| p.version == self.state.buffer().version())
    }

    /// Keys while the peek is open: ↑↓ pick, Enter opens, Escape closes.
    /// Other commands close it and run as usual.
    pub(super) fn peek_command(&mut self, name: &str, cx: &mut Context<Self>) -> bool {
        if self.live_peek().is_none() {
            self.actions.nav.peek = None;
            return false;
        }
        match name {
            "editor:move-up" | "editor:move-down" => {
                if let Some(peek) = self.actions.nav.peek.as_mut() {
                    peek.list
                        .select_by(if name == "editor:move-up" { -1 } else { 1 });
                }
                cx.notify();
            }
            "editor:newline" => self.open_peek_entry(None, cx),
            "editor:cancel" => self.close_peek(cx),
            _ => {
                self.close_peek(cx);
                return false;
            }
        }
        true
    }

    /// Selects a place in the list (a click).
    pub(super) fn select_peek_entry(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(peek) = self.actions.nav.peek.as_mut()
            && index < peek.list.entries.len()
        {
            peek.list.selected = index;
            cx.notify();
        }
    }

    /// Opens the selected place (or `index`) and closes the popup.
    pub(super) fn open_peek_entry(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        let Some(peek) = self.actions.nav.peek.take() else {
            return;
        };
        let index = index.unwrap_or(peek.list.selected);
        if let Some(entry) = peek.list.entries.get(index) {
            cx.emit(EditorEvent::Navigate {
                locations: vec![Location {
                    uri: path_to_uri(&entry.path),
                    range: entry.range,
                }],
                encoding: peek.encoding,
            });
        }
        cx.notify();
    }

    // ----- Hierarchies ----------------------------------------------------------

    /// ⌥⇧H: the call (or type) hierarchy of the symbol at the caret, shown
    /// by the workspace's panel.
    pub(super) fn show_hierarchy(&mut self, kind: HierarchyKind, cx: &mut Context<Self>) {
        let what = if kind.is_calls() {
            "show call hierarchies"
        } else {
            "show type hierarchies"
        };
        if !self.ready_for(kind.capability(), what, cx) {
            return;
        }
        let head = self.state.primary().head;
        let (Some(params), Some(doc)) = (self.position_params(head), self.lsp.doc.as_ref()) else {
            return;
        };
        let encoding = doc.client.position_encoding();
        let request = doc.client.request(kind.prepare_method(), params);
        self.actions.nav.hierarchy_task = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |_, cx| {
                match result.map(|v| parse_hierarchy_items(&v)) {
                    Ok(items) if items.is_empty() => cx.emit(EditorEvent::Notice(
                        if kind.is_calls() {
                            "No call hierarchy here: put the caret on a function"
                        } else {
                            "No type hierarchy here: put the caret on a type"
                        }
                        .to_string(),
                    )),
                    Ok(items) => cx.emit(EditorEvent::Hierarchy {
                        kind,
                        items,
                        encoding,
                    }),
                    Err(error) => cx.emit(EditorEvent::Notice(format!(
                        "{} failed: {error}",
                        kind.title()
                    ))),
                }
            })
            .ok();
        }));
    }

    /// Navigation commands; false if `name` is not one.
    pub(super) fn run_nav_command(&mut self, name: &str, cx: &mut Context<Self>) -> bool {
        match name {
            "editor:go-to-implementation" => self.go_to_locations(
                "textDocument/implementation",
                "implementationProvider",
                "implementation",
                cx,
            ),
            "editor:go-to-type-definition" => self.go_to_locations(
                "textDocument/typeDefinition",
                "typeDefinitionProvider",
                "type definition",
                cx,
            ),
            "editor:peek-definition" => self.peek(PeekKind::Definition, cx),
            "editor:peek-references" => self.peek(PeekKind::References, cx),
            "editor:show-call-hierarchy" => self.show_hierarchy(HierarchyKind::IncomingCalls, cx),
            "editor:show-type-hierarchy" => self.show_hierarchy(HierarchyKind::Supertypes, cx),
            _ => return false,
        }
        true
    }
}

/// "Definition", "3 references to `foo`".
fn peek_title(kind: PeekKind, count: usize, symbol: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    let noun = match kind {
        PeekKind::Definition => "definition",
        PeekKind::References => "reference",
    };
    if symbol.is_empty() {
        format!("{count} {noun}{plural}")
    } else {
        format!("{count} {noun}{plural} of `{symbol}`")
    }
}

#[cfg(test)]
impl EditorView {
    /// Title and selected place of the open peek.
    pub fn peek_state(&self) -> Option<(String, usize, usize)> {
        self.actions
            .nav
            .peek
            .as_ref()
            .map(|p| (p.list.title.clone(), p.list.selected, p.list.entries.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peek_titles_count_places() {
        assert_eq!(
            peek_title(PeekKind::Definition, 1, "helper"),
            "1 definition of `helper`"
        );
        assert_eq!(
            peek_title(PeekKind::References, 3, "helper"),
            "3 references of `helper`"
        );
        assert_eq!(peek_title(PeekKind::References, 2, ""), "2 references");
    }
}
