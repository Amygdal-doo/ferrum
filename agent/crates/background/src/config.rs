//! A repository's settings for background agents, from
//! `.ferrum/agents.toml` at its top folder (all optional):
//!
//! ```toml
//! setup = ["pnpm install"]          # run in each new worktree, in order
//! max_parallel = 2                  # at most this many tasks of this repo at once
//! branch_prefix = "ferrum/agent"    # branches are <prefix>/<slug>-<id>
//! worktrees = "home"                # or "repo": .ferrum/worktrees/ inside it
//! allow_commands = ["cargo test", "pnpm lint"]
//!
//! [env]
//! RUST_LOG = "info"
//! ```
//!
//! `allow_commands` is what the agent may run without anyone watching: a
//! command runs when it equals an entry, or starts with an entry followed
//! by a space and has no shell operators (`;`, `&`, `|`, `` ` ``, `$`,
//! `<`, `>`, parentheses, newlines). Anything else waits for the user.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const DEFAULT_BRANCH_PREFIX: &str = "ferrum/agent";

/// Where a repository's task worktrees live.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorktreeLocation {
    /// `~/.ferrum/worktrees/<repo>-<hash>/<id>`.
    #[default]
    Home,
    /// `<repo>/.ferrum/worktrees/<id>` (added to `.git/info/exclude`).
    Repo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RepoAgentsConfig {
    pub setup: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub max_parallel: Option<usize>,
    pub branch_prefix: String,
    pub worktrees: WorktreeLocation,
    pub allow_commands: Vec<String>,
}

impl Default for RepoAgentsConfig {
    fn default() -> Self {
        Self {
            setup: Vec::new(),
            env: BTreeMap::new(),
            max_parallel: None,
            branch_prefix: DEFAULT_BRANCH_PREFIX.into(),
            worktrees: WorktreeLocation::Home,
            allow_commands: Vec::new(),
        }
    }
}

/// `<repo>/.ferrum/agents.toml`.
pub fn config_file(repo: &Path) -> PathBuf {
    repo.join(".ferrum").join("agents.toml")
}

impl RepoAgentsConfig {
    /// The repository's settings; defaults when there is no file, an error
    /// when it does not parse (a typo must not silently drop the
    /// allowlist or the setup).
    pub fn load(repo: &Path) -> Result<Self, String> {
        let file = config_file(repo);
        match std::fs::read_to_string(&file) {
            Ok(text) => Self::parse(&text).map_err(|e| format!("{}: {e}", file.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("{}: {e}", file.display())),
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let mut config: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        if config.branch_prefix.trim_matches('/').is_empty() {
            config.branch_prefix = DEFAULT_BRANCH_PREFIX.into();
        }
        if config.max_parallel == Some(0) {
            return Err("max_parallel must be at least 1".into());
        }
        Ok(config)
    }

    /// Whether `command` may run unattended.
    pub fn allows_command(&self, command: &str) -> bool {
        let command = command.trim();
        if command.is_empty() {
            return false;
        }
        let operators = command.chars().any(|c| {
            matches!(
                c,
                ';' | '&' | '|' | '`' | '$' | '<' | '>' | '(' | ')' | '\n' | '\r'
            )
        });
        self.allow_commands.iter().any(|entry| {
            let entry = entry.trim();
            !entry.is_empty()
                && (command == entry
                    || (!operators
                        && command
                            .strip_prefix(entry)
                            .is_some_and(|rest| rest.starts_with(' '))))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_is_default() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = RepoAgentsConfig::load(dir.path()).expect("load");
        assert_eq!(config, RepoAgentsConfig::default());
        assert_eq!(config.branch_prefix, "ferrum/agent");
    }

    #[test]
    fn parses_a_full_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join(".ferrum")).expect("mkdir");
        std::fs::write(
            config_file(dir.path()),
            r#"
setup = ["pnpm install", "cargo fetch"]
max_parallel = 2
branch_prefix = "bots/"
worktrees = "repo"
allow_commands = ["cargo test"]

[env]
RUST_LOG = "info"
"#,
        )
        .expect("write");
        let config = RepoAgentsConfig::load(dir.path()).expect("load");
        assert_eq!(config.setup, ["pnpm install", "cargo fetch"]);
        assert_eq!(config.max_parallel, Some(2));
        assert_eq!(config.branch_prefix, "bots/");
        assert_eq!(config.worktrees, WorktreeLocation::Repo);
        assert_eq!(config.env["RUST_LOG"], "info");
    }

    #[test]
    fn bad_files_are_errors() {
        assert!(RepoAgentsConfig::parse("setup = 3").is_err());
        assert!(RepoAgentsConfig::parse("max_parallel = 0").is_err());
        assert!(RepoAgentsConfig::parse("allow_comands = []").is_err());
        assert_eq!(
            RepoAgentsConfig::parse("branch_prefix = '/'")
                .expect("parse")
                .branch_prefix,
            DEFAULT_BRANCH_PREFIX
        );
    }

    #[test]
    fn command_allowlist() {
        let config = RepoAgentsConfig {
            allow_commands: vec!["cargo test".into(), "ls".into(), "a && b".into()],
            ..RepoAgentsConfig::default()
        };
        assert!(config.allows_command("cargo test"));
        assert!(config.allows_command("  cargo test -p foo "));
        assert!(config.allows_command("a && b"), "an exact entry");
        assert!(!config.allows_command("cargo testx"));
        assert!(!config.allows_command("cargo test; rm -rf /"));
        assert!(!config.allows_command("cargo test && rm -rf /"));
        assert!(!config.allows_command("cargo test $(rm -rf /)"));
        assert!(!config.allows_command("ls > out"));
        assert!(!config.allows_command("a && b && c"));
        assert!(!config.allows_command("rm -rf /"));
        assert!(!config.allows_command(""));
        assert!(!RepoAgentsConfig::default().allows_command("ls"));
    }
}
