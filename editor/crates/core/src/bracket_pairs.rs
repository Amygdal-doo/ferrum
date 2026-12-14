//! Bracket pair colourisation: every `()`, `[]` and `{}` outside strings
//! and comments (told apart by the tree-sitter spans), with its nesting
//! depth and its partner. The editor colours brackets by depth in a cycle
//! of [`COLOR_COUNT`] theme tokens and draws the guide of the pair around
//! the caret in that pair's colour.

use crate::highlight::HighlightSpan;

/// Colours in the cycle (`bracket_1` … `bracket_3` in the theme).
pub const COLOR_COUNT: usize = 3;

/// UI theme token of the colour for `depth`.
pub fn color_token(depth: usize) -> &'static str {
    ["bracket_1", "bracket_2", "bracket_3"][depth % COLOR_COUNT]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bracket {
    /// Byte offset of the bracket.
    pub offset: usize,
    /// Nesting depth, 0 for the outermost pair.
    pub depth: usize,
    pub open: bool,
    /// Index of the partner in the list; `None` for an unmatched bracket.
    pub partner: Option<usize>,
}

/// Highlight names whose text is not code: brackets in them don't count.
fn is_opaque(name: &str) -> bool {
    name.starts_with("string")
        || name.starts_with("comment")
        || matches!(name, "character" | "escape" | "markup.raw" | "text.literal")
}

fn kind(byte: u8) -> Option<(u8, bool)> {
    match byte {
        b'(' => Some((b'(', true)),
        b')' => Some((b'(', false)),
        b'[' => Some((b'[', true)),
        b']' => Some((b'[', false)),
        b'{' => Some((b'{', true)),
        b'}' => Some((b'{', false)),
        _ => None,
    }
}

/// Every bracket of `text` in order, skipping those inside string and
/// comment `spans` (sorted, non-overlapping, as [`crate::highlight`] makes
/// them). A closer that doesn't match the innermost open bracket is left
/// unmatched and does not close it.
pub fn bracket_pairs(text: &str, spans: &[HighlightSpan]) -> Vec<Bracket> {
    let mut out: Vec<Bracket> = Vec::new();
    let mut stack: Vec<(usize, u8)> = Vec::new();
    let mut span = 0;
    for (offset, byte) in text.bytes().enumerate() {
        let Some((family, open)) = kind(byte) else {
            continue;
        };
        while spans.get(span).is_some_and(|s| s.range.end <= offset) {
            span += 1;
        }
        if spans
            .get(span)
            .is_some_and(|s| s.range.start <= offset && is_opaque(s.name()))
        {
            continue;
        }
        let index = out.len();
        if open {
            out.push(Bracket {
                offset,
                depth: stack.len(),
                open: true,
                partner: None,
            });
            stack.push((index, family));
        } else if stack.last().is_some_and(|(_, f)| *f == family) {
            let (opener, _) = stack.pop().unwrap_or_default();
            out[opener].partner = Some(index);
            out.push(Bracket {
                offset,
                depth: stack.len(),
                open: false,
                partner: Some(opener),
            });
        } else {
            out.push(Bracket {
                offset,
                depth: 0,
                open: false,
                partner: None,
            });
        }
    }
    out
}

/// The innermost matched pair around `offset` (opener before it, closer at
/// or after it), as indices `(opener, closer)`.
pub fn enclosing_pair(brackets: &[Bracket], offset: usize) -> Option<(usize, usize)> {
    let mut index = brackets.partition_point(|b| b.offset < offset);
    while index > 0 {
        index -= 1;
        let bracket = brackets[index];
        match (bracket.open, bracket.partner) {
            (true, Some(closer)) if brackets[closer].offset >= offset => {
                return Some((index, closer));
            }
            // A closed pair before `offset`: skip to its opener.
            (false, Some(opener)) => index = opener,
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::highlight::{HIGHLIGHT_NAMES, highlight};
    use crate::language::Language;

    fn span(range: std::ops::Range<usize>, name: &str) -> HighlightSpan {
        HighlightSpan {
            range,
            kind: HIGHLIGHT_NAMES
                .iter()
                .position(|n| *n == name)
                .expect("known name"),
        }
    }

    /// (char, depth, matched) for each bracket.
    fn summary(text: &str, brackets: &[Bracket]) -> Vec<(char, usize, bool)> {
        brackets
            .iter()
            .map(|b| {
                (
                    text.as_bytes()[b.offset] as char,
                    b.depth,
                    b.partner.is_some(),
                )
            })
            .collect()
    }

    #[test]
    fn nested_brackets_get_depths_and_partners() {
        let text = "f(a[b{c}], (d))";
        let brackets = bracket_pairs(text, &[]);
        assert_eq!(
            summary(text, &brackets),
            vec![
                ('(', 0, true),
                ('[', 1, true),
                ('{', 2, true),
                ('}', 2, true),
                (']', 1, true),
                ('(', 1, true),
                (')', 1, true),
                (')', 0, true),
            ]
        );
        assert_eq!(brackets[0].partner, Some(7));
        assert_eq!(brackets[7].partner, Some(0));
        assert_eq!(color_token(0), "bracket_1");
        assert_eq!(color_token(2), "bracket_3");
        assert_eq!(color_token(3), "bracket_1");
    }

    #[test]
    fn mismatched_and_unclosed_brackets_stay_unmatched() {
        let text = "(]){";
        let brackets = bracket_pairs(text, &[]);
        assert_eq!(
            summary(text, &brackets),
            vec![
                ('(', 0, true),
                (']', 0, false),
                (')', 0, true),
                ('{', 0, false)
            ]
        );
    }

    #[test]
    fn strings_and_comments_are_skipped() {
        let text = "f(\"(\", x) // )";
        let spans = [span(2..5, "string"), span(10..14, "comment")];
        let brackets = bracket_pairs(text, &spans);
        assert_eq!(
            summary(text, &brackets),
            vec![('(', 0, true), (')', 0, true)]
        );
        assert_eq!(brackets[1].offset, 8);
    }

    #[test]
    fn real_rust_spans_hide_brackets_in_strings_and_comments() {
        let text = "fn main() {\n    let s = \"(]\"; // {\n    call(s);\n}\n";
        let spans = highlight(Language::Rust, text, None);
        let brackets = bracket_pairs(text, &spans);
        assert!(brackets.iter().all(|b| b.partner.is_some()), "{brackets:?}");
        assert_eq!(
            summary(text, &brackets),
            vec![
                ('(', 0, true),
                (')', 0, true),
                ('{', 0, true),
                ('(', 1, true),
                (')', 1, true),
                ('}', 0, true),
            ]
        );
    }

    #[test]
    fn enclosing_pair_is_the_innermost_around_the_offset() {
        let text = "a(b[c]d)e";
        let brackets = bracket_pairs(text, &[]);
        // Inside `[c]`.
        assert_eq!(enclosing_pair(&brackets, 4), Some((1, 2)));
        // After `[c]` but inside `(…)`: the closed pair is skipped.
        assert_eq!(enclosing_pair(&brackets, 6), Some((0, 3)));
        // Right before the closer still counts as inside.
        assert_eq!(enclosing_pair(&brackets, 7), Some((0, 3)));
        assert_eq!(enclosing_pair(&brackets, 0), None);
        assert_eq!(enclosing_pair(&brackets, 9), None);
        // The parent of a pair: look around its opener.
        assert_eq!(enclosing_pair(&brackets, brackets[1].offset), Some((0, 3)));
    }
}
