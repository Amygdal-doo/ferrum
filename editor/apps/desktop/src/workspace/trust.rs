//! Workspace trust in the window: a folder that isn't trusted (see
//! `ferrumeditor_core::trust`) gets a "Trust this folder?" banner, and
//! until it is trusted the project's tasks, `.vscode/launch.json` and
//! language server auto-installs are blocked with a message saying why.

use std::path::{Path, PathBuf};

use ferrum_ui::components::{Button, ButtonCommon, ButtonStyle, Clickable};
use ferrum_ui::prelude::*;
use ferrumeditor_core::trust::{self, TrustStore};

use super::Workspace;
use crate::settings::Settings;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TrustState {
    /// The open folder is not trusted (and `workspace_trust` is on).
    pub untrusted: bool,
    /// The banner is showing ("Not Now" hides it until the next block).
    pub banner: bool,
}

impl Workspace {
    fn trust_store_path(cx: &App) -> Option<PathBuf> {
        cx.global::<Settings>()
            .files
            .as_ref()
            .map(|f| f.trusted.clone())
    }

    /// Re-reads whether the open folder is trusted (a folder opened, the
    /// list or `workspace_trust` changed).
    pub(super) fn refresh_trust(&mut self, cx: &mut Context<Self>) {
        let store = Self::trust_store_path(cx);
        let enabled = cx.global::<Settings>().config.workspace_trust;
        let untrusted = !trust::allowed(enabled, store.as_deref(), self.root.as_deref());
        self.trust = TrustState {
            untrusted,
            banner: untrusted,
        };
        cx.notify();
    }

    /// Whether `what` (e.g. "Running tasks") may run; when not, says why
    /// and shows the banner again.
    pub(super) fn require_trust(&mut self, what: &str, cx: &mut Context<Self>) -> bool {
        if !self.trust.untrusted {
            return true;
        }
        self.trust.banner = true;
        self.error(
            format!(
                "{what} is blocked: this folder is not trusted. Trust it in the banner or with \"Workspace: Trust Folder\"."
            ),
            cx,
        );
        false
    }

    /// Trusts the open folder (or its parent, which covers siblings too).
    pub(super) fn trust_folder(&mut self, parent: bool, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            self.info("Open a folder first (⌘⇧O)", cx);
            return;
        };
        let folder = if parent {
            root.parent().map_or(root.clone(), Path::to_path_buf)
        } else {
            root
        };
        let Some(store) = Self::trust_store_path(cx) else {
            self.error("No home folder: trust can't be saved", cx);
            return;
        };
        let mut list = TrustStore::load(&store);
        list.trust(&folder);
        match list.save(&store) {
            Ok(()) => self.info(format!("Trusted {}", folder.display()), cx),
            Err(error) => self.error(format!("Could not save trust: {error}"), cx),
        }
        self.refresh_trust(cx);
    }

    pub(super) fn untrust_folder(&mut self, cx: &mut Context<Self>) {
        let (Some(root), Some(store)) = (self.root.clone(), Self::trust_store_path(cx)) else {
            return;
        };
        let mut list = TrustStore::load(&store);
        list.untrust(&root);
        if let Err(error) = list.save(&store) {
            self.error(format!("Could not save trust: {error}"), cx);
        }
        match list.covering(&root) {
            Some(parent) => {
                let parent = parent.display().to_string();
                self.info(format!("Still trusted through {parent}"), cx)
            }
            None => self.info("This folder is no longer trusted", cx),
        }
        self.refresh_trust(cx);
    }

    pub(super) fn render_trust_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.trust.banner {
            return None;
        }
        let root = self.root.as_ref()?;
        let colors = cx.theme().colors();
        let parent = root
            .parent()
            .and_then(Path::file_name)
            .map(|n| n.to_string_lossy().to_string());
        Some(
            h_flex()
                .id("trust-banner")
                .flex_none()
                .px_3()
                .py_1p5()
                .gap_2()
                .rounded_md()
                .mb(ferrum_ui::PANE_GAP)
                .bg(colors.surface_background)
                .border_1()
                .border_color(colors.border)
                .child(Icon::new(IconName::Shield).color(Color::Warning))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(Label::new("Trust this folder?").size(LabelSize::Small))
                        .child(
                            Label::new(
                                "Until you do, FerrumIDE won't run its tasks or .vscode/launch.json, or install language servers for it.",
                            )
                            .size(LabelSize::XSmall)
                            .color(Color::Muted),
                        ),
                )
                .child(
                    Button::new("trust-folder", "Trust Folder")
                        .style(ButtonStyle::Filled)
                        .on_click(cx.listener(|this, _, _, cx| this.trust_folder(false, cx))),
                )
                .when_some(parent, |this, parent| {
                    this.child(
                        Button::new("trust-parent", format!("Trust “{parent}”")).on_click(
                            cx.listener(|this, _, _, cx| this.trust_folder(true, cx)),
                        ),
                    )
                })
                .child(
                    Button::new("trust-later", "Not Now").on_click(cx.listener(|this, _, _, cx| {
                        this.trust.banner = false;
                        cx.notify();
                    })),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
impl Workspace {
    pub fn trust_state(&self) -> TrustState {
        self.trust
    }
}
