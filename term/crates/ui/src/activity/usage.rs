//! Token usage of the coding agents, read from the logs they keep anyway:
//! Claude Code (`~/.claude/projects/**/*.jsonl`), Codex
//! (`~/.codex/sessions/**/*.jsonl`, with its rate limits), Gemini CLI
//! (`~/.gemini/tmp/*/chats/*`) and opencode (its SQLite database, through
//! the `sqlite3` tool). Only files changed in the last [`DAYS`] days are
//! read, and a file is read again only when it changed (see [`Scanner`]).

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Local, NaiveDate};
use serde_json::Value;

/// How far back usage is read.
pub const DAYS: i64 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Tool {
    Claude,
    Codex,
    Gemini,
    OpenCode,
}

impl Tool {
    pub const ALL: [Self; 4] = [Self::Claude, Self::Codex, Self::Gemini, Self::OpenCode];

    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
            Self::Gemini => "Gemini CLI",
            Self::OpenCode => "opencode",
        }
    }

    pub fn logo(self) -> ferrum_ui::AgentLogo {
        match self {
            Self::Claude => ferrum_ui::AgentLogo::Claude,
            Self::Codex => ferrum_ui::AgentLogo::Codex,
            Self::Gemini => ferrum_ui::AgentLogo::Gemini,
            Self::OpenCode => ferrum_ui::AgentLogo::OpenCode,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tokens {
    /// Fresh input (cache reads not included).
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl Tokens {
    pub fn total(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write
    }

    pub fn add(&mut self, other: &Tokens) {
        self.input += other.input;
        self.output += other.output;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
    }
}

/// One answer of a model.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    /// Message id hash, 0 when the log has none. Claude Code repeats a
    /// message in every session resumed from it; the id counts it once.
    pub id: u64,
    pub tool: Tool,
    pub day: NaiveDate,
    pub model: Arc<str>,
    /// The folder the agent worked in.
    pub project: Arc<str>,
    pub tokens: Tokens,
}

/// A Codex rate-limit window: how much is used and when it resets.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limit {
    pub used_percent: f64,
    pub window_minutes: u64,
    /// Unix seconds.
    pub resets_at: u64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Limits {
    /// When Codex reported them (RFC 3339).
    pub at: String,
    pub primary: Option<Limit>,
    pub secondary: Option<Limit>,
}

fn hash(text: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish().max(1)
}

fn local_day(timestamp: &str) -> Option<NaiveDate> {
    let time = DateTime::parse_from_rfc3339(timestamp).ok()?;
    Some(time.with_timezone(&Local).date_naive())
}

fn local_day_ms(ms: i64) -> Option<NaiveDate> {
    Some(
        DateTime::from_timestamp_millis(ms)?
            .with_timezone(&Local)
            .date_naive(),
    )
}

fn number(value: &Value, key: &str) -> u64 {
    value.get(key).and_then(Value::as_u64).unwrap_or(0)
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// A Claude Code session log.
pub fn parse_claude(content: &str) -> Vec<Record> {
    let mut seen = HashSet::new();
    let mut records = Vec::new();
    for line in content.lines() {
        if !line.contains("\"usage\"") || !line.contains("\"assistant\"") {
            continue;
        }
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(message) = entry.get("message") else {
            continue;
        };
        let (Some(usage), Some(day)) = (message.get("usage"), local_day(text(&entry, "timestamp")))
        else {
            continue;
        };
        let model = text(message, "model");
        if model.is_empty() || model.starts_with('<') {
            continue;
        }
        let id = match text(message, "id") {
            "" => 0,
            id => hash(&format!("{id}{}", text(&entry, "requestId"))),
        };
        if id != 0 && !seen.insert(id) {
            continue;
        }
        records.push(Record {
            id,
            tool: Tool::Claude,
            day,
            model: model.into(),
            project: text(&entry, "cwd").into(),
            tokens: Tokens {
                input: number(usage, "input_tokens"),
                output: number(usage, "output_tokens"),
                cache_read: number(usage, "cache_read_input_tokens"),
                cache_write: number(usage, "cache_creation_input_tokens"),
            },
        });
    }
    records
}

fn codex_limit(value: Option<&Value>) -> Option<Limit> {
    let value = value?;
    Some(Limit {
        used_percent: value.get("used_percent")?.as_f64()?,
        window_minutes: number(value, "window_minutes"),
        resets_at: number(value, "resets_at"),
    })
}

/// A Codex session log: what each turn added to the running total, and the
/// rate limits last reported.
pub fn parse_codex(content: &str) -> (Vec<Record>, Option<Limits>) {
    let mut records = Vec::new();
    let mut limits = None;
    let (mut cwd, mut model): (Arc<str>, Arc<str>) = ("".into(), "".into());
    let mut last_total = 0u64;
    for line in content.lines() {
        let interesting = line.contains("\"token_count\"")
            || line.contains("\"session_meta\"")
            || line.contains("\"turn_context\"");
        if !interesting {
            continue;
        }
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let payload = entry.get("payload").unwrap_or(&Value::Null);
        match text(&entry, "type") {
            "session_meta" => cwd = text(payload, "cwd").into(),
            "turn_context" => {
                if let Some(m) = payload.get("model").and_then(Value::as_str) {
                    model = m.into();
                }
                if let Some(c) = payload.get("cwd").and_then(Value::as_str) {
                    cwd = c.into();
                }
            }
            _ if text(payload, "type") == "token_count" => {
                if let Some(rate) = payload.get("rate_limits") {
                    limits = Some(Limits {
                        at: text(&entry, "timestamp").to_owned(),
                        primary: codex_limit(rate.get("primary")),
                        secondary: codex_limit(rate.get("secondary")),
                    });
                }
                let Some(info) = payload.get("info").filter(|i| !i.is_null()) else {
                    continue;
                };
                let total = number(&info["total_token_usage"], "total_tokens");
                // The same totals are reported again with new rate limits.
                if total <= last_total {
                    continue;
                }
                last_total = total;
                let last = &info["last_token_usage"];
                let Some(day) = local_day(text(&entry, "timestamp")) else {
                    continue;
                };
                let input = number(last, "input_tokens");
                let cached = number(last, "cached_input_tokens");
                records.push(Record {
                    id: 0,
                    tool: Tool::Codex,
                    day,
                    model: if model.is_empty() {
                        "codex".into()
                    } else {
                        model.clone()
                    },
                    project: cwd.clone(),
                    tokens: Tokens {
                        input: input.saturating_sub(cached),
                        output: number(last, "output_tokens"),
                        cache_read: cached,
                        cache_write: number(last, "cache_write_input_tokens"),
                    },
                });
            }
            _ => {}
        }
    }
    (records, limits)
}

fn gemini_record(message: &Value, project: &Arc<str>) -> Option<Record> {
    let tokens = message.get("tokens")?;
    let day = local_day(text(message, "timestamp"))?;
    let cached = number(tokens, "cached");
    Some(Record {
        id: match text(message, "id") {
            "" => 0,
            id => hash(id),
        },
        tool: Tool::Gemini,
        day,
        model: match text(message, "model") {
            "" => "gemini".into(),
            m => m.into(),
        },
        project: project.clone(),
        tokens: Tokens {
            input: number(tokens, "input").saturating_sub(cached),
            output: number(tokens, "output") + number(tokens, "thoughts"),
            cache_read: cached,
            cache_write: 0,
        },
    })
}

/// A Gemini CLI chat: JSON lines, or one JSON object with `messages`.
/// A message can be written again as it streams; its id counts it once.
pub fn parse_gemini(content: &str, project: &str) -> Vec<Record> {
    let project: Arc<str> = project.into();
    let messages: Vec<Value> = match serde_json::from_str::<Value>(content) {
        Ok(chat) => chat
            .get("messages")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        Err(_) => content
            .lines()
            .filter(|l| l.contains("\"tokens\""))
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect(),
    };
    let mut by_id: HashMap<u64, Record> = HashMap::new();
    let mut records = Vec::new();
    for message in &messages {
        let Some(record) = gemini_record(message, &project) else {
            continue;
        };
        if record.id == 0 {
            records.push(record);
        } else {
            by_id.insert(record.id, record);
        }
    }
    records.extend(by_id.into_values());
    records
}

/// opencode messages, one JSON object per line (its `message.data`).
pub fn parse_opencode(rows: &str) -> Vec<Record> {
    rows.lines()
        .filter(|l| l.contains("\"tokens\""))
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|m| text(m, "role") == "assistant")
        .filter_map(|m| {
            let tokens = m.get("tokens")?;
            let cache = tokens.get("cache").unwrap_or(&Value::Null);
            let day = local_day_ms(m.get("time")?.get("created")?.as_i64()?)?;
            let tokens = Tokens {
                input: number(tokens, "input"),
                output: number(tokens, "output") + number(tokens, "reasoning"),
                cache_read: number(cache, "read"),
                cache_write: number(cache, "write"),
            };
            (tokens.total() > 0).then(|| Record {
                id: 0,
                tool: Tool::OpenCode,
                day,
                model: text(&m, "modelID").into(),
                project: m
                    .get("path")
                    .map(|p| text(p, "cwd"))
                    .unwrap_or_default()
                    .into(),
                tokens,
            })
        })
        .collect()
}

/// Every file under `dir` (any depth) ending in one of `extensions` and
/// changed since `since`.
fn files_under(dir: &Path, extensions: &[&str], since: SystemTime, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            files_under(&path, extensions, since, out);
        } else if extensions
            .iter()
            .any(|e| path.extension().is_some_and(|x| x == *e))
            && meta.modified().is_ok_and(|m| m >= since)
        {
            out.push(path);
        }
    }
}

/// What a file gave: (length, modified, records, rate limits).
type FileScan = (u64, SystemTime, Arc<Vec<Record>>, Option<Limits>);

/// Reads the logs, keeping what each file gave until the file changes.
#[derive(Default)]
pub struct Scanner {
    files: HashMap<PathBuf, FileScan>,
}

/// Everything read: the records of the last [`DAYS`] days and Codex's
/// latest rate limits.
#[derive(Debug, Clone, Default)]
pub struct Scan {
    pub records: Vec<Record>,
    pub codex_limits: Option<Limits>,
}

impl Scanner {
    pub fn scan(&mut self, home: &Path) -> Scan {
        let since = SystemTime::now() - Duration::from_secs(DAYS as u64 * 86_400);
        let mut wanted: Vec<(PathBuf, Tool)> = Vec::new();
        let mut add = |dir: PathBuf, extensions: &[&str], tool: Tool| {
            let mut found = Vec::new();
            files_under(&dir, extensions, since, &mut found);
            wanted.extend(found.into_iter().map(|p| (p, tool)));
        };
        add(home.join(".claude/projects"), &["jsonl"], Tool::Claude);
        add(home.join(".codex/sessions"), &["jsonl"], Tool::Codex);
        add(home.join(".gemini/tmp"), &["json", "jsonl"], Tool::Gemini);
        let keep: HashSet<&PathBuf> = wanted.iter().map(|(p, _)| p).collect();
        self.files
            .retain(|p, _| keep.contains(p) || p.ends_with("opencode.db"));
        for (path, tool) in &wanted {
            if tool == &Tool::Gemini && !path.components().any(|c| c.as_os_str() == "chats") {
                continue;
            }
            let Ok(meta) = std::fs::metadata(path) else {
                continue;
            };
            let (len, modified) = (
                meta.len(),
                meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            );
            if self
                .files
                .get(path)
                .is_some_and(|(l, m, ..)| *l == len && *m == modified)
            {
                continue;
            }
            let Ok(content) = std::fs::read_to_string(path) else {
                continue;
            };
            let (records, limits) = match tool {
                Tool::Claude => (parse_claude(&content), None),
                Tool::Codex => parse_codex(&content),
                Tool::Gemini => {
                    let project = path
                        .ancestors()
                        .nth(2)
                        .and_then(Path::file_name)
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    (parse_gemini(&content, &project), None)
                }
                Tool::OpenCode => continue,
            };
            self.files
                .insert(path.clone(), (len, modified, Arc::new(records), limits));
        }
        self.scan_opencode(home);
        self.collect()
    }

    fn scan_opencode(&mut self, home: &Path) {
        let db = home.join(".local/share/opencode/opencode.db");
        let Ok(meta) = std::fs::metadata(&db) else {
            return;
        };
        let wal = std::fs::metadata(db.with_extension("db-wal"))
            .and_then(|m| m.modified())
            .ok();
        let modified = meta
            .modified()
            .unwrap_or(SystemTime::UNIX_EPOCH)
            .max(wal.unwrap_or(SystemTime::UNIX_EPOCH));
        if self
            .files
            .get(&db)
            .is_some_and(|(l, m, ..)| *l == meta.len() && *m == modified)
        {
            return;
        }
        let since_ms = (chrono::Utc::now().timestamp() - DAYS * 86_400) * 1000;
        let output = std::process::Command::new("sqlite3")
            .arg("-readonly")
            .arg(&db)
            .arg(format!(
                "select data from message where time_created >= {since_ms}"
            ))
            .output();
        let records = match output {
            Ok(out) if out.status.success() => {
                parse_opencode(&String::from_utf8_lossy(&out.stdout))
            }
            _ => Vec::new(),
        };
        self.files
            .insert(db, (meta.len(), modified, Arc::new(records), None));
    }

    fn collect(&self) -> Scan {
        let first = Local::now().date_naive() - chrono::Days::new(DAYS as u64);
        let mut seen = HashSet::new();
        let mut scan = Scan::default();
        // Oldest file first, so a resumed session's copies are the ones dropped.
        let mut files: Vec<_> = self.files.values().collect();
        files.sort_by_key(|(_, modified, ..)| *modified);
        for (_, _, records, limits) in files {
            if let Some(limits) = limits
                && scan.codex_limits.as_ref().is_none_or(|l| l.at < limits.at)
            {
                scan.codex_limits = Some(limits.clone());
            }
            scan.records.extend(
                records
                    .iter()
                    .filter(|r| r.day >= first && (r.id == 0 || seen.insert(r.id)))
                    .cloned(),
            );
        }
        scan
    }
}
