//! The scheduler and runner end to end with the scripted mock provider.

mod common;

use std::time::Duration;

use common::{Harness, head, read, run};
use ferrumagent_background::model::{LogKind, TaskStatus, TaskUpdate};
use ferrumagent_background::scheduler::Scheduler;
use ferrumagent_core::permissions::Decision;
use serde_json::json;

#[test]
fn a_task_edits_in_its_worktree_and_commits_on_its_branch() {
    let h = Harness::new(3, None);
    let mut updates = h.scheduler.subscribe();
    h.mock.push_tool(
        "t1",
        "write_file",
        json!({"path": "new.txt", "content": "hello\n"}),
    );
    h.mock.push_tool(
        "t2",
        "edit_file",
        json!({"path": "a.txt", "old_string": "two", "new_string": "TWO"}),
    );
    h.mock.push_text("All done.");
    let base = head(&h.root);
    let task = h.launch("Add a greeting file");
    assert_eq!(task.base_ref, "main");
    assert_eq!(task.base_sha, base);
    assert!(
        task.branch.starts_with("ferrum/agent/add-a-greeting-file-"),
        "{}",
        task.branch
    );

    let done = h.wait(&task.id, TaskStatus::Done);
    let sha = done.commit.clone().expect("a commit");
    assert_eq!(run(&h.root, &["rev-parse", &done.branch]).trim(), sha);
    assert_eq!(
        run(&h.root, &["rev-parse", &format!("{sha}^")]).trim(),
        base,
        "one commit on top of the base"
    );
    let files = run(&h.root, &["show", "--name-only", "--format=", &sha]);
    assert_eq!(files.lines().collect::<Vec<_>>(), ["a.txt", "new.txt"]);
    assert!(run(&h.root, &["log", "-1", "--format=%B", &sha]).contains("Add a greeting file"));

    // The user's checkout did not move.
    assert_eq!(head(&h.root), base);
    assert!(!h.root.join("new.txt").exists());
    assert_eq!(read(&h.root.join("a.txt")), "one\ntwo\nthree\n");
    assert!(
        done.worktree.starts_with(h.dir.path().join("worktrees")),
        "{}",
        done.worktree.display()
    );
    assert!(done.thread_id.is_some());
    assert_eq!(done.usage.input_tokens, 30);
    assert_eq!(done.attempts, 1);
    assert!(done.started.is_some() && done.finished.is_some());

    // The log: statuses, the edits, the text, the commit.
    let log = h.scheduler.log(&task.id);
    let statuses: Vec<_> = log
        .iter()
        .filter_map(|e| match &e.kind {
            LogKind::Status { status } => Some(*status),
            _ => None,
        })
        .collect();
    assert_eq!(
        statuses,
        [TaskStatus::SettingUp, TaskStatus::Running, TaskStatus::Done]
    );
    assert!(log.iter().any(|e| e.kind
        == LogKind::Text {
            text: "All done.".into()
        }));
    assert!(log.iter().any(|e| matches!(&e.kind,
        LogKind::Permission { request, allowed: Some(true) } if request.tool == "write_file")));
    assert!(
        log.iter()
            .any(|e| e.kind == LogKind::Commit { sha: sha.clone() })
    );

    // Subscribers heard it all.
    let mut seen = Vec::new();
    while let Ok(update) = updates.try_recv() {
        seen.push(update);
    }
    assert!(
        seen.iter()
            .any(|u| matches!(u, TaskUpdate::Task(t) if t.status == TaskStatus::Done))
    );
    assert!(seen.iter().any(|u| matches!(u, TaskUpdate::Thread { .. })));
    assert!(seen.iter().any(|u| matches!(u, TaskUpdate::Log { .. })));

    // Saved: a new scheduler on the same state sees the finished task.
    let again = Scheduler::open(h.config.clone()).expect("reopen");
    assert_eq!(again.task(&task.id).expect("task").status, TaskStatus::Done);
}

#[test]
fn no_more_than_max_parallel_run_at_once() {
    let h = Harness::new(2, Some(Duration::from_millis(80)));
    for _ in 0..5 {
        h.mock.push_text("ok");
    }
    let ids: Vec<String> = (0..5).map(|i| h.launch(&format!("task {i}")).id).collect();
    let mut most = 0;
    let mut saw_queue = false;
    h.wait_for("every task to finish", || {
        let tasks = h.scheduler.tasks();
        let active = tasks.iter().filter(|t| t.status.is_active()).count();
        most = most.max(active);
        saw_queue |= tasks.iter().any(|t| t.status == TaskStatus::Queued) && active == 2;
        tasks
            .iter()
            .all(|t| t.status == TaskStatus::Done)
            .then_some(())
    });
    assert!(most <= 2, "{most} ran at once");
    assert!(saw_queue, "tasks waited in the queue");
    // FIFO: started in launch order.
    let started: Vec<_> = ids
        .iter()
        .map(|id| h.task(id).started.expect("started"))
        .collect();
    assert!(started.windows(2).all(|w| w[0] <= w[1]), "{started:?}");
}

#[test]
fn a_repo_can_lower_its_own_limit() {
    let h = Harness::new(3, Some(Duration::from_millis(60)));
    h.write_config("max_parallel = 1\n");
    for _ in 0..3 {
        h.mock.push_text("ok");
    }
    for i in 0..3 {
        h.launch(&format!("task {i}"));
    }
    let mut most = 0;
    h.wait_for("every task to finish", || {
        let tasks = h.scheduler.tasks();
        most = most.max(tasks.iter().filter(|t| t.status.is_active()).count());
        tasks
            .iter()
            .all(|t| t.status == TaskStatus::Done)
            .then_some(())
    });
    assert_eq!(most, 1);
}

#[test]
fn stop_then_resume_continues_the_same_thread() {
    let h = Harness::new(3, Some(Duration::from_millis(400)));
    h.mock.push_text("slow first answer");
    let task = h.launch("Do a slow thing");
    let running = h.wait(&task.id, TaskStatus::Running);
    h.scheduler.stop(&task.id).expect("stop");
    let stopped = h.wait(&task.id, TaskStatus::Stopped);
    assert_eq!(stopped.commit, None);
    assert!(stopped.worktree.exists(), "the worktree is kept");
    assert!(h.scheduler.stop(&task.id).is_err(), "not running any more");

    h.mock.push_text("finished");
    h.scheduler.resume(&task.id).expect("resume");
    let done = h.wait(&task.id, TaskStatus::Done);
    assert_eq!(done.thread_id, running.thread_id, "same thread");
    assert_eq!(done.attempts, 2);
    let requests = h.mock.requests();
    let last = requests.last().expect("a request");
    let texts: Vec<String> = last.messages.iter().map(|m| format!("{m:?}")).collect();
    assert!(
        texts.iter().any(|t| t.contains("Continue the task")),
        "{texts:?}"
    );
    assert!(h.scheduler.resume(&task.id).is_err(), "Done cannot resume");
}

#[test]
fn a_queued_task_stops_at_once() {
    let h = Harness::new(1, Some(Duration::from_millis(300)));
    h.mock.push_text("first");
    let first = h.launch("first");
    let second = h.launch("second");
    h.wait(&first.id, TaskStatus::Running);
    assert_eq!(h.task(&second.id).status, TaskStatus::Queued);
    h.scheduler.stop(&second.id).expect("stop");
    assert_eq!(h.task(&second.id).status, TaskStatus::Stopped);
    h.wait(&first.id, TaskStatus::Done);
    assert_eq!(
        h.task(&second.id).status,
        TaskStatus::Stopped,
        "never started"
    );
    assert!(!h.task(&second.id).worktree.exists());
}

#[test]
fn a_failed_task_can_be_resumed_and_retried() {
    let h = Harness::new(3, None);
    // Nothing scripted: the provider fails.
    let task = h.launch("Break");
    let failed = h.wait(&task.id, TaskStatus::Failed);
    assert!(
        failed
            .error
            .as_deref()
            .unwrap_or("")
            .contains("mock script is empty"),
        "{:?}",
        failed.error
    );

    h.mock.push_tool(
        "t1",
        "write_file",
        json!({"path": "first.txt", "content": "1"}),
    );
    h.mock.push_text("ok");
    h.scheduler.resume(&task.id).expect("resume");
    let done = h.wait(&task.id, TaskStatus::Done);
    assert_eq!(done.error, None);
    assert!(done.worktree.join("first.txt").exists());

    // Retry: a fresh worktree and branch from the base, a new thread.
    h.mock.push_text("nothing to change");
    h.scheduler.retry(&task.id).expect("retry");
    let again = h.wait(&task.id, TaskStatus::Done);
    assert_ne!(again.thread_id, done.thread_id);
    assert!(!again.worktree.join("first.txt").exists());
    assert_eq!(again.commit, None, "nothing was committed");
    assert_eq!(
        run(&h.root, &["rev-parse", &again.branch]).trim(),
        again.base_sha
    );
    assert_eq!(again.attempts, 3);
}

#[test]
fn commands_outside_the_allowlist_wait_for_the_user() {
    let h = Harness::new(3, None);
    h.write_config("allow_commands = [\"echo ok\"]\n");
    h.mock
        .push_tool("t1", "run_command", json!({"command": "echo ok"}));
    h.mock.push_tool(
        "t2",
        "run_command",
        json!({"command": "touch allowed-by-user"}),
    );
    h.mock.push_tool(
        "t3",
        "write_file",
        json!({"path": "../escape.txt", "content": "x"}),
    );
    h.mock.push_text("done");
    let task = h.launch("Run things");

    let waiting = h.wait(&task.id, TaskStatus::NeedsInput);
    let question = waiting.question.expect("a question");
    assert!(question.starts_with("Allow "), "{question}");
    let open = h.scheduler.open_permissions(&task.id);
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].input["command"], "touch allowed-by-user");
    h.scheduler
        .respond(&task.id, open[0].id, Decision::AllowOnce)
        .expect("respond");
    assert!(
        h.scheduler
            .respond(&task.id, open[0].id, Decision::Deny)
            .is_err(),
        "answered already"
    );

    // The write outside the worktree asks too.
    let open = h.wait_for("the write prompt", || {
        let open = h.scheduler.open_permissions(&task.id);
        let waiting = h.task(&task.id).status == TaskStatus::NeedsInput;
        (waiting && !open.is_empty() && open[0].tool == "write_file").then_some(open)
    });
    // A denial ends the agent's turn (the core hands control back).
    h.scheduler
        .respond(&task.id, open[0].id, Decision::Deny)
        .expect("respond");

    let done = h.wait(&task.id, TaskStatus::Done);
    assert!(done.worktree.join("allowed-by-user").exists());
    assert_eq!(h.mock.remaining(), 1, "the turn ended at the denial");
    assert!(!h.dir.path().join("escape.txt").exists());
    let log = h.scheduler.log(&task.id);
    let decided: Vec<_> = log
        .iter()
        .filter_map(|e| match &e.kind {
            LogKind::Permission { request, allowed } => Some((request.tool.clone(), *allowed)),
            _ => None,
        })
        .collect();
    assert_eq!(
        decided,
        [
            ("run_command".to_string(), Some(true)),
            ("run_command".to_string(), None),
            ("write_file".to_string(), None),
        ]
    );
    let statuses: Vec<_> = log
        .iter()
        .filter_map(|e| match &e.kind {
            LogKind::Status { status } => Some(*status),
            _ => None,
        })
        .collect();
    assert!(statuses.contains(&TaskStatus::NeedsInput));
}

#[test]
fn setup_commands_run_with_the_repos_env() {
    let h = Harness::new(3, None);
    h.write_config(
        "setup = [\"printf \\\"$GREETING\\\" > setup.txt\"]\n[env]\nGREETING = \"hi there\"\n",
    );
    h.mock.push_tool(
        "t1",
        "run_command",
        json!({"command": "printf \"$GREETING\""}),
    );
    h.mock.push_text("ok");
    let task = h.launch("Use the env");
    // Not allowlisted: answer it ourselves to see the env in the output.
    let open = h.wait_for("the command prompt", || {
        let open = h.scheduler.open_permissions(&task.id);
        (!open.is_empty()).then_some(open)
    });
    h.scheduler
        .respond(&task.id, open[0].id, Decision::AllowOnce)
        .expect("respond");
    let done = h.wait(&task.id, TaskStatus::Done);
    assert_eq!(read(&done.worktree.join("setup.txt")), "hi there");
    let log = h.scheduler.log(&task.id);
    assert!(log.iter().any(|e| matches!(
        &e.kind,
        LogKind::Setup {
            exit_code: Some(0),
            ..
        }
    )));
    assert!(log.iter().any(|e| matches!(&e.kind,
        LogKind::Thread { event: ferrumagent_core::thread::ThreadEvent::ToolCallUpdated { output: Some(out), .. } }
            if out.contains("hi there"))));
}

#[test]
fn a_failing_setup_fails_the_task() {
    let h = Harness::new(3, None);
    h.write_config("setup = [\"echo broken; exit 3\"]\n");
    let task = h.launch("Never runs");
    let failed = h.wait(&task.id, TaskStatus::Failed);
    let error = failed.error.expect("error");
    assert!(error.contains("exited with 3"), "{error}");
    assert!(failed.thread_id.is_none(), "no session was opened");
    assert!(h.scheduler.log(&task.id).iter().any(|e| matches!(&e.kind,
        LogKind::Setup { exit_code: Some(3), output, .. } if output.contains("broken"))));
}

#[test]
fn repo_worktrees_are_kept_out_of_git_status() {
    let h = Harness::new(3, None);
    h.write_config("worktrees = \"repo\"\nbranch_prefix = \"bots\"\n");
    h.mock.push_text("ok");
    let task = h.launch("Inside");
    assert!(task.worktree.starts_with(h.root.join(".ferrum/worktrees")));
    assert!(task.branch.starts_with("bots/inside-"));
    h.wait(&task.id, TaskStatus::Done);
    assert_eq!(run(&h.root, &["status", "--porcelain"]), "");
}

#[test]
fn launching_needs_a_prompt_and_a_repository() {
    let h = Harness::new(3, None);
    assert!(h.scheduler.launch(Default::default()).is_err());
    let elsewhere = tempfile::tempdir().expect("tempdir");
    let err = h
        .scheduler
        .launch(ferrumagent_background::LaunchRequest {
            repo: elsewhere.path().to_path_buf(),
            prompt: "x".into(),
            ..Default::default()
        })
        .expect_err("not a repository");
    assert!(err.contains("not in a git repository"), "{err}");
    assert!(h.scheduler.tasks().is_empty());
}

#[test]
fn a_follow_up_continues_a_done_task_in_its_thread() {
    let h = Harness::new(3, None);
    h.mock.push_text("first pass");
    let task = h.launch("Write the docs");
    let done = h.wait(&task.id, TaskStatus::Done);
    assert!(
        h.scheduler.follow_up(&task.id, "  ").is_err(),
        "empty follow-up"
    );

    h.mock.push_tool(
        "t1",
        "write_file",
        json!({"path": "docs.md", "content": "# Docs\n"}),
    );
    h.mock.push_text("added them");
    h.scheduler
        .follow_up(&task.id, "Also add docs.md")
        .expect("follow up");
    let again = h.wait_for("the second run", || {
        let t = h.task(&task.id);
        (t.status == TaskStatus::Done && t.attempts == 2).then_some(t)
    });
    assert_eq!(again.thread_id, done.thread_id, "same thread");
    assert!(again.worktree.join("docs.md").exists());
    let requests = h.mock.requests();
    let last = requests.last().expect("a request");
    let texts = format!("{:?}", last.messages);
    assert!(texts.contains("Also add docs.md"), "{texts}");
    assert!(!texts.contains("Continue the task"), "{texts}");
    let log = h.scheduler.log(&task.id);
    assert!(log.iter().any(|e| matches!(&e.kind,
        LogKind::Notice { message } if message == "Follow-up: Also add docs.md")));

    // Discarded tasks are finished for good.
    h.scheduler.discard(&task.id).expect("discard");
    assert!(h.scheduler.follow_up(&task.id, "more").is_err());
}

#[test]
fn a_task_can_start_from_another_branch() {
    let h = Harness::new(3, None);
    run(&h.root, &["branch", "develop"]);
    run(&h.root, &["commit", "-q", "--allow-empty", "-m", "on main"]);
    let develop = run(&h.root, &["rev-parse", "develop"]).trim().to_string();
    assert_eq!(
        ferrumagent_background::git::branches(&h.root).expect("branches"),
        ["develop", "main"]
    );
    h.mock.push_text("ok");
    let task = h
        .scheduler
        .launch(ferrumagent_background::LaunchRequest {
            repo: h.root.clone(),
            prompt: "On develop".into(),
            base: Some("develop".into()),
            ..Default::default()
        })
        .expect("launch");
    assert_eq!(task.base_ref, "develop");
    assert_eq!(task.base_sha, develop);
    h.wait(&task.id, TaskStatus::Done);
    let err = h
        .scheduler
        .launch(ferrumagent_background::LaunchRequest {
            repo: h.root.clone(),
            prompt: "x".into(),
            base: Some("nope".into()),
            ..Default::default()
        })
        .expect_err("no such branch");
    assert!(err.contains("no branch or commit named nope"), "{err}");
}
