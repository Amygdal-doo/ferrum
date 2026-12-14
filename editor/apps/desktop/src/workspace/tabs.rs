//! Tab handling beyond open / close: dragging a tab to reorder it or onto
//! another pane (its tabs or its content) to move it there, pinned tabs
//! (kept at the front of their pane, a pin instead of the close button),
//! and the list of a pane's tabs for when they don't fit (the ⌄ after the
//! tabs, or *Pane: Show Tab List*).

use ferrum_ui::components::{IconButton, IconName, IconSize};
use ferrum_ui::prelude::*;

use super::{PaneItem, Workspace};
use crate::picker::{PickerItem, PickerKind};

/// A tab being dragged: its pane (by id) and position.
#[derive(Clone)]
pub struct DraggedTab {
    pub pane: usize,
    pub index: usize,
    pub title: SharedString,
}

impl Render for DraggedTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors();
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(colors.element_selected)
            .border_1()
            .border_color(colors.border_focused)
            .text_sm()
            .child(self.title.clone())
    }
}

impl Workspace {
    /// Moves the dragged tab to pane `to` (an id) before position `at`, or
    /// to its end. A pinned tab stays among the pinned ones, an unpinned
    /// one after them. A pane left empty closes.
    pub(super) fn move_tab(
        &mut self,
        tab: &DraggedTab,
        to: usize,
        at: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(from_index), Some(to_index)) = (self.pane_index(tab.pane), self.pane_index(to))
        else {
            return;
        };
        if tab.index >= self.panes[from_index].items.len() {
            return;
        }
        if from_index == to_index {
            let pane = &mut self.panes[from_index];
            let pinned = tab.index < pane.pinned;
            let item = pane.items.remove(tab.index);
            let last = pane.items.len();
            let at = at.unwrap_or(last).min(last);
            let at = if pinned {
                at.min(pane.pinned - 1)
            } else {
                at.max(pane.pinned)
            };
            pane.items.insert(at, item);
            pane.active = at;
            self.active_pane = from_index;
        } else {
            let source = &mut self.panes[from_index];
            let item = source.items.remove(tab.index);
            if tab.index < source.pinned {
                source.pinned -= 1;
            }
            if source.active > tab.index || source.active >= source.items.len() {
                source.active = source.active.saturating_sub(1);
            }
            let target = &mut self.panes[to_index];
            // The same editor may already be open there: just show it.
            let position = match target
                .items
                .iter()
                .position(|i| i.entity_id() == item.entity_id())
            {
                Some(existing) => existing,
                None => {
                    let at = at
                        .unwrap_or(target.items.len())
                        .clamp(target.pinned, target.items.len());
                    target.items.insert(at, item);
                    at
                }
            };
            target.active = position;
            self.active_pane = to_index;
            if self.panes[from_index].items.is_empty() && self.panes.len() > 1 {
                let target_id = to;
                self.close_pane(from_index, window, cx);
                if let Some(index) = self.pane_index(target_id) {
                    self.active_pane = index;
                }
            }
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Pins the active tab (to the end of the pinned ones) or unpins it
    /// (to the first place after them).
    pub(super) fn toggle_pin_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pane) = self.panes.get_mut(self.active_pane) else {
            return;
        };
        if pane.items.is_empty() {
            return;
        }
        let index = pane.active;
        let item = pane.items.remove(index);
        let at = if index < pane.pinned {
            pane.pinned -= 1;
            pane.pinned
        } else {
            pane.pinned += 1;
            pane.pinned - 1
        };
        pane.items.insert(at, item);
        pane.active = at;
        self.focus_active(window, cx);
        cx.notify();
    }

    /// The active pane's tabs for the Tabs picker (payload: position).
    pub(super) fn tab_items(&self, cx: &App) -> Vec<PickerItem> {
        let Some(pane) = self.panes.get(self.active_pane) else {
            return Vec::new();
        };
        pane.items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let detail = match (i < pane.pinned, i == pane.active) {
                    (true, true) => "pinned · open",
                    (true, false) => "pinned",
                    (false, true) => "open",
                    (false, false) => "",
                };
                let mut entry = PickerItem::new(tab_title(item, cx), detail, i.to_string());
                entry.icon = item.path(cx);
                entry
            })
            .collect()
    }

    /// Shows the tab picked in the Tabs picker (scrolled into view).
    pub(super) fn activate_listed_tab(
        &mut self,
        payload: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(index) = payload.parse::<usize>() else {
            return;
        };
        if let Some(pane) = self.panes.get(self.active_pane) {
            pane.tab_scroll.scroll_to_item(index);
        }
        self.activate_item(self.active_pane, index, window, cx);
    }

    /// The ⌄ after the tabs of pane `index` when they don't all fit.
    pub(super) fn tab_overflow_button(
        &self,
        index: usize,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let pane = self.panes.get(index)?;
        let overflows = pane.tab_scroll.max_offset().x > px(0.);
        if !overflows {
            return None;
        }
        let id = pane.id;
        Some(
            div()
                .flex_none()
                .debug_selector(move || format!("tab-overflow-{id}"))
                .child(
                    IconButton::new(("tab-overflow", id), IconName::ChevronDown)
                        .icon_size(IconSize::Small)
                        .tooltip(Tooltip::text("Show All Tabs"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.active_pane = index;
                            this.toggle_picker(PickerKind::Tabs, window, cx);
                        })),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
impl Workspace {
    /// Tab titles of each pane, in split order, and how many are pinned.
    pub fn tab_titles(&self, cx: &App) -> Vec<(Vec<String>, usize)> {
        self.layout
            .leaves()
            .into_iter()
            .filter_map(|id| self.pane_index(id))
            .map(|index| {
                let pane = &self.panes[index];
                let titles = pane
                    .items
                    .iter()
                    .map(|i| tab_title(i, cx).to_string())
                    .collect();
                (titles, pane.pinned)
            })
            .collect()
    }

    /// Ids of the panes, in split order.
    pub fn pane_ids(&self) -> Vec<usize> {
        self.layout.leaves()
    }
}

pub(super) fn tab_title(item: &PaneItem, cx: &App) -> SharedString {
    match item {
        PaneItem::Editor(editor) => editor.read(cx).title(),
        PaneItem::Preview(preview, _) => preview.read(cx).title(cx),
        PaneItem::Viewer(viewer) => viewer.read(cx).title(),
        PaneItem::Diff(diff) => diff.read(cx).title(),
        PaneItem::Notebook(notebook) => notebook.read(cx).title(),
    }
}
