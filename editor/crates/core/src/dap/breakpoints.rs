//! Breakpoints the user set, per project, saved in
//! `~/.ferrum/editor/breakpoints.json` (`{ "<project>": { "<file>":
//! [entries] } }`, files relative to the project, lines 1-based) so they
//! are there next time. Nothing is written into the project itself.
//!
//! An entry is a line number, or for conditional / hit-count breakpoints
//! and logpoints an object: `{ "line": 12, "condition": "x > 3",
//! "hitCondition": ">= 5", "logMessage": "x is {x}" }` (DAP's names).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// What a breakpoint does besides stopping: DAP's `condition`,
/// `hitCondition` and `logMessage` (all optional).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BreakpointOptions {
    /// Stop only when this expression is true.
    pub condition: Option<String>,
    /// Stop only when the hit count satisfies this (`5`, `>= 5`, `% 2`).
    pub hit_condition: Option<String>,
    /// Log this (with `{expressions}`) instead of stopping: a logpoint.
    pub log_message: Option<String>,
}

/// For the gutter glyph and the breakpoints list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BreakpointKind {
    Plain,
    Conditional,
    HitCount,
    Logpoint,
}

impl BreakpointOptions {
    /// Blank fields dropped, the rest trimmed.
    pub fn new(condition: &str, hit_condition: &str, log_message: &str) -> Self {
        let field = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
        Self {
            condition: field(condition),
            hit_condition: field(hit_condition),
            log_message: field(log_message),
        }
    }

    pub fn kind(&self) -> BreakpointKind {
        if self.log_message.is_some() {
            BreakpointKind::Logpoint
        } else if self.condition.is_some() {
            BreakpointKind::Conditional
        } else if self.hit_condition.is_some() {
            BreakpointKind::HitCount
        } else {
            BreakpointKind::Plain
        }
    }

    pub fn is_plain(&self) -> bool {
        self.kind() == BreakpointKind::Plain
    }

    /// "if x > 3 · hits >= 5 · log “x is {x}”", empty for a plain one.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(c) = &self.condition {
            parts.push(format!("if {c}"));
        }
        if let Some(h) = &self.hit_condition {
            parts.push(format!("hits {h}"));
        }
        if let Some(l) = &self.log_message {
            parts.push(format!("log “{l}”"));
        }
        parts.join(" · ")
    }

    /// DAP's `SourceBreakpoint` for 1-based `line`.
    pub fn to_source_breakpoint(&self, line: usize) -> Value {
        let mut bp = json!({ "line": line });
        if let Some(c) = &self.condition {
            bp["condition"] = json!(c);
        }
        if let Some(h) = &self.hit_condition {
            bp["hitCondition"] = json!(h);
        }
        if let Some(l) = &self.log_message {
            bp["logMessage"] = json!(l);
        }
        bp
    }

    fn to_entry(&self, line: usize) -> Value {
        if self.is_plain() {
            json!(line)
        } else {
            self.to_source_breakpoint(line)
        }
    }

    fn from_entry(entry: &Value) -> Option<(usize, Self)> {
        if let Some(line) = entry.as_u64() {
            return Some((line as usize, Self::default()));
        }
        let line = entry["line"].as_u64()? as usize;
        let text = |key: &str| entry[key].as_str().unwrap_or_default();
        Some((
            line,
            Self::new(text("condition"), text("hitCondition"), text("logMessage")),
        ))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Breakpoints {
    /// Absolute file → 1-based line → options.
    files: BTreeMap<PathBuf, BTreeMap<usize, BreakpointOptions>>,
}

impl Breakpoints {
    /// Adds or removes the breakpoint at 1-based `line`; returns whether
    /// it is now set.
    pub fn toggle(&mut self, path: &Path, line: usize) -> bool {
        let lines = self.files.entry(path.to_path_buf()).or_default();
        let set = if lines.remove(&line).is_some() {
            false
        } else {
            lines.insert(line, BreakpointOptions::default());
            true
        };
        if lines.is_empty() {
            self.files.remove(path);
        }
        set
    }

    /// Sets (adding it if needed) the breakpoint at 1-based `line`.
    pub fn set(&mut self, path: &Path, line: usize, options: BreakpointOptions) {
        self.files
            .entry(path.to_path_buf())
            .or_default()
            .insert(line, options);
    }

    /// Removes the breakpoint at 1-based `line`, if there is one.
    pub fn remove(&mut self, path: &Path, line: usize) {
        if let Some(lines) = self.files.get_mut(path) {
            lines.remove(&line);
            if lines.is_empty() {
                self.files.remove(path);
            }
        }
    }

    pub fn get(&self, path: &Path, line: usize) -> Option<&BreakpointOptions> {
        self.files.get(path)?.get(&line)
    }

    pub fn lines(&self, path: &Path) -> Vec<usize> {
        self.files
            .get(path)
            .map(|l| l.keys().copied().collect())
            .unwrap_or_default()
    }

    /// The file's breakpoints with their options, by line.
    pub fn entries(&self, path: &Path) -> Vec<(usize, BreakpointOptions)> {
        self.files
            .get(path)
            .map(|l| l.iter().map(|(line, o)| (*line, o.clone())).collect())
            .unwrap_or_default()
    }

    pub fn files(&self) -> impl Iterator<Item = (&PathBuf, &BTreeMap<usize, BreakpointOptions>)> {
        self.files.iter()
    }

    pub fn count(&self) -> usize {
        self.files.values().map(BTreeMap::len).sum()
    }

    pub fn clear(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.files).into_keys().collect()
    }

    /// The project's breakpoints from the store document.
    pub fn load(store: &Path, project: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(store) else {
            return Self::default();
        };
        let Ok(doc) = serde_json::from_str::<Value>(&text) else {
            return Self::default();
        };
        let mut out = Self::default();
        for (file, entries) in doc[project.to_string_lossy().as_ref()]
            .as_object()
            .into_iter()
            .flatten()
        {
            let lines: BTreeMap<usize, BreakpointOptions> = entries
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(BreakpointOptions::from_entry)
                .filter(|(line, _)| *line > 0)
                .collect();
            if !lines.is_empty() {
                out.files.insert(project.join(file), lines);
            }
        }
        out
    }

    /// Writes the project's breakpoints into the store, keeping other
    /// projects'. Files outside the project are not saved.
    pub fn save(&self, store: &Path, project: &Path) -> std::io::Result<()> {
        let mut doc = std::fs::read_to_string(store)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({}));
        let mut files = serde_json::Map::new();
        for (path, lines) in &self.files {
            if let Ok(rel) = path.strip_prefix(project) {
                let entries: Vec<Value> = lines
                    .iter()
                    .map(|(line, options)| options.to_entry(*line))
                    .collect();
                files.insert(rel.to_string_lossy().to_string(), Value::Array(entries));
            }
        }
        let key = project.to_string_lossy().to_string();
        if let Some(map) = doc.as_object_mut() {
            if files.is_empty() {
                map.remove(&key);
            } else {
                map.insert(key, Value::Object(files));
            }
        }
        if let Some(parent) = store.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(&doc).map_err(std::io::Error::other)?;
        crate::files::write_atomic(store, text.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggles_and_persists_per_project() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = dir.path().join("breakpoints.json");
        let project = PathBuf::from("/p/app");
        let other = PathBuf::from("/p/other");
        let mut bps = Breakpoints::default();
        assert!(bps.toggle(&project.join("src/main.rs"), 3));
        assert!(bps.toggle(&project.join("src/main.rs"), 10));
        assert!(!bps.toggle(&project.join("src/main.rs"), 3));
        bps.toggle(Path::new("/elsewhere/x.rs"), 1);
        bps.save(&store, &project).expect("save");
        let mut theirs = Breakpoints::default();
        theirs.toggle(&other.join("a.go"), 5);
        theirs.save(&store, &other).expect("save");

        let loaded = Breakpoints::load(&store, &project);
        assert_eq!(loaded.lines(&project.join("src/main.rs")), [10]);
        assert_eq!(loaded.count(), 1, "files outside the project are not saved");
        assert_eq!(
            Breakpoints::load(&store, &other).lines(&other.join("a.go")),
            [5]
        );
        assert_eq!(
            Breakpoints::load(&dir.path().join("none.json"), &project).count(),
            0
        );
    }

    #[test]
    fn conditions_hit_counts_and_logpoints_persist() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = dir.path().join("breakpoints.json");
        let project = PathBuf::from("/p/app");
        let file = project.join("src/lib.rs");
        let mut bps = Breakpoints::default();
        bps.toggle(&file, 2);
        bps.set(&file, 4, BreakpointOptions::new(" x > 3 ", "", ""));
        bps.set(&file, 6, BreakpointOptions::new("", ">= 5", ""));
        bps.set(&file, 8, BreakpointOptions::new("", "", "x is {x}"));
        bps.save(&store, &project).expect("save");
        let text = std::fs::read_to_string(&store).expect("read");
        assert!(text.contains("\"condition\": \"x > 3\""), "{text}");
        assert!(text.contains("\"hitCondition\": \">= 5\""), "{text}");

        let loaded = Breakpoints::load(&store, &project);
        assert_eq!(loaded, bps);
        let kinds: Vec<BreakpointKind> = loaded
            .entries(&file)
            .iter()
            .map(|(_, o)| o.kind())
            .collect();
        assert_eq!(
            kinds,
            [
                BreakpointKind::Plain,
                BreakpointKind::Conditional,
                BreakpointKind::HitCount,
                BreakpointKind::Logpoint
            ]
        );
        assert_eq!(
            loaded.get(&file, 4).map(BreakpointOptions::summary),
            Some("if x > 3".into())
        );
        assert_eq!(
            loaded
                .get(&file, 8)
                .expect("logpoint")
                .to_source_breakpoint(8),
            json!({"line": 8, "logMessage": "x is {x}"})
        );
        // Clearing every field makes it a plain breakpoint again.
        bps.set(&file, 4, BreakpointOptions::new(" ", "", ""));
        assert!(bps.get(&file, 4).is_some_and(BreakpointOptions::is_plain));
        bps.remove(&file, 4);
        assert_eq!(bps.lines(&file), [2, 6, 8]);
    }
}
