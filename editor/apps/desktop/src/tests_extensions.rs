//! Headless tests of extensions: an installed extension's theme, snippets
//! and commands reach the app, and its command runs built-in ones from
//! its key binding.

use std::path::Path;

use ferrumeditor_core::language::Language;
use gpui::TestAppContext;

use crate::settings::Settings;
use crate::tests::{init_with_user_dir, primary};
use crate::workspace::Workspace;

/// `<home>/editor/extensions/installed/ocean` with a theme, a snippet
/// and a command.
pub(crate) fn write_ocean(home: &Path) {
    let dir = home.join("editor/extensions/installed/ocean");
    std::fs::create_dir_all(dir.join("themes")).expect("mkdir");
    std::fs::write(
        dir.join("extension.toml"),
        r#"id = "ocean"
name = "Ocean"
version = "1.0.0"
schema = 1
ferrum = "*"
themes = ["themes"]
snippets = [{ path = "rust.json", language = "rust" }]

[[commands]]
name = "ocean:triple"
run = ["editor:duplicate-lines", "editor:duplicate-lines"]
keys = "cmd-k cmd-o"
scope = "editor"
"#,
    )
    .expect("write manifest");
    std::fs::write(
        dir.join("themes/deep.toml"),
        "name = \"Ocean Deep\"\nappearance = \"dark\"\n",
    )
    .expect("write theme");
    std::fs::write(
        dir.join("rust.json"),
        r#"{ "Wave": { "prefix": "wave", "body": "// ~~~" } }"#,
    )
    .expect("write snippets");
}

#[gpui::test]
fn extension_contributions_load_and_commands_run(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().expect("tempdir");
    write_ocean(home.path());
    init_with_user_dir(cx, home.path());
    cx.read(|cx| {
        let settings = cx.global::<Settings>();
        assert!(settings.problems.is_empty(), "{:?}", settings.problems);
        assert!(settings.themes.get("Ocean Deep").is_some());
        assert!(settings.commands.iter().any(|c| c.name == "ocean:triple"));
        assert!(
            settings
                .snippets
                .for_language(Language::Rust)
                .iter()
                .any(|s| s.prefix == "wave")
        );
    });

    let (workspace, cx) = cx.add_window_view(Workspace::new);
    workspace.update_in(cx, |w, window, cx| w.new_file(window, cx));
    cx.simulate_input("abc");
    cx.simulate_keystrokes(&primary("cmd-k cmd-o"));
    cx.run_until_parked();
    let editor = workspace
        .read_with(cx, |w, _| w.active_editor())
        .expect("editor");
    let text = editor.read_with(cx, |e, _| e.state.text());
    assert_eq!(text, "abc\nabc\nabc");
}
