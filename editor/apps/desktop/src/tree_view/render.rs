//! Rendering of the tree view: header, entry list (with a header row per
//! root folder in a multi-root workspace) and context menu.

use std::path::Path;

use ferrum_ui::components::{Clickable, Icon, IconName, IconSize};
use ferrum_ui::prelude::*;
use gpui::{MouseButton, MouseDownEvent, anchored, deferred, point};

use super::{ContextMenuState, DraggedEntry, TreeEvent, TreeView};
use crate::actions::RunCommand;

const REVEAL_LABEL: &str = if cfg!(target_os = "macos") {
    "Reveal in Finder"
} else {
    "Reveal in File Manager"
};

impl TreeView {
    /// A quiet "Files" label with new file / folder and collapse buttons
    /// (the project name is in the project bar above).
    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .flex_none()
            .h(px(30.))
            .pl_3()
            .pr_1p5()
            .justify_between()
            .child(
                Label::new("Files")
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
            .child(
                h_flex()
                    .gap_0p5()
                    .child(
                        ferrum_ui::title_button("tree-new-file", IconName::Plus, "New File")
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.emit(TreeEvent::NewFile {
                                    dir: this.target_dir(),
                                });
                            })),
                    )
                    .child(
                        ferrum_ui::title_button("tree-new-folder", IconName::Folder, "New Folder")
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.emit(TreeEvent::NewFolder {
                                    dir: this.target_dir(),
                                });
                            })),
                    )
                    .child(
                        ferrum_ui::title_button(
                            "tree-collapse-all",
                            IconName::ChevronDown,
                            "Collapse All",
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.collapse_all(cx))),
                    ),
            )
    }

    fn render_rows(
        &self,
        range: std::ops::Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let accent =
            crate::theme_apply::ui(&cx.global::<crate::settings::Settings>().theme, "accent");
        range
            .filter_map(|index| self.entries.get(index).cloned().map(|e| (index, e)))
            .map(|(index, entry)| {
                let selected = self.selected.as_ref() == Some(&entry.path);
                let active = self.active_file.as_ref() == Some(&entry.path);
                let icon = crate::file_icons::icon_element(
                    &entry.path,
                    crate::file_icons::file_kind(entry.is_dir, entry.expanded),
                    cx,
                );
                let chevron: AnyElement = if entry.is_dir {
                    Icon::new(if entry.expanded {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .size(IconSize::XSmall)
                    .color(Color::Muted)
                    .into_any_element()
                } else {
                    div().w(px(12.)).into_any_element()
                };
                let header = self.is_header(&entry.path);
                let branch = header
                    .then(|| {
                        self.roots
                            .iter()
                            .find(|r| r.tree.root() == entry.path)
                            .and_then(|r| r.branch.clone())
                    })
                    .flatten();
                let click_path = entry.path.clone();
                let menu_path = entry.path.clone();
                // Dropped on a folder: into it; on a file: beside it.
                let drop_dir = if entry.is_dir {
                    entry.path.clone()
                } else {
                    entry
                        .path
                        .parent()
                        .map_or_else(|| self.root().to_path_buf(), |p| p.to_path_buf())
                };
                let dragged = DraggedEntry {
                    path: entry.path.clone(),
                    name: entry.name.clone(),
                };
                let item = ListItem::new(("tree-entry", index))
                    .toggle_state(selected)
                    .indent_level(entry.depth)
                    .indent_step_size(px(12.))
                    .child(
                        h_flex()
                            .gap_1()
                            .child(chevron)
                            .when_some(icon, |this, icon| this.child(icon))
                            .child(
                                div().when(active, |this| this.text_color(accent)).child(
                                    Label::new(entry.name.clone())
                                        .size(LabelSize::Small)
                                        .when(header, |l| l.weight(gpui::FontWeight::SEMIBOLD))
                                        .when(active, |l| l.color(Color::Accent)),
                                ),
                            )
                            .when_some(branch, |this, branch| {
                                this.child(
                                    Label::new(branch)
                                        .size(LabelSize::XSmall)
                                        .color(Color::Muted),
                                )
                            }),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.focus(window, cx);
                        this.activate(click_path.clone(), cx);
                    }))
                    .on_secondary_mouse_down(cx.listener(
                        move |this, event: &MouseDownEvent, _, cx| {
                            this.selected = Some(menu_path.clone());
                            this.menu = Some(ContextMenuState {
                                path: menu_path.clone(),
                                position: event.position,
                            });
                            cx.stop_propagation();
                            cx.notify();
                        },
                    ));
                // A root folder's header is not moved around.
                div()
                    .id(("tree-drag", index))
                    .debug_selector(move || format!("tree-entry-{index}"))
                    .when(!header, |this| {
                        this.on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                    })
                    .drag_over::<DraggedEntry>(|style, _, _, cx| {
                        style.bg(cx.theme().colors().drop_target_background)
                    })
                    .on_drop(cx.listener(move |_, dragged: &DraggedEntry, _, cx| {
                        cx.stop_propagation();
                        cx.emit(TreeEvent::Move {
                            from: dragged.path.clone(),
                            to_dir: drop_dir.clone(),
                        });
                    }))
                    .child(item)
                    .into_any_element()
            })
            .collect()
    }

    /// The context menu's entries for `path`: (id, label, event). A root
    /// folder's header offers removing it from the workspace instead of
    /// renaming, trashing or comparing it.
    pub(super) fn menu_items(&self, path: &Path) -> Vec<(&'static str, &'static str, TreeEvent)> {
        let path = path.to_path_buf();
        let dir = if self.is_dir(&path) {
            path.clone()
        } else {
            path.parent()
                .map_or_else(|| self.root().to_path_buf(), |p| p.to_path_buf())
        };
        let mut items = vec![
            (
                "tree-menu-new-file",
                "New File",
                TreeEvent::NewFile { dir: dir.clone() },
            ),
            (
                "tree-menu-new-folder",
                "New Folder",
                TreeEvent::NewFolder { dir },
            ),
        ];
        if self.is_header(&path) {
            items.push((
                "tree-menu-reveal",
                REVEAL_LABEL,
                TreeEvent::RevealInFinder(path.clone()),
            ));
            items.push((
                "tree-menu-remove-root",
                "Remove Folder from Workspace",
                TreeEvent::RemoveRoot(path),
            ));
            return items;
        }
        items.extend([
            (
                "tree-menu-rename",
                "Rename",
                TreeEvent::Rename(path.clone()),
            ),
            (
                "tree-menu-delete",
                "Move to Trash",
                TreeEvent::Delete(path.clone()),
            ),
            (
                "tree-menu-compare",
                "Compare with Active File",
                TreeEvent::CompareWithActive(path.clone()),
            ),
            (
                "tree-menu-reveal",
                REVEAL_LABEL,
                TreeEvent::RevealInFinder(path),
            ),
        ]);
        items
    }

    fn render_menu(&self, menu: &ContextMenuState, cx: &mut Context<Self>) -> impl IntoElement {
        let (border, surface) = {
            let colors = cx.theme().colors();
            (colors.border, colors.elevated_surface_background)
        };
        let items: Vec<_> = self
            .menu_items(&menu.path)
            .into_iter()
            .map(|(id, label, event)| {
                ListItem::new(id)
                    .child(Label::new(label).size(LabelSize::Small))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        cx.emit(event.clone());
                        cx.notify();
                    }))
            })
            .collect();
        deferred(
            anchored()
                .position(point(menu.position.x, menu.position.y))
                .snap_to_window()
                .child(
                    v_flex()
                        .id("tree-context-menu")
                        .occlude()
                        .min_w(px(180.))
                        .p_1()
                        .rounded_md()
                        .border_1()
                        .border_color(border)
                        .bg(surface)
                        .shadow_lg()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.menu = None;
                            cx.notify();
                        }))
                        .children(items),
                ),
        )
        .with_priority(1)
    }
}

impl Render for TreeView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.entries.len();
        let list = uniform_list(
            "tree-entries",
            count,
            cx.processor(|this, range: std::ops::Range<usize>, _window, cx| {
                this.render_rows(range, cx)
            }),
        )
        .track_scroll(&self.scroll)
        .flex_1()
        .min_h_0()
        .px_1();
        let menu = self.menu.clone();
        v_flex()
            .key_context("FerrumTreeView")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, action: &RunCommand, window, cx| {
                if !this.run_command(&action.name, window, cx) {
                    cx.propagate();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.focus(window, cx);
                }),
            )
            // An entry dropped below the list moves to the project's top.
            .on_drop(cx.listener(|this, dragged: &DraggedEntry, _, cx| {
                cx.emit(TreeEvent::Move {
                    from: dragged.path.clone(),
                    to_dir: this.root().to_path_buf(),
                });
            }))
            // On the window backdrop: the tree is the window's sidebar.
            .size_full()
            .child(self.render_header(cx))
            .when(count == 0, |this| {
                this.child(empty_state("Empty folder", ""))
            })
            .child(list)
            .when_some(menu, |this, menu| this.child(self.render_menu(&menu, cx)))
    }
}
