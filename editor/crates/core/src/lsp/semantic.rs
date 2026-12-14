//! Semantic tokens (`textDocument/semanticTokens/full` and `/full/delta`):
//! the server's legend, the packed token data, delta edits, and the
//! mapping of token types and modifiers onto the theme's syntax names so
//! they can be laid over the tree-sitter highlights.

use serde_json::Value;

use super::position::{PositionEncoding, units_to_column};
use crate::buffer::Buffer;
use crate::highlight::{HIGHLIGHT_NAMES, HighlightSpan};

/// Token type and modifier names, by index (`semanticTokensProvider.legend`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Legend {
    pub types: Vec<String>,
    pub modifiers: Vec<String>,
}

impl Legend {
    /// From the server's capabilities; `None` without semantic tokens.
    pub fn from_capabilities(capabilities: &Value) -> Option<Self> {
        let provider = &capabilities["semanticTokensProvider"];
        let full = &provider["full"];
        if !(full.as_bool() == Some(true) || full.is_object()) {
            return None;
        }
        let names = |key: &str| -> Vec<String> {
            provider["legend"][key]
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .map(|v| v.as_str().unwrap_or_default().to_string())
                        .collect()
                })
                .unwrap_or_default()
        };
        Some(Self {
            types: names("tokenTypes"),
            modifiers: names("tokenModifiers"),
        })
    }
}

/// Whether the server answers `semanticTokens/full/delta`.
pub fn supports_delta(capabilities: &Value) -> bool {
    capabilities["semanticTokensProvider"]["full"]["delta"].as_bool() == Some(true)
}

/// A tokens answer: a full `{resultId, data}` or a delta
/// `{resultId, edits}` applied to `previous`.
pub fn tokens_from_answer(value: &Value, previous: &[u32]) -> Option<(Option<String>, Vec<u32>)> {
    let result_id = value["resultId"].as_str().map(str::to_string);
    if let Some(data) = value["data"].as_array() {
        let data = data
            .iter()
            .map(|n| n.as_u64().unwrap_or(0) as u32)
            .collect();
        return Some((result_id, data));
    }
    let edits = value["edits"].as_array()?;
    let mut edits: Vec<(usize, usize, Vec<u32>)> = edits
        .iter()
        .map(|e| {
            (
                e["start"].as_u64().unwrap_or(0) as usize,
                e["deleteCount"].as_u64().unwrap_or(0) as usize,
                e["data"]
                    .as_array()
                    .map(|d| d.iter().map(|n| n.as_u64().unwrap_or(0) as u32).collect())
                    .unwrap_or_default(),
            )
        })
        .collect();
    // Edits refer to the previous array: apply from the back.
    edits.sort_by_key(|e| std::cmp::Reverse(e.0));
    let mut data = previous.to_vec();
    for (start, delete, insert) in edits {
        if start > data.len() {
            return None;
        }
        let end = (start + delete).min(data.len());
        data.splice(start..end, insert);
    }
    Some((result_id, data))
}

/// The syntax name for a token type with its modifiers (`None` leaves
/// the tree-sitter colour).
pub fn highlight_name(token_type: &str, modifiers: &[&str]) -> Option<&'static str> {
    let has = |m: &str| modifiers.contains(&m);
    let library = has("defaultLibrary");
    Some(match token_type {
        "namespace" | "module" | "crate" => "module",
        "type" | "class" | "enum" | "interface" | "struct" | "typeParameter" | "typeAlias"
        | "union" | "trait" | "selfTypeKeyword" => {
            if library {
                "type.builtin"
            } else {
                "type"
            }
        }
        "builtinType" => "type.builtin",
        "parameter" => "variable.parameter",
        "variable" if has("readonly") && has("static") || has("constant") => "constant",
        "variable" | "local" => {
            if library {
                "variable.builtin"
            } else {
                "variable"
            }
        }
        "selfKeyword" => "variable.builtin",
        "property" | "event" | "field" => "property",
        "enumMember" | "const" | "static" => "constant",
        "function" => {
            if library {
                "function.builtin"
            } else {
                "function"
            }
        }
        "method" | "member" => "function.method",
        "macro" | "derive" | "attributeBracket" => "function.macro",
        "keyword" | "modifier" => "keyword",
        "comment" => "comment",
        "string" => "string",
        "number" => "number",
        "boolean" => "boolean",
        "regexp" => "string.special",
        "escapeSequence" => "string.escape",
        "formatSpecifier" => "string.special",
        "operator" | "arithmetic" | "bitwise" | "comparison" | "logical" => "operator",
        "decorator" | "attribute" | "builtinAttribute" | "toolModule" => "attribute",
        "label" | "lifetime" => "label",
        "character" => "character",
        _ => return None,
    })
}

/// Decodes the packed tokens (`deltaLine, deltaStart, length, type,
/// modifiers` per token) into highlight spans over `buffer`, sorted and
/// non-overlapping. Unknown types keep the tree-sitter colour.
pub fn tokens_to_spans(
    buffer: &Buffer,
    data: &[u32],
    legend: &Legend,
    encoding: PositionEncoding,
) -> Vec<HighlightSpan> {
    let mut spans: Vec<HighlightSpan> = Vec::new();
    let (mut line, mut start) = (0u32, 0u32);
    let mut cached: Option<(usize, String)> = None;
    for token in data.as_chunks::<5>().0 {
        let (delta_line, delta_start, length, kind, bits) =
            (token[0], token[1], token[2], token[3], token[4]);
        if delta_line > 0 {
            line += delta_line;
            start = delta_start;
        } else {
            start += delta_start;
        }
        let row = line as usize;
        if row >= buffer.line_count() {
            break;
        }
        let Some(type_name) = legend.types.get(kind as usize) else {
            continue;
        };
        let modifiers: Vec<&str> = legend
            .modifiers
            .iter()
            .enumerate()
            .filter(|(i, _)| *i < 32 && bits & (1 << i) != 0)
            .map(|(_, m)| m.as_str())
            .collect();
        let Some(name) = highlight_name(type_name, &modifiers) else {
            continue;
        };
        let Some(kind) = HIGHLIGHT_NAMES.iter().position(|n| *n == name) else {
            continue;
        };
        if cached.as_ref().is_none_or(|(r, _)| *r != row) {
            cached = Some((row, buffer.line(row).to_string()));
        }
        let Some((_, text)) = cached.as_ref() else {
            continue;
        };
        let line_start = buffer.line_start(row);
        let from = units_to_column(text, start, encoding);
        let to = units_to_column(text, start.saturating_add(length), encoding);
        if to <= from {
            continue;
        }
        let range = line_start + from..line_start + to;
        if spans.last().is_some_and(|s| s.range.end > range.start) {
            continue;
        }
        spans.push(HighlightSpan { range, kind });
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn legend() -> Legend {
        Legend::from_capabilities(&json!({"semanticTokensProvider": {
            "full": {"delta": true},
            "legend": {"tokenTypes": ["function", "variable", "type", "unknownThing", "parameter"],
                       "tokenModifiers": ["declaration", "readonly", "defaultLibrary", "static"]}
        }}))
        .expect("legend")
    }

    #[test]
    fn legend_and_delta_support_come_from_capabilities() {
        let caps = json!({"semanticTokensProvider": {"full": {"delta": true}, "legend": {}}});
        assert!(supports_delta(&caps));
        assert!(Legend::from_capabilities(&caps).is_some());
        let range_only = json!({"semanticTokensProvider": {"range": true, "legend": {}}});
        assert!(Legend::from_capabilities(&range_only).is_none());
        assert!(!supports_delta(
            &json!({"semanticTokensProvider": {"full": true}})
        ));
        assert_eq!(legend().types[2], "type");
    }

    #[test]
    fn types_and_modifiers_map_to_syntax_names() {
        assert_eq!(highlight_name("function", &[]), Some("function"));
        assert_eq!(
            highlight_name("function", &["defaultLibrary"]),
            Some("function.builtin")
        );
        assert_eq!(
            highlight_name("variable", &["readonly", "static"]),
            Some("constant")
        );
        assert_eq!(
            highlight_name("variable", &["declaration"]),
            Some("variable")
        );
        assert_eq!(highlight_name("struct", &[]), Some("type"));
        assert_eq!(highlight_name("method", &[]), Some("function.method"));
        assert_eq!(highlight_name("punctuation", &[]), None);
        // Every name we produce is a known highlight name.
        for t in [
            "namespace",
            "type",
            "parameter",
            "variable",
            "property",
            "enumMember",
            "function",
            "method",
            "macro",
            "keyword",
            "comment",
            "string",
            "number",
            "regexp",
            "operator",
            "decorator",
            "label",
            "boolean",
            "escapeSequence",
            "builtinType",
            "selfKeyword",
            "character",
        ] {
            let name = highlight_name(t, &[]).expect("mapped");
            assert!(HIGHLIGHT_NAMES.contains(&name), "{name}");
        }
    }

    #[test]
    fn tokens_decode_relative_positions_in_utf16() {
        let buffer = Buffer::new("fn 😀go(n: u8) {}\nlet x = n;\n");
        // line 0: `go` at char 5 (after the emoji's two units), `n` at 8,
        // `u8` at 11; line 1: `x` at 4 (readonly+static → constant), an
        // unknown type, then `n` again.
        let data = [
            0, 5, 2, 0, 1, //
            0, 3, 1, 4, 0, //
            0, 3, 2, 2, 4, //
            1, 4, 1, 1, 0b1010, //
            0, 2, 1, 3, 0, //
            0, 2, 1, 1, 0,
        ];
        let spans = tokens_to_spans(&buffer, &data, &legend(), PositionEncoding::Utf16);
        let shown: Vec<(String, &str)> = spans
            .iter()
            .map(|s| (buffer.slice(s.range.clone()), s.name()))
            .collect();
        assert_eq!(
            shown,
            vec![
                ("go".to_string(), "function"),
                ("n".to_string(), "variable.parameter"),
                ("u8".to_string(), "type.builtin"),
                ("x".to_string(), "constant"),
                ("n".to_string(), "variable"),
            ]
        );
        // Tokens past the end are ignored.
        assert!(
            tokens_to_spans(
                &buffer,
                &[9, 0, 1, 0, 0],
                &legend(),
                PositionEncoding::Utf16
            )
            .is_empty()
        );
    }

    #[test]
    fn delta_edits_apply_to_the_previous_data() {
        let previous = vec![0, 0, 1, 0, 0, 1, 0, 2, 1, 0];
        let full = tokens_from_answer(
            &json!({"resultId": "1", "data": [1, 2, 3, 4, 5]}),
            &previous,
        )
        .expect("full");
        assert_eq!(full, (Some("1".to_string()), vec![1, 2, 3, 4, 5]));
        let delta = tokens_from_answer(
            &json!({"resultId": "2", "edits": [
                {"start": 5, "deleteCount": 5, "data": [2, 0, 3, 2, 0]},
                {"start": 2, "deleteCount": 1, "data": [4]}
            ]}),
            &previous,
        )
        .expect("delta");
        assert_eq!(delta.1, vec![0, 0, 4, 0, 0, 2, 0, 3, 2, 0]);
        assert!(
            tokens_from_answer(
                &json!({"edits": [{"start": 99, "deleteCount": 0}]}),
                &previous
            )
            .is_none()
        );
        assert!(tokens_from_answer(&Value::Null, &previous).is_none());
    }
}
