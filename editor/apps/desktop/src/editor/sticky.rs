//! Sticky scroll: the first lines of the scopes around the top of the view
//! (functions, impls, classes, sections — the tree-sitter folding regions)
//! stay pinned above the text while it scrolls. A click on a pinned line
//! jumps to it. `sticky_scroll = false` in config.toml or
//! *Editor: Toggle Sticky Scroll* turns it off.

use ferrumeditor_core::folding::sticky_headers;
use gpui::{Context, PaintQuad, Pixels, Point, ShapedLine, px};

use super::layout::RowLayout;
use super::{EditorEvent, EditorView};

/// Most lines pinned at once (VS Code's default).
pub(super) const MAX_STICKY_LINES: usize = 5;

/// What prepaint shaped for the pinned lines.
#[derive(Default)]
pub(super) struct StickyFrame {
    /// Backgrounds, then the line under the last pinned line.
    pub(super) quads: Vec<PaintQuad>,
    /// The header rows' text, moved to their pinned place.
    pub(super) rows: Vec<RowLayout>,
    pub(super) numbers: Vec<(ShapedLine, Point<Pixels>)>,
}

impl EditorView {
    /// Buffer rows of the headers to pin when display row `first_row` is at
    /// the top and `lines` rows fit in the view.
    pub(super) fn sticky_rows(&self, first_row: usize, lines: usize) -> Vec<usize> {
        if !self.show_sticky_scroll || first_row == 0 || self.fold_regions.is_empty() {
            return Vec::new();
        }
        let buffer = self.state.buffer();
        let total = self.display_map.row_count();
        // Leave most of a short view to the text.
        let max = MAX_STICKY_LINES.min(lines / 3);
        sticky_headers(&self.fold_regions, max, |i| {
            let row = first_row + i;
            (row < total).then(|| self.display_map.buffer_segment(buffer, row).0)
        })
    }

    /// A click on the `index`th pinned line: the caret goes to the start of
    /// its text and the view scrolls so the line stays where it was drawn.
    pub(super) fn click_sticky(&mut self, index: usize, cx: &mut Context<Self>) -> bool {
        let Some(layout) = self.last_layout.as_ref() else {
            return false;
        };
        let Some(&row) = layout.sticky_rows.get(index) else {
            return false;
        };
        let line_height = layout.line_height;
        let line = self.state.buffer().line(row);
        let indent = line.len() - line.trim_start().len();
        self.state.go_to_point(row, indent);
        let display_row = self.display_map.first_display_row(row);
        self.scroll_y = (line_height * display_row as f32 - line_height * index as f32).max(px(0.));
        cx.emit(EditorEvent::SelectionsChanged);
        cx.notify();
        true
    }

    #[cfg(test)]
    pub fn pinned_rows(&self) -> Vec<usize> {
        self.last_layout
            .as_ref()
            .map(|l| l.sticky_rows.clone())
            .unwrap_or_default()
    }

    /// Window position of the middle of the `index`th pinned line.
    #[cfg(test)]
    pub fn sticky_line_center(&self, index: usize) -> Option<Point<Pixels>> {
        let layout = self.last_layout.as_ref()?;
        (index < layout.sticky_rows.len()).then(|| {
            gpui::point(
                layout.text_left + px(20.),
                layout.bounds.top() + layout.line_height * (index as f32 + 0.5),
            )
        })
    }

    #[cfg(test)]
    pub fn scroll_to_row_for_test(&mut self, row: usize, cx: &mut Context<Self>) {
        let line_height = self.last_layout.as_ref().map_or(px(20.), |l| l.line_height);
        self.scroll_y = line_height * self.display_map.first_display_row(row) as f32;
        cx.notify();
    }
}
