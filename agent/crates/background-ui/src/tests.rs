//! Headless GPUI tests of the dashboard and its model, with a scheduler
//! over a temporary repository whose sessions the scripted mock provider
//! answers: launching from the dialog, the status sections, Stop / Resume,
//! permission prompts and a follow-up after a denial, Apply refusing a
//! dirty checkout, Create PR reaching a fake `git` / `gh` only on its
//! click, Discard after its confirmation, and notifications.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ferrumagent_background::finish::{CommandRunner, ProgramOutput};
use ferrumagent_background::{ApplyMode, Scheduler, SchedulerConfig, TaskStatus};
use ferrumagent_core::permissions::Decision;
use ferrumagent_core::provider::mock::MockProvider;
use ferrumagent_core::session::SessionConfig;
use ferrumagent_ui::ToastClick;
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext, px, size};
use serde_json::json;

use crate::dashboard::{AgentsDashboard, DashboardEvent, Tab};
use crate::model::BackgroundAgents;

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(["-c", "user.name=T", "-c", "user.email=t@e.x"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// `git` and `gh` as Create PR runs them, recorded and never run.
#[derive(Default)]
struct FakeRunner {
    calls: Mutex<Vec<(String, Vec<String>)>>,
}

impl FakeRunner {
    fn calls(&self) -> Vec<(String, Vec<String>)> {
        self.calls.lock().expect("lock").clone()
    }
}

impl CommandRunner for FakeRunner {
    fn run(&self, program: &str, args: &[String], _: &Path) -> std::io::Result<ProgramOutput> {
        self.calls
            .lock()
            .expect("lock")
            .push((program.to_string(), args.to_vec()));
        Ok(ProgramOutput {
            success: true,
            stdout: if program == "gh" {
                "https://github.com/o/r/pull/7\n".into()
            } else {
                String::new()
            },
            stderr: String::new(),
        })
    }
}

type Notes = Rc<RefCell<Vec<(&'static str, String, ToastClick)>>>;

struct Fixture {
    dir: tempfile::TempDir,
    root: PathBuf,
    mock: MockProvider,
    runner: Arc<FakeRunner>,
    notes: Notes,
    model: Entity<BackgroundAgents>,
    view: Entity<AgentsDashboard>,
}

fn fixture(
    max_parallel: usize,
    delay: Option<Duration>,
    cx: &mut TestAppContext,
) -> (Fixture, &mut VisualTestContext) {
    cx.executor().allow_parking();
    cx.update(ferrum_ui::init_for_tests);
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("repo");
    std::fs::create_dir_all(&root).expect("mkdir");
    let root = root.canonicalize().expect("canonical");
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["config", "user.name", "T"]);
    git(&root, &["config", "user.email", "t@e.x"]);
    git(&root, &["config", "commit.gpgsign", "false"]);
    std::fs::write(root.join("a.txt"), "one\ntwo\n").expect("write");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "init"]);

    let mut mock = MockProvider::new();
    mock.delay = delay;
    let home = dir.path().join("chat-home");
    let provider = mock.clone();
    let config = SchedulerConfig {
        state_dir: dir.path().join("state"),
        worktrees_dir: dir.path().join("worktrees"),
        max_parallel,
        session: Arc::new(move |worktree: &Path| {
            let mut config = SessionConfig::isolated(worktree, &home);
            config.provider_override = Some(Arc::new(provider.clone()));
            config
        }),
    };
    let session = config.session.clone();
    let scheduler = Scheduler::open(config).expect("scheduler");
    let runner = Arc::new(FakeRunner::default());
    let notes: Notes = Rc::default();
    let model = cx.update(|cx| {
        cx.new(|cx| {
            let mut model = BackgroundAgents::new(scheduler, session, cx);
            model.set_pr_runner(runner.clone());
            let notes = notes.clone();
            model.set_notifier(Rc::new(move |event, title, _, click, _| {
                notes.borrow_mut().push((event, title, click));
            }));
            model
        })
    });
    let project = root.clone();
    let model_for_view = model.clone();
    let (view, cx) = cx.add_window_view(move |window, cx| {
        AgentsDashboard::new(model_for_view, Some(project), window, cx)
    });
    cx.simulate_resize(size(px(420.), px(720.)));
    (
        Fixture {
            dir,
            root,
            mock,
            runner,
            notes,
            model,
            view,
        },
        cx,
    )
}

fn wait_until(
    cx: &mut VisualTestContext,
    what: &str,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) {
    for _ in 0..600 {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        cx.executor().advance_clock(Duration::from_millis(20));
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {what}");
}

impl Fixture {
    fn status(&self, id: &str, cx: &mut VisualTestContext) -> Option<TaskStatus> {
        self.model
            .read_with(cx, |m, _| m.task(id).map(|t| t.status))
    }

    fn wait_status(&self, id: &str, status: TaskStatus, cx: &mut VisualTestContext) {
        wait_until(cx, &format!("{status:?}"), |cx| {
            self.status(id, cx) == Some(status)
        });
    }

    /// Launches through the dialog; returns the new task's id (shown).
    fn launch(&self, prompt: &str, cx: &mut VisualTestContext) -> String {
        self.view
            .update_in(cx, |v, window, cx| v.open_launch(window, cx));
        let input = self
            .view
            .read_with(cx, |v, _| v.launch.as_ref().expect("dialog").prompt.clone());
        input.update(cx, |i, cx| i.set_text(prompt, cx));
        self.view.update(cx, |v, cx| v.submit_launch(cx));
        wait_until(cx, "the launch", |cx| {
            self.view.read_with(cx, |v, _| v.launch.is_none())
        });
        self.view
            .read_with(cx, |v, _| v.selected().expect("shown").to_string())
    }

    fn notice(&self, cx: &mut VisualTestContext) -> Option<String> {
        self.model
            .read_with(cx, |m, _| m.notice().map(|n| n.message.to_string()))
    }
}

#[gpui::test]
fn launching_sections_and_notifications(cx: &mut TestAppContext) {
    let (fx, cx) = fixture(1, Some(Duration::from_millis(300)), cx);
    // The empty dashboard draws.
    cx.run_until_parked();

    // An empty prompt is refused in the dialog.
    fx.view
        .update_in(cx, |v, window, cx| v.open_launch(window, cx));
    fx.view.update(cx, |v, cx| v.submit_launch(cx));
    let error = fx
        .view
        .read_with(cx, |v, _| v.launch.as_ref().and_then(|d| d.error.clone()));
    assert_eq!(error.as_deref(), Some("Describe the task first."));
    // The base branch is filled in with the checked-out one.
    wait_until(cx, "the base branch", |cx| {
        let base = fx
            .view
            .read_with(cx, |v, _| v.launch.as_ref().expect("dialog").base.clone());
        base.read_with(cx, |b, _| b.text() == "main")
    });
    fx.view.update(cx, |v, cx| v.close_launch(cx));

    fx.mock.push_text("first done");
    fx.mock.push_text("second done");
    let first = fx.launch("First task", cx);
    fx.view.update(cx, |v, cx| v.back(cx));
    let second = fx.launch("Second task", cx);
    fx.view.update(cx, |v, cx| v.back(cx));
    fx.wait_status(&first, TaskStatus::Running, cx);
    let sections = fx.model.read_with(cx, |m, _| {
        m.groups()
            .into_iter()
            .map(|(s, tasks)| (s, tasks.len()))
            .collect::<Vec<_>>()
    });
    assert_eq!(
        sections,
        [(TaskStatus::Running, 1), (TaskStatus::Queued, 1)],
        "running before queued"
    );
    cx.run_until_parked();

    fx.wait_status(&second, TaskStatus::Done, cx);
    fx.wait_status(&first, TaskStatus::Done, cx);
    let sections = fx.model.read_with(cx, |m, _| {
        m.groups()
            .into_iter()
            .map(|(s, t)| (s, t.len()))
            .collect::<Vec<_>>()
    });
    assert_eq!(sections, [(TaskStatus::Done, 2)]);
    let task = fx
        .model
        .read_with(cx, |m, _| m.task(&first).cloned().expect("task"));
    assert!(task.usage.input_tokens > 0);
    assert!(crate::format::tokens(&task).ends_with("tok"));
    wait_until(cx, "the diff totals", |cx| {
        fx.model
            .read_with(cx, |m, _| m.totals(&first) == Some((0, 0)))
    });

    // Both finished: two notifications; clicking one opens its task.
    let notes: Vec<(&str, String)> = fx
        .notes
        .borrow()
        .iter()
        .map(|(e, t, _)| (*e, t.clone()))
        .collect();
    assert_eq!(
        notes,
        [
            (
                ferrumagent_ui::DONE_EVENT,
                "First task finished".to_string()
            ),
            (
                ferrumagent_ui::DONE_EVENT,
                "Second task finished".to_string()
            ),
        ]
    );
    let revealed = Rc::new(RefCell::new(false));
    cx.update({
        let revealed = revealed.clone();
        let view = fx.view.clone();
        move |_, cx| {
            cx.subscribe(&view, move |_, event: &DashboardEvent, _| {
                assert_eq!(*event, DashboardEvent::Reveal);
                *revealed.borrow_mut() = true;
            })
            .detach();
        }
    });
    let click = fx.notes.borrow()[1].2.clone();
    cx.update(|window, cx| click(window, cx));
    cx.run_until_parked();
    assert!(*revealed.borrow());
    assert_eq!(
        fx.view
            .read_with(cx, |v, _| v.selected().map(str::to_string)),
        Some(second.clone())
    );
    // The page draws in both tabs.
    fx.view.update(cx, |v, cx| v.set_tab(Tab::Review, cx));
    cx.run_until_parked();
    fx.view.update(cx, |v, cx| v.set_tab(Tab::Log, cx));
    cx.run_until_parked();
    let log = fx.model.update(cx, |m, _| m.log(&second).to_vec());
    assert!(!log.is_empty());
}

#[gpui::test]
fn stop_and_resume_buttons(cx: &mut TestAppContext) {
    let (fx, cx) = fixture(3, Some(Duration::from_millis(400)), cx);
    fx.mock.push_text("slow");
    let id = fx.launch("Slow task", cx);
    fx.wait_status(&id, TaskStatus::Running, cx);
    cx.run_until_parked();
    fx.view.update(cx, |v, cx| v.stop(cx));
    fx.wait_status(&id, TaskStatus::Stopped, cx);
    let sections = fx.model.read_with(cx, |m, _| {
        m.groups().into_iter().map(|(s, _)| s).collect::<Vec<_>>()
    });
    assert_eq!(sections, [TaskStatus::Stopped]);
    // A stopped task cannot be stopped again: the error shows as a notice.
    fx.view.update(cx, |v, cx| v.stop(cx));
    assert_eq!(fx.notice(cx).as_deref(), Some("That task is not running."));

    fx.mock.push_text("finished");
    fx.view.update(cx, |v, cx| v.resume(cx));
    fx.wait_status(&id, TaskStatus::Done, cx);
    let attempts = fx
        .model
        .read_with(cx, |m, _| m.task(&id).expect("task").attempts);
    assert_eq!(attempts, 2);
    assert!(fx.runner.calls().is_empty(), "nothing pushed");
}

#[gpui::test]
fn prompts_a_denial_and_a_follow_up(cx: &mut TestAppContext) {
    let (fx, cx) = fixture(3, None, cx);
    fx.mock
        .push_tool("t1", "run_command", json!({"command": "make deploy"}));
    let id = fx.launch("Deploy", cx);
    fx.wait_status(&id, TaskStatus::NeedsInput, cx);
    wait_until(cx, "the prompt", |cx| {
        fx.model.read_with(cx, |m, _| m.permissions(&id).len() == 1)
    });
    cx.run_until_parked();
    let (event, title) = {
        let notes = fx.notes.borrow();
        let last = notes.last().expect("a notification");
        (last.0, last.1.clone())
    };
    assert_eq!(event, ferrumagent_ui::NEEDS_YOU_EVENT);
    assert_eq!(title, "Deploy needs you");

    let request = fx.model.read_with(cx, |m, _| m.permissions(&id)[0].id);
    fx.view
        .update(cx, |v, cx| v.respond(request, Decision::Deny, cx));
    fx.wait_status(&id, TaskStatus::Done, cx);
    assert!(fx.model.read_with(cx, |m, _| m.was_denied(&id)));
    cx.run_until_parked();

    fx.mock.push_tool(
        "t2",
        "write_file",
        json!({"path": "notes.md", "content": "skip deploy\n"}),
    );
    fx.mock.push_text("wrote notes instead");
    fx.view
        .read_with(cx, |v, _| v.follow_up.clone())
        .update(cx, |i, cx| {
            i.set_text("Write notes instead of deploying", cx)
        });
    fx.view.update(cx, |v, cx| v.send_follow_up(cx));
    assert!(!fx.model.read_with(cx, |m, _| m.was_denied(&id)));
    wait_until(cx, "the follow-up run", |cx| {
        fx.model.read_with(cx, |m, _| {
            m.task(&id)
                .is_some_and(|t| t.status == TaskStatus::Done && t.attempts == 2)
        })
    });
    wait_until(cx, "the diff", |cx| {
        fx.model.read_with(cx, |m, _| m.totals(&id) == Some((1, 0)))
    });
    let worktree = fx
        .model
        .read_with(cx, |m, _| m.task(&id).expect("task").worktree.clone());
    assert!(worktree.join("notes.md").exists());
}

#[gpui::test]
fn apply_refuses_a_dirty_checkout_and_pr_waits_for_its_click(cx: &mut TestAppContext) {
    let (fx, cx) = fixture(3, None, cx);
    fx.mock.push_tool(
        "t1",
        "write_file",
        json!({"path": "b.txt", "content": "bee\n"}),
    );
    fx.mock.push_text("added b");
    let id = fx.launch("Add b", cx);
    fx.wait_status(&id, TaskStatus::Done, cx);
    cx.run_until_parked();

    // The user has uncommitted work: Apply is refused, nothing changes.
    std::fs::write(fx.root.join("a.txt"), "one\nTWO\n").expect("write");
    fx.view.update(cx, |v, cx| v.apply(ApplyMode::Squash, cx));
    wait_until(cx, "the refusal", |cx| {
        fx.notice(cx)
            .is_some_and(|n| n.starts_with("Apply refused"))
    });
    let notice = fx.notice(cx).expect("notice");
    assert!(
        notice.contains("Commit or stash your changes first"),
        "{notice}"
    );
    assert_eq!(fx.status(&id, cx), Some(TaskStatus::Done));
    assert!(!fx.root.join("b.txt").exists());
    assert!(fx.runner.calls().is_empty(), "no PR without its click");

    // Create PR: pushes to origin and opens the PR, on the click only.
    fx.view.update(cx, |v, cx| v.create_pr(cx));
    fx.wait_status(&id, TaskStatus::Applied, cx);
    let branch = fx
        .model
        .read_with(cx, |m, _| m.task(&id).expect("task").branch.clone());
    let calls = fx.runner.calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert_eq!(calls[0].0, "git");
    assert_eq!(calls[0].1, ["push", "-u", "origin", branch.as_str()]);
    assert_eq!(calls[1].0, "gh");
    assert_eq!(&calls[1].1[..2], ["pr", "create"]);
    let pr = fx
        .model
        .read_with(cx, |m, _| m.task(&id).expect("task").pr_url.clone());
    assert_eq!(pr.as_deref(), Some("https://github.com/o/r/pull/7"));
    cx.run_until_parked();

    // Clean up the applied task's worktree, then drop it from the list.
    let worktree = fx
        .model
        .read_with(cx, |m, _| m.task(&id).expect("task").worktree.clone());
    assert!(worktree.exists());
    fx.view.update(cx, |v, cx| v.clean_up(cx));
    wait_until(cx, "the clean-up", |_| !worktree.exists());
    fx.view.update(cx, |v, cx| v.forget(cx));
    cx.run_until_parked();
    wait_until(cx, "the task to go", |cx| {
        fx.model.read_with(cx, |m, _| m.tasks().is_empty())
    });
    assert!(fx.dir.path().exists());
}

#[gpui::test]
fn apply_merges_a_clean_checkout_and_discard_asks_first(cx: &mut TestAppContext) {
    let (fx, cx) = fixture(3, None, cx);
    fx.mock.push_tool(
        "t1",
        "write_file",
        json!({"path": "c.txt", "content": "sea\n"}),
    );
    fx.mock.push_text("added c");
    let applied = fx.launch("Add c", cx);
    fx.wait_status(&applied, TaskStatus::Done, cx);
    fx.view.update(cx, |v, cx| v.apply(ApplyMode::Merge, cx));
    fx.wait_status(&applied, TaskStatus::Applied, cx);
    assert!(fx.root.join("c.txt").exists());
    let notice = fx.notice(cx).expect("notice");
    assert!(notice.starts_with("Merged into main"), "{notice}");

    fx.mock.push_text("nothing");
    fx.view.update(cx, |v, cx| v.back(cx));
    let id = fx.launch("Throw away", cx);
    fx.wait_status(&id, TaskStatus::Done, cx);
    fx.view.update(cx, |v, cx| v.ask_discard(cx));
    cx.run_until_parked();
    assert_eq!(
        fx.status(&id, cx),
        Some(TaskStatus::Done),
        "not before the confirmation"
    );
    fx.view.update(cx, |v, cx| v.cancel_discard(cx));
    fx.view.update(cx, |v, cx| v.confirm_discard(cx));
    cx.run_until_parked();
    assert_eq!(fx.status(&id, cx), Some(TaskStatus::Done), "cancelled");
    fx.view.update(cx, |v, cx| v.ask_discard(cx));
    fx.view.update(cx, |v, cx| v.confirm_discard(cx));
    fx.wait_status(&id, TaskStatus::Discarded, cx);
    let worktree = fx
        .model
        .read_with(cx, |m, _| m.task(&id).expect("task").worktree.clone());
    assert!(!worktree.exists());
    assert!(fx.runner.calls().is_empty());
}
