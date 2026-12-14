//! What an import did: a one-line summary for the notice and a Markdown
//! report (`vscode-import-report.md`) of what was imported and skipped.

use std::fmt::Write as _;
use std::path::PathBuf;

use super::Source;
use super::keybindings::MappedKeys;
use super::settings::MappedSettings;
use super::snippets::MappedSnippets;

#[derive(Debug, Clone, Default)]
pub struct ImportReport {
    pub app: String,
    pub user_dir: PathBuf,
    pub settings: Option<MappedSettings>,
    /// The theme `config.toml` now names.
    pub theme: Option<String>,
    pub theme_note: Option<String>,
    pub keys: Option<MappedKeys>,
    pub snippets: Option<MappedSnippets>,
    /// Files that changed, and their backups.
    pub written: Vec<PathBuf>,
    pub backups: Vec<PathBuf>,
    pub problems: Vec<String>,
    pub report_file: Option<PathBuf>,
}

impl ImportReport {
    pub fn new(source: &Source) -> Self {
        Self {
            app: source.app.to_string(),
            user_dir: source.user_dir.clone(),
            ..Self::default()
        }
    }

    pub fn settings_count(&self) -> usize {
        self.settings.as_ref().map_or(0, |s| s.mapped.len())
    }

    pub fn keys_count(&self) -> usize {
        self.keys.as_ref().map_or(0, |k| k.bindings.len())
    }

    pub fn snippets_count(&self) -> usize {
        self.snippets.as_ref().map_or(0, |s| s.snippets.len())
    }

    /// Everything that was looked at but not imported.
    pub fn skipped_count(&self) -> usize {
        self.settings.as_ref().map_or(0, |s| s.unmapped.len())
            + self.keys.as_ref().map_or(0, |k| k.unmapped.len())
            + self.snippets.as_ref().map_or(0, |s| s.skipped.len())
    }

    /// For the notice: `Imported from VS Code: 12 settings, …`.
    pub fn summary(&self) -> String {
        let plural =
            |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let mut parts = vec![
            plural(self.settings_count(), "setting", "settings"),
            plural(self.keys_count(), "key binding", "key bindings"),
            plural(self.snippets_count(), "snippet", "snippets"),
        ];
        if let Some(theme) = &self.theme {
            parts.push(format!("theme “{theme}”"));
        }
        let mut out = format!("Imported from {}: {}", self.app, parts.join(", "));
        if self.written.is_empty() && self.problems.is_empty() {
            out.push_str(" (already up to date)");
        }
        let skipped = self.skipped_count();
        if skipped > 0 {
            out.push_str(&format!("; {skipped} not imported"));
        }
        if !self.problems.is_empty() {
            out.push_str(&format!(
                "; {}",
                plural(self.problems.len(), "problem", "problems")
            ));
        }
        out.push_str(" — see the report");
        out
    }

    pub fn to_markdown(&self) -> String {
        let mut md = String::new();
        let _ = writeln!(md, "# Imported from {}\n", self.app);
        let _ = writeln!(md, "From `{}`.\n", self.user_dir.display());
        if !self.problems.is_empty() {
            section(&mut md, "## Problems", &self.problems);
        }

        let _ = writeln!(md, "## Settings ({} imported)\n", self.settings_count());
        match &self.settings {
            None => md.push_str("No `settings.json`.\n\n"),
            Some(s) => {
                list(&mut md, &s.mapped);
                if !s.notes.is_empty() {
                    section(&mut md, "### Approximated", &s.notes);
                }
                if !s.unmapped.is_empty() {
                    let title = format!("### Not imported ({})", s.unmapped.len());
                    section(&mut md, &title, &s.unmapped);
                }
            }
        }

        md.push_str("## Colour theme\n\n");
        match (&self.theme, &self.theme_note) {
            (Some(theme), note) => {
                let _ = writeln!(md, "Using “{theme}”.");
                if let Some(note) = note {
                    let _ = writeln!(md, "{note}.");
                }
            }
            (None, Some(note)) => {
                let _ = writeln!(md, "Not imported: {note}.");
            }
            (None, None) => md.push_str("No `workbench.colorTheme` set.\n"),
        }
        md.push('\n');

        let _ = writeln!(md, "## Key bindings ({} imported)\n", self.keys_count());
        match &self.keys {
            None => md.push_str("No `keybindings.json`.\n\n"),
            Some(k) => {
                list(&mut md, &k.mapped);
                if k.removals > 0 || k.conditions_dropped > 0 {
                    let _ = writeln!(
                        md,
                        "{} removal{} of VS Code defaults skipped; {} `when` condition{} dropped \
                         (each FerrumIDE command already knows where it applies).\n",
                        k.removals,
                        if k.removals == 1 { "" } else { "s" },
                        k.conditions_dropped,
                        if k.conditions_dropped == 1 { "" } else { "s" },
                    );
                }
                if !k.unmapped.is_empty() {
                    let title = format!("### Not imported ({})", k.unmapped.len());
                    section(&mut md, &title, &k.unmapped);
                }
            }
        }

        let _ = writeln!(md, "## Snippets ({} imported)\n", self.snippets_count());
        match &self.snippets {
            None => md.push_str("No user snippets.\n\n"),
            Some(s) => {
                let lines: Vec<String> = s
                    .snippets
                    .iter()
                    .map(|c| format!("[{}] {} (`{}`)", c.language, c.name, c.prefix))
                    .collect();
                list(&mut md, &lines);
                if !s.notes.is_empty() {
                    section(&mut md, "### Approximated", &s.notes);
                }
                if !s.skipped.is_empty() {
                    let title = format!("### Not imported ({})", s.skipped.len());
                    section(&mut md, &title, &s.skipped);
                }
            }
        }

        md.push_str("## Files\n\n");
        if self.written.is_empty() {
            md.push_str("Nothing changed: everything was already imported.\n");
        } else {
            let written: Vec<String> = self
                .written
                .iter()
                .map(|p| format!("`{}`", p.display()))
                .collect();
            section(&mut md, "Written:", &written);
            if !self.backups.is_empty() {
                let backups: Vec<String> = self
                    .backups
                    .iter()
                    .map(|p| format!("`{}`", p.display()))
                    .collect();
                section(&mut md, "Previous versions saved as:", &backups);
            }
        }
        md
    }
}

fn list(md: &mut String, items: &[String]) {
    for item in items {
        let _ = writeln!(md, "- {item}");
    }
    md.push('\n');
}

fn section(md: &mut String, title: &str, items: &[String]) {
    let _ = writeln!(md, "{title}\n");
    list(md, items);
}
