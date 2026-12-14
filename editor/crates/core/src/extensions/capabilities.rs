//! What an extension may do beyond its declarative files, as asked in
//! `[capabilities]` and as granted by the user (`state.toml`):
//!
//! ```toml
//! [capabilities]
//! fs = ["worktree:read"]            # or "worktree:write" (implies read)
//! network = ["api.github.com", "*.crates.io"]
//! process = ["rust-analyzer"]       # programs it may start
//! ```
//!
//! The user grants capabilities at install. An update that asks for more
//! than was granted ([`Capabilities::widening`]) asks again; until then
//! the extension stays inactive.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

pub const WORKTREE_READ: &str = "worktree:read";
pub const WORKTREE_WRITE: &str = "worktree:write";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Capabilities {
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub fs: BTreeSet<String>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub network: BTreeSet<String>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub process: BTreeSet<String>,
}

impl Capabilities {
    pub fn is_empty(&self) -> bool {
        self.fs.is_empty() && self.network.is_empty() && self.process.is_empty()
    }

    /// Problems with the requested values (unknown fs access, hosts with a
    /// scheme or path, program paths).
    pub fn validate(&self) -> Vec<String> {
        let mut problems = Vec::new();
        for fs in &self.fs {
            if fs != WORKTREE_READ && fs != WORKTREE_WRITE {
                problems.push(format!(
                    "capabilities.fs: `{fs}` is not `{WORKTREE_READ}` or `{WORKTREE_WRITE}`"
                ));
            }
        }
        for host in &self.network {
            if !valid_host(host) {
                problems.push(format!(
                    "capabilities.network: `{host}` is not a host name (no scheme, port or path)"
                ));
            }
        }
        for program in &self.process {
            if program.is_empty() || program.contains(['/', '\\']) || program.trim() != program {
                problems.push(format!(
                    "capabilities.process: `{program}` must be a program name, not a path"
                ));
            }
        }
        problems
    }

    pub fn can_read_worktree(&self) -> bool {
        self.fs.contains(WORKTREE_READ) || self.can_write_worktree()
    }

    pub fn can_write_worktree(&self) -> bool {
        self.fs.contains(WORKTREE_WRITE)
    }

    /// Whether the allowlist lets the extension reach `host`.
    pub fn allows_host(&self, host: &str) -> bool {
        let host = host.to_ascii_lowercase();
        self.network
            .iter()
            .any(|pattern| host_matches(pattern, &host))
    }

    pub fn allows_process(&self, program: &str) -> bool {
        self.process.contains(program)
    }

    /// What `self` asks for that `granted` does not cover (empty: nothing
    /// new to ask).
    pub fn widening(&self, granted: &Capabilities) -> Capabilities {
        let fs = self
            .fs
            .iter()
            .filter(|fs| match fs.as_str() {
                WORKTREE_READ => !granted.can_read_worktree(),
                _ => !granted.fs.contains(*fs),
            })
            .cloned()
            .collect();
        let network = self
            .network
            .iter()
            .filter(|host| {
                !granted
                    .network
                    .iter()
                    .any(|pattern| host_matches(pattern, &host.to_ascii_lowercase()))
            })
            .cloned()
            .collect();
        let process = self.process.difference(&granted.process).cloned().collect();
        Capabilities {
            fs,
            network,
            process,
        }
    }

    /// Whether `granted` covers everything `self` asks for.
    pub fn is_covered_by(&self, granted: &Capabilities) -> bool {
        self.widening(granted).is_empty()
    }

    /// Everything in `self` or `other`.
    pub fn union(&self, other: &Capabilities) -> Capabilities {
        Capabilities {
            fs: self.fs.union(&other.fs).cloned().collect(),
            network: self.network.union(&other.network).cloned().collect(),
            process: self.process.union(&other.process).cloned().collect(),
        }
    }

    /// One line per capability, for the grant dialog.
    pub fn describe(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if self.can_write_worktree() {
            lines.push("Read and write files in the open project".to_string());
        } else if self.can_read_worktree() {
            lines.push("Read files in the open project".to_string());
        }
        for host in &self.network {
            lines.push(format!("Connect to {host}"));
        }
        for program in &self.process {
            lines.push(format!("Run the program `{program}`"));
        }
        lines
    }
}

fn valid_host(host: &str) -> bool {
    let bare = host.strip_prefix("*.").unwrap_or(host);
    !bare.is_empty()
        && bare.contains('.')
        && bare
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
        && !bare.starts_with(['.', '-'])
        && !bare.ends_with(['.', '-'])
}

/// `example.com` matches only itself; `*.example.com` matches its
/// subdomains (not `example.com`).
fn host_matches(pattern: &str, host: &str) -> bool {
    let pattern = pattern.to_ascii_lowercase();
    match pattern.strip_prefix("*.") {
        Some(domain) => host
            .strip_suffix(domain)
            .is_some_and(|sub| sub.len() > 1 && sub.ends_with('.')),
        None => pattern == host,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caps(fs: &[&str], network: &[&str], process: &[&str]) -> Capabilities {
        let set = |v: &[&str]| v.iter().map(|s| s.to_string()).collect();
        Capabilities {
            fs: set(fs),
            network: set(network),
            process: set(process),
        }
    }

    #[test]
    fn validates_values() {
        assert!(
            caps(
                &[WORKTREE_READ],
                &["api.github.com", "*.crates.io"],
                &["rg"]
            )
            .validate()
            .is_empty()
        );
        let problems = caps(
            &["home:read"],
            &["https://x.com", "localhost", "a.com/path"],
            &["/bin/sh", ""],
        )
        .validate();
        assert_eq!(problems.len(), 6, "{problems:?}");
    }

    #[test]
    fn hosts_match_exactly_or_by_wildcard() {
        let granted = caps(&[], &["api.github.com", "*.crates.io"], &[]);
        assert!(granted.allows_host("api.github.com"));
        assert!(granted.allows_host("API.GitHub.com"));
        assert!(!granted.allows_host("github.com"));
        assert!(granted.allows_host("static.crates.io"));
        assert!(!granted.allows_host("crates.io"));
        assert!(!granted.allows_host("evilcrates.io"));
    }

    #[test]
    fn widening_finds_only_what_is_new() {
        let granted = caps(&[WORKTREE_WRITE], &["*.github.com"], &["rg"]);
        assert!(caps(&[WORKTREE_READ], &["api.github.com"], &["rg"]).is_covered_by(&granted));
        let wider = caps(
            &[WORKTREE_READ],
            &["api.github.com", "x.dev"],
            &["rg", "node"],
        );
        assert_eq!(wider.widening(&granted), caps(&[], &["x.dev"], &["node"]));
        let read_only = caps(&[WORKTREE_READ], &[], &[]);
        assert_eq!(
            caps(&[WORKTREE_WRITE], &[], &[]).widening(&read_only),
            caps(&[WORKTREE_WRITE], &[], &[])
        );
        assert!(Capabilities::default().is_covered_by(&Capabilities::default()));
    }

    #[test]
    fn describes_for_the_dialog() {
        let lines = caps(&[WORKTREE_READ, WORKTREE_WRITE], &["x.dev"], &["node"]).describe();
        assert_eq!(
            lines,
            [
                "Read and write files in the open project",
                "Connect to x.dev",
                "Run the program `node`"
            ]
        );
    }

    #[test]
    fn round_trips_through_toml() {
        let c = caps(&[WORKTREE_READ], &["x.dev"], &[]);
        let text = toml::to_string(&c).expect("serialize");
        assert!(!text.contains("process"));
        assert_eq!(toml::from_str::<Capabilities>(&text).expect("parse"), c);
    }
}
