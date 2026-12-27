//! The terminal view: sidebar (see `sidebar`), tab bar, the active window's
//! panes (painted cell-by-cell from server frames, see `paint`), dialogs and
//! the transient message strip. Its public, embeddable API is in `api`.

mod api;
mod ask_command;
mod blocks;
#[cfg(test)]
mod blocks_tests;
mod completion_menu;
mod context_menu;
mod drag_scroll;
mod find;
#[cfg(test)]
mod find_tests;
mod ime;
mod input_editor;
#[cfg(test)]
mod input_editor_tests;
mod line_edit;
#[cfg(test)]
mod line_edit_tests;
mod render;
mod search;
#[cfg(test)]
mod search_tests;
mod stale_server;
mod status_line;
mod tab_menu;
mod toast;
pub(crate) use tab_menu::MoreEntries;
mod welcome;

use crate::app::{App, UiEvent};
use crate::events::TermViewEvent;
use crate::input::{self, Action, Shortcut};
use crate::options::TermViewOptions;
use crate::paint::CellMetrics;
use crate::selection::{Cell, SeenLines, Selection, cell_at};
use ferrum_ui::TextInput;
use ferrum_ui::gpui::{
    self, Bounds, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, ScrollDelta,
    ScrollEvent, Subscription, Task, Window, px,
};
use ferrumterm_protocol::{BlockId, Event, Input, Request};
use futures::StreamExt as _;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

pub(crate) use input_editor::key_bindings as input_key_bindings;
pub(crate) use render::{TabKind, tab_label};

/// Space around the terminal text (and each pane), as in Warp.
pub(crate) const PADDING: f32 = 14.0;
/// How long a pane flashes for a bell (Settings › Terminal › Bell).
pub(crate) const BELL_FLASH: Duration = Duration::from_millis(150);
/// How often `config.toml` is checked for edits.
const CONFIG_CHECK: Duration = Duration::from_secs(1);

pub struct TermView {
    pub(crate) app: App,
    pub(crate) options: TermViewOptions,
    pub(crate) focus_handle: FocusHandle,
    /// Shared Ferrum project bar (desktop window only, see `project`).
    pub(crate) project: Option<crate::project::ProjectState>,
    pub(crate) metrics: Option<CellMetrics>,
    pub(crate) grid: Option<(u16, u16)>,
    wheel: f32,
    /// IME composition in progress (not yet sent to the program).
    pub(crate) ime_marked: Option<String>,
    /// Caret of the focused pane in window coordinates, for IME popups.
    pub(crate) cursor_bounds: Option<Bounds<Pixels>>,
    message_scheduled: Option<Instant>,
    /// Title last reported with `TermViewEvent::TitleChanged`.
    last_title: String,
    /// Sidebar "Custom command…" field while it is open.
    pub(crate) custom_agent: Option<Entity<TextInput>>,
    pub(crate) _custom_agent_events: Option<Subscription>,
    pub(crate) resizing_sidebar: bool,
    /// Open modal (SSH host form, ports).
    pub(crate) dialog: Option<crate::dialogs::Dialog>,
    pub(crate) _dialog_events: Vec<Subscription>,
    pub(crate) selection: Option<Selection>,
    /// Text under the selection when the drag ended (what ⌘C copies).
    selection_text: Option<String>,
    /// Selection in the command being typed (see `line_edit`).
    line_sel: Option<crate::line_edit::LineSelection>,
    /// The command editors at the panes' prompts (see `input_editor`).
    pub(crate) input: input_editor::InputEditors,
    selecting: bool,
    /// Lines of the selected pane seen during the drag (copied on mouse-up).
    seen: SeenLines,
    /// Last pointer position of a selection drag, in window px.
    drag_pointer: Option<(f32, f32)>,
    /// The drag-autoscroll timer is running (see `drag_scroll`).
    drag_scrolling: bool,
    _drag_scroll: Option<Task<()>>,
    /// Blink phase of the focused pane's cursor (see `settings::Blink`).
    pub(crate) cursor_on: bool,
    /// Why the shared server can't be used (an older build is running).
    pub(crate) incompatible: Option<String>,
    /// The shared server is older than this app (non-blocking notice).
    pub(crate) stale_server: Option<stale_server::StaleServer>,
    /// What the sidebar's inline field does on Enter.
    pub(crate) prompt: crate::sidebar::Prompt,
    /// Terminal to put into the folder the "New folder…" prompt creates.
    pub(crate) pending_folder_item: Option<String>,
    /// The tab (`w3`) or session (`s2`) the "Rename…" prompt renames.
    pub(crate) rename_target: Option<String>,
    /// The tab whose icon picker is open (see `tab_menu`).
    pub(crate) icon_picker: Option<String>,
    /// Panes that ran a command: no welcome card there (see `welcome`).
    pub(crate) welcomed: HashSet<BlockId>,
    /// Where the last right-click was (for the menu's "Copy link").
    pub(crate) right_click_at: Option<(f32, f32)>,
    /// The small file editor beside the terminal (see `file_editor`).
    pub(crate) file_editor: Option<crate::file_editor::FileEditor>,
    /// Font the cell metrics were measured with.
    pub(crate) font_key: Option<(f32, gpui::SharedString)>,
    /// FerrumGIT beside the terminal (desktop window only).
    pub(crate) git: Option<crate::git_pane::GitPane>,
    /// FerrumChat beside the terminal (see `agent_pane`).
    pub(crate) agent: crate::agent_pane::AgentState,
    /// The Activity page over the terminals (see `activity`).
    pub(crate) activity: crate::activity::Activity,
    /// The find bar, while open (see `find`).
    pub(crate) find: Option<find::FindBar>,
    /// Search Everywhere / Go to / Find in all terminals (desktop window).
    pub(crate) search: Option<Entity<ferrum_ui::search::SearchModal>>,
    pub(crate) _search_events: Option<Subscription>,
    pub(crate) double_shift: ferrum_ui::search::DoubleShift,
    /// Top-left of the painted panes in window px (from the last paint),
    /// for overlays positioned over a pane.
    pub(crate) canvas_origin: (f32, f32),
    /// The command under the pointer (its toolbar shows).
    pub(crate) hovered_command: Option<(BlockId, u64)>,
    /// The command ⌘↑ / ⌘↓ went to.
    pub(crate) selected_command: Option<(BlockId, u64)>,
    /// Which frame row each screen row of a pane shows (from the last
    /// paint; differs with output from the bottom, cards and the editor).
    pub(crate) row_maps: HashMap<BlockId, Vec<u16>>,
    /// The pane flashing for a bell, and since when.
    pub(crate) bell_flash: Option<(BlockId, Instant)>,
    _bell_timer: Option<Task<()>>,
    _config_watch: Task<()>,
    _blink: Task<()>,
    _message_timer: Option<Task<()>>,
    _events: Task<()>,
}

impl EventEmitter<TermViewEvent> for TermView {}

impl TermView {
    fn build(options: TermViewOptions, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (proxy, mut events) = futures::channel::mpsc::unbounded();
        let app = App::new(&options, proxy);
        app.connect(Duration::ZERO);
        let events = cx.spawn(async move |this, cx| {
            while let Some(event) = events.next().await {
                if this
                    .update(cx, |view, cx| view.handle_event(event, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        let blink = cx.spawn(async move |this, cx| {
            loop {
                let interval = crate::settings::get().cursor_blink.interval_ms();
                cx.background_executor()
                    .timer(Duration::from_millis(interval.unwrap_or(500)))
                    .await;
                let alive = this.update(cx, |view, cx| {
                    let next = interval.is_none() || !view.cursor_on;
                    if next != view.cursor_on {
                        view.cursor_on = next;
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        // Edits to config.toml (by hand or by another app) apply live.
        let config_watch = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(CONFIG_CHECK).await;
                if crate::settings::reload_if_changed() {
                    cx.update(|cx| cx.refresh_windows());
                }
                if this.upgrade().is_none() {
                    break;
                }
            }
        });
        let focus_handle = cx.focus_handle();
        let agent = crate::agent_pane::AgentState::new(options.agent, cx);
        let project = options
            .standalone
            .then(|| crate::project::ProjectState::new(window, cx));
        if options.standalone {
            window.focus(&focus_handle, cx);
        }
        Self {
            app,
            options,
            focus_handle,
            project,
            metrics: None,
            grid: None,
            wheel: 0.0,
            ime_marked: None,
            cursor_bounds: None,
            message_scheduled: None,
            last_title: String::new(),
            custom_agent: None,
            _custom_agent_events: None,
            resizing_sidebar: false,
            dialog: None,
            _dialog_events: Vec::new(),
            search: None,
            _search_events: None,
            double_shift: Default::default(),
            selection: None,
            selection_text: None,
            line_sel: None,
            input: Default::default(),
            selecting: false,
            seen: SeenLines::default(),
            drag_pointer: None,
            drag_scrolling: false,
            _drag_scroll: None,
            cursor_on: true,
            incompatible: None,
            stale_server: None,
            prompt: crate::sidebar::Prompt::default(),
            pending_folder_item: None,
            rename_target: None,
            icon_picker: None,
            welcomed: HashSet::new(),
            right_click_at: None,
            file_editor: None,
            font_key: None,
            git: None,
            agent,
            activity: Default::default(),
            find: None,
            canvas_origin: (0., 0.),
            hovered_command: None,
            selected_command: None,
            row_maps: HashMap::new(),
            bell_flash: None,
            _bell_timer: None,
            _config_watch: config_watch,
            _blink: blink,
            _message_timer: None,
            _events: events,
        }
    }

    pub(crate) fn handle_event(&mut self, event: UiEvent, cx: &mut Context<Self>) {
        match event {
            UiEvent::Connected(client, backend, started) => {
                if let Some(started) = started
                    && self.app.folders_enabled()
                    && self.app.folders.use_server(started)
                {
                    self.app.folders.save();
                }
                self.stale_server = (backend == crate::Backend::Server)
                    .then(|| stale_server::StaleServer::check(&client))
                    .flatten();
                self.app.client = Some(client);
                self.app.backend = Some(backend);
                self.app.subscribed.clear();
                self.app.refresh();
                self.app.refresh_forwards();
                if backend == crate::Backend::Local && self.app.attach_requested() {
                    self.app.notify(
                        "FerrumTerm server unavailable: terminals run inside this app and end with it",
                    );
                }
                cx.emit(TermViewEvent::Connected(backend));
                // Lets screenshots open the Activity page (`1`, `week`, `month`).
                if let Some(period) = std::env::var("FERRUM_ACTIVITY").ok()
                    && !self.activity.shown
                {
                    self.toggle_activity(cx);
                    match period.as_str() {
                        "week" => {
                            self.set_activity_period(crate::activity::report::Period::Week, cx)
                        }
                        "month" => {
                            self.set_activity_period(crate::activity::report::Period::Month, cx)
                        }
                        _ => {}
                    }
                }
            }
            UiEvent::CommandStarted(command, block) => {
                self.app.commands.insert(block, command);
                cx.emit(TermViewEvent::CommandStarted { command, block });
                if let Some(i) = self.app.early_exits.iter().position(|(b, _)| *b == block) {
                    let (_, exit_code) = self.app.early_exits.remove(i);
                    self.app.commands.remove(&block);
                    cx.emit(TermViewEvent::CommandFinished {
                        block,
                        command: Some(command),
                        exit_code,
                    });
                }
            }
            UiEvent::Server(event) => {
                self.report(&event, cx);
                let frame = match &event {
                    Event::Frame { block, .. } => Some(*block),
                    _ => None,
                };
                self.app.on_event(event);
                if let Some(block) = frame {
                    self.input_frame(block);
                    self.on_drag_frame(block);
                    self.focused_frame(block, cx);
                    self.find_on_frame(block, cx);
                    cx.notify();
                    return;
                }
            }
            UiEvent::Sessions(sessions) => self.app.set_sessions(sessions),
            UiEvent::Message(message) => self.app.notify(message),
            UiEvent::Incompatible(why) => {
                self.app.client = None;
                self.incompatible = Some(why);
            }
            UiEvent::Disconnected(why) => {
                self.incompatible = None;
                self.stale_server = None;
                self.app.client = None;
                self.app.notify(format!("{why} — retrying…"));
                self.app.connect(Duration::from_secs(2));
            }
            UiEvent::Clipboard(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.app.notify_brief("Copied the screen");
            }
            UiEvent::Forwards(forwards) => self.app.ssh.forwards = forwards,
            UiEvent::IntoFolder(item, folder) => self.move_to_folder(&item, Some(folder)),
            UiEvent::Ports(result) => self.on_ports_result(result),
            UiEvent::Killed(outcome) => self.on_killed(outcome, cx),
            UiEvent::Found(generation, block, found) => {
                self.on_found(generation, block, found, cx);
                return;
            }
            UiEvent::Commands(block, commands, to) => {
                self.on_commands(block, &commands, to, cx);
                return;
            }
            UiEvent::Copied(text, message) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.app.notify_brief(message);
            }
            UiEvent::Reopened(session) => {
                if self.app.current != Some(session) {
                    self.app.current = Some(session);
                    self.app.subscribed.clear();
                }
                self.app.refresh();
            }
        }
        self.after_change(cx);
    }

    /// Tells the host about statuses, exits and bells in this view's panes
    /// (before `on_event`, while the block is still in the session list).
    fn report(&mut self, event: &Event, cx: &mut Context<Self>) {
        if self.app.notifies
            && let Event::Status { block, status } = event
        {
            self.alert(*block, status.as_ref(), cx);
        }
        match event {
            Event::Status { block, status } if self.app.shows_block(*block) => {
                cx.emit(TermViewEvent::AgentStatus {
                    block: *block,
                    title: self.block_title(*block),
                    status: status.clone(),
                });
            }
            Event::Exited { block, code } => {
                if let Some(command) = self.app.commands.remove(block) {
                    cx.emit(TermViewEvent::CommandFinished {
                        block: *block,
                        command: Some(command),
                        exit_code: *code,
                    });
                } else if self.app.shows_block(*block) && self.app.knows_block(*block) {
                    cx.emit(TermViewEvent::CommandFinished {
                        block: *block,
                        command: None,
                        exit_code: *code,
                    });
                } else {
                    self.app.remember_exit(*block, *code);
                }
            }
            Event::Bell { block } if self.app.shows_block(*block) => {
                self.ring(*block, cx);
                cx.emit(TermViewEvent::Bell { block: *block });
            }
            _ => {}
        }
    }

    /// A bell in `block`: the pane flashes (when on screen) or the system
    /// alert sounds, per Settings › Terminal › Bell.
    fn ring(&mut self, block: BlockId, cx: &mut Context<Self>) {
        let on_screen = self
            .app
            .window()
            .is_some_and(|w| w.blocks.iter().any(|b| b.id == block));
        match crate::settings::get().bell {
            crate::settings::Bell::Visual if on_screen => {
                self.bell_flash = Some((block, Instant::now()));
                self._bell_timer = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(BELL_FLASH).await;
                    let _ = this.update(cx, |view, cx| {
                        view.bell_flash = None;
                        cx.notify();
                    });
                }));
                cx.notify();
            }
            crate::settings::Bell::System => system_beep(),
            _ => {}
        }
    }

    /// Notifies about an agent that needs you, failed, or finished outside
    /// the focused pane; clicking the card shows its terminal.
    fn alert(
        &mut self,
        block: BlockId,
        status: Option<&ferrumterm_protocol::ProgramStatus>,
        cx: &mut Context<Self>,
    ) {
        // Seen: the pane being typed in (an agent finishing in another pane
        // or tab gets the card).
        let visible = self.app.window_active && self.app.focused() == Some(block);
        let Some(alert) = self
            .app
            .alerts
            .on_status(block, status, visible, Instant::now())
        else {
            return;
        };
        let session = self
            .app
            .sessions
            .iter()
            .find(|s| {
                s.windows
                    .iter()
                    .any(|w| w.blocks.iter().any(|b| b.id == block))
            })
            .map(|s| s.id);
        let name = self
            .app
            .sessions
            .iter()
            .flat_map(|s| &s.windows)
            .find_map(|w| {
                w.blocks
                    .iter()
                    .find(|b| b.id == block)
                    .map(|b| crate::sidebar::model::agent_title(w, b))
            })
            .unwrap_or_else(|| block.to_string());
        let (title, body) = alert.text(&name);
        // The card in the window; the system notification, sound and badge
        // as set in Settings › Notifications.
        ferrum_ui::notify::notify_outside_app(alert.event(), title.clone(), body.clone(), cx);
        self.app
            .notify_about(session, block, format!("{title}\n{body}"));
        cx.notify();
    }

    fn block_title(&self, block: BlockId) -> String {
        self.app
            .sessions
            .iter()
            .flat_map(|s| &s.windows)
            .flat_map(|w| &w.blocks)
            .find(|b| b.id == block)
            .map(crate::sidebar::model::block_title)
            .unwrap_or_else(|| block.to_string())
    }

    /// Resizes/subscribes the visible window and re-renders.
    pub(crate) fn after_change(&mut self, cx: &mut Context<Self>) {
        self.app.sync(self.grid);
        self.sync_project(cx);
        let title = self.title();
        if title != self.last_title {
            self.last_title.clone_from(&title);
            cx.emit(TermViewEvent::TitleChanged(title));
        }
        if let Some(message) = &self.app.message
            && self.message_scheduled != Some(message.shown)
        {
            self.message_scheduled = Some(message.shown);
            let ttl = message.ttl;
            self._message_timer = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(ttl).await;
                if let Err(error) = this.update(cx, |_, cx| cx.notify()) {
                    tracing::debug!(%error, "view closed before the message expired");
                }
            }));
        }
        cx.notify();
    }

    pub(crate) fn act(&mut self, action: Action, cx: &mut Context<Self>) {
        match action {
            Action::Shortcut(Shortcut::Paste) => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.delete_line_selection();
                    self.app.paste(text);
                }
            }
            Action::Shortcut(Shortcut::Copy) => {
                if let Some(text) = &self.selection_text {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                }
            }
            action => {
                if matches!(action, Action::Send(Input::Text(_))) {
                    // Typing replaces the selected part of the command.
                    self.delete_line_selection();
                }
                if matches!(action, Action::Send(_)) {
                    self.clear_selection();
                    self.selected_command = None;
                }
                self.app.act(action);
            }
        }
        self.after_change(cx);
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Keys typed into the sidebar's text field are not for the terminal.
        if !self.focus_handle.is_focused(window) {
            // The search modal handles its own keys (Esc closes it).
            if self.search.is_some() {
                return;
            }
            let in_find = self
                .find
                .as_ref()
                .is_some_and(|bar| bar.focused(window, cx));
            if in_find {
                match event.keystroke.key.as_str() {
                    "escape" => self.close_find(window, cx),
                    "enter" if event.keystroke.modifiers.shift => {
                        self.find_step(crate::find::Step::Newer, cx);
                    }
                    _ => return,
                }
                cx.stop_propagation();
                return;
            }
            if event.keystroke.key == "escape" {
                if self.dialog.is_some() {
                    self.close_dialog(window, cx);
                } else {
                    self.end_custom_agent(window, cx);
                }
            }
            return;
        }
        // ⌘ shortcuts normally arrive as actions (see `actions`); this also
        // covers hosts that did not call `ferrumterm_ui::init`.
        self.cursor_on = true;
        if let Some(used) = self.redirect_to_input(&event.keystroke, window, cx) {
            if used {
                cx.stop_propagation();
            }
            return;
        }
        if self.ime_marked.is_none() && self.edit_line(&event.keystroke) {
            cx.stop_propagation();
            self.after_change(cx);
            return;
        }
        let option_alt =
            event.keystroke.modifiers.alt && input::option_is_alt(cx.keyboard_layout().id());
        if let Some(action) = input::translate(&event.keystroke, option_alt) {
            cx.stop_propagation();
            self.ime_marked = None;
            self.act(action, cx);
        }
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        self.close_overlay_sidebar();
        let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
        // ⌘-click opens a link.
        if event.modifiers.platform
            && let Some(url) = self.link_under(x, y)
        {
            crate::links::open(&url);
            return;
        }
        self.app.click(x, y);
        self.selection = self
            .cell_under(x, y, None)
            .map(|(block, cell)| Selection::new(block, cell));
        self.selection_text = None;
        self.line_sel = None;
        self.selecting = self.selection.is_some();
        self.seen.clear();
        self.drag_pointer = Some((x, y));
        if let Some(block) = self.selection.as_ref().map(|s| s.block) {
            self.on_drag_frame(block);
        }
        self.after_change(cx);
    }

    /// Extends the selection while the left button is held.
    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
        if event.pressed_button.is_none() && self.hover_command(x, y) {
            cx.notify();
        }
        if !self.selecting || event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        self.drag_pointer = Some((x, y));
        if self.drag_to(x, y) {
            cx.notify();
        }
        self.maybe_start_drag_scroll(cx);
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.selecting) {
            return;
        }
        let at = (f32::from(event.position.x), f32::from(event.position.y));
        self.drag_pointer = None;
        if let Some(frame) = self
            .selection
            .as_ref()
            .and_then(|s| self.app.frames.get(&s.block))
        {
            self.seen.record(frame);
        }
        match &self.selection {
            Some(s) if !s.is_empty() => {
                let seen = &self.seen;
                self.selection_text = self
                    .app
                    .frames
                    .get(&s.block)
                    .map(|f| s.text_from(f.cols, |line| seen.get(line)));
                if crate::settings::get().copy_on_select
                    && let Some(text) = &self.selection_text
                {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                }
            }
            Some(s) => {
                let (block, cell) = (s.block, s.anchor);
                self.clear_selection();
                // A click on a command's card selects it, as in Warp.
                if crate::settings::get().block_cards {
                    self.selected_command = self
                        .command_under(at.0, at.1)
                        .filter(|(_, id)| self.finished_command(block, *id));
                }
                self.click_to_move(block, cell);
            }
            None => self.clear_selection(),
        }
        self.adopt_mouse_selection();
        cx.notify();
    }

    /// A click on the command being typed moves the shell's cursor there.
    fn click_to_move(&self, block: BlockId, at: Cell) {
        let Some(frame) = self.app.frames.get(&block) else {
            return;
        };
        let Ok(row) = u16::try_from(at.row) else {
            return;
        };
        if let Some((key, presses)) = crate::click_move::keys(frame, row, at.col) {
            self.app.send(Request::Input {
                target: Some(block.to_string()),
                input: (0..presses).map(|_| Input::Key(key.into())).collect(),
            });
        }
    }

    /// The pane and cell under a window point; with `block`, that pane
    /// only (clamped to its edges, so drags can leave it).
    fn cell_under(&self, x: f32, y: f32, block: Option<BlockId>) -> Option<(BlockId, Cell)> {
        let metrics = self.metrics?;
        let pane = self.app.panes.iter().find(|pane| match block {
            Some(b) => pane.0 == b,
            None => {
                let (_, px, py, w, h) = **pane;
                x >= px && x < px + w && y >= py && y < py + h
            }
        })?;
        let cell = cell_at(
            pane,
            x,
            y,
            f32::from(metrics.cell_width),
            f32::from(metrics.cell_height),
        );
        // The frame row shown there; below
        // the last one, the last; in the blank rows above the output (it
        // grows from the bottom), the first.
        let at = usize::try_from(cell.row).unwrap_or(0);
        let shown = self.row_maps.get(&pane.0);
        let real = |r: &&u16| **r != crate::blocks::BLANK;
        let row = self
            .frame_row(pane.0, at)
            .or_else(|| {
                let rows = shown?;
                if rows.get(at).is_some() {
                    rows.iter().find(real).copied()
                } else {
                    rows.iter().rev().find(real).copied()
                }
            })
            .map_or(cell.row, i64::from);
        let row = self.line_at(pane.0, row);
        Some((pane.0, Cell { row, ..cell }))
    }

    fn clear_selection(&mut self) {
        self.selection = None;
        self.selection_text = None;
        self.line_sel = None;
        self.selecting = false;
        self.drag_pointer = None;
        self.seen.clear();
    }

    fn scroll_wheel(&mut self, event: &ScrollEvent, _: &mut Window, _: &mut Context<Self>) {
        let cell_height = self.metrics.map_or(px(16.), |metrics| metrics.cell_height);
        self.wheel += match event.delta {
            ScrollDelta::Lines(lines) => lines.y * 3.0,
            ScrollDelta::Pixels(pixels) => pixels.y / cell_height,
        };
        let lines = self.wheel.trunc();
        self.wheel -= lines;
        self.app.scroll(lines as i32);
    }
}

#[cfg(target_os = "macos")]
fn system_beep() {
    objc2_app_kit::NSBeep();
}

#[cfg(not(target_os = "macos"))]
fn system_beep() {}

impl Focusable for TermView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}
