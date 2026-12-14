//! Writing keys into the user's TOML files (`config.toml`, `keymap.toml`,
//! `snippets.toml`) with their comments and layout kept: a changed value
//! keeps the comment after it, new tables go at the end. Setting a value
//! it already has leaves the document byte for byte the same.

use toml_edit::{DocumentMut, Item, Table, Value};

/// A parsed document to edit.
pub struct Doc(DocumentMut);

impl Doc {
    pub fn parse(source: &str) -> Result<Self, String> {
        source
            .parse::<DocumentMut>()
            .map(Self)
            .map_err(|e| e.message().to_string())
    }

    /// Sets `path` (tables, then the key) to `value`. Missing tables are
    /// created as `[a.b]` headers; dotted keys and inline tables are
    /// followed when they already exist.
    pub fn set(&mut self, path: &[&str], value: &toml::Value) {
        let Some((key, tables)) = path.split_last() else {
            return;
        };
        let Some(table) = table_at(self.0.as_table_mut(), tables) else {
            return;
        };
        let Some(new) = to_edit(value) else {
            return;
        };
        match table.get_mut(key) {
            Some(item) if item.is_value() => {
                let Some(old) = item.as_value_mut() else {
                    return;
                };
                if old.to_string().trim() == new.to_string().trim() {
                    return;
                }
                let decor = old.decor().clone();
                *old = new;
                *old.decor_mut() = decor;
            }
            _ => {
                table.remove(key);
                table
                    .entry_format(&new_key(key))
                    .or_insert(Item::Value(new));
            }
        }
    }

    /// Removes `path` if present.
    pub fn remove(&mut self, path: &[&str]) {
        let Some((key, tables)) = path.split_last() else {
            return;
        };
        if let Some(table) = table_at(self.0.as_table_mut(), tables) {
            table.remove(key);
        }
    }

    /// The keys under the table at `path` (empty when there is none).
    pub fn keys(&self, path: &[&str]) -> Vec<String> {
        let mut item = self.0.as_item();
        for part in path {
            match item.get(part) {
                Some(next) => item = next,
                None => return Vec::new(),
            }
        }
        item.as_table_like()
            .map(|t| t.iter().map(|(k, _)| k.to_string()).collect())
            .unwrap_or_default()
    }
}

impl std::fmt::Display for Doc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// The table at `path` under `root`, created where missing.
fn table_at<'a>(root: &'a mut Table, path: &[&str]) -> Option<&'a mut dyn toml_edit::TableLike> {
    let mut table: &mut dyn toml_edit::TableLike = root;
    for (depth, part) in path.iter().enumerate() {
        if table.get(part).is_none() {
            let mut new = Table::new();
            // `[languages.rust]` rather than an empty `[languages]` too.
            new.set_implicit(depth + 1 < path.len());
            table.insert(part, Item::Table(new));
        }
        table = table.get_mut(part)?.as_table_like_mut()?;
    }
    Some(table)
}

/// A key for a new entry: quoted unless it is a plain word, as the
/// keymap's documentation writes `"cmd-shift-d" = …`.
fn new_key(key: &str) -> toml_edit::Key {
    let plain = !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !plain
        && let Ok(mut keys) = toml_edit::Key::parse(&toml::Value::String(key.into()).to_string())
        && keys.len() == 1
    {
        return keys.remove(0);
    }
    toml_edit::Key::new(key)
}

/// `toml` → `toml_edit` for the value types the importer writes.
fn to_edit(value: &toml::Value) -> Option<Value> {
    Some(match value {
        toml::Value::String(s) => Value::from(s.as_str()),
        toml::Value::Integer(i) => Value::from(*i),
        toml::Value::Float(f) => Value::from(*f),
        toml::Value::Boolean(b) => Value::from(*b),
        toml::Value::Array(items) => {
            let mut array = toml_edit::Array::new();
            for item in items {
                array.push(to_edit(item)?);
            }
            Value::Array(array)
        }
        toml::Value::Table(table) => {
            let mut inline = toml_edit::InlineTable::new();
            for (k, v) in table {
                inline.insert(k, to_edit(v)?);
            }
            Value::InlineTable(inline)
        }
        toml::Value::Datetime(_) => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = "# My settings\nfont_size = 13          # points\ntab_size = 4\n\n# Markdown wraps\n[languages.markdown]\nsoft_wrap = true\n";

    fn set(source: &str, path: &[&str], value: toml::Value) -> String {
        let mut doc = Doc::parse(source).expect("valid");
        doc.set(path, &value);
        doc.to_string()
    }

    #[test]
    fn changes_keep_comments() {
        let out = set(SOURCE, &["font_size"], toml::Value::Integer(15));
        assert!(out.contains("font_size = 15          # points\n"), "{out}");
        assert!(out.starts_with("# My settings\n"));
        assert!(out.contains("# Markdown wraps\n[languages.markdown]"));
    }

    #[test]
    fn same_value_changes_nothing() {
        assert_eq!(
            set(SOURCE, &["font_size"], toml::Value::Integer(13)),
            SOURCE
        );
        assert_eq!(
            set(
                SOURCE,
                &["languages", "markdown", "soft_wrap"],
                toml::Value::Boolean(true)
            ),
            SOURCE
        );
    }

    #[test]
    fn new_keys_and_tables() {
        let out = set(
            SOURCE,
            &["languages", "rust", "tab_size"],
            toml::Value::Integer(2),
        );
        assert!(out.ends_with("[languages.rust]\ntab_size = 2\n"), "{out}");
        assert!(!out.contains("[languages]\n"));
        let out = set(
            &out,
            &["rulers"],
            toml::Value::Array(vec![80.into(), 100.into()]),
        );
        assert!(out.contains("rulers = [80, 100]"), "{out}");
        let (config, warnings) = crate::config::Config::parse(&out).expect("valid");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(config.rulers, vec![80, 100]);
        assert_eq!(
            config
                .edit_settings(crate::language::Language::Rust)
                .tab_size,
            2
        );
        // Into a table that already exists.
        let out = set(
            &out,
            &["languages", "markdown", "tab_size"],
            toml::Value::Integer(3),
        );
        assert!(
            out.contains("[languages.markdown]\nsoft_wrap = true\ntab_size = 3\n"),
            "{out}"
        );
    }

    #[test]
    fn quoted_keys_dotted_and_removal() {
        let out = set(
            "",
            &["bindings", "cmd-shift-d"],
            "editor:duplicate-lines".into(),
        );
        assert_eq!(
            out,
            "[bindings]\n\"cmd-shift-d\" = \"editor:duplicate-lines\"\n"
        );
        let mut doc = Doc::parse("languages.go.tab_size = 8\n").expect("valid");
        doc.set(&["languages", "go", "tab_size"], &toml::Value::Integer(2));
        assert_eq!(doc.to_string(), "languages.go.tab_size = 2\n");
        assert_eq!(doc.keys(&["languages"]), vec!["go".to_string()]);
        doc.remove(&["languages", "go"]);
        assert!(doc.keys(&["languages"]).is_empty());
        assert!(Doc::parse("a = ").is_err());
    }
}
