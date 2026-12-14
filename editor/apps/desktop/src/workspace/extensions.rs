//! The Extensions page over the window (Extensions: Open), installing a
//! folder for development, and reloading extensions.

use ferrum_ui::prelude::*;
use gpui::PathPromptOptions;

use super::Workspace;
use crate::extensions_page::{ExtensionsPage, ExtensionsPageEvent, ExtensionsTab};

impl Workspace {
    #[cfg(test)]
    pub fn extensions_page(&self) -> Option<&Entity<ExtensionsPage>> {
        self.extensions_page.as_ref()
    }

    pub(super) fn open_extensions_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(page) = &self.extensions_page {
            page.update(cx, |p, cx| p.focus(window, cx));
            return;
        }
        let page = cx.new(|cx| ExtensionsPage::new(window, cx));
        let sub = cx.subscribe_in(&page, window, |this, _, event, window, cx| match event {
            ExtensionsPageEvent::Changed => this.reload_settings(cx),
            ExtensionsPageEvent::InstallDev => this.install_dev_extension(window, cx),
            ExtensionsPageEvent::Close => this.close_extensions_page(window, cx),
        });
        self.extensions_subscription = Some(sub);
        page.update(cx, |p, cx| p.focus(window, cx));
        self.extensions_page = Some(page);
        cx.notify();
    }

    pub(super) fn close_extensions_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.extensions_page = None;
        self.extensions_subscription = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Asks for a folder with an `extension.toml` and loads it in place.
    pub(super) fn install_dev_extension(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Install Dev Extension".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                if let Some(dir) = paths.first() {
                    this.install_dev_extension_from(dir, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn install_dev_extension_from(
        &mut self,
        dir: &std::path::Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_extensions_page(window, cx);
        if let Some(page) = self.extensions_page.clone() {
            page.update(cx, |p, cx| {
                p.set_tab(ExtensionsTab::Dev, cx);
                p.install_dev(dir, cx);
            });
        }
    }

    /// Extensions: Reload — re-reads every extension (and the registry
    /// clone) and applies them.
    pub(super) fn reload_extensions(&mut self, cx: &mut Context<Self>) {
        self.reload_settings(cx);
        if let Some(page) = self.extensions_page.clone() {
            page.update(cx, |p, cx| p.reload_index(cx));
        }
    }

    /// The Extensions page as a large card over the window.
    pub(super) fn render_extensions_page(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let page = self.extensions_page.clone()?;
        let colors = cx.theme().colors().clone();
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .items_center()
                .bg(gpui::black().opacity(0.3))
                .occlude()
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.close_extensions_page(window, cx)),
                )
                .child(
                    div()
                        .w(relative(0.9))
                        .max_w(px(900.))
                        .h(relative(0.85))
                        .rounded_lg()
                        .border_1()
                        .border_color(colors.border)
                        .bg(colors.elevated_surface_background)
                        .shadow_lg()
                        .overflow_hidden()
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(page),
                )
                .into_any_element(),
        )
    }
}
