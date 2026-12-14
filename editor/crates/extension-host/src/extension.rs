//! One loaded extension: its component, started on the first call and
//! started again after a trap.

use std::sync::Arc;

use wasmtime::component::{
    Component, ComponentNamedList, Instance, Lift, Linker, Lower, TypedFunc,
};
use wasmtime::{Engine, Store};

use crate::imports::Grants;
use crate::state::{Messages, State};
use crate::{Limits, TICK, Ticker};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallError {
    /// The extension returned an error.
    Extension(String),
    /// It ran out of fuel, time or memory, or crashed; it starts again on
    /// the next call.
    Trap(String),
    /// It could not start, or lacks the function.
    Unavailable(String),
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CallError::Extension(e) => write!(f, "{e}"),
            CallError::Trap(e) => write!(f, "the extension stopped: {e}"),
            CallError::Unavailable(e) => write!(f, "the extension is unavailable: {e}"),
        }
    }
}

struct Live {
    store: Store<State>,
    instance: Instance,
}

pub struct Extension {
    engine: Engine,
    /// Keeps the deadline clock going while the extension lives.
    _ticker: Arc<Ticker>,
    linker: Arc<Linker<State>>,
    component: Component,
    grants: Grants,
    limits: Limits,
    live: Option<Live>,
    /// Messages of instances that trapped, until taken.
    messages: Messages,
}

impl Extension {
    pub(crate) fn new(
        engine: Engine,
        ticker: Arc<Ticker>,
        linker: Arc<Linker<State>>,
        component: Component,
        grants: Grants,
        limits: Limits,
    ) -> Self {
        Self {
            engine,
            _ticker: ticker,
            linker,
            component,
            grants,
            limits,
            live: None,
            messages: Messages::default(),
        }
    }

    pub fn id(&self) -> &str {
        &self.grants.extension
    }

    pub fn grants(&self) -> &Grants {
        &self.grants
    }

    /// New grants or project: the next call starts a fresh instance.
    pub fn set_grants(&mut self, grants: Grants) {
        self.grants = grants;
        self.live = None;
    }

    /// Whether an instance is running (none before the first call and
    /// after a trap).
    pub fn is_running(&self) -> bool {
        self.live.is_some()
    }

    /// What it logged and asked to show since the last take.
    pub fn take_messages(&mut self) -> Messages {
        let mut messages = std::mem::take(&mut self.messages);
        if let Some(live) = &mut self.live {
            let current = std::mem::take(&mut live.store.data_mut().messages);
            messages.logs.extend(current.logs);
            messages.notifications.extend(current.notifications);
        }
        messages
    }

    fn start(&mut self) -> Result<&mut Live, CallError> {
        if self.live.is_none() {
            let state = State::new(self.grants.clone(), self.limits.memory)
                .map_err(|e| CallError::Unavailable(e.to_string()))?;
            let mut store = Store::new(&self.engine, state);
            store.limiter(|state| &mut state.limits);
            store.epoch_deadline_trap();
            self.arm(&mut store)?;
            let instance = self
                .linker
                .instantiate(&mut store, &self.component)
                .map_err(|e| CallError::Unavailable(format!("{e:#}")))?;
            self.live = Some(Live { store, instance });
            let init = self.call::<(), (Result<(), String>,)>("init", ());
            match init {
                Ok((Ok(()),)) => {}
                Ok((Err(error),)) => {
                    self.stop();
                    return Err(CallError::Unavailable(format!("init: {error}")));
                }
                Err(error) => return Err(error),
            }
        }
        self.live
            .as_mut()
            .ok_or_else(|| CallError::Unavailable("not started".into()))
    }

    /// Fuel and a deadline for the next call.
    fn arm(&self, store: &mut Store<State>) -> Result<(), CallError> {
        store
            .set_fuel(self.limits.fuel)
            .map_err(|e| CallError::Unavailable(e.to_string()))?;
        let ticks = self.limits.deadline.as_millis() / TICK.as_millis().max(1);
        store.set_epoch_deadline(u64::try_from(ticks).unwrap_or(u64::MAX).max(1));
        Ok(())
    }

    /// Drops the instance, keeping its messages.
    fn stop(&mut self) {
        if let Some(mut live) = self.live.take() {
            let messages = std::mem::take(&mut live.store.data_mut().messages);
            self.messages.logs.extend(messages.logs);
            self.messages.notifications.extend(messages.notifications);
        }
    }

    /// Calls export `name` on the running instance.
    fn call<P, R>(&mut self, name: &str, params: P) -> Result<R, CallError>
    where
        P: ComponentNamedList + Lower + Send + Sync,
        R: ComponentNamedList + Lift + Send + Sync,
    {
        let Some(mut live) = self.live.take() else {
            return Err(CallError::Unavailable("not started".into()));
        };
        let func: TypedFunc<P, R> = match live.instance.get_typed_func(&mut live.store, name) {
            Ok(func) => func,
            Err(error) => {
                self.live = Some(live);
                return Err(CallError::Unavailable(format!("{name}: {error}")));
            }
        };
        self.arm(&mut live.store)?;
        let result = func
            .call(&mut live.store, params)
            .and_then(|out| func.post_return(&mut live.store).map(|()| out));
        self.live = Some(live);
        result.map_err(|error| {
            // A trapped instance cannot be called again.
            self.stop();
            CallError::Trap(trap_message(&error))
        })
    }

    /// Starts the instance if needed, then calls `name`.
    fn run<P, T>(&mut self, name: &str, params: P) -> Result<T, CallError>
    where
        P: ComponentNamedList + Lower + Send + Sync,
        (Result<T, String>,): ComponentNamedList + Lift + Send + Sync,
    {
        self.start()?;
        match self.call::<P, (Result<T, String>,)>(name, params)? {
            (Ok(value),) => Ok(value),
            (Err(error),) => Err(CallError::Extension(error)),
        }
    }

    /// Starts it (calling its `init`) without calling anything else.
    pub fn init(&mut self) -> Result<(), CallError> {
        self.start().map(|_| ())
    }

    pub fn language_server_command(
        &mut self,
        server_id: &str,
        worktree: &str,
    ) -> Result<(String, Vec<String>), CallError> {
        self.run(
            "language-server-command",
            (server_id.to_string(), worktree.to_string()),
        )
    }

    pub fn run_command(&mut self, name: &str, args: &[String]) -> Result<String, CallError> {
        self.run("run-command", (name.to_string(), args.to_vec()))
    }

    pub fn run_slash_command(&mut self, name: &str, args: &str) -> Result<String, CallError> {
        self.run("run-slash-command", (name.to_string(), args.to_string()))
    }
}

/// "all fuel consumed", "interrupt", "memory"… for the user.
fn trap_message(error: &anyhow::Error) -> String {
    match error.downcast_ref::<wasmtime::Trap>() {
        Some(wasmtime::Trap::OutOfFuel) => "it ran too long (out of fuel)".into(),
        Some(wasmtime::Trap::Interrupt) => "it ran past its time limit".into(),
        Some(trap) => trap.to_string(),
        None => format!("{error:#}"),
    }
}
