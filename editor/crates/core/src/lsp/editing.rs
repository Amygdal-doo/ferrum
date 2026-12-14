//! Editing helpers around the caret: expand / shrink selection
//! (`textDocument/selectionRange`, or the syntax tree when the server has
//! none), linked editing of matching tags (`linkedEditingRange`) and
//! document links (`documentLink`). Parsed leniently, like [`super::types`].

use std::ops::Range;

use serde_json::Value;

use super::position::{LspRange, Position};
use crate::language::Language;
use crate::selection::transform_offset;

// ----- Selection ranges ---------------------------------------------------

/// A `textDocument/selectionRange` answer: per position, the ranges from
/// the innermost out (following `parent`).
pub fn parse_selection_ranges(value: &Value) -> Vec<Vec<LspRange>> {
    let Some(items) = value.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .map(|item| {
            let mut chain = Vec::new();
            let mut node = item;
            // Servers nest a few dozen levels at most; the cap guards loops.
            while chain.len() < 512 {
                let Ok(range) = serde_json::from_value::<LspRange>(node["range"].clone()) else {
                    break;
                };
                chain.push(range);
                match node.get("parent") {
                    Some(parent) if parent.is_object() => node = parent,
                    _ => break,
                }
            }
            chain
        })
        .collect()
}

/// The smallest range of `chain` that contains `current` and is larger.
pub fn expand_range(chain: &[Range<usize>], current: &Range<usize>) -> Option<Range<usize>> {
    chain
        .iter()
        .filter(|r| r.start <= current.start && current.end <= r.end && r.len() > current.len())
        .min_by_key(|r| r.len())
        .cloned()
}

/// Ranges around `range` from the syntax tree, innermost first: each node
/// that covers it, and the inside of bracketed nodes (`(a, b)` → `a, b`).
/// Empty for languages without a grammar.
pub fn syntax_ranges(language: Language, source: &str, range: Range<usize>) -> Vec<Range<usize>> {
    let Some(grammar) = crate::highlight::grammar(language) else {
        return Vec::new();
    };
    let mut parser = tree_sitter::Parser::new();
    if parser.set_language(&grammar).is_err() {
        return Vec::new();
    }
    let Some(tree) = parser.parse(source, None) else {
        return Vec::new();
    };
    let end = range.end.min(source.len());
    let start = range.start.min(end);
    let Some(mut node) = tree.root_node().descendant_for_byte_range(start, end) else {
        return Vec::new();
    };
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut push = |r: Range<usize>| {
        if out.last() != Some(&r) && r.start <= start && end <= r.end {
            out.push(r);
        }
    };
    loop {
        if let Some(inner) = bracket_inside(node, source) {
            push(inner);
        }
        push(node.byte_range());
        match node.parent() {
            Some(parent) => node = parent,
            None => break,
        }
    }
    out
}

/// The text between a node's opening and closing bracket (or quote),
/// without the surrounding whitespace.
fn bracket_inside(node: tree_sitter::Node, source: &str) -> Option<Range<usize>> {
    let count = node.child_count();
    if count < 2 {
        return None;
    }
    let first = node.child(0)?;
    let last = node.child(count - 1)?;
    let pair = (
        source.get(first.byte_range())?,
        source.get(last.byte_range())?,
    );
    if !matches!(
        pair,
        ("(", ")") | ("[", "]") | ("{", "}") | ("<", ">") | ("\"", "\"") | ("'", "'") | ("`", "`")
    ) {
        return None;
    }
    let (start, end) = (first.end_byte(), last.start_byte());
    let inside = source.get(start..end)?;
    let lead = inside.len() - inside.trim_start().len();
    let trail = inside.len() - inside.trim_end().len();
    (start + lead < end - trail).then(|| start + lead..end - trail)
}

// ----- Linked editing -----------------------------------------------------

/// A `textDocument/linkedEditingRange` answer: the ranges and the word
/// pattern their text must keep matching.
pub fn parse_linked_ranges(value: &Value) -> Option<(Vec<LspRange>, Option<String>)> {
    let ranges: Vec<LspRange> = value["ranges"]
        .as_array()?
        .iter()
        .filter_map(|r| serde_json::from_value(r.clone()).ok())
        .collect();
    (ranges.len() > 1).then(|| (ranges, value["wordPattern"].as_str().map(str::to_string)))
}

/// What linked text may become: the server's word pattern when it
/// compiles, else no spaces, quotes or tag punctuation.
#[derive(Debug, Clone)]
pub struct LinkedWord(Option<regex::Regex>);

impl LinkedWord {
    pub fn new(pattern: Option<&str>) -> Self {
        Self(pattern.and_then(|p| regex::Regex::new(&format!("^(?:{p})$")).ok()))
    }

    pub fn accepts(&self, text: &str) -> bool {
        if text.is_empty() {
            return true;
        }
        match &self.0 {
            Some(pattern) => pattern.is_match(text),
            None => !text
                .chars()
                .any(|c| c.is_whitespace() || "<>/=\"'{}".contains(c)),
        }
    }
}

/// For an edit that replaced `edit` with `inserted` inside one of the
/// linked `ranges` (all before the edit), the same edit in each of the
/// others, in after-edit offsets. `None` when the edit is not inside
/// exactly one range.
pub fn linked_mirror_edits(
    ranges: &[Range<usize>],
    edit: &Range<usize>,
    inserted: &str,
) -> Option<Vec<(Range<usize>, String)>> {
    let index = ranges
        .iter()
        .position(|r| r.start <= edit.start && edit.end <= r.end)?;
    let source = &ranges[index];
    let delta = inserted.len() as isize - edit.len() as isize;
    let relative = edit.start - source.start..edit.end - source.start;
    let mut out = Vec::new();
    for (i, range) in ranges.iter().enumerate() {
        if i == index {
            continue;
        }
        if range.len() != source.len() {
            return None;
        }
        let mut target = range.start + relative.start..range.start + relative.end;
        if range.start >= edit.end {
            target.start = (target.start as isize + delta) as usize;
            target.end = (target.end as isize + delta) as usize;
        } else if range.end > edit.start {
            // Overlapping ranges: nothing sensible to mirror.
            return None;
        }
        out.push((target, inserted.to_string()));
    }
    out.sort_by_key(|(r, _)| r.start);
    Some(out)
}

/// `ranges` after `edits` (replaced range, inserted length; oldest first):
/// text typed at either end of a range joins it.
pub fn transform_ranges(
    ranges: &[Range<usize>],
    edits: &[(Range<usize>, usize)],
) -> Vec<Range<usize>> {
    ranges
        .iter()
        .map(|range| {
            edits.iter().fold(range.clone(), |r, (edit, new_len)| {
                let start = transform_offset(r.start, edit, *new_len, false);
                let end = transform_offset(r.end, edit, *new_len, true).max(start);
                start..end
            })
        })
        .collect()
}

// ----- Document links -------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentLink {
    pub range: LspRange,
    /// `None` until `documentLink/resolve` fills it in.
    pub target: Option<String>,
    pub tooltip: Option<String>,
    /// The link as sent, for `documentLink/resolve`.
    pub raw: Value,
}

impl DocumentLink {
    pub fn parse(value: &Value) -> Option<Self> {
        Some(Self {
            range: serde_json::from_value(value["range"].clone()).ok()?,
            target: value["target"].as_str().map(str::to_string),
            tooltip: value["tooltip"].as_str().map(str::to_string),
            raw: value.clone(),
        })
    }
}

/// A `textDocument/documentLink` answer, sorted by position.
pub fn parse_document_links(value: &Value) -> Vec<DocumentLink> {
    let mut links: Vec<DocumentLink> = value
        .as_array()
        .map(|items| items.iter().filter_map(DocumentLink::parse).collect())
        .unwrap_or_default();
    links.sort_by_key(|l| l.range.start);
    links
}

/// Where a link goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
    /// Opened in the browser (or the system's handler).
    Url(String),
    /// A file in the editor, at a 0-based line / column from `#L12`,
    /// `#12` or `#12,3` (1-based in the link).
    File {
        uri: String,
        position: Option<Position>,
    },
}

pub fn link_target(target: &str) -> LinkTarget {
    if !target.starts_with("file:") {
        return LinkTarget::Url(target.to_string());
    }
    let (uri, fragment) = match target.split_once('#') {
        Some((uri, fragment)) => (uri, Some(fragment)),
        None => (target, None),
    };
    let position = fragment.and_then(|f| {
        let f = f.strip_prefix('L').unwrap_or(f);
        let (line, column) = match f.split_once([',', ':']) {
            Some((l, c)) => (l, Some(c.strip_prefix('C').unwrap_or(c))),
            None => (f, None),
        };
        let line: u32 = line.parse().ok()?;
        let column: u32 = column.and_then(|c| c.parse().ok()).unwrap_or(1);
        Some(Position::new(
            line.saturating_sub(1),
            column.saturating_sub(1),
        ))
    });
    LinkTarget::File {
        uri: uri.to_string(),
        position,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn range(l0: u32, c0: u32, l1: u32, c1: u32) -> Value {
        json!({"start": {"line": l0, "character": c0}, "end": {"line": l1, "character": c1}})
    }

    #[test]
    fn selection_ranges_follow_parents() {
        let chains = parse_selection_ranges(&json!([
            {"range": range(0, 4, 0, 5), "parent": {"range": range(0, 0, 0, 9),
                "parent": {"range": range(0, 0, 2, 0)}}},
            {"range": range(1, 0, 1, 1)},
            {"nope": 1}
        ]));
        assert_eq!(chains.len(), 3);
        assert_eq!(chains[0].len(), 3);
        assert_eq!(chains[0][1].end, Position::new(0, 9));
        assert_eq!(chains[1].len(), 1);
        assert!(chains[2].is_empty());
        assert!(parse_selection_ranges(&Value::Null).is_empty());
    }

    #[test]
    fn expand_picks_the_next_larger_range() {
        let chain = [4..5, 0..9, 0..20, 4..5];
        assert_eq!(expand_range(&chain, &(4..4)), Some(4..5));
        assert_eq!(expand_range(&chain, &(4..5)), Some(0..9));
        assert_eq!(expand_range(&chain, &(2..6)), Some(0..9));
        assert_eq!(expand_range(&chain, &(0..20)), None);
    }

    #[test]
    fn syntax_ranges_grow_from_the_caret() {
        let source = "fn main() {\n    let x = add(1, 22);\n}\n";
        let at = source.find("22").expect("22");
        let ranges = syntax_ranges(Language::Rust, source, at..at);
        let texts: Vec<&str> = ranges.iter().map(|r| &source[r.clone()]).collect();
        assert_eq!(texts[0], "22");
        assert!(texts.contains(&"1, 22"));
        assert!(texts.contains(&"(1, 22)"));
        assert!(texts.contains(&"add(1, 22)"));
        assert!(texts.contains(&"let x = add(1, 22);"));
        // Ordered innermost first and each contains the previous one.
        for pair in ranges.windows(2) {
            assert!(pair[1].start <= pair[0].start && pair[0].end <= pair[1].end);
        }
        assert_eq!(ranges.last().map(|r| r.start), Some(0));
        // A selection only grows from ranges containing it.
        let call = source.find("add").expect("add");
        let grown = syntax_ranges(Language::Rust, source, call..call + 10);
        assert!(grown.iter().all(|r| r.start <= call && call + 10 <= r.end));
        assert!(syntax_ranges(Language::PlainText, "abc", 0..0).is_empty());
    }

    #[test]
    fn linked_ranges_and_words() {
        let (ranges, pattern) = parse_linked_ranges(&json!({
            "ranges": [range(0, 1, 0, 4), range(0, 7, 0, 10)],
            "wordPattern": "[a-z]+"
        }))
        .expect("ranges");
        assert_eq!(ranges.len(), 2);
        let word = LinkedWord::new(pattern.as_deref());
        assert!(word.accepts("span") && word.accepts(""));
        assert!(!word.accepts("di v") && !word.accepts("Div"));
        let fallback = LinkedWord::new(Some("(unclosed"));
        assert!(fallback.accepts("my-tag") && fallback.accepts("Foo.Bar"));
        assert!(!fallback.accepts("div class") && !fallback.accepts("a>"));
        assert!(parse_linked_ranges(&json!({"ranges": [range(0, 1, 0, 4)]})).is_none());
        assert!(parse_linked_ranges(&Value::Null).is_none());
    }

    #[test]
    fn mirror_edits_copy_the_edit_into_the_other_ranges() {
        // "<div></div>": names at 1..4 and 7..10.
        let ranges = [1..4, 7..10];
        // Typing "x" at the end of the opening name.
        assert_eq!(
            linked_mirror_edits(&ranges, &(4..4), "x"),
            Some(vec![(11..11, "x".to_string())])
        );
        // Deleting the closing name's first char mirrors into the opening one.
        assert_eq!(
            linked_mirror_edits(&ranges, &(7..8), ""),
            Some(vec![(1..2, String::new())])
        );
        // Replacing the whole opening name.
        assert_eq!(
            linked_mirror_edits(&ranges, &(1..4), "span"),
            Some(vec![(8..11, "span".to_string())])
        );
        // Outside every range.
        assert_eq!(linked_mirror_edits(&ranges, &(5..5), "x"), None);
        assert_eq!(linked_mirror_edits(&[1..4, 7..9], &(4..4), "x"), None);
    }

    #[test]
    fn ranges_follow_edits_and_grow_at_their_ends() {
        let ranges = [1..4, 7..10];
        assert_eq!(transform_ranges(&ranges, &[(4..4, 1)]), vec![1..5, 8..11]);
        assert_eq!(
            transform_ranges(&ranges, &[(4..4, 1), (11..11, 1)]),
            vec![1..5, 8..12]
        );
        assert_eq!(transform_ranges(&ranges, &[(1..4, 0)]), vec![1..1, 4..7]);
        assert_eq!(transform_ranges(&ranges, &[(0..0, 2)]), vec![3..6, 9..12]);
    }

    #[test]
    fn document_links_and_targets() {
        let links = parse_document_links(&json!([
            {"range": range(3, 0, 3, 5), "target": "https://example.com"},
            {"range": range(1, 2, 1, 8), "data": {"x": 1}, "tooltip": "Open"},
            {"target": "no range"}
        ]));
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].range.start, Position::new(1, 2));
        assert_eq!(links[0].target, None);
        assert_eq!(links[0].tooltip.as_deref(), Some("Open"));
        assert_eq!(
            link_target("https://example.com/a#b"),
            LinkTarget::Url("https://example.com/a#b".into())
        );
        assert_eq!(
            link_target("file:///p/a.rs#L12"),
            LinkTarget::File {
                uri: "file:///p/a.rs".into(),
                position: Some(Position::new(11, 0))
            }
        );
        assert_eq!(
            link_target("file:///p/a.rs#3,5"),
            LinkTarget::File {
                uri: "file:///p/a.rs".into(),
                position: Some(Position::new(2, 4))
            }
        );
        assert_eq!(
            link_target("file:///p/README.md"),
            LinkTarget::File {
                uri: "file:///p/README.md".into(),
                position: None
            }
        );
    }
}
