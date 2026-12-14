//! Jupyter notebook pane item (`.ipynb`): a scrolling list of cells. Code
//! cells are embedded editors in the notebook's language, Markdown cells
//! render until double-clicked (or Enter), and outputs show under each
//! cell. Only cells on screen (and the focused one) keep a live editor;
//! the others are drawn from their text when they scroll back in. Saving
//! writes the file back byte for byte except for what changed
//! (`ferrumeditor_notebook`). Cells are in `cell`, outputs in `outputs`,
//! the toolbar in `toolbar`, and running cells on a Jupyter kernel in
//! `kernel`.

mod cell;
mod kernel;
mod outputs;
mod toolbar;

use std::path::{Path, PathBuf};

use ferrum_ui::prelude::*;
use ferrumeditor_core::language::Language;
use ferrumeditor_notebook::{CellType, Notebook};
use gpui::{ListAlignment, ListState, list};

pub use cell::RunState;
use cell::CellState;
use kernel::KernelSession;
#[cfg(test)]
pub use kernel::{Kernel, KernelChoice, KernelProvider, KernelStatus, Kernels};

/// Cells further than this from the top one on screen give up their
/// editor (unless focused).
const LIVE_EDITOR_RANGE: usize = 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotebookEvent {
    /// Cells, sources or outputs changed (dirty state may have changed).
    Changed,
    /// A cell's editor took focus.
    Focused,
    /// A message for the status notice.
    Notice(String),
}

pub struct NotebookView {
    pub path: PathBuf,
    /// Everything but the cells (metadata, unknown keys, the file's layout).
    notebook: Notebook,
    cells: Vec<CellState>,
    /// The selected cell.
    active: usize,
    /// The notebook's language (code cells).
    language: Language,
    /// Cells were added, removed, moved, retyped, run or cleared since the
    /// last save (source edits are tracked by the cell editors).
    dirty: bool,
    next_key: u64,
    list: ListState,
    focus_handle: FocusHandle,
    kernel: KernelSession,
}

impl EventEmitter<NotebookEvent> for NotebookView {}

impl Focusable for NotebookView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// The `notebook:*` commands (handled by the active notebook).
pub const COMMANDS: &[&str] = &[
    "notebook:add-code-cell",
    "notebook:add-markdown-cell",
    "notebook:delete-cell",
    "notebook:move-cell-up",
    "notebook:move-cell-down",
    "notebook:toggle-cell-type",
    "notebook:edit-cell",
    "notebook:select-previous-cell",
    "notebook:select-next-cell",
    "notebook:run-cell",
    "notebook:run-cell-and-stay",
    "notebook:run-all",
    "notebook:run-above",
    "notebook:interrupt",
    "notebook:restart",
    "notebook:restart-and-run-all",
    "notebook:clear-outputs",
    "notebook:select-kernel",
];

/// Keys inside a notebook. "Notebook" alone is a selected cell (the
/// notebook has focus); "Notebook > FerrumEditor" is typing in a cell,
/// where these win over the editor's own bindings for the same keys.
pub fn key_bindings() -> Vec<gpui::KeyBinding> {
    let bind = |keys: &str, command: &'static str, context: &'static str| {
        gpui::KeyBinding::new(keys, crate::actions::run(command), Some(context))
    };
    let run_and_stay = if crate::settings::MAC {
        "cmd-enter"
    } else {
        "ctrl-enter"
    };
    let mut bindings = vec![
        bind("enter", "notebook:edit-cell", "Notebook"),
        bind("up", "notebook:select-previous-cell", "Notebook"),
        bind("down", "notebook:select-next-cell", "Notebook"),
    ];
    for context in ["Notebook", "Notebook > FerrumEditor"] {
        bindings.push(bind("shift-enter", "notebook:run-cell", context));
        bindings.push(bind(run_and_stay, "notebook:run-cell-and-stay", context));
    }
    bindings
}

/// Whether `path` is opened as a notebook.
pub fn is_notebook(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("ipynb"))
}

impl NotebookView {
    /// Reads and parses `path`; a missing file is a new, empty notebook.
    pub fn read(path: &Path) -> Result<Notebook, String> {
        if !path.exists() {
            return Ok(Notebook::new());
        }
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        Notebook::parse(&text).map_err(|e| e.to_string())
    }

    pub fn from_notebook(path: PathBuf, mut notebook: Notebook, cx: &mut Context<Self>) -> Self {
        let language = match notebook.language() {
            Some(name) => Language::from_id(name).unwrap_or(Language::PlainText),
            None => Language::Python,
        };
        let cells: Vec<CellState> = std::mem::take(&mut notebook.cells)
            .into_iter()
            .enumerate()
            .map(|(i, cell)| CellState::new(i as u64, cell))
            .collect();
        let count = cells.len();
        Self {
            path,
            notebook,
            next_key: count as u64,
            cells,
            active: 0,
            language,
            dirty: false,
            list: ListState::new(count, ListAlignment::Top, px(600.)),
            focus_handle: cx.focus_handle(),
            kernel: KernelSession::default(),
        }
    }

    pub fn title(&self) -> SharedString {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "notebook.ipynb".into())
            .into()
    }

    pub fn is_dirty(&self, cx: &App) -> bool {
        self.dirty || self.cells.iter().any(|c| c.editor_dirty(cx))
    }

    pub(super) fn index_of(&self, key: u64) -> Option<usize> {
        self.cells.iter().position(|c| c.key == key)
    }

    /// The notebook as it would be saved.
    pub fn ipynb_text(&mut self, cx: &App) -> String {
        let mut notebook = self.notebook.clone();
        notebook.cells = self.cells.iter_mut().map(|c| c.saved_cell(cx)).collect();
        notebook.to_ipynb()
    }

    pub fn save(&mut self, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let text = self.ipynb_text(cx);
        ferrumeditor_core::files::write_atomic(&self.path, text.as_bytes())?;
        for cell in &self.cells {
            if let Some(editor) = &cell.editor {
                editor.update(cx, |e, _| e.state.mark_saved());
            }
        }
        self.dirty = false;
        cx.emit(NotebookEvent::Changed);
        cx.notify();
        Ok(())
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.dirty = true;
        cx.emit(NotebookEvent::Changed);
        cx.notify();
    }

    /// Focuses the selected cell's editor, or the notebook itself.
    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editor = self
            .cells
            .get(self.active)
            .filter(|c| !c.is_markdown() || c.editing)
            .and_then(|c| c.editor.clone());
        match editor {
            Some(editor) => editor.update(cx, |e, cx| e.focus(window, cx)),
            None => window.focus(&self.focus_handle, cx),
        }
    }

    /// A cell's editor took focus.
    fn set_active(&mut self, index: usize, cx: &mut Context<Self>) {
        if index != self.active {
            self.finish_editing(self.active, cx);
            self.active = index;
            cx.notify();
        }
    }

    /// Selects a cell (command mode: the notebook has focus).
    pub fn select(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.cells.is_empty() {
            return;
        }
        let index = index.min(self.cells.len() - 1);
        if index != self.active {
            self.finish_editing(self.active, cx);
        }
        self.active = index;
        self.list.scroll_to_reveal_item(index);
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// Edits a cell: a Markdown cell opens in its editor.
    pub fn edit_cell(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cell) = self.cells.get_mut(index) else {
            return;
        };
        cell.editing = true;
        self.active = index;
        self.list.scroll_to_reveal_item(index);
        if let Some(editor) = self.ensure_editor(index, window, cx) {
            editor.update(cx, |e, cx| e.focus(window, cx));
        }
        cx.notify();
    }

    /// A Markdown cell being edited goes back to rendered.
    fn finish_editing(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(cell) = self.cells.get_mut(index) else {
            return;
        };
        if !cell.is_markdown() || !cell.editing {
            return;
        }
        cell.editing = false;
        if cell.release_editor(cx) {
            self.dirty = true;
        }
        cell.reparse_markdown();
        cx.notify();
    }

    fn add_cell(&mut self, cell_type: CellType, window: &mut Window, cx: &mut Context<Self>) {
        let at = if self.cells.is_empty() {
            0
        } else {
            self.active + 1
        };
        let cell = self.notebook.new_cell(cell_type, "");
        let key = self.next_key;
        self.next_key += 1;
        self.finish_editing(self.active, cx);
        self.cells.insert(at, CellState::new(key, cell));
        self.list.splice(at..at, 1);
        self.changed(cx);
        self.edit_cell(at, window, cx);
    }

    fn delete_cell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active >= self.cells.len() {
            return;
        }
        let index = self.active;
        self.cells.remove(index);
        self.list.splice(index..index + 1, 0);
        self.active = index.min(self.cells.len().saturating_sub(1));
        self.changed(cx);
        window.focus(&self.focus_handle, cx);
    }

    fn move_cell(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let from = self.active;
        let to = from as isize + delta;
        if from >= self.cells.len() || to < 0 || to as usize >= self.cells.len() {
            return;
        }
        let to = to as usize;
        self.cells.swap(from, to);
        let range = from.min(to)..from.max(to) + 1;
        self.list.splice(range.clone(), range.len());
        self.active = to;
        self.list.scroll_to_reveal_item(to);
        self.changed(cx);
        self.focus(window, cx);
    }

    /// Code ↔ Markdown for the selected cell.
    fn toggle_cell_type(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let index = self.active;
        let Some(cell) = self.cells.get_mut(index) else {
            return;
        };
        if cell.run != RunState::Idle {
            return;
        }
        cell.release_editor(cx);
        cell.editing = false;
        cell.cell.cell_type = if cell.is_code() {
            CellType::Markdown
        } else {
            CellType::Code
        };
        if !cell.is_code() {
            cell.cell.execution_count = None;
            cell.clear_outputs();
        }
        cell.reparse_markdown();
        self.list.splice(index..index + 1, 1);
        self.changed(cx);
        window.focus(&self.focus_handle, cx);
    }

    /// Runs a `notebook:*` command on this notebook; false if `name` is
    /// not one.
    pub fn run_command(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match name {
            "notebook:add-code-cell" => self.add_cell(CellType::Code, window, cx),
            "notebook:add-markdown-cell" => self.add_cell(CellType::Markdown, window, cx),
            "notebook:delete-cell" => self.delete_cell(window, cx),
            "notebook:move-cell-up" => self.move_cell(-1, window, cx),
            "notebook:move-cell-down" => self.move_cell(1, window, cx),
            "notebook:toggle-cell-type" => self.toggle_cell_type(window, cx),
            "notebook:edit-cell" => self.edit_cell(self.active, window, cx),
            "notebook:select-previous-cell" => {
                self.select(self.active.saturating_sub(1), window, cx)
            }
            "notebook:select-next-cell" => self.select(self.active + 1, window, cx),
            "notebook:run-cell" => self.run_selected(true, window, cx),
            "notebook:run-cell-and-stay" => self.run_selected(false, window, cx),
            "notebook:run-all" => {
                self.finish_editing(self.active, cx);
                self.run_all(cx);
            }
            "notebook:run-above" => {
                let keys = self.cells[..self.active.min(self.cells.len())]
                    .iter()
                    .map(|c| c.key)
                    .collect();
                self.run_cells(keys, cx);
            }
            "notebook:interrupt" => self.interrupt_kernel(cx),
            "notebook:restart" => self.restart_kernel(false, cx),
            "notebook:restart-and-run-all" => self.restart_kernel(true, cx),
            "notebook:clear-outputs" => self.clear_all_outputs(cx),
            "notebook:select-kernel" => self.open_kernel_picker(cx),
            _ => return false,
        }
        true
    }

    /// Shift-Enter (`advance`) or ⌘Enter: runs the selected code cell, or
    /// renders a Markdown cell; Shift-Enter then moves to the next cell
    /// (adding one after the last).
    fn run_selected(&mut self, advance: bool, window: &mut Window, cx: &mut Context<Self>) {
        let index = self.active;
        let Some(cell) = self.cells.get(index) else {
            return;
        };
        let (key, markdown) = (cell.key, cell.is_markdown());
        if markdown {
            self.finish_editing(index, cx);
        } else {
            self.run_cells(vec![key], cx);
        }
        if !advance {
            if markdown {
                window.focus(&self.focus_handle, cx);
            }
            return;
        }
        let next = index + 1;
        match self.cells.get(next) {
            None => self.add_cell(CellType::Code, window, cx),
            Some(cell) if cell.is_markdown() => self.select(next, window, cx),
            Some(_) => self.edit_cell(next, window, cx),
        }
    }

    /// Drops the editors of cells far from the screen (their text is
    /// copied back first).
    fn release_offscreen_editors(&mut self, window: &Window, cx: &mut Context<Self>) {
        let top = self.list.logical_scroll_top().item_ix;
        let keep = top.saturating_sub(LIVE_EDITOR_RANGE)..top + LIVE_EDITOR_RANGE * 2;
        let mut dirty = false;
        for (i, cell) in self.cells.iter_mut().enumerate() {
            let Some(editor) = &cell.editor else { continue };
            if keep.contains(&i)
                || i == self.active
                || editor.focus_handle(cx).contains_focused(window, cx)
            {
                continue;
            }
            dirty |= cell.release_editor(cx);
        }
        self.dirty |= dirty;
    }
}

impl Render for NotebookView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.release_offscreen_editors(window, cx);
        let colors = cx.theme().colors().clone();
        let toolbar = self.render_toolbar(cx);
        let picker = self.render_kernel_picker(cx);
        let body = if self.cells.is_empty() {
            v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap_2()
                .child(Label::new("This notebook has no cells").color(Color::Muted))
                .child(
                    h_flex()
                        .gap_2()
                        .child(toolbar::command_button(
                            "notebook-empty-code",
                            "+ Code",
                            "notebook:add-code-cell",
                            cx,
                        ))
                        .child(toolbar::command_button(
                            "notebook-empty-markdown",
                            "+ Markdown",
                            "notebook:add-markdown-cell",
                            cx,
                        )),
                )
                .into_any_element()
        } else {
            div()
                .flex_1()
                .min_h_0()
                .child(
                    list(
                        self.list.clone(),
                        cx.processor(|this, index: usize, window, cx| {
                            this.render_cell(index, window, cx)
                        }),
                    )
                    .size_full()
                    .py_2(),
                )
                .into_any_element()
        };
        v_flex()
            .id("notebook")
            .key_context("Notebook")
            .debug_selector(|| "notebook".into())
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(colors.editor_background)
            .child(toolbar)
            .children(picker)
            .child(body)
    }
}

#[cfg(test)]
impl NotebookView {
    pub fn language(&self) -> Language {
        self.language
    }

    pub fn cell_count(&self) -> usize {
        self.cells.len()
    }

    pub fn active_index(&self) -> usize {
        self.active
    }

    pub fn cell_texts(&self, cx: &App) -> Vec<String> {
        self.cells.iter().map(|c| c.text(cx)).collect()
    }

    pub fn cell_types(&self) -> Vec<String> {
        self.cells
            .iter()
            .map(|c| c.cell.cell_type.as_str().to_string())
            .collect()
    }

    pub fn cell_editor(&self, index: usize) -> Option<Entity<crate::editor::EditorView>> {
        self.cells.get(index)?.editor.clone()
    }

    pub fn live_editors(&self) -> usize {
        self.cells.iter().filter(|c| c.editor.is_some()).count()
    }

    pub fn is_editing(&self, index: usize) -> bool {
        self.cells.get(index).is_some_and(|c| c.editing)
    }

    pub fn prompts(&self) -> Vec<String> {
        self.cells.iter().map(|c| c.prompt()).collect()
    }

    pub fn execution_counts(&self) -> Vec<Option<u64>> {
        self.cells.iter().map(|c| c.cell.execution_count).collect()
    }

    pub fn run_states(&self) -> Vec<RunState> {
        self.cells.iter().map(|c| c.run).collect()
    }

    pub fn kernel_status(&self) -> KernelStatus {
        self.kernel.status.clone()
    }

    pub fn kernel_picker(&self) -> Option<Vec<KernelChoice>> {
        self.kernel.picker.clone()
    }

    pub fn pick(&mut self, choice: KernelChoice, cx: &mut Context<Self>) {
        self.pick_kernel(choice, cx);
    }

    pub fn kernelspec_name(&self) -> Option<String> {
        self.notebook.kernel_name().map(str::to_string)
    }

    /// Each cell's outputs as text (streams, results, errors' `ename`).
    pub fn output_texts(&self) -> Vec<Vec<String>> {
        use ferrumeditor_notebook::OutputKind;
        self.cells
            .iter()
            .map(|c| {
                c.area
                    .outputs()
                    .iter()
                    .map(|o| match &o.kind {
                        OutputKind::Stream { text, .. } => text.text(),
                        OutputKind::Error { ename, .. } => format!("error:{ename}"),
                        OutputKind::ExecuteResult { data, .. }
                        | OutputKind::DisplayData { data, .. } => {
                            data.text("text/plain").unwrap_or_default()
                        }
                        OutputKind::Unknown(_) => String::new(),
                    })
                    .collect()
            })
            .collect()
    }

    pub fn shown_kinds(&self, index: usize) -> Vec<String> {
        self.cells
            .get(index)
            .map(|c| c.shown.iter().map(|s| format!("{s:?}")).collect())
            .unwrap_or_default()
    }
}
