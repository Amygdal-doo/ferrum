//! A tab's right-click menu (Rename…, Icon and colour…, Reset, Close; in the
//! header and in the sidebar) and the icon picker it opens, as does a click
//! on the tab's chip: every icon of `tab_style::ICON_GROUPS` in a grid, the
//! colours under it. Styles are kept per window in `gui-state`.

use super::TermView;
use crate::sidebar::Prompt;
use crate::tab_style::{COLORS, ICON_GROUPS, TabStyle};
use ferrum_ui::components::{
    ButtonCommon, Clickable, Color, ContextMenu, IconButton, IconName, IconSize, Label,
    LabelCommon, LabelSize, Toggleable, Tooltip, h_flex, right_click_menu, v_flex,
};
use ferrum_ui::gpui::{
    self, AnyElement, Context, MouseButton, SharedString, Window, div, prelude::*, px,
};
use ferrum_ui::theme::ActiveTheme;
use ferrumterm_protocol::Request;

/// What a menu entry does to the view.
type Act = Box<dyn Fn(&mut TermView, &mut Window, &mut Context<TermView>)>;

/// Extra entries a caller adds under the tab's own (e.g. "Move to folder").
pub(crate) type MoreEntries = std::rc::Rc<dyn Fn(ContextMenu) -> ContextMenu>;

impl TermView {
    /// Tab `id`'s style: the one picked, else the automatic one.
    fn tab_style_of(&self, id: &str) -> TabStyle {
        if let Some(style) = self.app.ui.tab_styles.get(id) {
            return style.clone();
        }
        self.app
            .sessions
            .iter()
            .flat_map(|s| &s.windows)
            .find(|w| w.id.to_string() == id)
            .map(TabStyle::auto)
            .unwrap_or_default()
    }

    /// Gives tab `id` another icon or colour.
    pub(crate) fn style_tab(&mut self, id: &str, icon: Option<&str>, color: Option<&str>) {
        let mut style = self.tab_style_of(id);
        if let Some(icon) = icon {
            icon.clone_into(&mut style.icon);
        }
        if let Some(color) = color {
            color.clone_into(&mut style.color);
        }
        self.app.ui.tab_styles.insert(id.to_owned(), style);
        self.app.ui.save_recent_agents();
    }

    fn reset_tab_style(&mut self, id: &str) {
        self.app.ui.tab_styles.remove(id);
        self.app.ui.save_recent_agents();
    }

    /// Opens the icon picker for tab `id` (a window, `w3`).
    pub(crate) fn pick_tab_icon(&mut self, id: String, cx: &mut Context<Self>) {
        self.icon_picker = Some(id);
        cx.notify();
    }

    /// `trigger` with tab `id`'s right-click menu: `w3` for a tab, `s2` for
    /// a session row (no icon of its own).
    pub(crate) fn tab_menu(
        &self,
        id: String,
        trigger: AnyElement,
        more: Option<MoreEntries>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let weak = cx.weak_entity();
        let is_tab = id.starts_with('w');
        right_click_menu(SharedString::from(format!("tab-menu-{id}")))
            .trigger(move |_, _, _| trigger)
            .menu(move |window, cx| {
                let (weak, id, more) = (weak.clone(), id.clone(), more.clone());
                ContextMenu::build(window, cx, move |mut menu, _, _| {
                    let on = |f: Act| {
                        let weak = weak.clone();
                        move |window: &mut Window, cx: &mut gpui::App| {
                            if let Err(error) = weak.update(cx, |view, cx| {
                                f(view, window, cx);
                                view.after_change(cx);
                            }) {
                                tracing::debug!(%error, "terminal view closed before the menu ran");
                            }
                        }
                    };
                    let target = id.clone();
                    menu = menu.icon_entry(
                        "Rename…",
                        IconName::Pencil,
                        on(Box::new(move |view, window, cx| {
                            view.rename_target = Some(target.clone());
                            view.begin_prompt(Prompt::RenameTab, window, cx);
                        })),
                    );
                    if is_tab {
                        let target = id.clone();
                        menu = menu.icon_entry(
                            "Icon and colour…",
                            IconName::Palette,
                            on(Box::new(move |view, _, cx| {
                                view.pick_tab_icon(target.clone(), cx);
                            })),
                        );
                        let target = id.clone();
                        menu = menu.entry(
                            "Reset icon and colour",
                            None,
                            on(Box::new(move |view, _, _| view.reset_tab_style(&target))),
                        );
                    }
                    if let Some(more) = &more {
                        menu = more(menu.separator());
                    }
                    let target = id.clone();
                    menu.separator().icon_entry(
                        if is_tab { "Close tab" } else { "Close session" },
                        IconName::Close,
                        on(Box::new(move |view, _, _| {
                            view.app.send(Request::Close {
                                target: target.clone(),
                                keep: true,
                            });
                        })),
                    )
                })
            })
            .into_any_element()
    }

    /// The icon picker, while open: over the top of the terminal.
    pub(crate) fn render_icon_picker(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = self.icon_picker.clone()?;
        let colors = cx.theme().colors().clone();
        let style = self.tab_style_of(&id);
        let tint = Color::Custom(style.hsla());
        let mut body = v_flex().gap_2();
        for (group, icons) in ICON_GROUPS {
            let mut grid = h_flex().flex_wrap().gap_0p5();
            for (key, label, icon) in *icons {
                let target = id.clone();
                grid = grid.child(
                    IconButton::new(SharedString::from(format!("pick-icon-{key}")), *icon)
                        .icon_size(IconSize::Medium)
                        .icon_color(if style.icon == *key {
                            tint
                        } else {
                            Color::Default
                        })
                        .toggle_state(style.icon == *key)
                        .tooltip(Tooltip::text(*label))
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.style_tab(&target, Some(key), None);
                            cx.notify();
                        })),
                );
            }
            body = body.child(
                v_flex()
                    .gap_1()
                    .child(
                        Label::new(*group)
                            .size(LabelSize::XSmall)
                            .color(Color::Muted),
                    )
                    .child(grid),
            );
        }
        let mut swatches = h_flex().gap_1p5();
        for (key, label, rgb) in COLORS {
            let target = id.clone();
            let picked = style.color == key;
            swatches = swatches.child(
                div()
                    .id(SharedString::from(format!("pick-color-{key}")))
                    .size(px(18.))
                    .rounded_full()
                    .cursor_pointer()
                    .bg(gpui::rgb(rgb))
                    .border_2()
                    .border_color(if picked {
                        colors.text
                    } else {
                        gpui::transparent_black()
                    })
                    .tooltip(Tooltip::text(label))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.style_tab(&target, None, Some(key));
                        cx.notify();
                    })),
            );
        }
        let reset = id.clone();
        Some(
            v_flex()
                .id("icon-picker")
                .absolute()
                .top_2()
                .right_2()
                .w(px(372.))
                .max_h(gpui::relative(0.9))
                .overflow_y_scroll()
                .occlude()
                .p_3()
                .gap_3()
                .rounded_lg()
                .border_1()
                .border_color(colors.border)
                .bg(colors.elevated_surface_background)
                .shadow_lg()
                .on_mouse_down_out(cx.listener(|view, _, _, cx| {
                    view.icon_picker = None;
                    cx.notify();
                }))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    h_flex()
                        .justify_between()
                        .child(Label::new("Tab icon and colour").size(LabelSize::Small))
                        .child(
                            IconButton::new("close-icon-picker", IconName::Close)
                                .icon_size(IconSize::Small)
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.icon_picker = None;
                                    cx.notify();
                                })),
                        ),
                )
                .child(body)
                .child(
                    v_flex()
                        .gap_1()
                        .child(
                            Label::new("Colour")
                                .size(LabelSize::XSmall)
                                .color(Color::Muted),
                        )
                        .child(swatches),
                )
                .child(
                    h_flex().justify_end().child(
                        div()
                            .id("reset-tab-style")
                            .cursor_pointer()
                            .text_size(px(12.))
                            .text_color(colors.text_muted)
                            .hover(|s| s.text_color(colors.text))
                            .child("Reset")
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.reset_tab_style(&reset);
                                view.icon_picker = None;
                                cx.notify();
                            })),
                    ),
                )
                .into_any_element(),
        )
    }
}
