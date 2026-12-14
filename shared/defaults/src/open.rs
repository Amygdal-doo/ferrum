//! Routing what the system asks an app to open (Finder's Open With, a
//! double-click, a drop on the Dock icon, an `ssh://` link, `%U` from a
//! `.desktop` entry): which item it is, and what each app does with it.
//! Pure functions; the apps carry the actions out.

use std::path::{Path, PathBuf};

use crate::table::{self, DocType};

/// One thing to open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opened {
    File(PathBuf),
    Folder(PathBuf),
    /// A non-file URL (`ssh://host`).
    Url(String),
}

impl Opened {
    /// The path of a file or folder.
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        match self {
            Opened::File(p) | Opened::Folder(p) => Some(p),
            Opened::Url(_) => None,
        }
    }
}

/// Decodes `%xx` escapes (as in `file://` URLs).
#[must_use]
pub fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = text.get(i + 1..i + 3)
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The scheme of `text` if it is a URL (`ssh` of `ssh://h`). A Windows
/// drive (`C:\`) is not a scheme.
fn scheme_of(text: &str) -> Option<&str> {
    let (scheme, _) = text.split_once(':')?;
    let valid = scheme.len() > 1
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    valid.then_some(scheme)
}

/// What `raw` (a URL from the system or a command-line argument) is.
/// `is_dir` tells folders from files; relative paths are taken from `cwd`.
pub fn parse(raw: &str, cwd: &Path, is_dir: impl Fn(&Path) -> bool) -> Option<Opened> {
    let raw = raw.trim();
    if raw.is_empty() || raw.starts_with('-') {
        return None;
    }
    let path = match scheme_of(raw) {
        Some(scheme) if scheme.eq_ignore_ascii_case("file") => {
            let rest = &raw[scheme.len() + 1..];
            let rest = rest.strip_prefix("//").unwrap_or(rest);
            let rest = rest.strip_prefix("localhost").unwrap_or(rest);
            let rest = rest.split(['?', '#']).next().unwrap_or(rest);
            PathBuf::from(percent_decode(rest))
        }
        Some(_) => return Some(Opened::Url(raw.to_owned())),
        None => cwd.join(raw),
    };
    Some(if is_dir(&path) {
        Opened::Folder(path)
    } else {
        Opened::File(path)
    })
}

/// [`parse`] against the real file system, from the current directory.
#[must_use]
pub fn parse_all(raw: &[String]) -> Vec<Opened> {
    let cwd = std::env::current_dir().unwrap_or_default();
    raw.iter()
        .filter_map(|r| parse(r, &cwd, Path::is_dir))
        .collect()
}

/// The document type of `app_id` a file belongs to, by extension (and
/// `.env` / `.env.local` for FerrumVariables).
#[must_use]
pub fn doc_for(app_id: &str, file: &Path) -> Option<&'static DocType> {
    let app = table::for_app(app_id)?;
    let name = file.file_name()?.to_string_lossy().to_lowercase();
    if app_id == "env" && (name == ".env" || name.starts_with(".env.")) {
        return app.docs.iter().find(|d| d.id == "dotenv");
    }
    let ext = file.extension()?.to_string_lossy().to_lowercase();
    app.docs
        .iter()
        .find(|d| d.settable && d.extensions().any(|e| e == ext))
}

/// Quotes `text` for a POSIX shell.
#[must_use]
pub fn shell_quote(text: &str) -> String {
    if !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-+=:,@%".contains(c))
    {
        return text.to_owned();
    }
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// What FerrumTerm does with an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TermAction {
    /// A new tab in the folder.
    NewTab(PathBuf),
    /// Run a command line in a new tab, in `cwd`.
    Run { command: String, cwd: PathBuf },
}

/// The interpreter for a script that isn't executable, by extension.
fn interpreter(file: &Path) -> Option<&'static str> {
    let ext = file.extension()?.to_string_lossy().to_lowercase();
    Some(match ext.as_str() {
        "sh" | "command" | "tool" => "sh",
        "bash" => "bash",
        "zsh" => "zsh",
        "csh" => "csh",
        "fish" => "fish",
        _ => return None,
    })
}

/// `ssh [-p port] [user@]host` for an `ssh://[user@]host[:port]` URL;
/// `None` for anything else or characters a shell would act on.
#[must_use]
pub fn ssh_command(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("ssh://")
        .or_else(|| url.strip_prefix("SSH://"))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = percent_decode(authority);
    let (user, host_port) = match authority.rsplit_once('@') {
        Some((user, host)) => (Some(user), host),
        None => (None, authority.as_str()),
    };
    // `[::1]:22`, `host:22`, `host`.
    let (host, port) = if let Some(v6) = host_port.strip_prefix('[') {
        let (host, after) = v6.split_once(']')?;
        (host, after.strip_prefix(':'))
    } else {
        match host_port.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (host_port, None),
        }
    };
    let safe = |s: &str| {
        !s.is_empty()
            && !s.starts_with('-')
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'))
    };
    if !safe(host) || user.is_some_and(|u| !safe(u)) {
        return None;
    }
    let mut command = String::from("ssh");
    if let Some(port) = port.filter(|p| !p.is_empty()) {
        port.parse::<u16>().ok()?;
        command.push_str(&format!(" -p {port}"));
    }
    command.push(' ');
    if let Some(user) = user {
        command.push_str(user);
        command.push('@');
    }
    command.push_str(host);
    Some(command)
}

/// What FerrumTerm does with `opened`: folders open a tab, scripts and
/// executables run in a tab in their folder, `ssh://` links connect.
pub fn term_action(opened: &Opened, is_executable: impl Fn(&Path) -> bool) -> Option<TermAction> {
    match opened {
        Opened::Folder(dir) => Some(TermAction::NewTab(dir.clone())),
        Opened::File(file) => {
            let cwd = file.parent().map(Path::to_path_buf).unwrap_or_default();
            let quoted = shell_quote(&file.to_string_lossy());
            let command = if is_executable(file) {
                quoted
            } else {
                format!("{} {quoted}", interpreter(file)?)
            };
            Some(TermAction::Run { command, cwd })
        }
        Opened::Url(url) => ssh_command(url).map(|command| TermAction::Run {
            command,
            cwd: PathBuf::new(),
        }),
    }
}

/// What FerrumGIT opens for `opened`: the folder, or the repository a
/// patch file is in.
#[must_use]
pub fn git_repo(opened: &Opened) -> Option<PathBuf> {
    match opened {
        Opened::Folder(dir) => Some(dir.clone()),
        Opened::File(file) if doc_for("git", file).is_some() => {
            file.parent().map(Path::to_path_buf)
        }
        _ => None,
    }
}

/// Whether `path` is executable (Unix permissions; never on Windows).
#[must_use]
pub fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}
