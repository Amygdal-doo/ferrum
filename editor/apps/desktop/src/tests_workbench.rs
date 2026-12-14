//! Workbench views, headless: the Problems pane (grouped, filtered, live,
//! click to open), Zen mode (⌘K Z in, Escape twice out) and the Keyboard
//! Shortcuts editor (record, remove and reset keys in `keymap.toml`).

use std::path::{Path, PathBuf};

use ferrumeditor_core::buffer::Point;
use ferrumeditor_core::lsp::Severity;
use ferrumeditor_core::tasks::BuildProblem;
use ferrumeditor_core::tool_layout::ToolKind;
use gpui::{AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext};

use crate::lsp_store::{GlobalLsp, LspStore};
use crate::problems_panel::ProblemFilter;
use crate::tests::{init, init_with_user_dir, primary};
use crate::workspace::Workspace;

fn project() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("canonical");
    std::fs::create_dir_all(root.join("src")).expect("mkdir");
    std::fs::write(
        root.join("src/a.rs"),
        "fn a() {\n    let x = 1;\n    x\n}\n",
    )
    .expect("write");
    std::fs::write(root.join("src/b.rs"), "fn b() {}\n").expect("write");
    (dir, root)
}

fn workspace<'a>(
    root: &Path,
    cx: &'a mut TestAppContext,
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let root = root.to_path_buf();
    workspace.update_in(cx, |w, window, cx| w.set_root(root, window, cx));
    cx.run_until_parked();
    (workspace, cx)
}

fn problem(path: PathBuf, line: u32, severity: Severity, message: &str) -> BuildProblem {
    BuildProblem {
        path,
        line,
        column: 5,
        severity,
        message: message.into(),
    }
}

fn report(problems: Vec<BuildProblem>, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        let store = LspStore::global(cx).expect("store");
        store.update(cx, |s, cx| s.set_build_problems(problems, "cargo", cx));
    });
    cx.run_until_parked();
}

fn click(selector: &'static str, cx: &mut VisualTestContext) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn problems_pane_groups_filters_follows_and_opens(cx: &mut TestAppContext) {
    init(cx);
    cx.update(|cx| {
        let store = cx.new(|_| LspStore::with_path(String::new()));
        cx.set_global(GlobalLsp(store));
    });
    let (_dir, root) = project();
    let (workspace, cx) = workspace(&root, cx);
    report(
        vec![
            problem(root.join("src/a.rs"), 3, Severity::Warning, "unused value"),
            problem(
                root.join("src/a.rs"),
                2,
                Severity::Error,
                "mismatched types",
            ),
            problem(
                root.join("src/b.rs"),
                1,
                Severity::Error,
                "missing semicolon",
            ),
        ],
        cx,
    );

    // The status bar's counts open the pane.
    click("status-problem-counts", cx);
    assert!(workspace.read_with(cx, |w, _| w.tool_open(ToolKind::Problems)));
    let panel = workspace.read_with(cx, |w, _| w.problems_panel().clone());
    panel.read_with(cx, |p, cx| {
        let groups = p.groups(cx);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].relative, "src/a.rs");
        assert_eq!((groups[0].errors, groups[0].warnings), (1, 1));
        assert_eq!(groups[0].rows[0].message, "mismatched types");
    });
    assert!(cx.debug_bounds("tool-pane-problems").is_some());

    // A click on a problem opens its place.
    click("problem-1", cx);
    let editor = workspace
        .read_with(cx, |w, _| w.active_editor())
        .expect("editor");
    editor.read_with(cx, |e, _| {
        assert_eq!(e.path.as_deref(), Some(root.join("src/a.rs").as_path()));
        assert_eq!(e.cursor_point(), Point::new(2, 4));
    });

    // Severity and text filters.
    panel.update(cx, |p, cx| {
        p.set_filter(
            ProblemFilter {
                errors: false,
                ..Default::default()
            },
            cx,
        )
    });
    panel.read_with(cx, |p, cx| {
        let groups = p.groups(cx);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].rows[0].message, "unused value");
    });
    panel.update(cx, |p, cx| {
        p.set_filter(
            ProblemFilter {
                text: "semicolon".into(),
                ..Default::default()
            },
            cx,
        )
    });
    panel.read_with(cx, |p, cx| {
        let groups = p.groups(cx);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].relative, "src/b.rs");
    });

    // Live: a new report replaces the list.
    panel.update(cx, |p, cx| p.set_filter(ProblemFilter::default(), cx));
    report(Vec::new(), cx);
    panel.read_with(cx, |p, cx| assert!(p.groups(cx).is_empty()));

    // ⇧⌘M: open but elsewhere → focus; focused → close; closed → open.
    let toggle = |cx: &mut VisualTestContext| {
        workspace.update_in(cx, |w, window, cx| {
            w.run_command("problems:toggle-panel", window, cx)
        });
        cx.run_until_parked();
        workspace.update_in(cx, |w, window, cx| {
            (
                w.tool_open(ToolKind::Problems),
                w.tool_focused(ToolKind::Problems, window, cx),
            )
        })
    };
    assert_eq!(toggle(cx), (true, true));
    assert_eq!(toggle(cx), (false, false));
    assert_eq!(toggle(cx), (true, true));
    panel.read_with(cx, |p, _| assert_eq!(p.filter(), &ProblemFilter::default()));
    // The picker is still there.
    workspace.update_in(cx, |w, window, cx| {
        w.run_command("problems:show", window, cx)
    });
    assert!(workspace.read_with(cx, |w, _| w.picker_open()));
}

#[gpui::test]
fn zen_mode_hides_the_chrome_and_two_escapes_leave(cx: &mut TestAppContext) {
    init(cx);
    let (_dir, root) = project();
    let (workspace, cx) = workspace(&root, cx);
    let editor = workspace
        .update_in(cx, |w, window, cx| {
            w.open_tool(ToolKind::Debug, window, cx);
            w.open_file(&root.join("src/a.rs"), window, cx)
        })
        .expect("editor");
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("top-bar-git").is_some(),
        "the tab bar's toggles"
    );

    cx.simulate_keystrokes(&primary("cmd-k z"));
    cx.run_until_parked();
    workspace.read_with(cx, |w, _| {
        assert!(w.zen_mode());
        assert!(!w.tool_open(ToolKind::Debug), "tool panes closed");
    });
    editor.read_with(cx, |e, _| {
        assert_eq!(e.zen, Some(true));
        assert!(!e.minimap_shown() && !e.line_numbers_shown());
    });
    assert!(cx.debug_bounds("top-bar-git").is_none(), "no tab bar");
    assert!(cx.debug_bounds("tool-pane-debug").is_none());

    // One Escape, then a key: still in Zen mode.
    cx.simulate_keystrokes("escape");
    cx.simulate_input("y");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(workspace.read_with(cx, |w, _| w.zen_mode()));

    // Escape twice: out, and the panes come back.
    cx.simulate_keystrokes("escape escape");
    cx.run_until_parked();
    workspace.read_with(cx, |w, _| {
        assert!(!w.zen_mode());
        assert!(w.tool_open(ToolKind::Debug));
    });
    editor.read_with(cx, |e, _| {
        assert_eq!(e.zen, None);
        assert!(e.minimap_shown() && e.line_numbers_shown());
    });
    assert!(cx.debug_bounds("top-bar-git").is_some());

    // Line numbers stay when the setting says so; the command toggles too.
    cx.update(|_, cx| {
        crate::settings::current_mut(cx)
            .config
            .zen_hide_line_numbers = false;
    });
    workspace.update_in(cx, |w, window, cx| {
        w.run_command("zen-mode:toggle", window, cx)
    });
    cx.run_until_parked();
    editor.read_with(cx, |e, _| {
        assert!(e.line_numbers_shown() && !e.minimap_shown());
    });
    workspace.update_in(cx, |w, window, cx| {
        w.run_command("zen-mode:toggle", window, cx)
    });
    assert!(!workspace.read_with(cx, |w, _| w.zen_mode()));
}

#[gpui::test]
fn keyboard_shortcuts_record_remove_and_reset(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().expect("home");
    init_with_user_dir(cx, home.path());
    let keymap_file = home.path().join("editor/keymap.toml");
    let original = std::fs::read_to_string(&keymap_file).expect("default keymap");
    let (_dir, root) = project();
    let (workspace, cx) = workspace(&root, cx);
    let keys = |command: &str, cx: &mut VisualTestContext| -> Vec<String> {
        cx.update(|_, cx| {
            crate::settings::current(cx)
                .keymap
                .keys_for(command)
                .into_iter()
                .map(str::to_string)
                .collect()
        })
    };

    // ⌘K ⌘S opens the editor; the search narrows the table.
    cx.simulate_keystrokes(&primary("cmd-k cmd-s"));
    cx.run_until_parked();
    let page = workspace
        .read_with(cx, |w, _| w.keymap_page().cloned())
        .expect("keyboard shortcuts open");
    page.update(cx, |p, cx| p.set_query("duplicate lines", cx));
    page.read_with(cx, |p, cx| {
        let rows = p.rows(cx);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].command, "editor:duplicate-lines");
    });
    assert!(
        cx.debug_bounds("keymap-row-editor:duplicate-lines")
            .is_some()
    );

    // Record ⌃⌥D in place of the default; the keys don't run commands.
    let old = keys("editor:duplicate-lines", cx)[0].clone();
    page.update(cx, |p, cx| {
        p.start_recording("editor:duplicate-lines", Some(old.clone()), cx)
    });
    let tabs = workspace.read_with(cx, |w, _| w.active_pane_tab_count());
    cx.simulate_keystrokes(&primary("cmd-n"));
    cx.run_until_parked();
    assert_eq!(
        workspace.read_with(cx, |w, _| w.active_pane_tab_count()),
        tabs,
        "⌘N was recorded, not run"
    );
    page.read_with(cx, |p, _| {
        assert_eq!(p.recording().map(|r| r.keys()), Some(primary("cmd-n")));
    });
    assert!(cx.debug_bounds("keymap-recording").is_some());
    // Escape cancels the recording (the page stays).
    cx.simulate_keystrokes("escape");
    page.read_with(cx, |p, _| assert!(p.recording().is_none()));
    assert_eq!(
        std::fs::read_to_string(&keymap_file).expect("read"),
        original
    );

    page.update(cx, |p, cx| {
        p.start_recording("editor:duplicate-lines", Some(old.clone()), cx)
    });
    cx.simulate_keystrokes("ctrl-alt-d enter");
    cx.run_until_parked();
    let written = std::fs::read_to_string(&keymap_file).expect("read");
    assert!(
        written.contains("\"ctrl-alt-d\" = \"editor:duplicate-lines\""),
        "{written}"
    );
    assert!(
        written.starts_with(&original),
        "the file's comments are kept"
    );
    assert_eq!(keys("editor:duplicate-lines", cx), vec!["ctrl-alt-d"]);
    page.read_with(cx, |p, cx| {
        assert!(p.rows(cx)[0].customized);
        assert!(p.error().is_none());
    });

    // Remove a default binding, then reset both commands.
    page.update(cx, |p, cx| {
        p.remove_binding("editor:undo", &primary("cmd-z"), cx)
    });
    cx.run_until_parked();
    assert!(keys("editor:undo", cx).is_empty());
    page.update(cx, |p, cx| {
        p.reset_command("editor:undo", cx);
        p.reset_command("editor:duplicate-lines", cx);
    });
    cx.run_until_parked();
    assert_eq!(keys("editor:undo", cx), vec![primary("cmd-z")]);
    assert_eq!(keys("editor:duplicate-lines", cx), vec![old]);
    assert_eq!(
        std::fs::read_to_string(&keymap_file).expect("read"),
        original
    );

    // Escape closes the editor; the keymap file is a command of its own.
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(workspace.read_with(cx, |w, _| w.keymap_page().is_none()));
    workspace.update_in(cx, |w, window, cx| {
        w.run_command("application:open-keymap-file", window, cx)
    });
    cx.run_until_parked();
    let editor = workspace
        .read_with(cx, |w, _| w.active_editor())
        .expect("keymap.toml open");
    editor.read_with(cx, |e, _| {
        let path = e.path.clone().expect("path");
        assert!(path.ends_with("editor/keymap.toml"), "{path:?}");
    });
}
