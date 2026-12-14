//! *Application: Import from VS Code…*: picks the VS Code-like editor to
//! import from (VS Code, Cursor, VSCodium, Windsurf), runs the import,
//! reloads the settings and opens the report. On first run the same
//! choice is offered once in a dismissible dialog.

use std::path::PathBuf;

use ferrum_ui::Modal;
use ferrum_ui::components::{Button, ButtonCommon, ButtonStyle, Clickable};
use ferrum_ui::prelude::*;
use ferrumeditor_core::vscode_import::{self, Source};

use super::{Dialog, Workspace};
use crate::settings::Settings;

/// Written to the user folder once the first-run offer has been shown.
pub const OFFER_MARKER: &str = "vscode-import-offered";

impl Workspace {
    /// Where to look for the VS Code folders: the tests' fake home,
    /// `$FERRUM_VSCODE_HOME`, else the home folder.
    fn vscode_home(&self) -> Option<PathBuf> {
        self.vscode_home.clone().or_else(vscode_import::home)
    }

    pub(super) fn import_from_vscode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(home) = self.vscode_home() else {
            self.error("No home folder to look for VS Code in", cx);
            return;
        };
        let mut sources = vscode_import::sources(&home);
        match sources.len() {
            0 => self.error(
                "No settings of VS Code, Cursor, VSCodium or Windsurf found",
                cx,
            ),
            1 => {
                let source = sources.remove(0);
                self.run_vscode_import(&source, window, cx);
            }
            _ => {
                self.dialog = Some(Dialog::ImportVsCode {
                    sources,
                    first_run: false,
                });
                cx.notify();
            }
        }
    }

    /// First launch: offers the import once when a VS Code-like editor's
    /// settings exist. Never again after it was shown.
    pub fn offer_vscode_import(&mut self, cx: &mut Context<Self>) {
        // The editor folder's, whichever profile is active.
        let root = cx.global::<Settings>().root_files.clone();
        let (Some(files), Some(home)) = (root, self.vscode_home()) else {
            return;
        };
        let marker = files.dir.join(OFFER_MARKER);
        if marker.exists() || self.dialog.is_some() {
            return;
        }
        let sources = vscode_import::sources(&home);
        if sources.is_empty() {
            return;
        }
        if let Err(error) = std::fs::write(&marker, "") {
            tracing::warn!("vscode import: {}: {error}", marker.display());
        }
        self.dialog = Some(Dialog::ImportVsCode {
            sources,
            first_run: true,
        });
        cx.notify();
    }

    /// Escape: closes the import dialog if it is open.
    pub(super) fn dismiss_import_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(self.dialog, Some(Dialog::ImportVsCode { .. })) {
            return false;
        }
        self.dialog = None;
        self.focus_active(window, cx);
        cx.notify();
        true
    }

    /// Imports from `source`, reloads, opens the report and says what
    /// happened.
    pub fn run_vscode_import(
        &mut self,
        source: &Source,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(files) = cx.global::<Settings>().files.clone() else {
            self.error("No home folder: settings live in memory only", cx);
            return;
        };
        if matches!(self.dialog, Some(Dialog::ImportVsCode { .. })) {
            self.dialog = None;
        }
        let report = vscode_import::import(source, &files);
        self.reload_settings(cx);
        if let Some(path) = &report.report_file {
            self.open_file(path, window, cx);
        }
        if report.problems.is_empty() {
            self.info(report.summary(), cx);
        } else {
            self.error(report.summary(), cx);
        }
    }

    pub(super) fn render_import_dialog(
        &self,
        sources: &[Source],
        first_run: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let close = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            this.dialog = None;
            this.focus_active(window, cx);
            cx.notify();
        };
        let (title, text) = if first_run {
            (
                "Coming from VS Code?",
                "Bring your settings, key bindings, snippets and colour theme along. \
                 Your FerrumIDE files are backed up first, and a report lists anything \
                 that could not be imported. Later: Application: Import from VS Code…",
            )
        } else {
            (
                "Import from…",
                "Settings, key bindings, snippets and colour theme; your FerrumIDE files are \
                 backed up first.",
            )
        };
        let mut modal = Modal::new(title)
            .width(px(520.))
            .dismiss_on_backdrop(true)
            .on_dismiss(cx.listener(move |this, _, window, cx| close(this, window, cx)))
            .child(
                div()
                    .on_action(
                        cx.listener(move |this, _: &ferrum_ui::menu::Cancel, window, cx| {
                            close(this, window, cx)
                        }),
                    )
                    .child(Label::new(text).color(Color::Muted)),
            )
            .footer(
                Button::new(
                    "import-cancel",
                    if first_run { "Not now" } else { "Cancel" },
                )
                .on_click(cx.listener(move |this, _, window, cx| close(this, window, cx))),
            );
        for (i, source) in sources.iter().enumerate() {
            let chosen = source.clone();
            let mut button =
                Button::new(("import-source", i), format!("Import from {}", source.app)).on_click(
                    cx.listener(move |this, _, window, cx| {
                        this.run_vscode_import(&chosen, window, cx)
                    }),
                );
            if i == 0 {
                button = button.style(ButtonStyle::Filled);
            }
            modal = modal.footer(button);
        }
        modal.into_any_element()
    }
}
