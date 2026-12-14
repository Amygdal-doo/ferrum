//! VS Code user snippets (`snippets/<language>.json` and
//! `snippets/*.code-snippets`) → `snippets.toml` entries. Tab stops
//! (`$1`, `${1:x}`, `$0`) are kept as they are; choices keep their first
//! option, transforms their plain tab stop; variables (`$TM_FILENAME`…)
//! become their default text, or nothing.

use std::path::Path;

use serde_json::Value;

use super::language_id;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Converted {
    /// Our language id, or `*`.
    pub language: String,
    pub name: String,
    pub prefix: String,
    pub body: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MappedSnippets {
    pub snippets: Vec<Converted>,
    pub skipped: Vec<String>,
    pub notes: Vec<String>,
}

/// Every snippet file in `dir` (sorted by name).
pub fn read_dir(dir: &Path) -> MappedSnippets {
    let mut out = MappedSnippets::default();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let (stem, global) = if let Some(stem) = name.strip_suffix(".code-snippets") {
            (stem.to_string(), true)
        } else if let Some(stem) = name.strip_suffix(".json") {
            (stem.to_string(), false)
        } else {
            continue;
        };
        let source = match std::fs::read_to_string(&path) {
            Ok(source) => source,
            Err(error) => {
                out.skipped.push(format!("{name}: {error}"));
                continue;
            }
        };
        let language = if global {
            None
        } else {
            match language_id(&stem) {
                Some(id) => Some(id),
                None => {
                    out.skipped
                        .push(format!("{name}: no language `{stem}` here"));
                    continue;
                }
            }
        };
        if let Err(error) = convert_file(&name, &source, language, &mut out) {
            out.skipped.push(format!("{name}: {error}"));
        }
    }
    out
}

/// Converts one file; `language` is `None` for `.code-snippets` (each
/// snippet's `scope`, else every language).
pub fn convert_file(
    file: &str,
    source: &str,
    language: Option<&str>,
    out: &mut MappedSnippets,
) -> Result<(), String> {
    let value = crate::theme::jsonc::parse(source)?;
    let snippets = value.as_object().ok_or("not a JSON object")?;
    for (name, snippet) in snippets {
        let body = match &snippet["body"] {
            Value::String(body) => body.clone(),
            Value::Array(lines) => lines
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n"),
            _ => {
                out.skipped.push(format!("{file}: “{name}” has no body"));
                continue;
            }
        };
        let prefixes: Vec<String> = match &snippet["prefix"] {
            Value::String(p) => vec![p.clone()],
            Value::Array(list) => list
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
            _ => Vec::new(),
        };
        let prefixes: Vec<String> = prefixes
            .into_iter()
            .filter(|p| !p.trim().is_empty())
            .collect();
        if prefixes.is_empty() {
            out.skipped.push(format!(
                "{file}: “{name}” has no prefix (VS Code-only insert)"
            ));
            continue;
        }
        let languages: Vec<String> = match (language, snippet["scope"].as_str()) {
            (Some(language), _) => vec![language.to_string()],
            (None, Some(scope)) if !scope.trim().is_empty() => {
                let mut ids = Vec::new();
                for id in scope.split(',').map(str::trim) {
                    match language_id(id) {
                        Some(ours) if !ids.iter().any(|i| i == ours) => ids.push(ours.to_string()),
                        Some(_) => {}
                        None => out.notes.push(format!(
                            "{file}: “{name}”: scope `{id}` is not a language here"
                        )),
                    }
                }
                if ids.is_empty() {
                    out.skipped
                        .push(format!("{file}: “{name}” is for languages FerrumIDE lacks"));
                    continue;
                }
                ids
            }
            (None, _) => vec!["*".to_string()],
        };
        let (body, notes) = convert_body(&body);
        out.notes
            .extend(notes.into_iter().map(|n| format!("{file}: “{name}”: {n}")));
        let description = snippet["description"]
            .as_str()
            .filter(|d| !d.trim().is_empty())
            .map(str::to_string);
        for language in &languages {
            for (i, prefix) in prefixes.iter().enumerate() {
                let name = if i == 0 {
                    name.clone()
                } else {
                    format!("{name} ({})", i + 1)
                };
                out.snippets.push(Converted {
                    language: language.clone(),
                    name,
                    prefix: prefix.clone(),
                    body: body.clone(),
                    description: description.clone(),
                });
            }
        }
    }
    Ok(())
}

/// Rewrites a VS Code snippet body for our expander. Returns the body
/// and notes about what changed.
pub fn convert_body(body: &str) -> (String, Vec<String>) {
    let chars: Vec<char> = body.chars().collect();
    let mut notes = Vec::new();
    let out = convert(&chars, &mut notes);
    notes.dedup();
    (out, notes)
}

fn convert(chars: &[char], notes: &mut Vec<String>) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' && matches!(chars.get(i + 1), Some('$' | '}' | '\\')) {
            out.push(c);
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if c != '$' {
            out.push(c);
            i += 1;
            continue;
        }
        // `$1`, `$0`: kept.
        let digits = chars[i + 1..]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .count();
        if digits > 0 {
            out.extend(&chars[i..i + 1 + digits]);
            i += 1 + digits;
            continue;
        }
        // `$NAME`: a variable.
        let word = chars[i + 1..]
            .iter()
            .take_while(|c| c.is_ascii_alphanumeric() || **c == '_')
            .count();
        if word > 0 && !chars[i + 1].is_ascii_digit() {
            let name: String = chars[i + 1..i + 1 + word].iter().collect();
            notes.push(format!("variable ${name} left out"));
            i += 1 + word;
            continue;
        }
        if chars.get(i + 1) != Some(&'{') {
            out.push('$');
            i += 1;
            continue;
        }
        let Some(close) = matching_brace(chars, i + 1) else {
            out.extend(&chars[i..]);
            break;
        };
        let inner = &chars[i + 2..close];
        out.push_str(&convert_braced(inner, notes));
        i = close + 1;
    }
    out
}

/// The inside of `${…}`.
fn convert_braced(inner: &[char], notes: &mut Vec<String>) -> String {
    let digits = inner.iter().take_while(|c| c.is_ascii_digit()).count();
    let rest = &inner[digits..];
    if digits > 0 {
        let index: String = inner[..digits].iter().collect();
        return match rest.first() {
            None => format!("${{{index}}}"),
            Some(':') => format!("${{{index}:{}}}", convert(&rest[1..], notes)),
            Some('|') => {
                let options: String = rest[1..].iter().collect();
                let options = options.trim_end_matches('|');
                let first = options.split(',').next().unwrap_or_default();
                notes.push(format!("choice ${index} keeps its first option"));
                format!("${{{index}:{first}}}")
            }
            Some('/') => {
                notes.push(format!("transform of ${index} dropped"));
                format!("${index}")
            }
            Some(_) => String::new(),
        };
    }
    let word = inner
        .iter()
        .take_while(|c| c.is_ascii_alphanumeric() || **c == '_')
        .count();
    let name: String = inner[..word].iter().collect();
    match inner.get(word) {
        Some(':') => {
            notes.push(format!("variable ${name} replaced by its default"));
            convert(&inner[word + 1..], notes)
        }
        _ => {
            notes.push(format!("variable ${name} left out"));
            String::new()
        }
    }
}

/// Index of the `}` closing the `{` at `open`.
fn matching_brace(chars: &[char], open: usize) -> Option<usize> {
    let mut depth = 0;
    let mut i = open;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 1,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUST: &str = r##"{
        // A comment, as VS Code writes in new snippet files.
        "Print to console": {
            "prefix": ["pr", "println"],
            "body": ["println!(\"${1:value} = {:?}\", $1);", "$0"],
            "description": "Log a value",
        },
        "Test module": {
            "prefix": "tmod",
            "body": "#[cfg(test)]\nmod tests {\n\tuse super::*;\n\t$0\n}",
        },
        "No prefix": { "body": "x" },
    }"##;

    const GLOBAL: &str = r#"{
        "Header": {
            "scope": "javascript,typescript,cobol",
            "prefix": "hdr",
            "body": "// ${TM_FILENAME:file} by ${1|me,you|} on $CURRENT_YEAR ${2/(.*)/$1/} \\$5"
        },
        "Everywhere": { "prefix": "todo", "body": "TODO(${1:me}): $0" }
    }"#;

    #[test]
    fn converts_language_files_keeping_tab_stops() {
        let mut out = MappedSnippets::default();
        convert_file("rust.json", RUST, Some("rust"), &mut out).expect("valid");
        assert_eq!(out.snippets.len(), 3);
        let first = &out.snippets[0];
        assert_eq!(first.language, "rust");
        assert_eq!(first.prefix, "pr");
        assert_eq!(first.body, "println!(\"${1:value} = {:?}\", $1);\n$0");
        assert_eq!(first.description.as_deref(), Some("Log a value"));
        assert_eq!(out.snippets[1].name, "Print to console (2)");
        assert_eq!(out.snippets[1].prefix, "println");
        assert!(out.skipped[0].contains("No prefix"));
        let expansion = crate::snippets::expand(&first.body, "");
        assert!(expansion.text.starts_with("println!(\"value = {:?}\", "));
        assert_eq!(expansion.stops.iter().filter(|s| s.index == 1).count(), 2);
    }

    #[test]
    fn code_snippets_scopes_choices_and_variables() {
        let mut out = MappedSnippets::default();
        convert_file("mine.code-snippets", GLOBAL, None, &mut out).expect("valid");
        let languages: Vec<&str> = out.snippets.iter().map(|s| s.language.as_str()).collect();
        assert_eq!(languages, vec!["javascript", "typescript", "*"]);
        assert_eq!(out.snippets[0].body, "// file by ${1:me} on  $2 \\$5");
        assert_eq!(out.snippets[2].body, "TODO(${1:me}): $0");
        let notes = out.notes.join("\n");
        for part in [
            "scope `cobol`",
            "TM_FILENAME",
            "choice $1",
            "CURRENT_YEAR",
            "transform of $2",
        ] {
            assert!(notes.contains(part), "{part}: {notes}");
        }
    }

    #[test]
    fn reads_a_snippets_folder() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("rust.json"), RUST).expect("write");
        std::fs::write(dir.path().join("global.code-snippets"), GLOBAL).expect("write");
        std::fs::write(dir.path().join("cobol.json"), "{}").expect("write");
        std::fs::write(dir.path().join("broken.code-snippets"), "{ nope").expect("write");
        std::fs::write(dir.path().join("notes.txt"), "x").expect("write");
        let out = read_dir(dir.path());
        assert_eq!(out.snippets.len(), 6);
        assert_eq!(out.skipped.len(), 3, "{:?}", out.skipped);
        assert!(read_dir(&dir.path().join("missing")).snippets.is_empty());
    }
}
