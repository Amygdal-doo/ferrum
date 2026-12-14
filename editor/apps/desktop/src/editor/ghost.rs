//! AI Tab completions (`ferrumeditor_core::ai_complete`): after a pause in
//! typing (`ai_completion_delay_ms`) the text around the caret goes to the
//! ⌘K model, and its answer shows as dimmed ghost text at the caret. The
//! first line sits in the line (the rest of the line moves right), further
//! lines show as a block over the lines below. Tab accepts it, ⌘→ its next
//! word, ⌥] / ⌥[ cycle alternatives, Escape dismisses; typing what it
//! shows keeps it. Not shown with the completion menu or snippet stops
//! open, with several cursors or a selection, or when `ai_completion` is
//! off (unset: on when the model has a key).

use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ferrumeditor_core::ai_complete::{
    self, CompletionSource, FimRequest, ModelCompletions, PREFIX_BYTES, SUFFIX_BYTES,
};
use ferrumeditor_core::config::set_bool_value;
use ferrumeditor_core::history::EditKind;
use ferrumeditor_core::theme::Theme;
use gpui::{
    App, AppContext as _, Bounds, Context, Global, Hsla, PaintQuad, Pixels, Point, ShapedLine,
    SharedString, Task, TextAlign, TextRun, Window, fill, point, size,
};

use super::element::{Frame, FrameStyle};
use super::{EditorEvent, EditorView};
use crate::settings::Settings;
use crate::theme_apply::ui;

/// Where suggestions come from instead of the ⌘K model (tests install a
/// fake).
pub struct AiCompletionSource(pub Arc<dyn CompletionSource>);

impl Global for AiCompletionSource {}

/// Whether the ⌘K model has a key, checked off the UI thread (keychain).
#[derive(Default)]
struct AiConfigured {
    configured: Option<bool>,
    checked: Option<Instant>,
    checking: bool,
}

impl Global for AiConfigured {}

/// A key added later is noticed after this long.
const RECHECK: Duration = Duration::from_secs(60);

/// Commands after which a new suggestion is asked for.
const RESCHEDULE: &[&str] = &[
    "editor:newline",
    "editor:backspace",
    "editor:delete-word-left",
    "editor:tab",
];

fn source(cx: &mut App) -> Option<Arc<dyn CompletionSource>> {
    if let Some(source) = cx.try_global::<AiCompletionSource>() {
        return Some(source.0.clone());
    }
    // Tests never reach a real model or the keychain.
    if cfg!(test) {
        return None;
    }
    let store = super::inline_edit::model_store(cx);
    let (provider, model) = ferrumeditor_core::inline_edit::pick_model(
        cx.try_global::<super::PaneAgent>()
            .and_then(|a| a.0.as_deref()),
        &store,
    );
    Some(Arc::new(ModelCompletions {
        store,
        provider,
        model,
    }))
}

/// Whether AI completions are on: the `ai_completion` setting, else
/// whether the model has a key (as last checked).
pub fn ai_completions_enabled(cx: &App) -> bool {
    let configured = cx
        .try_global::<AiConfigured>()
        .and_then(|c| c.configured)
        .unwrap_or(false);
    ai_complete::enabled(cx.global::<Settings>().config.ai_completion, configured)
}

/// Checks in the background whether the model has a key, when the
/// setting is unset and the last answer is missing or old.
fn refresh_configured(cx: &mut App) {
    if cx.global::<Settings>().config.ai_completion.is_some() {
        return;
    }
    let state = cx.default_global::<AiConfigured>();
    if state.checking || state.checked.is_some_and(|at| at.elapsed() < RECHECK) {
        return;
    }
    let Some(source) = source(cx) else {
        return;
    };
    cx.default_global::<AiConfigured>().checking = true;
    cx.spawn(async move |cx| {
        let configured = cx
            .background_spawn(async move { source.configured() })
            .await;
        cx.update(|cx| {
            let state = cx.default_global::<AiConfigured>();
            state.configured = Some(configured);
            state.checked = Some(Instant::now());
            state.checking = false;
            cx.refresh_windows();
        });
    })
    .detach();
}

/// "Editor: Toggle AI Completions" and the status bar switch: flips the
/// setting and writes it to `config.toml`. Returns the new state.
pub fn toggle_ai_completions(cx: &mut App) -> Result<bool, String> {
    let on = !ai_completions_enabled(cx);
    let settings = cx.global_mut::<Settings>();
    settings.config.ai_completion = Some(on);
    let path = settings.files.as_ref().map(|f| f.config.clone());
    cx.refresh_windows();
    let Some(path) = path else {
        return Ok(on);
    };
    let source = std::fs::read_to_string(&path).unwrap_or_default();
    std::fs::write(&path, set_bool_value(&source, "ai_completion", on))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(on)
}

/// The suggestion on screen.
struct Shown {
    /// Caret offset it belongs to.
    at: usize,
    /// Buffer version it belongs to.
    version: u64,
    alternatives: Vec<String>,
    index: usize,
}

#[derive(Default)]
pub(super) struct Ghost {
    shown: Option<Shown>,
    /// The pause, then the request; dropping it cancels both.
    task: Option<Task<()>>,
}

/// Ghost text ready to paint: covers hiding what it moves, then lines.
pub(super) struct GhostPaint {
    covers: Vec<PaintQuad>,
    lines: Vec<(ShapedLine, Point<Pixels>)>,
}

impl GhostPaint {
    pub(super) fn paint(self, line_height: Pixels, window: &mut Window, cx: &mut App) {
        for quad in self.covers {
            window.paint_quad(quad);
        }
        for (line, origin) in &self.lines {
            if let Err(error) = line.paint(*origin, line_height, TextAlign::Left, None, window, cx)
            {
                eprintln!("ferrumeditor: failed to paint ghost text: {error:#}");
            }
        }
    }
}

impl EditorView {
    /// Nothing else is going on at a single caret, and completions are on.
    fn ai_allowed(&self, cx: &App) -> bool {
        ai_completions_enabled(cx) && self.ai_quiet()
    }

    /// A single caret, no menu, snippet stops, ⌘K prompt or composition.
    fn ai_quiet(&self) -> bool {
        self.completion.is_none()
            && self.state.snippet_session().is_none()
            && self.state.selections().len() == 1
            && self.state.primary().is_empty()
            && self.inline.is_none()
            && self.marked_range.is_none()
    }

    /// The suggestion to show now: (caret, text).
    fn visible_ghost(&self, cx: &App) -> Option<(usize, &str)> {
        let shown = self.ghost.shown.as_ref()?;
        let fresh =
            shown.version == self.state.buffer().version() && shown.at == self.state.primary().head;
        let text = shown.alternatives.get(shown.index)?;
        (fresh && self.ai_allowed(cx)).then_some((shown.at, text.as_str()))
    }

    pub(super) fn dismiss_ghost(&mut self) {
        self.ghost.shown = None;
        self.ghost.task = None;
    }

    /// Waits for the pause, then asks for a suggestion at the caret.
    /// `delay`: false for ⌥] with nothing shown.
    fn schedule_ai_completion(&mut self, delay: bool, cx: &mut Context<Self>) {
        self.dismiss_ghost();
        refresh_configured(cx);
        // Unset and not checked yet: the check ends during the pause.
        let unknown = cx.global::<Settings>().config.ai_completion.is_none()
            && cx
                .try_global::<AiConfigured>()
                .is_none_or(|c| c.configured.is_none());
        if !self.ai_quiet() || !(unknown || ai_completions_enabled(cx)) {
            return;
        }
        let Some(source) = source(cx) else {
            return;
        };
        let wait = Duration::from_millis(if delay {
            cx.global::<Settings>().config.ai_completion_delay_ms
        } else {
            0
        });
        let version = self.state.buffer().version();
        let at = self.state.primary().head;
        self.ghost.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let Ok(Some(request)) = this.update(cx, |this, cx| this.fim_request(version, at, cx))
            else {
                return;
            };
            let result = source.complete(request).await;
            this.update(cx, |this, cx| this.show_ghost(version, at, result, cx))
                .ok();
        }));
    }

    /// The request for the caret, if nothing moved during the pause.
    fn fim_request(&self, version: u64, at: usize, cx: &App) -> Option<FimRequest> {
        let buffer = self.state.buffer();
        if buffer.version() != version || self.state.primary().head != at || !self.ai_allowed(cx) {
            return None;
        }
        // A few bytes more than the windows, cut on char boundaries there.
        let start = buffer.clip(at.saturating_sub(PREFIX_BYTES + 4));
        let end = buffer.clip((at + SUFFIX_BYTES + 4).min(buffer.len()));
        Some(FimRequest::new(
            &buffer.slice(start..end),
            at - start,
            self.path.clone(),
            self.state.language,
        ))
    }

    fn show_ghost(
        &mut self,
        version: u64,
        at: usize,
        result: Result<Vec<String>, String>,
        cx: &mut Context<Self>,
    ) {
        self.ghost.task = None;
        let alternatives = match result {
            Ok(alternatives) => alternatives,
            Err(error) => {
                tracing::debug!("ai completion: {error}");
                return;
            }
        };
        if alternatives.is_empty()
            || self.state.buffer().version() != version
            || self.state.primary().head != at
        {
            return;
        }
        self.ghost.shown = Some(Shown {
            at,
            version,
            alternatives,
            index: 0,
        });
        cx.notify();
    }

    /// After plain typing: keeps the suggestion when the text typed is
    /// its start, else asks again after the pause.
    pub(super) fn ghost_after_typing(&mut self, typed: &str, cx: &mut Context<Self>) {
        let head = self.state.primary().head;
        let consumed = self.ghost.shown.as_ref().is_some_and(|s| {
            self.state.selections().len() == 1
                && head == s.at + typed.len()
                && s.alternatives
                    .get(s.index)
                    .is_some_and(|a| a.starts_with(typed))
        });
        if consumed && self.advance_ghost(typed.len(), cx) {
            return;
        }
        self.schedule_ai_completion(true, cx);
    }

    /// The first `len` bytes of the shown suggestion are now in the
    /// buffer: the rest stays shown at the caret. False when none is left.
    fn advance_ghost(&mut self, len: usize, cx: &mut Context<Self>) -> bool {
        let Some(shown) = self.ghost.shown.as_mut() else {
            return false;
        };
        let Some(current) = shown.alternatives.get(shown.index) else {
            return false;
        };
        let taken = current[..len].to_string();
        let head = self.state.primary().head;
        let buffer = self.state.buffer();
        // Auto-closed brackets may now follow the caret.
        let suffix = buffer.slice(head..buffer.clip((head + 200).min(buffer.len())));
        let mut alternatives: Vec<String> = Vec::new();
        let mut index = 0;
        for (i, alternative) in shown.alternatives.iter().enumerate() {
            let Some(rest) = alternative.strip_prefix(taken.as_str()) else {
                continue;
            };
            let Some(rest) = ai_complete::tidy(rest, "", &suffix) else {
                continue;
            };
            if i == shown.index {
                index = alternatives.len();
            }
            alternatives.push(rest);
        }
        if alternatives.is_empty() {
            self.ghost.shown = None;
            return false;
        }
        self.ghost.shown = Some(Shown {
            at: head,
            version: buffer.version(),
            alternatives,
            index,
        });
        self.ghost.task = None;
        cx.notify();
        true
    }

    /// Inserts `text` at the caret as one undo step.
    fn insert_ghost_text(&mut self, at: usize, text: &str, cx: &mut Context<Self>) {
        self.state
            .replace_and_select(at..at, text, None, EditKind::Other);
        self.request_autoscroll();
        self.after_edit(cx);
        cx.emit(EditorEvent::SelectionsChanged);
    }

    /// Ghost keys, before other commands. True when handled; any other
    /// command dismisses the suggestion.
    pub(super) fn ghost_command(&mut self, name: &str, cx: &mut Context<Self>) -> bool {
        let visible = self
            .visible_ghost(cx)
            .map(|(at, text)| (at, text.to_string()));
        match (name, visible) {
            ("editor:next-ai-suggestion" | "editor:previous-ai-suggestion", Some(_)) => {
                if let Some(shown) = self.ghost.shown.as_mut() {
                    let count = shown.alternatives.len() as isize;
                    let step = if name.starts_with("editor:next") {
                        1
                    } else {
                        -1
                    };
                    shown.index = (shown.index as isize + step).rem_euclid(count) as usize;
                }
                cx.notify();
                true
            }
            // Nothing shown: ask now.
            ("editor:next-ai-suggestion" | "editor:previous-ai-suggestion", None) => {
                self.schedule_ai_completion(false, cx);
                true
            }
            ("editor:tab", Some((at, text))) => {
                self.dismiss_ghost();
                self.insert_ghost_text(at, &text, cx);
                true
            }
            // ⌘→ (also End): the next word.
            ("editor:move-to-line-end", Some((at, text))) => {
                let len = ai_complete::next_word(&text);
                self.insert_ghost_text(at, &text[..len], cx);
                if !self.advance_ghost(len, cx) {
                    self.dismiss_ghost();
                }
                true
            }
            ("editor:cancel", Some(_)) => {
                self.dismiss_ghost();
                cx.notify();
                true
            }
            _ => {
                self.dismiss_ghost();
                false
            }
        }
    }

    /// After an editing command ran: Enter, Backspace… ask again.
    pub(super) fn ghost_after_command(&mut self, name: &str, edited: bool, cx: &mut Context<Self>) {
        if edited && RESCHEDULE.contains(&name) {
            self.schedule_ai_completion(true, cx);
        }
    }

    /// Shapes the suggestion for paint: its first line at the caret, the
    /// rest of the caret's line after it (after its last line when it has
    /// several), further lines over the rows below.
    pub(super) fn prepaint_ghost(
        &self,
        frame: &Frame,
        style: &FrameStyle,
        theme: &Theme,
        window: &mut Window,
        cx: &App,
    ) -> Option<GhostPaint> {
        let (at, text) = self.visible_ghost(cx)?;
        let layout = &frame.layout;
        let row = layout.rows.iter().find(|r| r.contains_offset(at))?;
        let lh = layout.line_height;
        let origin_x = layout.text_left - layout.scroll_x;
        let caret_x = origin_x + row.x_for_offset(at);
        let tab = " ".repeat(self.state.settings.tab_size);
        let text_color = ui(theme, "text");
        let ghost_color = text_color.opacity(0.45);
        let shape = |text: String, color: Hsla, window: &mut Window| {
            let run = TextRun {
                len: text.len(),
                font: style.font.clone(),
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            window
                .text_system()
                .shape_line(SharedString::from(text), style.font_size, &[run], None)
        };
        let buffer = self.state.buffer();
        let row_end = row.line_start + row.segment.end;
        let rest = buffer.slice(at..row_end.max(at)).replace('\t', &tab);
        let lines: Vec<String> = text.split('\n').map(|l| l.replace('\t', &tab)).collect();
        let background = ui(theme, "editor").opacity(1.);
        let tint = style
            .highlight_current_line
            .then(|| ui(theme, "current_line"));
        let area = frame.text_area;
        let cover =
            |covers: &mut Vec<PaintQuad>, x: Range<Pixels>, top: Pixels, tint: Option<Hsla>| {
                let bounds = Bounds::new(point(x.start, top), size(x.end - x.start, lh));
                covers.push(fill(bounds, background));
                if let Some(tint) = tint {
                    covers.push(fill(bounds, tint));
                }
            };
        let mut paint = GhostPaint {
            covers: Vec::new(),
            lines: Vec::new(),
        };
        if !rest.is_empty() {
            cover(&mut paint.covers, caret_x..area.right(), row.top, tint);
        }
        let last = lines.len() - 1;
        for (i, line) in lines.into_iter().enumerate() {
            let (x, top) = if i == 0 {
                (caret_x, row.top)
            } else {
                let top = row.top + lh * i as f32;
                // A block over the rows below, a little tinted.
                cover(
                    &mut paint.covers,
                    area.left()..area.right(),
                    top,
                    Some(ui(theme, "current_line").opacity(0.6)),
                );
                (origin_x, top)
            };
            let shaped = shape(line, ghost_color, window);
            let end = x + shaped.width;
            paint.lines.push((shaped, point(x, top)));
            if i == last && !rest.is_empty() {
                let rest = shape(rest.clone(), text_color, window);
                paint.lines.push((rest, point(end, top)));
            }
        }
        Some(paint)
    }
}

#[cfg(test)]
impl EditorView {
    /// The suggestion on screen, if any.
    pub fn ghost_text(&self, cx: &App) -> Option<String> {
        self.visible_ghost(cx).map(|(_, text)| text.to_string())
    }

    /// A request is waiting (pause or model).
    pub fn ghost_pending(&self) -> bool {
        self.ghost.task.is_some()
    }
}
