//! Answering ssh's prompts (unknown host key, password, key passphrase)
//! from the app, as FerrumGIT does with `SSH_ASKPASS`.
//!
//! Each ssh run gets `SSH_ASKPASS=<the app's binary>`,
//! `SSH_ASKPASS_REQUIRE=force` and [`ASKPASS_SOCKET_ENV`] naming a Unix
//! socket in a private temporary directory. ssh runs the binary with the
//! prompt as its argument; [`askpass_main`] (called first thing in the
//! app's `main`) sends the prompt over the socket and prints the answer the
//! app's [`AskpassHandler`] gave, or exits 1 when it gave none. Without
//! askpass (and on Windows, which has no such socket here) ssh runs with
//! `BatchMode=yes` and never waits on a prompt.

use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;

/// Set (to the socket path) when the app binary runs as the helper.
pub const ASKPASS_SOCKET_ENV: &str = "FERRUM_REMOTE_ASKPASS";

/// One prompt from ssh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    pub text: String,
    /// A yes/no question (an unknown host key) rather than a secret.
    pub confirm: bool,
}

impl Prompt {
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let lower = text.to_lowercase();
        let confirm = lower.contains("(yes/no") || lower.contains("continue connecting");
        Self { text, confirm }
    }
}

/// Answers a prompt (`"yes"`, a password), or `None` to refuse. Runs on a
/// background thread while ssh waits.
pub type AskpassHandler = Arc<dyn Fn(&Prompt) -> Option<String> + Send + Sync>;

/// The helper program and who answers it.
#[derive(Clone)]
pub struct Askpass {
    pub program: PathBuf,
    pub handler: AskpassHandler,
}

impl Askpass {
    pub fn new(
        program: impl Into<PathBuf>,
        handler: impl Fn(&Prompt) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            program: program.into(),
            handler: Arc::new(handler),
        }
    }

    /// The running app as the helper.
    pub fn current_exe(
        handler: impl Fn(&Prompt) -> Option<String> + Send + Sync + 'static,
    ) -> io::Result<Self> {
        Ok(Self::new(std::env::current_exe()?, handler))
    }
}

/// Environment for ssh while a session listens.
pub fn env(program: &std::path::Path, socket: &std::path::Path) -> Vec<(String, OsString)> {
    vec![
        ("SSH_ASKPASS".into(), program.as_os_str().to_owned()),
        ("SSH_ASKPASS_REQUIRE".into(), "force".into()),
        // Older OpenSSH only uses askpass when DISPLAY is set.
        (
            "DISPLAY".into(),
            std::env::var_os("DISPLAY").unwrap_or_else(|| ":0".into()),
        ),
        (ASKPASS_SOCKET_ENV.into(), socket.as_os_str().to_owned()),
    ]
}

/// Prompts are at most this long; answers too.
const MAX_LINE: u64 = 16 * 1024;

#[cfg(unix)]
mod imp {
    use super::{Askpass, MAX_LINE, Prompt};
    use std::ffi::OsString;
    use std::io::{self, BufRead, BufReader, Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// A listening socket for one ssh run; stops when dropped.
    pub struct Session {
        dir: tempfile::TempDir,
        stop: Arc<AtomicBool>,
        env: Vec<(String, OsString)>,
    }

    impl Session {
        pub fn start(askpass: &Askpass) -> io::Result<Self> {
            let dir = tempfile::Builder::new()
                .prefix("ferrum-askpass-")
                .tempdir()?;
            let socket = dir.path().join("s");
            let listener = UnixListener::bind(&socket)?;
            let stop = Arc::new(AtomicBool::new(false));
            let flag = stop.clone();
            let handler = askpass.handler.clone();
            std::thread::Builder::new()
                .name("remote-askpass".into())
                .spawn(move || {
                    for stream in listener.incoming() {
                        if flag.load(Ordering::SeqCst) {
                            break;
                        }
                        if let Ok(stream) = stream {
                            answer(stream, &*handler).ok();
                        }
                    }
                })?;
            Ok(Self {
                env: super::env(&askpass.program, &socket),
                dir,
                stop,
            })
        }

        pub fn env(&self) -> &[(String, OsString)] {
            &self.env
        }
    }

    impl Drop for Session {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            // Wakes the accept loop so it sees the flag.
            UnixStream::connect(self.dir.path().join("s")).ok();
        }
    }

    fn answer(stream: UnixStream, handler: &dyn Fn(&Prompt) -> Option<String>) -> io::Result<()> {
        let mut line = String::new();
        BufReader::new((&stream).take(MAX_LINE)).read_line(&mut line)?;
        if line.is_empty() {
            return Ok(());
        }
        if let Some(reply) = handler(&Prompt::new(line.trim_end_matches('\n'))) {
            let mut stream = stream;
            stream.write_all(reply.as_bytes())?;
            stream.write_all(b"\n")?;
        }
        Ok(())
    }

    pub fn ask(socket: &Path, prompt: &str) -> io::Result<Option<String>> {
        let mut stream = UnixStream::connect(socket)?;
        stream.write_all(prompt.replace('\n', " ").as_bytes())?;
        stream.write_all(b"\n")?;
        let mut reply = String::new();
        BufReader::new(stream.take(MAX_LINE)).read_line(&mut reply)?;
        Ok(reply
            .strip_suffix('\n')
            .map(|r| r.strip_suffix('\r').unwrap_or(r).to_owned()))
    }
}

#[cfg(not(unix))]
mod imp {
    use super::Askpass;
    use std::ffi::OsString;
    use std::io;
    use std::path::Path;

    pub struct Session;

    impl Session {
        pub fn start(_askpass: &Askpass) -> io::Result<Self> {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "askpass needs Unix sockets",
            ))
        }

        pub fn env(&self) -> &[(String, OsString)] {
            &[]
        }
    }

    pub fn ask(_socket: &Path, _prompt: &str) -> io::Result<Option<String>> {
        Ok(None)
    }
}

/// A listening socket for one ssh run (see the module docs); stops when
/// dropped. Its `env()` goes to ssh.
pub use imp::Session as AskpassSession;

/// Entry point when the binary runs as `SSH_ASKPASS` for a remote
/// connection. Returns the exit code to use, or `None` for a normal
/// launch. Call first thing in `main`.
pub fn askpass_main() -> Option<i32> {
    let socket = std::env::var_os(ASKPASS_SOCKET_ENV)?;
    let prompt = std::env::args().nth(1).unwrap_or_default();
    match imp::ask(std::path::Path::new(&socket), &prompt) {
        Ok(Some(answer)) => {
            println!("{answer}");
            Some(0)
        }
        Ok(None) => Some(1),
        Err(error) => {
            eprintln!("Ferrum: could not reach the editor for an ssh prompt: {error}");
            Some(1)
        }
    }
}

/// Sends `prompt` to a session's socket (what the helper does), for tests.
pub fn ask(socket: &std::path::Path, prompt: &str) -> io::Result<Option<String>> {
    imp::ask(socket, prompt)
}
