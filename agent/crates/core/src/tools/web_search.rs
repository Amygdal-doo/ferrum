//! Where the opt-in `web_search` tool (see [`super::builtin`]) gets its
//! results: a [`SearchProvider`]. [`HttpSearch`] calls a configurable JSON
//! search API (Brave, Tavily, Serper, SearXNG and alike: their result
//! lists are recognised); tests use a fake.

use std::time::Duration;

use serde_json::Value;

use crate::settings::WebSearchSettings;

const TIMEOUT: Duration = Duration::from_secs(15);
/// Characters of a result's snippet kept.
const SNIPPET_LIMIT: usize = 400;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

#[async_trait::async_trait]
pub trait SearchProvider: Send + Sync {
    /// Up to `count` results for `query`.
    async fn search(&self, query: &str, count: usize) -> Result<Vec<SearchResult>, String>;
}

/// A JSON search API: `GET endpoint?q=…&count=…` with the key in a header.
pub struct HttpSearch {
    endpoint: url::Url,
    key: String,
    key_header: String,
    http: reqwest::Client,
}

impl HttpSearch {
    /// The provider `settings` describe, when the tool is turned on and
    /// `env` (the environment, in tests a map) has its key.
    pub fn from_settings(
        settings: &WebSearchSettings,
        env: impl Fn(&str) -> Option<String>,
    ) -> Option<Self> {
        if !settings.enabled {
            return None;
        }
        let key = env(&settings.env_key)
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty())?;
        let endpoint = url::Url::parse(&settings.endpoint)
            .ok()
            .filter(|u| matches!(u.scheme(), "http" | "https"))?;
        Some(Self {
            endpoint,
            key,
            key_header: settings.key_header.clone(),
            http: crate::provider::http_client(),
        })
    }
}

#[async_trait::async_trait]
impl SearchProvider for HttpSearch {
    async fn search(&self, query: &str, count: usize) -> Result<Vec<SearchResult>, String> {
        let mut url = self.endpoint.clone();
        url.query_pairs_mut()
            .append_pair("q", query)
            .append_pair("count", &count.to_string());
        let key = if self.key_header.eq_ignore_ascii_case("authorization") {
            format!("Bearer {}", self.key)
        } else {
            self.key.clone()
        };
        let request = self
            .http
            .get(url)
            .header(reqwest::header::ACCEPT, "application/json")
            .header(self.key_header.as_str(), key)
            .send();
        let response = tokio::time::timeout(TIMEOUT, request)
            .await
            .map_err(|_| "the search timed out".to_string())?
            .map_err(|e| e.without_url().to_string())?;
        if !response.status().is_success() {
            return Err(format!(
                "the search API answered HTTP {}",
                response.status().as_u16()
            ));
        }
        let json: Value = response
            .json()
            .await
            .map_err(|e| e.without_url().to_string())?;
        let mut results = parse_results(&json);
        results.truncate(count);
        Ok(results)
    }
}

/// The result list of common search APIs' JSON: Brave (`web.results`),
/// Tavily and SearXNG (`results`), Serper (`organic`), Bing
/// (`webPages.value`) or a bare array; title, URL (`url` / `link`) and
/// snippet (`description` / `content` / `snippet`) of each.
pub fn parse_results(json: &Value) -> Vec<SearchResult> {
    let list = [
        &json["web"]["results"],
        &json["results"],
        &json["organic"],
        &json["webPages"]["value"],
        json,
    ]
    .into_iter()
    .find_map(Value::as_array);
    let Some(list) = list else {
        return Vec::new();
    };
    let text = |item: &Value, keys: &[&str]| {
        keys.iter()
            .find_map(|k| item[*k].as_str())
            .unwrap_or_default()
            .to_string()
    };
    list.iter()
        .filter_map(|item| {
            let url = text(item, &["url", "link"]);
            if url.is_empty() {
                return None;
            }
            let snippet =
                crate::context::html_to_text(&text(item, &["description", "content", "snippet"]));
            Some(SearchResult {
                title: text(item, &["title", "name"]),
                url,
                snippet: snippet
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .chars()
                    .take(SNIPPET_LIMIT)
                    .collect(),
            })
        })
        .collect()
}

/// The tool's answer: numbered results.
pub fn format_results(query: &str, results: &[SearchResult]) -> String {
    if results.is_empty() {
        return format!("No results for “{query}”.");
    }
    let mut out = format!("Results for “{query}”:\n");
    for (i, r) in results.iter().enumerate() {
        out.push_str(&format!("\n{}. {}\n   {}\n", i + 1, r.title, r.url));
        if !r.snippet.is_empty() {
            out.push_str(&format!("   {}\n", r.snippet));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn result_lists_of_common_apis() {
        let brave = json!({"web": {"results": [
            {"title": "Tokio", "url": "https://tokio.rs", "description": "An <strong>async</strong> runtime"}
        ]}});
        assert_eq!(
            parse_results(&brave),
            [SearchResult {
                title: "Tokio".into(),
                url: "https://tokio.rs".into(),
                snippet: "An async runtime".into(),
            }]
        );
        let serper = json!({"organic": [{"title": "A", "link": "https://a.dev", "snippet": "s"}]});
        assert_eq!(parse_results(&serper)[0].url, "https://a.dev");
        let tavily = json!({"results": [{"title": "T", "url": "https://t.dev", "content": "c"}, {"title": "no url"}]});
        assert_eq!(parse_results(&tavily).len(), 1);
        assert!(parse_results(&json!({"error": "quota"})).is_empty());

        let text = format_results("q", &parse_results(&brave));
        assert!(
            text.contains("1. Tokio\n   https://tokio.rs\n   An async runtime"),
            "{text}"
        );
        assert_eq!(format_results("q", &[]), "No results for “q”.");
    }

    struct FakeSearch(Vec<SearchResult>);

    #[async_trait::async_trait]
    impl SearchProvider for FakeSearch {
        async fn search(&self, query: &str, count: usize) -> Result<Vec<SearchResult>, String> {
            if query == "fail" {
                return Err("quota".into());
            }
            Ok(self.0.iter().take(count).cloned().collect())
        }
    }

    #[test]
    fn the_tool_is_offered_and_asks_like_other_outside_tools() {
        use crate::modes::Mode;
        use crate::permissions::{Permissions, Policy};
        use crate::tools::{Access, ToolRegistry, builtin};

        let plain = ToolRegistry::new();
        assert!(plain.access(builtin::WEB_SEARCH).is_none());
        let result = SearchResult {
            title: "Rust".into(),
            url: "https://rust-lang.org".into(),
            snippet: "A language".into(),
        };
        let registry = ToolRegistry::new()
            .without_files()
            .with_web_search(std::sync::Arc::new(FakeSearch(vec![result.clone(); 3])));
        assert_eq!(registry.access(builtin::WEB_SEARCH), Some(Access::External));
        assert!(
            registry
                .for_mode(Mode::Agent)
                .iter()
                .any(|t| t.spec.name == builtin::WEB_SEARCH)
        );
        assert!(
            !registry
                .for_mode(Mode::Ask)
                .iter()
                .any(|t| t.spec.name == builtin::WEB_SEARCH)
        );
        assert_eq!(
            Permissions::default().policy(builtin::WEB_SEARCH, Access::External),
            Policy::Ask
        );
        assert_eq!(
            crate::tools::title(builtin::WEB_SEARCH, &json!({"query": "rust"})),
            "Search the web for “rust”"
        );

        let dir = tempfile::tempdir().expect("tempdir");
        let ctx = crate::tools::ToolContext {
            sandbox: crate::tools::Sandbox::new(dir.path()).expect("sandbox"),
            changes: std::sync::Arc::new(std::sync::Mutex::new(crate::changeset::ChangeSet::new(
                crate::snapshot::Snapshot::take_files(dir.path()).expect("snapshot"),
            ))),
            runner: std::sync::Arc::new(crate::tools::ProcessRunner),
        };
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");
        let out = rt.block_on(registry.call(
            &ctx,
            builtin::WEB_SEARCH,
            json!({"query": "rust", "count": 2}),
        ));
        assert!(!out.is_error);
        assert_eq!(out.text.matches("https://rust-lang.org").count(), 2);
        let failed =
            rt.block_on(registry.call(&ctx, builtin::WEB_SEARCH, json!({"query": "fail"})));
        assert!(
            failed.is_error && failed.text.contains("quota"),
            "{failed:?}"
        );
        let empty = rt.block_on(registry.call(&ctx, builtin::WEB_SEARCH, json!({"query": " "})));
        assert!(empty.is_error);
        let off = rt.block_on(plain.call(&ctx, builtin::WEB_SEARCH, json!({"query": "x"})));
        assert!(off.is_error);
    }

    #[test]
    fn offered_only_when_enabled_with_a_key() {
        let mut settings = WebSearchSettings::default();
        let with_key = |k: &str| (k == "FERRUM_SEARCH_API_KEY").then(|| "secret".to_string());
        assert!(HttpSearch::from_settings(&settings, with_key).is_none());
        settings.enabled = true;
        assert!(HttpSearch::from_settings(&settings, |_| None).is_none());
        assert!(HttpSearch::from_settings(&settings, |_| Some("  ".into())).is_none());
        assert!(HttpSearch::from_settings(&settings, with_key).is_some());
        settings.endpoint = "file:///x".into();
        assert!(HttpSearch::from_settings(&settings, with_key).is_none());
    }
}
