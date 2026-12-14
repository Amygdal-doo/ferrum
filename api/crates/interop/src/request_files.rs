//! Request files opened from Finder (FerrumAPI as their Open With app):
//! - `.http` / `.rest` (JetBrains HTTP Client and VS Code REST Client):
//!   requests separated by `###`, each `METHOD URL [HTTP/x]`, headers, a
//!   blank line and the body; `# @name x` / `### x` name them;
//! - `.har` (HTTP Archive): every entry's request.
//!
//! Each becomes a collection named after the file.

use crate::InteropError;
use ferrumapi_domain::{
    Collection, HttpMethod, HttpRequest, Item, KeyValue, RawLanguage, RequestBody, SavedRequest,
};
use serde_json::Value;

/// A raw body, its language taken from the `Content-Type` header.
fn body(text: String, headers: &[KeyValue]) -> RequestBody {
    if text.trim().is_empty() {
        return RequestBody::None;
    }
    let content_type = headers
        .iter()
        .find(|h| h.key.eq_ignore_ascii_case("content-type"))
        .map(|h| h.value.to_ascii_lowercase())
        .unwrap_or_default();
    let language = if content_type.contains("json")
        || (content_type.is_empty() && text.trim_start().starts_with(['{', '[']))
    {
        RawLanguage::Json
    } else if content_type.contains("xml") {
        RawLanguage::Xml
    } else if content_type.contains("html") {
        RawLanguage::Html
    } else {
        RawLanguage::Text
    };
    RequestBody::Raw { language, text }
}

fn request(method: HttpMethod, url: &str, headers: Vec<KeyValue>, text: String) -> HttpRequest {
    let mut request = HttpRequest::new(method, url);
    request.body = body(text, &headers);
    request.headers = headers;
    request
}

/// One block of an `.http` file.
fn http_block(block: &str, fallback: String) -> Option<SavedRequest> {
    let mut name = None;
    let mut lines = block.lines().peekable();
    // Comments and `# @name` before the request line.
    let request_line = loop {
        let line = lines.next()?.trim();
        if let Some(n) = line
            .strip_prefix("# @name")
            .or_else(|| line.strip_prefix("// @name"))
        {
            name = Some(n.trim().to_owned());
        } else if !(line.is_empty() || line.starts_with('#') || line.starts_with("//")) {
            break line;
        }
    };
    let mut words = request_line.split_whitespace();
    let first = words.next()?;
    let (method, url) = match HttpMethod::parse(first) {
        Some(method) => (method, words.next()?),
        // A bare URL is a GET.
        None => (HttpMethod::Get, first),
    };
    let mut headers = Vec::new();
    for line in lines.by_ref() {
        if line.trim().is_empty() {
            break;
        }
        if let Some((key, value)) = line.split_once(':') {
            headers.push(KeyValue::new(key.trim(), value.trim()));
        }
    }
    let text: Vec<&str> = lines.collect();
    let text = text.join("\n").trim().to_owned();
    let name = name.unwrap_or(fallback);
    Some(SavedRequest::new(name, request(method, url, headers, text)))
}

/// Parses an `.http` / `.rest` file into a collection called `name`.
pub fn import_http_file(text: &str, name: &str) -> Result<Collection, InteropError> {
    let mut collection = Collection::new(name);
    let mut block = String::new();
    let mut title: Option<String> = None;
    let flush = |block: &mut String, title: Option<String>, items: &mut Vec<Item>| {
        let fallback = title
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| format!("Request {}", items.len() + 1));
        if let Some(saved) = http_block(block, fallback) {
            items.push(Item::Request(saved));
        }
        block.clear();
    };
    for line in text.lines() {
        if let Some(rest) = line.trim_start().strip_prefix("###") {
            flush(&mut block, title.take(), &mut collection.items);
            title = Some(rest.trim().to_owned());
            continue;
        }
        block.push_str(line);
        block.push('\n');
    }
    flush(&mut block, title, &mut collection.items);
    if collection.items.is_empty() {
        return Err(InteropError::Parse("no request found".into()));
    }
    Ok(collection)
}

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// Imports an HTTP Archive's requests into a collection called `name`.
pub fn import_har(text: &str, name: &str) -> Result<Collection, InteropError> {
    let doc: Value = serde_json::from_str(text).map_err(|e| InteropError::Json(e.to_string()))?;
    let entries = doc
        .pointer("/log/entries")
        .and_then(Value::as_array)
        .ok_or_else(|| InteropError::Unsupported("not an HTTP Archive (no log.entries)".into()))?;
    let mut collection = Collection::new(name);
    for entry in entries {
        let req = &entry["request"];
        let url = s(req, "url");
        if url.is_empty() {
            continue;
        }
        let method = HttpMethod::parse(s(req, "method")).unwrap_or_default();
        let headers: Vec<KeyValue> = req["headers"]
            .as_array()
            .into_iter()
            .flatten()
            // HTTP/2 pseudo-headers and cookies the browser added.
            .filter(|h| {
                !s(h, "name").starts_with(':') && !s(h, "name").eq_ignore_ascii_case("cookie")
            })
            .map(|h| KeyValue::new(s(h, "name"), s(h, "value")))
            .collect();
        let text = s(&req["postData"], "text").to_owned();
        let title = format!("{method} {}", url.split('?').next().unwrap_or(url));
        collection.items.push(Item::Request(SavedRequest::new(
            title,
            request(method, url, headers, text),
        )));
    }
    if collection.items.is_empty() {
        return Err(InteropError::Parse("the archive has no requests".into()));
    }
    Ok(collection)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn requests(c: &Collection) -> Vec<&SavedRequest> {
        c.items
            .iter()
            .filter_map(|i| match i {
                Item::Request(r) => Some(r),
                Item::Folder(_) => None,
            })
            .collect()
    }

    #[test]
    fn http_files_split_on_triple_hashes() {
        let text = "\
### List users
GET https://api.example.com/users
Accept: application/json

### Create
# @name create-user
POST https://api.example.com/users HTTP/1.1
Content-Type: application/json

{\"name\": \"Ada\"}

###
https://example.com/health
";
        let c = import_http_file(text, "api.http").expect("parse");
        let r = requests(&c);
        assert_eq!(c.name, "api.http");
        assert_eq!(r.len(), 3);
        assert_eq!(r[0].name, "List users");
        assert_eq!(r[0].request.headers[0].key, "Accept");
        assert_eq!(r[1].name, "create-user");
        assert_eq!(r[1].request.method, HttpMethod::Post);
        assert_eq!(
            r[1].request.body,
            RequestBody::Raw {
                language: RawLanguage::Json,
                text: "{\"name\": \"Ada\"}".into()
            }
        );
        assert_eq!(r[2].request.url, "https://example.com/health");
        assert_eq!(r[2].name, "Request 3");
        assert!(import_http_file("# nothing\n", "x").is_err());
    }

    #[test]
    fn har_entries_become_requests() {
        let text = r#"{"log": {"entries": [
            {"request": {"method": "POST", "url": "https://a.dev/x?y=1",
              "headers": [{"name": ":authority", "value": "a.dev"},
                          {"name": "Content-Type", "value": "application/json"}],
              "postData": {"text": "{}"}}},
            {"request": {"method": "GET", "url": "https://a.dev/z", "headers": []}}
        ]}}"#;
        let c = import_har(text, "session.har").expect("har");
        let r = requests(&c);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].name, "POST https://a.dev/x");
        assert_eq!(r[0].request.headers.len(), 1);
        assert_eq!(r[1].request.body, RequestBody::None);
        assert!(import_har("{}", "x").is_err());
    }
}
