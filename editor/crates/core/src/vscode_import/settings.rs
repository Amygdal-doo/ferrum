//! VS Code `settings.json` → `config.toml` keys. The same mapping feeds
//! the import (every key) and a project's `.vscode/settings.json` (only
//! the per-project keys, see [`crate::project_config`]).

use serde_json::Value;

use super::language_id;

/// One `config.toml` key path (`["languages", "rust", "tab_size"]`) and
/// its value.
pub type Entry = (Vec<String>, toml::Value);

/// What a `settings.json` maps to.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MappedSettings {
    pub entries: Vec<Entry>,
    /// `workbench.colorTheme`, resolved by the importer.
    pub color_theme: Option<String>,
    /// `"editor.tabSize → tab_size = 2"`, for the report.
    pub mapped: Vec<String>,
    /// Keys with no FerrumIDE equivalent (or a value we can't use).
    pub unmapped: Vec<String>,
    /// Approximations worth telling (e.g. fallback fonts dropped).
    pub notes: Vec<String>,
}

impl MappedSettings {
    fn push(&mut self, from: &str, path: &[&str], value: toml::Value) {
        self.mapped
            .push(format!("{from} → {} = {value}", path.join(".")));
        self.entries
            .push((path.iter().map(|p| p.to_string()).collect(), value));
    }
}

/// Maps the settings in `source` (JSONC).
pub fn map(source: &str) -> Result<MappedSettings, String> {
    let value = crate::theme::jsonc::parse(source)?;
    let object = value
        .as_object()
        .ok_or("settings.json is not a JSON object")?;
    let mut out = MappedSettings::default();
    let font_size = object.get("editor.fontSize").and_then(Value::as_f64);
    for (key, value) in object {
        if key.starts_with('[') {
            map_language_block(key, value, &mut out);
            continue;
        }
        if key == "workbench.colorTheme" {
            match value.as_str() {
                Some(name) => out.color_theme = Some(name.to_string()),
                None => out.unmapped.push(key.clone()),
            }
            continue;
        }
        if !map_key(key, value, font_size, &[], &mut out) {
            out.unmapped.push(key.clone());
        }
    }
    Ok(out)
}

/// `"[rust]": { … }` and `"[javascript][typescript]": { … }`.
fn map_language_block(key: &str, value: &Value, out: &mut MappedSettings) {
    let ids: Vec<&str> = key
        .split(['[', ']'])
        .filter(|s| !s.trim().is_empty())
        .collect();
    let Some(settings) = value.as_object() else {
        out.unmapped.push(key.to_string());
        return;
    };
    for id in ids {
        let Some(language) = language_id(id) else {
            out.unmapped.push(format!("[{id}] (no such language here)"));
            continue;
        };
        for (inner, value) in settings {
            if !LANGUAGE_KEYS.contains(&inner.as_str())
                || !map_key(inner, value, None, &["languages", language], out)
            {
                out.unmapped.push(format!("[{id}] {inner}"));
            }
        }
    }
}

/// Keys that `[languages.<id>]` accepts.
const LANGUAGE_KEYS: &[&str] = &[
    "editor.tabSize",
    "editor.insertSpaces",
    "editor.wordWrap",
    "editor.formatOnSave",
    "editor.rulers",
    "files.trimTrailingWhitespace",
    "files.insertFinalNewline",
];

/// Maps one key under `prefix` (empty, or `languages.<id>`). Returns
/// false when it has no equivalent.
fn map_key(
    key: &str,
    value: &Value,
    font_size: Option<f64>,
    prefix: &[&str],
    out: &mut MappedSettings,
) -> bool {
    let path = |name: &'static str| -> Vec<&str> {
        let mut path = prefix.to_vec();
        path.push(name);
        path
    };
    let flag = |name: &'static str, out: &mut MappedSettings| match value.as_bool() {
        Some(on) => {
            out.push(key, &path(name), on.into());
            true
        }
        None => false,
    };
    match key {
        "editor.fontFamily" => {
            let Some(families) = value.as_str() else {
                return false;
            };
            let mut names = families
                .split(',')
                .map(|f| f.trim().trim_matches(['\'', '"']).trim())
                .filter(|f| !f.is_empty());
            let Some(first) = names.next() else {
                return false;
            };
            if names.next().is_some() {
                out.notes.push(format!(
                    "editor.fontFamily: only the first font (“{first}”) is used; FerrumIDE has no fallback list"
                ));
            }
            out.push(key, &path("font_family"), first.into());
            true
        }
        "editor.fontSize" => match value.as_f64().filter(|s| *s > 0.0) {
            Some(size) => {
                out.push(key, &path("font_size"), number(size.clamp(6.0, 72.0)));
                true
            }
            None => false,
        },
        "editor.lineHeight" => {
            let Some(height) = value.as_f64().filter(|h| *h > 0.0) else {
                // 0 means "automatic" in VS Code: our default.
                return value.as_f64() == Some(0.0);
            };
            // Below 8 it is a multiple of the font size, else pixels.
            let multiple = if height < 8.0 {
                height
            } else {
                height / font_size.unwrap_or(12.0)
            };
            let multiple = (multiple.clamp(1.0, 3.0) * 100.0).round() / 100.0;
            out.push(key, &path("line_height"), toml::Value::Float(multiple));
            true
        }
        "editor.tabSize" => match value.as_u64().filter(|t| (1..=16).contains(t)) {
            Some(size) => {
                out.push(key, &path("tab_size"), toml::Value::Integer(size as i64));
                true
            }
            None => false,
        },
        "editor.insertSpaces" => flag("soft_tabs", out),
        "editor.wordWrap" => {
            let wrap = match value.as_str() {
                Some("off") => false,
                Some("on" | "bounded" | "wordWrapColumn") => true,
                _ => return false,
            };
            if matches!(value.as_str(), Some("bounded" | "wordWrapColumn")) {
                out.notes.push(format!(
                    "{key}: “{}” wraps at the window edge here (no wrap column)",
                    value.as_str().unwrap_or_default()
                ));
            }
            out.push(key, &path("soft_wrap"), wrap.into());
            true
        }
        "editor.minimap.enabled" => flag("minimap", out),
        "editor.bracketPairColorization.enabled" => flag("bracket_pair_colorization", out),
        // Only plain blinking or none: the animated styles have no equivalent.
        "editor.cursorBlinking" => match value.as_str() {
            Some(style @ ("blink" | "solid")) => {
                out.push(key, &path("cursor_blink"), (style == "blink").into());
                true
            }
            _ => false,
        },
        "editor.renderWhitespace" => {
            let mode = match value.as_str() {
                Some(mode @ ("none" | "boundary" | "all")) => mode,
                Some(other @ ("selection" | "trailing")) => {
                    out.notes.push(format!(
                        "{key}: “{other}” is shown as “boundary” (leading, trailing and repeated spaces)"
                    ));
                    "boundary"
                }
                _ => return false,
            };
            out.push(key, &path("render_whitespace"), mode.into());
            true
        }
        "editor.formatOnSave" => flag("format_on_save", out),
        "editor.rulers" => {
            let Some(items) = value.as_array() else {
                return false;
            };
            let columns: Vec<toml::Value> = items
                .iter()
                .filter_map(|item| item.as_u64().or_else(|| item["column"].as_u64()))
                .filter(|c| (1..=1000).contains(c))
                .map(|c| toml::Value::Integer(c as i64))
                .collect();
            if items.iter().any(|item| item.get("color").is_some()) {
                out.notes.push(format!(
                    "{key}: ruler colours are not kept (the theme's is used)"
                ));
            }
            out.push(key, &path("rulers"), toml::Value::Array(columns));
            true
        }
        "files.trimTrailingWhitespace" => flag("trim_trailing_whitespace", out),
        "files.insertFinalNewline" => flag("ensure_final_newline", out),
        "editor.lineNumbers" => match value.as_str() {
            Some(mode) => {
                if matches!(mode, "relative" | "interval") {
                    out.notes.push(format!(
                        "{key}: “{mode}” numbers show as plain line numbers"
                    ));
                }
                out.push(key, &path("show_line_numbers"), (mode != "off").into());
                true
            }
            None => false,
        },
        "editor.guides.indentation" | "editor.renderIndentGuides" => {
            flag("show_indent_guides", out)
        }
        "editor.renderLineHighlight" => match value.as_str() {
            Some(mode) => {
                out.push(
                    key,
                    &path("highlight_current_line"),
                    (mode != "none").into(),
                );
                true
            }
            None => false,
        },
        "editor.autoClosingBrackets" => match value.as_str() {
            Some(mode) => {
                out.push(key, &path("auto_close_brackets"), (mode != "never").into());
                true
            }
            None => false,
        },
        "editor.autoIndent" => match value.as_str() {
            Some(mode) => {
                out.push(key, &path("auto_indent"), (mode != "none").into());
                true
            }
            None => false,
        },
        "editor.quickSuggestions" => {
            let on = match value {
                Value::Bool(on) => *on,
                Value::Object(kinds) => kinds.values().any(suggestion_on),
                _ => return false,
            };
            out.push(key, &path("autocomplete"), on.into());
            true
        }
        "editor.scrollBeyondLastLine" => flag("scroll_past_end", out),
        "window.restoreWindows" => match value.as_str() {
            Some(mode) => {
                out.push(key, &path("restore_session"), (mode != "none").into());
                true
            }
            None => false,
        },
        "terminal.integrated.shell.osx" | "terminal.integrated.shell.linux" => {
            let ours = if cfg!(target_os = "macos") {
                "terminal.integrated.shell.osx"
            } else {
                "terminal.integrated.shell.linux"
            };
            match value.as_str() {
                Some(shell) if key == ours => {
                    out.push(key, &path("terminal_shell"), shell.into());
                    true
                }
                _ => false,
            }
        }
        _ => false,
    }
}

/// `"on"`, `"inline"` or `true` in `editor.quickSuggestions`.
fn suggestion_on(value: &Value) -> bool {
    matches!(value, Value::Bool(true)) || matches!(value.as_str(), Some("on" | "inline"))
}

/// Whole numbers as integers (`13`, not `13.0`).
fn number(value: f64) -> toml::Value {
    if value.fract() == 0.0 {
        toml::Value::Integer(value as i64)
    } else {
        toml::Value::Float(value)
    }
}

/// The entries as a TOML table (for a project layer).
pub fn to_table(entries: &[Entry]) -> toml::Table {
    fn insert(table: &mut toml::Table, path: &[String], value: &toml::Value) {
        match path {
            [] => {}
            [key] => {
                table.insert(key.clone(), value.clone());
            }
            [first, rest @ ..] => {
                let entry = table
                    .entry(first.clone())
                    .or_insert_with(|| toml::Value::Table(toml::Table::new()));
                if let toml::Value::Table(next) = entry {
                    insert(next, rest, value);
                }
            }
        }
    }
    let mut root = toml::Table::new();
    for (path, value) in entries {
        insert(&mut root, path, value);
    }
    root
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A realistic user `settings.json`: comments, trailing commas,
    /// language blocks, keys we don't have.
    const FIXTURE: &str = r##"{
        // Fonts
        "editor.fontFamily": "'JetBrains Mono', Menlo, monospace",
        "editor.fontSize": 14,
        "editor.lineHeight": 21,
        "editor.tabSize": 2,
        "editor.insertSpaces": true,
        "editor.wordWrap": "on",
        "editor.minimap.enabled": false,
        "editor.renderWhitespace": "boundary",
        "editor.formatOnSave": true,
        "editor.rulers": [80, { "column": 100, "color": "#ff000040" }],
        "files.trimTrailingWhitespace": true,
        "files.insertFinalNewline": true,
        "workbench.colorTheme": "Night Owl",
        "workbench.iconTheme": "material-icon-theme",
        "editor.defaultFormatter": "esbenp.prettier-vscode",
        "[rust]": {
            "editor.tabSize": 4,
            "editor.formatOnSave": true,
            "editor.defaultFormatter": "rust-lang.rust-analyzer",
        },
        "[javascript][typescriptreact]": { "editor.tabSize": 2 },
        "[cobol]": { "editor.tabSize": 8 },
        /* trailing */
    }"##;

    fn value(mapped: &MappedSettings, path: &str) -> Option<toml::Value> {
        mapped
            .entries
            .iter()
            .find(|(p, _)| p.join(".") == path)
            .map(|(_, v)| v.clone())
    }

    #[test]
    fn maps_bracket_colours_and_cursor_blinking() {
        let mapped = map(
            r#"{ "editor.bracketPairColorization.enabled": false, "editor.cursorBlinking": "solid" }"#,
        )
        .expect("valid");
        assert_eq!(
            value(&mapped, "bracket_pair_colorization"),
            Some(false.into())
        );
        assert_eq!(value(&mapped, "cursor_blink"), Some(false.into()));
        // Animated styles have no equivalent: left to the report.
        let mapped = map(r#"{ "editor.cursorBlinking": "phase" }"#).expect("valid");
        assert_eq!(value(&mapped, "cursor_blink"), None);
        assert!(mapped.unmapped.iter().any(|k| k.contains("cursorBlinking")));
        // Both are per-project settings, read from .vscode/settings.json too.
        let table = crate::project_config::from_vscode(
            r#"{ "editor.bracketPairColorization.enabled": false }"#,
        )
        .expect("valid");
        assert_eq!(
            table.get("bracket_pair_colorization"),
            Some(&toml::Value::Boolean(false))
        );
    }

    #[test]
    fn maps_the_common_settings() {
        let mapped = map(FIXTURE).expect("valid");
        assert_eq!(value(&mapped, "font_family"), Some("JetBrains Mono".into()));
        assert_eq!(value(&mapped, "font_size"), Some(toml::Value::Integer(14)));
        assert_eq!(value(&mapped, "line_height"), Some(toml::Value::Float(1.5)));
        assert_eq!(value(&mapped, "tab_size"), Some(toml::Value::Integer(2)));
        assert_eq!(value(&mapped, "soft_tabs"), Some(true.into()));
        assert_eq!(value(&mapped, "soft_wrap"), Some(true.into()));
        assert_eq!(value(&mapped, "minimap"), Some(false.into()));
        assert_eq!(value(&mapped, "render_whitespace"), Some("boundary".into()));
        assert_eq!(value(&mapped, "format_on_save"), Some(true.into()));
        assert_eq!(
            value(&mapped, "rulers"),
            Some(toml::Value::Array(vec![80.into(), 100.into()]))
        );
        assert_eq!(
            value(&mapped, "trim_trailing_whitespace"),
            Some(true.into())
        );
        assert_eq!(value(&mapped, "ensure_final_newline"), Some(true.into()));
        assert_eq!(mapped.color_theme.as_deref(), Some("Night Owl"));
        assert!(mapped.notes.iter().any(|n| n.contains("first font")));
        assert!(mapped.notes.iter().any(|n| n.contains("ruler colours")));
    }

    #[test]
    fn language_blocks_and_unmapped_keys() {
        let mapped = map(FIXTURE).expect("valid");
        assert_eq!(
            value(&mapped, "languages.rust.tab_size"),
            Some(toml::Value::Integer(4))
        );
        assert_eq!(
            value(&mapped, "languages.rust.format_on_save"),
            Some(true.into())
        );
        assert_eq!(
            value(&mapped, "languages.javascript.tab_size"),
            Some(toml::Value::Integer(2))
        );
        assert_eq!(
            value(&mapped, "languages.tsx.tab_size"),
            Some(toml::Value::Integer(2))
        );
        for key in [
            "workbench.iconTheme",
            "editor.defaultFormatter",
            "[rust] editor.defaultFormatter",
            "[cobol] (no such language here)",
        ] {
            assert!(
                mapped.unmapped.iter().any(|u| u == key),
                "{key}: {:?}",
                mapped.unmapped
            );
        }
        assert!(!mapped.unmapped.iter().any(|u| u.contains("tabSize")));
        assert!(
            mapped
                .mapped
                .iter()
                .any(|m| m == "editor.tabSize → tab_size = 2")
        );
    }

    #[test]
    fn the_mapping_parses_as_config() {
        let mapped = map(FIXTURE).expect("valid");
        let table = to_table(&mapped.entries);
        let (config, warnings) =
            crate::config::Config::parse(&toml::to_string(&table).expect("toml")).expect("valid");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(config.font_family, "JetBrains Mono");
        assert_eq!(config.line_height, 1.5);
        assert_eq!(config.rulers, vec![80, 100]);
        assert_eq!(
            config.render_whitespace,
            crate::whitespace::RenderWhitespace::Boundary
        );
        assert_eq!(
            config
                .edit_settings(crate::language::Language::Rust)
                .tab_size,
            4
        );
    }

    #[test]
    fn edge_values() {
        let mapped = map(r#"{ "editor.lineHeight": 1.6, "editor.wordWrap": "bounded",
                 "editor.renderWhitespace": "trailing", "editor.lineNumbers": "off",
                 "editor.quickSuggestions": { "other": "off", "comments": "off", "strings": "off" },
                 "editor.tabSize": "auto", "editor.fontSize": 13.5 }"#)
        .expect("valid");
        assert_eq!(value(&mapped, "line_height"), Some(toml::Value::Float(1.6)));
        assert_eq!(value(&mapped, "soft_wrap"), Some(true.into()));
        assert_eq!(value(&mapped, "render_whitespace"), Some("boundary".into()));
        assert_eq!(value(&mapped, "show_line_numbers"), Some(false.into()));
        assert_eq!(value(&mapped, "autocomplete"), Some(false.into()));
        assert_eq!(value(&mapped, "font_size"), Some(toml::Value::Float(13.5)));
        assert!(mapped.unmapped.contains(&"editor.tabSize".to_string()));
        assert_eq!(mapped.notes.len(), 2, "{:?}", mapped.notes);
        assert!(map("[1, 2]").is_err());
        assert!(map("{ nope").is_err());
    }
}
