//! The breadcrumbs above each editor (the file's path, then the symbols
//! around the caret; a symbol opens Go to Symbol on its level, the file
//! name opens it on the whole file, a folder is revealed in the tree) and
//! the Outline section under the tree view (the active file's symbols,
//! following the caret; a click goes there).

use std::path::{Path, PathBuf};

use ferrum_ui::components::IconName;
use ferrum_ui::prelude::*;
use ferrumeditor_core::icons::EntryKind;
use gpui::{ScrollStrategy, relative};

use super::Workspace;
use super::symbols::badge;
use crate::editor::EditorView;
use crate::settings::Settings;

/// Height of the breadcrumb bar.
const BREADCRUMBS_HEIGHT: f32 = 24.;
/// Height of one outline row.
const OUTLINE_ROW: f32 = 22.;

fn separator() -> impl IntoElement {
    Label::new("›").size(LabelSize::Small).color(Color::Muted)
}

impl Workspace {
    /// The bar above `editor` in the pane with id `pane_id`, when
    /// `breadcrumbs` is on.
    pub(super) fn render_breadcrumbs(
        &self,
        pane_id: usize,
        editor: &Entity<EditorView>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !cx.global::<Settings>().config.breadcrumbs {
            return None;
        }
        let colors = cx.theme().colors().clone();
        let (path, symbols, chain) = {
            let e = editor.read(cx);
            (e.path.clone(), e.symbols(), e.symbol_chain())
        };
        let mut bar = h_flex()
            .id(("breadcrumbs", pane_id))
            .flex_none()
            .h(px(BREADCRUMBS_HEIGHT))
            .w_full()
            .px_2()
            .gap_1()
            .overflow_x_scroll()
            .border_b_1()
            .border_color(colors.border_variant);
        // Folders (relative to the project), then the file.
        let (folders, file) = match &path {
            Some(path) => {
                let shown = self
                    .root
                    .as_deref()
                    .and_then(|root| path.strip_prefix(root).ok())
                    .unwrap_or(path.as_path());
                let mut folders: Vec<(String, PathBuf)> = Vec::new();
                let mut full = path.parent().map(Path::to_path_buf);
                for part in shown.parent().into_iter().flat_map(Path::iter).rev() {
                    folders.push((
                        part.to_string_lossy().to_string(),
                        full.clone().unwrap_or_default(),
                    ));
                    full = full.and_then(|f| f.parent().map(Path::to_path_buf));
                }
                folders.reverse();
                let name = path
                    .file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().to_string());
                (folders, name)
            }
            None => (Vec::new(), "untitled".to_string()),
        };
        for (i, (name, folder)) in folders.into_iter().enumerate() {
            bar = bar
                .child(
                    div()
                        .id(("crumb-folder", i))
                        .flex_none()
                        .cursor_pointer()
                        .child(Label::new(name).size(LabelSize::Small).color(Color::Muted))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.reveal_folder(&folder, cx);
                        })),
                )
                .child(separator());
        }
        let file_editor = editor.clone();
        let icon = path
            .as_deref()
            .and_then(|p| crate::file_icons::icon_element(p, EntryKind::File, cx));
        bar = bar.child(
            h_flex()
                .id("crumb-file")
                .debug_selector(|| "crumb-file".into())
                .flex_none()
                .gap_1()
                .cursor_pointer()
                .children(icon)
                .child(Label::new(file).size(LabelSize::Small))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_document_symbols(Some(file_editor.clone()), None, window, cx);
                })),
        );
        for index in chain {
            let Some(symbol) = symbols.get(index) else {
                continue;
            };
            let (letter, color) = badge(symbol.kind, cx);
            let symbol_editor = editor.clone();
            bar = bar.child(separator()).child(
                h_flex()
                    .id(("crumb-symbol", index))
                    .debug_selector(move || format!("crumb-symbol-{index}"))
                    .flex_none()
                    .gap_1()
                    .cursor_pointer()
                    .child(div().text_xs().text_color(color).child(letter))
                    .child(Label::new(symbol.name.clone()).size(LabelSize::Small))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_document_symbols(
                            Some(symbol_editor.clone()),
                            Some(index),
                            window,
                            cx,
                        );
                    })),
            );
        }
        Some(bar.into_any_element())
    }

    fn reveal_folder(&mut self, folder: &Path, cx: &mut Context<Self>) {
        let Some(tree) = self.tree.clone() else {
            return;
        };
        self.tree_visible = true;
        if !tree.update(cx, |tree, cx| tree.reveal(folder, cx)) {
            self.info("That folder is outside the open folder", cx);
        }
        cx.notify();
    }

    /// Keeps the outline's current row (the innermost symbol at the caret)
    /// in view when it changes.
    pub(super) fn follow_outline(&mut self, cx: &App) {
        if !self.symbol_ui.outline_shown {
            return;
        }
        let Some(editor) = self.active_editor() else {
            self.symbol_ui.outline_current = None;
            return;
        };
        let Some(current) = editor.read(cx).symbol_chain().last().copied() else {
            return;
        };
        let key = (editor.entity_id(), current);
        if self.symbol_ui.outline_current != Some(key) {
            self.symbol_ui.outline_current = Some(key);
            self.symbol_ui
                .outline_scroll
                .scroll_to_item(current, ScrollStrategy::Nearest);
        }
    }

    /// The Outline section under the tree view.
    pub(super) fn render_outline(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.symbol_ui.outline_shown {
            return None;
        }
        let colors = cx.theme().colors().clone();
        let editor = self.active_editor();
        let (title, count, from_server) = editor.as_ref().map_or((None, 0, false), |e| {
            let e = e.read(cx);
            (Some(e.title()), e.symbols().len(), e.symbols_from_server())
        });
        let header = h_flex()
            .flex_none()
            .h(px(30.))
            .pl_3()
            .pr_1p5()
            .gap_2()
            .border_t_1()
            .border_color(colors.border_variant)
            .child(
                Label::new("Outline")
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
            .children(title.map(|t| {
                Label::new(t)
                    .size(LabelSize::XSmall)
                    .color(Color::Muted)
                    .truncate()
            }))
            .child(div().flex_1())
            .child(
                ferrum_ui::title_button("outline-close", IconName::Close, "Hide Outline").on_click(
                    cx.listener(|this, _, window, cx| {
                        this.run_command("outline:toggle", window, cx)
                    }),
                ),
            );
        let body = if count == 0 {
            let text = if editor.is_some() {
                "No symbols in this file"
            } else {
                "Open a file to see its symbols"
            };
            div()
                .px_3()
                .py_2()
                .child(Label::new(text).size(LabelSize::Small).color(Color::Muted))
                .into_any_element()
        } else {
            uniform_list(
                "outline-list",
                count,
                cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                    this.render_outline_rows(range, cx)
                }),
            )
            .track_scroll(&self.symbol_ui.outline_scroll)
            .flex_1()
            .into_any_element()
        };
        Some(
            v_flex()
                .id("outline")
                .flex_none()
                .h(relative(0.4))
                .min_h(px(120.))
                .child(header)
                .child(body)
                .when(!from_server && count > 0, |this| {
                    this.tooltip(Tooltip::text("Symbols from the syntax tree"))
                })
                .into_any_element(),
        )
    }

    fn render_outline_rows(
        &mut self,
        range: std::ops::Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(editor) = self.active_editor() else {
            return Vec::new();
        };
        let (symbols, current) = {
            let e = editor.read(cx);
            (e.symbols(), e.symbol_chain().last().copied())
        };
        let colors = cx.theme().colors().clone();
        range
            .filter_map(|ix| symbols.get(ix).map(|s| (ix, s)))
            .map(|(ix, symbol)| {
                let (letter, color) = badge(symbol.kind, cx);
                let offset = symbol.selection.start;
                let target = editor.clone();
                h_flex()
                    .id(("outline-row", ix))
                    .debug_selector(move || format!("outline-row-{ix}"))
                    .h(px(OUTLINE_ROW))
                    .w_full()
                    .pl(px(12. + 12. * symbol.depth.min(16) as f32))
                    .pr_2()
                    .gap_1p5()
                    .cursor_pointer()
                    .when(current == Some(ix), |row| row.bg(colors.element_selected))
                    .hover(|row| row.bg(colors.element_hover))
                    .child(
                        div()
                            .flex_none()
                            .w(px(12.))
                            .text_xs()
                            .text_color(color)
                            .child(letter),
                    )
                    .child(
                        Label::new(symbol.name.clone())
                            .size(LabelSize::Small)
                            .truncate(),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.push_history(cx);
                        target.update(cx, |e, cx| {
                            e.go_to_offset(offset, cx);
                            e.focus(window, cx);
                        });
                    }))
                    .into_any_element()
            })
            .collect()
    }
}
