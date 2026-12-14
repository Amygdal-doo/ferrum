//! Tools the agent can call: built-ins scoped to the project root (see
//! [`sandbox`]), the host app's own (see [`crate::host`]) and tools from
//! MCP servers. Writes go through the session's [`ChangeSet`].

pub mod builtin;
pub mod runner;
pub mod sandbox;
pub mod web_search;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::changeset::ChangeSet;
use crate::host::HostTool;
use crate::mcp::McpClient;
use crate::modes::Mode;
use crate::provider::ToolSpec;
pub use runner::{CommandOutput, CommandRunner, ProcessRunner};
pub use sandbox::{Sandbox, SandboxError};

/// What a tool does, for modes and permissions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    Read,
    Write,
    Execute,
    /// An MCP server's tool: unknown effects.
    External,
    /// Plan mode's `write_plan`.
    Plan,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolDef {
    pub spec: ToolSpec,
    pub access: Access,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolOutput {
    pub text: String,
    pub is_error: bool,
    /// Files written (relative), for the changes list.
    #[serde(default)]
    pub changed: Vec<PathBuf>,
}

impl ToolOutput {
    pub fn ok(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    pub fn error(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: true,
            changed: Vec::new(),
        }
    }
}

/// What tools run against.
#[derive(Clone)]
pub struct ToolContext {
    pub sandbox: Sandbox,
    pub changes: Arc<Mutex<ChangeSet>>,
    pub runner: Arc<dyn CommandRunner>,
}

struct McpTool {
    def: ToolDef,
    client: Arc<McpClient>,
    remote_name: String,
}

/// Built-ins, the host app's tools and MCP tools (named
/// `mcp__<server>__<tool>`). Without a project only `write_plan` of the
/// built-ins is offered.
pub struct ToolRegistry {
    mcp: Vec<McpTool>,
    host: Vec<Arc<dyn HostTool>>,
    files: bool,
    /// The opt-in `web_search` tool's provider.
    web: Option<Arc<dyn web_search::SearchProvider>>,
}

impl Default for ToolRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self {
            mcp: Vec::new(),
            host: Vec::new(),
            files: true,
            web: None,
        }
    }

    /// Offers `web_search`, answered by `provider`.
    #[must_use]
    pub fn with_web_search(mut self, provider: Arc<dyn web_search::SearchProvider>) -> Self {
        self.web = Some(provider);
        self
    }

    /// No project: the file and shell built-ins are left out.
    #[must_use]
    pub fn without_files(mut self) -> Self {
        self.files = false;
        self
    }

    /// Adds the host app's tools.
    #[must_use]
    pub fn with_host(mut self, tools: Vec<Arc<dyn HostTool>>) -> Self {
        self.host = tools;
        self
    }

    /// Adds a connected MCP server's tools.
    pub fn add_mcp(&mut self, server: &str, client: Arc<McpClient>, tools: Vec<ToolSpec>) {
        for tool in tools {
            let name = format!("mcp__{}__{}", sanitize(server), sanitize(&tool.name));
            self.mcp.push(McpTool {
                def: ToolDef {
                    spec: ToolSpec {
                        name,
                        description: tool.description,
                        input_schema: tool.input_schema,
                    },
                    access: Access::External,
                },
                client: client.clone(),
                remote_name: tool.name,
            });
        }
    }

    /// Every tool, regardless of mode.
    pub fn all(&self) -> Vec<ToolDef> {
        builtin::defs()
            .into_iter()
            .filter(|t| self.files || t.spec.name == builtin::WRITE_PLAN)
            .chain(self.web.as_ref().map(|_| builtin::web_search_def()))
            .chain(self.host.iter().map(|t| t.def()))
            .chain(self.mcp.iter().map(|t| t.def.clone()))
            .collect()
    }

    /// A short card title for a call (the host tool's own, else
    /// [`title`]).
    pub fn title(&self, name: &str, input: &Value) -> String {
        match self.host.iter().find(|t| t.def().spec.name == name) {
            Some(tool) => tool.title(input),
            None => title(name, input),
        }
    }

    /// The tools `mode` offers the model.
    pub fn for_mode(&self, mode: Mode) -> Vec<ToolDef> {
        self.all()
            .into_iter()
            .filter(|t| mode.allows(t.access))
            .collect()
    }

    pub fn access(&self, name: &str) -> Option<Access> {
        self.all()
            .into_iter()
            .find(|t| t.spec.name == name)
            .map(|t| t.access)
    }

    pub async fn call(&self, ctx: &ToolContext, name: &str, input: Value) -> ToolOutput {
        if let Some(tool) = self.host.iter().find(|t| t.def().spec.name == name) {
            return tool.call(input).await;
        }
        if let Some(tool) = self.mcp.iter().find(|t| t.def.spec.name == name) {
            return match tool.client.call_tool(&tool.remote_name, input).await {
                Ok(output) => output,
                Err(e) => ToolOutput::error(e.to_string()),
            };
        }
        if name == builtin::WEB_SEARCH {
            return match &self.web {
                Some(provider) => builtin::web_search(provider.as_ref(), &input).await,
                None => ToolOutput::error("web search is turned off"),
            };
        }
        if !self.files && name != builtin::WRITE_PLAN {
            return ToolOutput::error(format!("Unknown tool `{name}`: there is no project here."));
        }
        builtin::run(ctx, name, input).await
    }
}

fn sanitize(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// A short card title for a tool call: "Read src/main.rs", "Run `ls`".
pub fn title(name: &str, input: &Value) -> String {
    let arg = |key: &str| input[key].as_str().unwrap_or_default().to_string();
    match name {
        "read_file" => format!("Read {}", arg("path")),
        "list_dir" => format!("List {}", input["path"].as_str().unwrap_or(".")),
        "grep" => format!("Search “{}”", arg("pattern")),
        "codebase_search" => format!("Search code for “{}”", arg("query")),
        "edit_file" => format!("Edit {}", arg("path")),
        "write_file" => format!("Write {}", arg("path")),
        "delete_file" => format!("Delete {}", arg("path")),
        "run_command" => format!("Run `{}`", arg("command")),
        "git_status" => "Git status".into(),
        "git_diff" => "Git diff".into(),
        "write_plan" => "Write plan".into(),
        "web_search" => format!("Search the web for “{}”", arg("query")),
        other => match other.strip_prefix("mcp__") {
            Some(rest) => format!("MCP {}", rest.replacen("__", ": ", 1)),
            None => other.to_string(),
        },
    }
}
