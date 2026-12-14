//! The kernel bridge: a notebook's Jupyter kernel runs on a shared tokio
//! runtime (`ferrumeditor_jupyter` is async on tokio), and its events come
//! back to the notebook through a channel the UI awaits with `cx.spawn`.
//! Cells run one at a time from a queue, in the order they were asked
//! for; an error or an interrupt drops the rest of the queue, as Jupyter
//! does. Kernels come from a [`KernelProvider`]: the real one finds
//! kernelspecs and starts processes; tests install one with FakeKernel.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use ferrum_ui::prelude::*;
use ferrumeditor_jupyter::{
    ExecuteOptions, ExecutionState, KernelClient, KernelEvent, ReplyStatus, RunningKernel,
};
use ferrumeditor_notebook::json::{Json, Object};
use futures::StreamExt as _;
use futures::channel::mpsc;
use tokio::runtime::Runtime;

use super::cell::RunState;
use super::{NotebookEvent, NotebookView};

const START_TIMEOUT: Duration = Duration::from_secs(60);
const STOP_TIMEOUT: Duration = Duration::from_secs(5);
const INTERRUPT_TIMEOUT: Duration = Duration::from_secs(5);

/// The runtime every notebook's kernel runs on.
fn runtime() -> Option<&'static Runtime> {
    static RUNTIME: OnceLock<Option<Runtime>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("ferrumeditor-jupyter")
                .enable_all()
                .build()
                .ok()
        })
        .as_ref()
}

/// Runs `future` on the kernel runtime and awaits it from the UI.
async fn on_runtime<T: Send + 'static>(
    future: impl std::future::Future<Output = Result<T, String>> + Send + 'static,
) -> Result<T, String> {
    let runtime = runtime().ok_or("the kernel runtime could not start")?;
    runtime
        .spawn(future)
        .await
        .map_err(|e| format!("kernel task failed: {e}"))?
}

/// A started kernel.
#[async_trait]
pub trait Kernel: Send + Sync {
    fn client(&self) -> &KernelClient;
    async fn interrupt(&self) -> Result<(), String>;
    async fn restart(&mut self) -> Result<(), String>;
    async fn shutdown(self: Box<Self>);
}

/// A kernel that can be started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KernelChoice {
    /// The kernelspec name (`python3`), saved in `metadata.kernelspec`.
    pub name: String,
    pub display_name: String,
    pub language: String,
}

/// Lists and starts kernels.
#[async_trait]
pub trait KernelProvider: Send + Sync {
    async fn list(&self, project: Option<PathBuf>) -> Vec<KernelChoice>;
    async fn start(&self, name: String, cwd: PathBuf) -> Result<Box<dyn Kernel>, String>;
}

/// Replaces the kernel provider (tests).
pub struct Kernels(pub Arc<dyn KernelProvider>);

impl gpui::Global for Kernels {}

fn provider(cx: &App) -> Arc<dyn KernelProvider> {
    match cx.try_global::<Kernels>() {
        Some(kernels) => kernels.0.clone(),
        None => Arc::new(JupyterKernels),
    }
}

/// Real kernels: kernelspecs from `jupyter kernelspec list`, the Jupyter
/// data folders and the project's `.venv`.
struct JupyterKernels;

#[async_trait]
impl KernelProvider for JupyterKernels {
    async fn list(&self, project: Option<PathBuf>) -> Vec<KernelChoice> {
        ferrumeditor_jupyter::discover(project.as_deref())
            .await
            .into_iter()
            .map(|entry| KernelChoice {
                name: entry.name.clone(),
                display_name: entry.spec.display_name.clone(),
                language: entry.spec.language.clone(),
            })
            .collect()
    }

    async fn start(&self, name: String, cwd: PathBuf) -> Result<Box<dyn Kernel>, String> {
        let entry = ferrumeditor_jupyter::discover(Some(&cwd))
            .await
            .into_iter()
            .find(|e| e.name == name)
            .ok_or_else(|| format!("no Jupyter kernel named “{name}” was found"))?;
        let runtime_dir = ferrumeditor_jupyter::connection::runtime_dir();
        std::fs::create_dir_all(&runtime_dir).map_err(|e| e.to_string())?;
        let kernel = RunningKernel::start(entry, &cwd, &runtime_dir, START_TIMEOUT)
            .await
            .map_err(|e| e.to_string())?;
        Ok(Box::new(Process(kernel)))
    }
}

struct Process(RunningKernel);

#[async_trait]
impl Kernel for Process {
    fn client(&self) -> &KernelClient {
        self.0.client()
    }

    async fn interrupt(&self) -> Result<(), String> {
        self.0
            .interrupt(INTERRUPT_TIMEOUT)
            .await
            .map_err(|e| e.to_string())
    }

    async fn restart(&mut self) -> Result<(), String> {
        self.0
            .restart(START_TIMEOUT)
            .await
            .map_err(|e| e.to_string())
    }

    async fn shutdown(self: Box<Self>) {
        if let Err(error) = self.0.shutdown(STOP_TIMEOUT).await {
            tracing::warn!("kernel shutdown: {error}");
        }
    }
}

type SharedKernel = Arc<tokio::sync::Mutex<Option<Box<dyn Kernel>>>>;

/// The UI's handle on a started kernel.
struct KernelHandle {
    kernel: SharedKernel,
}

impl KernelHandle {
    /// Runs `code`; its events arrive on the receiver, which ends when the
    /// kernel is done with it (or went away).
    fn execute(&self, code: String) -> mpsc::UnboundedReceiver<KernelEvent> {
        let (tx, rx) = mpsc::unbounded();
        let kernel = self.kernel.clone();
        if let Some(runtime) = runtime() {
            runtime.spawn(async move {
                let execution = {
                    let guard = kernel.lock().await;
                    let Some(kernel) = guard.as_ref() else { return };
                    kernel
                        .client()
                        .execute(&code, ExecuteOptions::default())
                        .await
                };
                let Ok(mut execution) = execution else { return };
                while let Some(event) = execution.next().await {
                    if tx.unbounded_send(event).is_err() {
                        break;
                    }
                }
            });
        }
        rx
    }

    fn interrupt(&self) -> impl std::future::Future<Output = Result<(), String>> + 'static {
        let kernel = self.kernel.clone();
        on_runtime(async move {
            match kernel.lock().await.as_ref() {
                Some(kernel) => kernel.interrupt().await,
                None => Ok(()),
            }
        })
    }

    fn restart(&self) -> impl std::future::Future<Output = Result<(), String>> + 'static {
        let kernel = self.kernel.clone();
        on_runtime(async move {
            match kernel.lock().await.as_mut() {
                Some(kernel) => kernel.restart().await,
                None => Err("no kernel".into()),
            }
        })
    }

    /// Shuts the kernel down in the background.
    fn shutdown(&self) {
        let kernel = self.kernel.clone();
        if let Some(runtime) = runtime() {
            runtime.spawn(async move {
                if let Some(kernel) = kernel.lock().await.take() {
                    kernel.shutdown().await;
                }
            });
        }
    }
}

/// What the toolbar shows about the kernel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KernelStatus {
    /// No kernel started yet.
    None,
    Starting,
    Idle,
    Busy,
    Restarting,
    /// It failed to start or stopped answering.
    Dead,
}

impl KernelStatus {
    pub fn label(&self) -> &'static str {
        match self {
            Self::None => "no kernel",
            Self::Starting => "starting",
            Self::Idle => "idle",
            Self::Busy => "busy",
            Self::Restarting => "restarting",
            Self::Dead => "dead",
        }
    }
}

/// The cell running now.
struct Running {
    key: u64,
    replied: bool,
    failed: bool,
    _task: Task<()>,
}

/// A notebook's kernel and run queue.
pub(super) struct KernelSession {
    handle: Option<KernelHandle>,
    pub status: KernelStatus,
    /// The kernel's display name once started.
    pub display_name: Option<String>,
    queue: VecDeque<u64>,
    running: Option<Running>,
    task: Option<Task<()>>,
    /// The kernel picker's choices, while it is open.
    pub picker: Option<Vec<KernelChoice>>,
    /// Run every cell once the restart is done.
    run_all_after_restart: bool,
}

impl Default for KernelSession {
    fn default() -> Self {
        Self {
            handle: None,
            status: KernelStatus::None,
            display_name: None,
            queue: VecDeque::new(),
            running: None,
            task: None,
            picker: None,
            run_all_after_restart: false,
        }
    }
}

impl Drop for KernelSession {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.shutdown();
        }
    }
}

impl NotebookView {
    /// Queues code cells by key (others are skipped) and runs them in
    /// order, starting the kernel first if needed.
    pub(super) fn run_cells(&mut self, keys: Vec<u64>, cx: &mut Context<Self>) {
        for key in keys {
            let Some(index) = self.index_of(key) else {
                continue;
            };
            let cell = &mut self.cells[index];
            if !cell.is_code() || cell.run != RunState::Idle {
                continue;
            }
            cell.run = RunState::Queued;
            self.kernel.queue.push_back(key);
        }
        cx.notify();
        if self.kernel.handle.is_none() {
            self.ensure_kernel(cx);
        } else {
            self.pump(cx);
        }
    }

    /// Starts the notebook's kernel (`metadata.kernelspec`), or opens the
    /// picker when it names none.
    fn ensure_kernel(&mut self, cx: &mut Context<Self>) {
        if matches!(
            self.kernel.status,
            KernelStatus::Starting | KernelStatus::Restarting
        ) {
            return;
        }
        match self.notebook.kernel_name().map(str::to_string) {
            Some(name) => self.start_kernel(name, None, cx),
            None => self.open_kernel_picker(cx),
        }
    }

    /// Lists the kernels to pick from.
    pub(super) fn open_kernel_picker(&mut self, cx: &mut Context<Self>) {
        let provider = provider(cx);
        let project = self.path.parent().map(PathBuf::from);
        cx.spawn(async move |this, cx| {
            let choices = on_runtime(async move { Ok(provider.list(project).await) }).await;
            this.update(cx, |this, cx| {
                let choices = choices.unwrap_or_default();
                if choices.is_empty() {
                    this.stop_queue();
                    cx.emit(NotebookEvent::Notice(
                        "No Jupyter kernels found: install one with `pip install ipykernel`".into(),
                    ));
                } else {
                    this.kernel.picker = Some(choices);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The kernel picked in the picker: it is saved in the notebook's
    /// metadata, and replaces the running kernel.
    pub(super) fn pick_kernel(&mut self, choice: KernelChoice, cx: &mut Context<Self>) {
        self.kernel.picker = None;
        let mut spec = Object::default();
        spec.insert("display_name", Json::from(choice.display_name.as_str()));
        spec.insert("language", Json::from(choice.language.as_str()));
        spec.insert("name", Json::from(choice.name.as_str()));
        if self.notebook.metadata.get("kernelspec") != Some(&Json::Object(spec.clone())) {
            self.notebook
                .metadata
                .insert("kernelspec", Json::Object(spec));
            self.changed(cx);
        }
        if let Some(handle) = self.kernel.handle.take() {
            handle.shutdown();
        }
        self.abandon_running();
        self.start_kernel(choice.name, Some(choice.display_name), cx);
    }

    fn start_kernel(&mut self, name: String, display: Option<String>, cx: &mut Context<Self>) {
        self.kernel.status = KernelStatus::Starting;
        self.kernel.display_name = display.or_else(|| {
            self.notebook
                .metadata
                .get("kernelspec")
                .and_then(|k| k.get("display_name"))
                .and_then(Json::as_str)
                .map(str::to_string)
        });
        let provider = provider(cx);
        let cwd = self
            .path
            .parent()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let label = name.clone();
        self.kernel.task = Some(cx.spawn(async move |this, cx| {
            let started = on_runtime(async move { provider.start(name, cwd).await }).await;
            this.update(cx, |this, cx| {
                match started {
                    Ok(kernel) => {
                        this.kernel.handle = Some(KernelHandle {
                            kernel: Arc::new(tokio::sync::Mutex::new(Some(kernel))),
                        });
                        this.kernel.status = KernelStatus::Idle;
                        if this.kernel.display_name.is_none() {
                            this.kernel.display_name = Some(label);
                        }
                        this.pump(cx);
                    }
                    Err(error) => {
                        this.kernel.status = KernelStatus::Dead;
                        this.stop_queue();
                        cx.emit(NotebookEvent::Notice(format!(
                            "The kernel did not start: {error}"
                        )));
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Runs the next queued cell, if nothing runs.
    fn pump(&mut self, cx: &mut Context<Self>) {
        if self.kernel.running.is_some() {
            return;
        }
        let Some(handle) = &self.kernel.handle else {
            return;
        };
        while let Some(key) = self.kernel.queue.pop_front() {
            let Some(index) = self.index_of(key) else {
                continue;
            };
            let code = self.cells[index].text(cx);
            let cell = &mut self.cells[index];
            cell.run = RunState::Running;
            cell.clear_outputs();
            let mut events = handle.execute(code);
            let task = cx.spawn(async move |this, cx| {
                while let Some(event) = events.next().await {
                    if this
                        .update(cx, |this, cx| this.on_kernel_event(key, event, cx))
                        .is_err()
                    {
                        return;
                    }
                }
                this.update(cx, |this, cx| this.finish_run(key, cx)).ok();
            });
            self.kernel.running = Some(Running {
                key,
                replied: false,
                failed: false,
                _task: task,
            });
            self.changed(cx);
            return;
        }
    }

    fn on_kernel_event(&mut self, key: u64, event: KernelEvent, cx: &mut Context<Self>) {
        let Some(index) = self.index_of(key) else {
            return;
        };
        let cell = &mut self.cells[index];
        match event {
            KernelEvent::Status(state) => {
                self.kernel.status = match state {
                    ExecutionState::Busy => KernelStatus::Busy,
                    ExecutionState::Idle => KernelStatus::Idle,
                    ExecutionState::Starting => KernelStatus::Starting,
                    ExecutionState::Dead => KernelStatus::Dead,
                };
                cx.notify();
                return;
            }
            KernelEvent::ExecuteInput {
                execution_count: Some(count),
                ..
            } => cell.cell.execution_count = Some(count),
            KernelEvent::Output { output, display_id } => {
                cell.area.push(output, display_id.as_deref());
                cell.refresh_outputs();
            }
            KernelEvent::UpdateDisplay {
                display_id,
                data,
                metadata,
            } => {
                cell.area.update_display(&display_id, data, metadata);
                cell.refresh_outputs();
            }
            KernelEvent::ClearOutput { wait } => {
                cell.area.clear(wait);
                cell.refresh_outputs();
            }
            KernelEvent::Reply(reply) => {
                if let Some(count) = reply.execution_count {
                    cell.cell.execution_count = Some(count);
                }
                if let Some(running) = self.kernel.running.as_mut().filter(|r| r.key == key) {
                    running.replied = true;
                    running.failed = reply.status != ReplyStatus::Ok;
                }
            }
            _ => return,
        }
        self.changed(cx);
    }

    /// A cell's run ended: the next one starts, unless it failed (the
    /// rest of the queue is dropped) or the kernel went away.
    fn finish_run(&mut self, key: u64, cx: &mut Context<Self>) {
        if let Some(index) = self.index_of(key) {
            self.cells[index].run = RunState::Idle;
        }
        let Some(running) = self.kernel.running.take_if(|r| r.key == key) else {
            return;
        };
        if !running.replied {
            self.kernel.status = KernelStatus::Dead;
            self.stop_queue();
        } else if running.failed {
            self.stop_queue();
        }
        cx.notify();
        self.pump(cx);
    }

    /// Drops the queued cells.
    fn stop_queue(&mut self) {
        for key in std::mem::take(&mut self.kernel.queue) {
            if let Some(index) = self.index_of(key) {
                self.cells[index].run = RunState::Idle;
            }
        }
    }

    pub(super) fn interrupt_kernel(&mut self, cx: &mut Context<Self>) {
        self.stop_queue();
        let Some(handle) = &self.kernel.handle else {
            return;
        };
        let interrupt = handle.interrupt();
        cx.spawn(async move |this, cx| {
            if let Err(error) = interrupt.await {
                this.update(cx, |_, cx| {
                    cx.emit(NotebookEvent::Notice(format!("Interrupt failed: {error}")))
                })
                .ok();
            }
        })
        .detach();
        cx.notify();
    }

    /// Forgets the running cell (its kernel is going away).
    fn abandon_running(&mut self) {
        if let Some(running) = self.kernel.running.take()
            && let Some(index) = self.index_of(running.key)
        {
            self.cells[index].run = RunState::Idle;
        }
    }

    pub(super) fn restart_kernel(&mut self, run_all: bool, cx: &mut Context<Self>) {
        self.stop_queue();
        self.abandon_running();
        let Some(restart) = self.kernel.handle.as_ref().map(KernelHandle::restart) else {
            if run_all {
                self.run_all(cx);
            }
            return;
        };
        self.kernel.status = KernelStatus::Restarting;
        self.kernel.run_all_after_restart = run_all;
        self.kernel.task = Some(cx.spawn(async move |this, cx| {
            let result = restart.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(()) => {
                        this.kernel.status = KernelStatus::Idle;
                        if std::mem::take(&mut this.kernel.run_all_after_restart) {
                            this.run_all(cx);
                        }
                    }
                    Err(error) => {
                        this.kernel.status = KernelStatus::Dead;
                        cx.emit(NotebookEvent::Notice(format!("Restart failed: {error}")));
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    pub(super) fn run_all(&mut self, cx: &mut Context<Self>) {
        let keys = self.cells.iter().map(|c| c.key).collect();
        self.run_cells(keys, cx);
    }

    /// Clears every code cell's outputs and execution count.
    pub(super) fn clear_all_outputs(&mut self, cx: &mut Context<Self>) {
        for cell in &mut self.cells {
            if cell.is_code() && cell.run == RunState::Idle {
                cell.clear_outputs();
                cell.cell.execution_count = None;
            }
        }
        self.changed(cx);
    }
}
