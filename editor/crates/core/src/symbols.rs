//! Symbols of a file — functions, types, sections — for Go to Symbol, the
//! breadcrumbs and the outline. They come from the language server
//! (`textDocument/documentSymbol`, hierarchical or flat, see
//! [`crate::lsp::symbols`]) or, for files without one, from the tree-sitter
//! tree (see [`outline`]). Either way they end up as one list in document
//! order (parents before their children) with a nesting depth, in buffer
//! byte offsets.

use std::ops::Range;

use crate::language::Language;

/// Most symbols kept for one file (huge JSON / YAML files list every key).
pub const MAX_SYMBOLS: usize = 20_000;

/// LSP `SymbolKind` numbers used by the tree-sitter outline.
pub mod kind {
    pub const MODULE: u32 = 2;
    pub const CLASS: u32 = 5;
    pub const METHOD: u32 = 6;
    pub const PROPERTY: u32 = 7;
    pub const FIELD: u32 = 8;
    pub const ENUM: u32 = 10;
    pub const INTERFACE: u32 = 11;
    pub const FUNCTION: u32 = 12;
    pub const VARIABLE: u32 = 13;
    pub const CONSTANT: u32 = 14;
    pub const STRING: u32 = 15;
    pub const OBJECT: u32 = 19;
    pub const KEY: u32 = 20;
    pub const ENUM_MEMBER: u32 = 22;
    pub const STRUCT: u32 = 23;
    pub const TYPE_PARAMETER: u32 = 26;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    pub name: String,
    /// The server's detail (a signature, a type), if any.
    pub detail: Option<String>,
    /// LSP `SymbolKind` (1–26).
    pub kind: u32,
    /// Everything the symbol spans.
    pub range: Range<usize>,
    /// Its name: where Go to Symbol puts the caret.
    pub selection: Range<usize>,
    /// 0 for top-level symbols.
    pub depth: usize,
}

/// Short tag for a `SymbolKind`.
pub fn kind_label(kind: u32) -> &'static str {
    match kind {
        1 => "file",
        2 => "module",
        3 => "namespace",
        4 => "package",
        5 => "class",
        6 => "method",
        7 => "property",
        8 => "field",
        9 => "constructor",
        10 => "enum",
        11 => "interface",
        12 => "function",
        13 => "variable",
        14 => "constant",
        15 => "string",
        16 => "number",
        17 => "boolean",
        18 => "array",
        19 => "object",
        20 => "key",
        21 => "null",
        22 => "variant",
        23 => "struct",
        24 => "event",
        25 => "operator",
        26 => "type",
        _ => "symbol",
    }
}

/// One-letter badge and the syntax colour token it is drawn in.
pub fn kind_badge(kind: u32) -> (&'static str, &'static str) {
    match kind {
        6 | 9 | 12 => ("ƒ", "function"),
        5 | 23 => ("S", "type"),
        10 => ("E", "type"),
        11 => ("I", "type"),
        26 => ("T", "type"),
        22 => ("e", "constant"),
        14 => ("c", "constant"),
        2..=4 => ("M", "module"),
        7 | 8 | 20 => ("p", "property"),
        13 => ("v", "variable"),
        15 => ("#", "keyword"),
        _ => ("•", "comment"),
    }
}

/// Indexes of the symbols around `offset`, outermost first.
pub fn chain_at(symbols: &[Symbol], offset: usize) -> Vec<usize> {
    let mut chain: Vec<usize> = Vec::new();
    for (i, symbol) in symbols.iter().enumerate() {
        if symbol.range.start > offset {
            break;
        }
        if offset < symbol.range.end || (offset == symbol.range.end && symbol.range.is_empty()) {
            while chain
                .last()
                .is_some_and(|&last| symbols[last].depth >= symbol.depth)
            {
                chain.pop();
            }
            chain.push(i);
        }
    }
    chain
}

/// The symbol whose subtree holds `index`'s siblings: its parent.
pub fn parent_of(symbols: &[Symbol], index: usize) -> Option<usize> {
    let depth = symbols.get(index)?.depth;
    (0..index).rev().find(|&i| symbols[i].depth < depth)
}

/// `index` and its descendants.
pub fn subtree(symbols: &[Symbol], index: usize) -> Range<usize> {
    let Some(symbol) = symbols.get(index) else {
        return index..index;
    };
    let end = symbols[index + 1..]
        .iter()
        .position(|s| s.depth <= symbol.depth)
        .map_or(symbols.len(), |p| index + 1 + p);
    index..end
}

/// The symbols at `index`'s level (its siblings and their children): what
/// a breadcrumb segment lists. The whole file for a top-level symbol.
pub fn sibling_scope(symbols: &[Symbol], index: usize) -> Range<usize> {
    match parent_of(symbols, index) {
        Some(parent) => {
            let tree = subtree(symbols, parent);
            tree.start + 1..tree.end
        }
        None => 0..symbols.len(),
    }
}

/// Puts symbols with ranges in document order and sets each one's depth
/// from which earlier ones contain it (for flat lists such as
/// `SymbolInformation[]`).
pub fn nest_by_ranges(symbols: &mut [Symbol]) {
    symbols.sort_by(|a, b| {
        a.range
            .start
            .cmp(&b.range.start)
            .then(b.range.end.cmp(&a.range.end))
    });
    let mut open: Vec<usize> = Vec::new();
    for symbol in symbols.iter_mut() {
        while open.last().is_some_and(|&end| symbol.range.start >= end) {
            open.pop();
        }
        symbol.depth = open.len();
        if symbol.range.end > symbol.range.start {
            open.push(symbol.range.end);
        }
    }
}

// ----- Tree-sitter outline ---------------------------------------------------

/// Symbols of `source` from its syntax tree, for files without a language
/// server (or before it answers). Empty for plain text.
pub fn outline(language: Language, source: &str) -> Vec<Symbol> {
    crate::highlight::parse_tree(language, source)
        .map(|tree| outline_in(&tree, language, source))
        .unwrap_or_default()
}

/// [`outline`] on a tree parsed already.
pub fn outline_in(tree: &tree_sitter::Tree, language: Language, source: &str) -> Vec<Symbol> {
    let mut out = Vec::new();
    collect(tree.root_node(), language, source, 0, false, &mut out);
    out
}

fn collect(
    node: tree_sitter::Node,
    language: Language,
    source: &str,
    depth: usize,
    in_type: bool,
    out: &mut Vec<Symbol>,
) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if out.len() >= MAX_SYMBOLS {
            return;
        }
        match symbol_of(child, language, source, in_type) {
            Some(symbol) => {
                out.push(Symbol { depth, ..symbol });
                let holds_methods = is_type_container(child.kind());
                collect(child, language, source, depth + 1, holds_methods, out);
            }
            None => collect(child, language, source, depth, in_type, out),
        }
    }
}

fn is_type_container(kind: &str) -> bool {
    matches!(
        kind,
        "impl_item"
            | "trait_item"
            | "class_declaration"
            | "abstract_class_declaration"
            | "class_definition"
            | "class"
            | "interface_declaration"
    )
}

fn text<'a>(node: tree_sitter::Node, source: &'a str) -> &'a str {
    source.get(node.byte_range()).unwrap_or_default()
}

/// The first line of a node's text, trimmed.
fn first_line(node: tree_sitter::Node, source: &str) -> String {
    text(node, source)
        .lines()
        .next()
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn field<'a>(node: tree_sitter::Node<'a>, name: &str) -> Option<tree_sitter::Node<'a>> {
    node.child_by_field_name(name)
}

/// What a node is in the outline, if anything: (kind, the node naming it,
/// or a name of its own).
fn symbol_of(
    node: tree_sitter::Node,
    language: Language,
    source: &str,
    in_type: bool,
) -> Option<Symbol> {
    let method_or_fn = if in_type {
        kind::METHOD
    } else {
        kind::FUNCTION
    };
    let named = |k: u32| field(node, "name").map(|n| (k, n, None));
    let (kind, name_node, name): (u32, tree_sitter::Node, Option<String>) = match language {
        Language::Rust => match node.kind() {
            "function_item" | "function_signature_item" => named(method_or_fn)?,
            "struct_item" | "union_item" => named(kind::STRUCT)?,
            "enum_item" => named(kind::ENUM)?,
            "enum_variant" => named(kind::ENUM_MEMBER)?,
            "trait_item" => named(kind::INTERFACE)?,
            "mod_item" => named(kind::MODULE)?,
            "const_item" | "static_item" => named(kind::CONSTANT)?,
            "type_item" => named(kind::TYPE_PARAMETER)?,
            "macro_definition" => named(kind::FUNCTION)?,
            "field_declaration" => named(kind::FIELD)?,
            "impl_item" => {
                let ty = field(node, "type")?;
                let name = match field(node, "trait") {
                    Some(t) => format!("impl {} for {}", text(t, source), text(ty, source)),
                    None => format!("impl {}", text(ty, source)),
                };
                (kind::OBJECT, ty, Some(name))
            }
            _ => return None,
        },
        Language::JavaScript | Language::TypeScript | Language::Tsx => match node.kind() {
            "function_declaration" | "generator_function_declaration" | "function_signature" => {
                named(kind::FUNCTION)?
            }
            "class_declaration" | "abstract_class_declaration" | "class" => named(kind::CLASS)?,
            "method_definition" | "method_signature" | "abstract_method_signature" => {
                named(kind::METHOD)?
            }
            "public_field_definition" | "field_definition" | "property_signature" => {
                let n = field(node, "name").or_else(|| field(node, "property"))?;
                (kind::FIELD, n, None)
            }
            "interface_declaration" => named(kind::INTERFACE)?,
            "type_alias_declaration" => named(kind::TYPE_PARAMETER)?,
            "enum_declaration" => named(kind::ENUM)?,
            "internal_module" | "module" => named(kind::MODULE)?,
            "variable_declarator" => {
                let declaration = node.parent()?;
                let top = declaration
                    .parent()
                    .is_some_and(|p| matches!(p.kind(), "program" | "export_statement"));
                let value = field(node, "value").map(|v| v.kind());
                let function = matches!(value, Some("arrow_function" | "function_expression"));
                if !top && !function {
                    return None;
                }
                let k = if function {
                    kind::FUNCTION
                } else if text(declaration, source).starts_with("const") {
                    kind::CONSTANT
                } else {
                    kind::VARIABLE
                };
                named(k)?
            }
            _ => return None,
        },
        Language::Python => match node.kind() {
            "function_definition" => named(method_or_fn)?,
            "class_definition" => named(kind::CLASS)?,
            _ => return None,
        },
        Language::Go => match node.kind() {
            "function_declaration" => named(kind::FUNCTION)?,
            "method_declaration" => named(kind::METHOD)?,
            "type_spec" => {
                let k = match field(node, "type").map(|t| t.kind()) {
                    Some("struct_type") => kind::STRUCT,
                    Some("interface_type") => kind::INTERFACE,
                    _ => kind::TYPE_PARAMETER,
                };
                named(k)?
            }
            "field_declaration" => named(kind::FIELD)?,
            _ => return None,
        },
        Language::Bash => match node.kind() {
            "function_definition" => named(kind::FUNCTION)?,
            _ => return None,
        },
        Language::Css => match node.kind() {
            "rule_set" => {
                let selectors = node.child(0)?;
                (
                    kind::CLASS,
                    selectors,
                    Some(text(selectors, source).trim().to_string()),
                )
            }
            "media_statement" | "keyframes_statement" | "supports_statement" => (
                kind::MODULE,
                node,
                Some(first_line_before_brace(node, source)),
            ),
            _ => return None,
        },
        Language::Markdown => match node.kind() {
            "section" => {
                let heading = node.child(0).filter(|h| h.kind().ends_with("heading"))?;
                let title = first_line(heading, source)
                    .trim_start_matches('#')
                    .trim()
                    .to_string();
                (kind::STRING, heading, Some(title))
            }
            _ => return None,
        },
        Language::Json => match node.kind() {
            "pair" => {
                let key = field(node, "key")?;
                let name = text(key, source).trim_matches('"').to_string();
                let k = match field(node, "value").map(|v| v.kind()) {
                    Some("object") => kind::MODULE,
                    Some("array") => kind::OBJECT,
                    _ => kind::KEY,
                };
                (k, key, Some(name))
            }
            _ => return None,
        },
        Language::Yaml => match node.kind() {
            "block_mapping_pair" | "flow_pair" => {
                let key = field(node, "key")?;
                (kind::KEY, key, Some(text(key, source).trim().to_string()))
            }
            _ => return None,
        },
        Language::Toml => match node.kind() {
            "table" | "table_array_element" => {
                let header = first_line(node, source);
                let name = header
                    .trim_start_matches('[')
                    .split(']')
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                (kind::MODULE, node, Some(name))
            }
            "pair" => {
                let key = node.child(0)?;
                (kind::KEY, key, Some(text(key, source).trim().to_string()))
            }
            _ => return None,
        },
        Language::Html => match node.kind() {
            "element" | "script_element" | "style_element" => {
                let start = node.child(0)?;
                let tag = (0..start.child_count())
                    .filter_map(|i| start.child(i))
                    .find(|c| c.kind() == "tag_name")?;
                (kind::FIELD, tag, Some(text(tag, source).to_string()))
            }
            _ => return None,
        },
        Language::PlainText | Language::Ext(_) => return None,
    };
    let name = name.unwrap_or_else(|| text(name_node, source).to_string());
    if name.is_empty() {
        return None;
    }
    Some(Symbol {
        name,
        detail: None,
        kind,
        range: node.byte_range(),
        selection: name_node.byte_range(),
        depth: 0,
    })
}

/// `@media screen {` → `@media screen`.
fn first_line_before_brace(node: tree_sitter::Node, source: &str) -> String {
    first_line(node, source)
        .split('{')
        .next()
        .unwrap_or_default()
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(symbols: &[Symbol]) -> Vec<String> {
        symbols
            .iter()
            .map(|s| format!("{}{}:{}", "  ".repeat(s.depth), s.name, kind_label(s.kind)))
            .collect()
    }

    #[test]
    fn rust_outline_nests_items_in_impls_and_modules() {
        let source = "struct Point {\n    x: i32,\n}\n\nimpl Point {\n    fn new() -> Self { todo!() }\n}\n\nmod inner {\n    pub fn helper() {}\n}\n\ntrait Shape: Sized {}\nimpl Shape for Point {}\nconst MAX: u32 = 1;\nenum E { A, B }\n";
        let symbols = outline(Language::Rust, source);
        assert_eq!(
            names(&symbols),
            [
                "Point:struct",
                "  x:field",
                "impl Point:object",
                "  new:method",
                "inner:module",
                "  helper:function",
                "Shape:interface",
                "impl Shape for Point:object",
                "MAX:constant",
                "E:enum",
                "  A:variant",
                "  B:variant",
            ]
        );
        let new = &symbols[3];
        assert_eq!(&source[new.selection.clone()], "new");
        assert!(source[new.range.clone()].starts_with("fn new()"));
    }

    #[test]
    fn outlines_for_other_languages() {
        let ts = "export function a() {}\nclass B {\n  run() {}\n}\nconst c = () => 1;\ninterface I { x: number }\n";
        assert_eq!(
            names(&outline(Language::TypeScript, ts)),
            [
                "a:function",
                "B:class",
                "  run:method",
                "c:function",
                "I:interface",
                "  x:field"
            ]
        );
        let py = "class A:\n    def m(self):\n        pass\n\ndef f():\n    pass\n";
        assert_eq!(
            names(&outline(Language::Python, py)),
            ["A:class", "  m:method", "f:function"]
        );
        let go = "package p\n\ntype T struct {\n\tA int\n}\n\nfunc (t T) M() {}\n\nfunc F() {}\n";
        assert_eq!(
            names(&outline(Language::Go, go)),
            ["T:struct", "  A:field", "M:method", "F:function"]
        );
        let md = "# Title\n\ntext\n\n## Part\n\nmore\n";
        assert_eq!(
            names(&outline(Language::Markdown, md)),
            ["Title:string", "  Part:string"]
        );
        let json = "{\"a\": {\"b\": 1}, \"c\": [1]}";
        assert_eq!(
            names(&outline(Language::Json, json)),
            ["a:module", "  b:key", "c:object"]
        );
        let toml = "[package]\nname = \"x\"\n";
        assert_eq!(
            names(&outline(Language::Toml, toml)),
            ["package:module", "  name:key"]
        );
        assert!(outline(Language::PlainText, "fn main() {}").is_empty());
    }

    fn sym(name: &str, range: Range<usize>, depth: usize) -> Symbol {
        Symbol {
            name: name.into(),
            detail: None,
            kind: kind::FUNCTION,
            selection: range.start..range.start,
            range,
            depth,
        }
    }

    #[test]
    fn chains_parents_and_scopes() {
        // a { b { c } d } e
        let symbols = vec![
            sym("a", 0..50, 0),
            sym("b", 5..20, 1),
            sym("c", 10..15, 2),
            sym("d", 25..40, 1),
            sym("e", 60..70, 0),
        ];
        assert_eq!(chain_at(&symbols, 12), [0, 1, 2]);
        assert_eq!(chain_at(&symbols, 22), [0]);
        assert_eq!(chain_at(&symbols, 30), [0, 3]);
        assert_eq!(chain_at(&symbols, 55), Vec::<usize>::new());
        assert_eq!(parent_of(&symbols, 2), Some(1));
        assert_eq!(parent_of(&symbols, 3), Some(0));
        assert_eq!(parent_of(&symbols, 4), None);
        assert_eq!(subtree(&symbols, 0), 0..4);
        assert_eq!(subtree(&symbols, 1), 1..3);
        assert_eq!(sibling_scope(&symbols, 3), 1..4);
        assert_eq!(sibling_scope(&symbols, 4), 0..5);
    }

    #[test]
    fn flat_lists_nest_by_containment() {
        let mut symbols = vec![
            sym("method", 10..20, 0),
            sym("Class", 0..30, 0),
            sym("free", 40..50, 0),
            sym("field", 22..25, 0),
        ];
        nest_by_ranges(&mut symbols);
        let order: Vec<(&str, usize)> =
            symbols.iter().map(|s| (s.name.as_str(), s.depth)).collect();
        assert_eq!(
            order,
            [("Class", 0), ("method", 1), ("field", 1), ("free", 0)]
        );
    }
}
