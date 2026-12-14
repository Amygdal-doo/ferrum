//! Per-project settings: `.ferrum/editor.toml` at a project's root, laid
//! over `config.toml`. Only keys about the project's files are allowed
//! (indentation, wrapping, formatting, rulers, whitespace, `[languages]`,
//! `[lsp]`); fonts, theme and the like stay personal. A project without
//! that file uses the matching keys of `.vscode/settings.json`.
//!
//! A project file can't choose programs to run: `[lsp.<id>]` takes
//! `enabled` and `initialization_options` only, so opening a cloned
//! repository never starts a command it names.

use std::path::{Path, PathBuf};

use ferrumeditor_host::{Fs, LocalFs};

use crate::config::Config;

/// `.ferrum/editor.toml`, relative to the project root.
pub const PROJECT_FILE: &str = ".ferrum/editor.toml";
/// `.vscode/settings.json`, relative to the project root.
pub const VSCODE_FILE: &str = ".vscode/settings.json";

/// Top-level keys a project file may set.
pub const PROJECT_KEYS: &[&str] = &[
    "tab_size",
    "soft_tabs",
    "soft_wrap",
    "format_on_save",
    "trim_trailing_whitespace",
    "ensure_final_newline",
    "rulers",
    "render_whitespace",
    "auto_close_brackets",
    "auto_indent",
    "show_indent_guides",
    "bracket_pair_colorization",
    "cursor_blink",
    "languages",
    "lsp",
];

/// Where a project's settings came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectSource {
    Ferrum(PathBuf),
    VsCode(PathBuf),
}

impl ProjectSource {
    pub fn path(&self) -> &Path {
        match self {
            ProjectSource::Ferrum(path) | ProjectSource::VsCode(path) => path,
        }
    }
}

/// A project's own settings, ready to lay over the user's.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProjectLayer {
    pub source: Option<ProjectSource>,
    pub table: toml::Table,
    pub warnings: Vec<String>,
}

impl ProjectLayer {
    /// Reads `root`'s `.ferrum/editor.toml`, else its `.vscode/settings.json`.
    pub fn load(root: &Path) -> Self {
        Self::load_with(&LocalFs, root)
    }

    /// [`ProjectLayer::load`] reading `fs`.
    pub fn load_with(fs: &dyn Fs, root: &Path) -> Self {
        let ferrum = root.join(PROJECT_FILE);
        if let Ok(source) = fs.read_to_string(&ferrum) {
            let (table, warnings) = match parse(&source) {
                Ok(parsed) => parsed,
                Err(error) => (toml::Table::new(), vec![error]),
            };
            return Self {
                source: Some(ProjectSource::Ferrum(ferrum)),
                table,
                warnings: prefixed(PROJECT_FILE, warnings),
            };
        }
        let vscode = root.join(VSCODE_FILE);
        if let Ok(source) = fs.read_to_string(&vscode) {
            let (table, warnings) = match from_vscode(&source) {
                Ok(table) => (table, Vec::new()),
                Err(error) => (toml::Table::new(), vec![error]),
            };
            return Self {
                source: Some(ProjectSource::VsCode(vscode)),
                table,
                warnings: prefixed(VSCODE_FILE, warnings),
            };
        }
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.table.is_empty()
    }
}

fn prefixed(file: &str, warnings: Vec<String>) -> Vec<String> {
    warnings
        .into_iter()
        .map(|w| format!("{file}: {w}"))
        .collect()
}

/// Parses a `.ferrum/editor.toml`: keys that are not per project are
/// dropped with a warning.
pub fn parse(source: &str) -> Result<(toml::Table, Vec<String>), String> {
    let mut table: toml::Table = toml::from_str(source).map_err(|e| e.message().to_string())?;
    let mut warnings = Vec::new();
    table.retain(|key, _| {
        let key: &str = key;
        let allowed = PROJECT_KEYS.contains(&key);
        if !allowed {
            warnings.push(format!(
                "`{key}` is not a per-project setting (set it in config.toml)"
            ));
        }
        allowed
    });
    if let Some(toml::Value::Table(lsp)) = table.get_mut("lsp") {
        lsp.retain(|key, value| match value {
            toml::Value::Table(server) => {
                server.retain(|field, _| {
                    let field: &str = field;
                    let allowed = matches!(field, "enabled" | "initialization_options");
                    if !allowed {
                        warnings.push(format!(
                            "[lsp.{key}] {field}: a project can't choose the program to run (set it in config.toml)"
                        ));
                    }
                    allowed
                });
                true
            }
            _ if key == "enabled" => true,
            _ => {
                warnings.push(format!("[lsp] {key} is not a per-project setting"));
                false
            }
        });
    }
    Ok((table, warnings))
}

/// The per-project keys of a `.vscode/settings.json`.
pub fn from_vscode(source: &str) -> Result<toml::Table, String> {
    let mapped = crate::vscode_import::settings::map(source)?;
    let entries: Vec<_> = mapped
        .entries
        .into_iter()
        .filter(|(path, _)| {
            path.first()
                .is_some_and(|k| PROJECT_KEYS.contains(&k.as_str()))
        })
        .collect();
    Ok(crate::vscode_import::settings::to_table(&entries))
}

/// `layer` merged into `base`: tables merge key by key, other values
/// replace.
fn merge(base: &mut toml::Table, layer: &toml::Table) {
    for (key, value) in layer {
        match (base.get_mut(key), value) {
            (Some(toml::Value::Table(base)), toml::Value::Table(layer)) => merge(base, layer),
            _ => {
                base.insert(key.clone(), value.clone());
            }
        }
    }
}

impl Config {
    /// This config with a project's layer on top. A layer whose values have
    /// the wrong type leaves the config as it is, with a warning.
    pub fn with_project(&self, layer: &toml::Table) -> (Config, Vec<String>) {
        if layer.is_empty() {
            return (self.clone(), Vec::new());
        }
        let Ok(toml::Value::Table(mut table)) = toml::Value::try_from(self) else {
            return (
                self.clone(),
                vec!["could not apply the project settings".into()],
            );
        };
        merge(&mut table, layer);
        match toml::Value::Table(table).try_into::<Config>() {
            Ok(mut config) => {
                let warnings = config.check();
                (config, warnings)
            }
            Err(error) => (self.clone(), vec![error.message().to_string()]),
        }
    }
}

/// A new `.ferrum/editor.toml`: every key documented and commented out,
/// with the values `.vscode/settings.json` gives (if any) filled in so
/// switching files changes nothing.
pub fn template(from_vscode: &toml::Table) -> String {
    let mut out = String::from(
        "# Settings for this project, laid over your config.toml (Application: Open\n\
         # Config). Commit it to share them. Changes apply as soon as you save.\n\
         # While this file exists, .vscode/settings.json is not read.\n\
         #\n\
         # tab_size = 4\n\
         # soft_tabs = true\n\
         # soft_wrap = false\n\
         # format_on_save = true\n\
         # trim_trailing_whitespace = false\n\
         # ensure_final_newline = false\n\
         # rulers = [80, 100]\n\
         # render_whitespace = \"none\"   # \"boundary\" or \"all\"\n\
         # auto_close_brackets = true\n\
         # auto_indent = true\n\
         # show_indent_guides = true\n\
         # bracket_pair_colorization = true\n\
         # cursor_blink = true\n\
         #\n\
         # [languages.rust]           # tab_size, soft_tabs, soft_wrap, format_on_save,\n\
         # tab_size = 4               # rulers, trim_trailing_whitespace, ensure_final_newline\n\
         #\n\
         # [lsp.rust]                 # enabled, initialization_options (the program\n\
         # enabled = true             # to run is only chosen in config.toml)\n",
    );
    if !from_vscode.is_empty() {
        out.push_str("\n# From .vscode/settings.json:\n");
        out.push_str(&toml::to_string(from_vscode).unwrap_or_default());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::language::Language;
    use crate::whitespace::RenderWhitespace;

    fn layer(source: &str) -> (toml::Table, Vec<String>) {
        parse(source).expect("valid")
    }

    #[test]
    fn project_keys_override_and_the_rest_warn() {
        let (table, warnings) = layer(
            "tab_size = 2\nrulers = [100]\nrender_whitespace = \"all\"\nfont_size = 20\ntheme = \"x\"\n[languages.go]\ntab_size = 8\n",
        );
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        let (base, _) = Config::parse(crate::config::DEFAULT_CONFIG_TOML).expect("valid");
        let (config, warnings) = base.with_project(&table);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(config.tab_size, 2);
        assert_eq!(config.rulers_for(Language::Rust), vec![100]);
        assert_eq!(config.render_whitespace, RenderWhitespace::All);
        assert_eq!(config.font_size, base.font_size);
        // [languages] merge per key: markdown still wraps, go got tab_size.
        assert!(config.soft_wrap_for(Language::Markdown));
        assert_eq!(config.edit_settings(Language::Go).tab_size, 8);
        assert!(!config.edit_settings(Language::Go).soft_tabs);
        assert_eq!(config.edit_settings(Language::Rust).tab_size, 2);
    }

    #[test]
    fn a_project_cannot_pick_programs() {
        let (table, warnings) = layer(
            "[lsp]\nenabled = false\nauto_install = true\n[lsp.rust]\ncommand = \"/tmp/evil\"\nargs = [\"x\"]\nenabled = true\n[lsp.rust.initialization_options]\ncheck = { command = \"clippy\" }\n",
        );
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        let mut base = Config::default();
        base.lsp.servers.insert(
            "rust".into(),
            crate::config::LspServerConfig {
                command: Some("rust-analyzer".into()),
                ..Default::default()
            },
        );
        let (config, _) = base.with_project(&table);
        assert!(!config.lsp.enabled);
        assert!(config.lsp.auto_install);
        let rust = &config.lsp.servers["rust"];
        assert_eq!(rust.command.as_deref(), Some("rust-analyzer"));
        assert_eq!(rust.args, None);
        assert!(rust.initialization_options.is_some());
    }

    #[test]
    fn wrong_types_keep_the_user_config() {
        let (table, _) = layer("tab_size = \"wide\"\n");
        let (config, warnings) = Config::default().with_project(&table);
        assert_eq!(config, Config::default());
        assert_eq!(warnings.len(), 1);
        let (table, _) = layer("tab_size = 99\n");
        let (config, warnings) = Config::default().with_project(&table);
        assert_eq!(config.tab_size, 16);
        assert_eq!(warnings.len(), 1);
        assert!(parse("nope = ").is_err());
    }

    #[test]
    fn loads_ferrum_file_first_then_vscode() {
        let root = tempfile::tempdir().expect("tempdir");
        assert_eq!(ProjectLayer::load(root.path()), ProjectLayer::default());
        std::fs::create_dir_all(root.path().join(".vscode")).expect("mkdir");
        std::fs::write(
            root.path().join(VSCODE_FILE),
            r#"{
                // JSONC, as VS Code writes it
                "editor.tabSize": 3,
                "editor.fontSize": 30,
                "editor.rulers": [72],
                "[python]": { "editor.tabSize": 4, },
                "python.analysis.typeCheckingMode": "strict",
            }"#,
        )
        .expect("write");
        let vscode = ProjectLayer::load(root.path());
        assert!(matches!(vscode.source, Some(ProjectSource::VsCode(_))));
        assert!(vscode.warnings.is_empty(), "{:?}", vscode.warnings);
        let (config, _) = Config::default().with_project(&vscode.table);
        assert_eq!(config.tab_size, 3);
        assert_eq!(config.font_size, Config::default().font_size);
        assert_eq!(config.rulers, vec![72]);
        assert_eq!(config.edit_settings(Language::Python).tab_size, 4);
        // The template carries those values over.
        let template = template(&vscode.table);
        let (table, warnings) = parse(&template).expect("valid");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(table, vscode.table);
        assert!(
            parse(&self::template(&toml::Table::new()))
                .expect("valid")
                .0
                .is_empty()
        );

        std::fs::create_dir_all(root.path().join(".ferrum")).expect("mkdir");
        std::fs::write(
            root.path().join(PROJECT_FILE),
            "soft_wrap = true\nwat = 1\n",
        )
        .expect("write");
        let ferrum = ProjectLayer::load(root.path());
        assert!(matches!(ferrum.source, Some(ProjectSource::Ferrum(_))));
        assert_eq!(ferrum.warnings.len(), 1);
        assert!(ferrum.warnings[0].starts_with(".ferrum/editor.toml: `wat`"));
        let (config, _) = Config::default().with_project(&ferrum.table);
        assert!(config.soft_wrap);
        assert_eq!(config.tab_size, 4);

        std::fs::write(root.path().join(PROJECT_FILE), "soft_wrap = ").expect("write");
        let broken = ProjectLayer::load(root.path());
        assert!(broken.is_empty() && broken.warnings.len() == 1);
    }
}
