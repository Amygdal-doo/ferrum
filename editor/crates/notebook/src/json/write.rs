//! Writing a [`Json`] tree in a given [`Style`].

use std::fmt::Write as _;

use super::{Json, Style};

/// Writes `value` laid out as `style` says, including its prefix and suffix.
pub fn write(value: &Json, style: &Style) -> String {
    let mut out = String::with_capacity(4096);
    out.push_str(&style.prefix);
    write_value(&mut out, value, style, 0);
    out.push_str(&style.suffix);
    out
}

fn write_value(out: &mut String, value: &Json, style: &Style, depth: usize) {
    match value {
        Json::Null => out.push_str("null"),
        Json::Bool(true) => out.push_str("true"),
        Json::Bool(false) => out.push_str("false"),
        Json::Number(n) => out.push_str(n.as_str()),
        Json::String(s) => write_string(out, s, style.ascii_only),
        Json::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                separator(out, style, depth + 1, i == 0);
                write_value(out, item, style, depth + 1);
            }
            close(out, style, depth);
            out.push(']');
        }
        Json::Object(object) => {
            if object.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push('{');
            for (i, (key, item)) in object.iter().enumerate() {
                separator(out, style, depth + 1, i == 0);
                write_string(out, key, style.ascii_only);
                out.push_str(&style.key_separator);
                write_value(out, item, style, depth + 1);
            }
            close(out, style, depth);
            out.push('}');
        }
    }
}

/// What goes before an item: a newline and indent, and a comma unless it is
/// the first item.
fn separator(out: &mut String, style: &Style, depth: usize, first: bool) {
    match &style.indent {
        Some(indent) => {
            if !first {
                out.push(',');
            }
            out.push_str(&style.newline);
            for _ in 0..depth {
                out.push_str(indent);
            }
        }
        None => {
            if !first {
                out.push_str(&style.item_separator);
            }
        }
    }
}

fn close(out: &mut String, style: &Style, depth: usize) {
    if let Some(indent) = &style.indent {
        out.push_str(&style.newline);
        for _ in 0..depth {
            out.push_str(indent);
        }
    }
}

/// Escapes like Python's `json.dumps` and JavaScript's `JSON.stringify`:
/// `"`, `\`, and control characters (named where JSON has a name, else
/// `\u00xx`); with `ascii_only`, every non-ASCII character as `\uxxxx`.
fn write_string(out: &mut String, s: &str, ascii_only: bool) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c if ascii_only && !c.is_ascii() => {
                let mut units = [0u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    let _ = write!(out, "\\u{unit:04x}");
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}
