//! Headless tests of app-wide profiles: switching reloads the theme and
//! key bindings, the session keeps the profile, a deleted profile falls
//! back to Default, and the active profile can't be deleted.

use std::path::Path;

use ferrumeditor_core::paths::UserFiles;
use ferrumeditor_core::profiles;
use ferrumeditor_core::session;
use gpui::{Entity, TestAppContext, VisualTestContext};

use crate::settings::{MAC, Settings};
use crate::tests::{init_with_user_dir, primary};
use crate::workspace::Workspace;

fn root(home: &Path) -> UserFiles {
    UserFiles::new(home.join("editor"))
}

/// A profile "Work" with a light theme and ⌘D bound to duplicate lines.
fn make_work_profile(home: &Path) {
    let root = root(home);
    let commands = Settings::default_commands();
    profiles::create_empty(&root, "Work", &commands, MAC).expect("create");
    let files = profiles::user_files(&root, "Work").expect("files");
    std::fs::write(&files.config, "theme = \"ferrum-light\"\n").expect("write");
    let mut keymap = std::fs::read_to_string(&files.keymap).expect("keymap");
    keymap.push_str(&format!(
        "\"{}\" = \"editor:duplicate-lines\"\n",
        primary("cmd-d")
    ));
    std::fs::write(&files.keymap, keymap).expect("write");
}

fn active_text(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Option<String> {
    workspace.read_with(cx, |w, cx| {
        w.active_editor().map(|e| e.read(cx).state.text())
    })
}

fn profile(cx: &mut VisualTestContext) -> String {
    cx.read(|cx| crate::settings::current(cx).profile.clone())
}

fn theme_name(cx: &mut VisualTestContext) -> String {
    cx.read(|cx| crate::settings::current(cx).theme_name())
}

#[gpui::test]
fn switching_reloads_theme_and_keymap(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().expect("tempdir");
    init_with_user_dir(cx, home.path());
    make_work_profile(home.path());
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();
    assert_eq!(theme_name(cx), "ferrum-dark");

    workspace.update_in(cx, |w, window, cx| {
        w.new_file(window, cx);
        w.switch_profile("work", window, cx);
    });
    cx.run_until_parked();
    assert_eq!(profile(cx), "Work");
    assert_eq!(theme_name(cx), "ferrum-light");
    cx.simulate_input("abc");
    cx.simulate_keystrokes(&primary("cmd-d"));
    assert_eq!(active_text(&workspace, cx).as_deref(), Some("abc\nabc"));
    // The other files were written for it, and the watcher follows it.
    let work = root(home.path()).for_profile("Work");
    assert!(work.snippets.exists() && work.theme.exists());
    let watched = cx.read(|cx| crate::settings::current(cx).watched_dirs());
    assert_eq!(watched[0].0, work.dir);

    // Back to Default through the palette: the dark theme returns.
    workspace.update_in(cx, |w, window, cx| {
        w.run_command("profiles:switch", window, cx)
    });
    cx.run_until_parked();
    assert!(workspace.read_with(cx, |w, _| w.picker_open()));
    cx.simulate_input("Default");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(profile(cx), "Default");
    assert_eq!(theme_name(cx), "ferrum-dark");
}

#[gpui::test]
fn profile_reads_default_files_it_does_not_have(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().expect("tempdir");
    init_with_user_dir(cx, home.path());
    make_work_profile(home.path());
    let manifest = root(home.path()).profiles_dir.join("Work/profile.toml");
    std::fs::write(&manifest, "use_default = [\"keymap\"]\nbogus = 1\n").expect("write");
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    workspace.update_in(cx, |w, window, cx| w.switch_profile("Work", window, cx));
    cx.run_until_parked();
    let (files, problems, watched) = cx.read(|cx| {
        let s = crate::settings::current(cx);
        (s.files.clone(), s.problems.clone(), s.watched_dirs())
    });
    let files = files.expect("files");
    assert_eq!(files.keymap, root(home.path()).keymap);
    // Both folders are watched: the profile's and the editor folder.
    let dirs: Vec<_> = watched.iter().map(|(d, _)| d.clone()).collect();
    assert!(dirs.contains(&root(home.path()).for_profile("Work").dir));
    assert!(dirs.contains(&root(home.path()).dir));
    // The manifest's warning is a notice.
    assert!(problems.iter().any(|p| p.contains("bogus")), "{problems:?}");
}

#[gpui::test]
fn session_keeps_the_profile(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().expect("tempdir");
    init_with_user_dir(cx, home.path());
    make_work_profile(home.path());
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    workspace.update_in(cx, |w, window, cx| w.switch_profile("Work", window, cx));
    cx.run_until_parked();
    let path = root(home.path()).session;
    assert_eq!(session::load(&path).profile.as_deref(), Some("Work"));
    workspace.update(cx, |w, cx| w.save_session(cx));
    assert_eq!(session::load(&path).profile.as_deref(), Some("Work"));

    // The next launch starts in it.
    let next = Settings::load_startup(Some(root(home.path())), Settings::default_commands());
    assert_eq!(next.profile, "Work");
    assert_eq!(next.theme_name(), "ferrum-light");
    assert!(next.in_profile());
    // The VS Code offer marker and the session stay in the editor folder.
    assert_eq!(next.root_files, Some(root(home.path())));
    assert_eq!(next.files.as_ref().map(|f| f.session.clone()), Some(path));
}

#[gpui::test]
fn deleted_profile_falls_back_to_default(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().expect("tempdir");
    init_with_user_dir(cx, home.path());
    make_work_profile(home.path());
    let root = root(home.path());
    let saved = session::Session {
        profile: Some("Work".into()),
        ..session::Session::default()
    };
    session::save(&root.session, &saved).expect("save");
    profiles::delete(&root, "Work").expect("delete");
    let settings = Settings::load_startup(Some(root.clone()), Settings::default_commands());
    assert_eq!(settings.profile, "Default");
    assert!(!settings.in_profile());
    assert_eq!(settings.files, Some(root.clone()));
    assert!(
        settings.problems[0].contains("Default profile"),
        "{:?}",
        settings.problems
    );
    // An unknown name in the session is no different.
    let saved = session::Session {
        profile: Some("../nope".into()),
        ..session::Session::default()
    };
    session::save(&root.session, &saved).expect("save");
    let settings = Settings::load_startup(Some(root), Settings::default_commands());
    assert_eq!(settings.profile, "Default");
}

#[gpui::test]
fn active_profile_is_not_deleted_and_new_ones_become_active(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().expect("tempdir");
    init_with_user_dir(cx, home.path());
    make_work_profile(home.path());
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    workspace.update_in(cx, |w, window, cx| w.switch_profile("Work", window, cx));
    cx.run_until_parked();
    workspace.update(cx, |w, cx| w.delete_profile_now("Work", cx));
    let work = root(home.path()).profiles_dir.join("Work");
    assert!(work.is_dir());

    // Profiles: New Empty… asks for a name and switches to it.
    workspace.update_in(cx, |w, window, cx| {
        w.run_command("profiles:new-empty", window, cx)
    });
    cx.run_until_parked();
    cx.simulate_input("Fresh");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(profile(cx), "Fresh");
    assert!(root(home.path()).for_profile("Fresh").keymap.exists());
    // Now Work is not active and can go.
    workspace.update(cx, |w, cx| w.delete_profile_now("Work", cx));
    assert!(!work.exists());
}
