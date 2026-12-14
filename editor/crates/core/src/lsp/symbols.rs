//! `textDocument/documentSymbol` (hierarchical `DocumentSymbol[]` or flat
//! `SymbolInformation[]`) and `workspace/symbol` answers.

use serde_json::Value;

use super::position::{LspRange, PositionEncoding, range_to_offsets};
use crate::buffer::Buffer;
use crate::symbols::{MAX_SYMBOLS, Symbol, nest_by_ranges};

fn lsp_range(value: &Value) -> Option<LspRange> {
    serde_json::from_value(value.clone()).ok()
}

/// A document symbol answer as one list in document order with depths, in
/// `buffer` offsets. `None` when the server sent `null` (nothing to say).
pub fn parse_document_symbols(
    value: &Value,
    buffer: &Buffer,
    encoding: PositionEncoding,
) -> Option<Vec<Symbol>> {
    let items = value.as_array()?;
    let mut out = Vec::new();
    if items.iter().any(|item| item.get("location").is_some()) {
        out.extend(items.iter().filter_map(|item| {
            let range = range_to_offsets(buffer, lsp_range(&item["location"]["range"])?, encoding);
            let name = item["name"].as_str()?.to_string();
            // Point the caret at the name inside the range when it is there.
            let selection = buffer
                .slice(range.clone())
                .find(name.as_str())
                .map_or(range.start..range.start, |at| {
                    range.start + at..range.start + at + name.len()
                });
            Some(Symbol {
                detail: item["containerName"]
                    .as_str()
                    .filter(|c| !c.is_empty())
                    .map(str::to_string),
                kind: item["kind"].as_u64().unwrap_or(0) as u32,
                name,
                range,
                selection,
                depth: 0,
            })
        }));
        out.truncate(MAX_SYMBOLS);
        nest_by_ranges(&mut out);
    } else {
        push_tree(items, 0, buffer, encoding, &mut out);
    }
    Some(out)
}

fn push_tree(
    items: &[Value],
    depth: usize,
    buffer: &Buffer,
    encoding: PositionEncoding,
    out: &mut Vec<Symbol>,
) {
    let mut parsed: Vec<(Symbol, Option<&Vec<Value>>)> = items
        .iter()
        .filter_map(|item| {
            let range = range_to_offsets(buffer, lsp_range(&item["range"])?, encoding);
            let selection = item
                .get("selectionRange")
                .and_then(lsp_range)
                .map_or(range.start..range.start, |r| {
                    range_to_offsets(buffer, r, encoding)
                });
            let symbol = Symbol {
                name: item["name"].as_str()?.to_string(),
                detail: item["detail"]
                    .as_str()
                    .filter(|d| !d.is_empty())
                    .map(str::to_string),
                kind: item["kind"].as_u64().unwrap_or(0) as u32,
                range,
                selection,
                depth,
            };
            Some((symbol, item["children"].as_array()))
        })
        .collect();
    parsed.sort_by_key(|(s, _)| s.range.start);
    for (symbol, children) in parsed {
        if out.len() >= MAX_SYMBOLS {
            return;
        }
        out.push(symbol);
        if let Some(children) = children {
            push_tree(children, depth + 1, buffer, encoding, out);
        }
    }
}

/// One `workspace/symbol` result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceSymbol {
    pub name: String,
    pub kind: u32,
    pub container: Option<String>,
    pub uri: String,
    /// `None` when the server only named the file (`WorkspaceSymbol` with
    /// a `location` of just a `uri`).
    pub range: Option<LspRange>,
}

/// A `workspace/symbol` answer: `SymbolInformation[]` or
/// `WorkspaceSymbol[]`.
pub fn parse_workspace_symbols(value: &Value) -> Vec<WorkspaceSymbol> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let location = item.get("location")?;
                    Some(WorkspaceSymbol {
                        name: item["name"].as_str()?.to_string(),
                        kind: item["kind"].as_u64().unwrap_or(0) as u32,
                        container: item["containerName"]
                            .as_str()
                            .filter(|c| !c.is_empty())
                            .map(str::to_string),
                        uri: location["uri"].as_str()?.to_string(),
                        range: location.get("range").and_then(lsp_range),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn range(l0: u32, c0: u32, l1: u32, c1: u32) -> Value {
        json!({"start": {"line": l0, "character": c0}, "end": {"line": l1, "character": c1}})
    }

    const SOURCE: &str = "struct A {\n    x: i32,\n}\nimpl A {\n    fn new() {}\n}\nfn main() {}\n";

    #[test]
    fn hierarchical_symbols_flatten_in_order() {
        let buffer = Buffer::new(SOURCE);
        let value = json!([
            {"name": "main", "kind": 12, "range": range(6, 0, 6, 12), "selectionRange": range(6, 3, 6, 7)},
            {"name": "A", "kind": 23, "detail": "", "range": range(0, 0, 2, 1), "selectionRange": range(0, 7, 0, 8),
             "children": [{"name": "x", "kind": 8, "detail": "i32", "range": range(1, 4, 1, 10), "selectionRange": range(1, 4, 1, 5)}]},
            {"name": "impl A", "kind": 19, "range": range(3, 0, 5, 1), "selectionRange": range(3, 5, 3, 6),
             "children": [{"name": "new", "kind": 6, "range": range(4, 4, 4, 15), "selectionRange": range(4, 7, 4, 10)}]}
        ]);
        let symbols =
            parse_document_symbols(&value, &buffer, PositionEncoding::Utf16).expect("symbols");
        let order: Vec<(&str, usize)> =
            symbols.iter().map(|s| (s.name.as_str(), s.depth)).collect();
        assert_eq!(
            order,
            [("A", 0), ("x", 1), ("impl A", 0), ("new", 1), ("main", 0)]
        );
        assert_eq!(buffer.slice(symbols[3].selection.clone()), "new");
        assert_eq!(symbols[1].detail.as_deref(), Some("i32"));
        assert_eq!(symbols[0].detail, None);
        assert!(parse_document_symbols(&Value::Null, &buffer, PositionEncoding::Utf16).is_none());
    }

    #[test]
    fn flat_symbols_nest_by_their_ranges() {
        let buffer = Buffer::new(SOURCE);
        let loc = |r: Value| json!({"uri": "file:///a.rs", "range": r});
        let value = json!([
            {"name": "new", "kind": 6, "location": loc(range(4, 4, 4, 15)), "containerName": "A"},
            {"name": "A", "kind": 23, "location": loc(range(0, 0, 2, 1))},
            {"name": "A", "kind": 19, "location": loc(range(3, 0, 5, 1))},
            {"name": "main", "kind": 12, "location": loc(range(6, 0, 6, 12))}
        ]);
        let symbols =
            parse_document_symbols(&value, &buffer, PositionEncoding::Utf16).expect("symbols");
        let order: Vec<(&str, usize)> =
            symbols.iter().map(|s| (s.name.as_str(), s.depth)).collect();
        assert_eq!(order, [("A", 0), ("A", 0), ("new", 1), ("main", 0)]);
        // The caret goes to the name, found inside the range.
        assert_eq!(buffer.slice(symbols[2].selection.clone()), "new");
        assert_eq!(symbols[2].detail.as_deref(), Some("A"));
    }

    #[test]
    fn workspace_symbols_with_and_without_ranges() {
        let symbols = parse_workspace_symbols(&json!([
            {"name": "Point", "kind": 23, "containerName": "geo",
             "location": {"uri": "file:///p/geo.rs", "range": range(3, 4, 3, 9)}},
            {"name": "lazy", "kind": 12, "location": {"uri": "file:///p/l.rs"}},
            {"bogus": true}
        ]));
        assert_eq!(symbols.len(), 2);
        assert_eq!(symbols[0].container.as_deref(), Some("geo"));
        assert_eq!(symbols[0].range.map(|r| r.start.line), Some(3));
        assert_eq!(symbols[1].range, None);
        assert!(parse_workspace_symbols(&Value::Null).is_empty());
    }
}
