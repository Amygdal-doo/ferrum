//! @-mentions: files, folders, an editor selection, the git diff, terminal
//! output (handed over by the host), URLs, symbols (found by the host: a
//! language server or the syntax tree) and the project's documentation
//! sites (`@docs:<name>`, see [`crate::docs`]), resolved into
//! [`Attachment`]s sent with the user's message. Also the picker's
//! suggestions and parsing `@path` tokens typed in the composer.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::thread::Attachment;
use crate::tools::Sandbox;

const FILE_LIMIT: usize = 100 * 1024;
const FOLDER_LIMIT: usize = 300;
/// Bytes downloaded from a web page at most.
const URL_DOWNLOAD_LIMIT: usize = 200 * 1024;
const URL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
/// Lines of a symbol's definition attached at most.
const SYMBOL_LINES: usize = 400;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Mention {
    File {
        path: String,
    },
    Folder {
        path: String,
    },
    Selection {
        path: String,
        start_line: usize,
        end_line: usize,
        text: String,
    },
    GitDiff,
    Terminal {
        title: String,
        text: String,
    },
    Url {
        url: String,
    },
    /// A definition: `path` relative to the project, 1-based lines.
    Symbol {
        name: String,
        /// "function", "struct"… (`kind` is the mention's tag).
        #[serde(rename = "symbol_kind")]
        kind: String,
        path: String,
        start_line: usize,
        end_line: usize,
    },
    /// A page of `.ferrum/docs.toml`.
    Docs {
        name: String,
        url: String,
    },
}

impl Mention {
    /// The chip text: `src/main.rs`, `main.rs:3-9`, `git diff`.
    pub fn label(&self) -> String {
        match self {
            Mention::File { path } => path.clone(),
            Mention::Folder { path } => format!("{}/", path.trim_end_matches('/')),
            Mention::Selection {
                path,
                start_line,
                end_line,
                ..
            } => format!("{path}:{start_line}-{end_line}"),
            Mention::GitDiff => "git diff".into(),
            Mention::Terminal { title, .. } => format!("terminal: {title}"),
            Mention::Url { url } => url.clone(),
            Mention::Symbol {
                name,
                path,
                start_line,
                ..
            } => format!("{name} ({path}:{start_line})"),
            Mention::Docs { name, .. } => format!("docs: {name}"),
        }
    }

    /// Project files it names (relative), for rule globs.
    pub fn files(&self) -> Vec<PathBuf> {
        match self {
            Mention::File { path }
            | Mention::Selection { path, .. }
            | Mention::Symbol { path, .. } => vec![PathBuf::from(path)],
            Mention::Folder { path } => vec![PathBuf::from(path).join("_")],
            _ => Vec::new(),
        }
    }
}

/// The text a mention contributes. Errors become the attachment text so
/// the model (and the user) see what went wrong.
pub async fn resolve(mention: &Mention, sandbox: &Sandbox, http: &reqwest::Client) -> Attachment {
    let label = mention.label();
    let text = match mention {
        Mention::File { path } => read_file(sandbox, path),
        Mention::Folder { path } => list_folder(sandbox, path),
        Mention::Selection {
            path,
            start_line,
            end_line,
            text,
        } => Ok(format!(
            "{path} lines {start_line}-{end_line}:\n```\n{text}\n```"
        )),
        Mention::GitDiff => git_diff(sandbox.root()),
        Mention::Terminal { text, .. } => Ok(crate::tools::runner::tail(text, FILE_LIMIT)),
        Mention::Url { url } => fetch(http, url).await,
        Mention::Symbol {
            name,
            kind,
            path,
            start_line,
            end_line,
        } => read_lines(sandbox, path, *start_line, *end_line).map(|code| {
            format!("{kind} `{name}` in {path} lines {start_line}-{end_line}:\n{code}")
        }),
        Mention::Docs { name, url } => fetch(http, url)
            .await
            .map(|page| format!("Documentation “{name}”: {page}")),
    };
    Attachment {
        label,
        text: text.unwrap_or_else(|e| format!("(could not include: {e})")),
    }
}

fn read_file(sandbox: &Sandbox, path: &str) -> Result<String, String> {
    let abs = sandbox.resolve(path).map_err(|e| e.to_string())?;
    let bytes = std::fs::read(&abs).map_err(|e| e.to_string())?;
    if bytes[..bytes.len().min(8192)].contains(&0) {
        return Err("binary file".into());
    }
    let text = String::from_utf8_lossy(&bytes);
    let mut end = text.len().min(FILE_LIMIT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let more = if end < text.len() {
        "\n…(truncated)"
    } else {
        ""
    };
    Ok(format!("```{path}\n{}{more}\n```", &text[..end]))
}

/// Lines `start..=end` (1-based) of a project file, as a fenced block.
fn read_lines(sandbox: &Sandbox, path: &str, start: usize, end: usize) -> Result<String, String> {
    let abs = sandbox.resolve(path).map_err(|e| e.to_string())?;
    let text = std::fs::read_to_string(&abs).map_err(|e| e.to_string())?;
    let start = start.max(1);
    let end = end.max(start);
    let take = (end - start + 1).min(SYMBOL_LINES);
    let lines: Vec<&str> = text.lines().skip(start - 1).take(take).collect();
    if lines.is_empty() {
        return Err(format!("{path} has no line {start}"));
    }
    let more = if end - start + 1 > take {
        "\n…(truncated)"
    } else {
        ""
    };
    Ok(format!("```{path}\n{}{more}\n```", lines.join("\n")))
}

/// A symbol a host found (language server or syntax tree).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolHit {
    pub name: String,
    /// "function", "struct"…
    pub kind: String,
    /// Relative to the project root.
    pub path: String,
    /// 1-based, inclusive.
    pub start_line: usize,
    pub end_line: usize,
}

impl SymbolHit {
    pub fn mention(&self) -> Mention {
        Mention::Symbol {
            name: self.name.clone(),
            kind: self.kind.clone(),
            path: self.path.clone(),
            start_line: self.start_line,
            end_line: self.end_line.max(self.start_line),
        }
    }

    /// Its picker row.
    pub fn suggestion(&self) -> Suggestion {
        Suggestion {
            mention: self.mention(),
            label: self.name.clone(),
            detail: format!("{} · {}:{}", self.kind, self.path, self.start_line),
        }
    }
}

/// The best `limit` of `hits` for `query` (fuzzy on the name; exact and
/// prefix matches first), without duplicates.
pub fn rank_symbols(mut hits: Vec<SymbolHit>, query: &str, limit: usize) -> Vec<SymbolHit> {
    let q = query.trim().to_lowercase();
    let mut seen = std::collections::HashSet::new();
    hits.retain(|h| seen.insert((h.path.clone(), h.start_line, h.name.clone())));
    let mut scored: Vec<(i64, SymbolHit)> = hits
        .into_iter()
        .filter_map(|h| {
            let name = h.name.to_lowercase();
            let mut score = fuzzy_score(&name, &q)?;
            if name == q {
                score += 10_000;
            } else if name.starts_with(&q) {
                score += 1_000;
            }
            Some((score, h))
        })
        .collect();
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.name.cmp(&b.1.name))
            .then_with(|| a.1.path.cmp(&b.1.path))
    });
    scored.into_iter().take(limit).map(|(_, h)| h).collect()
}

fn list_folder(sandbox: &Sandbox, path: &str) -> Result<String, String> {
    let abs = sandbox.resolve(path).map_err(|e| e.to_string())?;
    if !abs.is_dir() {
        return Err("not a folder".into());
    }
    let mut out = String::new();
    for (i, entry) in ignore::WalkBuilder::new(&abs)
        .max_depth(Some(3))
        .build()
        .flatten()
        .filter(|e| e.depth() > 0)
        .enumerate()
    {
        if i >= FOLDER_LIMIT {
            out.push_str("…\n");
            break;
        }
        out.push_str(&sandbox.display(entry.path()));
        if entry.file_type().is_some_and(|t| t.is_dir()) {
            out.push('/');
        }
        out.push('\n');
    }
    Ok(out)
}

fn git_diff(root: &Path) -> Result<String, String> {
    let output = std::process::Command::new("git")
        .args(["diff", "--no-color", "HEAD"])
        .current_dir(root)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    let diff = String::from_utf8_lossy(&output.stdout).to_string();
    Ok(if diff.trim().is_empty() {
        "No uncommitted changes.".into()
    } else {
        crate::tools::runner::tail(&diff, FILE_LIMIT)
    })
}

/// A web page as text: http(s) only, redirects followed (the client's
/// policy), 10 s, the first 200 KB; HTML is reduced to readable text.
async fn fetch(http: &reqwest::Client, url: &str) -> Result<String, String> {
    let parsed = url::Url::parse(url).map_err(|e| e.to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("only http(s) URLs".into());
    }
    let download = async {
        let mut response = http
            .get(parsed)
            .send()
            .await
            .map_err(|e| e.without_url().to_string())?;
        if !response.status().is_success() {
            return Err(format!("HTTP {}", response.status().as_u16()));
        }
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
            bytes.extend_from_slice(&chunk);
            if bytes.len() >= URL_DOWNLOAD_LIMIT {
                bytes.truncate(URL_DOWNLOAD_LIMIT);
                break;
            }
        }
        Ok((content_type, bytes))
    };
    let (content_type, bytes) = tokio::time::timeout(URL_TIMEOUT, download)
        .await
        .map_err(|_| "timed out after 10 s".to_string())??;
    if content_type.starts_with("image/")
        || content_type.starts_with("audio/")
        || content_type.starts_with("video/")
        || bytes[..bytes.len().min(8192)].contains(&0)
    {
        return Err(format!("not a text page ({content_type})"));
    }
    let text = String::from_utf8_lossy(&bytes).to_string();
    let html = content_type.contains("html")
        || (content_type.is_empty() && text.trim_start().starts_with('<'));
    let text = if html { html_to_text(&text) } else { text };
    let mut end = text.len().min(FILE_LIMIT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let more = if end < text.len() {
        "\n…(truncated)"
    } else {
        ""
    };
    Ok(format!("{url}\n\n{}{more}", &text[..end]))
}

/// Crude HTML → text: the page title first, then the body without
/// scripts, styles and tags; list items as `- `, entities decoded, blank
/// space collapsed.
pub fn html_to_text(html: &str) -> String {
    let replace = |pattern: &str, text: &str, with: &str| -> String {
        regex::Regex::new(pattern)
            .map(|r| r.replace_all(text, with).to_string())
            .unwrap_or_else(|_| text.to_string())
    };
    let title = regex::Regex::new(r"(?is)<title[^>]*>(.*?)</title>")
        .ok()
        .and_then(|r| r.captures(html))
        .and_then(|c| c.get(1))
        .map(|m| decode_entities(&replace(r"(?s)<[^>]+>", m.as_str(), " ")))
        .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
        .unwrap_or_default();
    let text = replace(r"(?s)<!--.*?-->", html, " ");
    let text = replace(
        r"(?is)<(script|style|noscript|svg|head|template)\b[^>]*>.*?</(script|style|noscript|svg|head|template)>",
        &text,
        " ",
    );
    let text = replace(r"(?i)<li\b[^>]*>", &text, "\n- ");
    let text = replace(
        r"(?i)<(br|hr|h[1-6]|/p|/div|/h[1-6]|/nav|/li|/tr|/pre|/blockquote|/section|/article|/header|/footer|/table|/ul|/ol)\b[^>]*>",
        &text,
        "\n",
    );
    let text = decode_entities(&replace(r"(?s)<[^>]+>", &text, " "));
    let mut out = String::new();
    if !title.is_empty() {
        out.push_str(&title);
        out.push('\n');
    }
    for line in text.lines() {
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if !line.is_empty() && line != "-" && line != title {
            out.push_str(&line);
            out.push('\n');
        }
    }
    out
}

/// Named entities that matter for prose, and numeric ones.
fn decode_entities(text: &str) -> String {
    let numeric = regex::Regex::new(r"&#(x[0-9a-fA-F]+|[0-9]+);").map(|r| {
        r.replace_all(text, |c: &regex::Captures| {
            let code = &c[1];
            let n = match code.strip_prefix('x') {
                Some(hex) => u32::from_str_radix(hex, 16).ok(),
                None => code.parse().ok(),
            };
            n.and_then(char::from_u32)
                .map_or_else(|| c[0].to_string(), String::from)
        })
        .to_string()
    });
    numeric
        .unwrap_or_else(|_| text.to_string())
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&mdash;", "—")
        .replace("&ndash;", "–")
        .replace("&hellip;", "…")
        .replace("&amp;", "&")
}

/// A row in the @-mention picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub mention: Mention,
    pub label: String,
    pub detail: String,
}

/// Picker rows for `query`: special entries, then files and folders whose
/// path contains the query's characters in order (best first).
pub fn suggest(root: &Path, query: &str, limit: usize) -> Vec<Suggestion> {
    let q = query.trim().to_lowercase();
    let mut out = Vec::new();
    if q.starts_with("http://") || q.starts_with("https://") {
        out.push(Suggestion {
            mention: Mention::Url {
                url: query.trim().into(),
            },
            label: query.trim().into(),
            detail: "Fetch URL".into(),
        });
        return out;
    }
    if let Some(name) = q.strip_prefix("docs:") {
        out.extend(docs_rows(root, name));
        out.truncate(limit);
        return out;
    }
    if "diff".starts_with(&q) || "git diff".starts_with(&q) {
        out.push(Suggestion {
            mention: Mention::GitDiff,
            label: "git diff".into(),
            detail: "Uncommitted changes".into(),
        });
    }
    if !q.is_empty() && "docs".starts_with(&q) {
        out.extend(docs_rows(root, ""));
    }
    let mut scored: Vec<(i64, Suggestion)> = Vec::new();
    for entry in ignore::WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .filter_entry(|e| e.file_name() != ".git")
        .build()
        .flatten()
        .filter(|e| e.depth() > 0)
        .take(50_000)
    {
        let rel = entry
            .path()
            .strip_prefix(root)
            .unwrap_or(entry.path())
            .to_string_lossy()
            .replace('\\', "/");
        let Some(score) = fuzzy_score(&rel.to_lowercase(), &q) else {
            continue;
        };
        let dir = entry.file_type().is_some_and(|t| t.is_dir());
        let mention = if dir {
            Mention::Folder { path: rel.clone() }
        } else {
            Mention::File { path: rel.clone() }
        };
        scored.push((
            score,
            Suggestion {
                label: mention.label(),
                detail: if dir { "Folder".into() } else { "File".into() },
                mention,
            },
        ));
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.label.cmp(&b.1.label)));
    out.extend(scored.into_iter().map(|(_, s)| s));
    out.truncate(limit);
    out
}

/// The project's documentation sites whose name matches `query`.
fn docs_rows(root: &Path, query: &str) -> Vec<Suggestion> {
    crate::docs::DocsList::load(root)
        .docs
        .into_iter()
        .filter(|d| fuzzy_score(&d.name.to_lowercase(), query).is_some())
        .map(|d| Suggestion {
            label: format!("docs:{}", d.name),
            detail: d.url.clone(),
            mention: Mention::Docs {
                name: d.name,
                url: d.url,
            },
        })
        .collect()
}

/// Subsequence match score: consecutive runs and matches in the file
/// name score higher; shorter paths win ties. `None` when no match.
pub fn fuzzy_score(path: &str, query: &str) -> Option<i64> {
    if query.is_empty() {
        return Some(-(path.len() as i64));
    }
    let name_start = path.rfind('/').map_or(0, |i| i + 1);
    let chars: Vec<char> = path.chars().collect();
    let mut score = 0i64;
    let mut at = 0usize;
    let mut last: Option<usize> = None;
    let mut byte = 0usize;
    let mut offsets = Vec::with_capacity(chars.len());
    for c in &chars {
        offsets.push(byte);
        byte += c.len_utf8();
    }
    for q in query.chars() {
        let found = (at..chars.len()).find(|&i| chars[i] == q)?;
        score += 10;
        if last == Some(found.wrapping_sub(1)) {
            score += 15;
        }
        if offsets[found] >= name_start {
            score += 5;
        }
        last = Some(found);
        at = found + 1;
    }
    if path[name_start..].starts_with(query) {
        score += 50;
    }
    Some(score * 10 - path.len() as i64)
}

/// `@tokens` typed in a message: `@diff`, `@https://…`, or an existing
/// project path.
pub fn parse_inline(root: &Path, text: &str) -> Vec<Mention> {
    let mut out = Vec::new();
    for word in text.split_whitespace() {
        let Some(token) = word.strip_prefix('@') else {
            continue;
        };
        let token = token.trim_end_matches([',', '.', ';', ':', ')', '?', '!']);
        let mention = if token == "diff" || token == "git-diff" {
            Some(Mention::GitDiff)
        } else if token.starts_with("http://") || token.starts_with("https://") {
            Some(Mention::Url { url: token.into() })
        } else if let Some(name) = token.strip_prefix("docs:") {
            crate::docs::DocsList::load(root)
                .get(name)
                .map(|d| Mention::Docs {
                    name: d.name.clone(),
                    url: d.url.clone(),
                })
        } else if !token.is_empty() && !token.contains("..") {
            let path = root.join(token);
            if path.is_dir() {
                Some(Mention::Folder { path: token.into() })
            } else if path.is_file() {
                Some(Mention::File { path: token.into() })
            } else {
                None
            }
        } else {
            None
        };
        if let Some(m) = mention
            && !out.contains(&m)
        {
            out.push(m);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggestions_inline_mentions_and_resolution() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("src/ui")).expect("mkdir");
        std::fs::write(root.join("src/main.rs"), "fn main() {}\n").expect("write");
        std::fs::write(root.join("src/ui/mod.rs"), "").expect("write");
        std::fs::write(root.join("README.md"), "hi").expect("write");

        let found = suggest(root, "main", 5);
        assert_eq!(found[0].label, "src/main.rs");
        let diff = suggest(root, "dif", 5);
        assert_eq!(diff[0].mention, Mention::GitDiff);
        assert!(suggest(root, "zzz", 5).is_empty());
        assert_eq!(
            suggest(root, "https://example.com", 5)[0].mention,
            Mention::Url {
                url: "https://example.com".into()
            }
        );

        let inline = parse_inline(root, "look at @src/main.rs, @src/ui and @diff @nope @../x");
        assert_eq!(
            inline,
            [
                Mention::File {
                    path: "src/main.rs".into()
                },
                Mention::Folder {
                    path: "src/ui".into()
                },
                Mention::GitDiff
            ]
        );

        let sandbox = Sandbox::new(root).expect("sandbox");
        let http = reqwest::Client::new();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");
        let file = rt.block_on(resolve(&inline[0], &sandbox, &http));
        assert!(file.text.contains("fn main()"), "{}", file.text);
        let folder = rt.block_on(resolve(&inline[1], &sandbox, &http));
        assert_eq!(folder.text, "src/ui/mod.rs\n");
        let outside = rt.block_on(resolve(
            &Mention::File {
                path: "../../etc/passwd".into(),
            },
            &sandbox,
            &http,
        ));
        assert!(
            outside.text.starts_with("(could not include"),
            "{}",
            outside.text
        );
        let bad_url = rt.block_on(resolve(
            &Mention::Url {
                url: "file:///etc/passwd".into(),
            },
            &sandbox,
            &http,
        ));
        assert!(bad_url.text.contains("only http(s)"));
    }

    #[test]
    fn symbols_and_docs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("src")).expect("mkdir");
        std::fs::write(
            root.join("src/lib.rs"),
            "use x;\n\npub fn parse_config() {\n    1\n}\n",
        )
        .expect("write");
        let mut docs = crate::docs::DocsList::default();
        docs.add("tokio", "https://docs.rs/tokio").expect("add");
        docs.add("serde", "file-less").ok();
        docs.save(root).expect("save");

        let hit = SymbolHit {
            name: "parse_config".into(),
            kind: "function".into(),
            path: "src/lib.rs".into(),
            start_line: 3,
            end_line: 5,
        };
        let other = SymbolHit {
            name: "ParserConfig".into(),
            start_line: 9,
            ..hit.clone()
        };
        let ranked = rank_symbols(
            vec![
                other.clone(),
                hit.clone(),
                hit.clone(),
                SymbolHit {
                    name: "unrelated".into(),
                    ..hit.clone()
                },
            ],
            "parse_config",
            5,
        );
        assert_eq!(ranked, [hit.clone()][..]);
        assert_eq!(
            rank_symbols(vec![other.clone(), hit.clone()], "parse_c", 5)[0],
            hit
        );
        let row = hit.suggestion();
        assert_eq!(row.detail, "function · src/lib.rs:3");
        assert_eq!(row.mention.label(), "parse_config (src/lib.rs:3)");
        assert_eq!(row.mention.files(), [PathBuf::from("src/lib.rs")]);

        let sandbox = Sandbox::new(root).expect("sandbox");
        let http = reqwest::Client::new();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");
        let attached = rt.block_on(resolve(&row.mention, &sandbox, &http));
        assert_eq!(
            attached.text,
            "function `parse_config` in src/lib.rs lines 3-5:\n```src/lib.rs\npub fn parse_config() {\n    1\n}\n```"
        );
        let missing = rt.block_on(resolve(
            &SymbolHit {
                start_line: 90,
                end_line: 91,
                ..hit
            }
            .mention(),
            &sandbox,
            &http,
        ));
        assert!(
            missing.text.starts_with("(could not include"),
            "{}",
            missing.text
        );

        let tokio_docs = Mention::Docs {
            name: "tokio".into(),
            url: "https://docs.rs/tokio".into(),
        };
        assert_eq!(suggest(root, "docs:tok", 5)[0].mention, tokio_docs);
        assert_eq!(suggest(root, "docs:", 5).len(), 1);
        assert!(suggest(root, "docs:zz", 5).is_empty());
        assert!(
            suggest(root, "do", 5)
                .iter()
                .any(|s| s.mention == tokio_docs)
        );
        assert_eq!(tokio_docs.label(), "docs: tokio");
        assert_eq!(
            parse_inline(root, "read @docs:tokio, not @docs:nope"),
            [tokio_docs]
        );
        let bad = rt.block_on(resolve(
            &Mention::Docs {
                name: "x".into(),
                url: "ftp://x".into(),
            },
            &sandbox,
            &http,
        ));
        assert!(bad.text.contains("only http(s)"), "{}", bad.text);
    }

    #[test]
    fn html_is_reduced_to_text() {
        let text = html_to_text(
            "<html><head><style>a{}</style><script>x()</script></head><body><h1>Title</h1><p>One &amp; two</p></body></html>",
        );
        assert_eq!(text, "Title\nOne & two\n");
        let page = html_to_text(
            "<!doctype html><html><head><title>Docs &mdash; API</title><meta x></head>\
             <body><!-- nav --><nav><a href=\"/\">Home</a></nav>\
             <h2>Install</h2><pre>cargo add x</pre><ul><li>fast</li><li>safe &#x2713;</li></ul>\
             <p>a&nbsp;&lt;b&gt;<br>c &#39;d&#39;</p></body></html>",
        );
        assert_eq!(
            page,
            "Docs — API\nHome\nInstall\ncargo add x\n- fast\n- safe ✓\na <b>\nc 'd'\n"
        );
    }
}
