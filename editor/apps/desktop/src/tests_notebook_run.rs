//! Running notebook cells on a kernel: the in-process FakeKernel from
//! `ferrumeditor_jupyter` on real ZeroMQ sockets (never a real Python).

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use ferrumeditor_jupyter::fake::FakeKernel;
use ferrumeditor_jupyter::KernelClient;
use ferrumeditor_notebook::json::{Json, Object};
use ferrumeditor_notebook::{Notebook, OutputKind};
use gpui::{Entity, TestAppContext, VisualTestContext};

use crate::notebook::{
    Kernel, KernelChoice, KernelProvider, KernelStatus, Kernels, NotebookView, RunState,
};
use crate::tests::{primary, workspace_window};
use crate::tests_notebook::{canonical_dir, command, draw, notebook_text, open_notebook};
use crate::workspace::Workspace;

const TIMEOUT: Duration = Duration::from_secs(10);

struct FakeProcess {
    _kernel: FakeKernel,
    client: KernelClient,
}

impl FakeProcess {
    async fn start() -> Result<Self, String> {
        let kernel = FakeKernel::start().await.map_err(|e| e.to_string())?;
        let client = KernelClient::connect(&kernel.connection)
            .await
            .map_err(|e| e.to_string())?;
        client
            .wait_for_ready(TIMEOUT)
            .await
            .map_err(|e| e.to_string())?;
        Ok(Self {
            _kernel: kernel,
            client,
        })
    }
}

#[async_trait]
impl Kernel for FakeProcess {
    fn client(&self) -> &KernelClient {
        &self.client
    }

    async fn interrupt(&self) -> Result<(), String> {
        self.client
            .interrupt_request(TIMEOUT)
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// A fresh fake kernel: its execution counter starts again at 1.
    async fn restart(&mut self) -> Result<(), String> {
        *self = Self::start().await?;
        Ok(())
    }

    async fn shutdown(self: Box<Self>) {}
}

struct FakeKernels;

#[async_trait]
impl KernelProvider for FakeKernels {
    async fn list(&self, _project: Option<std::path::PathBuf>) -> Vec<KernelChoice> {
        vec![KernelChoice {
            name: "fake".into(),
            display_name: "Fake Kernel".into(),
            language: "python".into(),
        }]
    }

    async fn start(
        &self,
        name: String,
        _cwd: std::path::PathBuf,
    ) -> Result<Box<dyn Kernel>, String> {
        if name != "fake" {
            return Err(format!("no kernel {name}"));
        }
        Ok(Box::new(FakeProcess::start().await?))
    }
}

/// A workspace whose notebooks start FakeKernels.
fn setup(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    // The kernel runs on the notebook runtime's tokio threads.
    cx.executor().allow_parking();
    let (workspace, cx) = workspace_window(cx);
    cx.update(|_, cx| cx.set_global(Kernels(Arc::new(FakeKernels))));
    (workspace, cx)
}

/// Code cells, saved with `metadata.kernelspec.name = "fake"` (or none).
fn write_notebook(path: &std::path::Path, cells: &[(&str, &str)], kernel: bool) -> String {
    let mut notebook = Notebook::parse(&notebook_text(cells)).expect("parses");
    if kernel {
        let mut spec = Object::default();
        spec.insert("display_name", Json::from("Fake Kernel"));
        spec.insert("language", Json::from("python"));
        spec.insert("name", Json::from("fake"));
        notebook.metadata.insert("kernelspec", Json::Object(spec));
    }
    let text = notebook.to_ipynb();
    std::fs::write(path, &text).expect("write");
    text
}

fn wait_until(
    cx: &mut VisualTestContext,
    what: &str,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) {
    for _ in 0..1000 {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        cx.executor().advance_clock(Duration::from_millis(20));
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("timed out waiting for {what}");
}

fn all_idle(notebook: &Entity<NotebookView>, cx: &mut VisualTestContext) -> bool {
    notebook.read_with(cx, |n, _| {
        n.run_states().iter().all(|s| *s == RunState::Idle)
            && n.kernel_status() == KernelStatus::Idle
    })
}

#[gpui::test]
fn run_all_runs_in_order_stops_at_an_error_and_saves_outputs(cx: &mut TestAppContext) {
    let (workspace, cx) = setup(cx);
    let (_dir, root) = canonical_dir();
    let path = root.join("run.ipynb");
    write_notebook(
        &path,
        &[
            ("code", "print('hi')"),
            ("code", "1+1"),
            ("markdown", "# Plot"),
            ("code", "display_png"),
            ("code", "1/0"),
            ("code", "print('hi')"),
        ],
        true,
    );
    let notebook = open_notebook(&workspace, &path, cx);
    draw(cx);
    command(&workspace, "notebook:run-all", cx);
    // Queued at once, `[*]` until they run.
    assert_eq!(
        notebook.read_with(cx, |n, _| n.prompts())[5],
        "[*]:".to_string()
    );
    wait_until(cx, "the cells to run", |cx| {
        notebook.read_with(cx, |n, _| n.run_states()[5] == RunState::Idle)
            && all_idle(&notebook, cx)
    });
    notebook.read_with(cx, |n, cx| {
        assert_eq!(
            n.execution_counts(),
            [Some(1), Some(2), None, Some(3), Some(4), None]
        );
        let outputs = n.output_texts();
        assert_eq!(outputs[0], ["hi\n"]);
        assert_eq!(outputs[1], ["2"]);
        assert_eq!(outputs[3], ["<Image>"]);
        assert_eq!(outputs[4], ["error:ZeroDivisionError"]);
        // The error stopped the queue.
        assert!(outputs[5].is_empty());
        assert_eq!(n.prompts()[5], "[ ]:");
        assert!(n.shown_kinds(3)[0].starts_with("Image"));
        assert!(n.is_dirty(cx));
    });
    draw(cx);
    assert!(cx.debug_bounds("notebook-kernel").is_some());

    // Saved, the outputs and counts are in the file.
    cx.simulate_keystrokes(&primary("cmd-s"));
    cx.run_until_parked();
    let saved = Notebook::parse(&std::fs::read_to_string(&path).expect("read")).expect("parses");
    assert_eq!(saved.cells[1].execution_count, Some(2));
    assert!(matches!(
        &saved.cells[0].outputs[0].kind,
        OutputKind::Stream { name, text } if name == "stdout" && text.text() == "hi\n"
    ));
    assert!(matches!(
        &saved.cells[3].outputs[0].kind,
        OutputKind::DisplayData { data, .. } if data.text("image/png").is_some()
    ));
    assert!(matches!(
        &saved.cells[4].outputs[0].kind,
        OutputKind::Error { ename, .. } if ename == "ZeroDivisionError"
    ));
    assert!(!notebook.read_with(cx, |n, cx| n.is_dirty(cx)));

    // Clear Outputs empties them and the counts.
    command(&workspace, "notebook:clear-outputs", cx);
    notebook.read_with(cx, |n, _| {
        assert!(n.output_texts().iter().all(Vec::is_empty));
        assert!(n.execution_counts().iter().all(Option::is_none));
    });
}

#[gpui::test]
fn interrupt_stops_the_running_cell_and_drops_the_queue(cx: &mut TestAppContext) {
    let (workspace, cx) = setup(cx);
    let (_dir, root) = canonical_dir();
    let path = root.join("sleep.ipynb");
    write_notebook(
        &path,
        &[("code", "print('hi')"), ("code", "sleep"), ("code", "1+1")],
        true,
    );
    let notebook = open_notebook(&workspace, &path, cx);
    command(&workspace, "notebook:run-all", cx);
    wait_until(cx, "the sleep cell to run", |cx| {
        notebook.read_with(cx, |n, _| {
            n.run_states()[1] == RunState::Running && n.execution_counts()[1].is_some()
        })
    });
    assert_eq!(
        notebook.read_with(cx, |n, _| n.run_states()[2]),
        RunState::Queued
    );
    command(&workspace, "notebook:interrupt", cx);
    wait_until(cx, "the interrupt", |cx| all_idle(&notebook, cx));
    notebook.read_with(cx, |n, _| {
        let outputs = n.output_texts();
        assert_eq!(outputs[0], ["hi\n"]);
        assert_eq!(outputs[1], ["error:KeyboardInterrupt"]);
        assert!(outputs[2].is_empty());
        assert_eq!(n.execution_counts(), [Some(1), Some(2), None]);
    });
}

#[gpui::test]
fn restart_starts_the_counter_again(cx: &mut TestAppContext) {
    let (workspace, cx) = setup(cx);
    let (_dir, root) = canonical_dir();
    let path = root.join("restart.ipynb");
    write_notebook(&path, &[("code", "1+1"), ("code", "print('hi')")], true);
    let notebook = open_notebook(&workspace, &path, cx);
    command(&workspace, "notebook:run-cell-and-stay", cx);
    wait_until(cx, "the first run", |cx| {
        notebook.read_with(cx, |n, _| n.execution_counts()[0] == Some(1)) && all_idle(&notebook, cx)
    });
    command(&workspace, "notebook:run-cell-and-stay", cx);
    wait_until(cx, "the second run", |cx| {
        notebook.read_with(cx, |n, _| n.execution_counts()[0] == Some(2)) && all_idle(&notebook, cx)
    });

    command(&workspace, "notebook:restart", cx);
    assert_eq!(
        notebook.read_with(cx, |n, _| n.kernel_status()),
        KernelStatus::Restarting
    );
    wait_until(cx, "the restart", |cx| all_idle(&notebook, cx));
    command(&workspace, "notebook:run-cell-and-stay", cx);
    wait_until(cx, "a run after the restart", |cx| {
        notebook.read_with(cx, |n, _| n.execution_counts()[0] == Some(1)) && all_idle(&notebook, cx)
    });

    // Restart & Run All: a fresh kernel runs every cell from 1.
    command(&workspace, "notebook:restart-and-run-all", cx);
    wait_until(cx, "restart and run all", |cx| {
        notebook.read_with(cx, |n, _| n.execution_counts() == [Some(1), Some(2)])
            && all_idle(&notebook, cx)
    });
}

#[gpui::test]
fn shift_enter_runs_and_moves_on_cmd_enter_stays(cx: &mut TestAppContext) {
    let (workspace, cx) = setup(cx);
    let (_dir, root) = canonical_dir();
    let path = root.join("keys.ipynb");
    write_notebook(&path, &[("code", "1+1"), ("code", "print('hi')")], true);
    let notebook = open_notebook(&workspace, &path, cx);
    draw(cx);
    let first = notebook.read_with(cx, |n, _| n.cell_editor(0).expect("editor"));
    first.update_in(cx, |e, window, cx| e.focus(window, cx));
    cx.run_until_parked();

    cx.simulate_keystrokes("shift-enter");
    cx.run_until_parked();
    // The key ran the cell instead of typing a newline, and the next cell
    // is selected.
    assert_eq!(first.read_with(cx, |e, _| e.state.text()), "1+1");
    assert_eq!(notebook.read_with(cx, |n, _| n.active_index()), 1);
    wait_until(cx, "the first cell", |cx| {
        notebook.read_with(cx, |n, _| n.output_texts()[0] == ["2"]) && all_idle(&notebook, cx)
    });

    cx.simulate_keystrokes(&primary("cmd-enter"));
    cx.run_until_parked();
    assert_eq!(notebook.read_with(cx, |n, _| n.active_index()), 1);
    wait_until(cx, "the second cell", |cx| {
        notebook.read_with(cx, |n, _| n.output_texts()[1] == ["hi\n"]) && all_idle(&notebook, cx)
    });

    // Shift-Enter on the last cell adds a new one.
    cx.simulate_keystrokes("shift-enter");
    cx.run_until_parked();
    notebook.read_with(cx, |n, _| {
        assert_eq!(n.cell_count(), 3);
        assert_eq!(n.active_index(), 2);
    });
}

#[gpui::test]
fn without_a_kernelspec_the_picker_chooses_one(cx: &mut TestAppContext) {
    let (workspace, cx) = setup(cx);
    let (_dir, root) = canonical_dir();
    let path = root.join("new.ipynb");
    write_notebook(&path, &[("code", "1+1")], false);
    let notebook = open_notebook(&workspace, &path, cx);
    command(&workspace, "notebook:run-all", cx);
    wait_until(cx, "the kernel picker", |cx| {
        notebook.read_with(cx, |n, _| n.kernel_picker().is_some())
    });
    // The cell waits for a kernel.
    assert_eq!(
        notebook.read_with(cx, |n, _| n.run_states()[0]),
        RunState::Queued
    );
    let choice = notebook.read_with(cx, |n, _| n.kernel_picker().expect("open")[0].clone());
    draw(cx);
    notebook.update(cx, |n, cx| n.pick(choice, cx));
    wait_until(cx, "the cell to run on the picked kernel", |cx| {
        notebook.read_with(cx, |n, _| n.output_texts()[0] == ["2"]) && all_idle(&notebook, cx)
    });
    notebook.read_with(cx, |n, cx| {
        assert_eq!(n.kernelspec_name().as_deref(), Some("fake"));
        assert!(n.kernel_picker().is_none());
        assert!(n.is_dirty(cx));
    });
}

#[gpui::test]
fn a_kernel_that_does_not_start_is_dead_and_says_why(cx: &mut TestAppContext) {
    let (workspace, cx) = setup(cx);
    let (_dir, root) = canonical_dir();
    let path = root.join("missing.ipynb");
    let text = write_notebook(&path, &[("code", "1+1")], true).replace("\"fake\"", "\"nope\"");
    std::fs::write(&path, &text).expect("write");
    let notebook = open_notebook(&workspace, &path, cx);
    command(&workspace, "notebook:run-all", cx);
    wait_until(cx, "the start to fail", |cx| {
        notebook.read_with(cx, |n, _| n.kernel_status() == KernelStatus::Dead)
    });
    notebook.read_with(cx, |n, cx| {
        assert_eq!(n.run_states(), [RunState::Idle]);
        assert!(!n.is_dirty(cx));
    });
    assert!(
        workspace
            .read_with(cx, |w, _| w.notice_message())
            .is_some_and(|m| m.contains("did not start"))
    );
    // Nothing ran, so saving changes no byte.
    notebook.update(cx, |n, cx| n.save(cx)).expect("save");
    assert_eq!(std::fs::read_to_string(&path).expect("read"), text);
}
