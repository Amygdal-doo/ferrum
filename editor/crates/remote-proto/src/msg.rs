//! The control messages (channel 0): one typed request per `Fs` / `Host`
//! operation, its response, watch events and the handshake.

use std::collections::HashMap;
use std::io;
use std::path::PathBuf;

use ferrumeditor_host::{
    DirEntryInfo, ExitStatus, FindError, Metadata, ProcessSpec, ProjectSearchResult, SearchLimits,
    SearchQuery, StdioMode,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::{ChannelId, ProcessId, RemoteError, RequestId, WatchId};

/// The first message each way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    /// [`crate::REVISION`] of the sender.
    pub revision: u32,
    /// The sender's crate version, for messages.
    pub version: String,
    /// `std::env::consts::OS` / `ARCH` of the sender.
    pub os: String,
    pub arch: String,
}

impl Hello {
    /// This build's hello.
    pub fn current() -> Self {
        Self {
            revision: crate::REVISION,
            version: env!("CARGO_PKG_VERSION").to_string(),
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
        }
    }
}

/// [`ProcessSpec`] on the wire: strings instead of `OsString`s (non-UTF-8
/// arguments are converted lossily) and, per stream, the channel its bytes
/// travel on (`None` = not piped).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireSpec {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(String, String)>,
    pub stdin: Option<ChannelId>,
    pub stdout: Option<ChannelId>,
    pub stderr: Option<ChannelId>,
}

impl WireSpec {
    /// `channel` is called once for every piped stream, in stdin, stdout,
    /// stderr order.
    pub fn new(spec: &ProcessSpec, mut channel: impl FnMut() -> ChannelId) -> Self {
        let mut pipe = |mode: StdioMode| (mode == StdioMode::Piped).then(&mut channel);
        let stdin = pipe(spec.stdin);
        let stdout = pipe(spec.stdout);
        let stderr = pipe(spec.stderr);
        let text = |s: &std::ffi::OsStr| s.to_string_lossy().into_owned();
        Self {
            program: text(&spec.program),
            args: spec.args.iter().map(|a| text(a)).collect(),
            cwd: spec.cwd.clone(),
            env: spec.env.iter().map(|(k, v)| (text(k), text(v))).collect(),
            stdin,
            stdout,
            stderr,
        }
    }

    pub fn to_spec(&self) -> ProcessSpec {
        let mode = |channel: Option<ChannelId>| {
            if channel.is_some() {
                StdioMode::Piped
            } else {
                StdioMode::Null
            }
        };
        let mut spec = ProcessSpec::new(&self.program)
            .args(&self.args)
            .stdin(mode(self.stdin))
            .stdout(mode(self.stdout))
            .stderr(mode(self.stderr));
        if let Some(cwd) = &self.cwd {
            spec = spec.cwd(cwd);
        }
        for (key, value) in &self.env {
            spec = spec.env(key, value);
        }
        spec
    }
}

/// One operation. Paths are the server's own absolute paths.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// → [`Response::Bytes`]
    Read {
        path: PathBuf,
    },
    /// → [`Response::Unit`]
    WriteAtomic {
        path: PathBuf,
        #[serde(with = "crate::b64")]
        bytes: Vec<u8>,
    },
    /// → [`Response::Metadata`]
    Metadata {
        path: PathBuf,
    },
    /// → [`Response::Path`]
    Canonicalize {
        path: PathBuf,
    },
    /// → [`Response::Entries`]
    ReadDir {
        dir: PathBuf,
    },
    CreateFile {
        path: PathBuf,
    },
    CreateDir {
        path: PathBuf,
    },
    Rename {
        from: PathBuf,
        to: PathBuf,
    },
    Trash {
        path: PathBuf,
    },
    /// `Fs::list_files` → [`Response::Paths`]
    ListFiles {
        root: PathBuf,
        limit: usize,
    },
    /// Every file find in files would visit under `root`, relative to it
    /// → [`Response::Paths`]. The client applies its file mask to these.
    SearchFiles {
        root: PathBuf,
    },
    /// → [`Response::Search`]; stopped early by [`ClientMsg::Cancel`].
    Search {
        root: PathBuf,
        query: SearchQuery,
        limits: SearchLimits,
        /// Only these files (relative to `root`); `None` = all of them.
        only: Option<Vec<PathBuf>>,
        /// Absolute path → text read instead of the file on disk.
        buffers: Vec<(PathBuf, String)>,
    },
    /// Starts sending [`ServerMsg::Changed`] for `watch` → [`Response::Unit`].
    Watch {
        watch: WatchId,
        path: PathBuf,
        recursive: bool,
    },
    Unwatch {
        watch: WatchId,
    },
    /// → [`Response::Spawned`]. Output arrives on the spec's channels.
    Spawn {
        spec: WireSpec,
    },
    Kill {
        process: ProcessId,
    },
    /// → [`Response::Exited`] once the process ends.
    Wait {
        process: ProcessId,
    },
    /// The client dropped the process without waiting: the server reaps it.
    Release {
        process: ProcessId,
    },
    /// `Host::login_env` → [`Response::Env`]
    LoginEnv,
    /// Connects `target` on the server's side → [`Response::Unit`]; then
    /// `channel` carries its bytes both ways (an empty frame ends a
    /// direction).
    Tunnel {
        channel: ChannelId,
        target: TunnelTarget,
    },
}

/// What a [`Request::Tunnel`] reaches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "to", rename_all = "snake_case")]
pub enum TunnelTarget {
    /// The server's embedded FerrumTerm server (its client protocol).
    Terminal,
    /// A TCP port as seen from the server (port forwarding).
    Tcp { host: String, port: u16 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum Response {
    Unit,
    Bytes(#[serde(with = "crate::b64")] Vec<u8>),
    Metadata(Metadata),
    Path(PathBuf),
    Entries(Vec<DirEntryInfo>),
    Paths(Vec<PathBuf>),
    Search(Result<ProjectSearchResult, FindError>),
    Spawned { process: ProcessId },
    Exited(ExitStatus),
    Env(HashMap<String, String>),
}

/// Client → server on channel 0.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ClientMsg {
    Hello(Hello),
    Request {
        id: RequestId,
        req: Request,
    },
    /// Stops a running search; its (partial) result is still sent.
    Cancel {
        id: RequestId,
    },
}

/// Server → client on channel 0.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ServerMsg {
    Hello(Hello),
    Response {
        id: RequestId,
        result: Result<Response, RemoteError>,
    },
    /// Paths changed under a watch.
    Changed {
        watch: WatchId,
        paths: Vec<PathBuf>,
    },
}

/// JSON body of a control frame.
pub fn encode_control<T: Serialize>(msg: &T) -> io::Result<Vec<u8>> {
    serde_json::to_vec(msg).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Parses a control frame's body.
pub fn decode_control<T: DeserializeOwned>(body: &[u8]) -> io::Result<T> {
    serde_json::from_slice(body).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("malformed message: {e}"),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RemoteErrorKind;
    use std::time::{Duration, SystemTime};

    fn round_trip<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(msg: T) {
        let body = encode_control(&msg).expect("encode");
        assert_eq!(decode_control::<T>(&body).expect("decode"), msg);
    }

    #[test]
    fn messages_round_trip() {
        round_trip(ClientMsg::Hello(Hello::current()));
        round_trip(ClientMsg::Request {
            id: 3,
            req: Request::WriteAtomic {
                path: "/p/a.txt".into(),
                bytes: vec![0, 159, 146, 150],
            },
        });
        round_trip(ClientMsg::Request {
            id: 4,
            req: Request::Search {
                root: "/p".into(),
                query: SearchQuery::plain("x").regex(true),
                limits: SearchLimits::default(),
                only: Some(vec!["src/a.rs".into()]),
                buffers: vec![("/p/src/a.rs".into(), "x".into())],
            },
        });
        round_trip(ClientMsg::Cancel { id: 4 });
        round_trip(ClientMsg::Request {
            id: 5,
            req: Request::Tunnel {
                channel: 7,
                target: TunnelTarget::Tcp {
                    host: "db".into(),
                    port: 5432,
                },
            },
        });
        round_trip(ClientMsg::Request {
            id: 6,
            req: Request::Tunnel {
                channel: 8,
                target: TunnelTarget::Terminal,
            },
        });
        round_trip(ServerMsg::Response {
            id: 1,
            result: Ok(Response::Metadata(Metadata {
                is_dir: false,
                is_file: true,
                len: 5,
                modified: Some(SystemTime::UNIX_EPOCH + Duration::new(1_700_000_000, 123)),
            })),
        });
        round_trip(ServerMsg::Response {
            id: 2,
            result: Ok(Response::Search(Err(FindError::InvalidRegex("(".into())))),
        });
        round_trip(ServerMsg::Response {
            id: 2,
            result: Err(RemoteError {
                kind: RemoteErrorKind::NotFound,
                message: "gone".into(),
            }),
        });
        round_trip(ServerMsg::Changed {
            watch: 9,
            paths: vec!["/p/x".into()],
        });
        round_trip(ServerMsg::Response {
            id: 5,
            result: Ok(Response::Unit),
        });
    }

    #[test]
    fn bytes_travel_as_base64() {
        let body = encode_control(&Response::Bytes(b"hi".to_vec())).expect("encode");
        assert_eq!(
            String::from_utf8(body).expect("utf-8"),
            r#"{"kind":"bytes","value":"aGk="}"#
        );
    }

    #[test]
    fn specs_keep_their_pipes() {
        let spec = ProcessSpec::new("/bin/sh")
            .args(["-c", "true"])
            .cwd("/tmp")
            .env("A", "1")
            .stderr(StdioMode::Null);
        let mut next = 10;
        let wire = WireSpec::new(&spec, || {
            next += 1;
            next
        });
        assert_eq!(
            (wire.stdin, wire.stdout, wire.stderr),
            (Some(11), Some(12), None)
        );
        assert_eq!(wire.to_spec(), spec);
    }
}
