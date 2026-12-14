//! Code-aware tokens: identifiers lower-cased, plus their `snake_case` and
//! `camelCase` parts, with plurals folded (`breakpoints` → `breakpoint`).
//! Documents and queries go through the same function.

/// Tokens of `text`, in order (repeats kept: they are term frequencies).
pub fn tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    for c in text.chars().chain(std::iter::once(' ')) {
        if c.is_alphanumeric() || c == '_' {
            word.push(c);
        } else if !word.is_empty() {
            push_word(&word, &mut out);
            word.clear();
        }
    }
    out
}

fn push_word(word: &str, out: &mut Vec<String>) {
    let trimmed = word.trim_matches('_');
    if trimmed.chars().count() < 2 || trimmed.len() > 64 {
        return;
    }
    let parts = split_parts(trimmed);
    let whole = normalize(trimmed);
    if let Some(whole) = &whole {
        out.push(whole.clone());
    }
    if parts.len() > 1 {
        for part in parts {
            if let Some(part) = normalize(&part)
                && Some(&part) != whole.as_ref()
            {
                out.push(part);
            }
        }
    }
}

/// `parseHTTPRequest_v2` → `parse`, `HTTP`, `Request`, `v2`.
fn split_parts(word: &str) -> Vec<String> {
    let mut parts = Vec::new();
    for piece in word.split('_').filter(|p| !p.is_empty()) {
        let chars: Vec<char> = piece.chars().collect();
        let mut current = String::new();
        for (i, &c) in chars.iter().enumerate() {
            let prev = i.checked_sub(1).map(|j| chars[j]);
            let next = chars.get(i + 1).copied();
            let boundary = match prev {
                Some(p) if c.is_uppercase() => {
                    p.is_lowercase()
                        || p.is_ascii_digit()
                        || (p.is_uppercase() && next.is_some_and(char::is_lowercase))
                }
                _ => false,
            };
            if boundary && !current.is_empty() {
                parts.push(std::mem::take(&mut current));
            }
            current.push(c);
        }
        if !current.is_empty() {
            parts.push(current);
        }
    }
    parts
}

/// Lower case, plural folded; `None` for short or numeric tokens.
fn normalize(word: &str) -> Option<String> {
    let lower = word.to_lowercase();
    if lower.chars().count() < 2 || lower.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(stem(lower))
}

fn stem(word: String) -> String {
    let n = word.len();
    if n > 4 && word.ends_with("ies") {
        return format!("{}y", &word[..n - 3]);
    }
    if n > 3
        && word.ends_with('s')
        && !word.ends_with("ss")
        && !word.ends_with("us")
        && !word.ends_with("is")
    {
        return word[..n - 1].to_string();
    }
    word
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_identifiers_and_folds_plurals() {
        assert_eq!(
            tokens("fn set_breakpoints(&mut self)"),
            ["fn", "set_breakpoint", "set", "breakpoint", "mut", "self"]
        );
        assert_eq!(
            tokens("parseHTTPRequest"),
            ["parsehttprequest", "parse", "http", "request"]
        );
        assert_eq!(tokens("x = 42 + y_1"), ["y_1"]);
        assert_eq!(tokens("Libraries class"), ["library", "class"]);
        assert_eq!(tokens("status"), ["status"]);
    }
}
