//! The call / type hierarchy panel under the editors (⌥⇧H): a tree of
//! the callers (or callees, supertypes, subtypes) of the symbol at the
//! caret, loaded a level at a time from its language server as nodes
//! open. ↑↓ select, → opens a node, ← closes it, Enter goes to it (the
//! call site for callers), Escape closes the panel.

use std::collections::HashMap;
use std::path::PathBuf;

use ferrum_ui::components::{Icon, IconButton, IconName, IconSize};
use ferrum_ui::prelude::*;
use ferrumeditor_core::lsp::hierarchy::{
    Expand, HierarchyItem, HierarchyKind, HierarchyTree, parse_hierarchy_children,
    symbol_kind_label,
};
use ferrumeditor_core::lsp::{Client, Location, LspRange, PositionEncoding, uri_to_path};
use gpui::{ClickEvent, KeyDownEvent};

use super::Workspace;
use crate::editor::EditorView;

/// Height of the panel.
pub(super) const PANEL_HEIGHT: f32 = 240.0;

pub enum HierarchyEvent {
    Open {
        uri: String,
        range: LspRange,
        encoding: PositionEncoding,
    },
    Close,
}

pub struct HierarchyPanel {
    focus_handle: FocusHandle,
    tree: HierarchyTree,
    client: Client,
    encoding: PositionEncoding,
    root: Option<PathBuf>,
    /// Children requests in flight, by node.
    loading: HashMap<usize, Task<()>>,
    error: Option<String>,
}

impl EventEmitter<HierarchyEvent> for HierarchyPanel {}

impl HierarchyPanel {
    pub fn new(
        kind: HierarchyKind,
        items: Vec<HierarchyItem>,
        client: Client,
        encoding: PositionEncoding,
        root: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            focus_handle: cx.focus_handle(),
            tree: HierarchyTree::new(kind, items),
            client,
            encoding,
            root,
            loading: HashMap::new(),
            error: None,
        };
        this.load_roots(cx);
        this
    }

    /// Opens every root (there is usually one).
    fn load_roots(&mut self, cx: &mut Context<Self>) {
        for root in self.tree.roots.clone() {
            self.load(root, cx);
        }
    }

    /// Asks the server for a node's children.
    fn load(&mut self, node: usize, cx: &mut Context<Self>) {
        let Some(n) = self.tree.nodes.get(node) else {
            return;
        };
        let kind = self.tree.kind;
        let request = self
            .client
            .request(kind.children_method(), n.item.children_params());
        let task = cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |this, cx| {
                this.loading.remove(&node);
                match result {
                    Ok(value) => this
                        .tree
                        .set_children(node, parse_hierarchy_children(kind, &value)),
                    Err(error) => this.error = Some(format!("{} failed: {error}", kind.title())),
                }
                cx.notify();
            })
            .ok();
        });
        self.loading.insert(node, task);
        cx.notify();
    }

    /// Incoming ↔ outgoing (supertypes ↔ subtypes) from the same roots.
    fn flip(&mut self, cx: &mut Context<Self>) {
        self.tree = self.tree.flipped();
        self.loading.clear();
        self.error = None;
        self.load_roots(cx);
    }

    fn toggle(&mut self, node: usize, cx: &mut Context<Self>) {
        match self.tree.toggle(node) {
            Expand::Load(node) => self.load(node, cx),
            Expand::Done => cx.notify(),
        }
    }

    fn open(&mut self, node: usize, cx: &mut Context<Self>) {
        if let Some((uri, range)) = self.tree.target(node) {
            cx.emit(HierarchyEvent::Open {
                uri,
                range,
                encoding: self.encoding,
            });
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        match event.keystroke.key.as_str() {
            "up" => self.tree.select_by(-1),
            "down" => self.tree.select_by(1),
            "left" => self.tree.collapse_selected(),
            "right" => {
                if let Expand::Load(node) = self.tree.expand_selected() {
                    self.load(node, cx);
                }
            }
            "enter" => {
                if let Some(node) = self.tree.selected_node() {
                    self.open(node, cx);
                }
            }
            "escape" => cx.emit(HierarchyEvent::Close),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn relative(&self, uri: &str) -> String {
        let Some(path) = uri_to_path(uri) else {
            return uri.to_string();
        };
        self.root
            .as_deref()
            .and_then(|root| path.strip_prefix(root).ok())
            .unwrap_or(&path)
            .to_string_lossy()
            .to_string()
    }

    fn render_row(&self, row: usize, node: usize, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors();
        let n = &self.tree.nodes[node];
        let selected = row == self.tree.selected;
        let chevron = if self.loading.contains_key(&node) {
            div()
                .w(px(16.))
                .flex_none()
                .child(Label::new("…").size(LabelSize::XSmall).color(Color::Muted))
                .into_any_element()
        } else if n.may_have_children() {
            let icon = if n.expanded && n.children.is_some() {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            };
            div()
                .id(("hierarchy-toggle", node))
                .w(px(16.))
                .flex_none()
                .child(Icon::new(icon).size(IconSize::XSmall).color(Color::Muted))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.toggle(node, cx);
                }))
                .into_any_element()
        } else {
            div().w(px(16.)).flex_none().into_any_element()
        };
        let (uri, range) = self
            .tree
            .target(node)
            .unwrap_or_else(|| (n.item.uri.clone(), n.item.selection_range));
        let calls = match n.from_ranges.len() {
            0 | 1 => String::new(),
            count => format!(" · {count} calls"),
        };
        let place = format!("{}:{}{calls}", self.relative(&uri), range.start.line + 1);
        h_flex()
            .id(("hierarchy-row", row))
            .pl(px(8. + 14. * n.depth as f32))
            .pr_2()
            .gap_1p5()
            .rounded_sm()
            .when(selected, |d| d.bg(colors.element_selected))
            .when(!selected, |d| d.hover(|s| s.bg(colors.element_hover)))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.tree.selected = row;
                this.focus_handle.focus(window, cx);
                if event.click_count() >= 2 {
                    this.open(node, cx);
                }
                cx.notify();
            }))
            .child(chevron)
            .child(
                Label::new(symbol_kind_label(n.item.kind))
                    .size(LabelSize::XSmall)
                    .color(Color::Muted),
            )
            .child(Label::new(n.item.name.clone()).size(LabelSize::Small))
            .when_some(n.item.detail.clone(), |d, detail| {
                d.child(
                    div().min_w_0().overflow_hidden().text_ellipsis().child(
                        Label::new(detail.lines().next().unwrap_or_default().to_string())
                            .size(LabelSize::XSmall)
                            .color(Color::Muted),
                    ),
                )
            })
            .child(
                Label::new(place)
                    .size(LabelSize::XSmall)
                    .color(Color::Muted),
            )
            .into_any_element()
    }
}

impl Focusable for HierarchyPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for HierarchyPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors().clone();
        let kind = self.tree.kind;
        let root_name = self
            .tree
            .roots
            .first()
            .map(|&r| self.tree.nodes[r].item.name.clone())
            .unwrap_or_default();
        let rows: Vec<AnyElement> = self
            .tree
            .visible()
            .into_iter()
            .enumerate()
            .map(|(row, node)| self.render_row(row, node, cx))
            .collect();
        let empty = self.loading.is_empty() && self.tree.visible().len() <= self.tree.roots.len();
        v_flex()
            .key_context("FerrumHierarchy")
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(colors.panel_background)
            .on_key_down(cx.listener(Self::on_key_down))
            .child(
                h_flex()
                    .p_1p5()
                    .gap_2()
                    .border_b_1()
                    .border_color(colors.border)
                    .child(
                        Label::new(format!("{}: {root_name}", kind.title())).size(LabelSize::Small),
                    )
                    .when_some(self.error.clone(), |d, error| {
                        d.child(
                            Label::new(error)
                                .size(LabelSize::XSmall)
                                .color(Color::Error),
                        )
                    })
                    .when(empty && self.error.is_none(), |d| {
                        d.child(
                            Label::new(if kind.is_calls() {
                                "No calls"
                            } else {
                                "No types"
                            })
                            .size(LabelSize::XSmall)
                            .color(Color::Muted),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        IconButton::new("hierarchy-flip", IconName::ArrowRightLeft)
                            .icon_size(IconSize::Small)
                            .tooltip(Tooltip::text(format!("Show {}", kind.flipped().title())))
                            .on_click(cx.listener(|this, _, _, cx| this.flip(cx))),
                    )
                    .child(
                        IconButton::new("hierarchy-close", IconName::Close)
                            .icon_size(IconSize::Small)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(HierarchyEvent::Close))),
                    ),
            )
            .child(
                div()
                    .id("hierarchy-rows")
                    .flex_1()
                    .min_h_0()
                    .py_1()
                    .overflow_y_scroll()
                    .children(rows),
            )
    }
}

impl Workspace {
    /// Opens the panel on the hierarchy roots `editor` found, focused.
    pub(super) fn show_hierarchy(
        &mut self,
        editor: &Entity<EditorView>,
        kind: HierarchyKind,
        items: &[HierarchyItem],
        encoding: PositionEncoding,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(client) = editor.read(cx).server_client() else {
            return;
        };
        let root = self.root.clone();
        let items = items.to_vec();
        let panel = cx.new(|cx| HierarchyPanel::new(kind, items, client, encoding, root, cx));
        self.hierarchy_subscription =
            Some(cx.subscribe_in(&panel, window, Self::on_hierarchy_event));
        panel.update(cx, |p, cx| p.focus_handle.focus(window, cx));
        self.hierarchy = Some(panel);
        cx.notify();
    }

    fn on_hierarchy_event(
        &mut self,
        _: &Entity<HierarchyPanel>,
        event: &HierarchyEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            HierarchyEvent::Open {
                uri,
                range,
                encoding,
            } => {
                let location = Location {
                    uri: uri.clone(),
                    range: *range,
                };
                self.navigate(&[location], *encoding, window, cx);
            }
            HierarchyEvent::Close => {
                self.hierarchy = None;
                self.hierarchy_subscription = None;
                self.focus_active(window, cx);
                cx.notify();
            }
        }
    }

    /// The panel, when open, for the center column.
    pub(super) fn render_hierarchy(&self, cx: &App) -> Option<AnyElement> {
        let panel = self.hierarchy.clone()?;
        Some(
            ferrum_ui::pane_frame(cx)
                .flex_none()
                .h(px(PANEL_HEIGHT))
                .child(panel)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
impl Workspace {
    /// The open hierarchy panel's kind and rows ("name" indented by depth).
    pub fn hierarchy_rows(&self, cx: &App) -> Option<(HierarchyKind, Vec<String>)> {
        let panel = self.hierarchy.as_ref()?.read(cx);
        let rows = panel
            .tree
            .visible()
            .into_iter()
            .map(|n| {
                let node = &panel.tree.nodes[n];
                format!("{}{}", "  ".repeat(node.depth), node.item.name)
            })
            .collect();
        Some((panel.tree.kind, rows))
    }
}
