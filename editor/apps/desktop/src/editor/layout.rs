//! Per-frame layout of the visible rows (shaped with GPUI's text system)
//! and the mapping between buffer offsets and window coordinates.

use std::ops::Range;

use ferrumeditor_core::display::{DisplayMap, DisplayPoint, ExpandedLine};
use ferrumeditor_core::editor::EditorState;
use ferrumeditor_core::highlight::HighlightSpan;
use ferrumeditor_core::theme::Theme;
use gpui::{
    Bounds, Font, FontStyle, FontWeight, Hsla, Pixels, Point, ShapedLine, TextRun, UnderlineStyle,
    px,
};

use crate::theme_apply::hsla;

/// One visible display row.
#[derive(Clone)]
pub struct RowLayout {
    pub display_row: usize,
    pub buffer_row: usize,
    /// Buffer offset of the start of the buffer line.
    pub line_start: usize,
    /// Byte columns of the line shown on this row.
    pub segment: Range<usize>,
    /// Whether the segment ends the buffer line.
    pub last_segment: bool,
    pub expanded: ExpandedLine,
    /// Display byte where the segment starts within `expanded.text`.
    pub display_start: usize,
    pub shaped: ShapedLine,
    pub top: Pixels,
    /// Inlay hints drawn in this row: (display byte of the row's text they
    /// sit before, byte length of the hint text in `shaped`), sorted.
    pub inlays: Vec<(usize, usize)>,
}

impl RowLayout {
    pub fn contains_offset(&self, offset: usize) -> bool {
        let start = self.line_start + self.segment.start;
        let end = self.line_start + self.segment.end;
        offset >= start && (offset < end || (offset == end && self.last_segment))
    }

    /// X (relative to the text origin, unscrolled) of a buffer offset in
    /// this row; clamped to the row.
    pub fn x_for_offset(&self, offset: usize) -> Pixels {
        let col = offset
            .saturating_sub(self.line_start)
            .clamp(self.segment.start, self.segment.end);
        let display = self
            .expanded
            .to_display(col)
            .saturating_sub(self.display_start);
        self.shaped.x_for_index(shaped_index(&self.inlays, display))
    }

    pub fn offset_for_x(&self, x: Pixels) -> usize {
        let index = self.shaped.closest_index_for_x(x.max(px(0.)));
        let index = text_index(&self.inlays, index);
        let col = self.expanded.to_buffer(self.display_start + index);
        self.line_start + col.clamp(self.segment.start, self.segment.end)
    }

    /// Width of the inlay hints drawn left of `x` (text-relative).
    pub fn inlay_width_before(&self, x: Pixels) -> Pixels {
        let mut width = px(0.);
        let mut shift = 0;
        for (at, len) in &self.inlays {
            let start = self.shaped.x_for_index(at + shift);
            let end = self.shaped.x_for_index(at + shift + len);
            if start >= x {
                break;
            }
            width += end.min(x) - start;
            shift += len;
        }
        width
    }
}

/// Index in the shaped text (hints included) of display byte `display`
/// of the row's own text: a caret right at a hint stays left of it.
pub fn shaped_index(inlays: &[(usize, usize)], display: usize) -> usize {
    display
        + inlays
            .iter()
            .take_while(|(at, _)| *at < display)
            .map(|(_, len)| len)
            .sum::<usize>()
}

/// Display byte of the row's own text for an index in the shaped text;
/// an index inside a hint snaps to where the hint sits.
pub fn text_index(inlays: &[(usize, usize)], index: usize) -> usize {
    let mut shift = 0;
    for (at, len) in inlays {
        if index < at + shift {
            break;
        }
        if index < at + shift + len {
            return *at;
        }
        shift += len;
    }
    index - shift
}

/// Inserts inlay hint runs into `runs` (which cover the row's own text) at
/// their display positions.
pub fn splice_inlay_runs(
    runs: Vec<TextRun>,
    inlays: &[(usize, usize)],
    hint: &TextRun,
) -> Vec<TextRun> {
    if inlays.is_empty() {
        return runs;
    }
    let mut out = Vec::with_capacity(runs.len() + inlays.len() * 2);
    let mut pending = inlays.iter().peekable();
    let mut pos = 0;
    for run in runs {
        let end = pos + run.len;
        let mut start = pos;
        while let Some((at, len)) = pending.peek().copied() {
            if *at >= end {
                break;
            }
            if *at > start {
                let mut piece = run.clone();
                piece.len = at - start;
                out.push(piece);
                start = *at;
            }
            out.push(TextRun {
                len: *len,
                ..hint.clone()
            });
            pending.next();
        }
        if end > start {
            let mut piece = run;
            piece.len = end - start;
            out.push(piece);
        }
        pos = end;
    }
    // Hints at the end of the row.
    for (_, len) in pending {
        out.push(TextRun {
            len: *len,
            ..hint.clone()
        });
    }
    out
}

/// What the last paint looked like; used for mouse hit-testing, IME
/// bounds and page sizes.
#[derive(Clone)]
pub struct LayoutSnapshot {
    pub bounds: Bounds<Pixels>,
    pub text_left: Pixels,
    pub gutter_width: Pixels,
    pub line_height: Pixels,
    pub char_width: Pixels,
    pub scroll_y: Pixels,
    pub scroll_x: Pixels,
    pub first_row: usize,
    pub rows: Vec<RowLayout>,
    /// The minimap strip, when shown.
    pub minimap: Option<super::minimap::MinimapLayout>,
    /// Code lens titles drawn above their lines.
    pub lens_hits: Vec<super::lsp_lens::LensHit>,
    /// Buffer rows of the header lines sticky scroll pinned at the top.
    pub sticky_rows: Vec<usize>,
}

impl LayoutSnapshot {
    /// Which pinned sticky line is under `position`, if any (the minimap
    /// and scrollbar beside them excluded).
    pub fn sticky_line_at(&self, position: Point<Pixels>) -> Option<usize> {
        let y = position.y - self.bounds.top();
        if self.sticky_rows.is_empty() || y < px(0.) || position.x < self.bounds.left() {
            return None;
        }
        if self
            .minimap
            .as_ref()
            .is_some_and(|m| position.x >= m.bounds.left())
        {
            return None;
        }
        let index = (y / self.line_height).floor() as usize;
        (index < self.sticky_rows.len()).then_some(index)
    }

    pub fn display_row_at(&self, y: Pixels) -> isize {
        ((y - self.bounds.top() + self.scroll_y) / self.line_height).floor() as isize
    }

    /// Buffer offset under a window position (rows off screen are
    /// estimated with the cell width).
    pub fn offset_at(
        &self,
        position: Point<Pixels>,
        state: &EditorState,
        map: &DisplayMap,
    ) -> usize {
        let row = self.display_row_at(position.y);
        if row < 0 {
            return 0;
        }
        let x = position.x - self.text_left + self.scroll_x;
        if let Some(layout) = self.rows.iter().find(|r| r.display_row == row as usize) {
            return layout.offset_for_x(x);
        }
        if row as usize >= map.row_count() {
            return state.buffer().len();
        }
        let col = (x / self.char_width).round().max(0.) as usize;
        map.to_offset(
            state.buffer(),
            DisplayPoint {
                row: row as usize,
                col,
            },
        )
    }

    /// Display point (row, cell column) under a position, for column
    /// selection (inlay hints left of it don't count).
    pub fn display_point_at(&self, position: Point<Pixels>) -> DisplayPoint {
        let row = self.display_row_at(position.y).max(0) as usize;
        let mut x = position.x - self.text_left + self.scroll_x;
        if let Some(layout) = self.rows.iter().find(|r| r.display_row == row) {
            x -= layout.inlay_width_before(x);
        }
        DisplayPoint {
            row,
            col: (x / self.char_width).round().max(0.) as usize,
        }
    }

    pub fn row_for_offset(&self, offset: usize) -> Option<&RowLayout> {
        self.rows.iter().find(|r| r.contains_offset(offset))
    }

    /// Window-space caret position of `offset` if it is on screen.
    pub fn point_for_offset(&self, offset: usize) -> Option<Point<Pixels>> {
        let row = self.row_for_offset(offset)?;
        Some(Point::new(
            self.text_left + row.x_for_offset(offset) - self.scroll_x,
            row.top,
        ))
    }
}

/// Style of one highlight name.
pub fn style_for(theme: &Theme, name: &str, base: Hsla) -> (Hsla, FontWeight, FontStyle) {
    let color = theme.syntax(name).map_or(base, hsla);
    let weight = if matches!(
        name,
        "markup.bold" | "text.strong" | "markup.heading" | "text.title"
    ) {
        FontWeight::BOLD
    } else {
        FontWeight::NORMAL
    };
    let style = if matches!(name, "markup.italic" | "text.emphasis") {
        FontStyle::Italic
    } else {
        FontStyle::Normal
    };
    (color, weight, style)
}

pub struct RunInput<'a> {
    pub theme: &'a Theme,
    pub font: &'a Font,
    pub text_color: Hsla,
    pub highlights: &'a [HighlightSpan],
    /// Buffer offset of the row's first byte and the row's text length.
    pub row_start: usize,
    pub row_end: usize,
    pub line_start: usize,
    pub expanded: &'a ExpandedLine,
    pub display_start: usize,
    pub marked: Option<Range<usize>>,
    /// Problem ranges (buffer offsets) drawn with a wavy underline.
    pub squiggles: &'a [(Range<usize>, Hsla)],
    /// The document link under the mouse while ⌘ is held (underlined).
    pub link: Option<(Range<usize>, Hsla)>,
    /// Bracket offsets and their pair colours (bracket pair colourisation).
    pub brackets: &'a [(usize, Hsla)],
}

/// Text runs covering the row's display text exactly.
pub fn build_runs(input: &RunInput, display_len: usize) -> Vec<TextRun> {
    let base = TextRun {
        len: 0,
        font: input.font.clone(),
        color: input.text_color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let to_display = |offset: usize| {
        let col = offset.saturating_sub(input.line_start);
        input
            .expanded
            .to_display(col)
            .saturating_sub(input.display_start)
            .min(display_len)
    };
    // Boundaries where the style may change.
    let first = input
        .highlights
        .partition_point(|s| s.range.end <= input.row_start);
    let mut styled: Vec<(Range<usize>, Option<&HighlightSpan>)> = Vec::new();
    let mut pos = input.row_start;
    for span in &input.highlights[first..] {
        if span.range.start >= input.row_end {
            break;
        }
        let start = span.range.start.max(input.row_start);
        let end = span.range.end.min(input.row_end);
        if start > pos {
            styled.push((pos..start, None));
        }
        if end > start.max(pos) {
            styled.push((start.max(pos)..end, Some(span)));
            pos = end;
        }
    }
    if pos < input.row_end || styled.is_empty() {
        styled.push((pos..input.row_end, None));
    }
    // `styled` is contiguous from row_start to row_end, so each run starts
    // where the previous one ended.
    let mut runs: Vec<TextRun> = Vec::new();
    let mut covered = 0;
    for (range, span) in styled {
        let end = if range.end >= input.row_end {
            display_len
        } else {
            to_display(range.end)
        };
        if end <= covered {
            continue;
        }
        let mut run = base.clone();
        if let Some(span) = span {
            let (color, weight, style) = style_for(input.theme, span.name(), input.text_color);
            run.color = color;
            run.font.weight = weight;
            run.font.style = style;
        }
        run.len = end - covered;
        covered = end;
        runs.push(run);
    }
    if covered < display_len {
        let mut run = base.clone();
        run.len = display_len - covered;
        runs.push(run);
    }
    for (offset, color) in input.brackets {
        if *offset < input.row_start || *offset >= input.row_end {
            continue;
        }
        runs = restyle_range(runs, to_display(*offset)..to_display(offset + 1), |run| {
            run.color = *color
        });
    }
    for (range, color) in input.squiggles {
        if range.end <= input.row_start || range.start >= input.row_end {
            continue;
        }
        let start = range.start.max(input.row_start);
        let end = range.end.min(input.row_end);
        runs = underline_range(
            runs,
            to_display(start)..to_display(end),
            UnderlineStyle {
                color: Some(*color),
                thickness: px(1.),
                wavy: true,
            },
        );
    }
    if let Some((link, color)) = &input.link
        && link.end > input.row_start
        && link.start < input.row_end
    {
        let start = link.start.max(input.row_start);
        let end = link.end.min(input.row_end);
        runs = underline_range(
            runs,
            to_display(start)..to_display(end),
            UnderlineStyle {
                color: Some(*color),
                thickness: px(1.),
                wavy: false,
            },
        );
    }
    if let Some(marked) = &input.marked {
        runs = underline_range(
            runs,
            to_display(marked.start)..to_display(marked.end),
            UnderlineStyle {
                color: Some(input.text_color),
                thickness: px(1.),
                wavy: false,
            },
        );
    }
    runs.retain(|r| r.len > 0);
    if runs.is_empty() {
        runs.push(TextRun {
            len: display_len,
            ..base
        });
    }
    runs
}

/// Splits runs so `range` (display bytes) is underlined (IME composition,
/// problems).
fn underline_range(runs: Vec<TextRun>, range: Range<usize>, style: UnderlineStyle) -> Vec<TextRun> {
    restyle_range(runs, range, |run| run.underline = Some(style))
}

/// Splits runs at `range` (display bytes) and applies `style` inside it.
fn restyle_range(
    runs: Vec<TextRun>,
    range: Range<usize>,
    style: impl Fn(&mut TextRun),
) -> Vec<TextRun> {
    if range.is_empty() {
        return runs;
    }
    let mut out = Vec::new();
    let mut pos = 0;
    for run in runs {
        let (start, end) = (pos, pos + run.len);
        pos = end;
        let cuts = [
            start,
            range.start.clamp(start, end),
            range.end.clamp(start, end),
            end,
        ];
        for pair in cuts.windows(2) {
            if pair[1] > pair[0] {
                let mut piece = run.clone();
                piece.len = pair[1] - pair[0];
                if pair[0] >= range.start && pair[1] <= range.end {
                    style(&mut piece);
                }
                out.push(piece);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inlay_indices_map_both_ways() {
        // Row text `let x = f(1);` with ": i32" (5 bytes) before display
        // byte 5 and "n: " (3 bytes) before byte 10.
        let inlays = [(5, 5), (10, 3)];
        assert_eq!(shaped_index(&inlays, 0), 0);
        // A caret right at a hint stays left of it.
        assert_eq!(shaped_index(&inlays, 5), 5);
        assert_eq!(shaped_index(&inlays, 6), 11);
        assert_eq!(shaped_index(&inlays, 10), 15);
        assert_eq!(shaped_index(&inlays, 11), 19);
        for display in 0..14 {
            assert_eq!(text_index(&inlays, shaped_index(&inlays, display)), display);
        }
        // Inside a hint snaps to its position.
        assert_eq!(text_index(&inlays, 7), 5);
        assert_eq!(text_index(&inlays, 16), 10);
        assert_eq!(text_index(&[], 4), 4);
    }

    #[test]
    fn inlay_runs_are_spliced_at_their_positions() {
        let font = gpui::font("Menlo");
        let run = |len: usize, color: Hsla| TextRun {
            len,
            font: font.clone(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let (a, b, hint_color) = (gpui::red(), gpui::blue(), gpui::green());
        let hint = run(0, hint_color);
        let runs = splice_inlay_runs(
            vec![run(4, a), run(6, b)],
            &[(2, 3), (4, 1), (10, 2)],
            &hint,
        );
        let shape: Vec<(usize, Hsla)> = runs.iter().map(|r| (r.len, r.color)).collect();
        assert_eq!(
            shape,
            vec![
                (2, a),
                (3, hint_color),
                (2, a),
                (1, hint_color),
                (6, b),
                (2, hint_color)
            ]
        );
        assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), 16);
    }
}
