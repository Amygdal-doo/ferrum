//! Find / replace in a single text: plain, case-sensitive, whole-word and
//! regex queries compiled to one [`regex::Regex`]. The query itself lives in
//! `ferrumeditor_host::query` (find in files runs on the project's host).

use std::ops::Range;

pub use ferrumeditor_host::query::{
    CompiledQuery, FindError, MAX_MATCHES, SearchQuery, is_word_char,
};

/// Index of the first match at or after `offset` (wrapping to 0).
pub fn next_match_index(matches: &[Range<usize>], offset: usize) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    let index = matches.partition_point(|m| m.start < offset);
    Some(if index == matches.len() { 0 } else { index })
}

/// Index of the last match that starts before `offset` (wrapping to the end).
pub fn previous_match_index(matches: &[Range<usize>], offset: usize) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    let index = matches.partition_point(|m| m.start < offset);
    Some(if index == 0 {
        matches.len() - 1
    } else {
        index - 1
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(query: SearchQuery, text: &str) -> Vec<Range<usize>> {
        query.compile().expect("compiles").find_all(text)
    }

    #[test]
    fn plain_search_is_case_insensitive_by_default() {
        assert_eq!(
            find(SearchQuery::plain("foo"), "Foo foo FOO"),
            vec![0..3, 4..7, 8..11]
        );
    }

    #[test]
    fn case_sensitive_search() {
        assert_eq!(
            find(
                SearchQuery::plain("foo").case_sensitive(true),
                "Foo foo FOO"
            ),
            vec![4..7]
        );
    }

    #[test]
    fn plain_search_escapes_regex_metacharacters() {
        assert_eq!(find(SearchQuery::plain("a.b"), "axb a.b"), vec![4..7]);
        assert_eq!(find(SearchQuery::plain("(x)"), "f(x)"), vec![1..4]);
    }

    #[test]
    fn whole_word() {
        let q = SearchQuery::plain("cat").whole_word(true);
        assert_eq!(find(q, "cat concat cat_x cat."), vec![0..3, 17..20]);
    }

    #[test]
    fn whole_word_with_symbol_edges() {
        let q = SearchQuery::plain("foo(").whole_word(true);
        assert_eq!(find(q, "foo( xfoo("), vec![0..4]);
    }

    #[test]
    fn regex_search_and_invalid_regex() {
        let q = SearchQuery::plain(r"\d+").regex(true);
        assert_eq!(find(q, "a1 b22 c333"), vec![1..2, 4..6, 8..11]);
        assert!(matches!(
            SearchQuery::plain("(").regex(true).compile(),
            Err(FindError::InvalidRegex(_))
        ));
        assert_eq!(
            SearchQuery::plain("").compile().err(),
            Some(FindError::Empty)
        );
    }

    #[test]
    fn regex_anchors_are_per_line() {
        let q = SearchQuery::plain("^x").regex(true);
        assert_eq!(find(q, "x\nyx\nx"), vec![0..1, 5..6]);
    }

    #[test]
    fn empty_regex_matches_are_skipped() {
        let q = SearchQuery::plain("a*").regex(true);
        assert_eq!(find(q, "baab"), vec![1..3]);
    }

    #[test]
    fn replace_all_plain_is_literal() {
        let compiled = SearchQuery::plain("a").compile().expect("compiles");
        assert_eq!(
            compiled.replace_all("banana", "$1"),
            ("b$1n$1n$1".to_string(), 3)
        );
    }

    #[test]
    fn replace_all_regex_expands_groups() {
        let compiled = SearchQuery::plain(r"(\w+)@(\w+)")
            .regex(true)
            .compile()
            .expect("compiles");
        assert_eq!(
            compiled.replace_all("me@home you@work", "$2:$1"),
            ("home:me work:you".to_string(), 2)
        );
        let named = SearchQuery::plain(r"(?P<n>\d)")
            .regex(true)
            .compile()
            .expect("compiles");
        assert_eq!(named.replace_all("a1", "<${n}>").0, "a<1>");
    }

    #[test]
    fn regex_replacement_supports_newline_escape() {
        let compiled = SearchQuery::plain(",")
            .regex(true)
            .compile()
            .expect("compiles");
        assert_eq!(compiled.replace_all("a,b", r"\n").0, "a\nb");
    }

    #[test]
    fn expand_single_replacement() {
        let compiled = SearchQuery::plain(r"(\d)")
            .regex(true)
            .compile()
            .expect("compiles");
        let text = "x1 y2";
        let matches = compiled.find_all(text);
        assert_eq!(
            compiled.expand_replacement(text, matches[1].clone(), "[$1]"),
            "[2]"
        );
    }

    #[test]
    fn next_and_previous_match_wrap() {
        let matches = vec![2..3, 5..6, 9..10];
        assert_eq!(next_match_index(&matches, 0), Some(0));
        assert_eq!(next_match_index(&matches, 3), Some(1));
        assert_eq!(next_match_index(&matches, 10), Some(0));
        assert_eq!(previous_match_index(&matches, 5), Some(0));
        assert_eq!(previous_match_index(&matches, 2), Some(2));
        assert_eq!(next_match_index(&[], 0), None);
    }
}
