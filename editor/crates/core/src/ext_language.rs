//! Languages added by extensions (`[[languages]]`): a global table that
//! [`Language::Ext`] indexes. Entries keep their index for the life of the
//! process, so a buffer's language stays valid across reloads; disabling
//! the extension only takes the language out of detection.
//!
//! Comments and auto-closed pairs come from the manifest or a VS Code
//! `language-configuration.json`; the grammar from a tree-sitter `.wasm`
//! ([`crate::wasm_grammar`]).

use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};

use tree_sitter_highlight::HighlightConfiguration;

use crate::extensions::manifest::LanguageContribution;
use crate::language::Language;

/// Index into the language table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ExtLangId(pub u16);

const DEFAULT_PAIRS: &[(char, char)] = &[('(', ')'), ('[', ']'), ('{', '}'), ('"', '"')];

pub struct ExtLanguage {
    /// The extension that adds it.
    pub extension: String,
    pub id: &'static str,
    pub name: &'static str,
    /// Lower-case file extensions without the dot.
    pub extensions: Vec<String>,
    /// Lower-case file names.
    pub file_names: Vec<String>,
    pub line_comment: Option<&'static str>,
    pub block_comment: Option<(&'static str, &'static str)>,
    pub auto_pairs: &'static [(char, char)],
    /// The tree-sitter grammar (`.wasm`) and the symbol it exports.
    pub grammar: Option<(PathBuf, String)>,
    /// Folder with `highlights.scm`, `injections.scm`, `locals.scm`,
    /// `indents.scm`.
    pub queries: Option<PathBuf>,
    pub(crate) highlight: OnceLock<Option<HighlightConfiguration>>,
}

impl std::fmt::Debug for ExtLanguage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExtLanguage")
            .field("extension", &self.extension)
            .field("id", &self.id)
            .field("grammar", &self.grammar)
            .finish_non_exhaustive()
    }
}

struct Entry {
    language: &'static ExtLanguage,
    active: bool,
}

static TABLE: RwLock<Vec<Entry>> = RwLock::new(Vec::new());

fn with_table<T>(f: impl FnOnce(&[Entry]) -> T) -> T {
    let table = TABLE.read().unwrap_or_else(|e| e.into_inner());
    f(&table)
}

/// The language at `id` (also when its extension is no longer active).
pub fn get(id: ExtLangId) -> Option<&'static ExtLanguage> {
    with_table(|t| t.get(usize::from(id.0)).map(|e| e.language))
}

/// Active extension languages, in table order.
pub fn active() -> Vec<Language> {
    with_table(|t| {
        t.iter()
            .enumerate()
            .filter(|(_, e)| e.active)
            .filter_map(|(i, _)| u16::try_from(i).ok())
            .map(|i| Language::Ext(ExtLangId(i)))
            .collect()
    })
}

/// Whether an active extension language has a WASM grammar (parsers then
/// need a WASM store, also for injections into it).
pub fn has_grammars() -> bool {
    with_table(|t| t.iter().any(|e| e.active && e.language.grammar.is_some()))
}

fn find(matches: impl Fn(&ExtLanguage) -> bool) -> Option<Language> {
    with_table(|t| {
        t.iter()
            .position(|e| e.active && matches(e.language))
            .and_then(|i| u16::try_from(i).ok())
            .map(|i| Language::Ext(ExtLangId(i)))
    })
}

/// The active language with this id.
pub fn by_id(id: &str) -> Option<Language> {
    find(|l| l.id == id)
}

/// The active language for a lower-case file name (exact names first).
pub fn by_file_name(name: &str) -> Option<Language> {
    find(|l| l.file_names.iter().any(|n| n == name)).or_else(|| {
        let ext = name.rsplit_once('.')?.1;
        find(|l| l.extensions.iter().any(|e| e == ext))
    })
}

/// Makes `languages` the ones `extension` adds. Ids already known keep
/// their index; ids it no longer adds go inactive.
pub fn set_extension(extension: &str, languages: Vec<ExtLanguage>) -> Vec<Language> {
    let mut table = TABLE.write().unwrap_or_else(|e| e.into_inner());
    for entry in table.iter_mut() {
        if entry.language.extension == extension {
            entry.active = false;
        }
    }
    let mut added = Vec::new();
    for language in languages {
        let language: &'static ExtLanguage = Box::leak(Box::new(language));
        let index = match table.iter().position(|e| e.language.id == language.id) {
            Some(index) => {
                table[index] = Entry {
                    language,
                    active: true,
                };
                index
            }
            None if table.len() < usize::from(u16::MAX) => {
                table.push(Entry {
                    language,
                    active: true,
                });
                table.len() - 1
            }
            None => continue,
        };
        if let Ok(index) = u16::try_from(index) {
            added.push(Language::Ext(ExtLangId(index)));
        }
    }
    added
}

/// Deactivates the languages of extensions not in `keep`.
pub fn retain_extensions(keep: &[&str]) {
    let mut table = TABLE.write().unwrap_or_else(|e| e.into_inner());
    for entry in table.iter_mut() {
        if !keep.contains(&entry.language.extension.as_str()) {
            entry.active = false;
        }
    }
}

fn leak(text: &str) -> &'static str {
    Box::leak(text.to_string().into_boxed_str())
}

/// Builds the table entry for one `[[languages]]` of the extension in
/// `dir`. Warnings are for a configuration file that could not be read.
pub fn from_contribution(
    extension: &str,
    dir: &Path,
    language: &LanguageContribution,
) -> (ExtLanguage, Vec<String>) {
    let mut warnings = Vec::new();
    let config = match &language.configuration {
        Some(path) => match read_configuration(&dir.join(path)) {
            Ok(config) => config,
            Err(error) => {
                warnings.push(format!("extensions/{extension}/{path}: {error}"));
                LanguageConfiguration::default()
            }
        },
        None => LanguageConfiguration::default(),
    };
    let line_comment = language
        .line_comment
        .as_deref()
        .map(str::trim)
        .map(str::to_string)
        .or(config.line_comment)
        .filter(|c| !c.is_empty());
    let block_comment = match language.block_comment.as_deref() {
        Some([open, close]) => Some((open.clone(), close.clone())),
        _ => config.block_comment,
    };
    let pairs = if config.pairs.is_empty() {
        DEFAULT_PAIRS
    } else {
        Box::leak(config.pairs.into_boxed_slice())
    };
    let grammar = language.grammar.as_ref().map(|path| {
        let symbol = language
            .grammar_name
            .clone()
            .unwrap_or_else(|| grammar_symbol(path));
        (dir.join(path), symbol)
    });
    let name = if language.name.trim().is_empty() {
        &language.id
    } else {
        language.name.trim()
    };
    let lower = |v: &[String]| -> Vec<String> {
        v.iter()
            .map(|s| s.trim_start_matches('.').to_ascii_lowercase())
            .collect()
    };
    let ext = ExtLanguage {
        extension: extension.to_string(),
        id: leak(&language.id),
        name: leak(name),
        extensions: lower(&language.extensions),
        file_names: lower(&language.file_names),
        line_comment: line_comment.as_deref().map(leak),
        block_comment: block_comment.map(|(open, close)| (leak(&open), leak(&close))),
        auto_pairs: pairs,
        grammar,
        queries: language.queries.as_ref().map(|q| dir.join(q)),
        highlight: OnceLock::new(),
    };
    (ext, warnings)
}

/// `tree-sitter-foo-bar.wasm` exports `tree_sitter_foo_bar`: `foo_bar`.
fn grammar_symbol(path: &str) -> String {
    let stem = Path::new(path)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    stem.strip_prefix("tree-sitter-")
        .unwrap_or(&stem)
        .replace('-', "_")
}

/// What FerrumIDE uses of a VS Code `language-configuration.json`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct LanguageConfiguration {
    pub line_comment: Option<String>,
    pub block_comment: Option<(String, String)>,
    /// `autoClosingPairs`, else `brackets`; single characters only.
    pub pairs: Vec<(char, char)>,
}

pub fn read_configuration(path: &Path) -> Result<LanguageConfiguration, String> {
    let source = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    parse_configuration(&source)
}

pub fn parse_configuration(source: &str) -> Result<LanguageConfiguration, String> {
    let value = crate::theme::jsonc::parse(source)?;
    let comments = &value["comments"];
    let line_comment = comments["lineComment"].as_str().map(str::to_string);
    let block_comment = match comments["blockComment"].as_array().map(Vec::as_slice) {
        Some([open, close]) => open.as_str().zip(close.as_str()),
        _ => None,
    }
    .map(|(o, c)| (o.to_string(), c.to_string()));
    let single = |s: &str| {
        let mut chars = s.chars();
        chars.next().filter(|_| chars.next().is_none())
    };
    let pair = |item: &serde_json::Value| -> Option<(char, char)> {
        let (open, close) = match item {
            serde_json::Value::Array(pair) => (pair.first()?.as_str()?, pair.get(1)?.as_str()?),
            serde_json::Value::Object(map) => {
                (map.get("open")?.as_str()?, map.get("close")?.as_str()?)
            }
            _ => return None,
        };
        Some((single(open)?, single(close)?))
    };
    let mut pairs: Vec<(char, char)> = value["autoClosingPairs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(pair)
        .collect();
    if pairs.is_empty() {
        pairs = value["brackets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(pair)
            .collect();
    }
    Ok(LanguageConfiguration {
        line_comment,
        block_comment,
        pairs,
    })
}

#[cfg(test)]
mod tests;
