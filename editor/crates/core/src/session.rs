//! Session restore: the last folder, pane layout, open tabs and cursors,
//! stored as JSON (normally `~/.ferrum/editor/session.json`). With hot
//! exit, unsaved buffers are kept beside it as backup files
//! (`~/.ferrum/editor/backups/`) that tabs refer to by name.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::tool_layout::ToolLayout;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub folder: Option<PathBuf>,
    pub layout: PaneLayout,
    /// Index of the focused pane in depth-first order.
    pub active_pane: usize,
    pub tree_visible: bool,
    pub tree_width: f32,
    /// Tool pane layout (Git, Agent, Term… docks) per project folder, keyed
    /// by [`tools_key`].
    pub tools: BTreeMap<String, ToolLayout>,
    /// The active profile; `None` (or one that no longer exists) is
    /// Default. Profiles are app-wide, so every window writes the same.
    pub profile: Option<String>,
    /// The multi-root workspace file the window had open, if any.
    pub workspace_file: Option<PathBuf>,
    /// Every root folder of the window (`folder` is the first), so a
    /// multi-root window without a workspace file comes back whole.
    pub roots: Vec<PathBuf>,
    /// The window's folder was on another machine: restoring connects
    /// again and opens it there (`folder` and `roots` are then empty).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote: Option<RemoteFolder>,
    /// Remote folders opened lately, newest first (the welcome list and
    /// the host picker offer them).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub recent_remote: Vec<RemoteFolder>,
}

/// The machine a remote folder is on.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RemoteTarget {
    /// An `~/.ssh/config` alias or `user@host`.
    Ssh { host: String },
    /// The dev container of a local folder (its devcontainer.json).
    Container { local_folder: PathBuf },
}

impl RemoteTarget {
    /// "SSH: box", "Container: api".
    pub fn label(&self) -> String {
        match self {
            Self::Ssh { host } => format!("SSH: {host}"),
            Self::Container { local_folder } => format!(
                "Container: {}",
                local_folder.file_name().map_or_else(
                    || local_folder.display().to_string(),
                    |n| { n.to_string_lossy().to_string() }
                )
            ),
        }
    }
}

/// A folder on another machine.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RemoteFolder {
    pub target: RemoteTarget,
    /// The folder's path on that machine.
    pub path: PathBuf,
}

/// How many remote folders [`Session::recent_remote`] keeps.
pub const RECENT_REMOTE: usize = 10;

/// Puts `folder` first in `recent` (once), keeping at most
/// [`RECENT_REMOTE`].
pub fn push_recent_remote(recent: &mut Vec<RemoteFolder>, folder: RemoteFolder) {
    recent.retain(|f| *f != folder);
    recent.insert(0, folder);
    recent.truncate(RECENT_REMOTE);
}

/// The [`Session::tools`] key of a project folder (`""` without one).
pub fn tools_key(folder: Option<&Path>) -> String {
    folder
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_default()
}

impl Session {
    /// Whether any tab carries unsaved contents from a hot exit.
    pub fn has_backups(&self) -> bool {
        self.layout
            .panes()
            .iter()
            .any(|p| p.tabs.iter().any(|t| t.backup.is_some()))
    }

    /// Forgets the backups (after they were restored), keeping the tabs
    /// that have a file.
    pub fn drop_backups(&mut self) {
        for pane in self.layout.panes_mut() {
            pane.tabs.retain(|t| !t.is_untitled());
            for tab in &mut pane.tabs {
                tab.backup = None;
            }
            pane.active = pane.active.min(pane.tabs.len().saturating_sub(1));
        }
    }
}

impl Default for Session {
    fn default() -> Self {
        Self {
            folder: None,
            layout: PaneLayout::default(),
            active_pane: 0,
            tree_visible: true,
            tree_width: 240.,
            tools: BTreeMap::new(),
            profile: None,
            workspace_file: None,
            roots: Vec::new(),
            remote: None,
            recent_remote: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SplitAxis {
    /// Children side by side, left to right ("split right").
    #[default]
    Horizontal,
    /// Children stacked top to bottom ("split down").
    Vertical,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PaneLayout {
    Pane(PaneSession),
    Split {
        #[serde(default)]
        axis: SplitAxis,
        #[serde(default)]
        children: Vec<PaneLayout>,
    },
}

impl Default for PaneLayout {
    fn default() -> Self {
        Self::Pane(PaneSession::default())
    }
}

impl PaneLayout {
    /// Panes in depth-first order (the order `active_pane` indexes).
    pub fn panes(&self) -> Vec<&PaneSession> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }

    /// [`Self::panes`], mutable.
    pub fn panes_mut(&mut self) -> Vec<&mut PaneSession> {
        let mut out = Vec::new();
        self.collect_mut(&mut out);
        out
    }

    fn collect_mut<'a>(&'a mut self, out: &mut Vec<&'a mut PaneSession>) {
        match self {
            Self::Pane(pane) => out.push(pane),
            Self::Split { children, .. } => {
                for child in children {
                    child.collect_mut(out);
                }
            }
        }
    }

    fn collect<'a>(&'a self, out: &mut Vec<&'a PaneSession>) {
        match self {
            Self::Pane(pane) => out.push(pane),
            Self::Split { children, .. } => {
                for child in children {
                    child.collect(out);
                }
            }
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaneSession {
    pub tabs: Vec<TabSession>,
    pub active: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TabSession {
    pub path: PathBuf,
    /// 0-based cursor line.
    pub line: usize,
    /// 0-based cursor column (bytes within the line).
    pub column: usize,
    /// First visible line.
    pub scroll_line: usize,
    /// Hot exit: the backup file (in the backups folder) holding unsaved
    /// contents. An untitled buffer has an empty `path`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup: Option<String>,
}

impl TabSession {
    /// An untitled buffer (only kept with a backup).
    pub fn is_untitled(&self) -> bool {
        self.path.as_os_str().is_empty()
    }
}

/// Whether `name` is a plain backup file name (no folders), so a session
/// file can never point a restore outside the backups folder.
fn valid_backup_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
        && !name.starts_with('.')
}

/// Writes unsaved contents as backup `name` in `dir`.
pub fn write_backup(dir: &Path, name: &str, text: &str) -> io::Result<()> {
    if !valid_backup_name(name) {
        return Err(io::Error::other(format!("bad backup name `{name}`")));
    }
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join(name), text)
}

/// Reads backup `name` from `dir`.
pub fn read_backup(dir: &Path, name: &str) -> Option<String> {
    valid_backup_name(name)
        .then(|| std::fs::read_to_string(dir.join(name)).ok())
        .flatten()
}

/// Removes every backup in `dir`.
pub fn clear_backups(dir: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(dir) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Reads a session; any error (missing file, bad JSON) gives the default.
pub fn load(path: &Path) -> Session {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Writes atomically: a temp file next to `path`, then a rename.
pub fn save(path: &Path, session: &Session) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(session).map_err(io::Error::other)?;
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    let temp = PathBuf::from(temp);
    std::fs::write(&temp, json)?;
    std::fs::rename(&temp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Session {
        let tab = |path: &str, line| TabSession {
            path: PathBuf::from(path),
            line,
            column: 3,
            scroll_line: 1,
            backup: None,
        };
        Session {
            folder: Some(PathBuf::from("/project")),
            layout: PaneLayout::Split {
                axis: SplitAxis::Horizontal,
                children: vec![
                    PaneLayout::Pane(PaneSession {
                        tabs: vec![tab("/project/a.rs", 10), tab("/project/b.rs", 0)],
                        active: 1,
                    }),
                    PaneLayout::Split {
                        axis: SplitAxis::Vertical,
                        children: vec![
                            PaneLayout::Pane(PaneSession::default()),
                            PaneLayout::Pane(PaneSession {
                                tabs: vec![tab("/project/c.md", 4)],
                                active: 0,
                            }),
                        ],
                    },
                ],
            },
            active_pane: 2,
            tree_visible: false,
            tree_width: 300.,
            tools: BTreeMap::from([(tools_key(Some(Path::new("/project"))), {
                let mut tools = ToolLayout::default();
                tools.set_open(crate::tool_layout::ToolKind::Term, true);
                tools
            })]),
            profile: Some("Work".into()),
            workspace_file: Some(PathBuf::from("/project/app.ferrum-workspace")),
            roots: vec![PathBuf::from("/project"), PathBuf::from("/shared")],
            remote: None,
            recent_remote: vec![RemoteFolder {
                target: RemoteTarget::Ssh { host: "box".into() },
                path: PathBuf::from("/home/me/api"),
            }],
        }
    }

    #[test]
    fn remote_folders_round_trip_and_stay_recent() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("session.json");
        let folder = |host: &str, path: &str| RemoteFolder {
            target: RemoteTarget::Ssh { host: host.into() },
            path: PathBuf::from(path),
        };
        let container = RemoteFolder {
            target: RemoteTarget::Container {
                local_folder: PathBuf::from("/code/api"),
            },
            path: PathBuf::from("/workspaces/api"),
        };
        let mut session = Session {
            remote: Some(container.clone()),
            ..Session::default()
        };
        for i in 0..12 {
            push_recent_remote(&mut session.recent_remote, folder("box", &format!("/p{i}")));
        }
        push_recent_remote(&mut session.recent_remote, folder("box", "/p5"));
        assert_eq!(session.recent_remote.len(), RECENT_REMOTE);
        assert_eq!(session.recent_remote[0], folder("box", "/p5"));
        assert_eq!(
            session
                .recent_remote
                .iter()
                .filter(|f| f.path == Path::new("/p5"))
                .count(),
            1
        );
        save(&path, &session).expect("save");
        assert_eq!(load(&path), session);
        assert_eq!(container.target.label(), "Container: api");
        assert_eq!(folder("me@box", "/").target.label(), "SSH: me@box");
    }

    #[test]
    fn round_trip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("nested/session.json");
        let session = sample();
        save(&path, &session).expect("save");
        assert_eq!(load(&path), session);
        assert!(!dir.path().join("nested/session.json.tmp").exists());
    }

    #[test]
    fn panes_in_depth_first_order() {
        let session = sample();
        let panes = session.layout.panes();
        assert_eq!(panes.len(), 3);
        assert_eq!(panes[0].tabs.len(), 2);
        assert!(panes[1].tabs.is_empty());
        assert_eq!(panes[2].tabs[0].path, PathBuf::from("/project/c.md"));
    }

    #[test]
    fn missing_or_corrupt_gives_default() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert_eq!(load(&dir.path().join("none.json")), Session::default());
        let bad = dir.path().join("bad.json");
        std::fs::write(&bad, "{not json").expect("write");
        assert_eq!(load(&bad), Session::default());
        assert!(Session::default().tree_visible);
    }

    #[test]
    fn missing_fields_use_defaults() {
        let session: Session =
            serde_json::from_str(r#"{"folder":"/x","future_field":1}"#).expect("parse");
        assert_eq!(session.folder, Some(PathBuf::from("/x")));
        assert_eq!(session.tree_width, 240.);
        assert_eq!(session.layout, PaneLayout::default());
        assert_eq!(session.profile, None);
        assert_eq!(session.workspace_file, None);
        assert!(session.roots.is_empty());
        let layout: PaneLayout =
            serde_json::from_str(r#"{"type":"pane","tabs":[{"path":"/a"}]}"#).expect("parse");
        assert_eq!(layout.panes()[0].tabs[0].line, 0);
    }

    #[test]
    fn backups_round_trip_and_drop() {
        let dir = tempfile::tempdir().expect("tempdir");
        let backups = dir.path().join("backups");
        write_backup(&backups, "0.txt", "unsaved").expect("write");
        assert_eq!(read_backup(&backups, "0.txt").as_deref(), Some("unsaved"));
        assert!(read_backup(&backups, "../session.json").is_none());
        assert!(write_backup(&backups, "../x", "no").is_err());
        assert!(read_backup(&backups, "missing.txt").is_none());

        let mut session = sample();
        assert!(!session.has_backups());
        let untitled = TabSession {
            backup: Some("0.txt".into()),
            ..TabSession::default()
        };
        assert!(untitled.is_untitled());
        if let Some(pane) = session.layout.panes_mut().first_mut() {
            pane.tabs[0].backup = Some("1.txt".into());
            pane.tabs.push(untitled);
            pane.active = 2;
        }
        let path = dir.path().join("session.json");
        save(&path, &session).expect("save");
        let mut loaded = load(&path);
        assert_eq!(loaded, session);
        assert!(loaded.has_backups());
        loaded.drop_backups();
        assert!(!loaded.has_backups());
        let panes = loaded.layout.panes();
        assert_eq!(panes[0].tabs.len(), 2);
        assert_eq!(panes[0].active, 1);
        // Tabs without a backup are written without the key.
        let json = std::fs::read_to_string(&path).expect("read");
        assert_eq!(json.matches("\"backup\"").count(), 2);

        clear_backups(&backups).expect("clear");
        assert!(!backups.exists());
        clear_backups(&backups).expect("clear again");
    }
}
