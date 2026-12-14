//! The text editor view: an [`EditorState`] from the core crate plus file
//! metadata, scroll state, syntax highlights, git marks and search
//! matches. Rendering lives in `element`, input in `input`, command
//! dispatch in `commands`, background work in `background`, find support
//! in `search`, code folding in `folding`, the minimap in `minimap`,
//! rulers and whitespace marks in `marks`, ⌘K agent edits in `inline_edit`, AI Tab
//! completions in `ghost`; language server
//! features in `lsp`, `lsp_actions`, `lsp_nav` and `peek`
//! (implementation, peek, hierarchies), `completion`, `popups`, `lsp_decor` (inlay hints),
//! `semantic` (semantic tokens) and `lsp_assist` (lightbulb, symbol highlights, format
//! selection and on type), `lsp_editing` (expand selection, linked editing, Emmet) and
//! `lsp_lens` (code lenses, document links); the file's symbols in `symbols`, sticky
//! scroll in `sticky`.

mod background;
mod blame;
mod blink;
mod brackets;
mod commands;
mod completion;
mod decorations;
mod element;
mod folding;
mod ghost;
mod history;
mod hunks;
mod inline_edit;
mod input;
mod layout;
mod lsp;
mod lsp_actions;
mod lsp_assist;
mod lsp_decor;
mod lsp_editing;
mod lsp_lens;
mod lsp_nav;
mod marks;
mod minimap;
mod peek;
mod popups;
mod search;
mod semantic;
mod sticky;
mod symbols;

use ferrum_ui::theme::ActiveTheme as _;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use ferrumeditor_core::display::DisplayMap;
use ferrumeditor_core::editor::EditorState;
use ferrumeditor_core::files::{DiskStamp, LineEnding, LoadedFile, SaveOptions};
use ferrumeditor_core::folding::{FoldRegion, Folds};
use ferrumeditor_core::git::LineMark;
use ferrumeditor_core::highlight::HighlightSpan;
use ferrumeditor_core::host::{Host, LocalHost};
use ferrumeditor_core::language::Language;
use gpui::{
    App, Context, CursorStyle, EventEmitter, FocusHandle, Focusable, IntoElement, MouseButton,
    Pixels, Point, Render, SharedString, Subscription, Task, Window, div, prelude::*, px,
};

#[cfg(test)]
pub use blink::BLINK_INTERVAL;
#[cfg(test)]
pub use ghost::AiCompletionSource;
pub use ghost::{ai_completions_enabled, toggle_ai_completions};
pub use history::{SnapshotOf, local_history};
#[cfg(test)]
pub use inline_edit::InlineModels;
pub use inline_edit::PaneAgent;
pub use layout::LayoutSnapshot;
pub use search::SearchState;

use crate::lsp_store::LspStore;
use crate::settings::Settings;

/// Files above this size are not syntax highlighted.
const HIGHLIGHT_LIMIT: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditorEvent {
    /// Text changed (dirty state / title may have changed).
    Edited,
    /// Cursors or selections moved.
    SelectionsChanged,
    Saved,
    Focused,
    /// Go to definition found these places.
    Navigate {
        locations: Vec<ferrumeditor_core::lsp::Location>,
        encoding: ferrumeditor_core::lsp::PositionEncoding,
    },
    /// A message for the status notice.
    Notice(String),
    /// Apply a workspace edit (rename, code action) across files, then run
    /// the server `command` if there is one.
    ApplyEdit {
        edit: ferrumeditor_core::lsp::WorkspaceEdit,
        encoding: ferrumeditor_core::lsp::PositionEncoding,
        label: String,
        command: Option<ferrumeditor_core::lsp::features::LspCommand>,
    },
    /// Show what a workspace edit (rename) changes, file by file, and
    /// apply it only when the user accepts.
    PreviewEdit {
        edit: ferrumeditor_core::lsp::WorkspaceEdit,
        encoding: ferrumeditor_core::lsp::PositionEncoding,
        label: String,
    },
    /// Find all references found these places.
    References {
        locations: Vec<ferrumeditor_core::lsp::Location>,
        encoding: ferrumeditor_core::lsp::PositionEncoding,
        symbol: String,
    },
    /// Code actions to pick from.
    CodeActions(Vec<ferrumeditor_core::lsp::features::CodeAction>),
    /// The breakpoint lane of the gutter was clicked at this 0-based line.
    ToggleBreakpoint(usize),
    /// A code lens to run as a task or debug (rust-analyzer's Run / Debug).
    RunLens(ferrumeditor_core::lsp::lens::LensAction),
    /// The breakpoint lane was right-clicked at this 0-based line: edit the
    /// breakpoint's condition, hit count or log message.
    EditBreakpoint(usize),
    /// Restore the local history snapshot this read-only view shows.
    RestoreSnapshot,
    /// The file's symbols changed (breadcrumbs and outline redraw).
    SymbolsChanged,
    /// Peek Definition / References found these places: the workspace
    /// reads their snippets and calls `show_peek`.
    Peek {
        locations: Vec<ferrumeditor_core::lsp::Location>,
        encoding: ferrumeditor_core::lsp::PositionEncoding,
        title: String,
    },
    /// The call / type hierarchy roots at the caret, for the panel.
    Hierarchy {
        kind: ferrumeditor_core::lsp::hierarchy::HierarchyKind,
        items: Vec<ferrumeditor_core::lsp::hierarchy::HierarchyItem>,
        encoding: ferrumeditor_core::lsp::PositionEncoding,
    },
}

/// A breakpoint in the gutter: 0-based line, verified by the adapter
/// (`None` = no session) and its kind (the glyph).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BreakpointMark {
    pub line: usize,
    pub verified: Option<bool>,
    pub kind: ferrumeditor_core::dap::BreakpointKind,
}

/// Debugger marks for the gutter: breakpoints and where execution is
/// paused.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DebugMarks {
    pub breakpoints: Vec<BreakpointMark>,
    pub exec_line: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragMode {
    Char,
    Word,
    Line,
    Column,
}

#[derive(Debug, Clone)]
struct DragState {
    mode: DragMode,
    /// Range selected by the initial click (word / line), or the anchor.
    origin: Range<usize>,
    column_origin: Option<ferrumeditor_core::display::DisplayPoint>,
}

pub struct EditorView {
    pub state: EditorState,
    pub path: Option<PathBuf>,
    pub line_ending: LineEnding,
    pub bom: bool,
    pub disk_stamp: Option<DiskStamp>,
    focus_handle: FocusHandle,
    pub display_map: DisplayMap,
    pub soft_wrap: bool,
    pub show_line_numbers: bool,
    pub show_indent_guides: bool,
    pub show_minimap: bool,
    /// Zen mode: `Some(hide line numbers)`; the minimap hides too.
    pub zen: Option<bool>,
    pub show_sticky_scroll: bool,
    /// Ruler columns and whitespace marks (config, per language and project).
    pub rulers: Vec<usize>,
    pub render_whitespace: ferrumeditor_core::whitespace::RenderWhitespace,
    /// A click in the minimap is being dragged.
    minimap_drag: bool,
    scroll_y: Pixels,
    scroll_x: Pixels,
    autoscroll: bool,
    highlights: Arc<Vec<HighlightSpan>>,
    /// Brackets outside strings and comments, from the last highlight pass.
    brackets: Arc<Vec<ferrumeditor_core::bracket_pairs::Bracket>>,
    pub show_bracket_colors: bool,
    blink: blink::Blink,
    highlight_version: Option<u64>,
    highlight_cancel: Arc<AtomicUsize>,
    highlight_task: Option<Task<()>>,
    /// Foldable regions from the last tree-sitter pass, by header row.
    fold_regions: Arc<Vec<FoldRegion>>,
    /// Folded regions, kept in step with edits.
    folds: Folds,
    pub git_repo: Option<PathBuf>,
    git_base: Option<Arc<String>>,
    git_marks: Arc<Vec<(usize, LineMark)>>,
    git_version: Option<u64>,
    git_task: Option<Task<()>>,
    /// Hunks, the hunk popover and inline blame.
    git_ui: hunks::GitUi,
    pub search: SearchState,
    marked_range: Option<Range<usize>>,
    drag: Option<DragState>,
    /// Pointer of the drag in progress, for the edge autoscroll timer.
    drag_pointer: Option<Point<Pixels>>,
    /// Edge autoscroll timer of a selection drag (see `input`).
    drag_scroll: Option<Task<()>>,
    last_layout: Option<LayoutSnapshot>,
    /// Widest line in chars (for horizontal scrolling), keyed by version.
    widest_line: (u64, usize),
    pub(crate) lsp: lsp::LspState,
    symbols: symbols::SymbolState,
    actions: lsp_actions::LspActions,
    editing: lsp_editing::LspEditing,
    lens_links: lsp_lens::LensLinks,
    inlays: lsp_decor::InlayState,
    semantic: semantic::SemanticState,
    assist: lsp_assist::AssistState,
    completion: Option<completion::CompletionMenu>,
    completion_task: Option<Task<()>>,
    /// The ⌘K agent edit: its prompt, then its answer under review.
    inline: Option<inline_edit::InlineEdit>,
    /// The AI Tab completion shown as ghost text, and its request.
    ghost: ghost::Ghost,
    pub debug_marks: DebugMarks,
    /// Set on a read-only local history snapshot view.
    pub snapshot: Option<SnapshotOf>,
    /// The file's machine is out of reach: no edits or saves until it is
    /// back (its unsaved changes stay).
    offline: bool,
    /// The pending `after_delay` auto-save.
    auto_save_task: Option<Task<()>>,
    /// Embedded in another view (a notebook cell): no vertical scroll of
    /// its own, as tall as its text (see [`Self::content_height`]).
    pub embedded: bool,
    /// The machine the file lives on: it is read, saved, stamped and run
    /// through git there.
    pub(crate) host: Arc<dyn Host>,
    /// The window it was opened in: its profile's settings apply.
    window_id: gpui::WindowId,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<EditorEvent> for EditorView {}

impl EditorView {
    pub fn new(
        text: &str,
        path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_on(Arc::new(LocalHost), text, path, window, cx)
    }

    /// [`Self::new`] for a file on `host`.
    pub fn new_on(
        host: Arc<dyn Host>,
        text: &str,
        path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let focus = cx.on_focus(&focus_handle, window, |this, _, cx| {
            this.blink_focus(true, cx);
            cx.emit(EditorEvent::Focused)
        });
        let blur = cx.on_blur(&focus_handle, window, |this, _, cx| {
            this.blink_focus(false, cx)
        });
        // Typing and moving keep the caret on for a moment.
        let edits = cx.subscribe_self(|this, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::Edited | EditorEvent::SelectionsChanged) {
                this.pause_blink(cx);
            }
        });
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            this.blink_window_activation(window.is_window_active(), cx)
        });
        let focus_out = cx.on_focus_out(&focus_handle, window, |this, _, _, cx| {
            this.on_focus_out(cx)
        });
        let mut subscriptions = vec![focus, blur, focus_out, edits, activation];
        if let Some(store) = LspStore::global(cx) {
            subscriptions
                .push(cx.subscribe(&store, |this, _, event, cx| this.on_lsp_event(event, cx)));
        }
        subscriptions.push(cx.on_release(|this, _| {
            if let Some(doc) = this.lsp.doc.take() {
                doc.client.notify(
                    "textDocument/didClose",
                    serde_json::json!({ "textDocument": { "uri": doc.uri } }),
                );
            }
        }));
        let first_line = text.lines().next().unwrap_or("");
        let language = path
            .as_deref()
            .map_or(Language::PlainText, |p| Language::detect(p, first_line));
        let settings = crate::settings::of(window, cx);
        let config = settings.config_for(path.as_deref());
        let state = EditorState::new(text, language, config.edit_settings(language));
        // On the UI thread, as always: a few `exists` calls up the folders.
        let git_repo = path
            .as_deref()
            .and_then(|p| ferrumeditor_core::git::repo_root_with(host.fs(), p));
        let mut this = Self {
            state,
            path,
            line_ending: LineEnding::Lf,
            bom: false,
            disk_stamp: None,
            focus_handle,
            display_map: DisplayMap::new(config.tab_size, None),
            soft_wrap: config.soft_wrap_for(language),
            show_line_numbers: config.show_line_numbers,
            show_indent_guides: config.show_indent_guides,
            show_minimap: config.minimap,
            zen: None,
            show_sticky_scroll: config.sticky_scroll,
            rulers: config.rulers_for(language),
            render_whitespace: config.render_whitespace,
            minimap_drag: false,
            scroll_y: px(0.),
            scroll_x: px(0.),
            autoscroll: false,
            highlights: Arc::default(),
            brackets: Arc::default(),
            show_bracket_colors: config.bracket_pair_colorization,
            blink: blink::Blink::new(window.is_window_active()),
            highlight_version: None,
            highlight_cancel: Arc::default(),
            highlight_task: None,
            fold_regions: Arc::default(),
            folds: Folds::default(),
            git_repo,
            git_base: None,
            git_marks: Arc::default(),
            git_version: None,
            git_task: None,
            git_ui: hunks::GitUi::default(),
            search: SearchState::default(),
            marked_range: None,
            drag: None,
            drag_pointer: None,
            drag_scroll: None,
            last_layout: None,
            widest_line: (u64::MAX, 0),
            lsp: lsp::LspState::default(),
            symbols: symbols::SymbolState::default(),
            actions: lsp_actions::LspActions::default(),
            editing: lsp_editing::LspEditing::default(),
            lens_links: lsp_lens::LensLinks::default(),
            inlays: lsp_decor::InlayState::new(config.inlay_hints),
            semantic: semantic::SemanticState::default(),
            assist: lsp_assist::AssistState::default(),
            completion: None,
            completion_task: None,
            inline: None,
            ghost: ghost::Ghost::default(),
            debug_marks: DebugMarks::default(),
            snapshot: None,
            offline: false,
            auto_save_task: None,
            embedded: false,
            host,
            window_id: crate::settings::window_id(window),
            _subscriptions: subscriptions,
        };
        this.refresh_disk_stamp();
        this.schedule_highlight(cx);
        this.load_git_base(cx);
        this.attach_lsp(cx);
        this
    }

    /// Opens a loaded file (of this machine).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn from_file(
        file: LoadedFile,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::from_file_on(Arc::new(LocalHost), file, path, window, cx)
    }

    /// Opens a file loaded from `host`.
    pub fn from_file_on(
        host: Arc<dyn Host>,
        file: LoadedFile,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::new_on(host, &file.text, Some(path), window, cx);
        this.line_ending = file.line_ending;
        this.bom = file.bom;
        this
    }

    pub fn language(&self) -> Language {
        self.state.language
    }

    /// The settings of the editor's window (its profile's).
    pub(crate) fn settings<'a>(&self, cx: &'a App) -> &'a Settings {
        crate::settings::in_window(Some(self.window_id), cx)
    }

    pub fn set_language(&mut self, language: Language, cx: &mut Context<Self>) {
        let changed = self.state.language != language;
        self.state.language = language;
        self.apply_settings(cx);
        self.highlight_version = None;
        self.schedule_highlight(cx);
        if changed {
            self.attach_lsp(cx);
        }
    }

    /// Re-reads per-language settings after config.toml (or the project's
    /// settings) changed.
    pub fn apply_settings(&mut self, cx: &mut Context<Self>) {
        let settings = self.settings(cx);
        self.state.settings = settings.config.edit_settings(self.state.language);
        self.soft_wrap = settings.config.soft_wrap_for(self.state.language);
        self.show_line_numbers = settings.config.show_line_numbers;
        self.show_indent_guides = settings.config.show_indent_guides;
        self.show_minimap = settings.config.minimap;
        // Code lenses on or off.
        self.lens_links_status(true, cx);
        let config = self.settings(cx).config_for(self.path.as_deref());
        let language = self.state.language;
        self.state.settings = config.edit_settings(language);
        self.soft_wrap = config.soft_wrap_for(language);
        self.show_line_numbers = config.show_line_numbers;
        self.show_indent_guides = config.show_indent_guides;
        self.show_minimap = config.minimap;
        self.show_sticky_scroll = config.sticky_scroll;
        self.rulers = config.rulers_for(language);
        self.render_whitespace = config.render_whitespace;
        self.show_bracket_colors = config.bracket_pair_colorization;
        self.apply_inlay_setting(cx);
        self.sync_blame_setting(cx);
        if self.embedded {
            self.embedded_overrides();
        }
        if self.blink.focused {
            self.pause_blink(cx);
        }
        cx.notify();
    }

    pub fn title(&self) -> SharedString {
        if let Some(snapshot) = &self.snapshot {
            let name = snapshot
                .source
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().to_string());
            return format!("{name} ({})", snapshot.label).into();
        }
        self.path.as_deref().and_then(Path::file_name).map_or_else(
            || "untitled".into(),
            |n| n.to_string_lossy().to_string().into(),
        )
    }

    pub fn is_dirty(&self) -> bool {
        !self.read_only()
            && (self.state.is_dirty() || (self.path.is_none() && !self.state.buffer().is_empty()))
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus_handle, cx);
    }

    pub fn save_options(&self, cx: &App) -> SaveOptions {
        let config = self.settings(cx).config_for(self.path.as_deref());
        let language = self.state.language;
        SaveOptions {
            line_ending: self.line_ending,
            bom: self.bom,
            trim_trailing_whitespace: config.trim_trailing_whitespace_for(language),
            ensure_final_newline: config.ensure_final_newline_for(language),
        }
    }

    /// Writes the buffer to `path` (or its current path).
    pub fn save(&mut self, path: Option<PathBuf>, cx: &mut Context<Self>) -> anyhow::Result<()> {
        if self.read_only() {
            anyhow::bail!("a local history snapshot is read-only");
        }
        if self.offline {
            anyhow::bail!("the connection to the remote host is lost");
        }
        let path = path
            .or_else(|| self.path.clone())
            .ok_or_else(|| anyhow::anyhow!("no path"))?;
        let bytes = ferrumeditor_core::files::encode(&self.state.text(), self.save_options(cx));
        ferrumeditor_core::files::write_atomic_with(self.host.fs(), &path, &bytes)?;
        self.record_history(&path, bytes.clone(), cx);
        let renamed = self.path.as_deref() != Some(path.as_path());
        if renamed {
            self.detach_lsp(cx);
        }
        self.path = Some(path);
        if renamed {
            let language = self.path.as_deref().map_or(Language::PlainText, |p| {
                Language::detect(p, &self.state.buffer().line(0))
            });
            self.git_repo = self
                .path
                .as_deref()
                .and_then(|p| ferrumeditor_core::git::repo_root_with(self.host.fs(), p));
            self.set_language(language, cx);
            self.attach_lsp(cx);
        }
        // Applying trim / final newline to the buffer keeps it equal to disk.
        let saved = String::from_utf8_lossy(&bytes).replace("\r\n", "\n");
        let saved = saved.strip_prefix('\u{feff}').unwrap_or(&saved).to_string();
        if saved != self.state.text() {
            self.state.set_text_preserving(&saved);
            self.after_edit(cx);
        }
        self.state.mark_saved();
        self.refresh_disk_stamp();
        self.load_git_base(cx);
        self.lsp_did_save();
        cx.emit(EditorEvent::Saved);
        cx.notify();
        Ok(())
    }

    /// The file was moved on disk (a server's rename-file edit).
    pub fn moved_to(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.detach_lsp(cx);
        let language = Language::detect(&path, &self.state.buffer().line(0));
        self.git_repo = ferrumeditor_core::git::repo_root_with(self.host.fs(), &path);
        self.path = Some(path);
        self.refresh_disk_stamp();
        let same_language = self.state.language == language;
        // A new language attaches by itself.
        self.set_language(language, cx);
        if same_language {
            self.attach_lsp(cx);
        }
        cx.emit(EditorEvent::Edited);
    }

    pub fn refresh_disk_stamp(&mut self) {
        self.disk_stamp = self
            .path
            .as_deref()
            .and_then(|p| ferrumeditor_core::files::disk_stamp_with(self.host.fs(), p));
    }

    /// Replaces the buffer with the file's current contents (undoable).
    pub fn reload_from_disk(&mut self, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let Some(path) = self.path.clone() else {
            return Ok(());
        };
        let file = ferrumeditor_core::files::load_with(self.host.fs(), &path)?;
        self.line_ending = file.line_ending;
        self.bom = file.bom;
        self.state.set_text_preserving(&file.text);
        self.state.mark_saved();
        self.refresh_disk_stamp();
        self.after_edit(cx);
        self.load_git_base(cx);
        Ok(())
    }

    /// Called after every command that may have edited the buffer.
    pub(crate) fn after_edit(&mut self, cx: &mut Context<Self>) {
        self.follow_lsp_decorations();
        self.schedule_highlight(cx);
        self.schedule_git_diff(cx);
        self.schedule_lsp_sync(cx);
        self.schedule_symbols(true, cx);
        self.hide_hover(cx);
        self.search.refresh(&self.state);
        self.schedule_auto_save(cx);
        cx.emit(EditorEvent::Edited);
        cx.notify();
    }

    pub(crate) fn request_autoscroll(&mut self) {
        self.autoscroll = true;
    }

    /// Scrolls so `line` (0-based) is near the top third of the view.
    pub fn scroll_to_line(&mut self, line: usize, cx: &mut Context<Self>) {
        self.autoscroll = true;
        let offset = self
            .state
            .buffer()
            .point_to_offset(ferrumeditor_core::buffer::Point::new(line, 0));
        let row = self.display_map.to_display(self.state.buffer(), offset).row;
        if let Some(layout) = &self.last_layout {
            let target = layout.line_height * row as f32 - layout.bounds.size.height / 3.;
            self.scroll_y = target.max(px(0.));
            self.autoscroll = false;
        }
        cx.notify();
    }

    pub fn scroll_line(&self) -> usize {
        self.last_layout.as_ref().map_or(0, |l| {
            let (row, _) = self
                .display_map
                .buffer_segment(self.state.buffer(), l.first_row);
            row
        })
    }

    /// Restores a scroll position (first visible buffer line).
    pub fn set_scroll_line(&mut self, line: usize) {
        let row = self.display_map.first_display_row(line);
        let line_height = self.last_layout.as_ref().map_or(px(20.), |l| l.line_height);
        self.scroll_y = line_height * row as f32;
    }

    pub fn set_debug_marks(&mut self, marks: DebugMarks, cx: &mut Context<Self>) {
        if self.debug_marks != marks {
            self.debug_marks = marks;
            cx.notify();
        }
    }

    pub fn cursor_point(&self) -> ferrumeditor_core::buffer::Point {
        self.state
            .buffer()
            .offset_to_point(self.state.primary().head)
    }

    /// Makes this an embedded editor (a notebook cell): it grows with its
    /// text instead of scrolling, and the parent scrolls it into view.
    pub fn set_embedded(&mut self, cx: &mut Context<Self>) {
        self.embedded = true;
        self.embedded_overrides();
        cx.notify();
    }

    fn embedded_overrides(&mut self) {
        self.soft_wrap = false;
        self.show_minimap = false;
        self.show_sticky_scroll = false;
        self.show_line_numbers = false;
        self.scroll_y = px(0.);
    }

    /// Line height for the current settings (as prepaint computes it).
    pub fn line_height(cx: &App) -> Pixels {
        let settings = crate::settings::current(cx);
        (px(settings.font_size()) * settings.config.line_height).round()
    }

    /// The height of all display rows: what an embedded editor asks for.
    pub fn content_height(&self, cx: &App) -> Pixels {
        Self::line_height(cx) * self.display_map.row_count() as f32
    }

    /// The minimap is drawn (never in Zen mode).
    pub fn minimap_shown(&self) -> bool {
        self.show_minimap && self.zen.is_none()
    }

    /// Line numbers are drawn (Zen mode may hide them).
    pub fn line_numbers_shown(&self) -> bool {
        self.show_line_numbers && self.zen != Some(true)
    }
}

#[cfg(test)]
impl EditorView {
    pub fn completion_labels(&self) -> Option<Vec<String>> {
        self.completion.as_ref().map(|m| {
            m.matches
                .iter()
                .map(|i| m.entries[*i].label.clone())
                .collect()
        })
    }

    pub fn hover_popup(&self) -> Option<&lsp::HoverPopup> {
        self.lsp.hover.as_ref()
    }

    pub fn server_ready(&self) -> bool {
        self.lsp.doc.as_ref().is_some_and(|d| d.client.is_ready())
    }

    /// The attached server's client (to ask the scripted server things).
    pub fn lsp_client(&self) -> Option<ferrumeditor_core::lsp::Client> {
        self.lsp.doc.as_ref().map(|d| d.client.clone())
    }

    pub fn inlay_hints_enabled(&self) -> bool {
        self.inlays.enabled
    }

    pub fn layout(&self) -> Option<&LayoutSnapshot> {
        self.last_layout.as_ref()
    }

    pub fn rename_open(&self) -> bool {
        self.actions.rename.is_some()
    }

    pub fn signature_label(&self) -> Option<String> {
        self.actions
            .signature
            .as_ref()
            .map(|s| s.help.label.clone())
    }
}

impl Focusable for EditorView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for EditorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let popups = self.render_popups(window, cx);
        div()
            .id("editor")
            .key_context("FerrumEditor")
            .track_focus(&self.focus_handle)
            .map(|this| {
                if self.embedded {
                    this.w_full()
                } else {
                    this.size_full()
                }
            })
            .min_w_0()
            .min_h_0()
            .bg(cx.theme().colors().editor_background)
            .cursor(if self.lens_links.wants_pointer() {
                CursorStyle::PointingHand
            } else {
                CursorStyle::IBeam
            })
            .on_action(cx.listener(Self::on_run_command))
            .on_key_down(cx.listener(Self::on_inline_edit_key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_scroll(cx.listener(Self::on_scroll))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !hovered {
                    this.hover_left(cx);
                }
            }))
            .child(element::EditorElement::new(cx.entity()))
            .children(popups)
            .children(self.render_snapshot_bar(cx))
    }
}
