//! Peek Definition / References at the window level: reads the snippets
//! of the places an editor found (open buffers first, they may be
//! unsaved, then the disk) and hands them back to the editor's popup.

use std::path::{Path, PathBuf};

use ferrum_ui::prelude::*;
use ferrumeditor_core::files;
use ferrumeditor_core::lsp::peek::{PeekList, build_peek};
use ferrumeditor_core::lsp::{Location, LspRange, PositionEncoding, uri_to_path};

use super::Workspace;
use crate::editor::EditorView;

impl Workspace {
    pub(super) fn show_peek(
        &mut self,
        editor: &Entity<EditorView>,
        locations: &[Location],
        encoding: PositionEncoding,
        title: &str,
        cx: &mut Context<Self>,
    ) {
        let places: Vec<(PathBuf, LspRange)> = locations
            .iter()
            .filter_map(|l| Some((uri_to_path(&l.uri)?, l.range)))
            .collect();
        if places.is_empty() {
            self.info("Nothing to peek: the places are not in files", cx);
            return;
        }
        let open: Vec<(PathBuf, String)> = self
            .all_editors()
            .iter()
            .filter_map(|e| {
                let e = e.read(cx);
                Some((e.path.clone()?, e.state.text()))
            })
            .collect();
        let mut lines = |path: &Path| {
            let text = open
                .iter()
                .find(|(p, _)| p == path)
                .map(|(_, text)| text.clone())
                .or_else(|| files::load_with(self.host.fs(), path).ok().map(|f| f.text))?;
            Some(text.split('\n').map(str::to_string).collect())
        };
        let list = PeekList::new(title, build_peek(&places, encoding, &mut lines));
        editor.update(cx, |e, cx| e.show_peek(list, encoding, cx));
    }
}
