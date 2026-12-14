//! Bracket pair colourisation (`bracket_pair_colorization`): brackets of
//! the visible rows coloured by depth (`bracket_1` … `bracket_3`), and the
//! guide of the multi-line pair around the caret drawn over the indent
//! guide in that pair's colour.

use std::ops::Range;

use ferrumeditor_core::bracket_pairs::{Bracket, color_token, enclosing_pair};
use ferrumeditor_core::display::visual_col;
use ferrumeditor_core::theme::Theme;
use gpui::{Bounds, Hsla, fill, point, px, size};

use super::EditorView;
use super::element::Frame;
use crate::theme_apply::ui;

impl EditorView {
    /// (offset, colour) of the matched brackets in `offsets`, in order.
    pub(super) fn bracket_colors(
        &self,
        offsets: Range<usize>,
        theme: &Theme,
    ) -> Vec<(usize, Hsla)> {
        if !self.show_bracket_colors {
            return Vec::new();
        }
        let buffer = self.state.buffer();
        let brackets = &self.brackets;
        let from = brackets.partition_point(|b| b.offset < offsets.start);
        let colors: Vec<Hsla> = (0..ferrumeditor_core::bracket_pairs::COLOR_COUNT)
            .map(|depth| ui(theme, color_token(depth)))
            .collect();
        brackets[from..]
            .iter()
            .take_while(|b| b.offset < offsets.end)
            .filter(|b| b.partner.is_some())
            // Offsets from before an edit wait for the next pass, but never
            // colour (or split) anything that is not a bracket now.
            .filter(|b| {
                b.offset < buffer.len()
                    && buffer
                        .char_at(b.offset)
                        .is_some_and(|c| matches!(c, '(' | ')' | '[' | ']' | '{' | '}'))
            })
            .map(|b| (b.offset, colors[b.depth % colors.len()]))
            .collect()
    }

    /// The innermost pair around the primary caret whose brackets are on
    /// different lines: (opener, closer).
    pub fn active_bracket_pair(&self) -> Option<(Bracket, Bracket)> {
        if !self.show_bracket_colors {
            return None;
        }
        let buffer = self.state.buffer();
        let brackets = &self.brackets;
        let mut offset = self.state.primary().head;
        // Each step moves to the parent pair, so this ends.
        while let Some((open, close)) = enclosing_pair(brackets, offset) {
            let (open, close) = (brackets[open], brackets[close]);
            if buffer.row_of(open.offset) != buffer.row_of(close.offset) {
                return Some((open, close));
            }
            offset = open.offset;
        }
        None
    }

    /// The active pair's guide: a line at the opener's indent through the
    /// rows between the two brackets.
    pub(super) fn bracket_guide(&self, frame: &mut Frame, theme: &Theme) {
        let Some((open, close)) = self.active_bracket_pair() else {
            return;
        };
        let buffer = self.state.buffer();
        if open.offset > buffer.len() || close.offset > buffer.len() {
            return;
        }
        let (open_row, close_row) = (buffer.row_of(open.offset), buffer.row_of(close.offset));
        let line = buffer.line(open_row);
        let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
        let cells = visual_col(&line, indent, self.state.settings.tab_size.max(1));
        let layout = &frame.layout;
        let x = layout.text_left + layout.char_width * cells as f32 - layout.scroll_x;
        if x < frame.text_area.left() {
            return;
        }
        let color = ui(theme, color_token(open.depth));
        for row in layout
            .rows
            .iter()
            .filter(|r| r.buffer_row > open_row && r.buffer_row < close_row)
        {
            frame.backgrounds.push(fill(
                Bounds::new(point(x, row.top), size(px(1.), layout.line_height)),
                color,
            ));
        }
    }
}

#[cfg(test)]
impl EditorView {
    /// (bracket, depth) of every bracket coloured on screen now.
    pub fn coloured_brackets(&self, cx: &gpui::App) -> Vec<(char, usize)> {
        let theme = &cx.global::<crate::settings::Settings>().theme;
        let buffer = self.state.buffer();
        let depth_of = |offset: usize| {
            self.brackets
                .iter()
                .find(|b| b.offset == offset)
                .map_or(usize::MAX, |b| b.depth)
        };
        self.bracket_colors(0..buffer.len(), theme)
            .into_iter()
            .filter_map(|(offset, _)| Some((buffer.char_at(offset)?, depth_of(offset))))
            .collect()
    }
}
