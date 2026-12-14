//! Profiles in a temporary editor folder (never the real one).

use super::*;
use crate::commands::builtin_commands;
use crate::vscode_import::profiles::VsCodeProfile;

fn root() -> (tempfile::TempDir, UserFiles) {
    let dir = tempfile::tempdir().expect("tempdir");
    let files = UserFiles::new(dir.path().join("editor"));
    files
        .ensure_defaults(&builtin_commands(), true)
        .expect("defaults");
    (dir, files)
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).expect("read")
}

fn names(root: &UserFiles) -> Vec<String> {
    list(root).into_iter().map(|p| p.name).collect()
}

#[test]
fn names_are_checked() {
    assert_eq!(validate_name("  Work  ").expect("valid"), "Work");
    assert!(validate_name("Rust & Web 2").is_ok());
    for bad in [
        "", "  ", "default", "a/b", "a\\b", "..", "a..b", ".hidden", "x.", "a:b", "tab\tx",
    ] {
        assert!(validate_name(bad).is_err(), "{bad:?}");
    }
    assert!(validate_name(&"x".repeat(65)).is_err());
}

#[test]
fn create_list_rename_delete() {
    let (_dir, root) = root();
    assert!(list(&root).is_empty());
    let work = create_empty(&root, "Work", &builtin_commands(), true).expect("create");
    assert_eq!(work.dir, root.profiles_dir.join("Work"));
    for kind in FileKind::ALL {
        assert!(kind.path(&root.for_profile("Work")).is_file());
    }
    assert!(matches!(
        create_empty(&root, "work", &builtin_commands(), true),
        Err(ProfileError::Exists(name)) if name == "Work"
    ));
    std::fs::write(root.config.clone(), "font_size = 20\n").expect("write");
    let copy = create_from(&root, &root, "copy").expect("create");
    assert_eq!(read(&root.for_profile("copy").config), "font_size = 20\n");
    assert!(copy.warnings.is_empty());
    // Junk in the folder is not a profile.
    std::fs::write(root.profiles_dir.join(".DS_Store"), "").expect("write");
    std::fs::create_dir_all(root.profiles_dir.join(".git")).expect("mkdir");
    assert_eq!(names(&root), vec!["copy", "Work"]);

    let renamed = rename(&root, "work", "Office").expect("rename");
    assert_eq!(renamed.name, "Office");
    assert!(read(&renamed.dir.join(MANIFEST_FILE)).contains("name = \"Office\""));
    assert!(read(&renamed.dir.join(MANIFEST_FILE)).contains("# Reserved"));
    assert!(matches!(
        rename(&root, "Office", "COPY"),
        Err(ProfileError::Exists(_))
    ));
    assert!(rename(&root, "Office", "office").is_ok());
    assert!(rename(&root, "Default", "x").is_err());
    assert!(matches!(
        rename(&root, "nope", "x"),
        Err(ProfileError::NotFound(_))
    ));
    assert_eq!(names(&root), vec!["copy", "office"]);

    delete(&root, "COPY").expect("delete");
    assert!(delete(&root, "Default").is_err());
    assert!(matches!(
        delete(&root, "copy"),
        Err(ProfileError::NotFound(_))
    ));
    assert_eq!(names(&root), vec!["office"]);
    assert!(root.config.is_file(), "Default's files stay");
}

#[test]
fn use_default_reads_defaults_files() {
    let (_dir, root) = root();
    assert_eq!(user_files(&root, "default").expect("files"), root);
    create_empty(&root, "Lean", &builtin_commands(), true).expect("create");
    std::fs::write(
        root.profiles_dir.join("Lean").join(MANIFEST_FILE),
        "name = \"Lean\"\nuse_default = [\"keymap\", \"theme\", \"bogus\", 3]\ncolour = 1\n",
    )
    .expect("write");
    let profile = load(&root, "lean").expect("load");
    assert_eq!(profile.use_default, vec![FileKind::Keymap, FileKind::Theme]);
    assert_eq!(profile.warnings.len(), 3, "{:?}", profile.warnings);
    let files = user_files(&root, "Lean").expect("files");
    let own = root.for_profile("Lean");
    assert_eq!(files.keymap, root.keymap);
    assert_eq!(files.theme, root.theme);
    assert_eq!(files.config, own.config);
    assert_eq!(files.snippets, own.snippets);
    assert_eq!(files.dir, own.dir);
    assert!(user_files(&root, "nope").is_err());

    // A broken manifest still loads, with a warning.
    std::fs::write(own.dir.join(MANIFEST_FILE), "name = ").expect("write");
    let broken = load(&root, "Lean").expect("load");
    assert!(broken.use_default.is_empty());
    assert_eq!(broken.warnings.len(), 1);
}

#[test]
fn export_and_import_keep_files_verbatim() {
    let (_dir, root) = root();
    create_empty(&root, "Work", &builtin_commands(), true).expect("create");
    let own = root.for_profile("Work");
    let tricky = "# quotes \" ''' \"\"\" and \\ \r\nfont_size = 14\r\n\ttab_size = 2\n";
    std::fs::write(&own.config, tricky).expect("write");
    std::fs::write(
        own.dir.join(MANIFEST_FILE),
        "name = \"Work\"\nuse_default = [\"snippets\"]\nextensions = [\"rust\"]\n",
    )
    .expect("write");
    let text = export(&root, "work").expect("export");
    assert!(
        !text.contains("snippets ="),
        "use_default files are not exported"
    );

    let imported = import(&root, &text).expect("import");
    assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);
    assert_eq!(imported.profile.name, "Work 2");
    assert_eq!(imported.profile.use_default, vec![FileKind::Snippets]);
    assert_eq!(imported.profile.extensions, vec!["rust".to_string()]);
    let copy = root.for_profile("Work 2");
    assert_eq!(read(&copy.config), tricky);
    assert_eq!(read(&copy.keymap), read(&own.keymap));
    assert!(!copy.snippets.exists());

    // Default exports too, and comes back numbered.
    let default = export(&root, "Default").expect("export");
    let imported = import(&root, &default).expect("import");
    assert_eq!(imported.profile.name, "Default 2");
    assert_eq!(
        read(&root.for_profile("Default 2").snippets),
        read(&root.snippets)
    );

    let path = root.dir.join(format!("work.{EXPORT_EXTENSION}"));
    std::fs::write(&path, &text).expect("write");
    assert_eq!(
        import_file(&root, &path).expect("import").profile.name,
        "Work 3"
    );
}

#[test]
fn import_checks_what_it_is_given() {
    let (_dir, root) = root();
    assert!(matches!(
        import(&root, "not = [toml"),
        Err(ProfileError::Invalid(_))
    ));
    assert!(matches!(
        import(&root, "format = 1"),
        Err(ProfileError::Invalid(_))
    ));
    for name in ["../escape", "a/b", "..", "x\\y"] {
        let text = format!("name = {}\n", toml::Value::from(name));
        assert!(
            matches!(import(&root, &text), Err(ProfileError::InvalidName(_))),
            "{name}"
        );
    }
    assert!(!root.dir.parent().expect("parent").join("escape").exists());
    let imported = import(
        &root,
        "format = 9\nname = \"Odd\"\ncolour = \"red\"\n\
         [files]\nconfig = \"font_size = 'big'\"\nkeymap = 3\nplugins = \"x\"\n",
    )
    .expect("import");
    let warnings = imported.warnings.join("\n");
    for expected in [
        "newer",
        "`colour`",
        "config.toml",
        "`files.keymap`",
        "`files.plugins`",
    ] {
        assert!(warnings.contains(expected), "{expected}: {warnings}");
    }
    // Written as given even though it would not load.
    assert_eq!(read(&root.for_profile("Odd").config), "font_size = 'big'");
}

#[test]
fn vscode_profile_imports_into_its_own_files() {
    let (dir, root) = root();
    let user = dir.path().join("Code/User");
    let profile_dir = user.join("profiles/-6a1b");
    std::fs::create_dir_all(profile_dir.join("snippets")).expect("mkdir");
    std::fs::write(
        profile_dir.join("settings.json"),
        r#"{ "editor.fontSize": 17, "workbench.colorTheme": "Default Light+" }"#,
    )
    .expect("write");
    let root_config = read(&root.config);
    let source = crate::vscode_import::Source {
        app: "VS Code",
        user_dir: user,
        extensions_dir: dir.path().join(".vscode/extensions"),
    };
    let vscode = VsCodeProfile {
        name: "Web/Front..end".into(),
        dir: profile_dir,
        use_default: vec!["keybindings".into(), "extensions".into()],
    };
    let (profile, report) = import_vscode(&root, &source, &vscode).expect("import");
    assert!(report.problems.is_empty(), "{:?}", report.problems);
    assert_eq!(profile.name, "Web-Front.end");
    assert_eq!(profile.use_default, vec![FileKind::Keymap]);
    let files = user_files(&root, &profile.name).expect("files");
    let config = read(&files.config);
    assert!(config.contains("font_size = 17"), "{config}");
    assert!(config.contains("ferrum-light"), "{config}");
    assert_eq!(read(&root.config), root_config, "Default is untouched");
    assert_eq!(files.keymap, root.keymap);

    // Again: a second profile, not a merge into the first.
    let (again, _) = import_vscode(&root, &source, &vscode).expect("import");
    assert_eq!(again.name, "Web-Front.end 2");
}
