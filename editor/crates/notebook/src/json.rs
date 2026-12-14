//! A JSON tree that writes back exactly what it read.
//!
//! `serde_json` reformats numbers (`1e-05` becomes `1e-5`) and loses how a
//! file was laid out, so notebooks are parsed into this tree instead: object
//! keys keep their order, numbers keep their text, and [`Style`] remembers
//! the indent, separators, line ending, whether non-ASCII was escaped, and
//! what came before and after the value. Writing an unchanged tree with its
//! style gives back the same bytes.

mod parse;
mod write;

pub use parse::{JsonError, parse};
pub use write::write;

/// A JSON value. Objects keep their keys in file order.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Json {
    #[default]
    Null,
    Bool(bool),
    Number(Number),
    String(String),
    Array(Vec<Json>),
    Object(Object),
}

impl Json {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&Object> {
        match self {
            Self::Object(o) => Some(o),
            _ => None,
        }
    }

    pub fn as_object_mut(&mut self) -> Option<&mut Object> {
        match self {
            Self::Object(o) => Some(o),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Json]> {
        match self {
            Self::Array(a) => Some(a),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Number(n) => n.as_u64(),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    /// The value at `key` when this is an object.
    pub fn get(&self, key: &str) -> Option<&Json> {
        self.as_object()?.get(key)
    }

    /// An empty object.
    pub fn object() -> Self {
        Self::Object(Object::default())
    }

    /// Converts to a `serde_json` value (for kernel messages and the like).
    pub fn to_serde(&self) -> serde_json::Value {
        use serde_json::Value;
        match self {
            Self::Null => Value::Null,
            Self::Bool(b) => Value::Bool(*b),
            Self::Number(n) => serde_json::from_str::<serde_json::Number>(&n.0)
                .map(Value::Number)
                .unwrap_or(Value::Null),
            Self::String(s) => Value::String(s.clone()),
            Self::Array(a) => Value::Array(a.iter().map(Self::to_serde).collect()),
            Self::Object(o) => Value::Object(
                o.iter()
                    .map(|(k, v)| (k.to_string(), v.to_serde()))
                    .collect(),
            ),
        }
    }
}

impl From<&serde_json::Value> for Json {
    fn from(value: &serde_json::Value) -> Self {
        use serde_json::Value;
        match value {
            Value::Null => Self::Null,
            Value::Bool(b) => Self::Bool(*b),
            Value::Number(n) => Self::Number(Number(n.to_string())),
            Value::String(s) => Self::String(s.clone()),
            Value::Array(a) => Self::Array(a.iter().map(Self::from).collect()),
            Value::Object(o) => Self::Object(Object(
                o.iter().map(|(k, v)| (k.clone(), Self::from(v))).collect(),
            )),
        }
    }
}

impl From<&str> for Json {
    fn from(s: &str) -> Self {
        Self::String(s.to_string())
    }
}

impl From<String> for Json {
    fn from(s: String) -> Self {
        Self::String(s)
    }
}

impl From<u64> for Json {
    fn from(n: u64) -> Self {
        Self::Number(Number(n.to_string()))
    }
}

impl From<bool> for Json {
    fn from(b: bool) -> Self {
        Self::Bool(b)
    }
}

/// A JSON number, kept as the text it was written with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Number(String);

impl Number {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn as_u64(&self) -> Option<u64> {
        self.0.parse().ok()
    }

    pub fn as_i64(&self) -> Option<i64> {
        self.0.parse().ok()
    }

    pub fn as_f64(&self) -> Option<f64> {
        self.0.parse().ok()
    }
}

/// A JSON object: keys in the order they were read or inserted.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Object(pub Vec<(String, Json)>);

impl Object {
    pub fn get(&self, key: &str) -> Option<&Json> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut Json> {
        self.0.iter_mut().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// Sets `key`, in place when it exists, else at the end.
    pub fn insert(&mut self, key: impl Into<String>, value: Json) {
        let key = key.into();
        match self.get_mut(&key) {
            Some(slot) => *slot = value,
            None => self.0.push((key, value)),
        }
    }

    pub fn remove(&mut self, key: &str) -> Option<Json> {
        let index = self.0.iter().position(|(k, _)| k == key)?;
        Some(self.0.remove(index).1)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Json)> {
        self.0.iter().map(|(k, v)| (k.as_str(), v))
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|(k, _)| k.as_str())
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// How a JSON document was laid out, so it can be written the same way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Style {
    /// One level of indent; `None` writes everything on one line.
    pub indent: Option<String>,
    /// `"\n"` or `"\r\n"`.
    pub newline: String,
    /// Between a key and its value: `": "` or `":"`.
    pub key_separator: String,
    /// Between items on one line (compact layout only): `","` or `", "`.
    pub item_separator: String,
    /// Escape every non-ASCII character as `\uXXXX` (Python's
    /// `ensure_ascii=True`).
    pub ascii_only: bool,
    /// Text before the value (a byte-order mark, whitespace).
    pub prefix: String,
    /// Text after the value (usually one newline).
    pub suffix: String,
}

impl Default for Style {
    /// What `nbformat` writes: one-space indent, non-ASCII kept, and a
    /// trailing newline.
    fn default() -> Self {
        Self {
            indent: Some(" ".into()),
            newline: "\n".into(),
            key_separator: ": ".into(),
            item_separator: ",".into(),
            ascii_only: false,
            prefix: String::new(),
            suffix: "\n".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(text: &str) {
        let (value, style) = parse(text).expect("parses");
        assert_eq!(write(&value, &style), text);
    }

    #[test]
    fn round_trips_python_layout() {
        round_trip("{\n \"a\": [\n  1,\n  2.5e-05\n ],\n \"b\": {},\n \"c\": []\n}\n");
    }

    #[test]
    fn round_trips_js_layout_without_trailing_newline() {
        round_trip("{\n  \"z\": 0.00001,\n  \"a\": null,\n  \"m\": true\n}");
    }

    #[test]
    fn round_trips_compact_layouts() {
        round_trip("{\"a\":[1,2],\"b\":\"x\"}");
        round_trip("{\"a\": [1, 2], \"b\": \"x\"}");
    }

    #[test]
    fn round_trips_crlf_and_bom() {
        round_trip("\u{feff}{\r\n \"a\": 1\r\n}\r\n");
    }

    #[test]
    fn keeps_non_ascii_raw_or_escaped() {
        round_trip("{\n \"t\": \"caf\u{e9} \u{65e5}\u{672c} \u{1f600}\"\n}\n");
        round_trip("{\n \"t\": \"caf\\u00e9 \\ud83d\\ude00\"\n}\n");
    }

    #[test]
    fn escapes_control_characters() {
        round_trip("{\n \"t\": \"\\u001b[0;31m\\t\\n\\\\ \\\"q\\\"\"\n}\n");
        let (value, _) = parse("\"\\u001b\"").expect("parses");
        assert_eq!(value, Json::String("\u{1b}".into()));
    }

    #[test]
    fn rejects_bad_json() {
        assert!(parse("{\"a\": }").is_err());
        assert!(parse("[1, 2").is_err());
        assert!(parse("{} x").is_err());
    }

    #[test]
    fn converts_to_and_from_serde() {
        let (value, _) = parse("{\"b\": 1, \"a\": [true, null, \"s\", 1.5]}").expect("parses");
        let serde = value.to_serde();
        assert_eq!(serde["a"][3], serde_json::json!(1.5));
        assert_eq!(Json::from(&serde), value);
    }
}
