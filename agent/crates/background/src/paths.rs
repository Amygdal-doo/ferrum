//! Where background agents keep their files. Each folder can be moved with
//! an environment variable (tests point them at temporary folders):
//!
//! - state: `~/.ferrum/agent/background` (`$FERRUM_BACKGROUND_HOME`, else
//!   under `$FERRUM_AGENT_HOME`);
//! - worktrees: `~/.ferrum/worktrees/<repo>-<hash>/<id>`
//!   (`$FERRUM_WORKTREES_HOME`).

use std::path::{Path, PathBuf};

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn ferrum_home() -> PathBuf {
    directories::BaseDirs::new()
        .map(|b| b.home_dir().to_path_buf())
        .unwrap_or_else(std::env::temp_dir)
        .join(".ferrum")
}

/// `tasks.json` and `logs/`.
pub fn background_home() -> PathBuf {
    env_dir("FERRUM_BACKGROUND_HOME")
        .unwrap_or_else(|| ferrumagent_core::paths::agent_home().join("background"))
}

/// The FerrumChat home background sessions use (threads, permissions):
/// apart from the interactive chat's, so a tool the user allowed "always"
/// there does not run unattended here.
pub fn sessions_home(background_home: &Path) -> PathBuf {
    background_home.join("agent")
}

/// Where worktrees are made when the repository does not keep them.
pub fn worktrees_home() -> PathBuf {
    env_dir("FERRUM_WORKTREES_HOME").unwrap_or_else(|| ferrum_home().join("worktrees"))
}

/// `<repo name>-<hash of its path>`, stable per repository.
pub fn repo_key(repo: &Path) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(repo.to_string_lossy().as_bytes());
    let hash: String = digest.iter().take(6).map(|b| format!("{b:02x}")).collect();
    let name: String = repo
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    format!("{name}-{hash}")
}
