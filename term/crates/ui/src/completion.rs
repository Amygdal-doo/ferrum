//! Tab completions for the command editor, as in Warp: the word before the
//! caret completed from the folders and files it names (only folders after
//! `cd`), or from the commands on `PATH` when it is the first word. Names
//! that start with what was typed come first, then those that contain it.

use std::path::{Path, PathBuf};

/// Most completions listed.
const MAX_ITEMS: usize = 60;
/// Commands taking folders only.
const DIRECTORY_COMMANDS: [&str; 4] = ["cd", "pushd", "rmdir", "z"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Directory,
    File,
    Command,
}

impl Kind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Kind::Directory => "Directory",
            Kind::File => "File",
            Kind::Command => "Command",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Item {
    /// As listed: `src/`, `main.rs`, `git`.
    pub name: String,
    /// What replaces the word: `~/AmygdalData/src/`, `my\ file.txt`.
    pub replacement: String,
    pub kind: Kind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Completion {
    /// Byte offset of the word being completed in the text.
    pub start: usize,
    pub items: Vec<Item>,
}

/// The completions for `before` (the text up to the caret) in `cwd`;
/// `None` when nothing fits.
pub(crate) fn complete(before: &str, cwd: &Path) -> Option<Completion> {
    let start = word_start(before);
    let word = &before[start..];
    let first_word = before[..start].trim().is_empty();
    let items = if first_word && !word.contains('/') && !word.is_empty() {
        commands(word)
    } else {
        let command = before.split_whitespace().next().unwrap_or("");
        let dirs_only = !first_word && DIRECTORY_COMMANDS.contains(&command);
        paths(word, cwd, dirs_only)
    };
    (!items.is_empty()).then_some(Completion { start, items })
}

/// Where the word before the end of `text` starts (spaces escaped with
/// `\` belong to it).
fn word_start(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut i = bytes.len();
    while i > 0 {
        let c = bytes[i - 1];
        if c.is_ascii_whitespace() && !(i >= 2 && bytes[i - 2] == b'\\') {
            break;
        }
        i -= 1;
    }
    i
}

fn unescape(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    let mut chars = word.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn escape(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        if c.is_whitespace() || "'\"()&;|<>$`!*?[]{}#".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// How well `name` fits `typed`: 0 starts with it, 1 contains it (case
/// ignored), `None` neither.
fn rank(name: &str, typed: &str) -> Option<u8> {
    if typed.is_empty() {
        return Some(0);
    }
    let (name, typed) = (name.to_lowercase(), typed.to_lowercase());
    if name.starts_with(&typed) {
        Some(0)
    } else if name.contains(&typed) {
        Some(1)
    } else {
        None
    }
}

fn sorted(mut ranked: Vec<(u8, Item)>) -> Vec<Item> {
    // `amygdal/` before `amygdal-brain/`.
    let key = |i: &Item| i.name.trim_end_matches('/').to_lowercase();
    ranked.sort_by(|(ra, a), (rb, b)| ra.cmp(rb).then_with(|| key(a).cmp(&key(b))));
    ranked.dedup_by(|(_, a), (_, b)| a.name == b.name);
    ranked
        .into_iter()
        .take(MAX_ITEMS)
        .map(|(_, item)| item)
        .collect()
}

/// Folders (and files unless `dirs_only`) completing `word`.
fn paths(word: &str, cwd: &Path, dirs_only: bool) -> Vec<Item> {
    let (dir_part, typed) = match word.rfind('/') {
        Some(i) => (&word[..=i], &word[i + 1..]),
        None => ("", word),
    };
    let typed = unescape(typed);
    let dir = resolve_dir(&unescape(dir_part), cwd);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut ranked = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') && !typed.starts_with('.') {
            continue;
        }
        let Some(rank) = rank(&name, &typed) else {
            continue;
        };
        // Follows links: a link to a folder is a folder.
        let is_dir = entry.path().is_dir();
        if dirs_only && !is_dir {
            continue;
        }
        let shown = if is_dir {
            format!("{name}/")
        } else {
            name.clone()
        };
        ranked.push((
            rank,
            Item {
                replacement: format!("{dir_part}{}", escape(&shown)),
                name: shown,
                kind: if is_dir { Kind::Directory } else { Kind::File },
            },
        ));
    }
    sorted(ranked)
}

/// `dir` (as typed: `~/a/`, `/etc/`, `src/`, empty) as a folder.
fn resolve_dir(dir: &str, cwd: &Path) -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if dir == "~/" || dir == "~" {
        return home.unwrap_or_default();
    }
    if let Some(rest) = dir.strip_prefix("~/")
        && let Some(home) = home
    {
        return home.join(rest);
    }
    if dir.is_empty() {
        return cwd.to_path_buf();
    }
    let path = Path::new(dir);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    }
}

/// Programs on `PATH` completing `word`.
fn commands(word: &str) -> Vec<Item> {
    let Some(path) = std::env::var_os("PATH") else {
        return Vec::new();
    };
    let mut ranked = Vec::new();
    for dir in std::env::split_paths(&path) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            // Commands by their start only: a "contains" match among
            // thousands of programs is noise.
            if rank(&name, word) != Some(0) || !is_executable(&entry.path()) {
                continue;
            }
            ranked.push((
                0,
                Item {
                    replacement: escape(&name),
                    name,
                    kind: Kind::Command,
                },
            ));
        }
    }
    sorted(ranked)
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> PathBuf {
        // One folder per call: tests run in parallel and each removes its own.
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("ferrum-completion-{}-{n}", std::process::id()));
        for dir in [
            "amygdal",
            "amygdal-brain",
            "e-sim-amygdal-app",
            "my dir",
            "other",
        ] {
            std::fs::create_dir_all(root.join(dir)).expect("dir");
        }
        std::fs::write(root.join("amygdal.txt"), "").expect("file");
        std::fs::write(root.join(".hidden"), "").expect("file");
        root
    }

    fn names(c: Option<Completion>) -> Vec<String> {
        c.map(|c| c.items.into_iter().map(|i| i.name).collect())
            .unwrap_or_default()
    }

    #[test]
    fn cd_lists_folders_starting_with_the_word_first() {
        let root = tree();
        let c = complete("cd amy", &root);
        assert_eq!(c.as_ref().map(|c| c.start), Some(3));
        assert_eq!(
            names(c),
            ["amygdal/", "amygdal-brain/", "e-sim-amygdal-app/"]
        );
        // Files too after other commands; hidden ones only when asked.
        assert_eq!(
            names(complete("cat amy", &root)),
            [
                "amygdal/",
                "amygdal-brain/",
                "amygdal.txt",
                "e-sim-amygdal-app/"
            ]
        );
        assert_eq!(names(complete("cat .h", &root)), [".hidden"]);
        assert!(!names(complete("ls ", &root)).contains(&".hidden".to_owned()));
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn nested_and_escaped_paths() {
        let root = tree();
        std::fs::create_dir_all(root.join("my dir/inner")).expect("dir");
        let c = complete("cd my", &root).expect("completions");
        assert_eq!(c.items[0].replacement, "my\\ dir/");
        let c = complete("cd my\\ dir/in", &root).expect("completions");
        assert_eq!(c.start, 3);
        assert_eq!(c.items[0].replacement, "my\\ dir/inner/");
        assert_eq!(complete("cd nothing-like-this", &root), None);
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn the_first_word_completes_commands() {
        let c = complete("ls", Path::new("/")).expect("ls is on PATH");
        assert!(
            c.items
                .iter()
                .any(|i| i.name == "ls" && i.kind == Kind::Command)
        );
        assert!(c.items.iter().all(|i| i.name.starts_with("ls")));
    }
}
