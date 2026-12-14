//! Files Finder (or the command line) asks FerrumVariables to open: a
//! `.fenv` bundle opens the Import bundle dialog with it, a `.env` file the
//! Import .env dialog. Both need the vault unlocked (and, for `.env`, a
//! project selected), as when started from the menu.

use std::path::PathBuf;

use ferrum_ui::prelude::*;

use super::Dialog;
use crate::app::EnvApp;

impl EnvApp {
    pub(crate) fn open_file(&mut self, file: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        match ferrum_defaults::open::doc_for("env", &file).map(|d| d.id) {
            Some("fenv") => {
                if !self.is_unlocked() {
                    return;
                }
                self.open_import_bundle(window, cx);
                match std::fs::read_to_string(&file) {
                    Ok(text) => {
                        if let Some(Dialog::ImportBundle(d)) = self.dialog_mut() {
                            d.text.update(cx, |input, cx| input.set_text(text, cx));
                        }
                        self.preview_bundle(cx);
                    }
                    Err(e) => {
                        self.set_dialog_error(format!("Could not read {}: {e}", file.display()), cx)
                    }
                }
            }
            Some("dotenv") => {
                self.open_import_dotenv(window, cx);
                self.add_dotenv_file(file, cx);
            }
            _ => {}
        }
    }
}
