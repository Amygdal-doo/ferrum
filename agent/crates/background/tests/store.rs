//! Saving and loading tasks and logs.

use std::path::PathBuf;

use chrono::Utc;
use ferrumagent_background::model::{BackgroundTask, LogEntry, LogKind, TaskStatus, new_id};
use ferrumagent_background::store::TaskStore;

fn task(status: TaskStatus) -> BackgroundTask {
    let now = Utc::now();
    BackgroundTask {
        id: new_id(),
        title: "Add tests".into(),
        prompt: "Add tests for the parser".into(),
        agent: None,
        repo: PathBuf::from("/repo"),
        base_ref: "main".into(),
        base_sha: "abc".into(),
        branch: "ferrum/agent/add-tests-1234".into(),
        worktree: PathBuf::from("/wt"),
        thread_id: Some("t".into()),
        status,
        usage: Default::default(),
        cost: None,
        created: now,
        updated: now,
        started: None,
        finished: None,
        outcome: None,
        error: None,
        pr_url: None,
        commit: None,
        question: None,
        attempts: 1,
    }
}

#[test]
fn round_trip_and_running_becomes_interrupted() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = TaskStore::new(&dir.path().join("state"));
    assert!(store.load().expect("no file yet").is_empty());

    let statuses = [
        TaskStatus::Queued,
        TaskStatus::SettingUp,
        TaskStatus::Running,
        TaskStatus::NeedsInput,
        TaskStatus::Done,
        TaskStatus::Failed,
    ];
    let mut question = task(TaskStatus::NeedsInput);
    question.question = Some("run rm?".into());
    let mut tasks: Vec<_> = statuses.iter().map(|s| task(*s)).collect();
    tasks[3] = question;
    store.save(&tasks).expect("save");
    assert!(!store.dir().join(".tasks.json.ferrum-tmp").exists());

    let loaded = store.load().expect("load");
    let got: Vec<_> = loaded.iter().map(|t| t.status).collect();
    assert_eq!(
        got,
        [
            TaskStatus::Queued,
            TaskStatus::Interrupted,
            TaskStatus::Interrupted,
            TaskStatus::Interrupted,
            TaskStatus::Done,
            TaskStatus::Failed,
        ]
    );
    assert_eq!(loaded[3].question, None);
    assert_eq!(loaded[0].id, tasks[0].id);
    assert_eq!(loaded[4], tasks[4], "finished tasks load unchanged");
}

#[test]
fn a_corrupt_file_is_an_error() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = TaskStore::new(dir.path());
    std::fs::write(store.tasks_file(), "{ nope").expect("write");
    assert!(store.load().is_err());
}

#[test]
fn logs_append_and_skip_torn_lines() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = TaskStore::new(dir.path());
    assert!(store.read_log("x").is_empty());
    let a = LogEntry::now(LogKind::Status {
        status: TaskStatus::Running,
    });
    let b = LogEntry::now(LogKind::Text {
        text: "hello".into(),
    });
    store.append_log("x", &a).expect("append");
    store.append_log("x", &b).expect("append");
    // A write cut short by a crash.
    let mut text = std::fs::read_to_string(store.log_file("x")).expect("read");
    text.push_str("{\"at\":");
    std::fs::write(store.log_file("x"), text).expect("write");
    assert_eq!(store.read_log("x"), [a, b]);
    store.remove_log("x");
    assert!(store.read_log("x").is_empty());
}
