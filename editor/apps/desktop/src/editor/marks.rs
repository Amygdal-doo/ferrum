//! Rulers (`rulers = [80, 100]`) and whitespace marks
//! (`render_whitespace`): a line per ruler column, a dot per space and an
//! arrow line per tab, in the theme's active indent guide colour.

use ferrumeditor_core::theme::Theme;
use ferrumeditor_core::whitespace::{self, RenderWhitespace};
use gpui::{Bounds, fill, point, px, size};

use super::EditorView;
use super::element::Frame;
use crate::theme_apply::ui;

impl EditorView {
    pub(super) fn rulers_and_whitespace(&self, frame: &mut Frame, theme: &Theme) {
        let color = ui(theme, "indent_guide_active");
        let layout = &frame.layout;
        let area = frame.text_area;
        for column in &self.rulers {
            let x = layout.text_left + layout.char_width * *column as f32 - layout.scroll_x;
            if x > area.left() && x < area.right() {
                frame.backgrounds.push(fill(
                    Bounds::new(point(x, area.top()), size(px(1.), area.size.height)),
                    color.opacity(0.6),
                ));
            }
        }
        if self.render_whitespace == RenderWhitespace::None {
            return;
        }
        let buffer = self.state.buffer();
        let dot = (layout.char_width * 0.18).max(px(1.5));
        let mut cache: Option<(usize, Vec<whitespace::Mark>)> = None;
        for row in &layout.rows {
            if cache.as_ref().is_none_or(|(r, _)| *r != row.buffer_row) {
                let line = buffer.line(row.buffer_row);
                cache = Some((
                    row.buffer_row,
                    whitespace::marks(&line, self.render_whitespace),
                ));
            }
            let Some((_, marks)) = cache.as_ref() else {
                continue;
            };
            for mark in marks.iter().filter(|m| row.segment.contains(&m.column)) {
                let offset = row.line_start + mark.column;
                let x0 = layout.text_left + row.x_for_offset(offset) - layout.scroll_x;
                let x1 = layout.text_left + row.x_for_offset(offset + 1) - layout.scroll_x;
                let middle = row.top + layout.line_height / 2.;
                let quad = if mark.tab {
                    let inset = layout.char_width * 0.2;
                    fill(
                        Bounds::new(
                            point(x0 + inset, middle),
                            size((x1 - x0 - inset * 2.).max(px(2.)), px(1.)),
                        ),
                        color,
                    )
                } else {
                    fill(
                        Bounds::new(
                            point((x0 + x1) / 2. - dot / 2., middle - dot / 2.),
                            size(dot, dot),
                        ),
                        color,
                    )
                    .corner_radii(dot / 2.)
                };
                frame.foreground.push(quad);
            }
        }
    }
}
