//! The Extensions page (Extensions: Open): Installed (enable, disable,
//! update, uninstall), Browse (the registry, searchable) and Dev (folders
//! loaded in place). Installing, and an update or dev folder that asks
//! for more than was granted, shows what the extension may do and asks
//! before anything is activated.

use ferrum_ui::components::{Button, ButtonStyle, IconButton, IconName, IconSize, TintColor};
use ferrum_ui::prelude::*;
use ferrum_ui::settings::widgets::Switch;
use ferrum_ui::{TextInput, TextInputEvent};
use ferrumeditor_core::extensions::capabilities::Capabilities;
use ferrumeditor_core::extensions::index::{self, Index};
use ferrumeditor_core::extensions::install::{self, Staged};
use ferrumeditor_core::extensions::store::{ExtensionStore, Installed, Status};
use gpui::ScrollHandle;

use crate::settings::Settings;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtensionsTab {
    Installed,
    Browse,
    Dev,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtensionsPageEvent {
    /// The extensions changed on disk: reload the settings.
    Changed,
    /// Pick a folder to install for development.
    InstallDev,
    Close,
}

enum GrantKind {
    /// A downloaded (or updated) extension, installed on Allow.
    Install(Box<Staged>),
    /// An installed or dev extension asking for more.
    Widen,
}

/// "Allow <name> to: …".
pub struct GrantDialog {
    pub id: String,
    pub title: String,
    /// What is new, one line each.
    pub lines: Vec<String>,
    /// The grant written on Allow.
    grant: Capabilities,
    kind: GrantKind,
}

pub struct ExtensionsPage {
    focus_handle: FocusHandle,
    tab: ExtensionsTab,
    search: Entity<TextInput>,
    query: String,
    index: Index,
    syncing: bool,
    /// Extensions being downloaded.
    busy: Vec<String>,
    grant: Option<GrantDialog>,
    error: Option<String>,
    notice: Option<String>,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ExtensionsPageEvent> for ExtensionsPage {}

fn store(cx: &App) -> &ExtensionStore {
    &cx.global::<Settings>().extensions
}

/// The registry clone (empty without a home folder).
fn load_index(cx: &App) -> Index {
    if cx.global::<Settings>().files.is_none() {
        return Index::default();
    }
    Index::load(&store(cx).dirs.index)
}

impl ExtensionsPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new(window, cx).placeholder("Search extensions…"));
        let subscriptions = vec![
            cx.subscribe_in(&search, window, |this, input, event, _, cx| {
                if *event == TextInputEvent::Changed {
                    this.query = input.read(cx).text().to_string();
                    cx.notify();
                }
            }),
            cx.observe_global::<Settings>(|_, cx| cx.notify()),
        ];
        let index = load_index(cx);
        Self {
            focus_handle: cx.focus_handle(),
            tab: ExtensionsTab::Installed,
            search,
            query: String::new(),
            index,
            syncing: false,
            busy: Vec::new(),
            grant: None,
            error: None,
            notice: None,
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    /// Focuses the search field on Browse, else the page (for Escape).
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        if self.tab == ExtensionsTab::Browse {
            let search = self.search.clone();
            search.update(cx, |s, cx| s.focus(window, cx));
        } else {
            window.focus(&self.focus_handle, cx);
        }
    }

    #[cfg(test)]
    pub fn tab(&self) -> ExtensionsTab {
        self.tab
    }

    pub fn set_tab(&mut self, tab: ExtensionsTab, cx: &mut Context<Self>) {
        self.tab = tab;
        if tab == ExtensionsTab::Browse && self.index.entries().is_empty() && !self.syncing {
            self.sync_index(cx);
        }
        cx.notify();
    }

    #[cfg(test)]
    pub fn grant_dialog(&self) -> Option<&GrantDialog> {
        self.grant.as_ref()
    }

    #[cfg(test)]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Re-reads the registry clone (after a sync, or `extensions:reload`).
    pub fn reload_index(&mut self, cx: &mut Context<Self>) {
        self.index = load_index(cx);
        cx.notify();
    }

    fn has_home(&mut self, cx: &mut Context<Self>) -> bool {
        let ok = cx.global::<Settings>().files.is_some();
        if !ok {
            self.error = Some("No home folder: extensions cannot be installed".into());
            cx.notify();
        }
        ok
    }

    /// Clones or updates the registry in the background.
    pub fn sync_index(&mut self, cx: &mut Context<Self>) {
        if self.syncing || !self.has_home(cx) {
            return;
        }
        self.syncing = true;
        self.error = None;
        let dir = store(cx).dirs.index.clone();
        let task = cx
            .background_executor()
            .spawn(async move { index::sync(&index::index_url(), &dir) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.syncing = false;
                if let Err(error) = result {
                    this.error = Some(format!("Could not update the registry: {error}"));
                }
                this.reload_index(cx);
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Downloads the newest compatible version of `id` from the registry,
    /// then asks for its capabilities.
    pub fn install(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(version) = self
            .index
            .get(id)
            .and_then(|e| e.latest_compatible())
            .cloned()
        else {
            self.error = Some(format!("No version of `{id}` runs on this FerrumIDE"));
            cx.notify();
            return;
        };
        if self.busy.iter().any(|b| b == id) || !self.has_home(cx) {
            return;
        }
        self.busy.push(id.to_string());
        self.error = None;
        let dirs = store(cx).dirs.clone();
        let task_id = id.to_string();
        let task = cx
            .background_executor()
            .spawn(async move { install::fetch(&dirs, &task_id, &version) });
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.busy.retain(|b| *b != id);
                match result {
                    Ok(staged) => this.offer(staged, cx),
                    Err(error) => this.error = Some(format!("{id}: {error}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// A staged install: commit it when it asks for nothing new,
    /// otherwise ask first.
    fn offer(&mut self, staged: Staged, cx: &mut Context<Self>) {
        let new = staged.needs_grant(store(cx));
        let grant = staged.requested().clone();
        if new.is_empty() {
            self.commit(staged, grant, cx);
            return;
        }
        self.grant = Some(GrantDialog {
            id: staged.manifest.id.clone(),
            title: format!("{} {}", staged.manifest.name, staged.manifest.version),
            lines: new.describe(),
            grant,
            kind: GrantKind::Install(Box::new(staged)),
        });
    }

    fn commit(&mut self, staged: Staged, grant: Capabilities, cx: &mut Context<Self>) {
        let name = format!("{} {}", staged.manifest.name, staged.manifest.version);
        let result = staged.commit(&mut cx.global_mut::<Settings>().extensions, grant);
        self.finish(result.map(|_| format!("Installed {name}")), cx);
    }

    /// Asks again for what an installed extension wants beyond its grant.
    pub fn review_permissions(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(ext) = store(cx).get(id) else {
            return;
        };
        let pending = ext.pending();
        if pending.is_empty() {
            return;
        }
        self.grant = Some(GrantDialog {
            id: id.to_string(),
            title: format!("{} {}", ext.manifest.name, ext.manifest.version),
            lines: pending.describe(),
            grant: ext.manifest.capabilities.clone(),
            kind: GrantKind::Widen,
        });
        cx.notify();
    }

    /// Allow in the grant dialog.
    pub fn allow(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.grant.take() else {
            return;
        };
        match dialog.kind {
            GrantKind::Install(staged) => self.commit(*staged, dialog.grant, cx),
            GrantKind::Widen => {
                let result = cx
                    .global_mut::<Settings>()
                    .extensions
                    .grant(&dialog.id, dialog.grant)
                    .map(|_| format!("{} is active", dialog.title))
                    .map_err(|e| e.to_string());
                self.finish(result, cx);
            }
        }
    }

    /// Cancel in the grant dialog: a staged install is deleted.
    pub fn deny(&mut self, cx: &mut Context<Self>) {
        self.grant = None;
        cx.notify();
    }

    pub fn set_enabled(&mut self, id: &str, enabled: bool, cx: &mut Context<Self>) {
        let result = cx
            .global_mut::<Settings>()
            .extensions
            .set_enabled(id, enabled)
            .map(|_| String::new())
            .map_err(|e| e.to_string());
        self.finish(result, cx);
    }

    pub fn uninstall(&mut self, id: &str, cx: &mut Context<Self>) {
        let result = cx
            .global_mut::<Settings>()
            .extensions
            .uninstall(id)
            .map(|_| format!("Uninstalled {id}"));
        self.finish(result, cx);
    }

    /// Adds a dev folder; asks for its capabilities when it has any.
    pub fn install_dev(&mut self, dir: &std::path::Path, cx: &mut Context<Self>) {
        self.tab = ExtensionsTab::Dev;
        let result = cx.global_mut::<Settings>().extensions.add_dev(dir);
        match result {
            Ok(manifest) => {
                self.finish(
                    Ok(format!("Loaded {} from {}", manifest.name, dir.display())),
                    cx,
                );
                self.review_permissions(&manifest.id, cx);
            }
            Err(error) => self.finish(Err(error), cx),
        }
    }

    fn finish(&mut self, result: Result<String, String>, cx: &mut Context<Self>) {
        match result {
            Ok(notice) => {
                self.error = None;
                self.notice = Some(notice).filter(|n| !n.is_empty());
                cx.emit(ExtensionsPageEvent::Changed);
            }
            Err(error) => self.error = Some(error),
        }
        cx.notify();
    }

    fn render_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = |id: &'static str, label: &'static str, which: ExtensionsTab| {
            Button::new(id, label)
                .toggle_state(self.tab == which)
                .on_click(cx.listener(move |this, _, _, cx| this.set_tab(which, cx)))
        };
        h_flex()
            .gap_1()
            .child(tab(
                "extensions-tab-installed",
                "Installed",
                ExtensionsTab::Installed,
            ))
            .child(tab(
                "extensions-tab-browse",
                "Browse",
                ExtensionsTab::Browse,
            ))
            .child(tab("extensions-tab-dev", "Dev", ExtensionsTab::Dev))
    }

    fn render_installed(&self, dev: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let updates = self.index.updates(store(cx));
        let rows: Vec<Installed> = store(cx)
            .installed()
            .iter()
            .filter(|i| i.dev == dev)
            .cloned()
            .collect();
        let weak = cx.weak_entity();
        rows.into_iter()
            .map(|ext| {
                let id = ext.id().to_string();
                let (badge, color) = match ext.status() {
                    Status::Active => ("", Color::Muted),
                    Status::Disabled => ("disabled", Color::Muted),
                    Status::Incompatible => ("needs a newer FerrumIDE", Color::Warning),
                    Status::NeedsPermission => ("needs permission", Color::Warning),
                };
                let mut detail = ext.manifest.description.clone();
                if dev {
                    detail = ext.dir.display().to_string();
                }
                let title = format!("{} {}", ext.manifest.name, ext.manifest.version);
                let update = updates.iter().find(|u| u.id == id).cloned();
                let toggle_id = id.clone();
                let weak = weak.clone();
                let selector = format!("extensions-row-{id}");
                let mut row = h_flex()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .w_full()
                    .px_3()
                    .py_2()
                    .gap_3()
                    .child(info(
                        title,
                        detail,
                        (!badge.is_empty()).then(|| (badge.to_string(), color)),
                    ))
                    .when(ext.status() == Status::NeedsPermission, |d| {
                        let id = id.clone();
                        let selector = format!("extensions-allow-{id}");
                        d.child(
                            div().debug_selector(move || selector.clone()).child(
                                Button::new(
                                    SharedString::from(format!("extensions-allow-{id}")),
                                    "Review…",
                                )
                                .style(ButtonStyle::Tinted(TintColor::Warning))
                                .on_click(cx.listener(
                                    move |this, _, _, cx| this.review_permissions(&id, cx),
                                )),
                            ),
                        )
                    })
                    .when_some(update, |d, update| {
                        let id = id.clone();
                        d.child(
                            Button::new(
                                SharedString::from(format!("extensions-update-{id}")),
                                format!("Update to {}", update.available.version),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| this.install(&id, cx))),
                        )
                    });
                row = row.child(
                    Switch::new(
                        SharedString::from(format!("extensions-enable-{id}")),
                        ext.state.enabled,
                    )
                    .on_change(move |on, _, cx| {
                        weak.update(cx, |page, cx| page.set_enabled(&toggle_id, on, cx))
                            .ok();
                    }),
                );
                let remove = id.clone();
                row.child(
                    IconButton::new(
                        SharedString::from(format!("extensions-uninstall-{id}")),
                        IconName::Trash,
                    )
                    .tooltip(Tooltip::text(if dev { "Remove" } else { "Uninstall" }))
                    .on_click(cx.listener(move |this, _, _, cx| this.uninstall(&remove, cx))),
                )
                .into_any_element()
            })
            .collect()
    }

    fn render_browse(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let store = store(cx);
        let entries: Vec<_> = self
            .index
            .search(&self.query)
            .into_iter()
            .cloned()
            .collect();
        let installed: Vec<(String, String)> = store
            .installed()
            .iter()
            .map(|i| (i.id().to_string(), i.manifest.version.to_string()))
            .collect();
        entries
            .into_iter()
            .map(|entry| {
                let id = entry.id.clone();
                let latest = entry.latest_compatible().cloned();
                let version = latest
                    .as_ref()
                    .map(|v| v.version.to_string())
                    .unwrap_or_default();
                let mut detail = entry.description.clone();
                if let Some(latest) = &latest {
                    let asks = latest.capabilities.describe();
                    if !asks.is_empty() {
                        detail = format!("{detail} · asks to: {}", asks.join(", "));
                    }
                }
                let here = installed
                    .iter()
                    .find(|(i, _)| *i == id)
                    .map(|(_, v)| v.clone());
                let busy = self.busy.contains(&id);
                let button_id = SharedString::from(format!("extensions-install-{id}"));
                let action: AnyElement = match (&latest, here) {
                    (None, _) => Label::new("Incompatible")
                        .size(LabelSize::Small)
                        .color(Color::Warning)
                        .into_any_element(),
                    (Some(latest), Some(here)) if here == latest.version.to_string() => {
                        Label::new("Installed")
                            .size(LabelSize::Small)
                            .color(Color::Muted)
                            .into_any_element()
                    }
                    (Some(_), here) => {
                        let label = match (busy, here) {
                            (true, _) => "Installing…",
                            (false, Some(_)) => "Update",
                            (false, None) => "Install",
                        };
                        let id = id.clone();
                        Button::new(button_id, label)
                            .style(ButtonStyle::Filled)
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, _, cx| this.install(&id, cx)))
                            .into_any_element()
                    }
                };
                let selector = format!("extensions-browse-{}", entry.id);
                h_flex()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .w_full()
                    .px_3()
                    .py_2()
                    .gap_3()
                    .child(info(format!("{} {version}", entry.name), detail, None))
                    .child(action)
                    .into_any_element()
            })
            .collect()
    }

    fn render_grant(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dialog = self.grant.as_ref()?;
        let colors = cx.theme().colors().clone();
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .items_center()
                .bg(gpui::black().opacity(0.3))
                .child(
                    v_flex()
                        .id("extensions-grant")
                        .debug_selector(|| "extensions-grant".into())
                        .w(px(420.))
                        .p_4()
                        .gap_2()
                        .rounded_lg()
                        .border_1()
                        .border_color(colors.border)
                        .bg(colors.elevated_surface_background)
                        .shadow_lg()
                        .child(
                            Label::new(format!("Allow {} to:", dialog.title))
                                .weight(gpui::FontWeight::SEMIBOLD),
                        )
                        .children(dialog.lines.iter().map(|line| {
                            h_flex()
                                .gap_2()
                                .child(
                                    Icon::new(IconName::Check)
                                        .size(IconSize::Small)
                                        .color(Color::Muted),
                                )
                                .child(Label::new(line.clone()).size(LabelSize::Small))
                        }))
                        .child(
                            h_flex()
                                .pt_2()
                                .gap_2()
                                .justify_end()
                                .child(
                                    Button::new("extensions-grant-cancel", "Cancel")
                                        .on_click(cx.listener(|this, _, _, cx| this.deny(cx))),
                                )
                                .child(
                                    Button::new("extensions-grant-allow", "Allow")
                                        .style(ButtonStyle::Filled)
                                        .on_click(cx.listener(|this, _, _, cx| this.allow(cx))),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}

/// Name, badge and one line of detail.
fn info(title: String, detail: String, badge: Option<(String, Color)>) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .child(
            h_flex()
                .gap_2()
                .child(Label::new(title).weight(gpui::FontWeight::MEDIUM))
                .when_some(badge, |d, (text, color)| {
                    d.child(Label::new(text).size(LabelSize::XSmall).color(color))
                }),
        )
        .when(!detail.is_empty(), |d| {
            d.child(
                Label::new(detail)
                    .size(LabelSize::Small)
                    .color(Color::Muted)
                    .truncate(),
            )
        })
}

impl Focusable for ExtensionsPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ExtensionsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors().clone();
        let (rows, empty) = match self.tab {
            ExtensionsTab::Installed => (
                self.render_installed(false, cx),
                "No extensions installed. Browse the registry to add some.",
            ),
            ExtensionsTab::Browse => (
                self.render_browse(cx),
                if self.syncing {
                    "Updating the registry…"
                } else {
                    "Nothing found."
                },
            ),
            ExtensionsTab::Dev => (
                self.render_installed(true, cx),
                "Install a folder with an extension.toml to load it in place.",
            ),
        };
        let tab_action: AnyElement = match self.tab {
            ExtensionsTab::Browse => Button::new(
                "extensions-refresh",
                if self.syncing {
                    "Updating…"
                } else {
                    "Refresh"
                },
            )
            .disabled(self.syncing)
            .on_click(cx.listener(|this, _, _, cx| this.sync_index(cx)))
            .into_any_element(),
            ExtensionsTab::Dev => h_flex()
                .gap_1()
                .child(
                    Button::new("extensions-install-dev", "Install Dev Extension…").on_click(
                        cx.listener(|_, _, _, cx| cx.emit(ExtensionsPageEvent::InstallDev)),
                    ),
                )
                .child(
                    Button::new("extensions-reload", "Reload").on_click(|_, window, cx| {
                        window
                            .dispatch_action(Box::new(crate::actions::run("extensions:reload")), cx)
                    }),
                )
                .into_any_element(),
            ExtensionsTab::Installed => div().into_any_element(),
        };
        v_flex()
            .id("extensions-page")
            .relative()
            .track_focus(&self.focus_handle)
            .key_context("FerrumExtensionsPage")
            .on_action(cx.listener(|this, _: &ferrum_ui::menu::Cancel, _, cx| {
                if this.grant.is_some() {
                    this.deny(cx);
                } else {
                    cx.emit(ExtensionsPageEvent::Close);
                }
            }))
            .size_full()
            .child(
                h_flex()
                    .flex_none()
                    .px_3()
                    .pt_3()
                    .pb_2()
                    .gap_2()
                    .child(
                        Icon::new(IconName::Puzzle)
                            .size(IconSize::Small)
                            .color(Color::Accent),
                    )
                    .child(
                        Label::new("Extensions")
                            .size(LabelSize::Large)
                            .weight(gpui::FontWeight::SEMIBOLD),
                    )
                    .child(div().w(px(12.)))
                    .child(self.render_tabs(cx))
                    .child(div().flex_1())
                    .child(tab_action)
                    .child(
                        IconButton::new("extensions-close", IconName::Close)
                            .tooltip(Tooltip::text("Close (Escape)"))
                            .on_click(
                                cx.listener(|_, _, _, cx| cx.emit(ExtensionsPageEvent::Close)),
                            ),
                    ),
            )
            .when(self.tab == ExtensionsTab::Browse, |d| {
                d.child(div().flex_none().px_3().pb_2().child(self.search.clone()))
            })
            .when_some(self.error.clone(), |d, error| {
                d.child(
                    div()
                        .px_3()
                        .pb_2()
                        .child(Label::new(error).size(LabelSize::Small).color(Color::Error)),
                )
            })
            .when_some(self.notice.clone(), |d, notice| {
                d.child(
                    div().px_3().pb_2().child(
                        Label::new(notice)
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    ),
                )
            })
            .child(
                div()
                    .id("extensions-rows")
                    .flex_1()
                    .min_h_0()
                    .border_t_1()
                    .border_color(colors.border)
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .when(rows.is_empty(), |d| {
                        d.child(
                            div().p_3().child(
                                Label::new(empty).size(LabelSize::Small).color(Color::Muted),
                            ),
                        )
                    })
                    .children(rows),
            )
            .children(self.render_grant(cx))
    }
}
