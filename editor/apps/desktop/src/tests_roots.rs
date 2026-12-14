//! Headless tests of multi-root workspaces: the tree's header per root,
//! adding and removing folders, workspace files (open, save, kept in step),
//! settings layered user → workspace file → root, the session with and
//! without a workspace file, and workspace files given as open targets.
//! Everything lives in temp folders; the user folder is a temp home.

use std::path::{Path, PathBuf};

use ferrumeditor_core::cli::OpenTarget;
use ferrumeditor_core::workspace_file;
use gpui::{Entity, TestAppContext, VisualTestContext};

use crate::settings::Settings;
use crate::tests::{init, init_with_user_dir};
use crate::workspace::{Root, Workspace};

/// A canonical temp folder holding `api/` (a git repo on `main`, with a
/// Rust file) and `web/` (no repo, with a script).
pub(crate) fn two_projects() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let base = dir.path().canonicalize().expect("canonical");
    let api = base.join("api");
    let web = base.join("web");
    std::fs::create_dir_all(api.join(".git")).expect("mkdir");
    std::fs::write(api.join(".git/HEAD"), "ref: refs/heads/main\n").expect("write");
    std::fs::create_dir_all(api.join("src")).expect("mkdir");
    std::fs::write(api.join("src/lib.rs"), "pub fn api() {}\n").expect("write");
    std::fs::create_dir_all(&web).expect("mkdir");
    std::fs::write(web.join("app.js"), "export const web = 1;\n").expect("write");
    (dir, api, web)
}

fn rows(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<(String, usize)> {
    let tree = workspace.read_with(cx, |w, _| w.tree()).expect("tree");
    tree.read_with(cx, |t, _| t.rows())
}

fn roots(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<PathBuf> {
    workspace.read_with(cx, |w, _| w.root_paths())
}

fn tab_size(workspace: &Entity<Workspace>, path: &Path, cx: &mut VisualTestContext) -> usize {
    let editor = workspace
        .update_in(cx, |w, window, cx| w.open_file(path, window, cx))
        .expect("editor");
    editor.read_with(cx, |e, _| e.state.settings.tab_size)
}

#[gpui::test]
fn two_roots_show_a_header_each_and_one_root_shows_none(cx: &mut TestAppContext) {
    init(cx);
    let (_dir, api, web) = two_projects();
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    workspace.update_in(cx, |w, window, cx| w.set_root(api.clone(), window, cx));
    // One root renders as before: its entries, no header.
    assert_eq!(rows(&workspace, cx), vec![("src".to_string(), 0)]);

    workspace.update_in(cx, |w, window, cx| w.add_root(web.clone(), window, cx));
    assert_eq!(roots(&workspace, cx), vec![api.clone(), web.clone()]);
    // `root` is still the first folder.
    workspace.read_with(cx, |w, _| {
        assert_eq!(w.root.as_deref(), Some(api.as_path()))
    });
    assert_eq!(
        rows(&workspace, cx),
        vec![
            ("# api (main)".to_string(), 0),
            ("src".to_string(), 1),
            ("# web".to_string(), 0),
            ("app.js".to_string(), 1),
        ]
    );
    // A header folds its root; the file opens from the other one.
    let tree = workspace.read_with(cx, |w, _| w.tree()).expect("tree");
    tree.update(cx, |t, cx| t.toggle_path(&api, cx));
    assert_eq!(
        rows(&workspace, cx),
        vec![
            ("# api (main)".to_string(), 0),
            ("# web".to_string(), 0),
            ("app.js".to_string(), 1),
        ]
    );
    // Revealing a file inside the folded root unfolds it.
    tree.update(cx, |t, cx| assert!(t.reveal(&api.join("src/lib.rs"), cx)));
    assert_eq!(rows(&workspace, cx).len(), 5);
    // Adding the same folder again changes nothing.
    workspace.update_in(cx, |w, window, cx| w.add_root(web.clone(), window, cx));
    assert_eq!(roots(&workspace, cx).len(), 2);
    assert!(
        workspace
            .read_with(cx, |w, _| w.notice_message())
            .is_some_and(|m| m.contains("already"))
    );
}

#[gpui::test]
fn a_root_header_menu_removes_the_folder(cx: &mut TestAppContext) {
    init(cx);
    let (_dir, api, web) = two_projects();
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    workspace.update_in(cx, |w, window, cx| {
        w.set_roots(vec![Root::new(&api), Root::new(&web)], window, cx)
    });
    let tree = workspace.read_with(cx, |w, _| w.tree()).expect("tree");
    // A plain folder has no such entry; a root's header has.
    tree.update(cx, |t, cx| t.open_menu(&api.join("src"), cx));
    let labels = tree.read_with(cx, |t, _| t.menu_labels());
    assert!(labels.contains(&"Rename"));
    assert!(!labels.contains(&"Remove Folder from Workspace"));
    tree.update(cx, |t, cx| t.open_menu(&api, cx));
    let labels = tree.read_with(cx, |t, _| t.menu_labels());
    assert!(labels.contains(&"Remove Folder from Workspace"));
    assert!(!labels.contains(&"Move to Trash"));
    tree.update(cx, |t, cx| t.click_menu("Remove Folder from Workspace", cx));
    cx.run_until_parked();
    assert_eq!(roots(&workspace, cx), vec![web.clone()]);
    assert!(api.is_dir(), "removing a root never touches the disk");
    workspace.read_with(cx, |w, _| {
        assert_eq!(w.root.as_deref(), Some(web.as_path()))
    });
    assert_eq!(rows(&workspace, cx), vec![("app.js".to_string(), 0)]);
    // The last folder stays.
    workspace.update_in(cx, |w, window, cx| w.remove_root(&web, window, cx));
    assert_eq!(roots(&workspace, cx), vec![web.clone()]);
}

#[gpui::test]
fn workspace_files_open_save_and_follow_the_folders(cx: &mut TestAppContext) {
    init(cx);
    let (dir, api, web) = two_projects();
    let base = dir.path().canonicalize().expect("canonical");
    // VS Code's file: JSON with comments, names and relative paths.
    let code = base.join("app.code-workspace");
    std::fs::write(
        &code,
        r#"{ "folders": [ { "path": "api", "name": "Backend" }, { "path": "./web" }, ], // jsonc
             "settings": { "editor.tabSize": 3 } }"#,
    )
    .expect("write");
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    assert!(workspace.update_in(cx, |w, window, cx| w.open_workspace_file(&code, window, cx)));
    assert_eq!(roots(&workspace, cx), vec![api.clone(), web.clone()]);
    workspace.read_with(cx, |w, _| {
        assert_eq!(w.workspace_file(), Some(code.as_path()));
        assert_eq!(w.roots()[0].name.as_deref(), Some("Backend"));
    });
    assert_eq!(rows(&workspace, cx)[0].0, "# Backend (main)");

    // Save As writes our own file (relative paths, names kept) and
    // switches to it.
    let saved = base.join("both");
    assert!(workspace.update(cx, |w, cx| w.save_workspace_as(&saved, cx)));
    let saved = base.join("both.ferrum-workspace");
    workspace.read_with(cx, |w, _| {
        assert_eq!(w.workspace_file(), Some(saved.as_path()))
    });
    let text = std::fs::read_to_string(&saved).expect("saved");
    assert!(text.contains("path = \"api\""), "{text}");
    let file = workspace_file::read(&saved).expect("read");
    assert_eq!(file.root_paths(), vec![api.clone(), web.clone()]);
    assert_eq!(file.roots[0].name.as_deref(), Some("Backend"));
    // The VS Code settings came along, as ours.
    assert_eq!(
        file.settings.get("tab_size").and_then(|v| v.as_integer()),
        Some(3)
    );

    // Adding / removing a folder keeps the .ferrum-workspace in step…
    let docs = base.join("docs");
    std::fs::create_dir_all(&docs).expect("mkdir");
    workspace.update_in(cx, |w, window, cx| w.add_root(docs.clone(), window, cx));
    let file = workspace_file::read(&saved).expect("read");
    assert_eq!(
        file.root_paths(),
        vec![api.clone(), web.clone(), docs.clone()]
    );
    workspace.update_in(cx, |w, window, cx| w.remove_root(&web, window, cx));
    let file = workspace_file::read(&saved).expect("read");
    assert_eq!(file.root_paths(), vec![api.clone(), docs.clone()]);
    // …but never rewrites VS Code's.
    workspace.update_in(cx, |w, window, cx| w.open_workspace_file(&code, window, cx));
    workspace.update_in(cx, |w, window, cx| w.add_root(docs.clone(), window, cx));
    assert!(
        std::fs::read_to_string(&code)
            .expect("read")
            .contains("jsonc")
    );

    // Open Folder leaves the workspace file.
    workspace.update_in(cx, |w, window, cx| w.set_root(web.clone(), window, cx));
    workspace.read_with(cx, |w, _| assert_eq!(w.workspace_file(), None));
    assert_eq!(roots(&workspace, cx), vec![web.clone()]);

    // A file listing no folder is refused.
    let empty = base.join("empty.ferrum-workspace");
    std::fs::write(&empty, "folders = []\n").expect("write");
    assert!(!workspace.update_in(cx, |w, window, cx| {
        w.open_workspace_file(&empty, window, cx)
    }));
    assert_eq!(roots(&workspace, cx), vec![web.clone()]);
}

#[gpui::test]
fn settings_layer_user_then_workspace_file_then_root(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().expect("tempdir");
    init_with_user_dir(cx, home.path());
    let (dir, api, web) = two_projects();
    let base = dir.path().canonicalize().expect("canonical");
    std::fs::create_dir_all(api.join(".ferrum")).expect("mkdir");
    std::fs::write(api.join(".ferrum/editor.toml"), "tab_size = 5\n").expect("write");
    let file = base.join("app.ferrum-workspace");
    std::fs::write(
        &file,
        "[[folders]]\npath = \"api\"\n[[folders]]\npath = \"web\"\n[settings]\ntab_size = 3\n",
    )
    .expect("write");
    let outside = base.join("notes.rs");
    std::fs::write(&outside, "fn x() {}\n").expect("write");
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    workspace.update_in(cx, |w, window, cx| w.open_workspace_file(&file, window, cx));
    // The root's own file wins, the workspace file covers the rest, and
    // files outside every root keep the user's config.
    assert_eq!(tab_size(&workspace, &api.join("src/lib.rs"), cx), 5);
    assert_eq!(tab_size(&workspace, &web.join("app.js"), cx), 3);
    let user = cx.read(|cx| cx.global::<Settings>().config.tab_size);
    assert_eq!(tab_size(&workspace, &outside, cx), user);
    // A change to a root's settings file is picked up for that root.
    std::fs::create_dir_all(web.join(".ferrum")).expect("mkdir");
    std::fs::write(web.join(".ferrum/editor.toml"), "tab_size = 7\n").expect("write");
    workspace.update_in(cx, |w, window, cx| {
        w.on_fs_changes(vec![web.join(".ferrum/editor.toml")], window, cx)
    });
    assert_eq!(tab_size(&workspace, &web.join("app.js"), cx), 7);
}

#[gpui::test]
fn sessions_bring_back_the_roots_with_and_without_a_workspace_file(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().expect("tempdir");
    init_with_user_dir(cx, home.path());
    let (dir, api, web) = two_projects();
    let base = dir.path().canonicalize().expect("canonical");
    let (first, cx) = cx.add_window_view(Workspace::new);
    // No workspace file: the folders alone.
    first.update_in(cx, |w, window, cx| {
        w.set_roots(vec![Root::new(&web), Root::new(&api)], window, cx);
        w.save_session(cx);
    });
    let (second, cx) = cx.add_window_view(Workspace::new);
    assert!(second.update_in(cx, |w, window, cx| w.restore_session(window, cx)));
    assert_eq!(roots(&second, cx), vec![web.clone(), api.clone()]);
    second.read_with(cx, |w, _| assert_eq!(w.workspace_file(), None));

    // With a workspace file: it comes back, names and settings included.
    let file = base.join("app.ferrum-workspace");
    std::fs::write(
        &file,
        "[[folders]]\npath = \"api\"\nname = \"Backend\"\n[[folders]]\npath = \"web\"\n",
    )
    .expect("write");
    second.update_in(cx, |w, window, cx| {
        w.open_workspace_file(&file, window, cx);
        w.save_session(cx);
    });
    let (third, cx) = cx.add_window_view(Workspace::new);
    assert!(third.update_in(cx, |w, window, cx| w.restore_session(window, cx)));
    assert_eq!(roots(&third, cx), vec![api.clone(), web.clone()]);
    third.read_with(cx, |w, _| {
        assert_eq!(w.workspace_file(), Some(file.as_path()));
        assert_eq!(w.roots()[0].name.as_deref(), Some("Backend"));
    });

    // One folder is saved as before: `folder`, no root list.
    third.update_in(cx, |w, window, cx| {
        w.set_root(api.clone(), window, cx);
        w.save_session(cx);
    });
    let session = cx.read(|cx| {
        let path = cx
            .global::<Settings>()
            .files
            .as_ref()
            .expect("files")
            .session
            .clone();
        ferrumeditor_core::session::load(&path)
    });
    assert_eq!(session.folder.as_deref(), Some(api.as_path()));
    assert!(session.roots.is_empty());
    assert_eq!(session.workspace_file, None);
}

#[gpui::test]
fn a_workspace_file_opens_as_a_target(cx: &mut TestAppContext) {
    init(cx);
    let (dir, api, web) = two_projects();
    let base = dir.path().canonicalize().expect("canonical");
    let file = base.join("app.code-workspace");
    std::fs::write(&file, r#"{"folders":[{"path":"web"},{"path":"api"}]}"#).expect("write");
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let lib = api.join("src/lib.rs");
    let target = |path: &Path| OpenTarget {
        path: path.to_path_buf(),
        line: None,
        column: None,
    };
    workspace.update_in(cx, |w, window, cx| {
        w.open_targets(vec![target(&file), target(&lib)], window, cx)
    });
    assert_eq!(roots(&workspace, cx), vec![web.clone(), api.clone()]);
    let active = workspace.read_with(cx, |w, cx| w.active_path(cx));
    assert_eq!(active.as_deref(), Some(lib.as_path()));
}
