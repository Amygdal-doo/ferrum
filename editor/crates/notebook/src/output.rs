//! Cell outputs: streams, rich display data, results and errors, read from
//! the notebook file or built from kernel messages, and which MIME type of a
//! bundle to show.

use base64::Engine as _;

use crate::fields::{self, merge};
use crate::html::html_to_text;
use crate::json::{Json, Object};
use crate::multiline::MultilineString;

/// The MIME types shown, best first. `text/html` is shown as text (it often
/// carries the real content while `text/plain` is only a placeholder such
/// as `<IPython.core.display.HTML object>`).
pub const MIME_PRIORITY: &[&str] = &[
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/svg+xml",
    "text/markdown",
    "text/html",
    "text/plain",
];

#[derive(Debug, Clone, PartialEq)]
pub struct Output {
    pub kind: OutputKind,
    raw: Object,
}

#[derive(Debug, Clone, PartialEq)]
pub enum OutputKind {
    /// `stdout` or `stderr` text.
    Stream {
        name: String,
        text: MultilineString,
    },
    DisplayData {
        data: MimeBundle,
        metadata: Object,
    },
    ExecuteResult {
        execution_count: Option<u64>,
        data: MimeBundle,
        metadata: Object,
    },
    Error {
        ename: String,
        evalue: String,
        traceback: Vec<String>,
    },
    /// An output this version does not understand, kept as read.
    Unknown(Json),
}

impl Output {
    pub fn new(kind: OutputKind) -> Self {
        Self {
            kind,
            raw: Object::default(),
        }
    }

    pub fn stream(name: &str, text: &str) -> Self {
        Self::new(OutputKind::Stream {
            name: name.to_string(),
            text: MultilineString::new(text),
        })
    }

    pub fn error(ename: &str, evalue: &str, traceback: Vec<String>) -> Self {
        Self::new(OutputKind::Error {
            ename: ename.to_string(),
            evalue: evalue.to_string(),
            traceback,
        })
    }

    /// The output an IOPub message adds to a cell (`stream`,
    /// `display_data`, `execute_result`, `error`), if any.
    pub fn from_message(msg_type: &str, content: &serde_json::Value) -> Option<Self> {
        let str_of = |key: &str| content.get(key).and_then(|v| v.as_str()).unwrap_or("");
        let bundle = || MimeBundle::from_message(content.get("data"));
        let metadata = || match content.get("metadata").map(Json::from) {
            Some(Json::Object(o)) => o,
            _ => Object::default(),
        };
        let kind = match msg_type {
            "stream" => OutputKind::Stream {
                name: str_of("name").to_string(),
                text: MultilineString::new(str_of("text")),
            },
            "display_data" => OutputKind::DisplayData {
                data: bundle(),
                metadata: metadata(),
            },
            "execute_result" => OutputKind::ExecuteResult {
                execution_count: content.get("execution_count").and_then(|v| v.as_u64()),
                data: bundle(),
                metadata: metadata(),
            },
            "error" => OutputKind::Error {
                ename: str_of("ename").to_string(),
                evalue: str_of("evalue").to_string(),
                traceback: content
                    .get("traceback")
                    .and_then(|t| t.as_array())
                    .map(|lines| {
                        lines
                            .iter()
                            .filter_map(|l| l.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default(),
            },
            _ => return None,
        };
        Some(Self::new(kind))
    }

    pub fn from_json(value: &Json) -> Self {
        let Some(raw) = value.as_object() else {
            return Self::new(OutputKind::Unknown(value.clone()));
        };
        let bundle = || MimeBundle(fields::object(raw, "data"));
        let kind = match raw.get("output_type").and_then(Json::as_str) {
            Some("stream") => match raw.get("text").and_then(MultilineString::from_json) {
                Some(text) => OutputKind::Stream {
                    name: fields::string(raw, "name").unwrap_or_default(),
                    text,
                },
                None => OutputKind::Unknown(value.clone()),
            },
            Some("display_data") => OutputKind::DisplayData {
                data: bundle(),
                metadata: fields::object(raw, "metadata"),
            },
            Some("execute_result") => OutputKind::ExecuteResult {
                execution_count: fields::count(raw, "execution_count"),
                data: bundle(),
                metadata: fields::object(raw, "metadata"),
            },
            Some("error") => OutputKind::Error {
                ename: fields::string(raw, "ename").unwrap_or_default(),
                evalue: fields::string(raw, "evalue").unwrap_or_default(),
                traceback: raw
                    .get("traceback")
                    .and_then(Json::as_array)
                    .map(|lines| {
                        lines
                            .iter()
                            .filter_map(|l| l.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default(),
            },
            _ => OutputKind::Unknown(value.clone()),
        };
        Self {
            kind,
            raw: raw.clone(),
        }
    }

    pub fn to_json(&self) -> Json {
        let owned = match &self.kind {
            OutputKind::Unknown(value) => return value.clone(),
            OutputKind::Stream { name, text } => vec![
                ("output_type", Some(Json::from("stream"))),
                ("name", Some(Json::from(name.as_str()))),
                ("text", Some(text.to_json())),
            ],
            OutputKind::DisplayData { data, metadata } => vec![
                ("output_type", Some(Json::from("display_data"))),
                ("data", Some(Json::Object(data.0.clone()))),
                ("metadata", Some(Json::Object(metadata.clone()))),
            ],
            OutputKind::ExecuteResult {
                execution_count,
                data,
                metadata,
            } => vec![
                ("output_type", Some(Json::from("execute_result"))),
                (
                    "execution_count",
                    Some(fields::count_json(*execution_count)),
                ),
                ("data", Some(Json::Object(data.0.clone()))),
                ("metadata", Some(Json::Object(metadata.clone()))),
            ],
            OutputKind::Error {
                ename,
                evalue,
                traceback,
            } => vec![
                ("output_type", Some(Json::from("error"))),
                ("ename", Some(Json::from(ename.as_str()))),
                ("evalue", Some(Json::from(evalue.as_str()))),
                (
                    "traceback",
                    Some(Json::Array(
                        traceback.iter().map(|l| Json::from(l.as_str())).collect(),
                    )),
                ),
            ],
        };
        Json::Object(merge(&self.raw, owned))
    }

    /// The text of a stream output.
    pub fn stream_text(&self) -> Option<(&str, String)> {
        match &self.kind {
            OutputKind::Stream { name, text } => Some((name, text.text())),
            _ => None,
        }
    }

    /// What to show for this output.
    pub fn render(&self) -> Option<Rich> {
        match &self.kind {
            OutputKind::Stream { text, .. } => Some(Rich::Text(text.text())),
            OutputKind::DisplayData { data, .. } | OutputKind::ExecuteResult { data, .. } => {
                data.preferred()
            }
            OutputKind::Error { traceback, .. } => Some(Rich::Text(traceback.join("\n"))),
            OutputKind::Unknown(_) => None,
        }
    }
}

/// A MIME bundle (`data`): MIME type → content, as read.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MimeBundle(pub Object);

impl MimeBundle {
    /// From a kernel message's `data`: text types split into lines as
    /// nbformat writes them; JSON types kept as JSON.
    pub fn from_message(data: Option<&serde_json::Value>) -> Self {
        let Some(serde_json::Value::Object(data)) = data else {
            return Self::default();
        };
        let entries = data
            .iter()
            .map(|(mime, value)| {
                let value = match value.as_str() {
                    Some(text) if splits_lines(mime) => MultilineString::new(text).to_json(),
                    _ => Json::from(value),
                };
                (mime.clone(), value)
            })
            .collect();
        Self(Object(entries))
    }

    /// The text for `mime`, joining a list of lines.
    pub fn text(&self, mime: &str) -> Option<String> {
        MultilineString::from_json(self.0.get(mime)?).map(|m| m.text())
    }

    pub fn mimes(&self) -> impl Iterator<Item = &str> {
        self.0.keys()
    }

    /// The best MIME type this bundle has, by [`MIME_PRIORITY`].
    pub fn preferred_mime(&self) -> Option<&'static str> {
        MIME_PRIORITY
            .iter()
            .copied()
            .find(|mime| self.0.contains_key(mime))
    }

    /// The content to show: the best MIME type that decodes.
    pub fn preferred(&self) -> Option<Rich> {
        MIME_PRIORITY.iter().find_map(|mime| self.render(mime))
    }

    fn render(&self, mime: &str) -> Option<Rich> {
        let text = self.text(mime)?;
        Some(match mime {
            "image/svg+xml" => Rich::Svg(text),
            "text/markdown" => Rich::Markdown(text),
            "text/html" => Rich::Text(html_to_text(&text)),
            m if m.starts_with("image/") => {
                let base64: String = text.chars().filter(|c| !c.is_whitespace()).collect();
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(base64)
                    .ok()?;
                Rich::Image {
                    mime: m.to_string(),
                    bytes,
                }
            }
            _ => Rich::Text(text),
        })
    }
}

/// Whether nbformat writes this MIME type's text as a list of lines.
fn splits_lines(mime: &str) -> bool {
    mime.starts_with("text/") || mime == "image/svg+xml" || mime == "application/javascript"
}

/// What an output shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rich {
    /// PNG, JPEG or GIF bytes.
    Image {
        mime: String,
        bytes: Vec<u8>,
    },
    Svg(String),
    Markdown(String),
    /// Plain text, possibly with ANSI colour codes (tracebacks).
    Text(String),
}
