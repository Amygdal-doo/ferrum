//! An external ACP agent (Claude Code, Codex, Gemini CLI — the shared agent
//! core's `acp` client) as a pull request reviewer. It runs in a checkout of
//! the PR head, in Ask mode: it may read files there, every write, terminal
//! and edit/execute permission is refused. Its streamed text answer is
//! collected per prompt and parsed like a model's.

use crate::review::{CANCELLED, REVIEW_SYSTEM, REVIEW_TIMEOUT};
use ferrumagent_core::ChangeSet;
use ferrumagent_core::acp::bridge::BridgeConfig;
use ferrumagent_core::acp::{AcpAgentConfig, AcpBridge, AcpClient, prompt_blocks};
use ferrumagent_core::modes::Mode;
use ferrumagent_core::permissions::{Decision, FixedBroker, Permissions};
use ferrumagent_core::provider::StopReason;
use ferrumagent_core::thread::ThreadEvent;
use ferrumagent_core::tools::Sandbox;
use ferrumgit_git::CancellationToken;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

pub(crate) struct AcpReviewer {
    client: AcpClient,
    /// The current turn's answer.
    text: Arc<Mutex<String>>,
    /// The review instructions go with the first prompt only.
    first: Mutex<bool>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl AcpReviewer {
    /// Starts `agent` in `cwd` and switches it to a read-only mode when it
    /// has one.
    pub(crate) async fn start(agent: &AcpAgentConfig, cwd: &Path) -> Result<Self, String> {
        let sandbox = Sandbox::new(cwd).map_err(|e| e.to_string())?;
        let root = cwd.to_path_buf();
        let changes = tokio::task::spawn_blocking(move || ChangeSet::take(&root))
            .await
            .map_err(|e| e.to_string())??;
        let text = Arc::new(Mutex::new(String::new()));
        let sink = text.clone();
        let bridge = AcpBridge::new(BridgeConfig {
            agent_id: agent.id.clone(),
            sandbox,
            changes: Arc::new(Mutex::new(changes)),
            emit: Arc::new(move |event| {
                if let ThreadEvent::TextDelta(t) = event {
                    lock(&sink).push_str(&t);
                }
            }),
            changes_updated: Arc::new(|| {}),
            // Reads are allowed; Ask mode refuses writes and commands
            // whatever is answered here.
            broker: Arc::new(FixedBroker(Decision::AllowOnce)),
            permissions: Arc::new(Mutex::new(Permissions::default())),
            mode: Arc::new(Mutex::new(Mode::Ask)),
        });
        let path = ferrumagent_core::shell_path::resolved();
        let client =
            AcpClient::start(agent, cwd, bridge, |_| Vec::new(), None, path.as_deref()).await?;
        if let Some(mode) = client.mode_for(Mode::Ask).map(|m| m.id.clone())
            && let Err(e) = client.set_mode(&mode).await
        {
            tracing::debug!(error = %e, "the agent kept its own mode");
        }
        Ok(Self {
            client,
            text,
            first: Mutex::new(true),
        })
    }

    /// Sends one prompt and returns the turn's text.
    pub(crate) async fn ask(
        &self,
        prompt: String,
        cancel: &CancellationToken,
    ) -> Result<String, String> {
        lock(&self.text).clear();
        let prompt = if std::mem::replace(&mut *lock(&self.first), false) {
            format!(
                "{REVIEW_SYSTEM}\n\nYou are in a checkout of the pull request's head; read files \
                 around the changes when that helps you judge them, but do not change anything.\
                 \n\n{prompt}"
            )
        } else {
            prompt
        };
        let turn = tokio::time::timeout(
            REVIEW_TIMEOUT,
            self.client.prompt(prompt_blocks(&prompt, &[])),
        );
        let stop = match cancel.run_until_cancelled(turn).await {
            None => {
                self.client.cancel().await;
                return Err(CANCELLED.to_owned());
            }
            Some(Err(_)) => {
                self.client.cancel().await;
                return Err(format!(
                    "{} gave no answer within {} s.",
                    self.client.agent.name,
                    REVIEW_TIMEOUT.as_secs()
                ));
            }
            Some(Ok(result)) => result?,
        };
        match stop {
            StopReason::Refusal => Err(format!("{} declined to review.", self.client.agent.name)),
            StopReason::Cancelled => Err(CANCELLED.to_owned()),
            StopReason::Error(e) => Err(e),
            _ => Ok(std::mem::take(&mut *lock(&self.text))),
        }
    }

    pub(crate) async fn shutdown(&self) {
        self.client.shutdown().await;
    }
}
