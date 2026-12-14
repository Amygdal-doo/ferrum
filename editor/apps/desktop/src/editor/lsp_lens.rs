//! Language server decorations kept in step with the text: code lenses
//! (small rows above the lines they belong to; clicking one runs it, with
//! rust-analyzer's Run / Debug going to the task runner and the debugger)
//! and document links (underlined while ⌘ is held over them; ⌘-click
//! opens URLs in the browser and files in the editor).

use std::ops::Range;
use std::time::Duration;

use ferrumeditor_core::lsp::editing::{
    DocumentLink, LinkTarget, link_target, parse_document_links,
};
use ferrumeditor_core::lsp::features::has_capability;
use ferrumeditor_core::lsp::lens::{CodeLens, LensAction, lens_action, parse_code_lenses};
use ferrumeditor_core::lsp::position::range_to_offsets;
use ferrumeditor_core::lsp::{Location, LspRange, uri_to_path};
use ferrumeditor_core::selection::transform_offset;
use gpui::{
    Bounds, Context, Hsla, Pixels, Point, ShapedLine, SharedString, TextRun, UnderlineStyle,
    Window, point, px, size,
};
use serde_json::json;

use super::element::FrameStyle;
use super::{EditorEvent, EditorView};
use crate::settings::Settings;

/// Pause after edits before asking for lenses and links again.
const LENS_LINKS_DEBOUNCE: Duration = Duration::from_millis(400);
/// Most lenses resolved at once.
const RESOLVE_LIMIT: usize = 200;

pub struct EditorLens {
    pub range: Range<usize>,
    pub lens: CodeLens,
}

pub struct EditorLink {
    pub range: Range<usize>,
    pub link: DocumentLink,
}

/// Where a lens title was drawn, for clicks.
#[derive(Debug, Clone, PartialEq)]
pub struct LensHit {
    pub bounds: Bounds<Pixels>,
    pub lens: usize,
}

#[derive(Default)]
pub struct LensLinks {
    pub lenses: Vec<EditorLens>,
    pub links: Vec<EditorLink>,
    /// Buffer version the offsets above are for.
    version: u64,
    /// Bumped whenever `lenses` is replaced (late resolves are dropped).
    generation: u64,
    /// Lenses and links were asked for since the document was opened.
    requested: bool,
    /// The `code_lens` setting, as of the last status change.
    enabled: bool,
    /// The link under the mouse while ⌘ is held.
    pub hovered_link: Option<usize>,
    /// The lens under the mouse.
    pub hovered_lens: Option<usize>,
    schedule_task: Option<gpui::Task<()>>,
    lens_task: Option<gpui::Task<()>>,
    resolve_task: Option<gpui::Task<()>>,
    link_task: Option<gpui::Task<()>>,
    open_task: Option<gpui::Task<()>>,
}

impl LensLinks {
    /// Whether the mouse is over something clickable.
    pub fn wants_pointer(&self) -> bool {
        self.hovered_link.is_some() || self.hovered_lens.is_some()
    }
}

impl EditorView {
    /// Asks for lenses and links after a pause (edits, opening, refresh).
    pub(super) fn schedule_lens_links(&mut self, cx: &mut Context<Self>) {
        if self.lsp.doc.is_none() {
            return;
        }
        self.lens_links.schedule_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LENS_LINKS_DEBOUNCE).await;
            this.update(cx, |this, cx| this.request_lens_links(cx)).ok();
        }));
    }

    /// A server became ready or asked for a refresh: fetch what was not
    /// fetched yet (or everything when `force`).
    pub(super) fn lens_links_status(&mut self, force: bool, cx: &mut Context<Self>) {
        self.lens_links.enabled = cx.global::<Settings>().config.code_lens;
        let ready = self.lsp.doc.as_ref().is_some_and(|d| d.client.is_ready());
        if ready && (force || !self.lens_links.requested) {
            self.lens_links.requested = true;
            self.schedule_lens_links(cx);
            // Redraw: per-frame lookups (linked editing) may start now.
            cx.notify();
        }
    }

    /// Drops everything (detach, settings off).
    pub(super) fn clear_lens_links(&mut self, cx: &mut Context<Self>) {
        let had = !self.lens_links.lenses.is_empty() || !self.lens_links.links.is_empty();
        self.lens_links = LensLinks::default();
        if had {
            cx.notify();
        }
    }

    fn request_lens_links(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self.lsp.doc.as_ref() else {
            return;
        };
        if !doc.client.is_ready() {
            return;
        }
        self.lens_links.requested = true;
        let caps = doc.client.capabilities().unwrap_or_default();
        let want_lenses =
            cx.global::<Settings>().config.code_lens && has_capability(&caps, "codeLensProvider");
        let want_links = has_capability(&caps, "documentLinkProvider");
        if !want_lenses && !self.lens_links.lenses.is_empty() {
            self.lens_links.lenses.clear();
            self.lens_links.generation += 1;
            cx.notify();
        }
        if !want_lenses && !want_links {
            return;
        }
        self.flush_lsp_changes();
        let Some(doc) = self.lsp.doc.as_ref() else {
            return;
        };
        let params = json!({ "textDocument": { "uri": doc.uri } });
        let version = self.state.buffer().version();
        let encoding = doc.client.position_encoding();
        if want_lenses {
            let request = doc.client.request("textDocument/codeLens", params.clone());
            self.lens_links.lens_task = Some(cx.spawn(async move |this, cx| {
                let Ok(value) = request.await else { return };
                this.update(cx, |this, cx| {
                    if this.state.buffer().version() != version {
                        return;
                    }
                    this.sync_lens_links();
                    let buffer = this.state.buffer();
                    this.lens_links.lenses = parse_code_lenses(&value)
                        .into_iter()
                        .map(|lens| EditorLens {
                            range: range_to_offsets(buffer, lens.range, encoding),
                            lens,
                        })
                        .collect();
                    this.lens_links.generation += 1;
                    this.lens_links.hovered_lens = None;
                    this.resolve_lenses(cx);
                    cx.notify();
                })
                .ok();
            }));
        }
        if want_links {
            let request = doc.client.request("textDocument/documentLink", params);
            self.lens_links.link_task = Some(cx.spawn(async move |this, cx| {
                let Ok(value) = request.await else { return };
                this.update(cx, |this, cx| {
                    if this.state.buffer().version() != version {
                        return;
                    }
                    this.sync_lens_links();
                    let buffer = this.state.buffer();
                    this.lens_links.links = parse_document_links(&value)
                        .into_iter()
                        .map(|link| EditorLink {
                            range: range_to_offsets(buffer, link.range, encoding),
                            link,
                        })
                        .collect();
                    this.lens_links.hovered_link = None;
                    cx.notify();
                })
                .ok();
            }));
        }
    }

    /// Fills in lenses that came without a command (rust-analyzer's
    /// reference and implementation counts).
    fn resolve_lenses(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self.lsp.doc.as_ref() else {
            return;
        };
        let caps = doc.client.capabilities().unwrap_or_default();
        if caps["codeLensProvider"]["resolveProvider"] != true {
            return;
        }
        let requests: Vec<_> = self
            .lens_links
            .lenses
            .iter()
            .enumerate()
            .filter(|(_, l)| l.lens.command.is_none())
            .take(RESOLVE_LIMIT)
            .map(|(i, l)| {
                let request = doc.client.request("codeLens/resolve", l.lens.raw.clone());
                async move { (i, request.await) }
            })
            .collect();
        if requests.is_empty() {
            return;
        }
        let generation = self.lens_links.generation;
        self.lens_links.resolve_task = Some(cx.spawn(async move |this, cx| {
            let answers = futures::future::join_all(requests).await;
            this.update(cx, |this, cx| {
                if this.lens_links.generation != generation {
                    return;
                }
                for (index, answer) in answers {
                    if let (Ok(value), Some(lens)) = (answer, this.lens_links.lenses.get_mut(index))
                    {
                        lens.lens.apply_resolved(&value);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Moves lens and link offsets over the edits made since they were
    /// computed (dropping them when the edits are no longer known).
    pub(super) fn sync_lens_links(&mut self) {
        let buffer = self.state.buffer();
        let version = buffer.version();
        if self.lens_links.version == version {
            return;
        }
        let Some(edits) = buffer.edits_since(self.lens_links.version) else {
            self.lens_links.version = version;
            self.lens_links.lenses.clear();
            self.lens_links.links.clear();
            self.lens_links.generation += 1;
            return;
        };
        let shift = |range: &mut Range<usize>| {
            for (edit, new_len) in &edits {
                let start = transform_offset(range.start, edit, *new_len, false);
                let end = transform_offset(range.end, edit, *new_len, true).max(start);
                *range = start..end;
            }
        };
        for lens in &mut self.lens_links.lenses {
            shift(&mut lens.range);
        }
        for link in &mut self.lens_links.links {
            shift(&mut link.range);
        }
        self.lens_links.version = version;
    }

    /// Buffer rows that get a lens row above them.
    pub(super) fn lens_rows(&self) -> Vec<usize> {
        if !self.lens_links.enabled {
            return Vec::new();
        }
        let buffer = self.state.buffer();
        let mut rows: Vec<usize> = self
            .lens_links
            .lenses
            .iter()
            .filter(|l| l.lens.command.is_none() || !l.lens.title().is_empty())
            .map(|l| buffer.row_of(l.range.start.min(buffer.len())))
            .collect();
        rows.dedup();
        rows
    }

    /// Shapes the lens rows among display rows `rows`: (text, origin) to
    /// paint and where each title is, for clicks.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn layout_lens_rows(
        &self,
        rows: Range<usize>,
        bounds: Bounds<Pixels>,
        text_left: Pixels,
        scroll_x: Pixels,
        style: &FrameStyle,
        colors: (Hsla, Hsla),
        window: &mut Window,
    ) -> (Vec<(ShapedLine, Point<Pixels>)>, Vec<LensHit>) {
        let mut texts = Vec::new();
        let mut hits = Vec::new();
        if self.lens_links.lenses.is_empty() {
            return (texts, hits);
        }
        let (muted, hover) = colors;
        let buffer = self.state.buffer();
        let font_size = (style.font_size * 0.85).round();
        let line_height = style.line_height;
        let shape = |text: &str, color: Hsla, underline: bool, window: &mut Window| {
            let text: SharedString = text.to_string().into();
            let run = TextRun {
                len: text.len(),
                font: style.font.clone(),
                color,
                background_color: None,
                underline: underline.then_some(UnderlineStyle {
                    color: Some(color),
                    thickness: px(1.),
                    wavy: false,
                }),
                strikethrough: None,
            };
            window
                .text_system()
                .shape_line(text, font_size, &[run], None)
        };
        for display_row in rows {
            let Some(buffer_row) = self.display_map.block_at(display_row) else {
                continue;
            };
            let line_range = buffer.line_range(buffer_row);
            let indent = buffer.indent_of(buffer_row);
            let cells = ferrumeditor_core::display::visual_col(
                &indent,
                indent.len(),
                self.state.settings.tab_size,
            );
            let mut x = text_left + style.char_width * cells as f32 - scroll_x;
            let top = bounds.top() + line_height * display_row as f32 - self.scroll_y;
            let on_row = self.lens_links.lenses.iter().enumerate().filter(|(_, l)| {
                l.range.start >= line_range.start && l.range.start <= line_range.end
            });
            let mut first = true;
            for (index, lens) in on_row {
                let title = lens.lens.title();
                if title.is_empty() {
                    continue;
                }
                if !first {
                    let separator = shape(" | ", muted.opacity(0.6), false, window);
                    let width = separator.width;
                    texts.push((separator, point(x, top)));
                    x += width;
                }
                first = false;
                let hovered = self.lens_links.hovered_lens == Some(index);
                let shaped = shape(title, if hovered { hover } else { muted }, hovered, window);
                let width = shaped.width;
                hits.push(LensHit {
                    bounds: Bounds::new(point(x, top), size(width, line_height)),
                    lens: index,
                });
                texts.push((shaped, point(x, top)));
                x += width;
            }
        }
        (texts, hits)
    }

    /// The lens drawn under `position`.
    pub(super) fn lens_at(&self, position: Point<Pixels>) -> Option<usize> {
        let layout = self.last_layout.as_ref()?;
        layout
            .lens_hits
            .iter()
            .find(|h| h.bounds.contains(&position))
            .map(|h| h.lens)
    }

    /// The link containing buffer `offset`.
    pub(super) fn link_at(&self, offset: usize) -> Option<usize> {
        self.lens_links
            .links
            .iter()
            .position(|l| l.range.start <= offset && offset < l.range.end)
    }

    /// The underlined link's range, while ⌘ is held over it.
    pub(super) fn hovered_link_range(&self) -> Option<Range<usize>> {
        self.lens_links
            .hovered_link
            .and_then(|i| self.lens_links.links.get(i))
            .map(|l| l.range.clone())
    }

    /// Mouse moved (no button): which lens or ⌘-link is under it.
    pub(super) fn lens_link_hover(
        &mut self,
        position: Point<Pixels>,
        offset: Option<usize>,
        platform: bool,
        cx: &mut Context<Self>,
    ) {
        let lens = self.lens_at(position);
        let link = offset.filter(|_| platform).and_then(|o| self.link_at(o));
        if lens != self.lens_links.hovered_lens || link != self.lens_links.hovered_link {
            self.lens_links.hovered_lens = lens;
            self.lens_links.hovered_link = link;
            cx.notify();
        }
    }

    /// Runs the lens at `index`.
    pub(super) fn run_lens(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(lens) = self.lens_links.lenses.get(index) else {
            return;
        };
        let Some(command) = lens.lens.command.clone() else {
            return;
        };
        let root = self
            .git_repo
            .clone()
            .or_else(|| {
                self.path
                    .as_deref()
                    .and_then(|p| p.parent())
                    .map(Into::into)
            })
            .unwrap_or_default();
        match lens_action(&command, &root) {
            action @ (LensAction::Run(_) | LensAction::Debug(_)) => {
                cx.emit(EditorEvent::RunLens(action));
            }
            LensAction::References(locations) => cx.emit(EditorEvent::References {
                locations,
                encoding: self.encoding(),
                symbol: command.title.clone(),
            }),
            LensAction::Execute(command) => self.execute_command(command, cx),
            LensAction::Nothing => {}
        }
    }

    /// ⌘-click on a link: opens it, resolving its target first if the
    /// server sent it without one.
    pub(super) fn open_link(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(link) = self.lens_links.links.get(index) else {
            return;
        };
        if let Some(target) = link.link.target.clone() {
            self.open_link_target(&target, cx);
            return;
        }
        let Some(doc) = self.lsp.doc.as_ref() else {
            return;
        };
        let caps = doc.client.capabilities().unwrap_or_default();
        if caps["documentLinkProvider"]["resolveProvider"] != true {
            cx.emit(EditorEvent::Notice("This link has no target".into()));
            return;
        }
        let request = doc
            .client
            .request("documentLink/resolve", link.link.raw.clone());
        self.lens_links.open_task = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |this, cx| {
                match result.ok().as_ref().and_then(DocumentLink::parse) {
                    Some(DocumentLink {
                        target: Some(target),
                        ..
                    }) => this.open_link_target(&target, cx),
                    _ => cx.emit(EditorEvent::Notice("This link has no target".into())),
                }
            })
            .ok();
        }));
    }

    fn open_link_target(&mut self, target: &str, cx: &mut Context<Self>) {
        match link_target(target) {
            LinkTarget::Url(url) => cx.open_url(&url),
            LinkTarget::File { uri, position } => {
                if uri_to_path(&uri).is_none() {
                    cx.emit(EditorEvent::Notice(format!("Can't open {target}")));
                    return;
                }
                let at = position.unwrap_or_default();
                cx.emit(EditorEvent::Navigate {
                    locations: vec![Location {
                        uri,
                        range: LspRange { start: at, end: at },
                    }],
                    encoding: self.encoding(),
                });
            }
        }
    }
}

#[cfg(test)]
impl EditorView {
    /// Lens titles by buffer row.
    pub fn lens_titles(&self) -> Vec<(usize, String)> {
        let buffer = self.state.buffer();
        self.lens_links
            .lenses
            .iter()
            .map(|l| (buffer.row_of(l.range.start), l.lens.title().to_string()))
            .collect()
    }

    /// Link ranges (buffer offsets).
    pub fn link_ranges(&self) -> Vec<Range<usize>> {
        self.lens_links
            .links
            .iter()
            .map(|l| l.range.clone())
            .collect()
    }

    pub fn click_lens(&mut self, index: usize, cx: &mut Context<Self>) {
        self.run_lens(index, cx);
    }

    pub fn click_link_at(&mut self, offset: usize, cx: &mut Context<Self>) {
        if let Some(index) = self.link_at(offset) {
            self.open_link(index, cx);
        }
    }
}
