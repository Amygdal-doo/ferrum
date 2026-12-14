//! The terminal and editor Ferrum's own "Open in terminal" / "Open in
//! editor" buttons use (Settings › Default Apps, kept in
//! `~/.ferrum/default-apps.json`). FerrumTerm and FerrumIDE are opened by
//! `ferrum_ui::project`; this builds the command for the others.

use std::ffi::OsString;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::handlers::Platform;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TerminalChoice {
    #[default]
    FerrumTerm,
    Ghostty,
    #[serde(rename = "iterm")]
    ITerm,
    Terminal,
    Warp,
}

impl TerminalChoice {
    pub const ALL: [Self; 5] = [
        Self::FerrumTerm,
        Self::Ghostty,
        Self::ITerm,
        Self::Terminal,
        Self::Warp,
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::FerrumTerm => "FerrumTerm",
            Self::Ghostty => "Ghostty",
            Self::ITerm => "iTerm",
            Self::Terminal => "Terminal",
            Self::Warp => "Warp",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EditorChoice {
    #[default]
    #[serde(rename = "ferrumide")]
    FerrumIde,
    #[serde(rename = "vscode")]
    VsCode,
    Zed,
    Cursor,
}

impl EditorChoice {
    pub const ALL: [Self; 4] = [Self::FerrumIde, Self::VsCode, Self::Zed, Self::Cursor];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::FerrumIde => "FerrumIDE",
            Self::VsCode => "VS Code",
            Self::Zed => "Zed",
            Self::Cursor => "Cursor",
        }
    }
}

/// A program and its arguments.
pub type Command = (String, Vec<OsString>);

fn open_a(app: &str, path: &Path) -> Command {
    (
        "open".to_owned(),
        vec!["-a".into(), app.into(), path.as_os_str().to_owned()],
    )
}

/// How to open `folder` in `choice`; `None` for FerrumTerm (Ferrum opens
/// it itself) and for terminals the platform doesn't have.
#[must_use]
pub fn terminal_command(
    choice: TerminalChoice,
    folder: &Path,
    platform: Platform,
) -> Option<Command> {
    let dir = || {
        let mut arg = OsString::from("--working-directory=");
        arg.push(folder.as_os_str());
        arg
    };
    match (choice, platform) {
        (TerminalChoice::FerrumTerm, _) => None,
        (TerminalChoice::Ghostty, Platform::MacOs) => Some(open_a("Ghostty", folder)),
        (TerminalChoice::ITerm, Platform::MacOs) => Some(open_a("iTerm", folder)),
        (TerminalChoice::Terminal, Platform::MacOs) => Some(open_a("Terminal", folder)),
        (TerminalChoice::Warp, Platform::MacOs) => Some(open_a("Warp", folder)),
        (TerminalChoice::Ghostty, Platform::Linux) => Some(("ghostty".to_owned(), vec![dir()])),
        (TerminalChoice::Warp, Platform::Linux) => Some(("warp-terminal".to_owned(), vec![])),
        (TerminalChoice::Terminal, Platform::Linux) => {
            Some(("x-terminal-emulator".to_owned(), vec![]))
        }
        (TerminalChoice::Terminal, Platform::Windows) => Some((
            "wt.exe".to_owned(),
            vec!["-d".into(), folder.as_os_str().to_owned()],
        )),
        _ => None,
    }
}

/// How to open `file` (at a 1-based `line`) in `choice`; `None` for
/// FerrumIDE (Ferrum opens it itself). Editors' command-line tools take
/// the line (`code -g file:12`); on macOS without them `open -a` opens
/// the file (without the line).
#[must_use]
pub fn editor_command(
    choice: EditorChoice,
    file: &Path,
    line: Option<u32>,
    platform: Platform,
    has_cli: impl Fn(&str) -> bool,
) -> Option<Command> {
    let (cli, mac_app, goto) = match choice {
        EditorChoice::FerrumIde => return None,
        EditorChoice::VsCode => ("code", "Visual Studio Code", true),
        EditorChoice::Zed => ("zed", "Zed", false),
        EditorChoice::Cursor => ("cursor", "Cursor", true),
    };
    if has_cli(cli) {
        let mut target = file.as_os_str().to_owned();
        if let Some(line) = line {
            target.push(format!(":{line}"));
        }
        let mut args = Vec::new();
        if goto && line.is_some() {
            args.push("-g".into());
        }
        args.push(target);
        return Some((cli.to_owned(), args));
    }
    (platform == Platform::MacOs).then(|| open_a(mac_app, file))
}

/// Whether `program` is on `PATH`.
#[must_use]
pub fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path)
            .any(|dir| dir.join(program).is_file() || dir.join(format!("{program}.exe")).is_file())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminals_open_the_folder() {
        let folder = Path::new("/p/app");
        assert_eq!(
            terminal_command(TerminalChoice::FerrumTerm, folder, Platform::MacOs),
            None
        );
        assert_eq!(
            terminal_command(TerminalChoice::Ghostty, folder, Platform::MacOs),
            Some((
                "open".to_owned(),
                vec!["-a".into(), "Ghostty".into(), "/p/app".into()]
            ))
        );
        assert_eq!(
            terminal_command(TerminalChoice::Ghostty, folder, Platform::Linux),
            Some((
                "ghostty".to_owned(),
                vec!["--working-directory=/p/app".into()]
            ))
        );
        assert_eq!(
            terminal_command(TerminalChoice::ITerm, folder, Platform::Linux),
            None
        );
    }

    #[test]
    fn editors_get_the_line_through_their_cli() {
        let file = Path::new("/p/src/main.rs");
        let code = editor_command(EditorChoice::VsCode, file, Some(4), Platform::MacOs, |_| {
            true
        });
        assert_eq!(
            code,
            Some((
                "code".to_owned(),
                vec!["-g".into(), "/p/src/main.rs:4".into()]
            ))
        );
        let zed = editor_command(EditorChoice::Zed, file, Some(4), Platform::Linux, |_| true);
        assert_eq!(
            zed,
            Some(("zed".to_owned(), vec!["/p/src/main.rs:4".into()]))
        );
        let no_cli = editor_command(EditorChoice::Cursor, file, Some(4), Platform::MacOs, |_| {
            false
        });
        assert_eq!(
            no_cli,
            Some((
                "open".to_owned(),
                vec!["-a".into(), "Cursor".into(), "/p/src/main.rs".into()]
            ))
        );
        assert_eq!(
            editor_command(EditorChoice::Cursor, file, None, Platform::Linux, |_| false),
            None
        );
        assert_eq!(
            editor_command(EditorChoice::FerrumIde, file, None, Platform::MacOs, |_| {
                true
            }),
            None
        );
    }

    #[test]
    fn choices_serialize_to_short_names() {
        assert_eq!(
            serde_json::to_string(&TerminalChoice::ITerm).expect("json"),
            "\"iterm\""
        );
        assert_eq!(
            serde_json::to_string(&EditorChoice::VsCode).expect("json"),
            "\"vscode\""
        );
        assert_eq!(
            serde_json::to_string(&EditorChoice::FerrumIde).expect("json"),
            "\"ferrumide\""
        );
    }
}
