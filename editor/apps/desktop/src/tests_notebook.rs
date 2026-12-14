//! Jupyter notebooks (`.ipynb`) open in a notebook tab: cells as embedded
//! editors and rendered Markdown, outputs under them, cell editing and
//! saving that keeps the file's bytes.

use std::path::{Path, PathBuf};

use gpui::{Entity, TestAppContext, VisualTestContext};

use crate::notebook::NotebookView;
use crate::tests::{primary, workspace_window};
use crate::workspace::Workspace;

const FIXTURES: &[(&str, &str)] = &[
    (
        "jupyterlab.ipynb",
        include_str!("../../../crates/notebook/tests/fixtures/jupyterlab.ipynb"),
    ),
    (
        "images_errors.ipynb",
        include_str!("../../../crates/notebook/tests/fixtures/images_errors.ipynb"),
    ),
    (
        "colab.ipynb",
        include_str!("../../../crates/notebook/tests/fixtures/colab.ipynb"),
    ),
    (
        "vscode.ipynb",
        include_str!("../../../crates/notebook/tests/fixtures/vscode.ipynb"),
    ),
    (
        "v40_no_ids.ipynb",
        include_str!("../../../crates/notebook/tests/fixtures/v40_no_ids.ipynb"),
    ),
];

pub(crate) fn canonical_dir() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("canonical");
    (dir, root)
}

pub(crate) fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();
}

pub(crate) fn open_notebook(
    workspace: &Entity<Workspace>,
    path: &Path,
    cx: &mut VisualTestContext,
) -> Entity<NotebookView> {
    workspace.update_in(cx, |w, window, cx| {
        w.open_file(path, window, cx);
    });
    cx.run_until_parked();
    workspace
        .read_with(cx, |w, _| w.active_notebook())
        .expect("a notebook tab is active")
}

pub(crate) fn command(workspace: &Entity<Workspace>, name: &str, cx: &mut VisualTestContext) {
    workspace.update_in(cx, |w, window, cx| w.run_command(name, window, cx));
    cx.run_until_parked();
}

/// A notebook with one cell per `(type, source)`.
pub(crate) fn notebook_text(cells: &[(&str, &str)]) -> String {
    let mut notebook = ferrumeditor_notebook::Notebook::new();
    for (cell_type, source) in cells {
        let cell_type = match *cell_type {
            "markdown" => ferrumeditor_notebook::CellType::Markdown,
            _ => ferrumeditor_notebook::CellType::Code,
        };
        let cell = notebook.new_cell(cell_type, source);
        notebook.cells.push(cell);
    }
    notebook.to_ipynb()
}

#[gpui::test]
fn opening_and_saving_keeps_every_byte(cx: &mut TestAppContext) {
    let (workspace, cx) = workspace_window(cx);
    let (_dir, root) = canonical_dir();
    for (name, text) in FIXTURES {
        let path = root.join(name);
        std::fs::write(&path, text).expect("write");
        let notebook = open_notebook(&workspace, &path, cx);
        draw(cx);
        assert!(!notebook.read_with(cx, |n, cx| n.is_dirty(cx)), "{name}");
        // Saving an unchanged notebook (with live cell editors) writes the
        // same bytes.
        notebook.update(cx, |n, cx| n.save(cx)).expect("save");
        assert_eq!(
            std::fs::read_to_string(&path).expect("read"),
            *text,
            "{name}"
        );
    }
    let titles = workspace.read_with(cx, |w, cx| w.tab_titles(cx));
    assert_eq!(titles[0].0.len(), FIXTURES.len());
    assert!(titles[0].0.contains(&"colab.ipynb".to_string()));
}

#[gpui::test]
fn cells_render_with_editors_markdown_and_outputs(cx: &mut TestAppContext) {
    let (workspace, cx) = workspace_window(cx);
    let (_dir, root) = canonical_dir();
    let path = root.join("report.ipynb");
    std::fs::write(&path, FIXTURES[1].1).expect("write");
    let notebook = open_notebook(&workspace, &path, cx);
    draw(cx);
    notebook.read_with(cx, |n, cx| {
        assert_eq!(n.cell_count(), 3);
        assert_eq!(n.language(), ferrumeditor_core::language::Language::Python);
        // Code cells on screen have editors in the notebook's language.
        let editor = n.cell_editor(0).expect("live editor");
        assert_eq!(
            editor.read(cx).language(),
            ferrumeditor_core::language::Language::Python
        );
        assert!(editor.read(cx).embedded);
        // The image output decodes; the error shows its traceback.
        assert!(n.shown_kinds(0).iter().any(|k| k.starts_with("Image")));
        assert!(
            n.shown_kinds(2)
                .iter()
                .any(|k| k.contains("ZeroDivisionError") && k.contains("error: true"))
        );
    });
    assert!(cx.debug_bounds("notebook-cell-0").is_some());
    assert!(cx.debug_bounds("notebook-cell-2").is_some());

    // An embedded editor is as tall as its text.
    let editor = notebook.read_with(cx, |n, _| n.cell_editor(1).expect("editor"));
    editor.read_with(cx, |e, cx| {
        let layout = e.layout().expect("drawn");
        assert_eq!(layout.bounds.size.height, e.content_height(cx));
    });
}

#[gpui::test]
fn markdown_cells_edit_on_enter_and_render_again(cx: &mut TestAppContext) {
    let (workspace, cx) = workspace_window(cx);
    let (_dir, root) = canonical_dir();
    let path = root.join("notes.ipynb");
    std::fs::write(
        &path,
        notebook_text(&[("markdown", "# Title"), ("code", "x = 1")]),
    )
    .expect("write");
    let notebook = open_notebook(&workspace, &path, cx);
    draw(cx);
    // Rendered: no editor for the Markdown cell.
    assert!(notebook.read_with(cx, |n, _| n.cell_editor(0).is_none()));

    // Enter on the selected cell edits it.
    notebook.update_in(cx, |n, window, cx| n.select(0, window, cx));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(notebook.read_with(cx, |n, _| n.is_editing(0)));
    let editor = notebook.read_with(cx, |n, _| n.cell_editor(0).expect("editing"));
    cx.simulate_keystrokes(&primary("cmd-end"));
    cx.simulate_input(" two");
    assert_eq!(editor.read_with(cx, |e, _| e.state.text()), "# Title two");
    assert!(notebook.read_with(cx, |n, cx| n.is_dirty(cx)));

    // Selecting another cell renders it again, keeping the edit.
    notebook.update_in(cx, |n, window, cx| n.select(1, window, cx));
    notebook.read_with(cx, |n, cx| {
        assert!(!n.is_editing(0));
        assert!(n.cell_editor(0).is_none());
        assert_eq!(n.cell_texts(cx)[0], "# Title two");
        assert!(n.is_dirty(cx));
    });
}

#[gpui::test]
fn add_delete_move_and_retype_cells(cx: &mut TestAppContext) {
    let (workspace, cx) = workspace_window(cx);
    let (_dir, root) = canonical_dir();
    let path = root.join("cells.ipynb");
    std::fs::write(&path, notebook_text(&[("code", "a"), ("code", "b")])).expect("write");
    let notebook = open_notebook(&workspace, &path, cx);
    draw(cx);

    // A new code cell goes below the selected one, focused for typing.
    command(&workspace, "notebook:add-code-cell", cx);
    cx.simulate_input("c");
    draw(cx);
    notebook.read_with(cx, |n, cx| {
        assert_eq!(n.cell_texts(cx), ["a", "c", "b"]);
        assert_eq!(n.active_index(), 1);
        assert!(n.is_dirty(cx));
    });

    command(&workspace, "notebook:move-cell-down", cx);
    assert_eq!(
        notebook.read_with(cx, |n, cx| n.cell_texts(cx)),
        ["a", "b", "c"]
    );
    command(&workspace, "notebook:move-cell-up", cx);
    command(&workspace, "notebook:move-cell-up", cx);
    assert_eq!(
        notebook.read_with(cx, |n, cx| n.cell_texts(cx)),
        ["c", "a", "b"]
    );

    command(&workspace, "notebook:toggle-cell-type", cx);
    assert_eq!(
        notebook.read_with(cx, |n, _| n.cell_types()),
        ["markdown", "code", "code"]
    );
    command(&workspace, "notebook:select-next-cell", cx);
    command(&workspace, "notebook:delete-cell", cx);
    assert_eq!(notebook.read_with(cx, |n, cx| n.cell_texts(cx)), ["c", "b"]);

    // Saved, the file has the new cells; reopened, they are the same.
    cx.simulate_keystrokes(&primary("cmd-s"));
    cx.run_until_parked();
    assert!(!notebook.read_with(cx, |n, cx| n.is_dirty(cx)));
    let saved =
        ferrumeditor_notebook::Notebook::parse(&std::fs::read_to_string(&path).expect("read"))
            .expect("parses");
    let sources: Vec<_> = saved
        .cells
        .iter()
        .map(|c| (c.cell_type.as_str().to_string(), c.source.text()))
        .collect();
    assert_eq!(
        sources,
        [
            ("markdown".to_string(), "c".to_string()),
            ("code".to_string(), "b".to_string())
        ]
    );
    assert!(saved.cells.iter().all(|c| c.id.is_some()));
}

#[gpui::test]
fn only_cells_near_the_screen_keep_editors(cx: &mut TestAppContext) {
    let (workspace, cx) = workspace_window(cx);
    let (_dir, root) = canonical_dir();
    let path = root.join("long.ipynb");
    let sources: Vec<String> = (0..300).map(|i| format!("x = {i}")).collect();
    let cells: Vec<(&str, &str)> = sources.iter().map(|s| ("code", s.as_str())).collect();
    let text = notebook_text(&cells);
    std::fs::write(&path, &text).expect("write");
    let notebook = open_notebook(&workspace, &path, cx);
    draw(cx);
    let live = notebook.read_with(cx, |n, _| n.live_editors());
    assert!(live > 0 && live < 100, "{live} live editors");
    // Every cell's text is still there, and saving changes nothing.
    notebook.update(cx, |n, cx| n.save(cx)).expect("save");
    assert_eq!(std::fs::read_to_string(&path).expect("read"), text);
}

#[gpui::test]
fn a_notebook_that_does_not_parse_opens_as_text(cx: &mut TestAppContext) {
    let (workspace, cx) = workspace_window(cx);
    let (_dir, root) = canonical_dir();
    let path = root.join("broken.ipynb");
    std::fs::write(&path, "{ not json").expect("write");
    workspace.update_in(cx, |w, window, cx| {
        w.open_file(&path, window, cx);
    });
    cx.run_until_parked();
    assert!(workspace.read_with(cx, |w, _| w.active_notebook().is_none()));
    assert!(workspace.read_with(cx, |w, _| w.active_editor().is_some()));
    assert!(
        workspace
            .read_with(cx, |w, _| w.notice_message())
            .is_some_and(|m| m.contains("as a notebook"))
    );
}
