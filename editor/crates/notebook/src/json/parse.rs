//! Parsing JSON text into a [`Json`] tree and the [`Style`] it was written in.

use super::{Json, Number, Object, Style};

/// JSON that could not be parsed, with the byte offset where it went wrong.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid JSON at byte {offset}: {message}")]
pub struct JsonError {
    pub offset: usize,
    pub message: &'static str,
}

/// Parses a JSON document and works out how it was laid out.
pub fn parse(text: &str) -> Result<(Json, Style), JsonError> {
    let mut parser = Parser {
        text,
        bytes: text.as_bytes(),
        pos: 0,
        raw_non_ascii: false,
        escaped_non_ascii: false,
        key_separator: None,
        item_separator: None,
    };
    let start = parser.skip_whitespace_and_bom();
    let value = parser.value()?;
    let end = parser.pos;
    parser.skip_whitespace();
    if parser.pos != parser.bytes.len() {
        return Err(parser.error("trailing characters after the value"));
    }

    let indent = detect_indent(&text[start..end]);
    let newline = if text[start..end].contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let style = Style {
        item_separator: match &indent {
            Some(_) => ",".into(),
            None => parser.item_separator.unwrap_or_else(|| ",".into()),
        },
        indent,
        newline: newline.into(),
        key_separator: parser.key_separator.unwrap_or_else(|| ": ".into()),
        ascii_only: parser.escaped_non_ascii && !parser.raw_non_ascii,
        prefix: text[..start].to_string(),
        suffix: text[end..].to_string(),
    };
    Ok((value, style))
}

/// The indent unit: the whitespace after the first newline of a container
/// that is not empty. `None` when the value is on one line.
fn detect_indent(value_text: &str) -> Option<String> {
    let open = value_text.find(['{', '['])?;
    let rest = &value_text[open + 1..];
    let rest = rest
        .strip_prefix("\r\n")
        .or_else(|| rest.strip_prefix('\n'))?;
    let width = rest
        .find(|c: char| c != ' ' && c != '\t')
        .unwrap_or(rest.len());
    Some(rest[..width].to_string())
}

struct Parser<'a> {
    text: &'a str,
    bytes: &'a [u8],
    pos: usize,
    raw_non_ascii: bool,
    escaped_non_ascii: bool,
    key_separator: Option<String>,
    item_separator: Option<String>,
}

impl Parser<'_> {
    fn error(&self, message: &'static str) -> JsonError {
        JsonError {
            offset: self.pos,
            message,
        }
    }

    fn skip_whitespace_and_bom(&mut self) -> usize {
        if self.text.starts_with('\u{feff}') {
            self.pos = '\u{feff}'.len_utf8();
        }
        self.skip_whitespace();
        self.pos
    }

    fn skip_whitespace(&mut self) -> &str {
        let start = self.pos;
        while let Some(b' ' | b'\t' | b'\n' | b'\r') = self.bytes.get(self.pos) {
            self.pos += 1;
        }
        &self.text[start..self.pos]
    }

    fn expect(&mut self, byte: u8, message: &'static str) -> Result<(), JsonError> {
        if self.bytes.get(self.pos) == Some(&byte) {
            self.pos += 1;
            Ok(())
        } else {
            Err(self.error(message))
        }
    }

    fn value(&mut self) -> Result<Json, JsonError> {
        match self.bytes.get(self.pos) {
            Some(b'{') => self.object(),
            Some(b'[') => self.array(),
            Some(b'"') => self.string().map(Json::String),
            Some(b't') => self.literal("true", Json::Bool(true)),
            Some(b'f') => self.literal("false", Json::Bool(false)),
            Some(b'n') => self.literal("null", Json::Null),
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(_) => Err(self.error("expected a value")),
            None => Err(self.error("unexpected end of input")),
        }
    }

    fn literal(&mut self, word: &'static str, value: Json) -> Result<Json, JsonError> {
        if self.text[self.pos..].starts_with(word) {
            self.pos += word.len();
            Ok(value)
        } else {
            Err(self.error("expected a value"))
        }
    }

    fn number(&mut self) -> Result<Json, JsonError> {
        let start = self.pos;
        if self.bytes.get(self.pos) == Some(&b'-') {
            self.pos += 1;
        }
        let digits = self.digits();
        if digits == 0 {
            return Err(self.error("expected digits"));
        }
        if self.bytes.get(self.pos) == Some(&b'.') {
            self.pos += 1;
            if self.digits() == 0 {
                return Err(self.error("expected digits after `.`"));
            }
        }
        if let Some(b'e' | b'E') = self.bytes.get(self.pos) {
            self.pos += 1;
            if let Some(b'+' | b'-') = self.bytes.get(self.pos) {
                self.pos += 1;
            }
            if self.digits() == 0 {
                return Err(self.error("expected exponent digits"));
            }
        }
        Ok(Json::Number(Number(self.text[start..self.pos].to_string())))
    }

    fn digits(&mut self) -> usize {
        let start = self.pos;
        while let Some(b'0'..=b'9') = self.bytes.get(self.pos) {
            self.pos += 1;
        }
        self.pos - start
    }

    fn string(&mut self) -> Result<String, JsonError> {
        self.expect(b'"', "expected a string")?;
        let mut out = String::new();
        loop {
            let start = self.pos;
            while let Some(&b) = self.bytes.get(self.pos) {
                if b == b'"' || b == b'\\' || b < 0x20 {
                    break;
                }
                if b >= 0x80 {
                    self.raw_non_ascii = true;
                }
                self.pos += 1;
            }
            out.push_str(&self.text[start..self.pos]);
            match self.bytes.get(self.pos) {
                Some(b'"') => {
                    self.pos += 1;
                    return Ok(out);
                }
                Some(b'\\') => {
                    self.pos += 1;
                    self.escape(&mut out)?;
                }
                Some(_) => return Err(self.error("control character in string")),
                None => return Err(self.error("unterminated string")),
            }
        }
    }

    fn escape(&mut self, out: &mut String) -> Result<(), JsonError> {
        let Some(&b) = self.bytes.get(self.pos) else {
            return Err(self.error("unterminated escape"));
        };
        self.pos += 1;
        let c = match b {
            b'"' => '"',
            b'\\' => '\\',
            b'/' => '/',
            b'b' => '\u{8}',
            b'f' => '\u{c}',
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'u' => {
                let first = self.hex4()?;
                let code = if (0xd800..0xdc00).contains(&first)
                    && self.text[self.pos..].starts_with("\\u")
                {
                    let save = self.pos;
                    self.pos += 2;
                    let second = self.hex4()?;
                    if (0xdc00..0xe000).contains(&second) {
                        0x10000 + ((first - 0xd800) << 10) + (second - 0xdc00)
                    } else {
                        self.pos = save;
                        first
                    }
                } else {
                    first
                };
                if code >= 0x80 {
                    self.escaped_non_ascii = true;
                }
                char::from_u32(code).unwrap_or('\u{fffd}')
            }
            _ => return Err(self.error("unknown escape")),
        };
        out.push(c);
        Ok(())
    }

    fn hex4(&mut self) -> Result<u32, JsonError> {
        let hex = self
            .text
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| self.error("short \\u escape"))?;
        let code = u32::from_str_radix(hex, 16).map_err(|_| self.error("bad \\u escape"))?;
        self.pos += 4;
        Ok(code)
    }

    fn array(&mut self) -> Result<Json, JsonError> {
        self.pos += 1;
        let mut items = Vec::new();
        self.skip_whitespace();
        if self.bytes.get(self.pos) == Some(&b']') {
            self.pos += 1;
            return Ok(Json::Array(items));
        }
        loop {
            self.skip_whitespace();
            items.push(self.value()?);
            self.skip_whitespace();
            if self.comma()? {
                continue;
            }
            self.expect(b']', "expected `,` or `]`")?;
            return Ok(Json::Array(items));
        }
    }

    fn object(&mut self) -> Result<Json, JsonError> {
        self.pos += 1;
        let mut entries = Vec::new();
        self.skip_whitespace();
        if self.bytes.get(self.pos) == Some(&b'}') {
            self.pos += 1;
            return Ok(Json::Object(Object(entries)));
        }
        loop {
            self.skip_whitespace();
            let key = self.string()?;
            let before = self.skip_whitespace().to_string();
            self.expect(b':', "expected `:`")?;
            let after = self.skip_whitespace().to_string();
            if self.key_separator.is_none() {
                self.key_separator = Some(format!("{before}:{after}"));
            }
            entries.push((key, self.value()?));
            self.skip_whitespace();
            if self.comma()? {
                continue;
            }
            self.expect(b'}', "expected `,` or `}`")?;
            return Ok(Json::Object(Object(entries)));
        }
    }

    /// Consumes a `,` (remembering the spacing after the first one).
    fn comma(&mut self) -> Result<bool, JsonError> {
        if self.bytes.get(self.pos) != Some(&b',') {
            return Ok(false);
        }
        self.pos += 1;
        let after = self.skip_whitespace().to_string();
        if self.item_separator.is_none() {
            self.item_separator = Some(format!(",{after}"));
        }
        Ok(true)
    }
}
