//! nbformat's "multiline string": either one string or a list of lines
//! (each ending in `\n` but the last). Which one a file used is remembered,
//! and an unchanged value keeps its exact lines, so it writes back the same.

use crate::json::Json;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultilineString {
    /// The pieces as read (or as split after an edit). In string form, one
    /// piece.
    lines: Vec<String>,
    as_list: bool,
}

impl Default for MultilineString {
    fn default() -> Self {
        Self::new("")
    }
}

impl MultilineString {
    /// A value written as a list of lines, as nbformat writes new ones.
    pub fn new(text: &str) -> Self {
        Self {
            lines: split_lines(text),
            as_list: true,
        }
    }

    /// A value written as one string.
    pub fn single(text: &str) -> Self {
        Self {
            lines: vec![text.to_string()],
            as_list: false,
        }
    }

    /// Reads a string or a list of strings; anything else is `None`.
    pub fn from_json(value: &Json) -> Option<Self> {
        match value {
            Json::String(s) => Some(Self::single(s)),
            Json::Array(items) => {
                let lines = items
                    .iter()
                    .map(|item| item.as_str().map(str::to_string))
                    .collect::<Option<Vec<_>>>()?;
                Some(Self {
                    lines,
                    as_list: true,
                })
            }
            _ => None,
        }
    }

    pub fn to_json(&self) -> Json {
        if self.as_list {
            Json::Array(self.lines.iter().map(|l| Json::from(l.as_str())).collect())
        } else {
            Json::String(self.text())
        }
    }

    /// The whole text.
    pub fn text(&self) -> String {
        self.lines.concat()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.iter().all(String::is_empty)
    }

    /// Whether the file wrote this as a list of lines.
    pub fn is_list(&self) -> bool {
        self.as_list
    }

    /// Replaces the text, keeping the string-or-list form. Does nothing when
    /// the text is unchanged, so the original lines are kept.
    pub fn set_text(&mut self, text: &str) {
        if self.text() == text {
            return;
        }
        self.lines = if self.as_list {
            split_lines(text)
        } else {
            vec![text.to_string()]
        };
    }

    /// Appends text (stream output arriving in pieces).
    pub fn push_str(&mut self, more: &str) {
        let text = self.text() + more;
        self.set_text(&text);
    }
}

/// Splits after each `\n`, keeping it (`"a\nb"` → `["a\n", "b"]`).
pub fn split_lines(text: &str) -> Vec<String> {
    text.split_inclusive('\n').map(str::to_string).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_keeping_newlines() {
        assert_eq!(split_lines("a\nb\n"), vec!["a\n", "b\n"]);
        assert_eq!(split_lines("a\n\nb"), vec!["a\n", "\n", "b"]);
        assert!(split_lines("").is_empty());
    }

    #[test]
    fn keeps_form_and_odd_splits_until_edited() {
        let odd = Json::Array(vec!["a\nb".into(), "c".into()]);
        let mut value = MultilineString::from_json(&odd).expect("list");
        assert_eq!(value.text(), "a\nbc");
        assert_eq!(value.to_json(), odd);
        value.set_text("a\nbc");
        assert_eq!(value.to_json(), odd);
        value.set_text("x\ny");
        assert_eq!(value.to_json(), Json::Array(vec!["x\n".into(), "y".into()]));

        let mut single = MultilineString::from_json(&Json::from("p\nq")).expect("string");
        single.push_str("\nr");
        assert_eq!(single.to_json(), Json::from("p\nq\nr"));
    }
}
