//! One notebook cell: its nbformat cell, the editor it is edited in (only
//! while it is on screen or focused), its outputs and run state, and how it
//! is drawn: the `[n]:` prompt, the source (an editor, or rendered Markdown)
//! and the outputs under it.

use ferrum_ui::components::StyledTypography;
use ferrum_ui::prelude::*;
use ferrumeditor_core::language::Language;
use ferrumeditor_core::markdown::{self, Block};
use ferrumeditor_notebook::{Cell, CellType, OutputArea};

use super::outputs::{self, Shown};
use super::{NotebookEvent, NotebookView};
use crate::editor::{EditorEvent, EditorView};

/// Where a code cell is in the run queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunState {
    Idle,
    /// Waiting for the cells before it (`[*]`).
    Queued,
    Running,
}

pub(super) struct CellState {
    /// Stable while cells move (the list and the run queue use it).
    pub key: u64,
    /// The cell as read; its source is brought up to date from the editor
    /// before saving.
    pub cell: Cell,
    pub editor: Option<Entity<EditorView>>,
    pub area: OutputArea,
    pub run: RunState,
    /// A Markdown cell's parsed text, shown while it is not edited.
    pub markdown: Vec<Block>,
    /// A Markdown cell open in its editor.
    pub editing: bool,
    /// The outputs ready to draw (images decoded once).
    pub shown: Vec<Shown>,
    _subscription: Option<Subscription>,
}

impl CellState {
    pub fn new(key: u64, cell: Cell) -> Self {
        let area = OutputArea::new(cell.outputs.clone());
        let mut state = Self {
            key,
            cell,
            editor: None,
            area,
            run: RunState::Idle,
            markdown: Vec::new(),
            editing: false,
            shown: Vec::new(),
            _subscription: None,
        };
        state.reparse_markdown();
        state.refresh_outputs();
        state
    }

    pub fn is_code(&self) -> bool {
        self.cell.is_code()
    }

    pub fn is_markdown(&self) -> bool {
        self.cell.cell_type == CellType::Markdown
    }

    /// The source as it is now (the editor's text while there is one).
    pub fn text(&self, cx: &App) -> String {
        match &self.editor {
            Some(editor) => editor.read(cx).state.text(),
            None => self.cell.source.text(),
        }
    }

    /// Copies the editor's text into the cell (a no-op when unchanged, so
    /// the file's own line split is kept).
    pub fn sync_source(&mut self, cx: &App) {
        if let Some(editor) = &self.editor {
            let text = editor.read(cx).state.text();
            self.cell.source.set_text(&text);
        }
    }

    /// The cell as it should be saved.
    pub fn saved_cell(&mut self, cx: &App) -> Cell {
        self.sync_source(cx);
        let mut cell = self.cell.clone();
        if cell.is_code() {
            cell.outputs = self.area.outputs().to_vec();
        }
        cell
    }

    pub fn editor_dirty(&self, cx: &App) -> bool {
        self.editor
            .as_ref()
            .is_some_and(|e| e.read(cx).state.is_dirty())
    }

    pub fn reparse_markdown(&mut self) {
        if self.is_markdown() {
            self.markdown = markdown::parse(&self.cell.source.text());
        }
    }

    pub fn refresh_outputs(&mut self) {
        self.shown = outputs::prepare(self.area.outputs());
    }

    /// Replaces the outputs (a run starting, Clear Outputs).
    pub fn clear_outputs(&mut self) {
        self.area = OutputArea::default();
        self.shown.clear();
    }

    /// The language the cell is edited in.
    pub fn language(&self, notebook: Language) -> Language {
        match self.cell.cell_type {
            CellType::Code => notebook,
            CellType::Markdown => Language::Markdown,
            _ => Language::PlainText,
        }
    }

    /// Drops the editor (after copying its text back). Returns whether it
    /// had unsaved edits.
    pub fn release_editor(&mut self, cx: &App) -> bool {
        let dirty = self.editor_dirty(cx);
        self.sync_source(cx);
        self.editor = None;
        self._subscription = None;
        dirty
    }

    /// `[3]:`, `[*]:` or `[ ]:` before a code cell.
    pub fn prompt(&self) -> String {
        if !self.is_code() {
            return String::new();
        }
        match (self.run, self.cell.execution_count) {
            (RunState::Queued | RunState::Running, _) => "[*]:".into(),
            (RunState::Idle, Some(n)) => format!("[{n}]:"),
            (RunState::Idle, None) => "[ ]:".into(),
        }
    }
}

impl NotebookView {
    /// Gives cell `index` a live editor (a code cell on screen, or a
    /// Markdown cell being edited).
    pub(super) fn ensure_editor(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<EditorView>> {
        let language = self.language;
        let cell = self.cells.get_mut(index)?;
        if let Some(editor) = &cell.editor {
            return Some(editor.clone());
        }
        let text = cell.cell.source.text();
        let language = cell.language(language);
        let editor = cx.new(|cx| {
            let mut editor = EditorView::new(&text, None, window, cx);
            editor.set_embedded(cx);
            editor.set_language(language, cx);
            editor
        });
        let key = cell.key;
        let subscription = cx.subscribe_in(
            &editor,
            window,
            move |this: &mut Self, _, event: &EditorEvent, _, cx| match event {
                EditorEvent::Edited => {
                    cx.emit(NotebookEvent::Changed);
                    cx.notify();
                }
                EditorEvent::Focused => {
                    if let Some(index) = this.index_of(key) {
                        this.set_active(index, cx);
                    }
                    cx.emit(NotebookEvent::Focused);
                }
                _ => {}
            },
        );
        let cell = &mut self.cells[index];
        cell.editor = Some(editor.clone());
        cell._subscription = Some(subscription);
        Some(editor)
    }

    pub(super) fn render_cell(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(cell) = self.cells.get(index) else {
            return div().into_any_element();
        };
        let wants_editor = !cell.is_markdown() || cell.editing;
        let editor = if wants_editor {
            self.ensure_editor(index, window, cx)
        } else {
            None
        };
        let colors = cx.theme().colors().clone();
        let cell = &self.cells[index];
        let key = cell.key;
        let active = index == self.active;
        let prompt = cell.prompt();
        let running = cell.run != RunState::Idle;
        let source: AnyElement = match editor {
            Some(editor) => div()
                .w_full()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(if active {
                    colors.border_focused
                } else {
                    colors.border_variant
                })
                .bg(colors.editor_background)
                .overflow_hidden()
                .child(editor)
                .into_any_element(),
            None => {
                let blocks = crate::markdown_preview::render_blocks(&cell.markdown, cx);
                v_flex()
                    .id(("notebook-markdown", key))
                    .w_full()
                    .px_2()
                    .py_1()
                    .gap_2()
                    .text_color(colors.text)
                    .when(blocks.is_empty(), |this| {
                        this.child(
                            Label::new("Empty Markdown cell: double-click to edit")
                                .color(Color::Placeholder),
                        )
                    })
                    .children(blocks)
                    .on_click(
                        cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                            let Some(index) = this.index_of(key) else {
                                return;
                            };
                            this.select(index, window, cx);
                            if event.click_count() >= 2 {
                                this.edit_cell(index, window, cx);
                            }
                        }),
                    )
                    .into_any_element()
            }
        };
        let outputs = outputs::render(&cell.shown, key, cx);
        v_flex()
            .id(("notebook-cell", key))
            .debug_selector(move || format!("notebook-cell-{index}"))
            .w_full()
            .px_3()
            .py_1()
            .child(
                h_flex()
                    .w_full()
                    .items_start()
                    .gap_1()
                    .child(
                        div()
                            .id(("notebook-cell-gutter", key))
                            .flex_none()
                            .w(px(4.))
                            .h_full()
                            .min_h(px(24.))
                            .rounded_sm()
                            .when(active, |this| this.bg(colors.text_accent))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some(index) = this.index_of(key) {
                                    this.select(index, window, cx);
                                }
                            })),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(48.))
                            .pt_1()
                            .text_right()
                            .font_buffer(cx)
                            .text_size(px(12.))
                            .text_color(if running {
                                colors.text_accent
                            } else {
                                colors.text_muted
                            })
                            .child(prompt),
                    )
                    .child(div().flex_1().min_w_0().child(source)),
            )
            .when_some(outputs, |this, outputs| {
                this.child(
                    h_flex()
                        .w_full()
                        .child(div().flex_none().w(px(56.)))
                        .child(div().flex_1().min_w_0().child(outputs)),
                )
            })
            .into_any_element()
    }
}
