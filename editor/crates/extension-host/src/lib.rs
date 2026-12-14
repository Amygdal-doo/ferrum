//! Runs extension code: WebAssembly components of the WIT world
//! `ferrum:extension@0.1.0` (`wit/extension.wit`) in a wasmtime sandbox.
//!
//! - Imports (`worktree`, `http`, `process`, `ui`) are checked against the
//!   capabilities the user granted ([`imports`]); a denied call is an error
//!   the extension sees, not a crash.
//! - WASI gives files only: the project at `/worktree` (read-only unless
//!   `worktree:write` was granted; absent without `worktree:read`) and the
//!   extension's own work folder at `/work`. No sockets: network goes
//!   through `http-get` and its allowlist.
//! - Every call gets fuel and a wall-clock deadline (epochs), and memory is
//!   capped (256 MB by default). A call that runs out traps; the instance
//!   is dropped and started again on the next call, and the host carries on.
//! - Compiled components are cached on disk (wasmtime's cache, keyed by
//!   the component and the compiler settings), so a restart does not
//!   compile again. Loading a precompiled `.cwasm` directly needs `unsafe`,
//!   which our crates forbid.
//!
//! The wasmtime here is the one tree-sitter's `wasm` feature links for
//! extension grammars, so the app carries one copy. Only wasmtime's
//! dynamic component API is used: its generated bindings need `unsafe`.
//! Calls block; run them off the UI thread.

mod extension;
pub mod imports;
mod state;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use wasmtime::component::Linker;
use wasmtime::{Config, Engine};

pub use extension::{CallError, Extension};
pub use imports::Grants;
pub use state::{Messages, WORK_MOUNT, WORKTREE_MOUNT};

use state::State;

/// How often the deadline clock ticks.
const TICK: Duration = Duration::from_millis(10);

/// What one call may use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Fuel per call (about one unit per WebAssembly instruction).
    pub fuel: u64,
    /// Wall-clock time per call, host imports excluded.
    pub deadline: Duration,
    /// Linear memory, all memories of the instance together.
    pub memory: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            fuel: 10_000_000_000,
            deadline: Duration::from_secs(30),
            memory: 256 << 20,
        }
    }
}

/// Ticks the engine's epoch (the deadline clock) until the host and every
/// extension it loaded are gone.
pub(crate) struct Ticker {
    stop: Arc<AtomicBool>,
}

impl Ticker {
    fn start(engine: &Engine) -> std::io::Result<Arc<Self>> {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let engine = engine.clone();
        std::thread::Builder::new()
            .name("extension-deadline".into())
            .spawn(move || {
                while !stopped.load(Ordering::Relaxed) {
                    std::thread::sleep(TICK);
                    engine.increment_epoch();
                }
            })?;
        Ok(Arc::new(Self { stop }))
    }
}

impl Drop for Ticker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// The engine, the linker with the host imports, and the deadline clock.
pub struct Host {
    engine: Engine,
    linker: Arc<Linker<State>>,
    limits: Limits,
    ticker: Arc<Ticker>,
}

impl Host {
    /// A host whose compiled components are cached in `cache_dir` (none:
    /// compile every time).
    pub fn new(cache_dir: Option<&Path>, limits: Limits) -> Result<Self, String> {
        let mut config = Config::new();
        config
            .wasm_component_model(true)
            .consume_fuel(true)
            .epoch_interruption(true);
        if let Some(dir) = cache_dir {
            let file = write_cache_config(dir).map_err(|e| format!("module cache: {e}"))?;
            config
                .cache_config_load(&file)
                .map_err(|e| format!("module cache: {e}"))?;
        }
        let engine = Engine::new(&config).map_err(|e| e.to_string())?;
        let mut linker = Linker::new(&engine);
        wasmtime_wasi::add_to_linker_sync(&mut linker).map_err(|e| e.to_string())?;
        imports::add_to_linker(&mut linker).map_err(|e| e.to_string())?;
        let ticker = Ticker::start(&engine).map_err(|e| e.to_string())?;
        Ok(Self {
            engine,
            linker: Arc::new(linker),
            limits,
            ticker,
        })
    }

    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// Compiles (or takes from the cache) the component at `wasm`. It
    /// starts on its first call.
    pub fn load(&self, wasm: &Path, grants: Grants) -> Result<Extension, String> {
        let bytes = std::fs::read(wasm).map_err(|e| format!("{}: {e}", wasm.display()))?;
        self.load_bytes(&bytes, grants)
    }

    pub fn load_bytes(&self, bytes: &[u8], grants: Grants) -> Result<Extension, String> {
        let component = wasmtime::component::Component::new(&self.engine, bytes)
            .map_err(|e| format!("not a FerrumIDE extension component: {e}"))?;
        Ok(Extension::new(
            self.engine.clone(),
            self.ticker.clone(),
            self.linker.clone(),
            component,
            grants,
            self.limits,
        ))
    }
}

/// wasmtime reads its cache settings from a TOML file.
fn write_cache_config(dir: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let directory = toml::Value::String(dir.to_string_lossy().to_string());
    let file = dir.join("cache.toml");
    std::fs::write(
        &file,
        format!("[cache]\nenabled = true\ndirectory = {directory}\n"),
    )?;
    Ok(file)
}

#[cfg(test)]
mod tests;
