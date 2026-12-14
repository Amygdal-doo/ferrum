//! HTML output shown as text: tags dropped, scripts and styles removed,
//! block ends and `<br>` as newlines, table cells separated by tabs, and
//! the common entities decoded.

/// The readable text of an HTML fragment.
pub fn html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(lt) = rest.find('<') {
        out.push_str(&text_node(&rest[..lt]));
        let after = &rest[lt + 1..];
        let Some(gt) = after.find('>') else {
            out.push_str(&decode_entities(&rest[lt..]));
            rest = "";
            break;
        };
        let tag = after[..gt].trim();
        let name = tag
            .trim_start_matches('/')
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        rest = &after[gt + 1..];
        if !tag.starts_with('/') && (name == "script" || name == "style") {
            let close = format!("</{name}");
            rest = match rest.to_ascii_lowercase().find(&close) {
                Some(end) => rest[end..].find('>').map_or("", |gt| &rest[end + gt + 1..]),
                None => "",
            };
            continue;
        }
        match (tag.starts_with('/'), name.as_str()) {
            (_, "br")
            | (
                true,
                "p" | "div" | "tr" | "li" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "table"
                | "pre",
            ) => {
                if !out.ends_with('\n') {
                    out.push('\n');
                }
            }
            (true, "td" | "th") => out.push('\t'),
            _ => {}
        }
    }
    out.push_str(&text_node(rest));
    tidy(&out)
}

/// Text between tags: whitespace runs are one space (as HTML shows them),
/// entities decoded.
fn text_node(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = decode_entities(&collapsed);
    if text.starts_with(char::is_whitespace) && !collapsed.is_empty() {
        out.insert(0, ' ');
    }
    if text.ends_with(char::is_whitespace) && !text.trim().is_empty() {
        out.push(' ');
    }
    out
}

/// Leading spaces and trailing tabs and spaces off each line, no runs of blank lines, no
/// blank lines at the ends.
fn tidy(text: &str) -> String {
    let mut lines: Vec<&str> = Vec::new();
    for line in text.lines() {
        let line = line.trim_start_matches(' ').trim_end_matches([' ', '\t']);
        let blank = line.trim().is_empty();
        if blank && lines.last().is_none_or(|l| l.trim().is_empty()) {
            continue;
        }
        lines.push(if blank { "" } else { line });
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let decoded = after.find(';').filter(|&semi| semi <= 10).and_then(|semi| {
            let entity = &after[..semi];
            let c = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                _ => entity
                    .strip_prefix("#x")
                    .or_else(|| entity.strip_prefix("#X"))
                    .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                    .or_else(|| entity.strip_prefix('#').and_then(|d| d.parse().ok()))
                    .and_then(char::from_u32),
            };
            c.map(|c| (c, semi))
        });
        match decoded {
            Some((c, semi)) => {
                out.push(c);
                rest = &after[semi + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_tags_and_keeps_table_shape() {
        let html = "<style>.x{color:red}</style><table><tr><th>a</th><th>b</th></tr>\n<tr><td>1</td><td>2 &amp; 3</td></tr></table>";
        assert_eq!(html_to_text(html), "a\tb\n1\t2 & 3");
    }

    #[test]
    fn drops_scripts_and_decodes_entities() {
        let html = "<p>Hi&nbsp;<b>there</b> &#x263A; &#65;</p><script>alert('<p>')</script><br>end &unknown;";
        assert_eq!(html_to_text(html), "Hi there \u{263a} A\nend &unknown;");
    }
}
