//! Extension languages: the table, detection, comments and pairs, a WASM
//! grammar (the checked-in `fixtures/wasm-json`), and their language
//! servers.

use std::path::Path;
use std::sync::Mutex;

use super::*;
use crate::extensions::Contributions;
use crate::extensions::capabilities::Capabilities;
use crate::extensions::store::tests::write_extension;
use crate::extensions::store::{ExtensionDirs, ExtensionStore};
use crate::lsp::servers;

/// The table is global: tests that activate a whole set of extensions
/// (dropping the others) run one at a time.
static TABLE_LOCK: Mutex<()> = Mutex::new(());

const GRAMMAR: &[u8] = include_bytes!("../../fixtures/wasm-json/tree-sitter-json.wasm");
const HIGHLIGHTS: &str = include_str!("../../fixtures/wasm-json/highlights.scm");

const CONFIGURATION: &str = r#"{
    // VS Code's format, comments and trailing commas included.
    "comments": { "lineComment": "//", "blockComment": ["/*", "*/"] },
    "brackets": [["{", "}"], ["[", "]"]],
    "autoClosingPairs": [
        { "open": "{", "close": "}" },
        ["[", "]"],
        { "open": "\"", "close": "\"", "notIn": ["string"] },
        { "open": "/**", "close": " */" },
    ],
}"#;

/// An extension `jsonish` adding the language `jsonish` (`.jsh` files)
/// with the WASM JSON grammar and a language server `jsonish-ls`.
fn jsonish(dir: &Path) {
    write_extension(
        dir,
        "jsonish",
        r#"[capabilities]
process = ["jsonish-ls"]

[[languages]]
id = "jsonish"
name = "JSONish"
extensions = ["jsh"]
file_names = ["Jsonishfile"]
grammar = "grammars/tree-sitter-json.wasm"
queries = "queries"
configuration = "language-configuration.json"

[[language_servers]]
id = "jsonish-ls"
name = "JSONish LS"
command = "jsonish-ls"
args = ["--stdio"]
languages = ["jsonish"]
root_markers = ["jsonish.toml"]
initialization_options = { strict = true }
"#,
    );
    std::fs::create_dir_all(dir.join("grammars")).expect("mkdir");
    std::fs::create_dir_all(dir.join("queries")).expect("mkdir");
    std::fs::write(dir.join("grammars/tree-sitter-json.wasm"), GRAMMAR).expect("write");
    std::fs::write(dir.join("queries/highlights.scm"), HIGHLIGHTS).expect("write");
    std::fs::write(dir.join("language-configuration.json"), CONFIGURATION).expect("write");
}

fn granted_store(root: &Path) -> ExtensionStore {
    let dirs = ExtensionDirs::new(root);
    jsonish(&dirs.installed_dir("jsonish"));
    let mut store = ExtensionStore::load(dirs);
    let mut granted = Capabilities::default();
    granted.process.insert("jsonish-ls".into());
    store.grant("jsonish", granted).expect("grant");
    store
}

#[test]
fn reads_vscode_language_configuration() {
    let config = parse_configuration(CONFIGURATION).expect("valid");
    assert_eq!(config.line_comment.as_deref(), Some("//"));
    assert_eq!(
        config.block_comment,
        Some(("/*".to_string(), "*/".to_string()))
    );
    // `/**` is not a single character: skipped.
    assert_eq!(config.pairs, [('{', '}'), ('[', ']'), ('"', '"')]);
    let brackets = parse_configuration(r#"{"brackets": [["(", ")"]]}"#).expect("valid");
    assert_eq!(brackets.pairs, [('(', ')')]);
    assert_eq!(brackets.line_comment, None);
    assert!(parse_configuration("{ nope").is_err());
}

#[test]
fn grammar_symbols_come_from_the_file_name() {
    assert_eq!(grammar_symbol("grammars/tree-sitter-json.wasm"), "json");
    assert_eq!(grammar_symbol("tree-sitter-foo-bar.wasm"), "foo_bar");
    assert_eq!(grammar_symbol("ocean.wasm"), "ocean");
}

#[test]
fn ids_keep_their_index_and_inactive_languages_stop_matching() {
    let _lock = TABLE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let language = |id: &str, ext: &str| {
        from_contribution(
            "table-test",
            Path::new("/nowhere"),
            &LanguageContribution {
                id: id.into(),
                name: String::new(),
                extensions: vec![format!(".{ext}")],
                line_comment: Some("--".into()),
                block_comment: Some(vec!["{-".into(), "-}".into()]),
                ..Default::default()
            },
        )
        .0
    };
    let first = set_extension("table-test", vec![language("tt-one", "TT1")]);
    let [Language::Ext(one)] = first[..] else {
        panic!("one language: {first:?}");
    };
    let one = Language::Ext(one);
    assert_eq!(Language::detect(Path::new("a/b.tt1"), ""), one);
    assert_eq!(Language::from_id("tt-one"), Some(one));
    assert_eq!(one.id(), "tt-one");
    assert_eq!(one.name(), "tt-one", "no name: the id");
    assert_eq!(one.line_comment(), Some("--"));
    assert_eq!(one.block_comment(), Some(("{-", "-}")));
    assert_eq!(one.auto_pairs(), DEFAULT_PAIRS);
    assert!(!Language::ALL.contains(&one));

    let again = set_extension(
        "table-test",
        vec![language("tt-two", "tt2"), language("tt-one", "tt1")],
    );
    assert_eq!(again[1], one, "same id, same index");
    retain_extensions(&[]);
    assert_eq!(Language::from_id("tt-one"), None);
    assert_eq!(
        Language::detect(Path::new("b.tt1"), ""),
        Language::PlainText
    );
    assert_eq!(one.name(), "tt-one", "open buffers keep their language");
}

#[test]
fn extension_languages_detect_highlight_and_parse_with_a_wasm_grammar() {
    let _lock = TABLE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().expect("tempdir");
    let store = granted_store(tmp.path());
    let contributions = Contributions::collect(&store);
    let warnings = contributions.activate_languages();
    assert!(warnings.is_empty(), "{warnings:?}");

    let language = Language::detect(Path::new("data.JSH"), "");
    assert!(matches!(language, Language::Ext(_)), "{language:?}");
    assert_eq!(Language::detect(Path::new("x/Jsonishfile"), ""), language);
    assert_eq!(Language::from_id("jsonish"), Some(language));
    assert_eq!(language.name(), "JSONish");
    assert_eq!(language.line_comment(), Some("//"));
    assert_eq!(language.auto_pairs(), [('{', '}'), ('[', ']'), ('"', '"')]);

    assert!(crate::highlight::supports(language));
    let source = "{\"k\": [12, true, null]}";
    let spans = crate::highlight::highlight(language, source, None);
    let kind_at = |needle: &str| {
        let at = source.find(needle).expect("needle");
        spans
            .iter()
            .find(|s| s.range.contains(&at))
            .map(|s| s.name())
    };
    assert_eq!(kind_at("12"), Some("number"));
    assert_eq!(kind_at("true"), Some("constant.builtin"));
    assert!(kind_at("\"k\"").is_some_and(|k| k.starts_with("string")));

    let tree = crate::highlight::parse_tree(language, source).expect("parses");
    assert_eq!(tree.root_node().kind(), "document");
    assert!(!tree.root_node().has_error());
    // Built-in languages still highlight while WASM stores are lent out.
    assert!(!crate::highlight::highlight(Language::Rust, "fn a() {}", None).is_empty());

    let server = servers::server_for(language).expect("extension server");
    assert_eq!(server.id, "jsonish-ls");
    assert_eq!(server.commands[0].0, "jsonish-ls");
    assert_eq!(server.commands[0].1, ["--stdio"]);
    assert_eq!(server.root_markers, ["jsonish.toml"]);
    assert_eq!(
        servers::server_by_id("jsonish-ls").map(|s| s.id),
        Some("jsonish-ls")
    );
    assert_eq!(
        servers::extension_options("jsonish-ls"),
        Some(serde_json::json!({ "strict": true }))
    );
    assert_eq!(
        servers::server_for(Language::Json).map(|s| s.id),
        Some("json")
    );

    // Disabled: neither the language nor its server is found any more.
    let mut store = store;
    store.set_enabled("jsonish", false).expect("disable");
    Contributions::collect(&store).activate_languages();
    assert_eq!(Language::from_id("jsonish"), None);
    assert!(servers::server_by_id("jsonish-ls").is_none());
    assert_eq!(language.name(), "JSONish");
}

#[test]
fn servers_need_their_program_granted() {
    let _lock = TABLE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().expect("tempdir");
    let dirs = ExtensionDirs::new(tmp.path());
    jsonish(&dirs.installed_dir("jsonish"));
    let store = ExtensionStore::load(dirs);
    // Not granted: the extension waits for permission and adds nothing.
    let contributions = Contributions::collect(&store);
    assert!(contributions.language_servers.is_empty());
    assert!(contributions.languages.is_empty());
}

#[test]
fn broken_grammars_leave_the_language_unhighlighted() {
    let _lock = TABLE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    assert!(crate::wasm_grammar::load(b"not wasm", "json").is_err());
    assert!(crate::wasm_grammar::load(GRAMMAR, "not_json").is_err());
    assert!(crate::wasm_grammar::load(GRAMMAR, "json").is_ok_and(|l| l.is_wasm()));
    let tmp = tempfile::tempdir().expect("tempdir");
    std::fs::write(tmp.path().join("bad.wasm"), b"\0asm").expect("write");
    let (language, warnings) = from_contribution(
        "broken-test",
        tmp.path(),
        &LanguageContribution {
            id: "broken-lang".into(),
            extensions: vec!["brk".into()],
            grammar: Some("bad.wasm".into()),
            configuration: Some("missing.json".into()),
            ..Default::default()
        },
    );
    assert_eq!(warnings.len(), 1, "missing configuration: {warnings:?}");
    let [language] = set_extension("broken-test", vec![language])[..] else {
        panic!("one language");
    };
    assert!(!crate::highlight::supports(language));
    assert!(crate::highlight::highlight(language, "{}", None).is_empty());
    assert!(crate::highlight::parse_tree(language, "{}").is_none());
    retain_extensions(&[]);
}
