//! Small helpers while editing: the other occurrences of the symbol at
//! the caret (`textDocument/documentHighlight`), the characters that ask
//! for on-type formatting, and the formatting options sent with format
//! requests.

use serde_json::{Value, json};

use super::position::LspRange;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HighlightKind {
    Text,
    Read,
    Write,
}

/// A `DocumentHighlight[]` answer, sorted by position.
pub fn parse_document_highlights(value: &Value) -> Vec<(LspRange, HighlightKind)> {
    let mut list: Vec<(LspRange, HighlightKind)> = value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let range: LspRange = serde_json::from_value(item["range"].clone()).ok()?;
                    let kind = match item["kind"].as_u64() {
                        Some(2) => HighlightKind::Read,
                        Some(3) => HighlightKind::Write,
                        _ => HighlightKind::Text,
                    };
                    Some((range, kind))
                })
                .collect()
        })
        .unwrap_or_default();
    list.sort_by_key(|(range, _)| range.start);
    list
}

/// Characters after which the server formats as you type
/// (`documentOnTypeFormattingProvider`), empty when it can't.
pub fn on_type_triggers(capabilities: &Value) -> Vec<String> {
    let provider = &capabilities["documentOnTypeFormattingProvider"];
    let mut triggers: Vec<String> = provider["firstTriggerCharacter"]
        .as_str()
        .map(|c| vec![c.to_string()])
        .unwrap_or_default();
    triggers.extend(
        provider["moreTriggerCharacter"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| c.as_str().map(str::to_string)),
    );
    triggers.retain(|t| !t.is_empty());
    triggers
}

/// `FormattingOptions` for format requests.
pub fn formatting_options(tab_size: usize, soft_tabs: bool) -> Value {
    json!({ "tabSize": tab_size, "insertSpaces": soft_tabs })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lsp::position::Position;

    #[test]
    fn document_highlights_parse_and_sort() {
        let list = parse_document_highlights(&json!([
            {"range": {"start": {"line": 2, "character": 4}, "end": {"line": 2, "character": 7}}, "kind": 2},
            {"range": {"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 6}}, "kind": 3},
            {"range": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 3}}},
            {"kind": 1}
        ]));
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].0.start, Position::new(0, 3));
        assert_eq!(list[0].1, HighlightKind::Write);
        assert_eq!(list[1].1, HighlightKind::Text);
        assert_eq!(list[2].1, HighlightKind::Read);
        assert!(parse_document_highlights(&Value::Null).is_empty());
    }

    #[test]
    fn on_type_triggers_from_capabilities() {
        let caps = json!({"documentOnTypeFormattingProvider":
            {"firstTriggerCharacter": "}", "moreTriggerCharacter": [";", "\n"]}});
        assert_eq!(on_type_triggers(&caps), vec!["}", ";", "\n"]);
        assert!(on_type_triggers(&json!({})).is_empty());
        assert_eq!(
            formatting_options(2, false),
            json!({"tabSize": 2, "insertSpaces": false})
        );
    }
}
