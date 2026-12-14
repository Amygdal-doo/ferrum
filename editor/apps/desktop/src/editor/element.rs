//! The editor surface element. Prepaint shapes only the visible display
//! rows and builds every quad (current line, matches, selections, guides,
//! cursors, gutter); paint draws them and registers the IME input handler.

use ferrum_ui::theme::ActiveTheme as _;
use ferrumeditor_core::display::{ExpandedLine, visual_col};
use gpui::{
    App, Bounds, ContentMask, ElementId, ElementInputHandler, Entity, Font, GlobalElementId, Hsla,
    InspectorElementId, LayoutId, PaintQuad, Pixels, Point, ShapedLine, SharedString, Style,
    TextAlign, TextRun, Window, fill, point, prelude::*, px, relative, size,
};

use super::EditorView;
use super::layout::{LayoutSnapshot, RowLayout, RunInput, build_runs, splice_inlay_runs};
use crate::settings::Settings;
use crate::theme_apply::ui;

const SCROLLBAR_WIDTH: Pixels = px(10.);

/// Text colour, problem underlines and bracket colours for shaping rows.
type RowColors<'a> = (
    Hsla,
    &'a [(std::ops::Range<usize>, Hsla)],
    &'a [(usize, Hsla)],
);

/// Drawn after the header row of a folded region.
const FOLD_PLACEHOLDER: &str = " ⋯";

pub struct EditorElement {
    editor: Entity<EditorView>,
}

impl EditorElement {
    pub fn new(editor: Entity<EditorView>) -> Self {
        Self { editor }
    }
}

/// Everything prepaint computed for paint.
pub struct Frame {
    pub(super) layout: LayoutSnapshot,
    pub(super) gutter: Bounds<Pixels>,
    pub(super) text_area: Bounds<Pixels>,
    pub(super) colors: FrameColors,
    pub(super) backgrounds: Vec<PaintQuad>,
    pub(super) foreground: Vec<PaintQuad>,
    pub(super) cursors: Vec<PaintQuad>,
    pub(super) numbers: Vec<(ShapedLine, Point<Pixels>)>,
    pub(super) gutter_marks: Vec<PaintQuad>,
    /// Text after line ends (inline blame).
    pub(super) annotations: Vec<(ShapedLine, Point<Pixels>)>,
    /// The minimap strip (background, visible part, row blocks).
    pub(super) minimap: Vec<PaintQuad>,
    /// Code lens titles in the rows above their lines.
    lens_texts: Vec<(ShapedLine, Point<Pixels>)>,
    /// AI completion ghost text at the caret.
    ghost: Option<super::ghost::GhostPaint>,
    /// Sticky scroll's pinned header lines.
    pub(super) sticky: super::sticky::StickyFrame,
    scrollbar: Option<PaintQuad>,
}

#[derive(Clone, Copy)]
pub(super) struct FrameColors {
    pub(super) editor: Hsla,
    gutter: Hsla,
}

/// Font metrics and settings resolved once per frame.
pub(super) struct FrameStyle {
    pub(super) font: Font,
    pub(super) font_size: Pixels,
    pub(super) line_height: Pixels,
    pub(super) char_width: Pixels,
    scroll_past_end: bool,
    pub(super) highlight_current_line: bool,
}

impl IntoElement for EditorElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for EditorElement {
    type RequestLayoutState = ();
    type PrepaintState = Frame;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        if self.editor.read(cx).embedded {
            // As tall as the text: the notebook around it scrolls.
            let height = self.editor.update(cx, |editor, cx| {
                editor.sync_display_map(None);
                editor.content_height(cx)
            });
            style.size.height = height.into();
        }
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Frame {
        let settings = cx.global::<Settings>();
        let font = gpui::font(SharedString::from(settings.config.font_family.clone()));
        let font_size = px(settings.font_size());
        let line_height = (font_size * settings.config.line_height).round();
        let text_system = window.text_system();
        let font_id = text_system.resolve_font(&font);
        let char_width = text_system
            .advance(font_id, font_size, 'm')
            .map_or(font_size * 0.6, |advance| advance.width);
        let style = FrameStyle {
            font,
            font_size,
            line_height,
            char_width,
            scroll_past_end: settings.config.scroll_past_end,
            highlight_current_line: settings.config.highlight_current_line,
        };
        self.editor.update(cx, |editor, cx| {
            editor.prepaint_frame(bounds, &style, window, cx)
        })
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        frame: &mut Frame,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.editor.read(cx).focus_handle.clone();
        let caret_on = self.editor.read(cx).cursor_visible();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.editor.clone()),
            cx,
        );
        window.paint_quad(fill(frame.gutter, frame.colors.gutter));
        window.paint_quad(fill(frame.text_area, frame.colors.editor));
        let line_height = frame.layout.line_height;
        window.with_content_mask(
            Some(ContentMask {
                bounds: frame.text_area,
            }),
            |window| {
                for quad in frame.backgrounds.drain(..) {
                    window.paint_quad(quad);
                }
                let origin_x = frame.layout.text_left - frame.layout.scroll_x;
                for row in &frame.layout.rows {
                    if let Err(error) = row.shaped.paint(
                        point(origin_x, row.top),
                        line_height,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    ) {
                        eprintln!("ferrumeditor: failed to paint a line: {error:#}");
                    }
                }
                for (text, origin) in &frame.lens_texts {
                    if let Err(error) =
                        text.paint(*origin, line_height, TextAlign::Left, None, window, cx)
                    {
                        eprintln!("ferrumeditor: failed to paint a code lens: {error:#}");
                    }
                }
                for (text, origin) in &frame.annotations {
                    if let Err(error) =
                        text.paint(*origin, line_height, TextAlign::Left, None, window, cx)
                    {
                        eprintln!("ferrumeditor: failed to paint an annotation: {error:#}");
                    }
                }
                for quad in frame.foreground.drain(..) {
                    window.paint_quad(quad);
                }
                if let Some(ghost) = frame.ghost.take() {
                    ghost.paint(line_height, window, cx);
                }
                if caret_on && focus_handle.is_focused(window) {
                    for quad in frame.cursors.drain(..) {
                        window.paint_quad(quad);
                    }
                }
                for quad in frame.minimap.drain(..) {
                    window.paint_quad(quad);
                }
            },
        );
        window.with_content_mask(
            Some(ContentMask {
                bounds: frame.gutter,
            }),
            |window| {
                for (number, origin) in &frame.numbers {
                    if let Err(error) =
                        number.paint(*origin, line_height, TextAlign::Left, None, window, cx)
                    {
                        eprintln!("ferrumeditor: failed to paint a line number: {error:#}");
                    }
                }
                for quad in frame.gutter_marks.drain(..) {
                    window.paint_quad(quad);
                }
            },
        );
        paint_sticky(frame, window, cx);
        if let Some(scrollbar) = frame.scrollbar.take() {
            window.paint_quad(scrollbar);
        }
    }
}

/// The pinned header lines over the top of the text and gutter.
fn paint_sticky(frame: &mut Frame, window: &mut Window, cx: &mut App) {
    if frame.sticky.rows.is_empty() {
        return;
    }
    let line_height = frame.layout.line_height;
    for quad in frame.sticky.quads.drain(..) {
        window.paint_quad(quad);
    }
    window.with_content_mask(
        Some(ContentMask {
            bounds: frame.text_area,
        }),
        |window| {
            let origin_x = frame.layout.text_left - frame.layout.scroll_x;
            for row in &frame.sticky.rows {
                if let Err(error) = row.shaped.paint(
                    point(origin_x, row.top),
                    line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                ) {
                    eprintln!("ferrumeditor: failed to paint a sticky line: {error:#}");
                }
            }
        },
    );
    window.with_content_mask(
        Some(ContentMask {
            bounds: frame.gutter,
        }),
        |window| {
            for (number, origin) in &frame.sticky.numbers {
                if let Err(error) =
                    number.paint(*origin, line_height, TextAlign::Left, None, window, cx)
                {
                    eprintln!("ferrumeditor: failed to paint a line number: {error:#}");
                }
            }
        },
    );
}

impl EditorView {
    fn prepaint_frame(
        &mut self,
        bounds: Bounds<Pixels>,
        style: &FrameStyle,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> Frame {
        self.track_linked_editing(cx);
        let settings = cx.global::<Settings>();
        let theme = settings.theme.clone();
        let line_height = style.line_height;
        let char_width = style.char_width;
        let line_count = self.state.buffer().line_count();
        let digits = line_count.to_string().len().max(2) as f32;
        // Line numbers, then the fold lane next to the text.
        let gutter_width = if self.line_numbers_shown() {
            char_width * (digits + 1.) + px(16.)
        } else {
            px(14.)
        } + super::folding::FOLD_LANE;
        let text_left = bounds.left() + gutter_width + px(6.);
        let minimap_width = if self.minimap_shown() {
            super::minimap::MINIMAP_WIDTH
        } else {
            px(0.)
        };
        let text_width =
            (bounds.size.width - gutter_width - px(6.) - SCROLLBAR_WIDTH - minimap_width)
                .max(char_width * 10.);
        let wrap = self
            .soft_wrap
            .then(|| ((text_width / char_width).floor() as usize).max(16));
        self.sync_display_map(wrap);

        // Vertical scroll: keep the primary cursor in view after commands.
        let total_rows = self.display_map.row_count();
        let viewport = bounds.size.height;
        let head = self.state.primary().head;
        if self.embedded {
            self.scroll_y = px(0.);
        } else if self.autoscroll {
            let row = self.display_map.to_display(self.state.buffer(), head).row;
            let top = line_height * row as f32;
            let margin = (line_height * 3.).min(viewport / 4.);
            // Not under the lines sticky scroll pins.
            let pinned = self.last_layout.as_ref().map_or(0, |l| l.sticky_rows.len());
            let top_margin = margin.max(line_height * pinned as f32);
            if top < self.scroll_y + top_margin {
                self.scroll_y = top - top_margin;
            } else if top + line_height > self.scroll_y + viewport - margin {
                self.scroll_y = top + line_height - viewport + margin;
            }
        }
        let max_scroll = if style.scroll_past_end && !self.embedded {
            line_height * total_rows.saturating_sub(1) as f32
        } else {
            (line_height * total_rows as f32 - viewport).max(px(0.))
        };
        self.scroll_y = self.scroll_y.clamp(px(0.), max_scroll.max(px(0.)));
        let first_row = (self.scroll_y / line_height).floor() as usize;
        let visible = (viewport / line_height).ceil() as usize + 1;
        let last_row = (first_row + visible).min(total_rows);

        let text_color = ui(&theme, "text");
        let highlights = self.drawn_highlights();
        let squiggles: Vec<(std::ops::Range<usize>, Hsla)> = self
            .lsp
            .diagnostics
            .iter()
            .filter(|d| d.severity != ferrumeditor_core::lsp::Severity::Hint)
            .rev()
            .map(|d| {
                let token = super::popups::severity_token(d.severity);
                (d.range.clone(), ui(&theme, token))
            })
            .collect();
        let visible_offsets = if first_row < last_row {
            let buffer = self.state.buffer();
            let (first_line, _) = self.display_map.buffer_segment(buffer, first_row);
            let (last_line, _) = self.display_map.buffer_segment(buffer, last_row - 1);
            buffer.line_start(first_line)..buffer.line_end(last_line)
        } else {
            0..0
        };
        let brackets = self.bracket_colors(visible_offsets, &theme);
        let rows = self.shape_rows(
            first_row..last_row,
            bounds,
            style,
            &theme,
            (text_color, &squiggles, &brackets),
            &highlights,
            window,
        );
        if let (Some(first), Some(last)) = (rows.first(), rows.last()) {
            let visible = first.buffer_row..last.buffer_row + 1;
            self.schedule_lsp_decorations(visible, cx);
        }

        // Horizontal scroll (only without soft wrap).
        if wrap.is_none() {
            let widest = self.widest_line_chars(&rows);
            let mut max_x = (char_width * (widest as f32 + 4.) - text_width).max(px(0.));
            if self.autoscroll
                && let Some(row) = rows.iter().find(|r| r.contains_offset(head))
            {
                let x = row.x_for_offset(head);
                if x < self.scroll_x + char_width * 2. {
                    self.scroll_x = x - char_width * 4.;
                } else if x > self.scroll_x + text_width - char_width * 3. {
                    self.scroll_x = x - text_width + char_width * 4.;
                }
                max_x = max_x.max(self.scroll_x);
            }
            self.scroll_x = self.scroll_x.clamp(px(0.), max_x);
        } else {
            self.scroll_x = px(0.);
        }
        self.autoscroll = false;

        let layout = LayoutSnapshot {
            bounds,
            text_left,
            gutter_width,
            line_height,
            char_width,
            scroll_y: self.scroll_y,
            scroll_x: self.scroll_x,
            first_row,
            rows,
            minimap: None,
            lens_hits: Vec::new(),
            sticky_rows: Vec::new(),
        };
        let (lens_texts, lens_hits) = self.layout_lens_rows(
            first_row..last_row,
            bounds,
            text_left,
            self.scroll_x,
            style,
            (ui(&theme, "text_muted"), ui(&theme, "accent")),
            window,
        );
        let mut layout = layout;
        layout.lens_hits = lens_hits;
        let mut frame = Frame {
            gutter: Bounds::new(bounds.origin, size(gutter_width, bounds.size.height)),
            text_area: Bounds::new(
                point(bounds.left() + gutter_width, bounds.top()),
                size(bounds.size.width - gutter_width, bounds.size.height),
            ),
            colors: FrameColors {
                // The window theme's copies: translucent in Gradient / Glass.
                editor: cx.theme().colors().editor_background,
                gutter: cx.theme().colors().editor_gutter_background,
            },
            backgrounds: Vec::new(),
            foreground: Vec::new(),
            cursors: Vec::new(),
            numbers: Vec::new(),
            gutter_marks: Vec::new(),
            annotations: Vec::new(),
            minimap: Vec::new(),
            lens_texts,
            ghost: None,
            sticky: Default::default(),
            scrollbar: None,
            layout,
        };
        self.decorate(&mut frame, style, &theme);
        self.rulers_and_whitespace(&mut frame, &theme);
        frame.ghost = self.prepaint_ghost(&frame, style, &theme, window, cx);
        self.gutter(&mut frame, style, &theme, window);
        self.paint_blame(&mut frame, style, &theme, window, cx);
        let sticky_rows = self.sticky_rows(first_row, visible.saturating_sub(1));
        if !sticky_rows.is_empty() {
            let text_right = bounds.right() - SCROLLBAR_WIDTH - minimap_width;
            frame.sticky = self.sticky_frame(
                &sticky_rows,
                (bounds, gutter_width, text_right),
                style,
                &theme,
                (text_color, &squiggles, &brackets),
                &highlights,
                window,
            );
            frame.layout.sticky_rows = sticky_rows;
        }
        if self.minimap_shown() {
            let input = super::minimap::MinimapInput {
                bounds: Bounds::new(
                    point(
                        bounds.right() - SCROLLBAR_WIDTH - minimap_width,
                        bounds.top(),
                    ),
                    size(minimap_width, bounds.size.height),
                ),
                total_rows,
                line_height,
                scroll_y: self.scroll_y,
                max_scroll,
            };
            frame.layout.minimap = Some(self.minimap(input, &mut frame, &theme, text_color));
        }
        if line_height * total_rows as f32 > viewport && max_scroll > px(0.) {
            let content = line_height * total_rows as f32
                + if style.scroll_past_end {
                    viewport - line_height
                } else {
                    px(0.)
                };
            let thumb = (viewport * (viewport / content)).max(px(24.));
            let y = bounds.top() + (viewport - thumb) * (self.scroll_y / max_scroll);
            frame.scrollbar = Some(
                fill(
                    Bounds::new(
                        point(bounds.right() - SCROLLBAR_WIDTH + px(2.), y),
                        size(px(6.), thumb),
                    ),
                    ui(&theme, "scrollbar"),
                )
                .corner_radii(px(3.)),
            );
        }
        self.last_layout = Some(frame.layout.clone());
        frame
    }

    /// Shapes the pinned header lines and their backgrounds and numbers.
    #[allow(clippy::too_many_arguments)]
    fn sticky_frame(
        &self,
        sticky_rows: &[usize],
        (bounds, gutter_width, text_right): (Bounds<Pixels>, Pixels, Pixels),
        style: &FrameStyle,
        theme: &ferrumeditor_core::theme::Theme,
        text: RowColors,
        highlights: &[ferrumeditor_core::highlight::HighlightSpan],
        window: &mut Window,
    ) -> super::sticky::StickyFrame {
        let line_height = style.line_height;
        let mut out = super::sticky::StickyFrame::default();
        let height = line_height * sticky_rows.len() as f32;
        // Opaque, even in translucent window themes: text scrolls under it.
        let opaque = |color: Hsla| Hsla { a: 1., ..color };
        out.quads.push(fill(
            Bounds::new(bounds.origin, size(gutter_width, height)),
            opaque(ui(theme, "gutter")),
        ));
        out.quads.push(fill(
            Bounds::new(
                point(bounds.left() + gutter_width, bounds.top()),
                size(text_right - bounds.left() - gutter_width, height),
            ),
            opaque(ui(theme, "editor")),
        ));
        out.quads.push(fill(
            Bounds::new(
                point(bounds.left(), bounds.top() + height - px(1.)),
                size(text_right - bounds.left(), px(1.)),
            ),
            ui(theme, "border"),
        ));
        let number_color = ui(theme, "line_number");
        for (i, &row) in sticky_rows.iter().enumerate() {
            let display_row = self.display_map.first_display_row(row);
            let top = bounds.top() + line_height * i as f32;
            if let Some(mut layout) = self
                .shape_rows(
                    display_row..display_row + 1,
                    bounds,
                    style,
                    theme,
                    text,
                    highlights,
                    window,
                )
                .pop()
            {
                layout.top = top;
                out.rows.push(layout);
            }
            if self.line_numbers_shown() {
                let number: SharedString = (row + 1).to_string().into();
                let run = TextRun {
                    len: number.len(),
                    font: style.font.clone(),
                    color: number_color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let shaped = window
                    .text_system()
                    .shape_line(number, style.font_size, &[run], None);
                let x = bounds.left() + gutter_width
                    - super::folding::FOLD_LANE
                    - px(2.)
                    - shaped.width;
                out.numbers.push((shaped, point(x, top)));
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn shape_rows(
        &self,
        rows: std::ops::Range<usize>,
        bounds: Bounds<Pixels>,
        style: &FrameStyle,
        theme: &ferrumeditor_core::theme::Theme,
        (text_color, squiggles, brackets): RowColors,
        highlights: &[ferrumeditor_core::highlight::HighlightSpan],
        window: &mut Window,
    ) -> Vec<RowLayout> {
        let buffer = self.state.buffer();
        let tab_size = self.state.settings.tab_size;
        let mut out = Vec::with_capacity(rows.len());
        let mut cached: Option<(usize, ExpandedLine)> = None;
        for display_row in rows {
            let (buffer_row, segment) = self.display_map.buffer_segment(buffer, display_row);
            if cached.as_ref().is_none_or(|(row, _)| *row != buffer_row) {
                cached = Some((
                    buffer_row,
                    ExpandedLine::new(&buffer.line(buffer_row), tab_size),
                ));
            }
            let Some((_, expanded)) = cached.as_ref() else {
                continue;
            };
            let line_start = buffer.line_start(buffer_row);
            let line_len = buffer.line_len(buffer_row);
            let display_start = expanded.to_display(segment.start);
            let display_end = expanded.to_display(segment.end).max(display_start);
            let own = &expanded.text[display_start..display_end];
            let text_len = own.len();
            // Inlay hints go between the characters (the buffer never
            // sees them).
            let row_start = line_start + segment.start;
            let row_end = line_start + segment.end;
            let mut inlays: Vec<(usize, usize)> = Vec::new();
            let mut text = String::with_capacity(own.len());
            for (at, hint) in self.inlays_in(row_start, row_end, segment.end >= line_len) {
                let display = expanded
                    .to_display(at - line_start)
                    .saturating_sub(display_start)
                    .min(text_len);
                let copied = text.len() - inlays.iter().map(|(_, len)| len).sum::<usize>();
                if display < copied || !own.is_char_boundary(display) {
                    continue;
                }
                text.push_str(&own[copied..display]);
                text.push_str(hint);
                inlays.push((display, hint.len()));
            }
            let copied = text.len() - inlays.iter().map(|(_, len)| len).sum::<usize>();
            text.push_str(&own[copied..]);
            // A folded region shows as `⋯` after the row it hangs from.
            let folded = segment.end >= line_len && self.folds.is_folded(buffer, buffer_row);
            if folded {
                text.push_str(FOLD_PLACEHOLDER);
            }
            let text: SharedString = text.into();
            let marked = self.marked_range.clone().filter(|m| {
                m.start >= line_start + segment.start && m.end <= line_start + segment.end
            });
            let runs: Vec<TextRun> = build_runs(
                &RunInput {
                    theme,
                    font: &style.font,
                    text_color,
                    highlights,
                    row_start,
                    row_end,
                    line_start,
                    expanded,
                    display_start,
                    marked,
                    squiggles,
                    link: self.hovered_link_range().map(|r| (r, ui(theme, "accent"))),
                    brackets,
                },
                text_len,
            );
            let hint_run = TextRun {
                len: 0,
                font: style.font.clone(),
                color: ui(theme, "text_muted").opacity(0.85),
                background_color: Some(ui(theme, "current_line")),
                underline: None,
                strikethrough: None,
            };
            let mut runs = splice_inlay_runs(runs, &inlays, &hint_run);
            if folded {
                runs.push(TextRun {
                    len: FOLD_PLACEHOLDER.len(),
                    font: style.font.clone(),
                    color: text_color.opacity(0.5),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                });
            }
            let shaped = window
                .text_system()
                .shape_line(text, style.font_size, &runs, None);
            out.push(RowLayout {
                display_row,
                buffer_row,
                line_start,
                last_segment: segment.end >= line_len,
                segment,
                expanded: expanded.clone(),
                display_start,
                shaped,
                top: bounds.top() + style.line_height * display_row as f32 - self.scroll_y,
                inlays,
            });
        }
        out
    }

    /// Widest line in cells, for the horizontal scroll range. Buffers over
    /// 1 MB only grow the estimate from rows that were on screen.
    fn widest_line_chars(&mut self, rows: &[RowLayout]) -> usize {
        let version = self.state.buffer().version();
        if self.state.buffer().len() > 1024 * 1024 {
            let tab = self.state.settings.tab_size;
            let visible = rows
                .iter()
                .map(|r| visual_col(&r.expanded.text, r.expanded.text.len(), tab))
                .max()
                .unwrap_or(0);
            self.widest_line = (version, self.widest_line.1.max(visible));
            return self.widest_line.1;
        }
        if self.widest_line.0 != version {
            let buffer = self.state.buffer();
            let tab = self.state.settings.tab_size;
            let widest = (0..buffer.line_count())
                .map(|row| {
                    let line = buffer.line(row);
                    visual_col(&line, line.len(), tab)
                })
                .max()
                .unwrap_or(0);
            self.widest_line = (version, widest);
        }
        self.widest_line.1
    }
}
