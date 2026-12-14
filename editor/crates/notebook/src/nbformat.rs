//! The nbformat v4 notebook (`.ipynb`).
//!
//! Reading and writing an unchanged notebook gives back the same bytes:
//! the layout ([`Style`]) is detected, keys keep their order, unknown keys
//! are kept, and sources keep their string-or-list form. A new notebook is
//! written as nbformat writes it (one-space indent, non-ASCII kept, a
//! trailing newline).

use crate::fields::{self, merge};
use crate::json::{self, Json, JsonError, Object, Style};
use crate::multiline::MultilineString;
use crate::output::Output;

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum NotebookError {
    #[error(transparent)]
    Json(#[from] JsonError),
    #[error("a notebook is a JSON object")]
    NotAnObject,
    #[error("nbformat {0}.{1} is not supported (only version 4)")]
    UnsupportedVersion(u64, u64),
    #[error("invalid notebook: {0}")]
    Invalid(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Notebook {
    pub nbformat: u64,
    pub nbformat_minor: u64,
    pub metadata: Object,
    pub cells: Vec<Cell>,
    /// How the file was laid out; new notebooks use nbformat's layout.
    pub style: Style,
    raw: Object,
}

impl Default for Notebook {
    fn default() -> Self {
        Self::new()
    }
}

impl Notebook {
    /// An empty nbformat 4.5 notebook.
    pub fn new() -> Self {
        Self {
            nbformat: 4,
            nbformat_minor: 5,
            metadata: Object::default(),
            cells: Vec::new(),
            style: Style::default(),
            raw: Object::default(),
        }
    }

    pub fn parse(text: &str) -> Result<Self, NotebookError> {
        let (value, style) = json::parse(text)?;
        let Json::Object(raw) = value else {
            return Err(NotebookError::NotAnObject);
        };
        let nbformat = fields::count(&raw, "nbformat").unwrap_or(0);
        let nbformat_minor = fields::count(&raw, "nbformat_minor").unwrap_or(0);
        if nbformat != 4 {
            return Err(NotebookError::UnsupportedVersion(nbformat, nbformat_minor));
        }
        let cells = match raw.get("cells") {
            Some(Json::Array(cells)) => cells
                .iter()
                .enumerate()
                .map(|(i, cell)| Cell::from_json(cell).map_err(|e| invalid_cell(i, e)))
                .collect::<Result<_, _>>()?,
            Some(_) => return Err(NotebookError::Invalid("`cells` is not a list".into())),
            None => Vec::new(),
        };
        Ok(Self {
            nbformat,
            nbformat_minor,
            metadata: fields::object(&raw, "metadata"),
            cells,
            style,
            raw,
        })
    }

    /// The notebook as `.ipynb` text.
    pub fn to_ipynb(&self) -> String {
        json::write(&self.to_json(), &self.style)
    }

    pub fn to_json(&self) -> Json {
        Json::Object(merge(
            &self.raw,
            vec![
                (
                    "cells",
                    Some(Json::Array(self.cells.iter().map(Cell::to_json).collect())),
                ),
                ("metadata", Some(Json::Object(self.metadata.clone()))),
                ("nbformat", Some(Json::from(self.nbformat))),
                ("nbformat_minor", Some(Json::from(self.nbformat_minor))),
            ],
        ))
    }

    /// Whether cells carry ids (nbformat 4.5 and later).
    pub fn uses_cell_ids(&self) -> bool {
        self.nbformat_minor >= 5
    }

    /// A new cell, with an id when this notebook's version has them.
    pub fn new_cell(&self, cell_type: CellType, source: &str) -> Cell {
        let mut cell = Cell::new(cell_type, source);
        if self.uses_cell_ids() {
            cell.id = Some(new_cell_id());
        }
        cell
    }

    /// Gives every cell an id, upgrading the notebook to 4.5 (as nbformat
    /// does when it upgrades a notebook).
    pub fn ensure_cell_ids(&mut self) {
        self.nbformat_minor = self.nbformat_minor.max(5);
        for cell in &mut self.cells {
            if cell.id.is_none() {
                cell.id = Some(new_cell_id());
            }
        }
    }

    /// `metadata.kernelspec.name`.
    pub fn kernel_name(&self) -> Option<&str> {
        self.metadata.get("kernelspec")?.get("name")?.as_str()
    }

    /// `metadata.language_info.name`, else `metadata.kernelspec.language`.
    pub fn language(&self) -> Option<&str> {
        let from_info = self
            .metadata
            .get("language_info")
            .and_then(|i| i.get("name"));
        let from_spec = self
            .metadata
            .get("kernelspec")
            .and_then(|k| k.get("language"));
        from_info.or(from_spec)?.as_str()
    }
}

fn invalid_cell(index: usize, message: String) -> NotebookError {
    NotebookError::Invalid(format!("cell {index}: {message}"))
}

/// An id like nbformat's: eight hex digits of a random UUID.
pub fn new_cell_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..8].to_string()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CellType {
    Code,
    Markdown,
    Raw,
    /// A type this version does not know, kept as is.
    Other(String),
}

impl CellType {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Code => "code",
            Self::Markdown => "markdown",
            Self::Raw => "raw",
            Self::Other(name) => name,
        }
    }

    fn from_name(name: &str) -> Self {
        match name {
            "code" => Self::Code,
            "markdown" => Self::Markdown,
            "raw" => Self::Raw,
            other => Self::Other(other.to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Cell {
    pub id: Option<String>,
    pub cell_type: CellType,
    pub source: MultilineString,
    pub metadata: Object,
    /// Code cells only (`None` is written as `null`).
    pub execution_count: Option<u64>,
    /// Code cells only.
    pub outputs: Vec<Output>,
    /// Markdown and raw cells: images pasted into the cell.
    pub attachments: Option<Object>,
    raw: Object,
}

impl Cell {
    /// A new cell without an id (see [`Notebook::new_cell`]).
    pub fn new(cell_type: CellType, source: &str) -> Self {
        Self {
            id: None,
            cell_type,
            source: MultilineString::new(source),
            metadata: Object::default(),
            execution_count: None,
            outputs: Vec::new(),
            attachments: None,
            raw: Object::default(),
        }
    }

    pub fn is_code(&self) -> bool {
        self.cell_type == CellType::Code
    }

    fn from_json(value: &Json) -> Result<Self, String> {
        let raw = value.as_object().ok_or("not an object")?.clone();
        let cell_type = fields::string(&raw, "cell_type").ok_or("no `cell_type`")?;
        let source = match raw.get("source") {
            Some(source) => MultilineString::from_json(source).ok_or("bad `source`")?,
            None => MultilineString::default(),
        };
        let outputs = match raw.get("outputs") {
            Some(Json::Array(outputs)) => outputs.iter().map(Output::from_json).collect(),
            Some(_) => return Err("`outputs` is not a list".into()),
            None => Vec::new(),
        };
        Ok(Self {
            id: fields::string(&raw, "id"),
            cell_type: CellType::from_name(&cell_type),
            source,
            metadata: fields::object(&raw, "metadata"),
            execution_count: fields::count(&raw, "execution_count"),
            outputs,
            attachments: raw.get("attachments").and_then(Json::as_object).cloned(),
            raw,
        })
    }

    pub fn to_json(&self) -> Json {
        let code = self.is_code();
        Json::Object(merge(
            &self.raw,
            vec![
                ("attachments", self.attachments.clone().map(Json::Object)),
                ("cell_type", Some(Json::from(self.cell_type.as_str()))),
                (
                    "execution_count",
                    code.then(|| fields::count_json(self.execution_count)),
                ),
                ("id", self.id.as_deref().map(Json::from)),
                ("metadata", Some(Json::Object(self.metadata.clone()))),
                (
                    "outputs",
                    code.then(|| Json::Array(self.outputs.iter().map(Output::to_json).collect())),
                ),
                ("source", Some(self.source.to_json())),
            ],
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_notebook_writes_like_nbformat() {
        let mut nb = Notebook::new();
        let cell = nb.new_cell(CellType::Code, "print(1)\n");
        nb.cells.push(cell);
        let text = nb.to_ipynb();
        assert!(text.starts_with("{\n \"cells\": [\n  {\n   \"cell_type\": \"code\",\n"));
        assert!(text.ends_with(" \"nbformat\": 4,\n \"nbformat_minor\": 5\n}\n"));
        let back = Notebook::parse(&text).expect("parses");
        assert_eq!(back.cells[0].source.text(), "print(1)\n");
        assert_eq!(back.cells[0].id.as_ref().map(String::len), Some(8));
    }

    #[test]
    fn changing_a_cell_to_markdown_drops_code_fields() {
        let text = r#"{"cells": [{"cell_type": "code", "execution_count": 3, "metadata": {}, "outputs": [], "source": "x"}], "metadata": {}, "nbformat": 4, "nbformat_minor": 4}"#;
        let mut nb = Notebook::parse(text).expect("parses");
        nb.cells[0].cell_type = CellType::Markdown;
        let out = nb.to_ipynb();
        assert!(!out.contains("outputs") && !out.contains("execution_count"));
    }

    #[test]
    fn rejects_other_versions() {
        let v3 = r#"{"nbformat": 3, "nbformat_minor": 0, "worksheets": []}"#;
        assert_eq!(
            Notebook::parse(v3),
            Err(NotebookError::UnsupportedVersion(3, 0))
        );
        assert_eq!(Notebook::parse("[]"), Err(NotebookError::NotAnObject));
    }

    #[test]
    fn ensure_cell_ids_upgrades_to_4_5() {
        let text = r#"{"cells": [{"cell_type": "raw", "metadata": {}, "source": ""}], "metadata": {}, "nbformat": 4, "nbformat_minor": 2}"#;
        let mut nb = Notebook::parse(text).expect("parses");
        assert!(!nb.uses_cell_ids());
        nb.ensure_cell_ids();
        assert_eq!(nb.nbformat_minor, 5);
        assert!(nb.cells[0].id.is_some());
    }
}
