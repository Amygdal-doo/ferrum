//! What a running extension's store holds: its grants, the WASI context
//! (files only: the project and its work folder; no sockets), the memory
//! limit and the messages it sent.

use wasmtime::component::ResourceTable;
use wasmtime::{StoreLimits, StoreLimitsBuilder};
use wasmtime_wasi::{DirPerms, FilePerms, WasiCtx, WasiCtxBuilder, WasiView};

use crate::imports::Grants;

/// Where the project and the work folder appear inside the sandbox.
pub const WORKTREE_MOUNT: &str = "/worktree";
pub const WORK_MOUNT: &str = "/work";

/// Lines the extension logged and messages for the user, collected while
/// it runs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Messages {
    pub logs: Vec<String>,
    pub notifications: Vec<String>,
}

/// More than this many of either is dropped (a looping extension).
const MAX_MESSAGES: usize = 1000;

impl Messages {
    pub(crate) fn push_log(&mut self, line: String) {
        if self.logs.len() < MAX_MESSAGES {
            self.logs.push(line);
        }
    }

    pub(crate) fn push_notification(&mut self, message: String) {
        if self.notifications.len() < MAX_MESSAGES {
            self.notifications.push(message);
        }
    }
}

pub struct State {
    pub(crate) grants: Grants,
    pub(crate) messages: Messages,
    pub(crate) limits: StoreLimits,
    wasi: WasiCtx,
    table: ResourceTable,
}

impl State {
    pub(crate) fn new(grants: Grants, memory: usize) -> anyhow::Result<Self> {
        let mut wasi = WasiCtxBuilder::new();
        wasi.allow_tcp(false)
            .allow_udp(false)
            .allow_ip_name_lookup(false);
        if let Some(root) = &grants.worktree {
            if grants.granted.can_write_worktree() {
                wasi.preopened_dir(root, WORKTREE_MOUNT, DirPerms::all(), FilePerms::all())?;
            } else if grants.granted.can_read_worktree() {
                wasi.preopened_dir(root, WORKTREE_MOUNT, DirPerms::READ, FilePerms::READ)?;
            }
        }
        std::fs::create_dir_all(&grants.work_dir)?;
        wasi.preopened_dir(
            &grants.work_dir,
            WORK_MOUNT,
            DirPerms::all(),
            FilePerms::all(),
        )?;
        Ok(Self {
            grants,
            messages: Messages::default(),
            limits: StoreLimitsBuilder::new()
                .memory_size(memory)
                .instances(16)
                .tables(64)
                .memories(16)
                .build(),
            wasi: wasi.build(),
            table: ResourceTable::new(),
        })
    }
}

impl WasiView for State {
    fn ctx(&mut self) -> &mut WasiCtx {
        &mut self.wasi
    }

    fn table(&mut self) -> &mut ResourceTable {
        &mut self.table
    }
}
