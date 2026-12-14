//! One request against this machine.

use std::collections::{HashMap, HashSet};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Weak, mpsc};

use ferrumeditor_host::search::{search_local, walker};
use ferrumeditor_host::{Fs, Host, LocalFs, LocalHost, Process as _};
use ferrumeditor_remote_proto::{ChannelId, Request, Response, ServerMsg};

use crate::{Server, lock};

/// Bytes read from a process pipe per frame.
const CHUNK: usize = 32 * 1024;

pub(crate) fn handle(
    server: &Arc<Server>,
    req: Request,
    cancel: Option<Arc<AtomicBool>>,
    stdin: Option<mpsc::Receiver<Vec<u8>>>,
) -> io::Result<Response> {
    let fs = LocalFs;
    Ok(match req {
        Request::Read { path } => Response::Bytes(fs.read(&path)?),
        Request::WriteAtomic { path, bytes } => unit(fs.write_atomic(&path, &bytes))?,
        Request::Metadata { path } => Response::Metadata(fs.metadata(&path)?),
        Request::Canonicalize { path } => Response::Path(fs.canonicalize(&path)?),
        Request::ReadDir { dir } => Response::Entries(fs.read_dir(&dir)?),
        Request::CreateFile { path } => unit(fs.create_file(&path))?,
        Request::CreateDir { path } => unit(fs.create_dir(&path))?,
        Request::Rename { from, to } => unit(fs.rename(&from, &to))?,
        Request::Trash { path } => unit(fs.trash(&path))?,
        Request::ListFiles { root, limit } => Response::Paths(fs.list_files(&root, limit)),
        Request::SearchFiles { root } => Response::Paths(search_files(&root)),
        Request::Search {
            root,
            query,
            limits,
            only,
            buffers,
        } => {
            let only: Option<HashSet<PathBuf>> = only.map(|o| o.into_iter().collect());
            let allow = |rel: &Path| only.as_ref().is_none_or(|o| o.contains(rel));
            let buffers: HashMap<PathBuf, String> = buffers.into_iter().collect();
            let cancel = cancel.unwrap_or_default();
            Response::Search(search_local(
                &root, &query, &limits, &cancel, &allow, &buffers,
            ))
        }
        Request::Watch {
            watch,
            path,
            recursive,
        } => {
            let weak: Weak<Server> = Arc::downgrade(server);
            let handle = fs.watch(
                &path,
                recursive,
                Box::new(move |paths| {
                    if let Some(server) = weak.upgrade() {
                        server.send(&ServerMsg::Changed { watch, paths }).ok();
                    }
                }),
            )?;
            lock(&server.watches).insert(watch, handle);
            Response::Unit
        }
        Request::Unwatch { watch } => {
            lock(&server.watches).remove(&watch);
            Response::Unit
        }
        Request::Spawn { spec } => spawn(server, &spec, stdin)?,
        Request::Kill { process } => unit(server.processes.kill(process))?,
        Request::Wait { process } => {
            Response::Exited(server.processes.wait(process, &server.closing)?)
        }
        Request::Release { process } => {
            server.processes.release(process);
            Response::Unit
        }
        Request::LoginEnv => Response::Env(LocalHost.login_env()),
        Request::Tunnel { channel, target } => {
            let incoming = stdin.ok_or_else(|| io::Error::other("tunnel channel missing"))?;
            crate::tunnel::open(server, channel, &target, incoming)?;
            Response::Unit
        }
    })
}

fn unit(result: io::Result<()>) -> io::Result<Response> {
    result.map(|()| Response::Unit)
}

/// Every file `search_local` visits under `root`, relative to it.
fn search_files(root: &Path) -> Vec<PathBuf> {
    walker(root)
        .build()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_some_and(|t| t.is_file()))
        .filter_map(|entry| entry.path().strip_prefix(root).ok().map(Path::to_path_buf))
        .collect()
}

fn spawn(
    server: &Arc<Server>,
    spec: &ferrumeditor_remote_proto::WireSpec,
    stdin_rx: Option<mpsc::Receiver<Vec<u8>>>,
) -> io::Result<Response> {
    let mut process = match LocalHost.spawn_local(&spec.to_spec()) {
        Ok(process) => process,
        Err(error) => {
            if let Some(channel) = spec.stdin {
                lock(&server.stdins).remove(&channel);
            }
            return Err(error);
        }
    };
    if let (Some(rx), Some(mut pipe)) = (stdin_rx, process.take_stdin()) {
        std::thread::spawn(move || {
            for bytes in rx {
                if pipe.write_all(&bytes).and_then(|()| pipe.flush()).is_err() {
                    break;
                }
            }
        });
    }
    for (channel, pipe) in [
        (spec.stdout, process.take_stdout()),
        (spec.stderr, process.take_stderr()),
    ] {
        if let (Some(channel), Some(pipe)) = (channel, pipe) {
            pump(server.clone(), channel, pipe);
        }
    }
    Ok(Response::Spawned {
        process: server.processes.insert(process),
    })
}

/// Copies a process pipe to `channel`, then ends the stream.
fn pump(server: Arc<Server>, channel: ChannelId, mut pipe: Box<dyn Read + Send>) {
    std::thread::spawn(move || {
        let mut buf = vec![0u8; CHUNK];
        loop {
            match pipe.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if server.send_stream(channel, &buf[..n]).is_err() {
                        return;
                    }
                }
            }
        }
        server.send_stream(channel, &[]).ok();
    });
}
