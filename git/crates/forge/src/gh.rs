//! The GitHub CLI as a token source: the active account's token, a named
//! account's token, and the list of accounts logged in on a host (people
//! with work and personal accounts on github.com have several).

use ferrumgit_domain::Secret;
use std::sync::Arc;

/// What one `gh` run printed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GhOutput {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Runs `gh` with arguments; `None` when it cannot be started (not
/// installed). The app runs the real CLI; tests answer from a script.
pub type GhRunner = Arc<dyn Fn(&[String]) -> Option<GhOutput> + Send + Sync>;

/// The real `gh`, never prompting.
#[must_use]
pub fn gh_runner() -> GhRunner {
    Arc::new(run_gh)
}

/// Runs the real `gh`. Blocks: call it from a blocking thread.
#[must_use]
pub fn run_gh(args: &[String]) -> Option<GhOutput> {
    let output = std::process::Command::new("gh")
        .args(args)
        .env("GH_PROMPT_DISABLED", "1")
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    Some(GhOutput {
        success: output.status.success(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

/// `gh auth token --hostname <host> [--user <login>]`.
#[must_use]
pub fn gh_token_args(host: &str, user: Option<&str>) -> Vec<String> {
    let mut args: Vec<String> = ["auth", "token", "--hostname", host]
        .map(str::to_owned)
        .into();
    if let Some(user) = user {
        args.extend(["--user".to_owned(), user.to_owned()]);
    }
    args
}

/// The token of `user` on `host`, or of the active account when `user` is
/// `None`; `None` when gh is missing or has no such login. Blocks.
#[must_use]
pub fn gh_token(run: &GhRunner, host: &str, user: Option<&str>) -> Option<Secret> {
    let out = run(&gh_token_args(host, user))?;
    if !out.success {
        return None;
    }
    let token = out.stdout.trim();
    (!token.is_empty() && !token.contains(char::is_whitespace)).then(|| Secret::new(token))
}

/// The accounts gh is logged in with on `host`, active first. Uses
/// `gh auth status --json hosts` where gh supports it, else parses the
/// text report (older gh prints it to stderr and has no `--json`). Blocks;
/// empty when gh is missing or logged out.
#[must_use]
pub fn gh_accounts(run: &GhRunner, host: &str) -> Vec<String> {
    let text: Vec<String> = ["auth", "status", "--hostname", host]
        .map(str::to_owned)
        .into();
    let mut json = text.clone();
    json.extend(["--json".to_owned(), "hosts".to_owned()]);
    if let Some(out) = run(&json)
        && out.success
        && let Some(accounts) = parse_gh_accounts_json(host, &out.stdout)
    {
        return accounts;
    }
    run(&text).map_or_else(Vec::new, |out| {
        parse_gh_accounts_text(host, &format!("{}\n{}", out.stdout, out.stderr))
    })
}

/// Active first, then the rest in order, without duplicates.
fn ordered(mut accounts: Vec<(String, bool)>) -> Vec<String> {
    accounts.sort_by_key(|(_, active)| !active);
    let mut out: Vec<String> = Vec::new();
    for (login, _) in accounts {
        if !login.is_empty() && !out.contains(&login) {
            out.push(login);
        }
    }
    out
}

/// `{"hosts":{"github.com":[{"login":"me","active":true,"state":"success"}]}}`;
/// `None` when it is not that shape. Accounts whose login failed are skipped.
#[must_use]
pub fn parse_gh_accounts_json(host: &str, json: &str) -> Option<Vec<String>> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let hosts = v.get("hosts")?.as_object()?;
    let accounts = hosts
        .iter()
        .filter(|(h, _)| h.eq_ignore_ascii_case(host))
        .filter_map(|(_, list)| list.as_array())
        .flatten()
        .filter(|a| {
            a.get("state")
                .and_then(serde_json::Value::as_str)
                .is_none_or(|s| s == "success")
        })
        .filter_map(|a| {
            let login = a.get("login")?.as_str()?.trim().to_owned();
            let active = a
                .get("active")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            Some((login, active))
        })
        .collect();
    Some(ordered(accounts))
}

/// The text of `gh auth status`: `✓ Logged in to github.com account me (keyring)`
/// followed by `- Active account: true` (gh 2.40+), or `… as me (…)` (older
/// gh, one account per host). Other hosts and failed logins are skipped.
#[must_use]
pub fn parse_gh_accounts_text(host: &str, text: &str) -> Vec<String> {
    let mut accounts: Vec<(String, bool)> = Vec::new();
    let mut current: Option<usize> = None;
    for line in text.lines().map(str::trim) {
        if let Some((_, rest)) = line.split_once("Logged in to ") {
            current = None;
            let mut words = rest.split_whitespace();
            let on_host = words.next().is_some_and(|h| h.eq_ignore_ascii_case(host));
            let (kind, login) = match (words.next(), words.next()) {
                (Some(kind @ ("account" | "as")), Some(login)) => (kind, login),
                _ => continue,
            };
            if on_host {
                accounts.push((login.to_owned(), kind == "as"));
                current = Some(accounts.len() - 1);
            }
        } else if line.contains("log in to ") {
            current = None;
        } else if let Some(i) = current
            && let Some((_, v)) = line.split_once("Active account:")
        {
            accounts[i].1 = v.trim() == "true";
        }
    }
    ordered(accounts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn token_args_name_the_account() {
        assert_eq!(gh_token_args("ghe.corp", None)[3], "ghe.corp");
        assert_eq!(gh_token_args("ghe.corp", None).len(), 4);
        assert_eq!(
            gh_token_args("github.com", Some("work"))[4..],
            ["--user", "work"]
        );
    }

    #[test]
    fn reads_accounts_from_json() {
        let json = r#"{"hosts":{"github.com":[
            {"state":"success","active":false,"host":"github.com","login":"home"},
            {"state":"success","active":true,"host":"github.com","login":"work"},
            {"state":"error","active":false,"host":"github.com","login":"old"}],
            "ghe.corp":[{"state":"success","active":true,"login":"corp"}]}}"#;
        assert_eq!(
            parse_gh_accounts_json("github.com", json),
            Some(vec!["work".to_owned(), "home".to_owned()])
        );
        assert_eq!(
            parse_gh_accounts_json("GHE.corp", json),
            Some(vec!["corp".to_owned()])
        );
        assert_eq!(parse_gh_accounts_json("x.org", json), Some(vec![]));
        assert_eq!(parse_gh_accounts_json("github.com", "not json"), None);
    }

    #[test]
    fn reads_accounts_from_text_reports() {
        let new = "github.com
  \u{2713} Logged in to github.com account home (keyring)
  - Active account: false
  - Git operations protocol: ssh
  - Token: gho_************************************

  \u{2713} Logged in to github.com account work (keyring)
  - Active account: true
  X Failed to log in to github.com account gone (default)
  - Active account: false

ghe.corp
  \u{2713} Logged in to ghe.corp account corp (keyring)
  - Active account: true
";
        assert_eq!(parse_gh_accounts_text("github.com", new), ["work", "home"]);
        assert_eq!(parse_gh_accounts_text("ghe.corp", new), ["corp"]);
        let old = "github.com
  \u{2713} Logged in to github.com as octo (/home/me/.config/gh/hosts.yml)
  \u{2713} Git operations for github.com configured to use https protocol.
";
        assert_eq!(parse_gh_accounts_text("github.com", old), ["octo"]);
        assert!(
            parse_gh_accounts_text("github.com", "You are not logged into any GitHub hosts.")
                .is_empty()
        );
    }

    #[test]
    fn asks_for_json_then_falls_back_to_text() {
        let calls: Arc<Mutex<Vec<Vec<String>>>> = Arc::default();
        let seen = calls.clone();
        // An old gh: no --json, report on stderr, exit 1 when a login is bad.
        let run: GhRunner = Arc::new(move |args: &[String]| {
            seen.lock().expect("lock").push(args.to_vec());
            let out = if args.iter().any(|a| a == "--json") {
                GhOutput {
                    stderr: "unknown flag: --json".into(),
                    ..GhOutput::default()
                }
            } else if args[1] == "token" {
                GhOutput {
                    success: true,
                    stdout: format!("tok-{}\n", args.get(5).map_or("active", String::as_str)),
                    ..GhOutput::default()
                }
            } else {
                GhOutput {
                    stderr: "github.com\n  \u{2713} Logged in to github.com as octo (keyring)\n"
                        .into(),
                    ..GhOutput::default()
                }
            };
            Some(out)
        });
        assert_eq!(gh_accounts(&run, "github.com"), ["octo"]);
        assert_eq!(calls.lock().expect("lock").len(), 2);
        let token = |user| gh_token(&run, "github.com", user).map(|t| t.expose().to_owned());
        assert_eq!(token(Some("octo")).as_deref(), Some("tok-octo"));
        assert_eq!(token(None).as_deref(), Some("tok-active"));
        let missing: GhRunner = Arc::new(|_: &[String]| None);
        assert!(gh_accounts(&missing, "github.com").is_empty());
        assert!(gh_token(&missing, "github.com", None).is_none());
    }
}
