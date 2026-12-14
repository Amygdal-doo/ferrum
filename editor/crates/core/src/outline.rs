//! The outline of a file from its tree-sitter syntax tree: functions,
//! types, classes, methods… with their lines. The Agent pane's `@#name`
//! falls back to it when no language server answers `workspace/symbol`
//! ([`ProjectOutline`] caches the project's files by modification time),
//! and it widens a server's one-line symbol range to the whole definition
//! ([`definition_lines`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use ferrumagent_core::context::{SymbolHit, rank_symbols};

use crate::highlight;
use crate::language::Language;

/// Files the project search parses at most, and their largest size.
const MAX_FILES: usize = 5_000;
const MAX_FILE_BYTES: u64 = 512 * 1024;

/// A definition in a file; lines are 1-based and inclusive (doc comments
/// and attributes right above it included).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineSymbol {
    pub name: String,
    pub kind: &'static str,
    pub start_line: usize,
    pub end_line: usize,
}

/// The kind shown for a definition node, `None` for other nodes.
fn kind_of(node: tree_sitter::Node) -> Option<&'static str> {
    Some(match node.kind() {
        "function_item"
        | "function_signature_item"
        | "function_declaration"
        | "generator_function_declaration"
        | "function_definition" => "function",
        "method_definition" | "method_declaration" => "method",
        "struct_item" => "struct",
        "enum_item" | "enum_declaration" => "enum",
        "union_item" => "union",
        "trait_item" => "trait",
        "impl_item" => "impl",
        "mod_item" => "module",
        "type_item" | "type_alias_declaration" | "type_spec" => "type",
        "const_item" => "const",
        "static_item" => "static",
        "macro_definition" => "macro",
        "class_declaration" | "abstract_class_declaration" | "class_definition" => "class",
        "interface_declaration" => "interface",
        // `const parse = () => …`
        "variable_declarator"
            if node.child_by_field_name("value").is_some_and(|v| {
                matches!(
                    v.kind(),
                    "arrow_function" | "function_expression" | "function"
                )
            }) =>
        {
            "function"
        }
        _ => return None,
    })
}

/// Nodes above a definition that belong to it.
fn is_preamble(node: tree_sitter::Node) -> bool {
    matches!(
        node.kind(),
        "line_comment" | "block_comment" | "comment" | "attribute_item" | "decorator"
    )
}

fn name_of<'a>(node: tree_sitter::Node, source: &'a str) -> Option<&'a str> {
    let field = if node.kind() == "impl_item" {
        "type"
    } else {
        "name"
    };
    let name = node.child_by_field_name(field)?;
    source.get(name.byte_range()).filter(|n| !n.is_empty())
}

/// The definitions in `source`, in file order. Empty for languages
/// without a grammar or when parsing fails.
pub fn outline(language: Language, source: &str) -> Vec<OutlineSymbol> {
    let Some(grammar) = highlight::grammar(language) else {
        return Vec::new();
    };
    let mut parser = tree_sitter::Parser::new();
    if parser.set_language(&grammar).is_err() {
        return Vec::new();
    }
    let Some(tree) = parser.parse(source, None) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut cursor = tree.walk();
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        if let (Some(kind), Some(name)) = (kind_of(node), name_of(node, source)) {
            let mut start = node.start_position().row;
            let mut prev = node.prev_sibling();
            while let Some(p) =
                prev.filter(|p| is_preamble(*p) && p.end_position().row + 1 >= start)
            {
                start = p.start_position().row;
                prev = p.prev_sibling();
            }
            out.push(OutlineSymbol {
                name: name.to_string(),
                kind,
                start_line: start + 1,
                end_line: node.end_position().row + 1,
            });
        }
        let children: Vec<_> = node.children(&mut cursor).collect();
        stack.extend(children.into_iter().rev());
    }
    out
}

/// The lines of the definition at 1-based `line` (preferring one named
/// `name`): the innermost definition containing the line.
pub fn definition_lines(
    language: Language,
    source: &str,
    line: usize,
    name: &str,
) -> Option<(usize, usize)> {
    let symbols = outline(language, source);
    let containing = |s: &&OutlineSymbol| s.start_line <= line && line <= s.end_line;
    let span = |s: &&OutlineSymbol| s.end_line - s.start_line;
    symbols
        .iter()
        .filter(containing)
        .filter(|s| s.name == name)
        .min_by_key(span)
        .or_else(|| symbols.iter().filter(containing).min_by_key(span))
        .map(|s| (s.start_line, s.end_line))
}

/// Languages worth an outline (code, not data or prose).
fn is_code(language: Language) -> bool {
    !matches!(
        language,
        Language::PlainText
            | Language::Json
            | Language::Toml
            | Language::Yaml
            | Language::Markdown
            | Language::Html
            | Language::Css
    )
}

type Entry = (SystemTime, u64, Arc<Vec<OutlineSymbol>>);

/// The project's definitions for `@#name`, each file parsed again only
/// when it changed.
pub struct ProjectOutline {
    root: PathBuf,
    cache: Mutex<HashMap<PathBuf, Entry>>,
}

impl ProjectOutline {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            cache: Mutex::new(HashMap::new()),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn symbols(&self, path: &Path, language: Language) -> Option<Arc<Vec<OutlineSymbol>>> {
        let meta = std::fs::metadata(path).ok()?;
        if meta.len() > MAX_FILE_BYTES {
            return None;
        }
        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((time, len, symbols)) = cache.get(path)
            && *time == modified
            && *len == meta.len()
        {
            return Some(symbols.clone());
        }
        drop(cache);
        let text = std::fs::read_to_string(path).ok()?;
        let symbols = Arc::new(outline(language, &text));
        self.cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(path.to_path_buf(), (modified, meta.len(), symbols.clone()));
        Some(symbols)
    }

    /// The best `limit` definitions for `query` in the project's code
    /// files (gitignored ones left out). Blocking: call off the UI thread.
    pub fn search(&self, query: &str, limit: usize) -> Vec<SymbolHit> {
        let mut hits = Vec::new();
        let files = ignore::WalkBuilder::new(&self.root)
            .hidden(true)
            .require_git(false)
            .build()
            .flatten()
            .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
            .take(MAX_FILES);
        for entry in files {
            let path = entry.path();
            let Some(language) = Language::from_path(path).filter(|l| is_code(*l)) else {
                continue;
            };
            let Some(symbols) = self.symbols(path, language) else {
                continue;
            };
            let rel = path
                .strip_prefix(&self.root)
                .unwrap_or(path)
                .to_string_lossy()
                .replace('\\', "/");
            hits.extend(symbols.iter().map(|s| SymbolHit {
                name: s.name.clone(),
                kind: s.kind.to_string(),
                path: rel.clone(),
                start_line: s.start_line,
                end_line: s.end_line,
            }));
        }
        rank_symbols(hits, query, limit)
    }
}

/// LSP `SymbolKind` → the outline's words.
fn lsp_kind(kind: u64) -> &'static str {
    match kind {
        2 => "module",
        3 => "namespace",
        5 => "class",
        6 => "method",
        8 => "field",
        9 => "constructor",
        10 => "enum",
        11 => "interface",
        12 => "function",
        13 => "variable",
        14 => "const",
        22 => "enum member",
        23 => "struct",
        26 => "type parameter",
        _ => "symbol",
    }
}

/// A `workspace/symbol` answer (`SymbolInformation[]` or
/// `WorkspaceSymbol[]`) as hits in `root` (others left out), lines
/// 1-based.
pub fn parse_workspace_symbols(value: &serde_json::Value, root: &Path) -> Vec<SymbolHit> {
    let Some(list) = value.as_array() else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|item| {
            let name = item["name"].as_str()?.to_string();
            let location = &item["location"];
            let path = crate::lsp::uri_to_path(location["uri"].as_str()?)?;
            let rel = path.strip_prefix(root).ok()?;
            let range = &location["range"];
            let start = range["start"]["line"].as_u64().unwrap_or(0) as usize + 1;
            let end = range["end"]["line"]
                .as_u64()
                .map_or(start, |l| l as usize + 1);
            Some(SymbolHit {
                name,
                kind: lsp_kind(item["kind"].as_u64().unwrap_or(0)).to_string(),
                path: rel.to_string_lossy().replace('\\', "/"),
                start_line: start,
                end_line: end.max(start),
            })
        })
        .collect()
}

/// Widens hits whose range is one line (servers often give only the
/// name's place) to their whole definition, from the file's syntax tree.
/// Blocking.
pub fn widen_to_definitions(hits: &mut [SymbolHit], root: &Path) {
    let mut texts: HashMap<String, Option<String>> = HashMap::new();
    for hit in hits.iter_mut().filter(|h| h.end_line <= h.start_line) {
        let path = root.join(&hit.path);
        let Some(language) = Language::from_path(&path).filter(|l| is_code(*l)) else {
            continue;
        };
        let text = texts
            .entry(hit.path.clone())
            .or_insert_with(|| std::fs::read_to_string(&path).ok());
        if let Some((start, end)) = text
            .as_deref()
            .and_then(|t| definition_lines(language, t, hit.start_line, &hit.name))
        {
            hit.start_line = start;
            hit.end_line = end;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_symbols_are_read_and_widened() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical");
        std::fs::create_dir_all(root.join("src")).expect("mkdir");
        std::fs::write(root.join("src/lib.rs"), RUST).expect("write");
        let uri = crate::lsp::path_to_uri(&root.join("src/lib.rs"));
        let answer = serde_json::json!([
            {"name": "norm", "kind": 6, "location": {"uri": uri,
                "range": {"start": {"line": 9, "character": 11}, "end": {"line": 9, "character": 15}}}},
            {"name": "outside", "kind": 12, "location": {"uri": "file:///elsewhere/x.rs",
                "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}}},
            {"name": "no location", "kind": 12}
        ]);
        let mut hits = parse_workspace_symbols(&answer, &root);
        assert_eq!(hits.len(), 1);
        assert_eq!(
            (hits[0].kind.as_str(), hits[0].start_line, hits[0].end_line),
            ("method", 10, 10)
        );
        widen_to_definitions(&mut hits, &root);
        assert_eq!((hits[0].start_line, hits[0].end_line), (10, 12));
        assert!(parse_workspace_symbols(&serde_json::Value::Null, &root).is_empty());
    }

    const RUST: &str = "\
use std::fmt;

/// A point.
#[derive(Debug)]
pub struct Point {
    x: i32,
}

impl Point {
    pub fn norm(&self) -> i32 {
        self.x.abs()
    }
}

fn parse_config() {}
";

    #[test]
    fn rust_outline_with_doc_comments() {
        let symbols = outline(Language::Rust, RUST);
        let short: Vec<_> = symbols
            .iter()
            .map(|s| (s.name.as_str(), s.kind, s.start_line, s.end_line))
            .collect();
        assert_eq!(
            short,
            [
                ("Point", "struct", 3, 7),
                ("Point", "impl", 9, 13),
                ("norm", "function", 10, 12),
                ("parse_config", "function", 15, 15),
            ]
        );
        assert_eq!(
            definition_lines(Language::Rust, RUST, 11, "norm"),
            Some((10, 12))
        );
        assert_eq!(
            definition_lines(Language::Rust, RUST, 5, "Point"),
            Some((3, 7))
        );
        assert_eq!(definition_lines(Language::Rust, RUST, 1, "x"), None);
        assert!(outline(Language::PlainText, "fn a() {}").is_empty());
    }

    #[test]
    fn other_languages() {
        let py = "class Shape:\n    def area(self):\n        return 0\n";
        let names: Vec<_> = outline(Language::Python, py)
            .into_iter()
            .map(|s| (s.name, s.kind))
            .collect();
        assert_eq!(
            names,
            [("Shape".into(), "class"), ("area".into(), "function")]
        );
        let ts =
            "export const load = async () => {\n  return 1;\n};\ninterface Props { a: string }\n";
        let names: Vec<_> = outline(Language::TypeScript, ts)
            .into_iter()
            .map(|s| (s.name, s.kind, s.end_line))
            .collect();
        assert_eq!(
            names,
            [
                ("load".into(), "function", 3),
                ("Props".into(), "interface", 4)
            ]
        );
        let go = "package m\n\nfunc Run() {}\n\ntype Config struct{}\n";
        assert_eq!(outline(Language::Go, go).len(), 2);
    }

    #[test]
    fn project_search_uses_the_cache_and_sees_changes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("src")).expect("mkdir");
        std::fs::write(root.join("src/lib.rs"), RUST).expect("write");
        std::fs::write(root.join("notes.md"), "# parse_config\n").expect("write");
        let project = ProjectOutline::new(root);
        let hits = project.search("parse_conf", 5);
        assert_eq!(hits.len(), 1);
        assert_eq!(
            (
                hits[0].path.as_str(),
                hits[0].start_line,
                hits[0].kind.as_str()
            ),
            ("src/lib.rs", 15, "function")
        );
        assert_eq!(project.search("Point", 5).len(), 2);
        assert!(project.search("zzz", 5).is_empty());
        std::fs::write(root.join("src/lib.rs"), "fn renamed_thing() {}\n").expect("write");
        // A new length is enough to notice the change.
        assert!(project.search("parse_conf", 5).is_empty());
        assert_eq!(project.search("renamed", 5)[0].name, "renamed_thing");
    }
}
