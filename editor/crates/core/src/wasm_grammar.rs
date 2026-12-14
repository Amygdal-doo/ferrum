//! Tree-sitter grammars compiled to WebAssembly (`tree-sitter build
//! --wasm`), as extensions ship them. They run in tree-sitter's own
//! wasmtime store; a parser needs one ([`with_store`]) before it can use a
//! WASM language. Stores are pooled, since each instantiates the grammars
//! it meets.

use std::sync::{Mutex, OnceLock};

use tree_sitter::wasmtime::Engine;
use tree_sitter::{Parser, WasmStore};
use tree_sitter_highlight::HighlightConfiguration;

use crate::ext_language::{ExtLangId, ExtLanguage, get};

fn engine() -> &'static Engine {
    static ENGINE: OnceLock<Engine> = OnceLock::new();
    ENGINE.get_or_init(Engine::default)
}

static POOL: Mutex<Vec<WasmStore>> = Mutex::new(Vec::new());

fn take_store() -> Option<WasmStore> {
    let pooled = POOL.lock().unwrap_or_else(|e| e.into_inner()).pop();
    pooled.or_else(|| WasmStore::new(engine()).ok())
}

fn give_back(store: WasmStore) {
    let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
    if pool.len() < 8 {
        pool.push(store);
    }
}

/// Lends `parser` a WASM store when `needed`; true when it got one (give
/// it back with [`reclaim`]).
pub(crate) fn lend(parser: &mut Parser, needed: bool) -> bool {
    needed && take_store().is_some_and(|store| parser.set_wasm_store(store).is_ok())
}

/// Takes back the store [`lend`] gave `parser`.
pub(crate) fn reclaim(parser: &mut Parser) {
    if let Some(store) = parser.take_wasm_store() {
        give_back(store);
    }
}

/// Loads a grammar `.wasm` exporting `tree_sitter_<symbol>`.
pub fn load(bytes: &[u8], symbol: &str) -> Result<tree_sitter::Language, String> {
    let mut store = take_store().ok_or("could not start the WebAssembly runtime")?;
    let loaded = store
        .load_language(symbol, bytes)
        .map_err(|e| format!("{:?}: {}", e.kind, e.message));
    give_back(store);
    loaded
}

fn load_grammar(language: &ExtLanguage) -> Option<tree_sitter::Language> {
    let (path, symbol) = language.grammar.as_ref()?;
    let bytes = std::fs::read(path).ok()?;
    load(&bytes, symbol).ok()
}

fn query(language: &ExtLanguage, file: &str) -> String {
    language
        .queries
        .as_ref()
        .and_then(|dir| std::fs::read_to_string(dir.join(file)).ok())
        .unwrap_or_default()
}

/// The highlight configuration of an extension language (built once).
pub(crate) fn highlight_config(id: ExtLangId) -> Option<&'static HighlightConfiguration> {
    let language = get(id)?;
    language
        .highlight
        .get_or_init(|| {
            let grammar = load_grammar(language)?;
            let highlights = query(language, "highlights.scm");
            let injections = query(language, "injections.scm");
            let locals = query(language, "locals.scm");
            let mut config = HighlightConfiguration::new(
                grammar,
                language.id,
                &highlights,
                &injections,
                &locals,
            )
            .ok()?;
            config.configure(crate::highlight::HIGHLIGHT_NAMES);
            Some(config)
        })
        .as_ref()
}

/// The `indents.scm` of an extension language, if it has one.
pub fn indent_query(id: ExtLangId) -> Option<String> {
    Some(query(get(id)?, "indents.scm")).filter(|q| !q.is_empty())
}
