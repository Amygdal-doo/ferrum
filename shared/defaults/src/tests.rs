//! The table's invariants, the generated packaging, the store, the
//! make-default / restore logic (against [`MockHandlers`]) and the
//! open-URL routing. Nothing here changes the real system's defaults.

use std::path::{Path, PathBuf};

use crate::handlers::{Platform, Target};
use crate::mock::MockHandlers;
use crate::open::{self, Opened, TermAction};
use crate::table::{self, Rank};
use crate::{ops, packaging};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn every_app_is_in_the_catalog_under_its_binary() {
    let catalog: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(repo_root().join("catalog.json")).expect("catalog"),
    )
    .expect("json");
    let apps = catalog["apps"].as_array().expect("apps");
    for assoc in table::all() {
        let entry = apps
            .iter()
            .find(|a| a["id"] == assoc.app_id)
            .unwrap_or_else(|| panic!("{} not in catalog.json", assoc.app_id));
        assert_eq!(entry["binary"], assoc.binary, "{}", assoc.app_id);
        assert_eq!(entry["name"], assoc.name, "{}", assoc.app_id);
    }
    for id in ["kit", "ports", "system", "launcher", "vibe"] {
        assert!(table::for_app(id).is_none(), "{id} opens nothing");
    }
}

#[test]
fn the_table_is_consistent() {
    for app in table::all() {
        assert!(!app.is_empty());
        let mut ids: Vec<&str> = app.docs.iter().map(|d| d.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(
            ids.len(),
            app.docs.len(),
            "{}: duplicate row ids",
            app.app_id
        );
        let mut exts: Vec<&str> = app
            .docs
            .iter()
            .filter(|d| d.settable)
            .flat_map(|d| d.extensions())
            .collect();
        let count = exts.len();
        exts.sort_unstable();
        exts.dedup();
        assert_eq!(
            exts.len(),
            count,
            "{}: an extension in two rows",
            app.app_id
        );
        for doc in app.docs {
            assert!(!doc.types.is_empty(), "{}", doc.id);
            // Folders and executables are never taken over.
            if !doc.settable {
                assert_eq!(doc.rank, Rank::Alternate, "{}", doc.id);
            }
            for ty in doc.types {
                // Our own identifiers must be declared, or macOS won't know them.
                if ty.uti.starts_with("dev.ferrum.") {
                    assert!(ty.declare.is_some(), "{} is not declared", ty.uti);
                }
                if let Some(declare) = ty.declare {
                    assert!(!ty.extensions.is_empty(), "{}", ty.uti);
                    assert!(!declare.conforms_to.is_empty(), "{}", ty.uti);
                }
                // Only Ferrum's own formats are claimed as the default.
                if doc.rank == Rank::Default {
                    assert!(ty.declare.is_some_and(|d| d.exported), "{}", ty.uti);
                }
                for ext in ty.extensions {
                    assert_eq!(*ext, ext.to_lowercase());
                    assert!(!ext.starts_with('.'));
                }
            }
        }
    }
    let term = table::for_app("term").expect("term");
    assert!(term.schemes.iter().any(|s| s.scheme == "ssh"));
    assert_eq!(
        table::for_binary("ferrumeditor").map(|a| a.app_id),
        Some("editor")
    );
}

#[test]
fn the_plist_fragment_has_the_document_types_and_declarations() {
    let editor = packaging::plist_fragment(table::for_app("editor").expect("editor"));
    assert!(editor.contains("<key>CFBundleDocumentTypes</key>"));
    assert!(editor.contains("<string>net.daringfireball.markdown</string>"));
    assert!(editor.contains("<key>UTImportedTypeDeclarations</key>"));
    assert!(editor.contains("<string>rs</string>"));
    assert!(editor.contains("<string>Alternate</string>"));
    assert!(!editor.contains("<string>Default</string>"));
    assert!(!editor.contains("CFBundleURLTypes"));
    let term = packaging::plist_fragment(table::for_app("term").expect("term"));
    assert!(term.contains("<string>dev.ferrum.term.ssh</string>"));
    assert!(term.contains("<string>Shell</string>"));
    let env = packaging::plist_fragment(table::for_app("env").expect("env"));
    assert!(env.contains("<key>UTExportedTypeDeclarations</key>"));
    assert!(env.contains("<string>Default</string>"));
}

#[test]
fn the_checked_in_fragments_are_current() {
    let root = repo_root();
    for (relative, contents) in packaging::fragments() {
        let on_disk = std::fs::read_to_string(root.join(&relative)).unwrap_or_default();
        assert_eq!(
            on_disk, contents,
            "{relative} is stale: run `cargo run -p ferrum-defaults --bin ferrum-assoc`"
        );
    }
}

#[test]
fn desktop_entries_list_mime_types_and_schemes() {
    let term = table::for_app("term").expect("term");
    let value = packaging::desktop_mime_value(term);
    assert!(value.contains("application/x-shellscript;"));
    assert!(value.contains("inode/directory;"));
    assert!(value.ends_with("x-scheme-handler/ssh;"));
    assert_eq!(value.matches("application/x-shellscript;").count(), 1);
    let editor = packaging::desktop_mime_value(table::for_app("editor").expect("editor"));
    assert!(editor.starts_with("text/plain;"));
    assert!(editor.contains("text/markdown;"));
    // package-deb.sh writes the line from the checked-in fragment.
    let script = std::fs::read_to_string(repo_root().join("scripts/package-deb.sh")).expect("sh");
    assert!(script.contains("packaging/linux/mime/$app.txt"));
    assert!(script.contains("MimeType="));
}

#[test]
fn windows_registers_open_with_and_capabilities_without_taking_over() {
    let reg = packaging::windows_registry(table::for_app("editor").expect("editor"));
    assert!(reg.contains(r#"Subkey: "Software\Classes\.rs\OpenWithProgids"; ValueType: string; ValueName: "Ferrum.editor.Document""#));
    assert!(reg.contains(r#"Software\Ferrum\FerrumIDE\Capabilities\FileAssociations"#));
    assert!(reg.contains(r#"Software\RegisteredApplications"#));
    assert!(reg.contains(r#"ValueData: """{app}\{#ExeName}"" ""%1""""#));
    assert!(reg.contains(r#"Directory\shell\Ferrum.editor.open"#));
    // Never the extension's own default value (that would take it over).
    assert!(!reg.contains(r#"Software\Classes\.rs"; "#));
    let term = packaging::windows_registry(table::for_app("term").expect("term"));
    assert!(term.contains(r#"Capabilities\URLAssociations"; ValueType: string; ValueName: "ssh""#));
    let iss =
        std::fs::read_to_string(repo_root().join("packaging/windows/ferrum.iss")).expect("iss");
    assert!(iss.contains("assoc\\"));
}

/// The full Info.plist `bundle-macos.sh` writes, for every app, passes
/// `plutil -lint` and carries the generated keys.
#[cfg(target_os = "macos")]
#[test]
fn bundle_macos_writes_a_valid_info_plist_for_every_app() {
    let root = repo_root();
    let dir = tempfile::tempdir().expect("tmp");
    let ids = [
        "editor", "vibe", "system", "api", "git", "data", "term", "kit", "dock", "ports", "env",
        "launcher",
    ];
    for id in ids {
        let output = std::process::Command::new("bash")
            .arg(root.join("scripts/bundle-macos.sh"))
            .args(["--print-plist", id, "1.2.3-beta.1", "aarch64-apple-darwin"])
            .output()
            .expect("run bundle-macos.sh");
        assert!(
            output.status.success(),
            "{id}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let plist = dir.path().join(format!("{id}.plist"));
        std::fs::write(&plist, &output.stdout).expect("write");
        let lint = std::process::Command::new("plutil")
            .args(["-lint", "-s"])
            .arg(&plist)
            .status()
            .expect("plutil");
        assert!(lint.success(), "{id}: plutil -lint failed");
        let json = std::process::Command::new("plutil")
            .args(["-convert", "json", "-o", "-"])
            .arg(&plist)
            .output()
            .expect("plutil json");
        let value: serde_json::Value = serde_json::from_slice(&json.stdout).expect("json");
        assert_eq!(value["CFBundleIdentifier"], format!("dev.ferrum.{id}"));
        let has_docs = value.get("CFBundleDocumentTypes").is_some();
        assert_eq!(
            has_docs,
            table::for_app(id).is_some_and(|a| !a.docs.is_empty()),
            "{id}"
        );
        if id == "term" {
            assert_eq!(value["CFBundleURLTypes"][0]["CFBundleURLSchemes"][0], "ssh");
        }
    }
}

fn mac_mock() -> MockHandlers {
    let mut mock = MockHandlers::new(Platform::MacOs);
    // Another app's declaration of `.rs` wins on this "Mac".
    mock.extensions
        .insert("rs".into(), "org.rust-lang.rust-script".into());
    mock.extensions
        .insert("md".into(), "net.daringfireball.markdown".into());
    mock.with(
        Target::ContentType("net.daringfireball.markdown".into()),
        "com.apple.TextEdit",
    )
    .with(
        Target::ContentType("org.rust-lang.rust-script".into()),
        "com.microsoft.VSCode",
    )
}

#[test]
fn rows_resolve_extensions_and_skip_folders() {
    let editor = table::for_app("editor").expect("editor");
    let mock = mac_mock();
    let rows = ops::rows(editor, &mock);
    let rust = rows.iter().find(|r| r.id == "rust").expect("rust");
    assert_eq!(
        rust.targets,
        [Target::ContentType("org.rust-lang.rust-script".into())]
    );
    assert_eq!(rust.detail, ".rs");
    let folders = rows.iter().find(|r| r.id == "folders").expect("folders");
    assert!(!folders.settable && folders.targets.is_empty());
    assert_eq!(
        ops::row_state(editor, rust, &mock),
        ops::RowState::Other("VSCode".into())
    );
    let linux = MockHandlers::new(Platform::Linux);
    let term = table::for_app("term").expect("term");
    let rows = ops::rows(term, &linux);
    assert!(rows.iter().any(|r| r.targets == [Target::Terminal]));
    assert!(
        rows.iter()
            .any(|r| r.targets == [Target::ContentType("x-scheme-handler/ssh".into())])
    );
}

#[test]
fn make_default_remembers_and_restore_puts_back() {
    let dir = tempfile::tempdir().expect("tmp");
    let store = dir.path().join("default-apps.json");
    let editor = table::for_app("editor").expect("editor");
    let mock = mac_mock();
    let markdown = Target::ContentType("net.daringfireball.markdown".into());

    let plan = ops::plan(editor, Some(&["markdown"]), &mock);
    assert_eq!(plan.len(), 1);
    assert_eq!(plan[0].from.as_deref(), Some("TextEdit"));

    let report = ops::make_default(editor, Some(&["markdown"]), &mock, &store);
    assert_eq!(report.changed, std::slice::from_ref(&markdown));
    assert_eq!(
        mock.default_for(&markdown).as_deref(),
        Some("dev.ferrum.editor")
    );
    let row = ops::rows(editor, &mock)
        .into_iter()
        .find(|r| r.id == "markdown")
        .expect("row");
    assert_eq!(ops::row_state(editor, &row, &mock), ops::RowState::Ours);
    // Already the default: nothing more to do, and the first previous kept.
    assert!(ops::plan(editor, Some(&["markdown"]), &mock).is_empty());
    assert!(
        ops::make_default(editor, Some(&["markdown"]), &mock, &store)
            .changed
            .is_empty()
    );
    assert!(ops::can_restore(editor, &store));

    let report = ops::restore(editor, &mock, &store);
    assert_eq!(report.changed, std::slice::from_ref(&markdown));
    assert_eq!(
        mock.default_for(&markdown).as_deref(),
        Some("com.apple.TextEdit")
    );
    assert!(!ops::can_restore(editor, &store));
}

#[test]
fn restore_leaves_a_default_the_user_changed_since() {
    let dir = tempfile::tempdir().expect("tmp");
    let store = dir.path().join("default-apps.json");
    let editor = table::for_app("editor").expect("editor");
    let mock = mac_mock();
    let report = ops::make_default(editor, None, &mock, &store);
    assert!(report.failed.is_empty(), "{report:?}");
    assert!(report.changed.len() > 10, "every settable row");
    let markdown = Target::ContentType("net.daringfireball.markdown".into());
    mock.defaults
        .borrow_mut()
        .insert(markdown.clone(), "md.obsidian".into());
    let before = mock.calls.borrow().len();
    let report = ops::restore(editor, &mock, &store);
    assert!(!report.changed.contains(&markdown));
    assert_eq!(mock.default_for(&markdown).as_deref(), Some("md.obsidian"));
    // Types that had no default before are reported, not "restored".
    assert!(!report.skipped.is_empty());
    assert!(
        mock.calls.borrow()[before..]
            .iter()
            .all(|(t, _)| *t != markdown)
    );
}

#[test]
fn windows_opens_settings_instead() {
    let dir = tempfile::tempdir().expect("tmp");
    let store = dir.path().join("default-apps.json");
    let mock = MockHandlers::new(Platform::Windows);
    let report = ops::make_default(table::for_app("api").expect("api"), None, &mock, &store);
    assert!(report.opened_settings);
    assert!(report.summary("FerrumAPI").contains("Windows Settings"));
    assert_eq!(mock.calls.borrow().len(), 1);
    assert!(!store.exists());
}

#[test]
fn urls_and_arguments_are_parsed() {
    let cwd = Path::new("/work");
    let dirs = |p: &Path| p == Path::new("/Users/me/My Project") || p == Path::new("/work/sub");
    assert_eq!(
        open::parse("file:///Users/me/My%20Project/", cwd, |p| dirs(
            &PathBuf::from(p.to_string_lossy().trim_end_matches('/'))
        )),
        Some(Opened::Folder(PathBuf::from("/Users/me/My Project/")))
    );
    assert_eq!(
        open::parse("file://localhost/tmp/a%23b.md", cwd, |_| false),
        Some(Opened::File(PathBuf::from("/tmp/a#b.md")))
    );
    assert_eq!(
        open::parse("ssh://me@host:2222", cwd, |_| false),
        Some(Opened::Url("ssh://me@host:2222".into()))
    );
    assert_eq!(
        open::parse("sub", cwd, dirs),
        Some(Opened::Folder(PathBuf::from("/work/sub")))
    );
    assert_eq!(
        open::parse(r"C:\code\x.rs", Path::new(""), |_| false),
        Some(Opened::File(PathBuf::from(r"C:\code\x.rs")))
    );
    assert_eq!(open::parse("-psn_0_123", cwd, |_| false), None);
    assert_eq!(open::percent_decode("a%2Fb%zz"), "a/b%zz");
}

#[test]
fn files_are_matched_to_the_apps_rows() {
    let id = |app: &str, f: &str| open::doc_for(app, Path::new(f)).map(|d| d.id);
    assert_eq!(id("editor", "/p/README.MD"), Some("markdown"));
    assert_eq!(id("editor", "/p/Cargo.toml"), Some("toml"));
    assert_eq!(id("data", "/p/app.sqlite3"), Some("sqlite"));
    assert_eq!(id("data", "/p/schema.sql"), Some("sql"));
    assert_eq!(id("api", "/p/requests.http"), Some("http"));
    assert_eq!(id("env", "/p/.env"), Some("dotenv"));
    assert_eq!(id("env", "/p/.env.local"), Some("dotenv"));
    assert_eq!(id("env", "/p/team.fenv"), Some("fenv"));
    assert_eq!(id("git", "/p/fix.diff"), Some("patch"));
    assert_eq!(id("api", "/p/notes.txt"), None);
    assert_eq!(
        open::git_repo(&Opened::File(PathBuf::from("/r/fix.patch"))),
        Some(PathBuf::from("/r"))
    );
    assert_eq!(
        open::git_repo(&Opened::File(PathBuf::from("/r/a.txt"))),
        None
    );
}

#[test]
fn ferrumterm_opens_folders_runs_scripts_and_connects() {
    let exec = |p: &Path| p.extension().is_none();
    assert_eq!(
        open::term_action(&Opened::Folder("/p".into()), exec),
        Some(TermAction::NewTab("/p".into()))
    );
    assert_eq!(
        open::term_action(&Opened::File("/p/My Build.command".into()), exec),
        Some(TermAction::Run {
            command: "sh '/p/My Build.command'".into(),
            cwd: "/p".into()
        })
    );
    assert_eq!(
        open::term_action(&Opened::File("/p/tool".into()), exec),
        Some(TermAction::Run {
            command: "/p/tool".into(),
            cwd: "/p".into()
        })
    );
    assert_eq!(
        open::term_action(&Opened::File("/p/a.png".into()), exec),
        None
    );
    assert_eq!(
        open::ssh_command("ssh://deploy@example.com:2222/").as_deref(),
        Some("ssh -p 2222 deploy@example.com")
    );
    assert_eq!(open::ssh_command("ssh://[::1]").as_deref(), Some("ssh ::1"));
    assert_eq!(open::ssh_command("ssh://host;rm%20-rf"), None);
    assert_eq!(open::ssh_command("ssh://-oProxyCommand=x"), None);
    assert_eq!(open::ssh_command("ssh://h:99999"), None);
    assert_eq!(open::shell_quote("it's"), r"'it'\''s'");
}
