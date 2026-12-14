//! A search query (plain, case-sensitive, whole-word or regex) compiled to
//! one [`regex::Regex`]: find in a buffer and find in files share it. Its
//! tests live with `ferrumeditor_core::find`, which re-exports it.

use std::ops::Range;

use regex::{Regex, RegexBuilder};

/// Most matches reported for one buffer, so a one-letter query in a huge
/// file stays responsive.
pub const MAX_MATCHES: usize = 100_000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SearchQuery {
    pub pattern: String,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum FindError {
    #[error("empty search")]
    Empty,
    #[error("invalid regex: {0}")]
    InvalidRegex(String),
    /// The host could not run the search (e.g. a remote host's connection
    /// dropped).
    #[error("search failed: {0}")]
    Host(String),
}

impl SearchQuery {
    pub fn plain(pattern: impl Into<String>) -> Self {
        Self {
            pattern: pattern.into(),
            ..Self::default()
        }
    }

    pub fn case_sensitive(mut self, on: bool) -> Self {
        self.case_sensitive = on;
        self
    }

    pub fn whole_word(mut self, on: bool) -> Self {
        self.whole_word = on;
        self
    }

    pub fn regex(mut self, on: bool) -> Self {
        self.regex = on;
        self
    }

    /// Compiles the query. Plain patterns are escaped; whole-word wraps the
    /// pattern in `\b` only on sides that start/end with a word character so
    /// `foo(` still matches.
    pub fn compile(&self) -> Result<CompiledQuery, FindError> {
        if self.pattern.is_empty() {
            return Err(FindError::Empty);
        }
        let body = if self.regex {
            self.pattern.clone()
        } else {
            regex::escape(&self.pattern)
        };
        let body = if self.whole_word {
            let starts_word = self.regex || self.pattern.chars().next().is_some_and(is_word_char);
            let ends_word = self.regex || self.pattern.chars().last().is_some_and(is_word_char);
            format!(
                "{}(?:{body}){}",
                if starts_word { r"\b" } else { "" },
                if ends_word { r"\b" } else { "" }
            )
        } else {
            body
        };
        let regex = RegexBuilder::new(&body)
            .case_insensitive(!self.case_sensitive)
            .multi_line(true)
            .size_limit(1 << 24)
            .build()
            .map_err(|error| FindError::InvalidRegex(error.to_string()))?;
        Ok(CompiledQuery {
            regex,
            is_regex: self.regex,
        })
    }
}

pub fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

#[derive(Debug, Clone)]
pub struct CompiledQuery {
    regex: Regex,
    is_regex: bool,
}

impl CompiledQuery {
    pub fn regex(&self) -> &Regex {
        &self.regex
    }

    /// Non-empty match ranges (byte offsets), capped at [`MAX_MATCHES`].
    pub fn find_all(&self, text: &str) -> Vec<Range<usize>> {
        self.regex
            .find_iter(text)
            .filter(|m| !m.range().is_empty())
            .take(MAX_MATCHES)
            .map(|m| m.range())
            .collect()
    }

    /// The replacement for the match at `range`: `$1`/`${name}` expand for
    /// regex queries, plain queries insert `replacement` literally.
    pub fn expand_replacement(&self, text: &str, range: Range<usize>, replacement: &str) -> String {
        if !self.is_regex {
            return replacement.to_string();
        }
        let Some(captures) = self.regex.captures_at(text, range.start) else {
            return replacement.to_string();
        };
        let mut out = String::new();
        captures.expand(&unescape_replacement(replacement), &mut out);
        out
    }

    /// Replaces every match; returns the new text and the replacement count.
    pub fn replace_all(&self, text: &str, replacement: &str) -> (String, usize) {
        let matches = self.find_all(text);
        let mut out = String::with_capacity(text.len());
        let mut last = 0;
        for range in &matches {
            out.push_str(&text[last..range.start]);
            out.push_str(&self.expand_replacement(text, range.clone(), replacement));
            last = range.end;
        }
        out.push_str(&text[last..]);
        (out, matches.len())
    }
}

/// `\n` and `\t` in a regex replacement mean newline / tab, like most editors.
fn unescape_replacement(replacement: &str) -> String {
    let mut out = String::with_capacity(replacement.len());
    let mut chars = replacement.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}
