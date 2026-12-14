//! The percent script format (`# %%` cells, as in VS Code, Spyder and
//! jupytext): a plain script where each `# %%` line starts a cell, with
//! `[markdown]` or `[raw]` cells written as comments.
//!
//! An unchanged script writes back the same bytes; edited cells are written
//! as jupytext writes them.

use crate::multiline::split_lines;
use crate::nbformat::{CellType, Notebook};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PercentScript {
    /// Comment lines before the first cell (a jupytext YAML header), kept
    /// as is.
    pub header: String,
    pub cells: Vec<PercentCell>,
    /// The line comment: `#` (Python, R, Julia, shell) or `//`.
    pub comment: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PercentCell {
    pub cell_type: CellType,
    /// The text after `%%` before any `[kind]`, e.g. `# %% Load data`.
    pub title: Option<String>,
    /// The cell's text (markdown without its `# ` prefixes, no trailing
    /// blank lines).
    pub source: String,
    /// The marker line as read, with its line ending (`None` for code
    /// before the first marker).
    marker: Option<String>,
    /// The body as read, and the source it gave: when `source` is still
    /// that, the body is written back as is.
    body: String,
    read_source: String,
    from_file: bool,
}

impl PercentCell {
    pub fn new(cell_type: CellType, source: &str) -> Self {
        Self {
            cell_type,
            title: None,
            source: source.to_string(),
            marker: None,
            body: String::new(),
            read_source: String::new(),
            from_file: false,
        }
    }
}

impl PercentScript {
    /// Parses a script whose line comment is `comment` (`"#"`, `"//"`).
    pub fn parse(text: &str, comment: &str) -> Self {
        let marker_prefix = format!("{comment} %%");
        let is_marker = |line: &str| {
            line.strip_prefix(&marker_prefix)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '\t', '\r', '\n']))
        };
        let lines = split_lines(text);
        let first = lines
            .iter()
            .position(|l| is_marker(l))
            .unwrap_or(lines.len());
        let leading = lines[..first].concat();
        let leading_is_header = lines[..first]
            .iter()
            .all(|l| l.trim().is_empty() || l.trim_start().starts_with(comment));

        let mut script = Self {
            header: String::new(),
            cells: Vec::new(),
            comment: comment.to_string(),
        };
        if leading_is_header {
            script.header = leading;
        } else {
            script.cells.push(script.read_cell(None, &leading));
        }
        let mut index = first;
        while index < lines.len() {
            let end = (index + 1..lines.len())
                .find(|&i| is_marker(&lines[i]))
                .unwrap_or(lines.len());
            let body = lines[index + 1..end].concat();
            let cell = script.read_cell(Some(lines[index].clone()), &body);
            script.cells.push(cell);
            index = end;
        }
        script
    }

    fn read_cell(&self, marker: Option<String>, body: &str) -> PercentCell {
        let options = marker
            .as_deref()
            .map(|m| m[self.comment.len() + 3..].trim())
            .unwrap_or("");
        let (cell_type, title) = parse_options(options);
        let source = match cell_type {
            CellType::Code => trim_blank_end(body),
            _ => trim_blank_end(&uncomment(body, &self.comment)),
        };
        PercentCell {
            cell_type,
            title,
            read_source: source.clone(),
            source,
            marker,
            body: body.to_string(),
            from_file: true,
        }
    }

    pub fn to_text(&self) -> String {
        let mut out = self.header.clone();
        let count = self.cells.len();
        for (i, cell) in self.cells.iter().enumerate() {
            match &cell.marker {
                Some(marker) if self.marker_matches(cell, marker) => out.push_str(marker),
                None if cell.from_file => {}
                _ => {
                    out.push_str(&self.marker_line(cell));
                    out.push('\n');
                }
            }
            let last = i + 1 == count;
            if cell.from_file && cell.source == cell.read_source {
                out.push_str(&cell.body);
                let next_is_new = self.cells.get(i + 1).is_some_and(|c| !c.from_file);
                if next_is_new && !out.ends_with("\n\n") {
                    if !out.ends_with('\n') {
                        out.push('\n');
                    }
                    out.push('\n');
                }
                continue;
            }
            let text = match cell.cell_type {
                CellType::Code => cell.source.clone(),
                _ => comment_out(&cell.source, &self.comment),
            };
            out.push_str(&text);
            if !text.is_empty() && !text.ends_with('\n') {
                out.push('\n');
            }
            if !last {
                out.push('\n');
            }
        }
        out
    }

    /// Whether a marker read from the file still says what the cell is.
    fn marker_matches(&self, cell: &PercentCell, marker: &str) -> bool {
        let options = marker[self.comment.len() + 3..].trim();
        parse_options(options) == (cell.cell_type.clone(), cell.title.clone())
    }

    fn marker_line(&self, cell: &PercentCell) -> String {
        let mut line = format!("{} %%", self.comment);
        if let Some(title) = &cell.title {
            line.push(' ');
            line.push_str(title);
        }
        match cell.cell_type {
            CellType::Markdown => line.push_str(" [markdown]"),
            CellType::Raw => line.push_str(" [raw]"),
            _ => {}
        }
        line
    }

    /// A notebook with these cells (no outputs).
    pub fn to_notebook(&self) -> Notebook {
        let mut notebook = Notebook::new();
        for cell in &self.cells {
            let new = notebook.new_cell(cell.cell_type.clone(), &cell.source);
            notebook.cells.push(new);
        }
        notebook
    }

    /// A script with a notebook's code, markdown and raw cells.
    pub fn from_notebook(notebook: &Notebook, comment: &str) -> Self {
        let cells = notebook
            .cells
            .iter()
            .map(|cell| {
                let text = cell.source.text();
                PercentCell::new(cell.cell_type.clone(), text.trim_end_matches('\n'))
            })
            .collect();
        Self {
            header: String::new(),
            cells,
            comment: comment.to_string(),
        }
    }
}

/// `Title [markdown]` → (Markdown, Some("Title")).
fn parse_options(options: &str) -> (CellType, Option<String>) {
    let (title, kind) = match options.find('[') {
        Some(open) => {
            let close = options[open..]
                .find(']')
                .map_or(options.len(), |c| open + c);
            (&options[..open], options[open + 1..close].trim())
        }
        None => (options, ""),
    };
    let cell_type = match kind {
        "markdown" | "md" => CellType::Markdown,
        "raw" => CellType::Raw,
        _ => CellType::Code,
    };
    let title = title.trim();
    (cell_type, (!title.is_empty()).then(|| title.to_string()))
}

fn trim_blank_end(text: &str) -> String {
    let mut lines: Vec<&str> = text.lines().collect();
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

fn uncomment(text: &str, comment: &str) -> String {
    text.lines()
        .map(|line| {
            let with_space = format!("{comment} ");
            line.strip_prefix(&with_space)
                .or_else(|| line.strip_prefix(comment))
                .unwrap_or(line)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn comment_out(text: &str, comment: &str) -> String {
    text.lines()
        .map(|line| {
            if line.is_empty() {
                comment.to_string()
            } else {
                format!("{comment} {line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCRIPT: &str = "# ---\n# jupyter:\n#   kernelspec:\n#     name: python3\n# ---\n\n# %% [markdown]\n# # Title\n#\n# Some *text*.\n\n# %% Load data\nimport pandas as pd\ndf = pd.read_csv(\"x.csv\")\n\n\n# %%\ndf.head()\n";

    #[test]
    fn parses_cells_and_round_trips() {
        let script = PercentScript::parse(SCRIPT, "#");
        assert!(script.header.starts_with("# ---\n"));
        assert_eq!(script.cells.len(), 3);
        assert_eq!(script.cells[0].cell_type, CellType::Markdown);
        assert_eq!(script.cells[0].source, "# Title\n\nSome *text*.");
        assert_eq!(script.cells[1].title.as_deref(), Some("Load data"));
        assert_eq!(
            script.cells[1].source,
            "import pandas as pd\ndf = pd.read_csv(\"x.csv\")"
        );
        assert_eq!(script.cells[2].source, "df.head()");
        assert_eq!(script.to_text(), SCRIPT);
    }

    #[test]
    fn code_before_the_first_marker_is_a_cell() {
        let text = "import os\n\n# %%\nprint(1)\n";
        let script = PercentScript::parse(text, "#");
        assert_eq!(script.header, "");
        assert_eq!(script.cells[0].source, "import os");
        assert_eq!(script.to_text(), text);
    }

    #[test]
    fn edited_and_new_cells_are_written_like_jupytext() {
        let mut script = PercentScript::parse("# %%\nx = 1\n\n# %%\ny = 2\n", "#");
        script.cells[1].source = "y = 3".into();
        script
            .cells
            .push(PercentCell::new(CellType::Markdown, "Note\n\nmore"));
        assert_eq!(
            script.to_text(),
            "# %%\nx = 1\n\n# %%\ny = 3\n\n# %% [markdown]\n# Note\n#\n# more\n"
        );
    }

    #[test]
    fn slash_comments_and_notebook_conversion() {
        let script = PercentScript::parse("// %%\nlet x = 1;\n// %% [md]\n// hi\n", "//");
        assert_eq!(script.cells[1].cell_type, CellType::Markdown);
        assert_eq!(script.cells[1].source, "hi");
        let notebook = script.to_notebook();
        assert_eq!(notebook.cells[0].source.text(), "let x = 1;");
        let back = PercentScript::from_notebook(&notebook, "//");
        assert_eq!(
            back.to_text(),
            "// %%\nlet x = 1;\n\n// %% [markdown]\n// hi\n"
        );
    }
}
