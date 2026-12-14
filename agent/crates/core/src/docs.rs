//! Documentation sites a project names in `.ferrum/docs.toml`: a list of
//! `[[docs]]` tables with a `name` and a `url`. `@docs:<name>` in the
//! composer fetches the page (the URL mention's path: http(s) only, 10 s,
//! HTML reduced to text) and attaches it.
//!
//! ```toml
//! [[docs]]
//! name = "tokio"
//! url = "https://docs.rs/tokio/latest/tokio/"
//! ```

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The list's place, relative to the project root.
pub const DOCS_FILE: &str = ".ferrum/docs.toml";

/// Written above the list when it is saved, and the whole file when
/// "Manage Docs" creates it.
pub const HEADER: &str = "\
# Documentation for the agent: mention one in the chat as @docs:<name>
# and its page is fetched and attached to your message.
#
# [[docs]]
# name = \"tokio\"
# url = \"https://docs.rs/tokio/latest/tokio/\"
";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocsEntry {
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocsList {
    #[serde(default)]
    pub docs: Vec<DocsEntry>,
}

/// The list's file in `root`.
pub fn file(root: &Path) -> PathBuf {
    root.join(DOCS_FILE)
}

impl DocsList {
    /// The project's list; empty when the file is missing or unreadable.
    pub fn load(root: &Path) -> Self {
        Self::read(root).unwrap_or_default()
    }

    /// The project's list, or why it can't be read (missing: empty).
    pub fn read(root: &Path) -> Result<Self, String> {
        match std::fs::read_to_string(file(root)) {
            Ok(text) => toml::from_str(&text).map_err(|e| format!("{DOCS_FILE}: {e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("{DOCS_FILE}: {e}")),
        }
    }

    pub fn save(&self, root: &Path) -> Result<(), String> {
        let path = file(root);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let body = toml::to_string(self).map_err(|e| e.to_string())?;
        crate::fsutil::write_atomic(&path, format!("{HEADER}\n{body}").as_bytes())
            .map_err(|e| e.to_string())
    }

    /// The entry called `name` (case ignored).
    pub fn get(&self, name: &str) -> Option<&DocsEntry> {
        self.docs.iter().find(|d| d.name.eq_ignore_ascii_case(name))
    }

    /// Adds `name` → `url`, replacing an entry of that name. Names are one
    /// word (they follow `@docs:`); URLs are http(s).
    pub fn add(&mut self, name: &str, url: &str) -> Result<(), String> {
        let name = name.trim();
        let url = url.trim();
        if name.is_empty() || name.contains(char::is_whitespace) {
            return Err("a docs name is one word, e.g. `tokio`".into());
        }
        let parsed = url::Url::parse(url).map_err(|e| format!("{url}: {e}"))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err("docs URLs start with http:// or https://".into());
        }
        let entry = DocsEntry {
            name: name.to_string(),
            url: url.to_string(),
        };
        match self
            .docs
            .iter_mut()
            .find(|d| d.name.eq_ignore_ascii_case(name))
        {
            Some(existing) => *existing = entry,
            None => self.docs.push(entry),
        }
        Ok(())
    }

    /// Removes `name`; false when it isn't listed.
    pub fn remove(&mut self, name: &str) -> bool {
        let before = self.docs.len();
        self.docs.retain(|d| !d.name.eq_ignore_ascii_case(name));
        self.docs.len() != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_remove_and_round_trip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        assert_eq!(DocsList::load(root), DocsList::default());

        let mut list = DocsList::default();
        list.add("tokio", "https://docs.rs/tokio").expect("add");
        list.add("gpui", "https://gpui.rs").expect("add");
        list.add("Tokio", "https://tokio.rs").expect("replace");
        assert_eq!(list.docs.len(), 2);
        assert_eq!(
            list.get("TOKIO").map(|d| d.url.as_str()),
            Some("https://tokio.rs")
        );
        assert!(list.add("two words", "https://x.dev").is_err());
        assert!(list.add("local", "file:///etc/passwd").is_err());
        assert!(list.add("bad", "not a url").is_err());

        list.save(root).expect("save");
        let text = std::fs::read_to_string(file(root)).expect("read");
        assert!(text.starts_with("# Documentation"), "{text}");
        assert_eq!(DocsList::load(root), list);

        assert!(list.remove("gpui"));
        assert!(!list.remove("gpui"));
        assert_eq!(list.docs.len(), 1);

        std::fs::write(file(root), "docs = 3").expect("write");
        assert!(DocsList::read(root).is_err());
        assert_eq!(DocsList::load(root), DocsList::default());
    }
}
