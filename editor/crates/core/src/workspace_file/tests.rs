use super::*;

/// A folder with `api/`, `web/` and `shared/` beside `ws/`, where the
/// workspace files go.
fn layout() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    for folder in ["ws/api", "web", "shared"] {
        std::fs::create_dir_all(dir.path().join(folder)).expect("mkdir");
    }
    dir
}

#[test]
fn reads_ferrum_toml_with_relative_paths_names_and_settings() {
    let dir = layout();
    let path = dir.path().join("ws/app.ferrum-workspace");
    std::fs::write(
        &path,
        r#"
[[folders]]
path = "api"
[[folders]]
path = "../web"
name = "Web app"
[[folders]]
path = "./api/"
[[folders]]
path = "../missing"

[settings]
tab_size = 2
theme = "nope"
"#,
    )
    .expect("write");
    let file = read(&path).expect("read");
    assert_eq!(
        file.roots,
        vec![
            WorkspaceRoot::new(dir.path().join("ws/api")),
            WorkspaceRoot {
                path: dir.path().join("web"),
                name: Some("Web app".into()),
            },
            WorkspaceRoot::new(dir.path().join("missing")),
        ]
    );
    assert_eq!(file.roots[1].label(), "Web app");
    assert_eq!(file.roots[0].label(), "api");
    assert_eq!(
        file.settings.get("tab_size"),
        Some(&toml::Value::Integer(2))
    );
    // Personal keys are not a workspace's to set.
    assert!(file.settings.get("theme").is_none());
    let warnings = file.warnings.join("\n");
    assert!(warnings.contains("listed twice"), "{warnings}");
    assert!(warnings.contains("missing is not a folder"), "{warnings}");
    assert!(warnings.contains("`theme`"), "{warnings}");
}

#[test]
fn reads_ferrum_json_too() {
    let dir = layout();
    let path = dir.path().join("ws/app.ferrum-workspace");
    let text = r#"{ "folders": [{ "path": "api" }, { "path": "../shared" }],
                    "settings": { "soft_wrap": true } }"#;
    let file = parse(&path, text).expect("parse");
    assert_eq!(
        file.root_paths(),
        vec![dir.path().join("ws/api"), dir.path().join("shared"),]
    );
    assert_eq!(
        file.settings.get("soft_wrap"),
        Some(&toml::Value::Boolean(true))
    );
    assert!(file.warnings.is_empty(), "{:?}", file.warnings);
}

#[test]
fn reads_code_workspace_with_comments_and_trailing_commas() {
    let dir = layout();
    let path = dir.path().join("ws/app.code-workspace");
    std::fs::write(
        &path,
        r#"{
    // The folders of this workspace.
    "folders": [
        { "path": "api", },
        { "name": "Front end", "path": "../web" }, /* the UI */
        { "uri": "vscode-remote://ssh-remote+box/srv" },
    ],
    "settings": {
        "editor.tabSize": 3,
        "editor.fontSize": 20, // personal: dropped
    },
    "extensions": { "recommendations": [] },
}"#,
    )
    .expect("write");
    let file = read(&path).expect("read");
    assert_eq!(file.roots.len(), 2);
    assert_eq!(file.roots[1].label(), "Front end");
    assert_eq!(file.roots[1].path, dir.path().join("web"));
    assert_eq!(
        file.settings.get("tab_size"),
        Some(&toml::Value::Integer(3))
    );
    assert!(file.settings.get("font_size").is_none());
    assert_eq!(file.warnings.len(), 1, "{:?}", file.warnings);
    assert!(file.warnings[0].contains("not on this machine"));
}

#[test]
fn bad_files_are_errors_and_odd_keys_warnings() {
    let path = Path::new("/x/a.ferrum-workspace");
    assert!(parse(path, "folders = [").is_err());
    assert!(parse(Path::new("/x/a.code-workspace"), "[1, 2]").is_err());
    let file = parse(path, "folders = 3\nlayout = 1\n").expect("parse");
    assert!(file.roots.is_empty());
    assert_eq!(file.warnings.len(), 2, "{:?}", file.warnings);
    let file = parse(path, "[[folders]]\nname = \"x\"\n").expect("parse");
    assert_eq!(file.warnings, vec!["a folder without a `path`".to_string()]);
}

#[test]
fn writes_and_reads_back() {
    let dir = layout();
    let path = dir.path().join("ws/saved.ferrum-workspace");
    let roots = vec![
        WorkspaceRoot::new(dir.path().join("ws/api")),
        WorkspaceRoot {
            path: dir.path().join("web"),
            name: Some("Web".into()),
        },
    ];
    let mut settings = toml::Table::new();
    settings.insert("tab_size".into(), 4.into());
    write(&path, &roots, &settings).expect("write");
    let text = std::fs::read_to_string(&path).expect("read");
    assert!(text.contains("path = \"api\""), "{text}");
    assert!(text.contains("path = \"../web\""), "{text}");
    let file = read(&path).expect("read");
    assert_eq!(file.roots, roots);
    assert_eq!(file.settings, settings);
    assert!(file.warnings.is_empty(), "{:?}", file.warnings);
}

#[test]
fn labels_are_unique() {
    let roots = [
        WorkspaceRoot::new("/work/api"),
        WorkspaceRoot::new("/play/api"),
        WorkspaceRoot::new("/web"),
        WorkspaceRoot::new("/a/x/api"),
        WorkspaceRoot::new("/b/x/api"),
    ];
    assert_eq!(
        labels(&roots),
        vec!["api (work)", "api (play)", "web", "api (x)", "api (x) 2"]
    );
    assert!(is_workspace_file(Path::new("a.code-workspace")));
    assert!(is_workspace_file(Path::new("/b/a.ferrum-workspace")));
    assert!(!is_workspace_file(Path::new("a.json")));
}
