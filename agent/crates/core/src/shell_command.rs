//! Natural language → one shell command (FerrumTerm's ⌘K): the request to
//! the model, the model to use, and the answer cleaned to a command line.
//! The terminal puts the command in its input line for the user to read;
//! nothing here runs it.

use futures::StreamExt as _;

use crate::models::ModelStore;
use crate::provider::{ChatRequest, Message, StopReason, StreamEvent};
use crate::session::AgentChoice;

const MAX_TOKENS: u32 = 1_024;

const SYSTEM: &str = "You turn a request into one shell command for the \
user's terminal. Answer with the command only: no explanation, no Markdown \
fences, no leading `$`. Prefer a single line (join steps with && or pipes). \
Use tools that are commonly installed on the user's system. Never add `sudo` \
unless the request needs it. If the request is not something a shell command \
can do, answer with a comment line starting with `#` that says why.";

/// What the model is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellAsk {
    pub instruction: String,
    /// The shell's folder.
    pub cwd: String,
    /// `zsh`, `bash`, `fish`…
    pub shell: String,
    /// `macos`, `linux`…
    pub os: String,
    /// The command already typed, when any (to change or fix).
    pub current: String,
}

impl ShellAsk {
    /// A request from this machine (`SHELL` and the OS).
    pub fn here(instruction: &str, cwd: &str, current: &str) -> Self {
        let shell = std::env::var("SHELL")
            .ok()
            .and_then(|s| s.rsplit('/').next().map(str::to_string))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "sh".into());
        Self {
            instruction: instruction.trim().to_string(),
            cwd: cwd.to_string(),
            shell,
            os: std::env::consts::OS.to_string(),
            current: current.trim().to_string(),
        }
    }
}

pub fn chat_request(ask: &ShellAsk, model: &str) -> ChatRequest {
    let mut prompt = format!(
        "Shell: {}\nOS: {}\nCurrent folder: {}\n",
        ask.shell, ask.os, ask.cwd
    );
    if !ask.current.is_empty() {
        prompt.push_str(&format!("Command typed so far: {}\n", ask.current));
    }
    prompt.push_str(&format!("\nRequest: {}", ask.instruction));
    ChatRequest {
        model: model.to_string(),
        system: SYSTEM.to_string(),
        messages: vec![Message::user(prompt)],
        tools: Vec::new(),
        max_tokens: MAX_TOKENS,
    }
}

/// The command in the model's answer: fences, a leading `$ ` and blank
/// lines around it removed.
pub fn clean_command(answer: &str) -> String {
    let mut text = answer.trim();
    if text.starts_with("```") {
        let body = text.split_once('\n').map_or("", |(_, rest)| rest);
        text = body.trim_end().strip_suffix("```").unwrap_or(body).trim();
    }
    let text = text.trim_matches('`').trim();
    text.lines()
        .map(|line| {
            line.strip_prefix("$ ")
                .unwrap_or(line)
                .trim_end()
                .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

/// The model: `preferred` (`provider/model`) when it is one, else the
/// default agent of "Models and API keys" when that is a model, else the
/// first Anthropic model.
pub fn pick_model(preferred: Option<&str>, store: &ModelStore) -> (String, String) {
    let native = |key: &str| match AgentChoice::parse(key)? {
        AgentChoice::Native { provider, model } => Some((provider, model)),
        AgentChoice::Acp { .. } => None,
    };
    preferred
        .and_then(native)
        .or_else(|| store.settings().default_agent.as_deref().and_then(native))
        .unwrap_or_else(|| {
            (
                "anthropic".to_string(),
                crate::settings::ANTHROPIC_MODELS[0].to_string(),
            )
        })
}

/// Asks `provider` / `model` on FerrumChat's runtime; resolves to the
/// cleaned command.
pub fn run(
    store: ModelStore,
    provider: String,
    model: String,
    ask: ShellAsk,
) -> impl std::future::Future<Output = Result<String, String>> + Send + 'static {
    let task = crate::runtime::handle().spawn(async move {
        let provider = store.provider(&provider)?;
        let mut stream = provider
            .stream(chat_request(&ask, &model))
            .await
            .map_err(|e| e.to_string())?;
        let mut answer = String::new();
        while let Some(event) = stream.next().await {
            match event.map_err(|e| e.to_string())? {
                StreamEvent::TextDelta(text) => answer.push_str(&text),
                StreamEvent::Stop(StopReason::Error(error)) => return Err(error),
                StreamEvent::Stop(StopReason::Refusal) => {
                    return Err("the model declined this request".into());
                }
                StreamEvent::Stop(_) => break,
                _ => {}
            }
        }
        let command = clean_command(&answer);
        if command.is_empty() {
            Err("the model gave no command".into())
        } else {
            Ok(command)
        }
    });
    async move { task.await.map_err(|e| e.to_string())? }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::provider::Part;
    use crate::provider::mock::MockProvider;
    use crate::secrets::MemoryStore;
    use crate::settings::AgentSettings;

    fn store(provider: Option<MockProvider>, settings: AgentSettings) -> ModelStore {
        let home = std::env::temp_dir().join(format!("ferrumagent-shell-{}", std::process::id()));
        ModelStore::new(
            home,
            Arc::new(MemoryStore::default()),
            Arc::new(Mutex::new(settings)),
            provider.map(|p| Arc::new(p) as Arc<dyn crate::provider::Provider>),
            Vec::new(),
        )
    }

    fn ask(instruction: &str) -> ShellAsk {
        ShellAsk {
            instruction: instruction.into(),
            cwd: "/p".into(),
            shell: "zsh".into(),
            os: "macos".into(),
            current: String::new(),
        }
    }

    #[test]
    fn request_and_cleaning() {
        let mut a = ask("list big files");
        a.current = "ls".into();
        let request = chat_request(&a, "m");
        assert!(request.tools.is_empty());
        let Part::Text { text } = &request.messages[0].parts[0] else {
            panic!("text prompt");
        };
        assert!(text.contains("Shell: zsh") && text.contains("Current folder: /p"));
        assert!(text.contains("Command typed so far: ls"));
        assert!(text.ends_with("Request: list big files"));

        assert_eq!(
            clean_command("```sh\n$ du -sh * | sort -h\n```"),
            "du -sh * | sort -h"
        );
        assert_eq!(clean_command("`git status`"), "git status");
        assert_eq!(clean_command("\n  ls -la  \n"), "ls -la");
        assert_eq!(clean_command("a \\\n  b"), "a \\\n  b");
        let here = ShellAsk::here(" x ", "/c", " y ");
        assert_eq!(
            (here.instruction.as_str(), here.current.as_str()),
            ("x", "y")
        );
    }

    #[test]
    fn picks_a_model_and_asks_it() {
        let mut settings = AgentSettings::default();
        let s = store(None, settings.clone());
        assert_eq!(
            pick_model(Some("openai/gpt-x"), &s),
            ("openai".into(), "gpt-x".into())
        );
        assert_eq!(pick_model(Some("acp:claude"), &s).0, "anthropic");
        settings.default_agent = Some("ollama/llama".into());
        assert_eq!(
            pick_model(None, &store(None, settings)),
            ("ollama".into(), "llama".into())
        );

        let mock = MockProvider::new();
        mock.push_text("```bash\nfind . -size +100M\n```");
        let s = store(Some(mock.clone()), AgentSettings::default());
        let answer = futures::executor::block_on(run(
            s.clone(),
            "anthropic".into(),
            "m".into(),
            ask("files over 100MB"),
        ));
        assert_eq!(answer, Ok("find . -size +100M".to_string()));
        assert_eq!(mock.requests()[0].model, "m");
        mock.push_text("  ");
        let empty =
            futures::executor::block_on(run(s, "anthropic".into(), "m".into(), ask("nothing")));
        assert!(empty.is_err());
    }
}
