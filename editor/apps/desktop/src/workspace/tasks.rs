//! Build, test and run tasks: found in the project (see
//! `ferrumeditor_core::tasks`), run in a terminal tab, and their output's
//! errors and warnings shown as problems. Nothing is detected or run in a
//! folder that isn't trusted (see `trust.rs`). With several root folders
//! every root's tasks are listed (`api: cargo build`), each run in its
//! own root. Tasks are found through the workspace's host; on another
//! machine they run there as a process (terminals are local until remote
//! terminals land), their output collected for problems.

use ferrum_ui::prelude::*;
use ferrumeditor_core::host::{ProcessSpec, StdioMode, TerminalEndpoint};
use ferrumeditor_core::lsp::Severity;
use ferrumeditor_core::tasks::{self, Task, TaskGroup};

use super::Workspace;
use crate::lsp_store::LspStore;
use crate::picker::{PickerItem, PickerKind};

impl Workspace {
    /// The tasks Tasks: Run lists (and ⌘B / tests pick from).
    pub(crate) fn tasks(&self) -> Vec<Task> {
        if self.trust.untrusted {
            return Vec::new();
        }
        tasks::detect_all_with(self.host.fs(), &self.roots)
    }

    pub(super) fn task_items(&self) -> Vec<PickerItem> {
        self.tasks()
            .into_iter()
            .enumerate()
            .map(|(i, task)| {
                let detail = if task.default_build {
                    format!("{} · ⌘B", task.group.label())
                } else {
                    task.group.label().to_string()
                };
                PickerItem::new(task.label, detail, i.to_string())
            })
            .collect()
    }

    pub(super) fn run_task_payload(
        &mut self,
        payload: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let task = payload
            .parse::<usize>()
            .ok()
            .and_then(|i| self.tasks().into_iter().nth(i));
        if let Some(task) = task {
            self.run_task(task, window, cx);
        }
    }

    /// ⌘B: the project's default build task.
    pub(super) fn run_build_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.require_trust("Running tasks", cx) {
            return;
        }
        let all = self.tasks();
        match tasks::default_build(&all) {
            Some(task) => self.run_task(task.clone(), window, cx),
            None if self.root.is_none() => self.info("Open a folder to build it (⌘⇧O)", cx),
            None => self.info(
                "No build task found: add Cargo.toml, go.mod, a package.json \"build\" script, a Makefile or .vscode/tasks.json",
                cx,
            ),
        }
    }

    pub(super) fn run_test_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.require_trust("Running tasks", cx) {
            return;
        }
        match self
            .tasks()
            .into_iter()
            .find(|t| t.group == TaskGroup::Test)
        {
            Some(task) => self.run_task(task, window, cx),
            None => self.info("No test task found", cx),
        }
    }

    pub(super) fn rerun_last_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.last_task.clone() {
            Some(task) => self.run_task(task, window, cx),
            None => self.toggle_picker(PickerKind::Tasks, window, cx),
        }
    }

    /// Saves edited files, then runs `task` in a terminal tab.
    pub(super) fn run_task(&mut self, task: Task, window: &mut Window, cx: &mut Context<Self>) {
        if !self.require_trust("Running tasks", cx) {
            return;
        }
        for editor in self.all_editors() {
            let needs_save = {
                let e = editor.read(cx);
                e.path.is_some() && e.is_dirty()
            };
            if needs_save && let Err(error) = editor.update(cx, |e, cx| e.save(None, cx)) {
                self.error(format!("Could not save before running: {error}"), cx);
                return;
            }
        }
        // In a terminal tab: this machine's, or the remote host's own.
        let terminal = self.host.id().is_local()
            || !matches!(self.host.terminal_endpoint(), TerminalEndpoint::Local);
        if terminal {
            self.run_task_in_terminal(&task.label, &task.command, &task.cwd, window, cx);
        } else {
            self.run_task_on_host(&task, cx);
        }
        self.info(format!("Running {}", task.label), cx);
        self.last_task = Some(task);
        cx.notify();
    }

    /// Runs `task` with `/bin/sh` on the workspace's (remote) host in the
    /// background, then reports it like a terminal task.
    fn run_task_on_host(&mut self, task: &Task, cx: &mut Context<Self>) {
        let host = self.host.clone();
        let spec = ProcessSpec::new("/bin/sh")
            .args(["-c", &task.command])
            .cwd(&task.cwd)
            .stdin(StdioMode::Null);
        let (label, cwd) = (task.label.clone(), task.cwd.clone());
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { host.output(&spec) })
                .await;
            this.update(cx, |this, cx| match result {
                Ok(output) => {
                    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
                    text.push_str(&String::from_utf8_lossy(&output.stderr));
                    let code = output.status.code.unwrap_or(-1);
                    this.on_task_finished(&label, &cwd, code, &text, cx);
                }
                Err(error) => this.error(format!("Could not run {label}: {error}"), cx),
            })
            .ok();
        })
        .detach();
    }

    /// A task ended: its problems replace the previous run's, and a notice
    /// sums it up.
    pub(super) fn on_task_finished(
        &mut self,
        label: &str,
        cwd: &std::path::Path,
        code: i32,
        output: &str,
        cx: &mut Context<Self>,
    ) {
        let problems = tasks::parse_problems(output, cwd);
        let errors = problems
            .iter()
            .filter(|p| p.severity == Severity::Error)
            .count();
        let warnings = problems
            .iter()
            .filter(|p| p.severity == Severity::Warning)
            .count();
        let source = label
            .split_whitespace()
            .next()
            .unwrap_or("task")
            .to_string();
        if let Some(store) = LspStore::global(cx) {
            store.update(cx, |store, cx| {
                store.set_build_problems(problems, &source, cx)
            });
        }
        let counts = match (errors, warnings) {
            (0, 0) => String::new(),
            (e, 0) => format!(": {e} error{}", plural(e)),
            (0, w) => format!(": {w} warning{}", plural(w)),
            (e, w) => format!(": {e} error{}, {w} warning{}", plural(e), plural(w)),
        };
        if code == 0 {
            self.info(format!("{label} finished{counts}"), cx);
        } else {
            self.error(
                format!(
                    "{label} failed (exit code {code}){counts}. Ctrl+Shift+M lists the problems."
                ),
                cx,
            );
        }
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}
