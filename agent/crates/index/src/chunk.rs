//! Splitting a file into chunks: with a tree-sitter grammar (Rust,
//! JavaScript, TypeScript/TSX, Python, Go) one chunk per function, method,
//! class, struct… (large containers split into their members); the lines
//! between definitions, and files without a grammar, as line windows.

use std::path::Path;

use tree_sitter::{Node, Parser};

/// Definitions longer than this are split (into members, else windows).
const MAX_DEF_LINES: usize = 120;
/// Lines per window outside definitions.
const WINDOW: usize = 40;
/// Window step for files without a grammar (so windows overlap a little).
const STEP: usize = 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    /// 0-based first line.
    pub start: usize,
    /// 0-based line after the last.
    pub end: usize,
    /// `parse_args`, `impl Debugger`; `None` for line windows.
    pub symbol: Option<String>,
    /// `function`, `class`, `struct`… or `lines`.
    pub kind: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Grammar {
    Rust,
    JavaScript,
    TypeScript,
    Tsx,
    Python,
    Go,
}

fn grammar_for(path: &Path) -> Option<Grammar> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "rs" => Grammar::Rust,
        "js" | "jsx" | "mjs" | "cjs" => Grammar::JavaScript,
        "ts" | "mts" | "cts" => Grammar::TypeScript,
        "tsx" => Grammar::Tsx,
        "py" | "pyi" => Grammar::Python,
        "go" => Grammar::Go,
        _ => return None,
    })
}

fn language(grammar: Grammar) -> tree_sitter::Language {
    match grammar {
        Grammar::Rust => tree_sitter_rust::LANGUAGE.into(),
        Grammar::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
        Grammar::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        Grammar::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
        Grammar::Python => tree_sitter_python::LANGUAGE.into(),
        Grammar::Go => tree_sitter_go::LANGUAGE.into(),
    }
}

/// The kind shown for a definition node, `None` for other nodes.
fn definition_kind(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "function_item"
        | "function_declaration"
        | "generator_function_declaration"
        | "function_definition"
        | "function_signature_item" => "function",
        "method_definition" | "method_declaration" => "method",
        "impl_item" => "impl",
        "struct_item" => "struct",
        "enum_item" | "enum_declaration" => "enum",
        "union_item" => "union",
        "trait_item" => "trait",
        "mod_item" => "module",
        "macro_definition" => "macro",
        "const_item" | "static_item" => "const",
        "type_item" | "type_alias_declaration" | "type_declaration" => "type",
        "class_declaration" | "abstract_class_declaration" | "class_definition" => "class",
        "interface_declaration" => "interface",
        "decorated_definition" => "definition",
        _ => return None,
    })
}

/// Nodes looked through for definitions (export wrappers, bodies).
fn is_wrapper(kind: &str) -> bool {
    matches!(
        kind,
        "export_statement"
            | "declaration_list"
            | "class_body"
            | "block"
            | "interface_body"
            | "statement_block"
            | "internal_module"
            | "module"
    )
}

fn is_comment(kind: &str) -> bool {
    matches!(kind, "line_comment" | "block_comment" | "comment")
}

/// The chunks of `text` (a file at `path`), sorted by line.
pub fn chunk_file(path: &Path, text: &str) -> Vec<Chunk> {
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return Vec::new();
    }
    let defs = grammar_for(path)
        .and_then(|g| definitions(g, text, &lines))
        .unwrap_or_default();
    if defs.is_empty() {
        return windows(&lines, 0, lines.len(), STEP, None);
    }
    let mut covered = vec![false; lines.len()];
    for def in &defs {
        for flag in &mut covered[def.start..def.end.min(lines.len())] {
            *flag = true;
        }
    }
    let mut out = defs;
    let mut run_start = None;
    for (i, &is_covered) in covered.iter().chain(std::iter::once(&true)).enumerate() {
        match (is_covered, run_start) {
            (false, None) => run_start = Some(i),
            (true, Some(start)) => {
                out.extend(windows(&lines, start, i, WINDOW, None));
                run_start = None;
            }
            _ => {}
        }
    }
    out.sort_by_key(|c| (c.start, c.end));
    out
}

/// Windows of `WINDOW` lines over `start..end`, skipping blank ones.
fn windows(
    lines: &[&str],
    start: usize,
    end: usize,
    step: usize,
    symbol: Option<&str>,
) -> Vec<Chunk> {
    let mut out = Vec::new();
    let mut at = start;
    while at < end {
        let stop = (at + WINDOW).min(end);
        if lines[at..stop].iter().any(|l| !l.trim().is_empty()) {
            out.push(Chunk {
                start: at,
                end: stop,
                symbol: symbol.map(str::to_string),
                kind: "lines".into(),
            });
        }
        if stop == end {
            break;
        }
        at += step;
    }
    out
}

fn definitions(grammar: Grammar, text: &str, lines: &[&str]) -> Option<Vec<Chunk>> {
    let mut parser = Parser::new();
    parser.set_language(&language(grammar)).ok()?;
    let tree = parser.parse(text, None)?;
    let mut out = Vec::new();
    collect(tree.root_node(), text, lines, &mut out, 0);
    Some(out)
}

fn collect(node: Node, text: &str, lines: &[&str], out: &mut Vec<Chunk>, depth: usize) {
    if depth > 6 {
        return;
    }
    let mut cursor = node.walk();
    let children: Vec<Node> = node.named_children(&mut cursor).collect();
    for (i, child) in children.iter().enumerate() {
        let Some(kind) = definition_kind(child.kind()) else {
            if is_wrapper(child.kind()) || (child.kind() == "lexical_declaration" && depth <= 1) {
                let before = out.len();
                collect(*child, text, lines, out, depth + 1);
                // `const f = () => {…}` at the top: the declaration itself.
                if out.len() == before && child.kind() == "lexical_declaration" {
                    let (start, end) = rows(child);
                    if end - start >= 3 {
                        out.push(Chunk {
                            start,
                            end,
                            symbol: name_of(*child, text),
                            kind: "declaration".into(),
                        });
                    }
                }
            }
            continue;
        };
        let (mut start, end) = rows(child);
        // Doc comments right above belong to the definition.
        let mut j = i;
        while j > 0 && is_comment(children[j - 1].kind()) {
            let (cs, ce) = rows(&children[j - 1]);
            if ce < start {
                break;
            }
            start = cs;
            j -= 1;
        }
        let symbol = name_of(*child, text);
        if end - start <= MAX_DEF_LINES {
            out.push(Chunk {
                start,
                end,
                symbol,
                kind: kind.into(),
            });
            continue;
        }
        let before = out.len();
        collect(*child, text, lines, out, depth + 1);
        let first_member = out[before..].iter().map(|c| c.start).min();
        match first_member {
            // The header (signature, fields) up to the first member.
            Some(first) => {
                let header_end = first.min(start + WINDOW).max(start + 1);
                out.push(Chunk {
                    start,
                    end: header_end,
                    symbol,
                    kind: kind.into(),
                });
            }
            None => out.extend(windows(lines, start, end, WINDOW, symbol.as_deref())),
        }
    }
}

/// 0-based first line and the line after the last of `node`.
fn rows(node: &Node) -> (usize, usize) {
    let start = node.start_position().row;
    let end_pos = node.end_position();
    let end = if end_pos.column == 0 && end_pos.row > start {
        end_pos.row
    } else {
        end_pos.row + 1
    };
    (start, end)
}

/// The definition's name, or for `impl`s the first line of its header.
fn name_of(node: Node, text: &str) -> Option<String> {
    let named = node
        .child_by_field_name("name")
        .or_else(|| node.child_by_field_name("definition"))
        .or_else(|| {
            let mut cursor = node.walk();
            node.named_children(&mut cursor)
                .find(|c| matches!(c.kind(), "variable_declarator" | "type_spec"))
        });
    if let Some(named) = named {
        if matches!(
            named.kind(),
            "variable_declarator" | "type_spec" | "function_definition" | "class_definition"
        ) {
            return name_of(named, text);
        }
        return text
            .get(named.byte_range())
            .map(|s| s.trim().chars().take(80).collect());
    }
    let header = text.get(node.byte_range())?.lines().next()?;
    let header = header.split('{').next().unwrap_or(header).trim();
    (!header.is_empty()).then(|| header.chars().take(80).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(path: &str, text: &str) -> Vec<(usize, usize, String, String)> {
        chunk_file(Path::new(path), text)
            .into_iter()
            .map(|c| (c.start, c.end, c.kind, c.symbol.unwrap_or_default()))
            .collect()
    }

    #[test]
    fn rust_functions_and_impls() {
        let src = "use std::io;\n\n/// Adds.\nfn add(a: i32) -> i32 {\n    a + 1\n}\n\nstruct Point { x: i32 }\n\nimpl Point {\n    fn len(&self) -> i32 { self.x }\n}\n";
        let chunks = summary("a.rs", src);
        assert_eq!(chunks[0], (0, 2, "lines".into(), String::new()));
        assert_eq!(chunks[1], (2, 6, "function".into(), "add".into()));
        assert_eq!(chunks[2], (7, 8, "struct".into(), "Point".into()));
        assert_eq!(chunks[3], (9, 12, "impl".into(), "impl Point".into()));
    }

    #[test]
    fn large_impls_split_into_methods() {
        let mut src = String::from("impl Big {\n");
        for i in 0..40 {
            src.push_str(&format!(
                "    fn m{i}(&self) {{\n        let a = {i};\n        a;\n    }}\n"
            ));
        }
        src.push_str("}\n");
        let chunks = summary("big.rs", &src);
        assert_eq!(chunks[0], (0, 1, "impl".into(), "impl Big".into()));
        assert_eq!(chunks[1], (1, 5, "function".into(), "m0".into()));
        assert_eq!(chunks.len(), 42, "the closing brace is a window");
    }

    #[test]
    fn python_typescript_and_go() {
        let py = "import os\n\nclass Store:\n    def get(self, key):\n        return key\n";
        assert_eq!(
            summary("s.py", py)[1],
            (2, 5, "class".into(), "Store".into())
        );
        let ts = "export function greet(name: string) {\n  return name;\n}\nexport const add = (a: number) => {\n  return a;\n};\n";
        let chunks = summary("g.ts", ts);
        assert_eq!(chunks[0], (0, 3, "function".into(), "greet".into()));
        assert_eq!(chunks[1], (3, 6, "declaration".into(), "add".into()));
        let go = "package main\n\nfunc main() {\n}\n";
        assert_eq!(
            summary("m.go", go)[1],
            (2, 4, "function".into(), "main".into())
        );
    }

    #[test]
    fn plain_files_are_windows() {
        let text: String = (0..100).map(|i| format!("line {i}\n")).collect();
        let chunks = summary("notes.txt", &text);
        assert_eq!(
            chunks.iter().map(|c| (c.0, c.1)).collect::<Vec<_>>(),
            [(0, 40), (30, 70), (60, 100)]
        );
        assert!(chunk_file(Path::new("e.md"), "").is_empty());
    }
}
