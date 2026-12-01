//! Links in terminal output: `http(s)://` and `file://` URLs in a line,
//! underlined by `paint`, opened with ⌘-click and offered first in the
//! right-click menu ("Copy link", "Open link").

/// The URLs in `line` as (first column, end column, url); columns count
/// characters, one cell each.
#[must_use]
pub(crate) fn links(line: &str) -> Vec<(usize, usize, String)> {
    let chars: Vec<char> = line.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let rest: String = chars[i..chars.len().min(i + 8)].iter().collect();
        let scheme = ["https://", "http://", "file://"]
            .into_iter()
            .find(|s| rest.starts_with(s));
        let Some(scheme) = scheme else {
            i += 1;
            continue;
        };
        let mut end = i + scheme.len();
        while end < chars.len() && is_url_char(chars[end]) {
            end += 1;
        }
        // Trailing punctuation belongs to the sentence, and a `)` only to
        // the URL when it opened one.
        while end > i + scheme.len() {
            let last = chars[end - 1];
            let opened = chars[i..end - 1].iter().filter(|c| **c == '(').count();
            let closed = chars[i..end - 1].iter().filter(|c| **c == ')').count();
            if ".,;:!?'\"]}>".contains(last) || (last == ')' && closed >= opened) {
                end -= 1;
            } else {
                break;
            }
        }
        if end > i + scheme.len() {
            out.push((i, end, chars[i..end].iter().collect()));
        }
        i = end.max(i + 1);
    }
    out
}

fn is_url_char(c: char) -> bool {
    !c.is_whitespace() && !matches!(c, '<' | '>' | '"' | '`' | '|' | '\u{0}')
}

/// The URL covering column `col` of `line`.
#[must_use]
pub(crate) fn link_at(line: &str, col: usize) -> Option<String> {
    links(line)
        .into_iter()
        .find(|(from, to, _)| (*from..*to).contains(&col))
        .map(|(.., url)| url)
}

/// Opens `url` in the default browser (or the app for `file://`).
pub(crate) fn open(url: &str) {
    let program = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    if let Err(error) = std::process::Command::new(program).arg(url).spawn() {
        tracing::warn!(%error, url, "could not open the link");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_urls_without_trailing_punctuation() {
        let line = "see https://tryferrum.dev/download, or (http://x.io/a_(b)).";
        let found: Vec<String> = links(line).into_iter().map(|(.., u)| u).collect();
        assert_eq!(
            found,
            ["https://tryferrum.dev/download", "http://x.io/a_(b)"]
        );
        assert_eq!(
            link_at(line, 4).as_deref(),
            Some("https://tryferrum.dev/download")
        );
        assert_eq!(link_at(line, 0), None);
        assert!(links("no links, just http:// alone").is_empty());
    }
}
