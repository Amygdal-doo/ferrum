//! Headless tests of per-project settings (`.ferrum/editor.toml`, else
//! `.vscode/settings.json`), rulers / whitespace marks reaching the
//! editor, and *Application: Import from VS Code…* against a fake home
//! folder (never the real VS Code folders).

use std::path::{Path, PathBuf};

use ferrumeditor_core::whitespace::RenderWhitespace;
use gpui::{Entity, TestAppContext, VisualTestContext};

use crate::editor::EditorView;
use crate::settings::Settings;
use crate::tests::init_with_user_dir;
use crate::workspace::Workspace;

fn run(workspace: &Entity<Workspace>, name: &str, cx: &mut VisualTestContext) {
    workspace.update_in(cx, |w, window, cx| w.run_command(name, window, cx));
    cx.run_until_parked();
}

fn open(
    workspace: &Entity<Workspace>,
    path: &Path,
    cx: &mut VisualTestContext,
) -> Entity<EditorView> {
    let editor = workspace
        .update_in(cx, |w, window, cx| w.open_file(path, window, cx))
        .expect("editor");
    cx.run_until_parked();
    editor
}

fn tab_size(editor: &Entity<EditorView>, cx: &mut VisualTestContext) -> usize {
    editor.read_with(cx, |e, _| e.state.settings.tab_size)
}

fn active_path(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Option<PathBuf> {
    workspace.read_with(cx, |w, cx| {
        w.active_editor().and_then(|e| e.read(cx).path.clone())
    })
}

/// A project folder (canonical path) with a Rust file.
fn project() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("canonical");
    std::fs::write(root.join("main.rs"), "fn main() {}   \n").expect("write");
    (dir, root)
}

#[gpui::test]
fn project_settings_layer_over_the_config_and_reload_live(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().expect("tempdir");
    let (_dir, root) = project();
    std::fs::create_dir_all(root.join(".vscode")).expect("mkdir");
    std::fs::write(
        root.join(".vscode/settings.json"),
        r#"{ "editor.tabSize": 3, "editor.rulers": [72], "editor.fontSize": 40, // JSONC
             "[rust]": { "files.trimTrailingWhitespace": true }, }"#,
    )
    .expect("write");
    let (_elsewhere, other) = project();
    init_with_user_dir(cx, home.path());
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    workspace.update_in(cx, |w, window, cx| w.set_root(root.clone(), window, cx));

    // .vscode/settings.json: the per-project keys apply, the font does not.
    let editor = open(&workspace, &root.join("main.rs"), cx);
    assert_eq!(tab_size(&editor, cx), 3);
    editor.read_with(cx, |e, _| {
        assert_eq!(e.rulers, vec![72]);
        assert_eq!(e.render_whitespace, RenderWhitespace::None);
    });
    let font = cx.read(|cx| {
        cx.global::<Settings>()
            .config_for(Some(&root.join("main.rs")))
            .font_size
    });
    assert_eq!(font, 13.0);
    // Files outside the project keep the user's config.
    let outside = open(&workspace, &other.join("main.rs"), cx);
    assert_eq!(tab_size(&outside, cx), 4);
    assert!(outside.read_with(cx, |e, _| e.rulers.is_empty()));

    // Saving trims trailing whitespace for Rust in this project only.
    workspace.update_in(cx, |w, window, cx| {
        w.save_editor(editor.clone(), false, None, window, cx);
        w.save_editor(outside.clone(), false, None, window, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        std::fs::read_to_string(root.join("main.rs")).expect("read"),
        "fn main() {}\n"
    );
    assert_eq!(
        std::fs::read_to_string(other.join("main.rs")).expect("read"),
        "fn main() {}   \n"
    );

    // A .ferrum/editor.toml replaces .vscode/settings.json, live.
    std::fs::create_dir_all(root.join(".ferrum")).expect("mkdir");
    let file = root.join(".ferrum/editor.toml");
    std::fs::write(
        &file,
        "tab_size = 2\nrender_whitespace = \"all\"\n[languages.rust]\nrulers = [100]\n",
    )
    .expect("write");
    workspace.update_in(cx, |w, window, cx| {
        w.on_fs_changes(vec![file.clone()], window, cx)
    });
    assert_eq!(tab_size(&editor, cx), 2);
    editor.read_with(cx, |e, _| {
        assert_eq!(e.rulers, vec![100]);
        assert_eq!(e.render_whitespace, RenderWhitespace::All);
    });
    assert_eq!(tab_size(&outside, cx), 4);

    // Keys that are not per project are a notice, and ignored.
    std::fs::write(&file, "tab_size = 5\ntheme = \"ferrum-light\"\n").expect("write");
    workspace.update_in(cx, |w, window, cx| {
        w.on_fs_changes(vec![file.clone()], window, cx)
    });
    assert_eq!(tab_size(&editor, cx), 5);
    let notice = workspace.read_with(cx, |w, _| w.notice_message().map(|m| m.to_string()));
    assert!(notice.is_some_and(|n| n.contains("`theme` is not a per-project setting")));
    assert_eq!(
        cx.read(|cx| cx.global::<Settings>().theme_name()),
        "ferrum-dark"
    );

    // A change to the user's config.toml keeps the project layer on top.
    std::fs::write(
        home.path().join("editor/config.toml"),
        "tab_size = 8\nrulers = [80]\n",
    )
    .expect("write");
    workspace.update(cx, |w, cx| w.reload_settings(cx));
    assert_eq!(tab_size(&editor, cx), 5);
    assert_eq!(tab_size(&outside, cx), 8);
    assert_eq!(outside.read_with(cx, |e, _| e.rulers.clone()), vec![80]);

    // Removing the file falls back to .vscode/settings.json.
    std::fs::remove_file(&file).expect("rm");
    workspace.update_in(cx, |w, window, cx| {
        w.on_fs_changes(vec![file.clone()], window, cx)
    });
    assert_eq!(tab_size(&editor, cx), 3);
}

#[gpui::test]
fn open_project_config_creates_it_from_vscode_settings(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().expect("tempdir");
    let (_dir, root) = project();
    std::fs::create_dir_all(root.join(".vscode")).expect("mkdir");
    std::fs::write(
        root.join(".vscode/settings.json"),
        r#"{ "editor.tabSize": 3 }"#,
    )
    .expect("write");
    init_with_user_dir(cx, home.path());
    let (workspace, cx) = cx.add_window_view(Workspace::new);

    // No folder yet: nothing to open.
    run(&workspace, "application:open-project-config", cx);
    assert_eq!(active_path(&workspace, cx), None);

    workspace.update_in(cx, |w, window, cx| w.set_root(root.clone(), window, cx));
    run(&workspace, "application:open-project-config", cx);
    let file = root.join(".ferrum/editor.toml");
    assert_eq!(active_path(&workspace, cx), Some(file.clone()));
    let text = std::fs::read_to_string(&file).expect("created");
    assert!(
        text.contains("# From .vscode/settings.json:\ntab_size = 3\n"),
        "{text}"
    );
    // Now the project's own file is what counts, with the same values.
    let editor = open(&workspace, &root.join("main.rs"), cx);
    assert_eq!(tab_size(&editor, cx), 3);
    let source = cx.read(|cx| {
        cx.global::<Settings>()
            .project(&root)
            .and_then(|p| p.layer.source.clone())
    });
    assert!(matches!(
        source,
        Some(ferrumeditor_core::project_config::ProjectSource::Ferrum(_))
    ));
}

/// A fake home folder with VS Code's and Cursor's user folders.
fn vscode_home() -> tempfile::TempDir {
    let home = tempfile::tempdir().expect("tempdir");
    let base = if cfg!(target_os = "macos") {
        home.path().join("Library/Application Support")
    } else if cfg!(windows) {
        home.path().join("AppData/Roaming")
    } else {
        home.path().join(".config")
    };
    let user = base.join("Code/User");
    std::fs::create_dir_all(user.join("snippets")).expect("mkdir");
    std::fs::write(
        user.join("settings.json"),
        r#"{
            // from VS Code
            "editor.tabSize": 2,
            "editor.renderWhitespace": "boundary",
            "editor.rulers": [80],
            "workbench.colorTheme": "Default Light Modern",
            "editor.cursorBlinking": "phase",
        }"#,
    )
    .expect("write");
    std::fs::write(
        user.join("keybindings.json"),
        r#"[{ "key": "cmd+shift+d", "command": "editor.action.copyLinesDownAction" },
            { "key": "ctrl+shift+d", "command": "editor.action.copyLinesDownAction" }]"#,
    )
    .expect("write");
    std::fs::write(
        user.join("snippets/rust.json"),
        r#"{ "Debug": { "prefix": "dbgx", "body": "dbg!(${1:x});$0" } }"#,
    )
    .expect("write");
    std::fs::create_dir_all(base.join("Cursor/User")).expect("mkdir");
    home
}

#[gpui::test]
fn import_from_vscode_applies_settings_and_opens_the_report(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().expect("tempdir");
    let fake = vscode_home();
    let (_dir, root) = project();
    init_with_user_dir(cx, home.path());
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    workspace.update(cx, |w, _| w.vscode_home = Some(fake.path().to_path_buf()));
    workspace.update_in(cx, |w, window, cx| w.set_root(root.clone(), window, cx));
    let editor = open(&workspace, &root.join("main.rs"), cx);
    assert_eq!(tab_size(&editor, cx), 4);

    // Two editors found: the dialog asks which; Escape-free cancel closes it.
    run(&workspace, "application:import-from-vscode", cx);
    assert_eq!(
        workspace.read_with(cx, |w, _| w.import_dialog_sources()),
        Some(vec!["VS Code", "Cursor"])
    );
    let source = ferrumeditor_core::vscode_import::sources(fake.path()).remove(0);
    workspace.update_in(cx, |w, window, cx| w.run_vscode_import(&source, window, cx));
    cx.run_until_parked();
    assert_eq!(
        workspace.read_with(cx, |w, _| w.import_dialog_sources()),
        None
    );

    // Applied live: open editors, the theme, the keymap, the snippets.
    assert_eq!(tab_size(&editor, cx), 2);
    editor.read_with(cx, |e, _| {
        assert_eq!(e.rulers, vec![80]);
        assert_eq!(e.render_whitespace, RenderWhitespace::Boundary);
    });
    cx.read(|cx| {
        let settings = cx.global::<Settings>();
        assert_eq!(settings.theme_name(), "ferrum-light");
        assert!(settings.problems.is_empty(), "{:?}", settings.problems);
        let keys = settings.keymap.keys_for("editor:duplicate-lines");
        assert!(keys.len() >= 2, "{keys:?}");
        assert!(
            settings
                .snippets
                .for_language(ferrumeditor_core::language::Language::Rust)
                .iter()
                .any(|s| s.prefix == "dbgx" && s.body == "dbg!(${1:x});$0")
        );
    });

    // The report opens in a tab, and lists the skipped setting.
    let report = home
        .path()
        .join("editor")
        .join(ferrumeditor_core::vscode_import::REPORT_FILE);
    let report = report.canonicalize().expect("report written");
    assert_eq!(active_path(&workspace, cx), Some(report.clone()));
    assert!(
        std::fs::read_to_string(&report)
            .expect("read")
            .contains("editor.cursorBlinking")
    );
    let notice = workspace
        .read_with(cx, |w, _| w.notice_message().map(|m| m.to_string()))
        .unwrap_or_default();
    assert!(
        notice.starts_with("Imported from VS Code: 3 settings, 2 key bindings, 1 snippet"),
        "{notice}"
    );

    // Once more: nothing changes, nothing is backed up again.
    let config = std::fs::read_to_string(home.path().join("editor/config.toml")).expect("read");
    let backups = std::fs::read_dir(home.path().join("editor/backups"))
        .expect("backups")
        .count();
    workspace.update_in(cx, |w, window, cx| w.run_vscode_import(&source, window, cx));
    cx.run_until_parked();
    assert_eq!(
        std::fs::read_to_string(home.path().join("editor/config.toml")).expect("read"),
        config
    );
    assert_eq!(
        std::fs::read_dir(home.path().join("editor/backups"))
            .expect("backups")
            .count(),
        backups
    );
    let notice = workspace
        .read_with(cx, |w, _| w.notice_message().map(|m| m.to_string()))
        .unwrap_or_default();
    assert!(notice.contains("already up to date"), "{notice}");
}

#[gpui::test]
fn first_run_offers_the_import_once(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().expect("tempdir");
    let fake = vscode_home();
    init_with_user_dir(cx, home.path());
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    // No VS Code-like editor: no offer, and it may still come later.
    let empty = tempfile::tempdir().expect("tempdir");
    workspace.update(cx, |w, cx| {
        w.vscode_home = Some(empty.path().to_path_buf());
        w.offer_vscode_import(cx);
    });
    assert_eq!(
        workspace.read_with(cx, |w, _| w.import_dialog_sources()),
        None
    );

    workspace.update(cx, |w, cx| {
        w.vscode_home = Some(fake.path().to_path_buf());
        w.offer_vscode_import(cx);
    });
    assert_eq!(
        workspace.read_with(cx, |w, _| w.import_dialog_sources()),
        Some(vec!["VS Code", "Cursor"])
    );
    assert!(home.path().join("editor/vscode-import-offered").exists());
    // Escape dismisses it; it is not offered again.
    cx.simulate_keystrokes("escape");
    assert_eq!(
        workspace.read_with(cx, |w, _| w.import_dialog_sources()),
        None
    );
    workspace.update(cx, |w, cx| w.offer_vscode_import(cx));
    assert_eq!(
        workspace.read_with(cx, |w, _| w.import_dialog_sources()),
        None
    );
    // Nothing was imported.
    let config = std::fs::read_to_string(home.path().join("editor/config.toml")).expect("read");
    assert!(config.contains("tab_size = 4"));
}
