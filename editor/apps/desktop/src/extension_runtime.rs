//! Extensions with code: each is a [`Package`] whose commands run its
//! WebAssembly component (`run-command`) on a background thread, through
//! one extension host for the app. A loaded extension stays running
//! between calls; a new `.wasm` (an update) is loaded again.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use ferrumeditor_core::commands::CommandInfo;
use ferrumeditor_core::extensions::capabilities::Capabilities;
use ferrumeditor_core::extensions::{ExtensionCode, ExtensionCommands};
use ferrumeditor_core::lsp::servers;
use ferrumeditor_extension_host::{Extension, Grants, Host, Limits, Messages};
use gpui::AppContext;

use crate::registry::{CommandRegistry, Package};

type Shared = Arc<Mutex<(Option<SystemTime>, Extension)>>;

/// The host and the extensions it loaded, by id.
struct Runtime {
    host: Result<Host, String>,
    loaded: Mutex<HashMap<String, Shared>>,
}

/// The app's runtime; the first caller's cache folder is used.
fn runtime(cache: Option<PathBuf>) -> &'static Runtime {
    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| Runtime {
        host: Host::new(cache.as_deref(), Limits::default()),
        loaded: Mutex::new(HashMap::new()),
    })
}

/// One active extension with code.
#[derive(Debug, Clone)]
pub struct WasmPackage {
    pub id: String,
    pub wasm: PathBuf,
    pub granted: Capabilities,
    pub work_dir: PathBuf,
    /// Compiled components, shared by all extensions.
    pub cache_dir: Option<PathBuf>,
    /// Its `[[commands]]` without `run`.
    pub commands: Vec<CommandInfo>,
}

impl WasmPackage {
    /// The packages of the active extensions with code; their writable
    /// folders and the cache live under `root` (the extensions folder).
    pub fn all(
        code: &[ExtensionCode],
        commands: &ExtensionCommands,
        root: Option<&std::path::Path>,
    ) -> Vec<Self> {
        code.iter()
            .map(|code| Self {
                id: code.extension.clone(),
                wasm: code.wasm.clone(),
                granted: code.granted.clone(),
                work_dir: root
                    .map(|r| r.join("work").join(&code.extension))
                    .unwrap_or_else(|| {
                        std::env::temp_dir()
                            .join("ferrum-extensions")
                            .join(&code.extension)
                    }),
                cache_dir: root.map(|r| r.join("cache")),
                commands: commands
                    .iter()
                    .filter(|c| c.extension == code.extension && c.run.is_empty())
                    .map(|c| c.info.clone())
                    .collect(),
            })
            .collect()
    }

    fn grants(&self, worktree: Option<PathBuf>) -> Grants {
        Grants {
            extension: self.id.clone(),
            granted: self.granted.clone(),
            worktree,
            work_dir: self.work_dir.clone(),
            path_env: servers::search_path(None),
        }
    }

    /// The running extension, loaded (again) if its `.wasm` changed.
    fn extension(&self, worktree: Option<PathBuf>) -> Result<Shared, String> {
        let runtime = runtime(self.cache_dir.clone());
        let host = runtime.host.as_ref().map_err(Clone::clone)?;
        let modified = std::fs::metadata(&self.wasm)
            .and_then(|m| m.modified())
            .ok();
        let grants = self.grants(worktree);
        let mut loaded = runtime.loaded.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(shared) = loaded.get(&self.id) {
            let mut entry = shared.lock().unwrap_or_else(|e| e.into_inner());
            if entry.0 == modified {
                let current = entry.1.grants();
                if current.granted != grants.granted || current.worktree != grants.worktree {
                    entry.1.set_grants(grants);
                }
                return Ok(shared.clone());
            }
        }
        let extension = host.load(&self.wasm, grants)?;
        let shared = Arc::new(Mutex::new((modified, extension)));
        loaded.insert(self.id.clone(), shared.clone());
        Ok(shared)
    }

    /// Runs command `name` (blocking: call it off the UI thread).
    pub fn run_command(
        &self,
        name: &str,
        worktree: Option<PathBuf>,
    ) -> (Result<String, String>, Messages) {
        let shared = match self.extension(worktree) {
            Ok(shared) => shared,
            Err(error) => return (Err(error), Messages::default()),
        };
        let mut entry = shared.lock().unwrap_or_else(|e| e.into_inner());
        let result = entry.1.run_command(name, &[]).map_err(|e| e.to_string());
        (result, entry.1.take_messages())
    }
}

impl Package for WasmPackage {
    fn name(&self) -> &str {
        &self.id
    }

    fn commands(&self) -> Vec<CommandInfo> {
        self.commands.clone()
    }

    fn activate(&self, registry: &mut CommandRegistry) {
        for info in &self.commands {
            let package = self.clone();
            let name = info.name.clone();
            registry.register(&info.name, move |workspace, _window, cx| {
                let package = package.clone();
                let worktree = workspace.root.clone();
                let command = name.clone();
                let task =
                    cx.background_spawn(async move { package.run_command(&command, worktree) });
                let name = name.clone();
                cx.spawn(async move |this, cx| {
                    let (result, messages) = task.await;
                    for line in &messages.logs {
                        tracing::info!("{name}: {line}");
                    }
                    let _ = this.update(cx, |workspace, cx| {
                        for message in messages.notifications {
                            workspace.info(message, cx);
                        }
                        match result {
                            Ok(text) if !text.trim().is_empty() => workspace.info(text, cx),
                            Ok(_) => {}
                            Err(error) => workspace.error(format!("{name}: {error}"), cx),
                        }
                    });
                })
                .detach();
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrumeditor_core::extensions::Contributions;
    use ferrumeditor_core::extensions::store::{ExtensionDirs, ExtensionStore};

    const GUEST: &[u8] = include_bytes!("../../../crates/extension-host/tests/fixtures/guest.wasm");

    #[test]
    fn code_extensions_become_packages_that_run_off_the_ui_thread() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dirs = ExtensionDirs::new(tmp.path().join("extensions"));
        let dir = dirs.installed_dir("fixture");
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::write(
            dir.join("extension.toml"),
            "id = \"fixture\"\nname = \"Fixture\"\nversion = \"1.0.0\"\nschema = 1\nferrum = \"*\"\n\
             wasm = \"guest.wasm\"\n\n[[commands]]\nname = \"fixture:count\"\n\n\
             [[commands]]\nname = \"fixture:save\"\nrun = \"core:save\"\n",
        )
        .expect("write");
        std::fs::write(dir.join("guest.wasm"), GUEST).expect("write");
        let store = ExtensionStore::load(dirs.clone());
        let contributions = Contributions::collect(&store);
        let packages = WasmPackage::all(
            &contributions.code,
            &contributions.commands,
            Some(&dirs.root),
        );
        assert_eq!(packages.len(), 1);
        let package = &packages[0];
        assert_eq!(package.name(), "fixture");
        let names: Vec<String> = package.commands().into_iter().map(|c| c.name).collect();
        assert_eq!(names, ["fixture:count"], "only the code command");
        let mut registry = CommandRegistry::default();
        package.activate(&mut registry);
        assert!(registry.get("fixture:count").is_some());
        assert!(registry.get("fixture:save").is_none());

        let worker = package.clone();
        let (result, messages) = std::thread::spawn(move || worker.run_command("count", None))
            .join()
            .expect("thread");
        assert_eq!(result, Ok("1".into()));
        assert_eq!(messages.logs, ["init"]);
        // Still running: state kept.
        assert_eq!(package.run_command("count", None).0, Ok("2".into()));
    }
}
