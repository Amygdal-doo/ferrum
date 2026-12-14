//! Golden round trips: each fixture is laid out the way one tool writes
//! notebooks, and reading then writing it must give back the same bytes.

use ferrumeditor_notebook::{CellType, Notebook, OutputArea, OutputKind, Rich};

const FIXTURES: &[(&str, &str)] = &[
    ("jupyterlab", include_str!("fixtures/jupyterlab.ipynb")),
    ("vscode", include_str!("fixtures/vscode.ipynb")),
    ("colab", include_str!("fixtures/colab.ipynb")),
    ("v40_no_ids", include_str!("fixtures/v40_no_ids.ipynb")),
    (
        "images_errors",
        include_str!("fixtures/images_errors.ipynb"),
    ),
];

fn load(name: &str) -> Notebook {
    let text = FIXTURES
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, t)| *t)
        .expect("fixture");
    Notebook::parse(text).expect("parses")
}

#[test]
fn every_fixture_round_trips_byte_for_byte() {
    for (name, text) in FIXTURES {
        let notebook = Notebook::parse(text).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(&notebook.to_ipynb(), text, "{name} changed on round trip");
    }
}

#[test]
fn an_edit_changes_only_that_cell() {
    let (_, text) = FIXTURES[0];
    let mut notebook = load("jupyterlab");
    notebook.cells[1]
        .source
        .set_text("import pandas as pd\nregion = \"Genève\"");
    let written = notebook.to_ipynb();
    let changed: Vec<_> = text
        .lines()
        .zip(written.lines())
        .filter(|(a, b)| a != b)
        .collect();
    assert_eq!(text.lines().count(), written.lines().count());
    assert_eq!(
        changed,
        [(
            "    \"region = \\\"Zürich\\\"\"",
            "    \"region = \\\"Genève\\\"\""
        )]
    );
}

#[test]
fn jupyterlab_model() {
    let notebook = load("jupyterlab");
    assert_eq!(notebook.kernel_name(), Some("python3"));
    assert_eq!(notebook.language(), Some("python"));
    assert!(notebook.uses_cell_ids());
    assert_eq!(notebook.cells[0].cell_type, CellType::Markdown);
    assert!(notebook.cells[0].source.text().contains("📈"));
    assert_eq!(notebook.cells[3].execution_count, None);
    let outputs = &notebook.cells[2].outputs;
    assert_eq!(outputs[0].stream_text().map(|t| t.0), Some("stdout"));
    // HTML beats a text/plain repr, shown as text.
    let Some(Rich::Text(table)) = outputs[1].render() else {
        panic!("text");
    };
    assert_eq!(table, "\tcity\tsales\n0\tZürich\t1.5");
}

#[test]
fn vscode_keeps_number_spellings() {
    let notebook = load("vscode");
    let written = notebook.to_ipynb();
    assert!(written.contains("\"threshold\": 1e-7"));
    assert!(written.contains("\"ratio\": 0.00001"));
    assert_eq!(notebook.nbformat_minor, 2);
}

#[test]
fn colab_widgets_and_unsorted_keys() {
    let notebook = load("colab");
    assert_eq!(notebook.style.indent.as_deref(), Some("  "));
    assert_eq!(notebook.style.suffix, "");
    assert!(!notebook.uses_cell_ids());
    assert!(notebook.cells.iter().all(|c| c.id.is_none()));
    let widgets = notebook.metadata.get("widgets").expect("widget state");
    assert!(
        widgets
            .get("application/vnd.jupyter.widget-state+json")
            .is_some()
    );
    let OutputKind::DisplayData { data, .. } = &notebook.cells[1].outputs[0].kind else {
        panic!("display data");
    };
    // No renderer for widgets: falls back to text/plain.
    assert_eq!(data.preferred_mime(), Some("text/plain"));
}

#[test]
fn v40_string_sources_raw_cells_and_attachments() {
    let notebook = load("v40_no_ids");
    assert!(notebook.style.ascii_only);
    assert!(!notebook.cells[0].source.is_list());
    assert!(notebook.cells[0].attachments.is_some());
    assert_eq!(notebook.cells[1].cell_type, CellType::Raw);
    assert_eq!(
        notebook.cells[2].source.text(),
        "print('naïve ½ → ok')\n6 * 7"
    );
    let mut notebook = notebook;
    notebook.cells[2].source.set_text("6 * 9");
    assert!(notebook.to_ipynb().contains("   \"source\": \"6 * 9\"\n"));
}

#[test]
fn images_and_errors_render() {
    let notebook = load("images_errors");
    let outputs = &notebook.cells[0].outputs;
    let Some(Rich::Image { mime, bytes }) = outputs[0].render() else {
        panic!("png");
    };
    assert_eq!(mime, "image/png");
    assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert!(matches!(outputs[1].render(), Some(Rich::Svg(svg)) if svg.starts_with("<svg")));
    assert_eq!(
        notebook.cells[1].outputs[0].stream_text().map(|t| t.0),
        Some("stderr")
    );
    let OutputKind::Error {
        ename, traceback, ..
    } = &notebook.cells[2].outputs[0].kind
    else {
        panic!("error");
    };
    assert_eq!(ename, "ZeroDivisionError");
    assert!(traceback[0].starts_with("\u{1b}[0;31m"));
}

#[test]
fn kernel_outputs_are_written_like_nbformat() {
    let mut notebook = load("images_errors");
    let mut area = OutputArea::default();
    for (msg_type, content) in [
        (
            "stream",
            serde_json::json!({"name": "stdout", "text": "a\nb"}),
        ),
        (
            "stream",
            serde_json::json!({"name": "stdout", "text": "c\n"}),
        ),
        (
            "execute_result",
            serde_json::json!({"execution_count": 9, "data": {"text/plain": "x\ny"}, "metadata": {}}),
        ),
    ] {
        let output =
            ferrumeditor_notebook::Output::from_message(msg_type, &content).expect("output");
        area.push(output, None);
    }
    notebook.cells[2].outputs = area.into_outputs();
    notebook.cells[2].execution_count = Some(9);
    let written = notebook.to_ipynb();
    assert!(written.contains(
        "     \"name\": \"stdout\",\n     \"output_type\": \"stream\",\n     \"text\": [\n      \"a\\n\",\n      \"bc\\n\"\n     ]"
    ), "{written}");
    let back = Notebook::parse(&written).expect("parses");
    assert_eq!(back.cells[2].outputs.len(), 2);
}
