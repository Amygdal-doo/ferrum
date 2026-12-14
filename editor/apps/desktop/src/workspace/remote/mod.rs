//! Remote folders: "Open Remote Folder (SSH)…" picks a host (from
//! `~/.ssh/config`, or typed), connects off the UI thread and asks for the
//! folder; "Reopen in Container" brings the open folder's dev container up
//! and opens its workspace folder there. Either opens in this window when
//! it is empty, else in a new one, with a `RemoteHost` as the workspace's
//! host. The session remembers the folder (restoring connects again) and
//! the recent remote folders, which the empty editor area and the host
//! picker offer.

mod askpass;
mod connect;
mod ports;
mod status;

use std::path::PathBuf;
use std::sync::Arc;

use ferrum_ui::prelude::*;
use ferrumeditor_core::host::Host;
use ferrumeditor_core::session::{self, RemoteFolder, RemoteTarget};
use ferrumeditor_remote::RemoteHost;

pub(crate) use askpass::{AskpassDialog, askpass_handler, init_askpass};
pub(crate) use connect::{AfterConnect, Connected, RemoteConnector};
pub(crate) use status::ConnState;

use super::Workspace;
use crate::picker::{PickerItem, PickerKind};
use crate::registry::CommandRegistry;

/// Lines kept in the connection log.
const LOG_LINES: usize = 500;

pub(super) fn register(r: &mut CommandRegistry) {
    r.register("remote:open-ssh-folder", |w, window, cx| {
        w.open_ssh_host_picker(window, cx)
    });
    r.register("remote:reopen-in-container", |w, window, cx| {
        w.reopen_in_container(window, cx)
    });
    r.register("remote:show-log", |w, window, cx| {
        w.show_remote_log(window, cx)
    });
    r.register("remote:reconnect", |w, _, cx| w.reconnect(None, cx));
    r.register("remote:close-connection", |w, window, cx| {
        w.close_remote(window, cx)
    });
    r.register("remote:forward-port", |w, window, cx| {
        w.forward_port_dialog(window, cx)
    });
}

/// The connection of a window whose folder is on another machine.
pub(crate) struct RemoteSession {
    pub target: RemoteTarget,
    pub host: Arc<RemoteHost>,
    pub state: ConnState,
    /// Looks at the connection once a second (`status.rs`).
    watch: Option<Task<()>>,
    /// The next (or running) reconnect.
    retry: Option<Task<()>>,
    /// Forwarded ports (`ports.rs`); dropping one stops it.
    forwards: Vec<ferrumeditor_remote::Forward>,
}

/// The window's remote state (see the module docs).
#[derive(Default)]
pub(crate) struct Remote {
    pub session: Option<RemoteSession>,
    /// Connection progress and errors ("Remote: Show Log").
    pub log: Vec<String>,
    /// A connection being made.
    connecting: Option<Task<()>>,
    /// Connected over SSH, waiting for the folder to open.
    pending: Option<(RemoteTarget, Connected)>,
}

impl Workspace {
    /// Appends to the connection log.
    pub(crate) fn remote_log(&mut self, line: impl Into<String>) {
        let log = &mut self.remote.log;
        log.push(line.into());
        let excess = log.len().saturating_sub(LOG_LINES);
        log.drain(..excess);
    }

    /// The window's remote target, when its folder is remote.
    pub(crate) fn remote_target(&self) -> Option<&RemoteTarget> {
        self.remote.session.as_ref().map(|s| &s.target)
    }

    /// Nothing open: a remote folder may take this window.
    fn is_empty_window(&self) -> bool {
        self.root.is_none()
            && self.remote.session.is_none()
            && self.panes.iter().all(|p| p.items.is_empty())
    }

    /// The host picker: recent remote folders, then `~/.ssh/config` hosts;
    /// typed text that matches none is a host too (`user@host`).
    fn open_ssh_host_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut items: Vec<PickerItem> = Self::recent_remote(cx)
            .into_iter()
            .enumerate()
            .filter(|(_, f)| matches!(f.target, RemoteTarget::Ssh { .. }))
            .map(|(i, f)| {
                PickerItem::new(
                    format!(
                        "{}:{}",
                        f.target.label().trim_start_matches("SSH: "),
                        f.path.display()
                    ),
                    "Recent",
                    format!("recent:{i}"),
                )
            })
            .collect();
        for (alias, address) in (RemoteConnector::global(cx).hosts)() {
            items.push(PickerItem::new(
                alias.clone(),
                address,
                format!("host:{alias}"),
            ));
        }
        self.location_items = items;
        self.toggle_picker(PickerKind::RemoteHosts, window, cx);
    }

    /// A row of the host picker was confirmed (or text typed).
    pub(super) fn remote_host_payload(
        &mut self,
        payload: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(index) = payload.strip_prefix("recent:") {
            let recent = index
                .parse::<usize>()
                .ok()
                .and_then(|i| Self::recent_remote(cx).into_iter().nth(i));
            if let Some(folder) = recent {
                self.connect_remote(folder.target, AfterConnect::Open(folder.path), window, cx);
            }
            return;
        }
        let host = payload.strip_prefix("host:").unwrap_or(payload).trim();
        if host.is_empty() {
            return;
        }
        let target = RemoteTarget::Ssh {
            host: host.to_string(),
        };
        self.connect_remote(target, AfterConnect::AskFolder, window, cx);
    }

    /// "Reopen in Container": the open folder's devcontainer.json.
    fn reopen_in_container(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.local_only("Reopen in Container", cx) {
            return;
        }
        let Some(root) = self.root.clone() else {
            self.info(
                "Open a folder with a .devcontainer/devcontainer.json first",
                cx,
            );
            return;
        };
        if ferrumeditor_remote::devcontainer::find_config(&root).is_none() {
            self.info(
                format!("{} has no .devcontainer/devcontainer.json", root.display()),
                cx,
            );
            return;
        }
        let target = RemoteTarget::Container { local_folder: root };
        self.connect_remote(target, AfterConnect::Default, window, cx);
    }

    /// Connected over SSH: asks for the folder (the remote home first).
    pub(super) fn ask_remote_folder(
        &mut self,
        target: RemoteTarget,
        connected: Connected,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let home = connected
            .folder
            .clone()
            .unwrap_or_else(|| PathBuf::from("/"));
        self.remote.pending = Some((target, connected));
        self.open_input_dialog(super::dialogs::DialogKind::RemoteFolder, &home, window, cx);
    }

    /// The folder dialog's path was confirmed.
    pub(super) fn submit_remote_folder(
        &mut self,
        path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((target, connected)) = self.remote.pending.take() else {
            return;
        };
        let path = PathBuf::from(path.trim().trim_end_matches('/').to_string());
        let path = if path.as_os_str().is_empty() {
            PathBuf::from("/")
        } else {
            path
        };
        match connected.host.fs().metadata(&path) {
            Ok(meta) if meta.is_dir => {
                self.dialog = None;
                self.attach_remote(target, connected, path, window, cx);
            }
            Ok(_) => {
                self.remote.pending = Some((target, connected));
                self.error(format!("{} is not a folder", path.display()), cx);
            }
            Err(error) => {
                self.remote.pending = Some((target, connected));
                self.error(format!("{}: {error}", path.display()), cx);
            }
        }
    }

    /// The folder dialog was dismissed: the connection is dropped.
    pub(super) fn drop_pending_remote(&mut self) {
        if let Some((_, connected)) = self.remote.pending.take() {
            connected.host.disconnect();
        }
    }

    /// Opens `path` on `connected` in this window when it is empty, else
    /// in a new window.
    pub(super) fn attach_remote(
        &mut self,
        target: RemoteTarget,
        connected: Connected,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_empty_window() {
            self.adopt_remote(target, connected, path, window, cx);
        } else {
            let from = Some(self.window_id);
            crate::windows::open_remote_window(target, connected, path, from, cx);
        }
    }

    /// Makes this window the remote folder's: its host, its root.
    pub(crate) fn adopt_remote(
        &mut self,
        target: RemoteTarget,
        connected: Connected,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let host = connected.host.clone();
        let label = target.label();
        self.remote.session = Some(RemoteSession {
            target: target.clone(),
            host: host.clone(),
            state: ConnState::Connected,
            watch: None,
            retry: None,
            forwards: Vec::new(),
        });
        self.watch_connection(cx);
        // A terminal made for this machine would stay here.
        self.tools.term = None;
        self.set_host(host, window, cx);
        self.set_root(path.clone(), window, cx);
        let path = self.root.clone().unwrap_or(path);
        Self::remember_remote(RemoteFolder { target, path }, cx);
        self.remote_log(format!("Connected to {label}"));
        self.info(format!("Connected to {label}"), cx);
        self.start_forwards(&connected.forward_ports, cx);
    }

    /// Recent remote folders, newest first (from the session file).
    pub(crate) fn recent_remote(cx: &App) -> Vec<RemoteFolder> {
        Self::session_path(cx)
            .map(|path| session::load(&path).recent_remote)
            .unwrap_or_default()
    }

    fn remember_remote(folder: RemoteFolder, cx: &App) {
        let Some(path) = Self::session_path(cx) else {
            return;
        };
        let mut saved = session::load(&path);
        session::push_recent_remote(&mut saved.recent_remote, folder);
        if let Err(error) = session::save(&path, &saved) {
            eprintln!("ferrumeditor: could not save the session: {error}");
        }
    }

    /// "Remote: Show Log": the connection log in a read-only tab.
    fn show_remote_log(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut text = self.remote.log.join("\n");
        if text.is_empty() {
            text = "No remote connection yet.".into();
        }
        text.push('\n');
        let of = crate::editor::SnapshotOf {
            source: PathBuf::from("remote.log"),
            file: PathBuf::new(),
            label: "Remote Log".into(),
        };
        let view = cx.new(|cx| crate::editor::EditorView::snapshot_view(&text, of, window, cx));
        self.add_item(super::PaneItem::Editor(view), window, cx);
    }

    /// Under "No open files": the recent remote folders to reopen.
    pub(super) fn render_recent_remote(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.root.is_some() {
            return None;
        }
        let recent = Self::recent_remote(cx);
        if recent.is_empty() {
            return None;
        }
        let mut list = v_flex()
            .debug_selector(|| "recent-remote".into())
            .gap_1()
            .items_center()
            .child(
                Label::new("Recent remote folders")
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            );
        for (i, folder) in recent.into_iter().take(5).enumerate() {
            let text = format!("{} — {}", folder.target.label(), folder.path.display());
            list = list.child(
                Button::new(SharedString::from(format!("recent-remote-{i}")), text).on_click(
                    cx.listener(move |this, _, window, cx| {
                        let folder = folder.clone();
                        this.connect_remote(
                            folder.target,
                            AfterConnect::Open(folder.path),
                            window,
                            cx,
                        );
                    }),
                ),
            );
        }
        Some(list.into_any_element())
    }
}

#[cfg(test)]
impl Workspace {
    pub fn remote_host(&self) -> Option<Arc<RemoteHost>> {
        self.remote.session.as_ref().map(|s| s.host.clone())
    }

    pub fn remote_log_lines(&self) -> Vec<String> {
        self.remote.log.clone()
    }

    pub fn remote_folder_pending(&self) -> bool {
        self.remote.pending.is_some()
    }

    /// The remote folder dialog's field, while it is open.
    pub fn remote_folder_input(&self) -> Option<Entity<ferrum_ui::TextInput>> {
        match &self.dialog {
            Some(super::Dialog::Input {
                kind: super::dialogs::DialogKind::RemoteFolder,
                input,
                ..
            }) => Some(input.clone()),
            _ => None,
        }
    }
}
