//! The declarative loader: an extension's themes, icon themes, snippets
//! and commands reach the registries.

use super::store::tests::write_extension;
use super::store::{ExtensionDirs, ExtensionStore};
use super::*;
use crate::commands::{Scope, builtin_commands};

const SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"/>"#;

/// An extension `ocean` with one of each contribution.
fn ocean(dir: &Path) {
    write_extension(
        dir,
        "ocean",
        r#"themes = ["themes"]
icon_themes = ["icons/ocean"]
snippets = ["snippets/ocean.toml", { path = "snippets/rusty.json", language = "rust" }, "snippets/python.json"]

[[commands]]
name = "ocean:save-formatted"
title = "Save Formatted"
run = ["editor:format-document", "core:save"]
keys = "cmd-k cmd-o"
scope = "editor"

[[commands]]
name = "ocean:nowhere"
run = "missing:command"

[[languages]]
id = "ocean-lang"
name = "Ocean"
extensions = ["ocn"]
"#,
    );
    let themes = dir.join("themes");
    std::fs::create_dir_all(&themes).expect("mkdir");
    std::fs::write(
        themes.join("deep.toml"),
        "name = \"Ocean Deep\"\nappearance = \"dark\"\n[ui]\naccent = \"#0077ff\"\n",
    )
    .expect("write");
    std::fs::write(
        themes.join("shallow.json"),
        r##"{"name": "Ocean Shallow", "type": "light", "colors": {"editor.background": "#eef8ff"}}"##,
    )
    .expect("write");
    std::fs::write(themes.join("README.md"), "not a theme").expect("write");
    let icons = dir.join("icons/ocean");
    std::fs::create_dir_all(&icons).expect("mkdir");
    std::fs::write(
        icons.join("theme.toml"),
        "name = \"Ocean Icons\"\n[defaults]\nfile = \"file.svg\"\n",
    )
    .expect("write");
    std::fs::write(icons.join("file.svg"), SVG).expect("write");
    let snippets = dir.join("snippets");
    std::fs::create_dir_all(&snippets).expect("mkdir");
    std::fs::write(
        snippets.join("ocean.toml"),
        "[rust.wave]\nprefix = \"wave\"\nbody = \"// ~~~ $0\"\n",
    )
    .expect("write");
    std::fs::write(
        snippets.join("rusty.json"),
        r#"{ "Print": { "prefix": "pln", "body": ["println!(\"$1\");", "$0"] } }"#,
    )
    .expect("write");
    std::fs::write(
        snippets.join("python.json"),
        r#"{ "Main": { "prefix": "ifmain", "body": "if __name__ == \"__main__\":\n    $0" } }"#,
    )
    .expect("write");
}

#[test]
fn active_extensions_contribute_themes_icons_snippets_and_commands() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dirs = ExtensionDirs::new(tmp.path());
    ocean(&dirs.installed_dir("ocean"));
    let store = ExtensionStore::load(dirs);
    let contributions = Contributions::collect(&store);
    assert_eq!(contributions.themes.len(), 2);
    assert_eq!(
        contributions.themes[0].0,
        "extensions/ocean/themes/deep.toml"
    );

    let (mut themes, _) = ThemeRegistry::load(None);
    let (mut icons, _) = IconThemeRegistry::load(None);
    let warnings = contributions.apply_themes(&mut themes, &mut icons);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(themes.get("Ocean Deep").is_some_and(|t| t.dark));
    assert!(themes.get("Ocean Shallow").is_some_and(|t| !t.dark));
    assert!(icons.get("Ocean Icons").is_some());

    let (snippets, warnings) = contributions.snippets();
    assert!(warnings.is_empty(), "{warnings:?}");
    let rust: Vec<String> = snippets
        .for_language(Language::Rust)
        .into_iter()
        .map(|s| s.prefix)
        .collect();
    assert_eq!(rust, ["wave", "pln"]);
    assert_eq!(snippets.for_language(Language::Python).len(), 1);

    let commands = &contributions.commands;
    let infos = commands.commands();
    assert_eq!(infos.len(), 2);
    assert_eq!(infos[0].name, "ocean:save-formatted");
    assert_eq!(infos[0].scope, Scope::Editor);
    assert_eq!(infos[0].default_keys, ["cmd-k cmd-o"]);
    let save = commands.get("ocean:save-formatted").expect("command");
    assert_eq!(save.run, ["editor:format-document", "core:save"]);
    assert_eq!(save.title.as_deref(), Some("Save Formatted"));
    let warnings = commands.check_targets(&builtin_commands());
    assert_eq!(
        warnings,
        ["extensions/ocean: `ocean:nowhere` runs unknown command `missing:command`"]
    );

    assert_eq!(contributions.languages.len(), 1);
    assert_eq!(contributions.languages[0].0, "ocean");
}

#[test]
fn inactive_extensions_contribute_nothing() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dirs = ExtensionDirs::new(tmp.path());
    ocean(&dirs.installed_dir("ocean"));
    write_extension(
        &dirs.installed_dir("needy"),
        "needy",
        "themes = [\"t.toml\"]\n[capabilities]\nnetwork = [\"x.dev\"]",
    );
    std::fs::write(
        dirs.installed_dir("needy").join("t.toml"),
        "name = \"Needy\"",
    )
    .expect("write");
    let mut store = ExtensionStore::load(dirs);
    store.set_enabled("ocean", false).expect("disable");
    let contributions = Contributions::collect(&store);
    assert!(contributions.themes.is_empty());
    assert!(contributions.commands.is_empty());
    assert!(contributions.snippets.is_empty());
}

#[test]
fn bad_snippet_files_warn() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dirs = ExtensionDirs::new(tmp.path());
    let dir = dirs.installed_dir("snips");
    write_extension(&dir, "snips", "snippets = [\"s\"]");
    std::fs::create_dir_all(dir.join("s")).expect("mkdir");
    std::fs::write(dir.join("s/cobol.json"), "{}").expect("write");
    std::fs::write(dir.join("s/broken.toml"), "[rust").expect("write");
    let store = ExtensionStore::load(dirs);
    let (set, warnings) = Contributions::collect(&store).snippets();
    assert!(set.is_empty());
    assert_eq!(warnings.len(), 2, "{warnings:?}");
}
