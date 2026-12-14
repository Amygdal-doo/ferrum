//! The running language servers, shared by every window as a global
//! entity. Editors ask it for a server when they open a file; it finds the
//! program (on the login shell's PATH), starts one server per language and
//! project folder, and keeps the diagnostics each server publishes.
//!
//! The project folders are every window's roots, counted across windows.
//! A root that appears is sent to the servers that follow workspace folder
//! changes (`workspace/didChangeWorkspaceFolders`); a server that doesn't
//! gets a sibling of its own for the new root when one of its files opens
//! (servers are keyed by language server and root). A root no window has
//! any more is taken from its servers, and a server left without roots is
//! stopped.
//!
//! A server runs on the machine of the file that asked for it (the
//! editor's host): on another machine with that machine's login `PATH`,
//! its program found by trying to start it.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ferrumeditor_core::host::{Host, HostId};
use ferrumeditor_core::language::Language;
use ferrumeditor_core::lsp::servers::{self, Resolved, ServerDef};
use ferrumeditor_core::lsp::types::parse_publish_diagnostics;
use ferrumeditor_core::lsp::{Client, Diagnostic, Launch, PositionEncoding, ServerEvent, Severity};
use futures::future::Shared;
use futures::{FutureExt, StreamExt};
use gpui::{App, Context, Entity, EntityId, EventEmitter, Global, Task};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LspEvent {
    /// Diagnostics for this file changed.
    Diagnostics(PathBuf),
    /// A server started, became ready, reported progress or stopped.
    Status,
    /// Servers were restarted: editors attach again.
    Restarted,
    /// A server was installed (by its id): its files can attach now.
    Installed(&'static str),
    /// A message for the window's notice.
    Notice { message: String, error: bool },
    /// The server asks for its inlay hints / semantic tokens again.
    Refresh { server_id: u64 },
    /// A server asks to apply a `WorkspaceEdit` (often while running a
    /// code action's command); answer with [`LspStore::reply`].
    ApplyEdit {
        server_id: u64,
        request_id: Value,
        edit: Value,
    },
    /// A server (by id) asks for its code lenses to be fetched again.
    CodeLensRefresh(u64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerState {
    Starting,
    Ready,
    Stopped(String),
}

struct Server {
    id: u64,
    def: &'static ServerDef,
    /// The machine it runs on.
    host: HostId,
    /// The folders it serves, the first its root (more only when it
    /// follows workspace folder changes).
    roots: Vec<PathBuf>,
    client: Client,
    state: ServerState,
    /// Work-done progress by token: (title, "title — message 42%").
    progress: BTreeMap<String, (String, String)>,
    _events: Task<()>,
}

/// A server an editor can talk to.
#[derive(Clone)]
pub struct Attachment {
    pub server_id: u64,
    pub client: Client,
}

/// What the status bar shows for a file's language server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerStatus {
    Starting(String),
    Ready {
        name: String,
        progress: Option<String>,
    },
    Stopped {
        name: String,
        message: String,
    },
    Missing {
        language: String,
        install: String,
    },
    Installing {
        what: String,
    },
    InstallFailed {
        language: String,
        error: String,
    },
}

pub struct LspStore {
    /// Each window's root folders, the window set most recently first.
    windows: Vec<(EntityId, Vec<PathBuf>)>,
    servers: Vec<Server>,
    next_id: u64,
    /// Servers whose program was not found, by server id.
    missing: HashMap<&'static str, Vec<String>>,
    diagnostics: BTreeMap<PathBuf, (PositionEncoding, Arc<Vec<Diagnostic>>)>,
    /// Problems from the last task's output (cargo, tsc, go…).
    build: BTreeMap<PathBuf, Arc<Vec<Diagnostic>>>,
    path_env: Shared<Task<String>>,
    /// Other machines' login `PATH`, asked once per machine.
    remote_path_envs: HashMap<HostId, Shared<Task<String>>>,
    /// Where servers are installed (none in tests without a home).
    servers_dir: Option<PathBuf>,
    /// Installs running, by server id: what is being installed.
    installing: HashMap<&'static str, String>,
    /// Installs tried this session (each runs once unless asked again).
    install_tried: std::collections::HashSet<&'static str>,
    install_failed: HashMap<&'static str, String>,
    install_tasks: Vec<Task<()>>,
}

impl EventEmitter<LspEvent> for LspStore {}

pub struct GlobalLsp(pub Entity<LspStore>);

impl Global for GlobalLsp {}

impl LspStore {
    pub fn new(cx: &mut Context<Self>) -> Self {
        // The login shell can take a moment; ask once, in the background.
        let path_env = cx
            .background_executor()
            .spawn(async { servers::search_path(servers::login_shell_path().as_deref()) });
        let servers_dir = crate::settings::current(cx)
            .files
            .as_ref()
            .map(|f| f.servers_dir.clone());
        Self::with_path_env(path_env, servers_dir)
    }

    /// A store that runs servers with `path_env` as PATH (tests).
    #[cfg(test)]
    pub fn with_path(path_env: String) -> Self {
        Self::with_path_env(Task::ready(path_env), None)
    }

    /// Like [`Self::with_path`], installing servers into `servers_dir`.
    #[cfg(test)]
    pub fn with_install_dir(path_env: String, servers_dir: PathBuf) -> Self {
        Self::with_path_env(Task::ready(path_env), Some(servers_dir))
    }

    fn with_path_env(path_env: Task<String>, servers_dir: Option<PathBuf>) -> Self {
        let path_env = path_env.shared();
        Self {
            servers_dir,
            installing: HashMap::new(),
            install_tried: std::collections::HashSet::new(),
            install_failed: HashMap::new(),
            install_tasks: Vec::new(),
            windows: Vec::new(),
            servers: Vec::new(),
            next_id: 1,
            missing: HashMap::new(),
            diagnostics: BTreeMap::new(),
            build: BTreeMap::new(),
            path_env,
            remote_path_envs: HashMap::new(),
        }
    }

    /// The app-wide store (absent in tests and when language servers are
    /// turned off).
    pub fn global(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<GlobalLsp>().map(|g| g.0.clone())
    }

    /// The login shell's PATH plus tool folders (resolves once asked).
    pub fn path_env(&self) -> Shared<Task<String>> {
        self.path_env.clone()
    }

    /// The open project folders: every window's roots, without repeats,
    /// the most recently set window's first.
    pub fn projects(&self) -> Vec<PathBuf> {
        let mut projects: Vec<PathBuf> = Vec::new();
        for (_, roots) in &self.windows {
            for root in roots {
                if !projects.contains(root) {
                    projects.push(root.clone());
                }
            }
        }
        projects
    }

    /// The root folders of `window` (none when it closes). Roots no window
    /// had before are sent to the servers that follow folder changes;
    /// roots no window has any more leave their servers.
    pub fn set_window_projects(
        &mut self,
        window: EntityId,
        roots: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let before = self.projects();
        self.windows.retain(|(id, _)| *id != window);
        if !roots.is_empty() {
            self.windows.insert(0, (window, roots));
        }
        let after = self.projects();
        let added: Vec<PathBuf> = after
            .iter()
            .filter(|r| !before.contains(r))
            .cloned()
            .collect();
        let removed: Vec<PathBuf> = before
            .iter()
            .filter(|r| !after.contains(r))
            .cloned()
            .collect();
        if !added.is_empty() && !before.is_empty() {
            self.add_folders(&added, &before);
        }
        if !removed.is_empty() {
            self.remove_folders(&removed, cx);
        }
    }

    /// Ready servers of project folders that follow folder changes serve
    /// `added` too (one server per language server).
    fn add_folders(&mut self, added: &[PathBuf], projects: &[PathBuf]) {
        let mut done: Vec<&'static str> = Vec::new();
        for server in &mut self.servers {
            if done.contains(&server.def.id) || !follows_folders(server, projects) {
                continue;
            }
            if server.client.did_change_workspace_folders(added, &[]) {
                server.roots.extend(added.iter().cloned());
                done.push(server.def.id);
            }
        }
    }

    /// Takes `removed` from the servers serving it; a server left without
    /// roots is stopped (dropped once its editors let go).
    fn remove_folders(&mut self, removed: &[PathBuf], cx: &mut Context<Self>) {
        let before = self.servers.len();
        self.servers.retain_mut(|server| {
            let gone: Vec<PathBuf> = server
                .roots
                .iter()
                .filter(|r| removed.contains(r))
                .cloned()
                .collect();
            if gone.is_empty() {
                return true;
            }
            if gone.len() == server.roots.len() {
                return false;
            }
            server.client.did_change_workspace_folders(&[], &gone);
            server.roots.retain(|r| !gone.contains(r));
            true
        });
        if self.servers.len() != before {
            cx.emit(LspEvent::Status);
        }
    }

    /// The servers' roots and whether each is ready (tests).
    #[cfg(test)]
    pub fn server_roots(&self) -> Vec<(Vec<PathBuf>, bool)> {
        self.servers
            .iter()
            .map(|s| (s.roots.clone(), s.state == ServerState::Ready))
            .collect()
    }

    /// Finds or starts the server for `path`. Resolves to `None` when the
    /// language has none, it is turned off or its program is missing.
    pub fn attach(
        &mut self,
        path: PathBuf,
        language: Language,
        host: Arc<dyn Host>,
        cx: &mut Context<Self>,
    ) -> Task<Option<Attachment>> {
        let Some(def) = servers::server_for(language) else {
            return Task::ready(None);
        };
        let path_env = self.path_env_for(&host, cx);
        cx.spawn(async move |this, cx| {
            let path_env = path_env.await;
            this.update(cx, |this, cx| {
                this.server_for(def, &host, &path, &path_env, cx)
            })
            .ok()
            .flatten()
        })
    }

    /// `PATH` for servers on `host`: this machine's search path, or the
    /// other machine's login `PATH` (asked in the background, once).
    fn path_env_for(
        &mut self,
        host: &Arc<dyn Host>,
        cx: &mut Context<Self>,
    ) -> Shared<Task<String>> {
        let id = host.id();
        if id.is_local() {
            return self.path_env.clone();
        }
        self.remote_path_envs
            .entry(id)
            .or_insert_with(|| {
                let host = host.clone();
                cx.background_executor()
                    .spawn(async move { host.login_env().remove("PATH").unwrap_or_default() })
                    .shared()
            })
            .clone()
    }

    fn server_for(
        &mut self,
        def: &'static ServerDef,
        host: &Arc<dyn Host>,
        path: &Path,
        path_env: &str,
        cx: &mut Context<Self>,
    ) -> Option<Attachment> {
        let host_id = host.id();
        let live = |s: &&Server| {
            s.def.id == def.id && s.host == host_id && !matches!(s.state, ServerState::Stopped(_))
        };
        let projects = self.projects();
        let in_project = projects.iter().any(|p| path.starts_with(p));
        let root = servers::root_for_projects(def, path, &projects);
        // The server of the file's folder; else one holding the file; and a
        // file outside the projects (a dependency opened by go to
        // definition) reuses any server of its language.
        let existing = self
            .servers
            .iter()
            .filter(live)
            .find(|s| s.roots.contains(&root))
            .or_else(|| {
                (!projects.contains(&root))
                    .then(|| {
                        self.servers
                            .iter()
                            .filter(live)
                            .find(|s| s.roots.iter().any(|r| path.starts_with(r)))
                    })
                    .flatten()
            })
            .or_else(|| {
                (!in_project)
                    .then(|| self.servers.iter().find(live))
                    .flatten()
            });
        if let Some(server) = existing {
            return Some(Attachment {
                server_id: server.id,
                client: server.client.clone(),
            });
        }
        // A project folder new to a server that follows folder changes.
        if projects.contains(&root)
            && let Some(server) = self.servers.iter_mut().find(|s| {
                s.def.id == def.id
                    && s.host == host_id
                    && s.state == ServerState::Ready
                    && follows_folders(s, &projects)
            })
            && server
                .client
                .did_change_workspace_folders(std::slice::from_ref(&root), &[])
        {
            server.roots.push(root);
            return Some(Attachment {
                server_id: server.id,
                client: server.client.clone(),
            });
        }
        let config = crate::settings::current(cx)
            .config_for(Some(path))
            .lsp
            .clone();
        if !host_id.is_local() {
            return self.start_remote(def, host, root, &config, path_env, cx);
        }
        let managed = match &self.servers_dir {
            Some(dir) => ferrumeditor_core::lsp::install::with_managed(path_env, dir),
            None => path_env.to_string(),
        };
        let path_env = &servers::with_project_bins(&managed, &root, path);
        let (program, args) = match servers::resolve(def, &config, path_env) {
            Resolved::Found { program, args } => (program, args),
            Resolved::Disabled => return None,
            Resolved::Missing { tried } => {
                if self.missing.insert(def.id, tried).is_none() {
                    cx.emit(LspEvent::Status);
                }
                if config.auto_install && self.may_auto_install(def, cx) {
                    self.install(def, false, cx);
                }
                return None;
            }
        };
        self.missing.remove(def.id);
        let options = config
            .servers
            .get(def.id)
            .and_then(|s| s.initialization_options.clone())
            .and_then(|o| serde_json::to_value(o).ok())
            .or_else(|| servers::extension_options(def.id));
        let launch = Launch {
            program: program.clone(),
            args,
            path_env: Some(path_env.to_string()),
        };
        let name = program
            .file_name()
            .map_or_else(|| def.id.to_string(), |n| n.to_string_lossy().to_string());
        let (tx, rx) = futures::channel::mpsc::unbounded();
        let (client, state) = match Client::spawn_on(&**host, &name, &launch, &root, options, tx) {
            Ok(client) => (client, ServerState::Starting),
            Err(error) => {
                self.missing
                    .insert(def.id, vec![format!("{name}: {error}")]);
                cx.emit(LspEvent::Status);
                return None;
            }
        };
        Some(self.add_server(def, host_id, root, client, state, rx, cx))
    }

    /// Starts `def`'s server on another machine: each of its commands (or
    /// the configured one) is tried with that machine's `PATH` until one
    /// starts. Servers are not installed there.
    fn start_remote(
        &mut self,
        def: &'static ServerDef,
        host: &Arc<dyn Host>,
        root: PathBuf,
        config: &ferrumeditor_core::config::LspConfig,
        path_env: &str,
        cx: &mut Context<Self>,
    ) -> Option<Attachment> {
        let user = config.servers.get(def.id);
        if !config.enabled || user.and_then(|u| u.enabled) == Some(false) {
            return None;
        }
        let user_args = user.and_then(|u| u.args.clone());
        let commands: Vec<(String, Vec<String>)> = match user
            .and_then(|u| u.command.as_deref())
            .map(str::trim)
            .filter(|c| !c.is_empty())
        {
            Some(command) => vec![(command.to_string(), user_args.unwrap_or_default())],
            None => def
                .commands
                .iter()
                .map(|(name, args)| {
                    let args = user_args
                        .clone()
                        .unwrap_or_else(|| args.iter().map(|a| (*a).to_string()).collect());
                    ((*name).to_string(), args)
                })
                .collect(),
        };
        let options = user
            .and_then(|s| s.initialization_options.clone())
            .and_then(|o| serde_json::to_value(o).ok());
        let mut tried = Vec::new();
        for (program, args) in commands {
            let launch = Launch {
                program: PathBuf::from(&program),
                args,
                path_env: (!path_env.is_empty()).then(|| path_env.to_string()),
            };
            let (tx, rx) = futures::channel::mpsc::unbounded();
            match Client::spawn_on(&**host, &program, &launch, &root, options.clone(), tx) {
                Ok(client) => {
                    self.missing.remove(def.id);
                    let host_id = host.id();
                    let state = ServerState::Starting;
                    return Some(self.add_server(def, host_id, root, client, state, rx, cx));
                }
                Err(error) => tried.push(format!("{program} on {}: {error}", host.id())),
            }
        }
        if self.missing.insert(def.id, tried).is_none() {
            cx.emit(LspEvent::Status);
        }
        None
    }

    /// Keeps a started server and forwards its events.
    #[allow(clippy::too_many_arguments)]
    fn add_server(
        &mut self,
        def: &'static ServerDef,
        host: HostId,
        root: PathBuf,
        client: Client,
        state: ServerState,
        mut rx: futures::channel::mpsc::UnboundedReceiver<ServerEvent>,
        cx: &mut Context<Self>,
    ) -> Attachment {
        let id = self.next_id;
        self.next_id += 1;
        let events = cx.spawn(async move |this, cx| {
            while let Some(event) = rx.next().await {
                if this
                    .update(cx, |this, cx| this.on_server_event(id, event, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        self.servers.push(Server {
            id,
            def,
            host,
            roots: vec![root],
            client: client.clone(),
            state,
            progress: BTreeMap::new(),
            _events: events,
        });
        cx.emit(LspEvent::Status);
        Attachment {
            server_id: id,
            client,
        }
    }

    fn on_server_event(&mut self, id: u64, event: ServerEvent, cx: &mut Context<Self>) {
        let Some(server) = self.servers.iter_mut().find(|s| s.id == id) else {
            return;
        };
        match event {
            ServerEvent::Ready => {
                server.state = ServerState::Ready;
                cx.emit(LspEvent::Status);
            }
            ServerEvent::Stopped { message } => {
                let never_ready = server.state == ServerState::Starting;
                // A rustup proxy without the component exits at once.
                let def = server.def;
                let unknown_binary = never_ready && message.contains("Unknown binary");
                if unknown_binary {
                    self.missing
                        .insert(def.id, vec![server.client.name().to_string()]);
                }
                server.state = ServerState::Stopped(if message.is_empty() {
                    "it exited".to_string()
                } else {
                    message
                });
                server.progress.clear();
                cx.emit(LspEvent::Status);
                if unknown_binary
                    && crate::settings::current(cx).config.lsp.auto_install
                    && self.may_auto_install(def, cx)
                {
                    self.install(def, false, cx);
                }
            }
            ServerEvent::Request {
                id: request_id,
                params,
                ..
            } => {
                cx.emit(LspEvent::ApplyEdit {
                    server_id: id,
                    request_id,
                    edit: params.get("edit").cloned().unwrap_or(Value::Null),
                });
            }
            ServerEvent::Notification { method, params } => match method.as_str() {
                "textDocument/publishDiagnostics" => {
                    let encoding = server.client.position_encoding();
                    if let Some((uri, list)) = parse_publish_diagnostics(&params)
                        && let Some(path) = ferrumeditor_core::lsp::uri_to_path(&uri)
                    {
                        if list.is_empty() {
                            self.diagnostics.remove(&path);
                        } else {
                            self.diagnostics
                                .insert(path.clone(), (encoding, Arc::new(list)));
                        }
                        cx.emit(LspEvent::Diagnostics(path));
                    }
                }
                "$/progress" if update_progress(&mut server.progress, &params) => {
                    cx.emit(LspEvent::Status);
                }
                "workspace/codeLens/refresh" => cx.emit(LspEvent::CodeLensRefresh(id)),
                "workspace/inlayHint/refresh" | "workspace/semanticTokens/refresh" => {
                    cx.emit(LspEvent::Refresh { server_id: id });
                }
                _ => {}
            },
        }
    }

    /// Automatic installs wait until the project folder is trusted
    /// (`workspace_trust`); "Language Server: Install" still works.
    fn may_auto_install(&mut self, def: &'static ServerDef, cx: &mut Context<Self>) -> bool {
        let settings = crate::settings::current(cx);
        let trusted = ferrumeditor_core::trust::allowed(
            settings.config.workspace_trust,
            settings.files.as_ref().map(|f| f.trusted.as_path()),
            self.projects().first().map(PathBuf::as_path),
        );
        if !trusted && !self.install_failed.contains_key(def.id) {
            self.install_failed.insert(
                def.id,
                "not installed automatically: this folder is not trusted (run \"Workspace: Trust Folder\")"
                    .into(),
            );
            cx.emit(LspEvent::Status);
        }
        trusted
    }

    /// Installs `def`'s server in the background; files of its languages
    /// attach when it is done. Runs once per session unless `again`.
    pub fn install(&mut self, def: &'static ServerDef, again: bool, cx: &mut Context<Self>) {
        use ferrumeditor_core::lsp::install;
        let Some(servers_dir) = self.servers_dir.clone() else {
            return;
        };
        if self.installing.contains_key(def.id)
            || !install::can_install(def)
            || (!again && self.install_tried.contains(def.id))
        {
            return;
        }
        self.install_tried.insert(def.id);
        self.install_failed.remove(def.id);
        let path_env = self.path_env.clone();
        let log_path = Self::install_log(&servers_dir, def.id);
        self.installing.insert(
            def.id,
            def.commands.first().map_or(def.id, |c| c.0).to_string(),
        );
        cx.emit(LspEvent::Status);
        let task = cx.spawn(async move |this, cx| {
            let path_env = path_env.await;
            let what = install::describe(def, &path_env);
            this.update(cx, |this, cx| {
                this.installing.insert(def.id, what.clone());
                cx.emit(LspEvent::Status);
            })
            .ok();
            let result = cx
                .background_executor()
                .spawn(async move {
                    std::fs::create_dir_all(&servers_dir).map_err(|e| e.to_string())?;
                    if let Some(parent) = log_path.parent() {
                        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                    }
                    let mut log = std::fs::File::create(&log_path).map_err(|e| e.to_string())?;
                    install::Installer {
                        servers: servers_dir,
                        path_env,
                        log: &mut log,
                    }
                    .install(def)
                })
                .await;
            this.update(cx, |this, cx| {
                this.installing.remove(def.id);
                match result {
                    Ok(()) => {
                        this.missing.remove(def.id);
                        cx.emit(LspEvent::Notice {
                            message: format!(
                                "Installed {what}: completions, problems and go to definition are on"
                            ),
                            error: false,
                        });
                        cx.emit(LspEvent::Installed(def.id));
                    }
                    Err(error) => {
                        this.install_failed.insert(def.id, error.clone());
                        cx.emit(LspEvent::Notice {
                            message: format!(
                                "Could not install {what}: {error}. Run \"Language Server: Show Install Log\" for details."
                            ),
                            error: true,
                        });
                    }
                }
                cx.emit(LspEvent::Status);
            })
            .ok();
        });
        self.install_tasks.push(task);
    }

    fn install_log(servers_dir: &Path, id: &str) -> PathBuf {
        servers_dir.join("logs").join(format!("{id}.log"))
    }

    /// The install log of the server for `language`.
    pub fn install_log_for(&self, language: Language) -> Option<PathBuf> {
        let def = servers::server_for(language)?;
        let path = Self::install_log(self.servers_dir.as_deref()?, def.id);
        path.is_file().then_some(path)
    }

    /// Stops every server; open editors attach again.
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        self.servers.clear();
        self.missing.clear();
        let paths: Vec<PathBuf> = std::mem::take(&mut self.diagnostics).into_keys().collect();
        for path in paths {
            cx.emit(LspEvent::Diagnostics(path));
        }
        cx.emit(LspEvent::Restarted);
        cx.emit(LspEvent::Status);
    }

    /// A file's diagnostics: from its language server, then from the last
    /// task (compiler columns count characters, close to UTF-16).
    pub fn diagnostics_for(&self, path: &Path) -> Vec<(PositionEncoding, Arc<Vec<Diagnostic>>)> {
        let server = self.diagnostics.get(path).cloned();
        let build = self
            .build
            .get(path)
            .map(|list| (PositionEncoding::Utf16, list.clone()));
        server.into_iter().chain(build).collect()
    }

    /// Every file's diagnostics (servers first, then the last task).
    pub fn all_diagnostics(
        &self,
    ) -> impl Iterator<Item = (&PathBuf, PositionEncoding, &Arc<Vec<Diagnostic>>)> {
        self.diagnostics
            .iter()
            .map(|(path, (encoding, list))| (path, *encoding, list))
            .chain(
                self.build
                    .iter()
                    .map(|(path, list)| (path, PositionEncoding::Utf16, list)),
            )
    }

    /// Replaces the task problems with those of the latest run.
    pub fn set_build_problems(
        &mut self,
        problems: Vec<ferrumeditor_core::tasks::BuildProblem>,
        source: &str,
        cx: &mut Context<Self>,
    ) {
        let mut touched: Vec<PathBuf> = std::mem::take(&mut self.build).into_keys().collect();
        let mut grouped: BTreeMap<PathBuf, Vec<Diagnostic>> = BTreeMap::new();
        for p in problems {
            let at = ferrumeditor_core::lsp::Position::new(
                p.line.saturating_sub(1),
                p.column.saturating_sub(1),
            );
            grouped.entry(p.path).or_default().push(Diagnostic {
                range: ferrumeditor_core::lsp::LspRange { start: at, end: at },
                severity: p.severity,
                message: p.message,
                source: Some(source.to_string()),
                code: None,
                raw: Value::Null,
            });
        }
        for (path, list) in grouped {
            touched.push(path.clone());
            self.build.insert(path, Arc::new(list));
        }
        touched.sort();
        touched.dedup();
        for path in touched {
            cx.emit(LspEvent::Diagnostics(path));
        }
        cx.emit(LspEvent::Status);
    }

    /// (errors, warnings) across the project.
    pub fn counts(&self) -> (usize, usize) {
        let mut errors = 0;
        let mut warnings = 0;
        let lists = self
            .diagnostics
            .values()
            .map(|(_, list)| list)
            .chain(self.build.values());
        for list in lists {
            for d in list.iter() {
                match d.severity {
                    Severity::Error => errors += 1,
                    Severity::Warning => warnings += 1,
                    _ => {}
                }
            }
        }
        (errors, warnings)
    }

    /// The client of a running server.
    pub fn client(&self, server_id: u64) -> Option<Client> {
        self.servers
            .iter()
            .find(|s| s.id == server_id)
            .map(|s| s.client.clone())
    }

    /// Answers a server's request (see [`LspEvent::ApplyEdit`]).
    pub fn reply(&self, server_id: u64, request_id: Value, result: Value) {
        if let Some(client) = self.client(server_id) {
            client.reply(request_id, result);
        }
    }

    /// Tells every running server that files changed on disk behind its
    /// back (edits applied to files that are not open).
    pub fn files_changed(&self, paths: &[PathBuf]) {
        if paths.is_empty() {
            return;
        }
        let changes: Vec<Value> = paths
            .iter()
            .map(
                |p| serde_json::json!({ "uri": ferrumeditor_core::lsp::path_to_uri(p), "type": 2 }),
            )
            .collect();
        for server in &self.servers {
            if !matches!(server.state, ServerState::Stopped(_)) {
                server.client.notify(
                    "workspace/didChangeWatchedFiles",
                    serde_json::json!({ "changes": changes }),
                );
            }
        }
    }

    /// Clients of the ready servers that search the project's symbols
    /// (`workspace/symbol`).
    pub fn symbol_clients(&self) -> Vec<Client> {
        self.servers
            .iter()
            .filter(|s| s.state == ServerState::Ready)
            .filter(|s| {
                s.client.capabilities().is_some_and(|c| {
                    ferrumeditor_core::lsp::features::has_capability(&c, "workspaceSymbolProvider")
                })
            })
            .map(|s| s.client.clone())
            .collect()
    }

    pub fn has_servers(&self) -> bool {
        self.servers
            .iter()
            .any(|s| !matches!(s.state, ServerState::Stopped(_)))
    }

    /// Ready servers of `project` that answer `workspace/symbol` (the
    /// Agent pane's `@#name`).
    pub fn workspace_symbol_clients(&self, project: &Path) -> Vec<Client> {
        self.servers
            .iter()
            .filter(|s| s.state == ServerState::Ready)
            .filter(|s| {
                s.roots
                    .iter()
                    .any(|root| root.starts_with(project) || project.starts_with(root))
            })
            .filter(|s| {
                s.client.capabilities().is_some_and(|c| {
                    ferrumeditor_core::lsp::features::has_capability(&c, "workspaceSymbolProvider")
                })
            })
            .map(|s| s.client.clone())
            .collect()
    }

    /// Status of the server that handles `path` in `language`.
    pub fn status_for(&self, server_id: Option<u64>, language: Language) -> Option<ServerStatus> {
        let def = servers::server_for(language)?;
        if let Some(what) = self.installing.get(def.id) {
            return Some(ServerStatus::Installing { what: what.clone() });
        }
        if let Some(error) = self.install_failed.get(def.id)
            && self.missing.contains_key(def.id)
        {
            return Some(ServerStatus::InstallFailed {
                language: language.name().to_string(),
                error: error.clone(),
            });
        }
        if let Some(server) = server_id.and_then(|id| self.servers.iter().find(|s| s.id == id)) {
            let name = server.client.name().to_string();
            return Some(match &server.state {
                ServerState::Starting => ServerStatus::Starting(name),
                ServerState::Ready => ServerStatus::Ready {
                    name,
                    progress: server
                        .progress
                        .values()
                        .next_back()
                        .map(|(_, text)| text.clone()),
                },
                ServerState::Stopped(message) => {
                    if self.missing.contains_key(def.id) {
                        ServerStatus::Missing {
                            language: language.name().to_string(),
                            install: def.install.to_string(),
                        }
                    } else {
                        ServerStatus::Stopped {
                            name,
                            message: message.clone(),
                        }
                    }
                }
            });
        }
        self.missing
            .contains_key(def.id)
            .then(|| ServerStatus::Missing {
                language: language.name().to_string(),
                install: def.install.to_string(),
            })
    }
}

/// Applies a `$/progress` notification; true if the text changed.
/// Whether `server` serves project folders only and follows folder
/// changes (once ready: its capabilities say so).
fn follows_folders(server: &Server, projects: &[PathBuf]) -> bool {
    server.state == ServerState::Ready
        && server.client.folder_support().change_notifications
        && server.roots.iter().all(|r| projects.contains(r))
}

fn update_progress(progress: &mut BTreeMap<String, (String, String)>, params: &Value) -> bool {
    let token = match &params["token"] {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => return false,
    };
    let value = &params["value"];
    match value["kind"].as_str() {
        Some("end") => progress.remove(&token).is_some(),
        Some(kind @ ("begin" | "report")) => {
            let (previous_title, previous) = progress.get(&token).cloned().unwrap_or_default();
            let title = if kind == "begin" {
                value["title"].as_str().unwrap_or_default().to_string()
            } else {
                previous_title
            };
            let mut text = title.clone();
            if let Some(message) = value["message"].as_str().filter(|m| !m.is_empty()) {
                text = format!("{text} — {message}");
            }
            if let Some(percent) = value["percentage"].as_u64() {
                text = format!("{text} {percent}%");
            }
            let changed = previous != text;
            progress.insert(token, (title, text));
            changed
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn progress_tracks_begin_report_end() {
        let mut progress = BTreeMap::new();
        assert!(update_progress(
            &mut progress,
            &json!({"token": "t", "value": {"kind": "begin", "title": "Indexing"}})
        ));
        assert!(update_progress(
            &mut progress,
            &json!({"token": "t", "value": {"kind": "report", "message": "3/10 core", "percentage": 30}})
        ));
        assert_eq!(progress["t"].1, "Indexing — 3/10 core 30%");
        update_progress(
            &mut progress,
            &json!({"token": "t", "value": {"kind": "report", "percentage": 40}}),
        );
        assert_eq!(progress["t"].1, "Indexing 40%");
        assert!(update_progress(
            &mut progress,
            &json!({"token": "t", "value": {"kind": "end"}})
        ));
        assert!(progress.is_empty());
        assert!(!update_progress(&mut progress, &json!({"value": {}})));
    }
}
