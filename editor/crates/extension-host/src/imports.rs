//! The host side of the `worktree`, `http`, `process` and `ui` imports.
//! Every call is checked against the capabilities the user granted; a
//! denied call returns an error to the extension (it never traps).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ferrumeditor_core::extensions::capabilities::Capabilities;
use ferrumeditor_core::extensions::manifest::safe_relative;
use ferrumeditor_core::lsp::servers::find_program;
use wasmtime::StoreContextMut;
use wasmtime::component::Linker;

use crate::state::State;

/// The largest `http-get` body (a download goes to a file instead).
const MAX_BODY: u64 = 64 << 20;
const HTTP_TIMEOUT: Duration = Duration::from_secs(60);

/// What one extension may touch.
#[derive(Debug, Clone)]
pub struct Grants {
    pub extension: String,
    pub granted: Capabilities,
    pub worktree: Option<PathBuf>,
    pub work_dir: PathBuf,
    /// `PATH` for `which` and `spawn`.
    pub path_env: String,
}

fn denied(what: &str, grants: &Grants) -> String {
    format!(
        "{what}: not allowed (the user did not grant it to {})",
        grants.extension
    )
}

/// `path` inside `root`, also after following links.
fn inside(root: &Path, path: &str) -> Result<PathBuf, String> {
    if !safe_relative(path) {
        return Err(format!(
            "`{path}` must be a relative path inside the folder"
        ));
    }
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let full = root
        .join(path)
        .canonicalize()
        .map_err(|e| format!("{path}: {e}"))?;
    if full.starts_with(&root) {
        Ok(full)
    } else {
        Err(format!("`{path}` leads outside the folder"))
    }
}

pub fn read_file(grants: &Grants, path: &str) -> Result<String, String> {
    if !grants.granted.can_read_worktree() {
        return Err(denied("read-file", grants));
    }
    let root = grants
        .worktree
        .as_deref()
        .ok_or("read-file: no project is open")?;
    std::fs::read_to_string(inside(root, path)?).map_err(|e| format!("{path}: {e}"))
}

pub fn which(grants: &Grants, program: &str) -> Option<String> {
    if !grants.granted.allows_process(program) {
        return None;
    }
    find_program(program, &grants.path_env).map(|p| p.to_string_lossy().to_string())
}

/// The URL, if its host is on the allowlist.
fn allowed_url(grants: &Grants, url: &str) -> Result<url::Url, String> {
    let parsed = url::Url::parse(url).map_err(|e| format!("{url}: {e}"))?;
    if !matches!(parsed.scheme(), "https" | "http") {
        return Err(format!("{url}: only http and https"));
    }
    let host = parsed.host_str().unwrap_or_default();
    if !grants.granted.allows_host(host) {
        return Err(denied(&format!("connecting to {host}"), grants));
    }
    Ok(parsed)
}

/// A reqwest error with its causes (the redirect policy's reason).
fn describe(url: &url::Url, error: &reqwest::Error) -> String {
    let mut text = format!("{url}: {error}");
    let mut source = std::error::Error::source(error);
    while let Some(cause) = source {
        text.push_str(&format!(": {cause}"));
        source = cause.source();
    }
    text
}

fn client(grants: &Grants) -> Result<reqwest::blocking::Client, String> {
    let granted = grants.granted.clone();
    // Redirects must stay on the allowlist too.
    let policy = reqwest::redirect::Policy::custom(move |attempt| {
        let host = attempt.url().host_str().unwrap_or_default().to_string();
        if attempt.previous().len() > 5 {
            attempt.error("too many redirects")
        } else if granted.allows_host(&host) {
            attempt.follow()
        } else {
            attempt.error(format!("redirect to {host}: not allowed"))
        }
    });
    reqwest::blocking::Client::builder()
        .redirect(policy)
        .timeout(HTTP_TIMEOUT)
        .user_agent("FerrumIDE extension host")
        .build()
        .map_err(|e| e.to_string())
}

fn get(grants: &Grants, url: &str) -> Result<reqwest::blocking::Response, String> {
    let url = allowed_url(grants, url)?;
    let response = client(grants)?
        .get(url.clone())
        .send()
        .map_err(|e| describe(&url, &e))?;
    if !response.status().is_success() {
        return Err(format!("{url}: HTTP {}", response.status()));
    }
    Ok(response)
}

pub fn http_get(grants: &Grants, url: &str) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    get(grants, url)?
        .take(MAX_BODY + 1)
        .read_to_end(&mut body)
        .map_err(|e| format!("{url}: {e}"))?;
    if body.len() as u64 > MAX_BODY {
        return Err(format!("{url}: more than {} MB", MAX_BODY >> 20));
    }
    Ok(body)
}

pub fn download_file(grants: &Grants, url: &str, path: &str) -> Result<(), String> {
    if !safe_relative(path) {
        return Err(format!("`{path}` must be relative to the work folder"));
    }
    let target = grants.work_dir.join(path);
    let mut response = get(grants, url)?;
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    // Checked again now that the folders exist (no links out).
    let parent = target.parent().unwrap_or(&grants.work_dir);
    let work = grants.work_dir.canonicalize().map_err(|e| e.to_string())?;
    if !parent.canonicalize().is_ok_and(|p| p.starts_with(&work)) {
        return Err(format!("`{path}` leads outside the work folder"));
    }
    let mut file = std::fs::File::create(&target).map_err(|e| format!("{path}: {e}"))?;
    response
        .copy_to(&mut file)
        .map_err(|e| format!("{url}: {e}"))?;
    Ok(())
}

pub fn spawn(
    grants: &Grants,
    program: &str,
    args: &[String],
) -> Result<(i32, String, String), String> {
    if !grants.granted.allows_process(program) {
        return Err(denied(&format!("running `{program}`"), grants));
    }
    let path = find_program(program, &grants.path_env)
        .ok_or_else(|| format!("`{program}` is not installed"))?;
    let dir = grants.worktree.as_deref().unwrap_or(&grants.work_dir);
    let output = std::process::Command::new(path)
        .args(args)
        .current_dir(dir)
        .env("PATH", &grants.path_env)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("{program}: {e}"))?;
    Ok((
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
    ))
}

type Cx<'a> = StoreContextMut<'a, State>;

/// Adds the imports to `linker`.
pub fn add_to_linker(linker: &mut Linker<State>) -> anyhow::Result<()> {
    let mut worktree = linker.instance("ferrum:extension/worktree@0.1.0")?;
    worktree.func_wrap("read-file", |cx: Cx, (path,): (String,)| {
        Ok((read_file(&cx.data().grants, &path),))
    })?;
    worktree.func_wrap("which", |cx: Cx, (program,): (String,)| {
        Ok((which(&cx.data().grants, &program),))
    })?;
    let mut http = linker.instance("ferrum:extension/http@0.1.0")?;
    http.func_wrap("http-get", |cx: Cx, (url,): (String,)| {
        Ok((http_get(&cx.data().grants, &url),))
    })?;
    http.func_wrap("download-file", |cx: Cx, (url, path): (String, String)| {
        Ok((download_file(&cx.data().grants, &url, &path),))
    })?;
    let mut process = linker.instance("ferrum:extension/process@0.1.0")?;
    process.func_wrap("spawn", |cx: Cx, (program, args): (String, Vec<String>)| {
        Ok((spawn(&cx.data().grants, &program, &args),))
    })?;
    let mut ui = linker.instance("ferrum:extension/ui@0.1.0")?;
    ui.func_wrap("log", |mut cx: Cx, (message,): (String,)| {
        cx.data_mut().messages.push_log(message);
        Ok(())
    })?;
    ui.func_wrap("notify", |mut cx: Cx, (message,): (String,)| {
        cx.data_mut().messages.push_notification(message);
        Ok(())
    })?;
    Ok(())
}
