//! Processes the client started, by id. `wait` polls (`try_wait`) so a
//! `kill` from another request thread is never stuck behind it.

use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ferrumeditor_host::{ExitStatus, LocalProcess, Process as _};
use ferrumeditor_remote_proto::ProcessId;

use crate::lock;

const POLL: Duration = Duration::from_millis(10);

type Shared = Arc<Mutex<LocalProcess>>;

#[derive(Default)]
pub(crate) struct Processes {
    next: AtomicU64,
    map: Mutex<HashMap<ProcessId, Shared>>,
}

impl Processes {
    pub(crate) fn insert(&self, process: LocalProcess) -> ProcessId {
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        lock(&self.map).insert(id, Arc::new(Mutex::new(process)));
        id
    }

    fn get(&self, id: ProcessId) -> io::Result<Shared> {
        lock(&self.map)
            .get(&id)
            .cloned()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, format!("no process {id}")))
    }

    pub(crate) fn kill(&self, id: ProcessId) -> io::Result<()> {
        lock(&*self.get(id)?).kill()
    }

    /// Blocks until the process ends (or the connection closes).
    pub(crate) fn wait(&self, id: ProcessId, closing: &AtomicBool) -> io::Result<ExitStatus> {
        let process = self.get(id)?;
        loop {
            if let Some(status) = lock(&process).try_wait()? {
                return Ok(status);
            }
            if closing.load(Ordering::SeqCst) {
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            std::thread::sleep(POLL);
        }
    }

    /// Forgets the process; it keeps running and is reaped when it ends.
    pub(crate) fn release(&self, id: ProcessId) {
        if let Some(process) = lock(&self.map).remove(&id) {
            std::thread::spawn(move || {
                while matches!(lock(&process).try_wait(), Ok(None)) {
                    std::thread::sleep(POLL * 10);
                }
            });
        }
    }

    /// The connection closed: nothing it started outlives it.
    pub(crate) fn kill_all(&self) {
        for (_, process) in lock(&self.map).drain() {
            let mut process = lock(&process);
            if matches!(process.try_wait(), Ok(None)) {
                process.kill().ok();
                process.wait().ok();
            }
        }
    }
}
