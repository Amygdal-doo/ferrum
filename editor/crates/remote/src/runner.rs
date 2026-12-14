//! Running one external command to completion (`ssh … uname`, `docker
//! inspect …`) behind a trait, so argument lists can be checked against a
//! fake in tests and nothing real is started.

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// One command: program, arguments, extra environment and optional stdin.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Invocation {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, OsString)>,
    pub stdin: Option<Vec<u8>>,
}

impl Invocation {
    pub fn new(program: impl Into<PathBuf>, args: Vec<String>) -> Self {
        Self {
            program: program.into(),
            args,
            ..Self::default()
        }
    }

    /// `program arg …` for messages (not for a shell).
    pub fn display(&self) -> String {
        let mut line = self.program.display().to_string();
        for arg in &self.args {
            line.push(' ');
            line.push_str(arg);
        }
        line
    }
}

/// What a finished command printed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Output {
    pub success: bool,
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Output {
    pub fn ok(stdout: impl Into<Vec<u8>>) -> Self {
        Self {
            success: true,
            code: Some(0),
            stdout: stdout.into(),
            stderr: Vec::new(),
        }
    }

    pub fn failed(code: i32, stderr: impl Into<Vec<u8>>) -> Self {
        Self {
            success: false,
            code: Some(code),
            stdout: Vec::new(),
            stderr: stderr.into(),
        }
    }

    pub fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    /// Stdout on success; otherwise an error carrying `what` and the
    /// command's stderr (ssh and docker explain themselves there).
    pub fn check(self, what: &str) -> io::Result<String> {
        if self.success {
            return Ok(self.stdout_text());
        }
        let stderr = String::from_utf8_lossy(&self.stderr);
        let detail = stderr.trim();
        let code = self
            .code
            .map_or_else(|| "a signal".to_owned(), |c| format!("code {c}"));
        Err(io::Error::other(if detail.is_empty() {
            format!("{what} failed with {code}")
        } else {
            format!("{what} failed with {code}: {detail}")
        }))
    }
}

/// Runs commands to completion.
pub trait Runner: Send + Sync {
    fn run(&self, invocation: &Invocation) -> io::Result<Output>;
}

/// Starts real processes.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemRunner;

impl Runner for SystemRunner {
    fn run(&self, invocation: &Invocation) -> io::Result<Output> {
        let mut command = Command::new(&invocation.program);
        command
            .args(&invocation.args)
            .stdin(if invocation.stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, value) in &invocation.env {
            command.env(key, value);
        }
        let mut child = command.spawn().map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("could not run {}: {e}", invocation.program.display()),
            )
        })?;
        // Fed from a thread: a large upload must not deadlock against the
        // child filling its stdout.
        let feeder = match (child.stdin.take(), invocation.stdin.clone()) {
            (Some(mut stdin), Some(bytes)) => Some(std::thread::spawn(move || {
                stdin.write_all(&bytes).and_then(|()| stdin.flush())
            })),
            _ => None,
        };
        let out = child.wait_with_output()?;
        if let Some(feeder) = feeder {
            // A child that exits early closes the pipe; its status says why.
            feeder.join().ok();
        }
        Ok(Output {
            success: out.status.success(),
            code: out.status.code(),
            stdout: out.stdout,
            stderr: out.stderr,
        })
    }
}
