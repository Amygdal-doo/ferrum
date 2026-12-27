//! Requests, responses and events.
//!
//! Targets are strings resolved by the server: an id (`s1`, `w2`, `b3`) or a
//! session name / window name / block label. `None` targets mean "the
//! caller's own block" (`FTERM_BLOCK`) when the CLI fills them in, else the
//! most recently focused block.

use crate::frame::Frame;
use crate::ids::{BlockId, SessionId, WindowId};
use crate::status::ProgramStatus;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    #[default]
    Right,
    Down,
    Left,
    Up,
}

impl Direction {
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "right" | "r" | "h" | "horizontal" => Some(Self::Right),
            "down" | "d" | "v" | "vertical" => Some(Self::Down),
            "left" | "l" => Some(Self::Left),
            "up" | "u" => Some(Self::Up),
            _ => None,
        }
    }
}

/// Split axis of a layout node: `Row` = side by side, `Column` = stacked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    Row,
    Column,
}

/// Binary split tree of blocks within a window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    Block(BlockId),
    Split {
        axis: Axis,
        ratio: f32,
        a: Box<Layout>,
        b: Box<Layout>,
    },
}

/// A block's rectangle in cells within its window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub cols: u16,
    pub rows: u16,
}

impl Layout {
    #[must_use]
    pub fn blocks(&self) -> Vec<BlockId> {
        match self {
            Self::Block(b) => vec![*b],
            Self::Split { a, b, .. } => {
                let mut v = a.blocks();
                v.extend(b.blocks());
                v
            }
        }
    }

    /// Cell rectangles for every block in a `cols`×`rows` area. One cell is
    /// reserved for the divider between the halves of each split.
    #[must_use]
    pub fn rects(&self, area: Rect) -> Vec<(BlockId, Rect)> {
        let mut out = Vec::new();
        self.collect(area, &mut out);
        out
    }

    fn collect(&self, r: Rect, out: &mut Vec<(BlockId, Rect)>) {
        match self {
            Self::Block(b) => out.push((*b, r)),
            Self::Split { axis, ratio, a, b } => {
                let total = match axis {
                    Axis::Row => r.cols,
                    Axis::Column => r.rows,
                };
                let usable = total.saturating_sub(1).max(2);
                let first = ((f32::from(usable) * ratio.clamp(0.05, 0.95)).round() as u16)
                    .clamp(1, usable - 1);
                let second = usable - first;
                let (ra, rb) = match axis {
                    Axis::Row => (
                        Rect { cols: first, ..r },
                        Rect {
                            x: r.x + first + 1,
                            cols: second,
                            ..r
                        },
                    ),
                    Axis::Column => (
                        Rect { rows: first, ..r },
                        Rect {
                            y: r.y + first + 1,
                            rows: second,
                            ..r
                        },
                    ),
                };
                a.collect(ra, out);
                b.collect(rb, out);
            }
        }
    }
}

/// How to start a block's process.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Spawn {
    /// Empty = the user's login shell.
    pub command: Vec<String>,
    pub cwd: Option<String>,
    pub label: Option<String>,
    /// Keep the block (showing its final screen) after the process exits.
    pub keep_open: bool,
    pub env: Vec<(String, String)>,
    /// Scrollback lines (`None`: the server's default). Older servers
    /// ignore it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scrollback: Option<u32>,
}

/// Keyboard / paste input for a block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Input {
    /// Literal text typed as-is.
    Text(String),
    /// A key spec: `Enter`, `Tab`, `Escape`, `Up`, `C-c`, `M-f`, `S-Tab`, `F5`…
    Key(String),
    /// Pasted text (wrapped in bracketed-paste markers when the program asked for it).
    Paste(String),
    /// Raw bytes (base64 not needed: only valid UTF-8 is sent by clients).
    Raw(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AwakeMode {
    /// Keep the machine awake while any block reports `working`.
    #[default]
    Auto,
    Always,
    Never,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    Hello {
        client: String,
        token: Option<String>,
        protocol: u32,
        /// The client's release version ([`crate::build_version`]); absent
        /// from older clients.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<String>,
        /// The [`crate::SERVER_REVISION`] the client was built with.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<u32>,
    },
    ServerInfo,
    List,
    NewSession {
        name: Option<String>,
        spawn: Spawn,
    },
    NewWindow {
        session: Option<String>,
        name: Option<String>,
        spawn: Spawn,
    },
    Split {
        target: Option<String>,
        dir: Direction,
        ratio: Option<f32>,
        spawn: Spawn,
        focus: bool,
    },
    Input {
        target: Option<String>,
        input: Vec<Input>,
    },
    Capture {
        target: Option<String>,
        scrollback: bool,
        /// Join rows that the terminal soft-wrapped into one line (server
        /// revision 4; older servers ignore it and return the rows as shown).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        unwrapped: bool,
    },
    /// The pane's shell commands still in its scrollback or on its screen
    /// (shell integration); answered with [`Response::Commands`].
    Commands {
        target: Option<String>,
    },
    /// The output of the command numbered `command` ([`CommandInfo::id`]),
    /// as text. (Not `id`: that names the request.)
    CommandOutput {
        target: Option<String>,
        command: u64,
    },
    /// Search the screen and scrollback for `query` (plain text, or a regex
    /// with `regex`); answered with [`Response::Found`]. Server revision 3.
    Find {
        target: Option<String>,
        query: String,
        #[serde(default)]
        case_sensitive: bool,
        #[serde(default)]
        regex: bool,
    },
    Inspect {
        target: String,
    },
    /// Size of a window's content area in cells (from the client showing it).
    Resize {
        target: String,
        cols: u16,
        rows: u16,
    },
    Focus {
        target: String,
    },
    /// Close a block, window or session. With `keep` its programs run on
    /// for a while, so [`Request::Reopen`] can bring it back (server
    /// revision 5; older servers end them at once).
    Close {
        target: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        keep: bool,
    },
    /// Put back the most recently closed (with `keep`) block, window or
    /// session; answered with [`Response::Created`] naming what is shown.
    /// Server revision 5.
    Reopen,
    Rename {
        target: String,
        name: String,
    },
    /// Scroll the viewport: positive = into history; `None` = back to bottom.
    Scroll {
        target: Option<String>,
        lines: Option<i32>,
    },
    SetStatus {
        target: Option<String>,
        status: Option<ProgramStatus>,
    },
    /// Stream frames for these blocks (replaces any previous subscription).
    Subscribe {
        blocks: Vec<BlockId>,
    },
    /// Stream structural / status events.
    Watch,
    /// Wait until the block exits, or (with `status`) until it reports one of these states.
    Wait {
        target: Option<String>,
        status: Vec<crate::ProgramState>,
        timeout_ms: Option<u64>,
    },
    SetAwake {
        mode: AwakeMode,
    },
    /// A session's shared context: notes any of its blocks (and their
    /// agents) can add and read. Adds `add`, or with `clear` empties it,
    /// then answers with the notes as [`Response::Text`], one per line.
    /// `session` is any target in it (default: the last focused session).
    /// Server revision 4.
    Context {
        session: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        add: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        clear: bool,
    },
    /// Start an SSH port forward as a server-owned child process
    /// (`command` is the full `ssh -N …` argv, built by the client).
    ForwardStart {
        host: String,
        spec: crate::ForwardSpec,
        command: Vec<String>,
        /// Extra environment (e.g. `SSH_AUTH_SOCK`, so ssh-agent keys work).
        #[serde(default)]
        env: Vec<(String, String)>,
    },
    /// Stop a forward (`host/L8080`), or clear a failed one.
    ForwardStop {
        key: String,
    },
    ForwardList,
    Shutdown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlockInfo {
    pub id: BlockId,
    pub label: Option<String>,
    pub title: String,
    pub command: Vec<String>,
    pub cwd: Option<String>,
    pub pid: Option<u32>,
    pub cols: u16,
    pub rows: u16,
    pub status: Option<ProgramStatus>,
    /// Exit code once the process has exited (block kept open).
    pub exited: Option<i32>,
    /// Coding agent in the foreground (`claude`, `codex`…), as the server
    /// sees it: the started program or the terminal's foreground process.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The program in the terminal's foreground (`vim`, `cargo`), when it
    /// is not the shell. Servers before 0.29 never set it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
}

/// A shell command of a pane (shell integration, OSC 133). Lines count
/// from the oldest scrollback line, as in [`FindMatch`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandInfo {
    pub id: u64,
    /// Its first line (the prompt's).
    pub line: u32,
    /// Where its output starts, once it has output.
    pub output_line: Option<u32>,
    pub end_line: u32,
    /// The command line, when the shell sent it.
    pub command: String,
    pub exit: Option<i32>,
    pub running: bool,
}

/// A match of [`Request::Find`]. Lines count from the oldest scrollback
/// line (0), so row `r` of a [`Frame`] is line `history - display_offset + r`.
/// Columns are cells; the end is exclusive, and a match across a wrapped
/// line ends on a later line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FindMatch {
    pub line: u32,
    pub col: u16,
    pub end_line: u32,
    pub end_col: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowInfo {
    pub id: WindowId,
    pub name: String,
    pub layout: Layout,
    pub focused: BlockId,
    pub zoomed: bool,
    pub cols: u16,
    pub rows: u16,
    pub blocks: Vec<BlockInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub id: SessionId,
    pub name: String,
    pub created_ms: u64,
    pub active_window: WindowId,
    pub windows: Vec<WindowInfo>,
}

impl SessionInfo {
    /// Most urgent program status in the session (blocked > error > working > done > idle).
    #[must_use]
    pub fn summary_status(&self) -> Option<crate::ProgramState> {
        use crate::ProgramState::*;
        let rank = |s: crate::ProgramState| match s {
            Blocked => 5,
            Error => 4,
            Working => 3,
            Done => 2,
            Idle => 1,
        };
        self.windows
            .iter()
            .flat_map(|w| &w.blocks)
            .filter_map(|b| b.status.as_ref().map(|s| s.state))
            .max_by_key(|s| rank(*s))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServerInfo {
    /// Release version of the server's build ([`crate::build_version`]).
    /// Servers before 0.12 sent the crate version (`0.1.0`) here.
    pub version: String,
    /// The server's [`crate::SERVER_REVISION`]; 0 from servers that predate it.
    #[serde(default)]
    pub revision: u32,
    pub protocol: u32,
    pub pid: u32,
    pub started_ms: u64,
    pub socket: String,
    pub listeners: Vec<String>,
    pub sessions: usize,
    pub blocks: usize,
    pub clients: usize,
    pub awake_mode: AwakeMode,
    /// A keep-awake assertion is currently held.
    pub awake: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Inspected {
    Session(SessionInfo),
    Window(WindowInfo),
    Block(BlockInfo),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Ok,
    Welcome {
        info: ServerInfo,
    },
    Info {
        info: ServerInfo,
    },
    Sessions {
        sessions: Vec<SessionInfo>,
    },
    Created {
        session: SessionId,
        window: WindowId,
        block: BlockId,
    },
    Text {
        text: String,
    },
    /// The pane's commands, oldest first.
    Commands {
        commands: Vec<CommandInfo>,
    },
    /// `Find`'s matches, oldest first; `truncated` when there were more.
    Found {
        matches: Vec<FindMatch>,
        truncated: bool,
    },
    Inspected {
        item: Inspected,
    },
    /// `Wait` finished: exit code, or the status that matched.
    Waited {
        exit: Option<i32>,
        status: Option<ProgramStatus>,
    },
    Forwards {
        forwards: Vec<crate::ForwardInfo>,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    Frame {
        block: BlockId,
        frame: Frame,
    },
    /// Sessions, windows, layouts, names or focus changed; re-`List`.
    Changed,
    Status {
        block: BlockId,
        status: Option<ProgramStatus>,
    },
    Exited {
        block: BlockId,
        code: i32,
    },
    Bell {
        block: BlockId,
    },
    /// A port forward started, stopped or failed; re-`ForwardList`.
    Forwards,
    /// The server is shutting down.
    Bye,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClientMsg {
    pub id: u64,
    #[serde(flatten)]
    pub req: Request,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerMsg {
    Reply { id: u64, res: Response },
    Event(Event),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_rects_reserve_divider() {
        let l = Layout::Split {
            axis: Axis::Row,
            ratio: 0.5,
            a: Box::new(Layout::Block(BlockId(1))),
            b: Box::new(Layout::Split {
                axis: Axis::Column,
                ratio: 0.5,
                a: Box::new(Layout::Block(BlockId(2))),
                b: Box::new(Layout::Block(BlockId(3))),
            }),
        };
        let r = l.rects(Rect {
            x: 0,
            y: 0,
            cols: 81,
            rows: 25,
        });
        assert_eq!(
            r[0],
            (
                BlockId(1),
                Rect {
                    x: 0,
                    y: 0,
                    cols: 40,
                    rows: 25
                }
            )
        );
        assert_eq!(
            r[1],
            (
                BlockId(2),
                Rect {
                    x: 41,
                    y: 0,
                    cols: 40,
                    rows: 12
                }
            )
        );
        assert_eq!(
            r[2],
            (
                BlockId(3),
                Rect {
                    x: 41,
                    y: 13,
                    cols: 40,
                    rows: 12
                }
            )
        );
        assert_eq!(l.blocks(), vec![BlockId(1), BlockId(2), BlockId(3)]);
    }

    #[test]
    fn messages_round_trip_as_json() {
        let m = ClientMsg {
            id: 3,
            req: Request::Input {
                target: Some("b2".into()),
                input: vec![Input::Text("ls".into()), Input::Key("Enter".into())],
            },
        };
        let json = serde_json::to_string(&m).expect("json");
        assert!(json.contains(r#""op":"input""#), "{json}");
        assert_eq!(serde_json::from_str::<ClientMsg>(&json).expect("parse"), m);
        let e = ServerMsg::Event(Event::Exited {
            block: BlockId(2),
            code: 0,
        });
        let json = serde_json::to_string(&e).expect("json");
        assert_eq!(serde_json::from_str::<ServerMsg>(&json).expect("parse"), e);
    }

    /// A pre-0.12 server's `Welcome` (no `revision`, crate version) still
    /// decodes, as revision 0: older than any current client.
    #[test]
    fn welcome_from_an_old_server_decodes_as_revision_zero() {
        let json = r#"{"reply":{"id":1,"res":{"type":"welcome","info":{
            "version":"0.1.0","protocol":2,"pid":7,"started_ms":0,"socket":"/s",
            "listeners":[],"sessions":1,"blocks":2,"clients":1,
            "awake_mode":"auto","awake":false}}}}"#;
        let ServerMsg::Reply {
            res: Response::Welcome { info },
            ..
        } = serde_json::from_str::<ServerMsg>(json).expect("parse")
        else {
            panic!("not a welcome");
        };
        assert_eq!(info.revision, 0);
        assert_eq!(
            crate::version::compare_with_this_build(&info.version, info.revision),
            crate::ServerAge::Older
        );
    }

    /// Old servers ignore the new hello fields; new servers accept old hellos.
    #[test]
    fn hello_is_compatible_both_ways() {
        let old = r#"{"id":1,"op":"hello","client":"fterm","token":null,"protocol":2}"#;
        let msg = serde_json::from_str::<ClientMsg>(old).expect("parse");
        assert_eq!(
            msg.req,
            Request::Hello {
                client: "fterm".into(),
                token: None,
                protocol: 2,
                version: None,
                revision: None,
            }
        );
        let new = ClientMsg {
            id: 1,
            req: Request::Hello {
                client: "fterm".into(),
                token: None,
                protocol: 2,
                version: Some("0.12.0".into()),
                revision: Some(crate::SERVER_REVISION),
            },
        };
        let json = serde_json::to_string(&new).expect("json");
        assert!(json.contains(r#""version":"0.12.0""#), "{json}");
        assert_eq!(
            serde_json::from_str::<ClientMsg>(&json).expect("parse"),
            new
        );
    }
}
