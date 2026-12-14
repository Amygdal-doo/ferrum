//! Inlay hints (`textDocument/inlayHint`): parameter names and inferred
//! types the editor draws between the characters, never in the buffer.

use serde_json::{Value, json};

use super::position::{Position, PositionEncoding, offset_to_position, position_to_offset};
use crate::buffer::Buffer;

/// Longest hint label drawn (longer ones are cut with `…`).
const MAX_LABEL: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InlayKind {
    Type,
    Parameter,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlayHint {
    pub position: Position,
    pub label: String,
    pub kind: InlayKind,
    pub padding_left: bool,
    pub padding_right: bool,
}

impl InlayHint {
    /// The text drawn: the label with its padding spaces.
    pub fn text(&self) -> String {
        let mut text = String::new();
        if self.padding_left {
            text.push(' ');
        }
        text.push_str(&self.label);
        if self.padding_right {
            text.push(' ');
        }
        text
    }
}

/// `textDocument/inlayHint` params for the buffer rows `rows` (end
/// exclusive).
pub fn inlay_hint_params(
    uri: &str,
    buffer: &Buffer,
    rows: std::ops::Range<usize>,
    encoding: PositionEncoding,
) -> Value {
    let start = buffer.line_start(rows.start.min(buffer.line_count().saturating_sub(1)));
    let end = if rows.end >= buffer.line_count() {
        buffer.len()
    } else {
        buffer.line_start(rows.end)
    };
    json!({
        "textDocument": { "uri": uri },
        "range": {
            "start": offset_to_position(buffer, start, encoding).to_json(),
            "end": offset_to_position(buffer, end.max(start), encoding).to_json(),
        },
    })
}

/// An `InlayHint[]` answer (`null` → none). Labels made of parts are
/// joined; newlines become spaces; very long labels are shortened.
pub fn parse_inlay_hints(value: &Value) -> Vec<InlayHint> {
    let Some(items) = value.as_array() else {
        return Vec::new();
    };
    let mut hints: Vec<InlayHint> = items
        .iter()
        .filter_map(|item| {
            let position: Position = serde_json::from_value(item["position"].clone()).ok()?;
            let label = match &item["label"] {
                Value::String(text) => text.clone(),
                Value::Array(parts) => parts
                    .iter()
                    .filter_map(|p| p["value"].as_str())
                    .collect::<String>(),
                _ => return None,
            };
            let label = shorten(&label.replace(['\n', '\r'], " "));
            if label.trim().is_empty() {
                return None;
            }
            Some(InlayHint {
                position,
                label,
                kind: match item["kind"].as_u64() {
                    Some(1) => InlayKind::Type,
                    Some(2) => InlayKind::Parameter,
                    _ => InlayKind::Other,
                },
                padding_left: item["paddingLeft"].as_bool().unwrap_or(false),
                padding_right: item["paddingRight"].as_bool().unwrap_or(false),
            })
        })
        .collect();
    hints.sort_by_key(|h| h.position);
    hints
}

fn shorten(label: &str) -> String {
    if label.chars().count() <= MAX_LABEL {
        return label.to_string();
    }
    let mut short: String = label.chars().take(MAX_LABEL - 1).collect();
    short.push('…');
    short
}

/// Hints as (buffer offset, drawn text), sorted by offset.
pub fn hints_to_offsets(
    buffer: &Buffer,
    hints: &[InlayHint],
    encoding: PositionEncoding,
) -> Vec<(usize, String)> {
    let mut out: Vec<(usize, String)> = hints
        .iter()
        .filter(|h| (h.position.line as usize) < buffer.line_count())
        .map(|h| (position_to_offset(buffer, h.position, encoding), h.text()))
        .collect();
    out.sort_by_key(|(offset, _)| *offset);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hints_parse_with_parts_padding_and_kinds() {
        let hints = parse_inlay_hints(&json!([
            {"position": {"line": 1, "character": 7}, "label": ": i32", "kind": 1},
            {"position": {"line": 0, "character": 4},
             "label": [{"value": "a"}, {"value": ":", "tooltip": "x"}],
             "kind": 2, "paddingRight": true},
            {"position": {"line": 2, "character": 0}, "label": "  "},
            {"label": "no position"}
        ]));
        assert_eq!(hints.len(), 2);
        assert_eq!(hints[0].text(), "a: ");
        assert_eq!(hints[0].kind, InlayKind::Parameter);
        assert_eq!(hints[1].text(), ": i32");
        assert_eq!(hints[1].kind, InlayKind::Type);
        assert!(parse_inlay_hints(&Value::Null).is_empty());
        let long = parse_inlay_hints(&json!([
            {"position": {"line": 0, "character": 0}, "label": "x".repeat(200), "paddingLeft": true}
        ]));
        assert!(long[0].text().starts_with(" x") && long[0].text().ends_with('…'));
        assert_eq!(long[0].label.chars().count(), MAX_LABEL);
    }

    #[test]
    fn hints_map_to_offsets_in_utf16() {
        let buffer = Buffer::new("let 😀x = f(1);\nnext\n");
        let hints = parse_inlay_hints(&json!([
            {"position": {"line": 0, "character": 7}, "label": ": u8"},
            {"position": {"line": 0, "character": 12}, "label": "n:", "paddingRight": true},
            {"position": {"line": 9, "character": 0}, "label": "gone"}
        ]));
        let offsets = hints_to_offsets(&buffer, &hints, PositionEncoding::Utf16);
        assert_eq!(
            offsets,
            vec![(9, ": u8".to_string()), (14, "n: ".to_string())]
        );
        assert_eq!(&buffer.slice(4..9), "😀x");
        let params = inlay_hint_params("file:///a.rs", &buffer, 0..1, PositionEncoding::Utf16);
        assert_eq!(params["range"]["end"], json!({"line": 1, "character": 0}));
        let all = inlay_hint_params("file:///a.rs", &buffer, 0..99, PositionEncoding::Utf16);
        assert_eq!(all["range"]["end"], json!({"line": 2, "character": 0}));
    }
}
