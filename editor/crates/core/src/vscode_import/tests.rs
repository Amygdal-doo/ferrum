//! The whole import against a fake home folder (never the real one).

use super::*;
use crate::commands::builtin_commands;

const SETTINGS: &str = r#"{
    // Editor
    "editor.fontFamily": "Fira Code",
    "editor.fontSize": 15,
    "editor.tabSize": 2,
    "editor.minimap.enabled": false,
    "editor.rulers": [80, 120],
    "editor.renderWhitespace": "all",
    "workbench.colorTheme": "Night Owl",
    "workbench.startupEditor": "none",
    "[markdown]": { "files.trimTrailingWhitespace": false, },
}"#;

const KEYBINDINGS: &str = r#"[
    // comment
    { "key": "cmd+shift+d", "command": "editor.action.copyLinesDownAction" },
    { "key": "cmd+k cmd+c", "command": "editor.action.commentLine", "when": "editorTextFocus" },
    { "key": "cmd+alt+x", "command": "some.extension.command" },
]"#;

const SNIPPETS: &str = r#"{
    "Print": { "prefix": "pr", "body": ["println!(\"${1:x}\");", "$0"], "description": "print" },
}"#;

const PACKAGE: &str = r#"{
    "name": "night-owl",
    "contributes": { "themes": [
        { "label": "Night Owl", "uiTheme": "vs-dark", "path": "./themes/Night Owl-color-theme.json" },
    ] },
}"#;

const THEME: &str = r##"{
    // no "type": the extension's uiTheme says dark
    "name": "Night Owl (file name)",
    "colors": { "editor.background": "#011627", "editor.foreground": "#d6deeb", },
    "tokenColors": [{ "scope": "string", "settings": { "foreground": "#ecc48d" } }],
}"##;

/// A home folder with VS Code's user folder and one theme extension, and
/// a FerrumIDE user folder with its defaults.
fn fixture() -> (tempfile::TempDir, Source, UserFiles) {
    let home = tempfile::tempdir().expect("tempdir");
    let user = config_base(home.path()).join("Code/User");
    std::fs::create_dir_all(user.join("snippets")).expect("mkdir");
    std::fs::write(user.join("settings.json"), SETTINGS).expect("write");
    std::fs::write(user.join("keybindings.json"), KEYBINDINGS).expect("write");
    std::fs::write(user.join("snippets/rust.json"), SNIPPETS).expect("write");
    let extension = home.path().join(".vscode/extensions/sdras.night-owl-2.0.1");
    std::fs::create_dir_all(extension.join("themes")).expect("mkdir");
    std::fs::write(extension.join("package.json"), PACKAGE).expect("write");
    std::fs::write(extension.join("themes/Night Owl-color-theme.json"), THEME).expect("write");
    let files = UserFiles::new(home.path().join("ferrum/editor"));
    files
        .ensure_defaults(&builtin_commands(), true)
        .expect("defaults");
    let source = sources(home.path()).remove(0);
    (home, source, files)
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).expect("read")
}

#[test]
fn finds_the_editors_that_are_installed() {
    let home = tempfile::tempdir().expect("tempdir");
    assert!(sources(home.path()).is_empty());
    for app in ["Cursor", "Code", "Windsurf"] {
        std::fs::create_dir_all(config_base(home.path()).join(app).join("User")).expect("mkdir");
    }
    let found: Vec<&str> = sources(home.path()).iter().map(|s| s.app).collect();
    assert_eq!(found, vec!["VS Code", "Cursor", "Windsurf"]);
    assert_eq!(
        sources(home.path())[1].extensions_dir,
        home.path().join(".cursor/extensions")
    );
}

#[test]
fn maps_language_ids_and_builtin_themes() {
    assert_eq!(language_id("typescriptreact"), Some("tsx"));
    assert_eq!(language_id("shellscript"), Some("shell"));
    assert_eq!(language_id("jsonc"), Some("json"));
    assert_eq!(language_id("plaintext"), Some("text"));
    assert_eq!(language_id("rust"), Some("rust"));
    assert_eq!(language_id("cobol"), None);
    assert_eq!(builtin_theme("Default Dark Modern"), Some("ferrum-dark"));
    assert_eq!(builtin_theme("Default Light+"), Some("ferrum-light"));
    assert_eq!(builtin_theme("Visual Studio Light"), Some("ferrum-light"));
    assert_eq!(builtin_theme("Night Owl"), None);
}

#[test]
fn imports_everything_with_comments_kept_and_backups() {
    let (_home, source, files) = fixture();
    let before = read(&files.config);
    let report = import(&source, &files);
    assert!(report.problems.is_empty(), "{:?}", report.problems);

    // config.toml: values changed in place, comments kept.
    let config = read(&files.config);
    assert!(config.starts_with("# FerrumIDE settings."));
    let line = |start: &str| {
        config
            .lines()
            .find(|l| l.starts_with(start))
            .unwrap_or_default()
            .to_string()
    };
    assert!(config.contains("font_size = 15\n"), "{config}");
    assert!(
        line("minimap = false ").contains("# a map of the file"),
        "{config}"
    );
    assert!(
        line("rulers = [80, 120] ").contains("# vertical lines"),
        "{config}"
    );
    assert!(
        line("theme = \"Night Owl\" ").contains("# \"ferrum-light\""),
        "{config}"
    );
    let (parsed, warnings) = Config::parse(&config).expect("valid");
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(parsed.font_family, "Fira Code");
    assert_eq!(parsed.tab_size, 2);
    assert_eq!(
        parsed.render_whitespace,
        crate::whitespace::RenderWhitespace::All
    );
    assert!(!parsed.trim_trailing_whitespace_for(Language::Markdown));
    assert!(
        parsed.soft_wrap_for(Language::Markdown),
        "the default [languages.markdown] stays"
    );

    // The theme was converted from the extension, under VS Code's label.
    assert_eq!(report.theme.as_deref(), Some("Night Owl"));
    let theme = read(&files.themes_dir.join("night-owl.toml"));
    assert!(theme.contains("sdras.night-owl-2.0.1"));

    // keymap.toml and snippets.toml keep their documentation too.
    let keymap = read(&files.keymap);
    assert!(keymap.starts_with("# FerrumIDE key bindings."));
    assert!(keymap.contains("\"shift-cmd-d\" = \"editor:duplicate-lines\""));
    assert!(keymap.contains("\"cmd-k cmd-c\" = \"editor:toggle-comment\""));
    let user = UserKeymap::parse(&keymap).expect("valid");
    let mut keys = crate::keymap::Keymap::defaults(&builtin_commands(), true);
    assert!(keys.apply_user(&user, &builtin_commands(), true).is_empty());
    let snippets = read(&files.snippets);
    assert!(snippets.starts_with("# FerrumIDE snippets."));
    let set = SnippetSet::parse(&snippets).expect("valid");
    let print = set
        .for_language(Language::Rust)
        .into_iter()
        .find(|s| s.name == "Print")
        .expect("imported snippet");
    assert_eq!(print.body, "println!(\"${1:x}\");\n$0");
    assert_eq!(print.prefix, "pr");

    // Backups of the three files as they were.
    assert_eq!(report.written.len(), 3);
    assert_eq!(report.backups.len(), 3);
    let backup = report
        .backups
        .iter()
        .find(|p| p.ends_with("config.toml"))
        .expect("config backup");
    assert_eq!(read(backup), before);

    // The report says what was skipped.
    assert_eq!(report.settings_count(), 7);
    assert_eq!(report.keys_count(), 2);
    assert_eq!(report.snippets_count(), 1);
    assert_eq!(report.skipped_count(), 2);
    let md = read(report.report_file.as_ref().expect("report"));
    assert!(md.contains("workbench.startupEditor"));
    assert!(md.contains("some.extension.command"));
    assert!(md.contains("Using “Night Owl”"));
    assert!(report.summary().starts_with(
        "Imported from VS Code: 7 settings, 2 key bindings, 1 snippet, theme “Night Owl”; 2 not imported"
    ));
}

#[test]
fn importing_again_changes_nothing() {
    let (_home, source, files) = fixture();
    import(&source, &files);
    let snapshot =
        |files: &UserFiles| [&files.config, &files.keymap, &files.snippets].map(|p| read(p));
    let first = snapshot(&files);
    let again = import(&source, &files);
    assert!(again.problems.is_empty(), "{:?}", again.problems);
    assert!(again.written.is_empty(), "{:?}", again.written);
    assert!(again.backups.is_empty());
    assert_eq!(snapshot(&files), first);
    assert!(again.summary().contains("(already up to date)"));
}

#[test]
fn missing_and_broken_files_are_reported_not_fatal() {
    let (_home, source, files) = fixture();
    std::fs::write(source.user_dir.join("settings.json"), "{ nope").expect("write");
    std::fs::remove_file(source.user_dir.join("keybindings.json")).expect("rm");
    std::fs::remove_dir_all(&source.extensions_dir).expect("rm");
    let report = import(&source, &files);
    assert_eq!(report.problems.len(), 1, "{:?}", report.problems);
    assert!(report.problems[0].starts_with("settings.json"));
    assert!(report.keys.is_none());
    assert_eq!(report.snippets_count(), 1);
    assert_eq!(report.written, vec![files.snippets.clone()]);

    // A theme that is not installed is a note; the rest still imports.
    std::fs::write(
        source.user_dir.join("settings.json"),
        r#"{ "workbench.colorTheme": "Nowhere", "editor.tabSize": 3 }"#,
    )
    .expect("write");
    let report = import(&source, &files);
    assert!(report.theme.is_none());
    assert!(
        report
            .theme_note
            .as_deref()
            .is_some_and(|n| n.contains("not found"))
    );
    assert!(read(&files.config).contains("tab_size = 3"));
    assert!(read(&files.config).contains("theme = \"ferrum-dark\""));
}
