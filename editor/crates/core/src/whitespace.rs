//! `render_whitespace`: which spaces and tabs of a line are drawn as
//! marks (a dot per space, an arrow per tab), as VS Code's
//! `editor.renderWhitespace` does.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RenderWhitespace {
    /// No marks.
    #[default]
    None,
    /// Every space and tab except single spaces between words: leading
    /// and trailing whitespace, runs of two or more spaces, and tabs.
    Boundary,
    /// Every space and tab.
    All,
}

impl RenderWhitespace {
    /// The `config.toml` spelling.
    pub fn id(self) -> &'static str {
        match self {
            RenderWhitespace::None => "none",
            RenderWhitespace::Boundary => "boundary",
            RenderWhitespace::All => "all",
        }
    }
}

/// One whitespace character to mark: its byte column in the line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mark {
    pub column: usize,
    pub tab: bool,
}

/// The marks of `line` (without its line break) for `mode`.
pub fn marks(line: &str, mode: RenderWhitespace) -> Vec<Mark> {
    if mode == RenderWhitespace::None {
        return Vec::new();
    }
    let line = line.trim_end_matches(['\n', '\r']);
    let bytes = line.as_bytes();
    let is_ws = |b: u8| b == b' ' || b == b'\t';
    let leading = bytes.iter().take_while(|b| is_ws(**b)).count();
    let trailing = bytes.len() - bytes.iter().rev().take_while(|b| is_ws(**b)).count();
    let mut out = Vec::new();
    for (column, &byte) in bytes.iter().enumerate() {
        if !is_ws(byte) {
            continue;
        }
        let tab = byte == b'\t';
        let shown = match mode {
            RenderWhitespace::All => true,
            RenderWhitespace::Boundary => {
                tab || column < leading
                    || column >= trailing
                    || bytes.get(column + 1).is_some_and(|b| is_ws(*b))
                    || column.checked_sub(1).is_some_and(|i| is_ws(bytes[i]))
            }
            RenderWhitespace::None => false,
        };
        if shown {
            out.push(Mark { column, tab });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn columns(line: &str, mode: RenderWhitespace) -> Vec<usize> {
        marks(line, mode).into_iter().map(|m| m.column).collect()
    }

    #[test]
    fn none_marks_nothing() {
        assert!(marks("  a  b ", RenderWhitespace::None).is_empty());
    }

    #[test]
    fn all_marks_every_space_and_tab() {
        assert_eq!(columns(" a b\t", RenderWhitespace::All), vec![0, 2, 4]);
        assert!(marks(" a b\t", RenderWhitespace::All)[2].tab);
    }

    #[test]
    fn boundary_skips_single_spaces_between_words() {
        // Leading, double, trailing and tab whitespace; not `a b`.
        let line = "  let a = b;\tx  y ";
        assert_eq!(
            columns(line, RenderWhitespace::Boundary),
            vec![0, 1, 12, 14, 15, 17]
        );
        assert!(columns("a b c", RenderWhitespace::Boundary).is_empty());
        assert_eq!(
            columns("a b\n", RenderWhitespace::Boundary),
            Vec::<usize>::new()
        );
        assert_eq!(
            columns("    ", RenderWhitespace::Boundary),
            vec![0, 1, 2, 3]
        );
    }

    #[test]
    fn parses_from_toml() {
        #[derive(serde::Deserialize)]
        struct T {
            w: RenderWhitespace,
        }
        let t: T = toml::from_str("w = \"boundary\"").expect("valid");
        assert_eq!(t.w, RenderWhitespace::Boundary);
        assert!(toml::from_str::<T>("w = \"selection\"").is_err());
        assert_eq!(RenderWhitespace::All.id(), "all");
    }
}
