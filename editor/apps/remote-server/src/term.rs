//! Terminals on this machine: FerrumTerm's server runs inside this
//! process (on its own tokio runtime, started by the first terminal) and
//! listens on a socket in a private directory; each terminal tunnel is a
//! connection to it, so the editor's Terminal pane speaks FerrumTerm's
//! own protocol to it. Its sessions end with this process.

use std::io;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use ferrumterm_protocol::AwakeMode;
use ferrumterm_server::ServerConfig;

/// How long the terminal server may take to start.
const START_TIMEOUT: Duration = Duration::from_secs(10);

static SOCKET: OnceLock<Result<PathBuf, String>> = OnceLock::new();

/// The terminal server's socket, starting it on first use.
pub(crate) fn socket() -> io::Result<PathBuf> {
    SOCKET
        .get_or_init(start)
        .clone()
        .map_err(|e| io::Error::other(format!("no terminal server: {e}")))
}

/// A short, private directory for the socket (socket paths are limited to
/// ~104 bytes).
fn dir() -> PathBuf {
    let name = format!("ferrum-remote-term-{}", std::process::id());
    let preferred = std::env::temp_dir().join(&name);
    if preferred.as_os_str().len() < 80 {
        preferred
    } else {
        PathBuf::from("/tmp").join(name)
    }
}

/// Removes the socket's directory (when the server process ends).
pub fn cleanup() {
    if SOCKET.get().is_some_and(Result::is_ok) {
        std::fs::remove_dir_all(dir()).ok();
    }
}

fn start() -> Result<PathBuf, String> {
    use std::os::unix::fs::PermissionsExt;
    let dir = dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
        .map_err(|e| e.to_string())?;
    let socket = dir.join("s");
    let config = ServerConfig {
        state_dir: dir,
        socket: socket.clone(),
        tcp: Vec::new(),
        awake: AwakeMode::Never,
        notify: false,
    };
    let (failed, failure) = std::sync::mpsc::channel::<String>();
    std::thread::Builder::new()
        .name("remote-term".into())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("remote-term")
                .enable_all()
                .build();
            let result = match runtime {
                Ok(runtime) => runtime
                    .block_on(ferrumterm_server::run_until(config, std::future::pending()))
                    .map_err(|e| e.to_string()),
                Err(error) => Err(error.to_string()),
            };
            if let Err(error) = result {
                failed.send(error).ok();
            }
        })
        .map_err(|e| e.to_string())?;
    let deadline = Instant::now() + START_TIMEOUT;
    while Instant::now() < deadline {
        if std::os::unix::net::UnixStream::connect(&socket).is_ok() {
            return Ok(socket);
        }
        if let Ok(error) = failure.try_recv() {
            return Err(error);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Err("it did not start in time".into())
}
