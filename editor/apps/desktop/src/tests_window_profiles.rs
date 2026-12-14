//! Headless tests of per-window profiles: two windows on different
//! profiles draw their own themes, switching one window leaves the others
//! (key bindings follow the window in front), Switch All Windows moves
//! every window, the session keeps the profile of the window it was saved
//! from, and a settings file change reloads only the profiles reading it.

use std::path::Path;

use ferrum_ui::theme::ActiveTheme;
use ferrumeditor_core::paths::UserFiles;
use ferrumeditor_core::{profiles, session};
use gpui::{AnyWindowHandle, Context, Entity, TestAppContext, Window};

use crate::actions::RunCommand;
use crate::settings::{self, MAC, Settings};
use crate::tests::{init_with_user_dir, primary};
use crate::windows;
use crate::workspace::Workspace;

fn root(home: &Path) -> UserFiles {
    UserFiles::new(home.join("editor"))
}

/// A profile `name` whose config is `config`.
fn make_profile(home: &Path, name: &str, config: &str) -> UserFiles {
    let root = root(home);
    profiles::create_empty(&root, name, &Settings::default_commands(), MAC).expect("create");
    let files = profiles::user_files(&root, name).expect("files");
    std::fs::write(&files.config, config).expect("write");
    files
}

/// "Work": a light theme and ⌘D bound to duplicate lines.
fn make_work_profile(home: &Path) -> UserFiles {
    let files = make_profile(home, "Work", "theme = \"ferrum-light\"\n");
    let mut keymap = std::fs::read_to_string(&files.keymap).expect("keymap");
    keymap.push_str(&format!(
        "\"{}\" = \"editor:duplicate-lines\"\n",
        primary("cmd-d")
    ));
    std::fs::write(&files.keymap, keymap).expect("write");
    files
}

/// Opens a workspace window, on the profile of the window in front.
fn open(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<Workspace>) {
    let handle = cx.update(|cx| {
        cx.open_window(gpui::WindowOptions::default(), |window, cx| {
            windows::build_workspace(Vec::new(), false, &[], window, cx)
        })
        .expect("window")
    });
    cx.run_until_parked();
    let workspace = handle.update(cx, |_, _, cx| cx.entity()).expect("window");
    (handle.into(), workspace)
}

/// Runs `f` on the workspace of window `handle`.
fn with<R>(
    (handle, workspace): &(AnyWindowHandle, Entity<Workspace>),
    cx: &mut TestAppContext,
    f: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) -> R,
) -> R {
    let result = cx
        .update(|cx| {
            handle.update(cx, |_, window, cx| {
                workspace.update(cx, |w, cx| f(w, window, cx))
            })
        })
        .expect("window");
    cx.run_until_parked();
    result
}

fn profile(window: &(AnyWindowHandle, Entity<Workspace>), cx: &mut TestAppContext) -> String {
    let id = window.0.window_id();
    cx.read(|cx| settings::in_window(Some(id), cx).profile.clone())
}

fn theme(window: &(AnyWindowHandle, Entity<Workspace>), cx: &mut TestAppContext) -> String {
    let id = window.0.window_id();
    cx.read(|cx| settings::in_window(Some(id), cx).theme_name())
}

/// Draws the window; returns the chrome theme it drew with.
fn draw(window: &(AnyWindowHandle, Entity<Workspace>), cx: &mut TestAppContext) -> String {
    cx.update(|cx| {
        window
            .0
            .update(cx, |_, window, cx| window.draw(cx).clear(cx))
            .expect("window")
    });
    cx.read(|cx| cx.theme().name.to_string())
}

fn activate(window: &(AnyWindowHandle, Entity<Workspace>), cx: &mut TestAppContext) {
    with(window, cx, |_, window, _| window.activate_window());
}

/// Whether ⌘D is bound to duplicate lines (Work's binding).
fn work_keys_bound(cx: &mut TestAppContext) -> bool {
    let keys = primary("cmd-d");
    let action = RunCommand {
        name: "editor:duplicate-lines".into(),
    };
    cx.update(|cx| {
        let keystroke = gpui::Keystroke::parse(&keys).expect("keys");
        cx.all_bindings_for_input(&[keystroke])
            .iter()
            .any(|b| b.action().partial_eq(&action))
    })
}

#[gpui::test]
fn windows_on_different_profiles_draw_their_own_themes(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().expect("tempdir");
    init_with_user_dir(cx, home.path());
    make_work_profile(home.path());
    let a = open(cx);
    let b = open(cx);
    with(&b, cx, |w, window, cx| w.switch_profile("Work", window, cx));
    assert_eq!(
        (profile(&a, cx), profile(&b, cx)),
        ("Default".into(), "Work".into())
    );
    assert_eq!(theme(&a, cx), "ferrum-dark");
    assert_eq!(theme(&b, cx), "ferrum-light");

    // The window chrome takes each window's theme as it draws, back and
    // forth.
    assert_eq!(draw(&a, cx), "ferrum-dark");
    assert_eq!(draw(&b, cx), "ferrum-light");
    assert_eq!(draw(&a, cx), "ferrum-dark");
    // So do the editors in them.
    for (window, expected) in [(&a, "ferrum-dark"), (&b, "ferrum-light")] {
        let editor = with(window, cx, |w, window, cx| {
            w.new_file(window, cx);
            w.active_editor().expect("editor")
        });
        let name = cx.read(|cx| editor.read(cx).settings(cx).theme_name());
        assert_eq!(name, expected);
    }
}

#[gpui::test]
fn switching_one_window_leaves_the_others(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().expect("tempdir");
    init_with_user_dir(cx, home.path());
    make_work_profile(home.path());
    let a = open(cx);
    let b = open(cx);
    activate(&a, cx);
    with(&a, cx, |w, window, cx| w.switch_profile("Work", window, cx));
    assert_eq!(profile(&a, cx), "Work");
    assert_eq!(profile(&b, cx), "Default");
    assert_eq!(theme(&b, cx), "ferrum-dark");
    // Key bindings are app-wide: the window in front's.
    assert!(work_keys_bound(cx));
    activate(&b, cx);
    assert!(!work_keys_bound(cx));
    activate(&a, cx);
    assert!(work_keys_bound(cx));

    // A new window takes the profile of the one it was opened from.
    with(&a, cx, |w, window, cx| {
        w.run_command("application:new-window", window, cx)
    });
    let all = cx.update(windows::all);
    assert_eq!(all.len(), 3);
    let c = all[2].clone();
    assert_eq!(profile(&c, cx), "Work");

    // Back to Default in a: Work stays loaded for c only.
    with(&a, cx, |w, window, cx| {
        w.switch_profile("Default", window, cx)
    });
    assert_eq!(profile(&c, cx), "Work");
    assert_eq!(
        cx.read(settings::loaded_names),
        vec!["Default".to_string(), "Work".to_string()]
    );
    // Closing c drops the profile nobody uses.
    with(&c, cx, |w, window, cx| w.close_window(window, cx));
    assert_eq!(cx.read(settings::loaded_names), vec!["Default".to_string()]);
}

#[gpui::test]
fn switch_all_windows_moves_every_window(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().expect("tempdir");
    init_with_user_dir(cx, home.path());
    make_work_profile(home.path());
    make_profile(home.path(), "Talks", "theme = \"ferrum-dark\"\n");
    let a = open(cx);
    let b = open(cx);
    with(&b, cx, |w, window, cx| {
        w.switch_profile("Talks", window, cx)
    });
    with(&a, cx, |w, window, cx| {
        w.switch_all_windows("Work", window, cx)
    });
    assert_eq!(profile(&a, cx), "Work");
    assert_eq!(profile(&b, cx), "Work");
    assert_eq!(theme(&b, cx), "ferrum-light");
    // One copy of the settings, for both windows.
    assert_eq!(cx.read(settings::loaded_names), vec!["Work".to_string()]);
    assert_eq!(draw(&b, cx), "ferrum-light");
}

#[gpui::test]
fn session_keeps_each_windows_profile(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().expect("tempdir");
    init_with_user_dir(cx, home.path());
    make_work_profile(home.path());
    let path = root(home.path()).session;
    let a = open(cx);
    let b = open(cx);
    with(&b, cx, |w, window, cx| w.switch_profile("Work", window, cx));

    // Saved from b: Work, which the next launch starts in.
    with(&b, cx, |w, _, cx| w.save_session(cx));
    assert_eq!(session::load(&path).profile.as_deref(), Some("Work"));
    let next = Settings::load_startup(Some(root(home.path())), Settings::default_commands());
    assert_eq!(next.profile, "Work");
    // A window restoring it takes Work; a keeps Default.
    activate(&a, cx);
    let c = open(cx);
    assert_eq!(profile(&c, cx), "Default");
    with(&c, cx, |w, window, cx| w.restore_session(window, cx));
    assert_eq!(profile(&c, cx), "Work");
    assert_eq!(profile(&a, cx), "Default");

    // Saved from a: Default again, also when restored.
    with(&a, cx, |w, _, cx| w.save_session(cx));
    assert_eq!(session::load(&path).profile, None);
    let next = Settings::load_startup(Some(root(home.path())), Settings::default_commands());
    assert_eq!(next.profile, "Default");
    with(&c, cx, |w, window, cx| w.restore_session(window, cx));
    assert_eq!(profile(&c, cx), "Default");
}

#[gpui::test]
fn a_changed_file_reloads_only_the_profiles_reading_it(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().expect("tempdir");
    init_with_user_dir(cx, home.path());
    let work = make_work_profile(home.path());
    let a = open(cx);
    let b = open(cx);
    with(&b, cx, |w, window, cx| w.switch_profile("Work", window, cx));
    let editor = with(&b, cx, |w, window, cx| {
        w.new_file(window, cx);
        w.active_editor().expect("editor")
    });

    // Both files change on disk; only Work's change is reported.
    std::fs::write(&work.config, "theme = \"ferrum-light\"\ntab_size = 7\n").expect("write");
    std::fs::write(&root(home.path()).config, "tab_size = 3\n").expect("write");
    let changed = vec![work.config.clone()];
    // Whichever window's watcher saw it.
    with(&a, cx, |w, window, cx| w.on_fs_changes(changed, window, cx));
    let tab_size = |window: &(AnyWindowHandle, Entity<Workspace>), cx: &mut TestAppContext| {
        let id = window.0.window_id();
        cx.read(|cx| settings::in_window(Some(id), cx).config.tab_size)
    };
    assert_eq!(tab_size(&b, cx), 7);
    assert_eq!(tab_size(&a, cx), 4);
    // b's editors follow.
    assert_eq!(editor.read_with(cx, |e, _| e.state.settings.tab_size), 7);
    assert_eq!(theme(&b, cx), "ferrum-light");
}
