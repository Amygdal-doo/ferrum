//! Command history for the command editor (`view::input_editor`): the
//! commands run from it, after the shell's history file (`~/.zsh_history`,
//! else `~/.bash_history`). ↑ walks back from the newest, ↓ forward, and
//! past the newest the text being typed comes back.

/// Most commands kept.
const KEEP: usize = 2_000;

#[derive(Debug, Default)]
pub struct History {
    entries: Vec<String>,
    /// The entry ↑ / ↓ show; `None`: the text being typed.
    at: Option<usize>,
    /// What was typed before ↑.
    draft: String,
    loaded: bool,
}

impl History {
    /// Loads the shell's history file once.
    fn load(&mut self) {
        if std::mem::replace(&mut self.loaded, true) {
            return;
        }
        let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) else {
            return;
        };
        let file = [".zsh_history", ".bash_history"]
            .iter()
            .find_map(|name| std::fs::read(home.join(name)).ok());
        if let Some(bytes) = file {
            let mut from_file = parse(&String::from_utf8_lossy(&bytes));
            from_file.append(&mut self.entries);
            self.entries = from_file;
            self.dedup();
        }
    }

    /// Remembers a command that ran.
    pub fn push(&mut self, command: &str) {
        self.load();
        let command = command.trim();
        if !command.is_empty() {
            self.entries.push(command.to_owned());
            self.dedup();
        }
        self.reset();
    }

    /// Back to the text being typed.
    pub fn reset(&mut self) {
        self.at = None;
        self.draft.clear();
    }

    /// ↑ with `typed` in the editor: the next older command.
    pub fn previous(&mut self, typed: &str) -> Option<String> {
        self.load();
        let at = match self.at {
            None => {
                self.draft = typed.to_owned();
                self.entries.len()
            }
            Some(at) => at,
        };
        let at = at.checked_sub(1)?;
        self.at = Some(at);
        self.entries.get(at).cloned()
    }

    /// ↓: the next newer command, then the typed text; `None` when not
    /// walking the history.
    pub fn next(&mut self) -> Option<String> {
        let at = self.at? + 1;
        if at >= self.entries.len() {
            self.at = None;
            return Some(std::mem::take(&mut self.draft));
        }
        self.at = Some(at);
        self.entries.get(at).cloned()
    }

    /// Keeps each command's newest run only, and at most [`KEEP`].
    fn dedup(&mut self) {
        let mut seen = std::collections::HashSet::new();
        let mut kept: Vec<String> = self
            .entries
            .drain(..)
            .rev()
            .filter(|e| seen.insert(e.clone()))
            .take(KEEP)
            .collect();
        kept.reverse();
        self.entries = kept;
    }
}

/// The commands of a zsh (plain or extended `: <time>:<secs>;cmd`) or
/// bash history file, oldest first; a line ending in `\\` continues.
#[must_use]
pub fn parse(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current: Option<String> = None;
    for line in text.lines() {
        let line = match current.take() {
            Some(mut open) => {
                open.push('\n');
                open.push_str(line);
                open
            }
            None => strip_extended(line).to_owned(),
        };
        if let Some(open) = line.strip_suffix('\\') {
            current = Some(open.to_owned());
            continue;
        }
        let line = line.trim();
        if !line.is_empty() && !line.starts_with('#') {
            out.push(line.to_owned());
        }
    }
    out
}

/// `: 1700000000:0;git status` → `git status`.
fn strip_extended(line: &str) -> &str {
    line.strip_prefix(": ")
        .and_then(|rest| rest.split_once(';'))
        .filter(|(stamp, _)| stamp.chars().all(|c| c.is_ascii_digit() || c == ':'))
        .map_or(line, |(_, command)| command)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn history(entries: &[&str]) -> History {
        History {
            entries: entries.iter().map(|e| (*e).to_owned()).collect(),
            loaded: true,
            ..History::default()
        }
    }

    #[test]
    fn walks_back_and_forward_and_restores_the_draft() {
        let mut h = history(&["ls", "git status", "cargo test"]);
        assert_eq!(h.previous("car").as_deref(), Some("cargo test"));
        assert_eq!(h.previous("").as_deref(), Some("git status"));
        assert_eq!(h.previous("").as_deref(), Some("ls"));
        assert_eq!(h.previous(""), None, "the oldest");
        assert_eq!(h.next().as_deref(), Some("git status"));
        assert_eq!(h.next().as_deref(), Some("cargo test"));
        assert_eq!(h.next().as_deref(), Some("car"), "the draft");
        assert_eq!(h.next(), None, "not walking");
    }

    #[test]
    fn a_run_command_is_the_newest_once() {
        let mut h = history(&["ls", "git status"]);
        h.push("ls");
        h.push("  ");
        assert_eq!(h.previous("").as_deref(), Some("ls"));
        assert_eq!(h.previous("").as_deref(), Some("git status"));
        assert_eq!(h.previous(""), None);
    }

    #[test]
    fn parses_zsh_and_bash_files() {
        let text = ": 1700000000:0;git status\n: 1700000001:3;echo a \\\nb\nls -la\n#1700\n\n";
        assert_eq!(parse(text), vec!["git status", "echo a \nb", "ls -la"]);
    }
}
