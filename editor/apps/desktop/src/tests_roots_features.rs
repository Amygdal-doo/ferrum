//! Headless tests of features across the roots of a multi-root workspace:
//! the file finder and Search Everywhere's files, find in files (panel and
//! modal) labelled by root, tasks from every root running in their own,
//! and git following the active file's repository.

use gpui::{Entity, TestAppContext, VisualTestContext};

use crate::picker::PickerKind;
use crate::tests::init;
use crate::tests_roots::two_projects;
use crate::workspace::{Root, Workspace};

/// A window on `api` and `web` (see `two_projects`).
fn two_root_window(
    cx: &mut TestAppContext,
) -> (
    Entity<Workspace>,
    &mut VisualTestContext,
    tempfile::TempDir,
    std::path::PathBuf,
    std::path::PathBuf,
) {
    init(cx);
    let (dir, api, web) = two_projects();
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    workspace.update_in(cx, |w, window, cx| {
        w.set_roots(vec![Root::new(&api), Root::new(&web)], window, cx)
    });
    (workspace, cx, dir, api, web)
}

#[gpui::test]
fn quick_open_and_search_everywhere_list_every_root(cx: &mut TestAppContext) {
    let (workspace, cx, _dir, _api, web) = two_root_window(cx);
    workspace.update_in(cx, |w, window, cx| {
        w.run_command("fuzzy-finder:toggle-file-finder", window, cx)
    });
    cx.run_until_parked();
    let picker = workspace.read_with(cx, |w, _| w.picker()).expect("picker");
    assert_eq!(picker.read_with(cx, |p, _| p.kind()), PickerKind::Files);
    let mut items = picker.read_with(cx, |p, _| p.labels_and_details());
    items.sort();
    // Each file says which root it is in.
    assert_eq!(
        items,
        vec![
            ("app.js".to_string(), "web".to_string()),
            ("src/lib.rs".to_string(), "api".to_string()),
        ]
    );
    let mut files = workspace.read_with(cx, |w, _| w.search_files());
    files.sort();
    assert_eq!(files, items);
    // Picking one opens it from its root.
    workspace.update_in(cx, |w, window, cx| {
        w.run_command("fuzzy-finder:toggle-file-finder", window, cx)
    });
    assert!(!workspace.read_with(cx, |w, _| w.picker_open()));
    let opened = workspace.update_in(cx, |w, window, cx| {
        w.open_file(&web.join("app.js"), window, cx)
    });
    assert!(opened.is_some());
}

#[gpui::test]
fn find_in_files_searches_every_root_by_label(cx: &mut TestAppContext) {
    let (workspace, cx, _dir, api, web) = two_root_window(cx);
    std::fs::write(web.join("app.js"), "// needle\n").expect("write");
    std::fs::write(api.join("src/lib.rs"), "fn needle() {}\n").expect("write");
    // The modal's text search: one hit per root, labelled by root.
    let hits = workspace
        .read_with(cx, |w, _| w.text_search("needle"))
        .expect("search");
    assert_eq!(
        hits,
        vec![
            ("api/src/lib.rs".to_string(), "fn needle() {}".to_string()),
            ("web/app.js".to_string(), "// needle".to_string()),
        ]
    );
    // The panel: files grouped by root, in root order.
    let panel = workspace.read_with(cx, |w, _| w.project_find().clone());
    panel.update(cx, |p, cx| {
        p.input.update(cx, |i, cx| i.set_text("needle", cx));
        p.search(cx);
    });
    cx.run_until_parked();
    assert_eq!(
        panel.read_with(cx, |p, _| p.status()).as_ref(),
        "2 results in 2 files"
    );
    assert_eq!(
        panel.read_with(cx, |p, _| p.file_labels()),
        vec!["api/src/lib.rs", "web/app.js"]
    );
    // One root: labels stay relative, as before.
    workspace.update_in(cx, |w, window, cx| w.set_root(web.clone(), window, cx));
    let hits = workspace
        .read_with(cx, |w, _| w.text_search("needle"))
        .expect("search");
    assert_eq!(hits[0].0, "app.js");
}

#[gpui::test]
fn tasks_come_from_every_root_and_run_there(cx: &mut TestAppContext) {
    let (workspace, cx, _dir, api, web) = two_root_window(cx);
    std::fs::write(api.join("Cargo.toml"), "[package]\nname = \"api\"\n").expect("write");
    std::fs::write(web.join("go.mod"), "module web\n").expect("write");
    let tasks = workspace.read_with(cx, |w, _| w.tasks());
    let build = tasks
        .iter()
        .find(|t| t.label == "api: cargo build")
        .expect("api build");
    assert_eq!(build.cwd, api);
    assert!(build.default_build);
    let go = tasks
        .iter()
        .find(|t| t.label == "web: go build ./...")
        .expect("web build");
    assert_eq!(go.cwd, web);
    assert!(!go.default_build);
    // One root: labels as before.
    workspace.update_in(cx, |w, window, cx| w.set_root(web.clone(), window, cx));
    let tasks = workspace.read_with(cx, |w, _| w.tasks());
    assert!(tasks.iter().any(|t| t.label == "go build ./..."));
}

#[gpui::test]
fn git_follows_the_active_files_repository(cx: &mut TestAppContext) {
    let (workspace, cx, _dir, api, web) = two_root_window(cx);
    // `web` gets a repository of its own on another branch.
    std::fs::create_dir_all(web.join(".git")).expect("mkdir");
    std::fs::write(web.join(".git/HEAD"), "ref: refs/heads/feature\n").expect("write");
    // No file open: the first root.
    workspace.read_with(cx, |w, _| assert_eq!(w.git_repo(), Some(api.clone())));
    workspace.update_in(cx, |w, window, cx| {
        w.open_file(&web.join("app.js"), window, cx);
    });
    let branch = workspace.update(cx, |w, cx| w.active_branch(cx));
    assert_eq!(branch.as_deref(), Some("feature"));
    workspace.read_with(cx, |w, _| assert_eq!(w.git_repo(), Some(web.clone())));
    workspace.update_in(cx, |w, window, cx| {
        w.open_file(&api.join("src/lib.rs"), window, cx);
    });
    let branch = workspace.update(cx, |w, cx| w.active_branch(cx));
    assert_eq!(branch.as_deref(), Some("main"));
    workspace.read_with(cx, |w, _| assert_eq!(w.git_repo(), Some(api.clone())));
    // The status bar's path names the root.
    let shown = workspace.read_with(cx, |w, _| w.display_path(&api.join("src/lib.rs")));
    assert_eq!(shown, "api/src/lib.rs");
    // One root: no branch in the status bar (the project bar has it).
    workspace.update_in(cx, |w, window, cx| w.set_root(api.clone(), window, cx));
    let branch = workspace.update(cx, |w, cx| w.active_branch(cx));
    assert_eq!(branch, None);
    let shown = workspace.read_with(cx, |w, _| w.display_path(&api.join("src/lib.rs")));
    assert_eq!(shown, "src/lib.rs");
}
