//! Shared by the integration tests: a fake command runner and a fake
//! server-binary directory.

#![allow(dead_code)]

use std::path::Path;
use std::sync::{Arc, Mutex};

use ferrumeditor_remote::runner::{Invocation, Output, Runner};
use ferrumeditor_remote::{Platform, ServerBinaries};

type Script = dyn Fn(&Invocation) -> Output + Send + Sync;

/// Records every command and answers with `script`; starts nothing.
#[derive(Clone)]
pub struct FakeRunner {
    pub calls: Arc<Mutex<Vec<Invocation>>>,
    script: Arc<Script>,
}

impl FakeRunner {
    pub fn new(script: impl Fn(&Invocation) -> Output + Send + Sync + 'static) -> Self {
        Self {
            calls: Arc::default(),
            script: Arc::new(script),
        }
    }

    pub fn calls(&self) -> Vec<Invocation> {
        self.calls.lock().expect("calls").clone()
    }
}

impl Runner for FakeRunner {
    fn run(&self, invocation: &Invocation) -> std::io::Result<Output> {
        self.calls.lock().expect("calls").push(invocation.clone());
        Ok((self.script)(invocation))
    }
}

/// The last argument (the remote command / script).
pub fn last_arg(invocation: &Invocation) -> &str {
    invocation.args.last().map_or("", String::as_str)
}

pub fn is_probe(invocation: &Invocation) -> bool {
    invocation.args.iter().any(|a| a.contains("uname -sm"))
}

pub fn is_upload(invocation: &Invocation) -> bool {
    invocation.args.iter().any(|a| a.contains("cat > \"$t\""))
}

/// A server-binary directory with one fake build for `platform`.
pub fn binaries(dir: &Path, platform: Platform, bytes: &[u8]) -> ServerBinaries {
    std::fs::write(dir.join(platform.file_name()), bytes).expect("write binary");
    ServerBinaries::new(dir)
}
