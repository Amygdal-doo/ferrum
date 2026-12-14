//! JSON with comments and trailing commas (`devcontainer.json` is JSONC),
//! reduced to plain JSON for `serde_json`. Strings are copied untouched,
//! so `"//"` inside a value stays.

/// Removes `//` and `/* */` comments and trailing commas (a comma whose
/// next significant character closes an object or array). Comments become
/// spaces or newlines, so `serde_json` error positions still match.
pub fn strip(source: &str) -> String {
    let chars: Vec<char> = source.chars().collect();
    let mut out = String::with_capacity(source.len());
    // Index in `out` of a comma that may turn out to be trailing.
    let mut pending_comma: Option<usize> = None;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '"' => {
                pending_comma = None;
                out.push(c);
                i += 1;
                while i < chars.len() {
                    let s = chars[i];
                    out.push(s);
                    i += 1;
                    if s == '\\' {
                        if let Some(&escaped) = chars.get(i) {
                            out.push(escaped);
                            i += 1;
                        }
                    } else if s == '"' {
                        break;
                    }
                }
                continue;
            }
            '/' if chars.get(i + 1) == Some(&'/') => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            '/' if chars.get(i + 1) == Some(&'*') => {
                i += 2;
                while i < chars.len() && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                    out.push(if chars[i] == '\n' { '\n' } else { ' ' });
                    i += 1;
                }
                i += 2;
                continue;
            }
            ',' => {
                pending_comma = Some(out.len());
                out.push(c);
            }
            '}' | ']' => {
                if let Some(at) = pending_comma.take() {
                    out.replace_range(at..=at, " ");
                }
                out.push(c);
            }
            c if c.is_whitespace() => out.push(c),
            _ => {
                pending_comma = None;
                out.push(c);
            }
        }
        i += 1;
    }
    out
}

/// Parses JSONC into a value.
pub fn parse(source: &str) -> Result<serde_json::Value, String> {
    serde_json::from_str(&strip(source)).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn comments_and_trailing_commas_go_strings_stay() {
        let text = r#"{
            // a line comment
            "image": "mcr.microsoft.com/devcontainers/base", /* inline */
            "url": "http://example.com//x", // the // in the string stays
            "quote": "a \" /* not a comment */ b",
            "list": [1, 2, /* three */ 3,],
            "nested": { "a": 1, },
        }"#;
        assert_eq!(
            parse(text).expect("parse"),
            json!({
                "image": "mcr.microsoft.com/devcontainers/base",
                "url": "http://example.com//x",
                "quote": "a \" /* not a comment */ b",
                "list": [1, 2, 3],
                "nested": { "a": 1 },
            })
        );
    }

    #[test]
    fn a_comma_followed_by_a_comment_then_a_bracket_is_trailing() {
        assert_eq!(parse("[1, // last\n]").expect("parse"), json!([1]));
        assert!(parse("{\"a\": }").is_err());
    }
}
