//! AI Tab completions (as in Cursor): after a pause in typing, the text
//! around the caret goes to the model ⌘K inline edits use, which answers
//! with what to insert there (fill-in-the-middle). This module builds the
//! request, cleans the answer into suggestions (no repeat of what already
//! follows the caret, no doubled closing brackets) and runs it behind the
//! [`CompletionSource`] trait, so the editor and its tests never need a
//! real model; no GPUI.

use std::path::PathBuf;

use ferrumagent_core::models::ModelStore;
use ferrumagent_core::provider::{ChatRequest, Message, StopReason, StreamEvent};
use futures::future::BoxFuture;
use futures::{FutureExt as _, StreamExt as _};

use crate::language::Language;

/// Text kept before the caret.
pub const PREFIX_BYTES: usize = 4_000;
/// Text kept after the caret.
pub const SUFFIX_BYTES: usize = 1_500;
/// Suggestions kept from one answer.
pub const MAX_ALTERNATIVES: usize = 3;
/// Default pause before asking (`ai_completion_delay_ms`).
pub const DEFAULT_DELAY_MS: u64 = 300;
const MAX_TOKENS: u32 = 512;
/// Separates alternatives in the model's answer.
pub const ALT_SEPARATOR: &str = "<|alt|>";
/// How far into the suffix doubled closing brackets are looked for.
const OVERLAP_WINDOW: usize = 200;

/// What the model sees: the text around the caret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FimRequest {
    pub path: Option<PathBuf>,
    pub language: Language,
    /// Text before the caret (at most [`PREFIX_BYTES`]).
    pub prefix: String,
    /// Text after the caret (at most [`SUFFIX_BYTES`]).
    pub suffix: String,
}

impl FimRequest {
    /// Cuts `text` around `caret` (a byte offset on a char boundary).
    pub fn new(text: &str, caret: usize, path: Option<PathBuf>, language: Language) -> Self {
        let caret = caret.min(text.len());
        let mut start = caret.saturating_sub(PREFIX_BYTES);
        while !text.is_char_boundary(start) {
            start += 1;
        }
        let mut end = (caret + SUFFIX_BYTES).min(text.len());
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        Self {
            path,
            language,
            prefix: text[start..caret].to_string(),
            suffix: text[caret..end].to_string(),
        }
    }
}

const SYSTEM: &str = "You are a code completion engine inside a text editor. \
You get the text before and after the cursor. Answer with the text to insert \
at the cursor only: no explanations, no Markdown fences, and do not repeat \
text that is already before or after the cursor. Complete the current \
statement or block, at most about ten lines, matching the indentation and \
style. If several completions are plausible, give up to three, separated by \
a line containing only <|alt|>. If nothing fits, answer with nothing.";

/// The provider request for `request` with `model`.
pub fn chat_request(request: &FimRequest, model: &str) -> ChatRequest {
    let file = request.path.as_deref().map_or_else(
        || "an untitled file".to_string(),
        |p| p.display().to_string(),
    );
    let prompt = format!(
        "File: {file} ({language})\n\n\
         <before_cursor>{prefix}</before_cursor>\n\
         <after_cursor>{suffix}</after_cursor>\n\n\
         Reply with the text to insert at the cursor.",
        language = request.language.name(),
        prefix = request.prefix,
        suffix = request.suffix,
    );
    ChatRequest {
        model: model.to_string(),
        system: SYSTEM.to_string(),
        messages: vec![Message::user(prompt)],
        tools: Vec::new(),
        max_tokens: MAX_TOKENS,
    }
}

/// The model's answer as suggestions for `request`: alternatives split,
/// fences dropped, each tidied with [`tidy`]; empty ones and duplicates
/// removed, at most [`MAX_ALTERNATIVES`].
pub fn suggestions(answer: &str, request: &FimRequest) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in split_alternatives(answer) {
        if let Some(text) = tidy(&strip_fence(&part), &request.prefix, &request.suffix)
            && !out.contains(&text)
        {
            out.push(text);
        }
        if out.len() == MAX_ALTERNATIVES {
            break;
        }
    }
    out
}

fn split_alternatives(answer: &str) -> Vec<String> {
    let parts: Vec<&str> = answer.split(ALT_SEPARATOR).collect();
    let last = parts.len() - 1;
    parts
        .iter()
        .enumerate()
        .map(|(i, part)| {
            // The separator's own line breaks belong to neither side.
            let mut part = *part;
            if i > 0 {
                part = part.strip_prefix('\n').unwrap_or(part);
            }
            if i < last {
                part = part.strip_suffix('\n').unwrap_or(part);
            }
            part.to_string()
        })
        .collect()
}

fn strip_fence(text: &str) -> String {
    let trimmed = text.trim();
    if !trimmed.starts_with("```") {
        return text.to_string();
    }
    let body = trimmed.split_once('\n').map_or("", |(_, rest)| rest);
    body.trim_end()
        .strip_suffix("```")
        .unwrap_or(body)
        .trim_end_matches('\n')
        .to_string()
}

/// One suggestion made fit to insert between `prefix` and `suffix`:
/// trailing whitespace dropped, a repeat of the caret's line removed from
/// its start, and closing brackets (or quotes, `;`…) that the suffix
/// already has removed from its end. `None` when nothing is left or it
/// only repeats the suffix.
pub fn tidy(suggestion: &str, prefix: &str, suffix: &str) -> Option<String> {
    let mut text = suggestion.trim_end().to_string();
    if text.trim().is_empty() || suffix.starts_with(text.as_str()) {
        return None;
    }
    // The model echoed the caret's line ("let x = " → "let x = 1;").
    let line = prefix.rsplit('\n').next().unwrap_or("").trim_start();
    if line.len() >= 2 {
        let body = text.trim_start_matches([' ', '\t']);
        if let Some(rest) = body.strip_prefix(line)
            && !text.contains('\n')
        {
            text = rest.to_string();
        }
    }
    text.truncate(text.len() - closing_overlap(&text, suffix));
    if text.trim().is_empty() || suffix.starts_with(text.as_str()) {
        return None;
    }
    Some(text)
}

/// Bytes at the end of `text` that the start of `suffix` already has, when
/// they are only closing punctuation and whitespace (`)`, `]`, `"`, `;`…):
/// inserting them would double them.
fn closing_overlap(text: &str, suffix: &str) -> usize {
    let closing =
        |s: &str| !s.trim().is_empty() && s.chars().all(|c| !c.is_alphanumeric() && c != '_');
    let window = |s: &str| {
        let mut end = s.len().min(OVERLAP_WINDOW);
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s[..end].to_string()
    };
    let raw = window(suffix);
    let mut best = 0;
    for candidate in [raw.as_str(), raw.trim_start()] {
        for (end, c) in candidate.char_indices() {
            let end = end + c.len_utf8();
            let piece = &candidate[..end];
            if end > best && end < text.len() && closing(piece) && text.ends_with(piece) {
                best = end;
            }
        }
    }
    best
}

/// Bytes of `text` that ⌘→ accepts: leading whitespace, then a word (or a
/// run of punctuation); all of it when only whitespace is left.
pub fn next_word(text: &str) -> usize {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let start = text.len() - text.trim_start().len();
    let rest = &text[start..];
    let Some(first) = rest.chars().next() else {
        return text.len();
    };
    let len = rest
        .char_indices()
        .find(|(_, c)| c.is_whitespace() || word(*c) != word(first))
        .map_or(rest.len(), |(i, _)| i);
    start + len
}

/// Whether completions are on: the `ai_completion` setting when set, else
/// whether a model is `configured` (has a key).
pub fn enabled(setting: Option<bool>, configured: bool) -> bool {
    setting.unwrap_or(configured)
}

/// Where suggestions come from. The editor holds one; tests use a fake.
pub trait CompletionSource: Send + Sync {
    /// Whether a model can be asked (it has a key). Blocking: may read
    /// the keychain; never calls out.
    fn configured(&self) -> bool;

    /// Suggestions for `request`, best first. Dropping the future cancels
    /// the request.
    fn complete(&self, request: FimRequest) -> BoxFuture<'static, Result<Vec<String>, String>>;
}

/// The model of ⌘K inline edits (see [`crate::inline_edit::pick_model`]).
#[derive(Clone)]
pub struct ModelCompletions {
    pub store: ModelStore,
    pub provider: String,
    pub model: String,
}

impl CompletionSource for ModelCompletions {
    fn configured(&self) -> bool {
        // Building the provider resolves its key; nothing is sent.
        self.store.provider(&self.provider).is_ok()
    }

    fn complete(&self, request: FimRequest) -> BoxFuture<'static, Result<Vec<String>, String>> {
        let store = self.store.clone();
        let (provider, model) = (self.provider.clone(), self.model.clone());
        let (work, abort) = futures::future::abortable(async move {
            // No key: an error here, before anything goes out.
            let provider = store.provider(&provider)?;
            let mut stream = provider
                .stream(chat_request(&request, &model))
                .await
                .map_err(|e| e.to_string())?;
            let mut answer = String::new();
            while let Some(event) = stream.next().await {
                match event.map_err(|e| e.to_string())? {
                    StreamEvent::TextDelta(text) => answer.push_str(&text),
                    StreamEvent::Stop(StopReason::Error(error)) => return Err(error),
                    StreamEvent::Stop(_) => break,
                    _ => {}
                }
            }
            Ok(suggestions(&answer, &request))
        });
        let task = ferrumagent_core::runtime::handle().spawn(work);
        let guard = AbortOnDrop(abort);
        async move {
            let _guard = guard;
            match task.await {
                Ok(Ok(result)) => result,
                Ok(Err(_)) => Err("cancelled".into()),
                Err(e) => Err(e.to_string()),
            }
        }
        .boxed()
    }
}

/// Stops the request on FerrumChat's runtime when the editor drops it.
struct AbortOnDrop(futures::future::AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use ferrumagent_core::provider::mock::MockProvider;
    use ferrumagent_core::secrets::MemoryStore;
    use ferrumagent_core::settings::AgentSettings;

    use super::*;

    fn store(provider: Option<MockProvider>) -> ModelStore {
        let home = std::env::temp_dir().join(format!("ferrumeditor-fim-{}", std::process::id()));
        ModelStore::new(
            home,
            Arc::new(MemoryStore::default()),
            Arc::new(Mutex::new(AgentSettings::default())),
            provider.map(|p| Arc::new(p) as Arc<dyn ferrumagent_core::provider::Provider>),
            Vec::new(),
        )
    }

    fn request(prefix: &str, suffix: &str) -> FimRequest {
        FimRequest {
            path: None,
            language: Language::Rust,
            prefix: prefix.into(),
            suffix: suffix.into(),
        }
    }

    #[test]
    fn request_windows_are_bounded_and_on_char_boundaries() {
        let text = format!(
            "{}é|{}",
            "a".repeat(PREFIX_BYTES),
            "b".repeat(SUFFIX_BYTES * 2)
        );
        let caret = text.find('|').expect("caret");
        let fim = FimRequest::new(&text, caret, Some("/p/x.rs".into()), Language::Rust);
        assert!(fim.prefix.len() <= PREFIX_BYTES && fim.prefix.ends_with('é'));
        assert_eq!(fim.suffix.len(), SUFFIX_BYTES);
        let chat = chat_request(&fim, "m");
        assert_eq!(chat.model, "m");
        let ferrumagent_core::provider::Part::Text { text: prompt } = &chat.messages[0].parts[0]
        else {
            panic!("text prompt");
        };
        assert!(prompt.contains("/p/x.rs (Rust)"), "{prompt}");
        assert!(prompt.contains("é</before_cursor>"));
        assert!(prompt.contains("<after_cursor>|b"));
        let small = FimRequest::new("ab", 1, None, Language::PlainText);
        assert_eq!((small.prefix.as_str(), small.suffix.as_str()), ("a", "b"));
    }

    #[test]
    fn suffix_repeats_are_dropped() {
        assert_eq!(tidy(")", "foo(", ")"), None);
        assert_eq!(tidy(");\n", "foo(", ");\n}"), None);
        assert_eq!(tidy("   \n", "x", ""), None);
        assert_eq!(tidy("1, 2", "foo(", ")"), Some("1, 2".into()));
    }

    #[test]
    fn closing_brackets_are_not_doubled() {
        assert_eq!(tidy("a, b)", "f(", ")"), Some("a, b".into()));
        assert_eq!(tidy("a, b);", "f(", ");\n"), Some("a, b".into()));
        assert_eq!(tidy("x]", "v[", " ]"), Some("x".into()));
        assert_eq!(
            tidy("\n    body();\n}", "fn a() {", "\n}\n"),
            Some("\n    body();".into())
        );
        // Letters are never taken as overlap.
        assert_eq!(tidy("foo", "let x = ", "o"), Some("foo".into()));
        assert_eq!(tidy("\"hi\"", "s = ", "\""), Some("\"hi".into()));
    }

    #[test]
    fn an_echo_of_the_line_is_removed() {
        assert_eq!(
            tidy("let x = 42;", "fn a() {\n    let x = ", "\n}"),
            Some("42;".into())
        );
        assert_eq!(tidy("format!()", "    fo", ""), Some("rmat!()".into()));
    }

    #[test]
    fn answers_split_into_alternatives() {
        let fim = request("let x = ", ";\n");
        let answer = "```rust\n1\n```\n<|alt|>\n2;\n<|alt|>\n1\n<|alt|>\n3\n<|alt|>\n4";
        assert_eq!(suggestions(answer, &fim), vec!["1", "2", "3"]);
        assert!(suggestions("", &fim).is_empty());
        assert_eq!(suggestions("a\nb\n", &fim), vec!["a\nb"]);
    }

    #[test]
    fn next_word_takes_a_word_or_punctuation() {
        assert_eq!(next_word("foo(bar)"), 3);
        assert_eq!(next_word(" bar baz"), 4);
        assert_eq!(next_word("();"), 3);
        assert_eq!(next_word("\n    x"), 6);
        assert_eq!(next_word("  "), 2);
        assert_eq!(next_word("é1 z"), 3);
    }

    #[test]
    fn the_setting_wins_over_configuration() {
        assert!(enabled(None, true));
        assert!(!enabled(None, false));
        assert!(enabled(Some(true), false));
        assert!(!enabled(Some(false), true));
    }

    #[test]
    fn runs_against_a_provider() {
        let mock = MockProvider::new();
        mock.push_text("42<|alt|>\n43;");
        let source = ModelCompletions {
            store: store(Some(mock.clone())),
            provider: "anthropic".into(),
            model: "m".into(),
        };
        assert!(source.configured());
        let result = futures::executor::block_on(source.complete(request("let x = ", ";\n")));
        assert_eq!(result, Ok(vec!["42".to_string(), "43".to_string()]));
        assert_eq!(mock.requests()[0].model, "m");
    }

    #[test]
    fn no_key_means_not_configured_and_no_request() {
        // The process may have a real key in its environment.
        if std::env::var_os("ANTHROPIC_API_KEY").is_some() {
            return;
        }
        let source = ModelCompletions {
            store: store(None),
            provider: "anthropic".into(),
            model: "m".into(),
        };
        assert!(!source.configured());
        let result = futures::executor::block_on(source.complete(request("a", "")));
        assert!(result.is_err());
    }
}
