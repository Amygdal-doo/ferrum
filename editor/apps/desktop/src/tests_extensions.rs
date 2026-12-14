//! Headless tests of extensions: an installed extension's theme, snippets
//! and commands reach the app, and its command runs built-in ones from
//! its key binding; the Extensions page installs from a local registry
//! after the capability grant, enables, uninstalls and loads dev folders.

use std::path::Path;

use ferrumeditor_core::extensions::install::sha256_hex;
use ferrumeditor_core::extensions::store::Status;
use ferrumeditor_core::language::Language;
use gpui::TestAppContext;

use crate::extensions_page::ExtensionsTab;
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

/// A `.tar.gz` of `src` under the top folder `top/`.
fn tarball(src: &Path, top: &str) -> Vec<u8> {
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut builder = tar::Builder::new(gz);
    builder.append_dir_all(top, src).expect("tar");
    builder.into_inner().expect("tar").finish().expect("gzip")
}

fn write_manifest(dir: &Path, id: &str, extra: &str) {
    std::fs::create_dir_all(dir).expect("mkdir");
    std::fs::write(
        dir.join("extension.toml"),
        format!(
            "id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\nschema = 1\nferrum = \"*\"\n{extra}"
        ),
    )
    .expect("write manifest");
}

/// `sky` in a registry clone (read without git): a theme, and it asks to
/// read the project.
fn publish_sky(home: &Path) {
    let src = home.join("src/sky");
    write_manifest(
        &src,
        "sky",
        "themes = [\"sky.toml\"]\n[capabilities]\nfs = [\"worktree:read\"]",
    );
    std::fs::write(
        src.join("sky.toml"),
        "name = \"Sky\"\nappearance = \"light\"\n",
    )
    .expect("write theme");
    let bytes = tarball(&src, "sky-1.0.0");
    let file = home.join("sky-1.0.0.tar.gz");
    std::fs::write(&file, &bytes).expect("write tarball");
    let index = home.join("editor/extensions/index/extensions");
    std::fs::create_dir_all(&index).expect("mkdir");
    std::fs::write(
        index.join("sky.toml"),
        format!(
            "name = \"Sky\"\ndescription = \"A light theme\"\n[[versions]]\nversion = \"1.0.0\"\nferrum = \"*\"\nurl = \"file://{}\"\nsha256 = \"{}\"\n[versions.capabilities]\nfs = [\"worktree:read\"]\n",
            file.display(),
            sha256_hex(&bytes)
        ),
    )
    .expect("write index");
}

#[gpui::test]
fn extensions_page_installs_grants_disables_and_uninstalls(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().expect("tempdir");
    write_ocean(home.path());
    write_manifest(
        &home.path().join("editor/extensions/installed/needy"),
        "needy",
        "[capabilities]\nnetwork = [\"x.dev\"]",
    );
    publish_sky(home.path());
    init_with_user_dir(cx, home.path());
    let installed = home.path().join("editor/extensions/installed");
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.simulate_keystrokes(&primary("cmd-shift-x"));
    cx.run_until_parked();
    let page = workspace
        .read_with(cx, |w, _| w.extensions_page().cloned())
        .expect("extensions page open");
    assert!(cx.debug_bounds("extensions-row-ocean").is_some());
    assert!(cx.debug_bounds("extensions-allow-needy").is_some());

    // Browse lists the registry; installing asks for the capabilities
    // and installs nothing before Allow.
    page.update(cx, |p, cx| p.set_tab(ExtensionsTab::Browse, cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("extensions-browse-sky").is_some());
    page.update(cx, |p, cx| p.install("sky", cx));
    cx.run_until_parked();
    page.read_with(cx, |p, _| {
        assert_eq!(p.error(), None);
        let dialog = p.grant_dialog().expect("grant dialog");
        assert_eq!(dialog.lines, ["Read files in the open project"]);
    });
    assert!(cx.debug_bounds("extensions-grant").is_some());
    assert!(!installed.join("sky").exists());
    page.update(cx, |p, cx| p.allow(cx));
    cx.run_until_parked();
    assert!(installed.join("sky/extension.toml").exists());
    cx.read(|cx| {
        let settings = cx.global::<Settings>();
        assert!(settings.themes.get("Sky").is_some());
        assert_eq!(
            settings.extensions.get("sky").map(|i| i.status()),
            Some(Status::Active)
        );
    });

    // An extension asking for more than was granted: review and allow.
    page.update(cx, |p, cx| {
        p.set_tab(ExtensionsTab::Installed, cx);
        p.review_permissions("needy", cx);
    });
    page.read_with(cx, |p, _| {
        assert_eq!(
            p.grant_dialog().map(|d| d.lines.clone()),
            Some(vec!["Connect to x.dev".to_string()])
        );
    });
    page.update(cx, |p, cx| p.allow(cx));
    cx.run_until_parked();
    cx.read(|cx| {
        assert_eq!(
            cx.global::<Settings>()
                .extensions
                .get("needy")
                .map(|i| i.status()),
            Some(Status::Active)
        );
    });

    // Disabling removes its commands; uninstalling deletes it.
    page.update(cx, |p, cx| p.set_enabled("ocean", false, cx));
    cx.run_until_parked();
    cx.read(|cx| {
        let settings = cx.global::<Settings>();
        assert!(!settings.commands.iter().any(|c| c.name == "ocean:triple"));
    });
    page.update(cx, |p, cx| p.uninstall("ocean", cx));
    cx.run_until_parked();
    assert!(!installed.join("ocean").exists());
    assert!(cx.debug_bounds("extensions-row-ocean").is_none());

    // A dev folder loads in place.
    let dev = home.path().join("src/dev-ext");
    write_manifest(&dev, "dev-ext", "");
    workspace.update_in(cx, |w, window, cx| {
        w.install_dev_extension_from(&dev, window, cx)
    });
    cx.run_until_parked();
    page.read_with(cx, |p, _| assert_eq!(p.tab(), ExtensionsTab::Dev));
    assert!(cx.debug_bounds("extensions-row-dev-ext").is_some());

    cx.simulate_keystrokes("escape");
    assert!(workspace.read_with(cx, |w, _| w.extensions_page().is_none()));
}
