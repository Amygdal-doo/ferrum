//! Code lenses (`textDocument/codeLens`, `codeLens/resolve`) and what
//! clicking one does: rust-analyzer's "▶ Run Test" and "Debug" become a
//! task in the terminal and a debug session, reference lenses list the
//! references, anything else runs on the server.

use std::path::Path;

use serde_json::{Value, json};

use super::features::LspCommand;
use super::position::LspRange;
use super::types::{Location, parse_locations};
use crate::dap::LaunchConfig;
use crate::tasks::{Task, TaskGroup};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeLens {
    pub range: LspRange,
    /// `None` until `codeLens/resolve` fills it in.
    pub command: Option<LspCommand>,
    /// The lens as sent, for `codeLens/resolve`.
    pub raw: Value,
}

fn parse_command(value: &Value) -> Option<LspCommand> {
    Some(LspCommand {
        title: value["title"].as_str()?.to_string(),
        command: value["command"].as_str().unwrap_or_default().to_string(),
        arguments: value.get("arguments").cloned().unwrap_or(Value::Null),
    })
}

impl CodeLens {
    pub fn parse(value: &Value) -> Option<Self> {
        Some(Self {
            range: serde_json::from_value(value["range"].clone()).ok()?,
            command: parse_command(&value["command"]),
            raw: value.clone(),
        })
    }

    /// Fills in a `codeLens/resolve` answer.
    pub fn apply_resolved(&mut self, resolved: &Value) {
        if let Some(command) = parse_command(&resolved["command"]) {
            self.command = Some(command);
        }
    }

    /// The text shown ("" until resolved).
    pub fn title(&self) -> &str {
        self.command.as_ref().map_or("", |c| c.title.trim())
    }
}

/// A `textDocument/codeLens` answer, sorted by position.
pub fn parse_code_lenses(value: &Value) -> Vec<CodeLens> {
    let mut lenses: Vec<CodeLens> = value
        .as_array()
        .map(|items| items.iter().filter_map(CodeLens::parse).collect())
        .unwrap_or_default();
    lenses.sort_by_key(|l| l.range.start);
    lenses
}

/// What clicking a lens does.
#[derive(Debug, Clone, PartialEq)]
pub enum LensAction {
    /// Run in a terminal tab with the task runner.
    Run(Task),
    /// Start a debug session.
    Debug(LaunchConfig),
    /// List these places in the references panel.
    References(Vec<Location>),
    /// `workspace/executeCommand` on the server.
    Execute(LspCommand),
    /// A label without an action ("0 references").
    Nothing,
}

// Only `LaunchConfig`'s JSON keeps `PartialEq` from deriving `Eq`; editor
// events compare actions to dedupe, which never involves NaN.
impl Eq for LensAction {}

pub fn lens_action(command: &LspCommand, root: &Path) -> LensAction {
    let first = command.arguments.get(0).unwrap_or(&Value::Null);
    match command.command.as_str() {
        "" => LensAction::Nothing,
        "rust-analyzer.runSingle" | "rust-analyzer.run" => runnable_task(first, root)
            .map_or_else(|| LensAction::Execute(command.clone()), LensAction::Run),
        "rust-analyzer.debugSingle" | "rust-analyzer.debug" => runnable_debug(first, root)
            .map_or_else(|| LensAction::Execute(command.clone()), LensAction::Debug),
        "rust-analyzer.showReferences" | "editor.action.showReferences" => {
            let locations = command
                .arguments
                .get(2)
                .map(parse_locations)
                .unwrap_or_default();
            if locations.is_empty() {
                LensAction::Nothing
            } else {
                LensAction::References(locations)
            }
        }
        _ => LensAction::Execute(command.clone()),
    }
}

/// Quotes a word for a POSIX shell when it needs it.
pub fn shell_quote(word: &str) -> String {
    let plain = !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-./:=@%+,".contains(c));
    if plain {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn runnable_cwd(args: &Value, root: &Path) -> std::path::PathBuf {
    args["cwd"]
        .as_str()
        .or(args["workspaceRoot"].as_str())
        .map_or_else(|| root.to_path_buf(), std::path::PathBuf::from)
}

/// `cargoArgs` (+ the older `cargoExtraArgs`) of a cargo runnable.
fn cargo_args(args: &Value) -> Vec<String> {
    let mut words = strings(&args["cargoArgs"]);
    words.extend(strings(&args["cargoExtraArgs"]));
    words
}

/// A rust-analyzer runnable (`{label, kind, args}`) as a task: `cargo
/// test --package p --lib -- tests::it --exact`, or a `shell` runnable's
/// program and arguments.
pub fn runnable_task(runnable: &Value, root: &Path) -> Option<Task> {
    let args = &runnable["args"];
    let (mut words, group) = match runnable["kind"].as_str().unwrap_or("cargo") {
        "cargo" => {
            let cargo = cargo_args(args);
            let group = match cargo.first().map(String::as_str) {
                Some("test" | "bench") => TaskGroup::Test,
                Some("run") => TaskGroup::Run,
                Some("build" | "check") => TaskGroup::Build,
                _ => TaskGroup::Other,
            };
            let program = args["overrideCargo"].as_str().unwrap_or("cargo");
            let mut words = vec![program.to_string()];
            words.extend(cargo);
            let executable = strings(&args["executableArgs"]);
            if !executable.is_empty() {
                words.push("--".into());
                words.extend(executable);
            }
            (words, group)
        }
        "shell" => {
            let mut words = vec![args["program"].as_str()?.to_string()];
            words.extend(strings(&args["args"]));
            (words, TaskGroup::Other)
        }
        _ => return None,
    };
    if words.len() < 2 && group != TaskGroup::Other {
        return None;
    }
    let mut command: Vec<String> = Vec::new();
    if let Some(env) = args["environment"].as_object() {
        for (key, value) in env {
            if let Some(value) = value.as_str() {
                command.push(format!("{key}={}", shell_quote(value)));
            }
        }
    }
    command.extend(words.drain(..).map(|w| shell_quote(&w)));
    let command = command.join(" ");
    Some(Task {
        label: runnable["label"]
            .as_str()
            .map_or_else(|| command.clone(), str::to_string),
        command,
        cwd: runnable_cwd(args, root),
        group,
        source: "rust-analyzer",
        default_build: false,
    })
}

/// A cargo runnable as a debug configuration: the debugger builds it
/// with `cargo test --no-run` (or `cargo build` for `run`) and starts the
/// executable with the runnable's arguments.
pub fn runnable_debug(runnable: &Value, root: &Path) -> Option<LaunchConfig> {
    let args = &runnable["args"];
    if runnable["kind"].as_str().unwrap_or("cargo") != "cargo" {
        return None;
    }
    let mut cargo = cargo_args(args);
    match cargo.first().map(String::as_str) {
        Some("test" | "bench") => cargo.insert(1, "--no-run".into()),
        Some("run") => cargo[0] = "build".into(),
        _ => return None,
    }
    let name = runnable["label"].as_str().unwrap_or("Debug").to_string();
    let mut raw = json!({
        "name": name,
        "type": "lldb",
        "request": "launch",
        "cargo": { "args": cargo },
        "args": strings(&args["executableArgs"]),
        "cwd": runnable_cwd(args, root).to_string_lossy(),
    });
    if let Some(env) = args["environment"].as_object().filter(|e| !e.is_empty()) {
        raw["env"] = Value::Object(env.clone());
    }
    Some(LaunchConfig {
        name,
        kind: "lldb".into(),
        request: "launch".into(),
        raw,
        source: "default",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lsp::position::Position;

    fn range(l0: u32, c0: u32, l1: u32, c1: u32) -> Value {
        json!({"start": {"line": l0, "character": c0}, "end": {"line": l1, "character": c1}})
    }

    fn runnable() -> Value {
        json!({
            "label": "test tests::it_works",
            "kind": "cargo",
            "location": {"targetUri": "file:///p/src/lib.rs", "targetRange": range(3, 0, 6, 1),
                         "targetSelectionRange": range(4, 7, 4, 15)},
            "args": {
                "workspaceRoot": "/p",
                "cwd": "/p/crate",
                "cargoArgs": ["test", "--package", "my-crate", "--lib"],
                "executableArgs": ["tests::it_works", "--exact", "--show-output"],
                "environment": {"RUST_BACKTRACE": "short"}
            }
        })
    }

    #[test]
    fn lenses_parse_sort_and_resolve() {
        let mut lenses = parse_code_lenses(&json!([
            {"range": range(9, 0, 9, 4), "command": {"title": "▶︎ Run Test",
                "command": "rust-analyzer.runSingle", "arguments": [runnable()]}},
            {"range": range(2, 0, 2, 4), "data": {"impls": 1}},
            {"command": {"title": "no range"}}
        ]));
        assert_eq!(lenses.len(), 2);
        assert_eq!(lenses[0].range.start, Position::new(2, 0));
        assert_eq!(lenses[0].title(), "");
        assert_eq!(lenses[1].title(), "▶︎ Run Test");
        lenses[0].apply_resolved(&json!({"range": range(2, 0, 2, 4),
            "command": {"title": "2 implementations", "command": ""}}));
        assert_eq!(lenses[0].title(), "2 implementations");
        assert!(parse_code_lenses(&Value::Null).is_empty());
    }

    #[test]
    fn run_lens_becomes_a_task() {
        let task = runnable_task(&runnable(), Path::new("/root")).expect("task");
        assert_eq!(task.label, "test tests::it_works");
        assert_eq!(
            task.command,
            "RUST_BACKTRACE=short cargo test --package my-crate --lib -- tests::it_works --exact --show-output"
        );
        assert_eq!(task.cwd, Path::new("/p/crate"));
        assert_eq!(task.group, TaskGroup::Test);
        // A binary, the older `cargoExtraArgs`, and the workspace root as cwd.
        let run = runnable_task(
            &json!({"label": "run app", "args": {"workspaceRoot": "/w",
                "cargoArgs": ["run", "--bin", "app"], "cargoExtraArgs": ["--release"],
                "executableArgs": []}}),
            Path::new("/root"),
        )
        .expect("run");
        assert_eq!(run.command, "cargo run --bin app --release");
        assert_eq!(run.cwd, Path::new("/w"));
        assert_eq!(run.group, TaskGroup::Run);
        // Shell runnables and odd arguments.
        let shell = runnable_task(
            &json!({"label": "x", "kind": "shell",
                "args": {"program": "my tool", "args": ["it's", "a b"]}}),
            Path::new("/root"),
        )
        .expect("shell");
        assert_eq!(shell.command, r"'my tool' 'it'\''s' 'a b'");
        assert_eq!(shell.cwd, Path::new("/root"));
        assert!(runnable_task(&json!({"kind": "npm"}), Path::new("/")).is_none());
    }

    #[test]
    fn debug_lens_becomes_a_launch_config() {
        let config = runnable_debug(&runnable(), Path::new("/root")).expect("config");
        assert_eq!(config.kind, "lldb");
        assert_eq!(config.name, "test tests::it_works");
        assert_eq!(
            config.raw["cargo"]["args"],
            json!(["test", "--no-run", "--package", "my-crate", "--lib"])
        );
        assert_eq!(
            config.raw["args"],
            json!(["tests::it_works", "--exact", "--show-output"])
        );
        assert_eq!(config.raw["cwd"], "/p/crate");
        assert_eq!(config.raw["env"]["RUST_BACKTRACE"], "short");
        assert_eq!(config.raw["type"], "lldb");
        let bin = runnable_debug(
            &json!({"args": {"cargoArgs": ["run", "--bin", "app"]}}),
            Path::new("/root"),
        )
        .expect("bin");
        assert_eq!(bin.raw["cargo"]["args"], json!(["build", "--bin", "app"]));
        assert!(
            runnable_debug(&json!({"args": {"cargoArgs": ["check"]}}), Path::new("/")).is_none()
        );
    }

    #[test]
    fn lens_actions() {
        let root = Path::new("/root");
        let command = |name: &str, arguments: Value| LspCommand {
            title: "t".into(),
            command: name.into(),
            arguments,
        };
        assert!(matches!(
            lens_action(&command("rust-analyzer.runSingle", json!([runnable()])), root),
            LensAction::Run(task) if task.group == TaskGroup::Test
        ));
        assert!(matches!(
            lens_action(
                &command("rust-analyzer.debugSingle", json!([runnable()])),
                root
            ),
            LensAction::Debug(_)
        ));
        let references = lens_action(
            &command(
                "rust-analyzer.showReferences",
                json!(["file:///p/a.rs", {"line": 1, "character": 3},
                       [{"uri": "file:///p/b.rs", "range": range(4, 0, 4, 3)}]]),
            ),
            root,
        );
        assert!(matches!(&references, LensAction::References(l) if l.len() == 1));
        assert_eq!(
            lens_action(
                &command("rust-analyzer.showReferences", json!(["u", {}, []])),
                root
            ),
            LensAction::Nothing
        );
        assert_eq!(
            lens_action(&command("", Value::Null), root),
            LensAction::Nothing
        );
        assert!(matches!(
            lens_action(&command("ts.doThing", json!([1])), root),
            LensAction::Execute(c) if c.command == "ts.doThing"
        ));
        // A run lens whose runnable can't be read is left to the server.
        assert!(matches!(
            lens_action(
                &command("rust-analyzer.runSingle", json!([{"kind": "npm"}])),
                root
            ),
            LensAction::Execute(_)
        ));
    }

    #[test]
    fn shell_quoting() {
        assert_eq!(shell_quote("tests::a_b"), "tests::a_b");
        assert_eq!(shell_quote("--exact"), "--exact");
        assert_eq!(shell_quote(""), "''");
        assert_eq!(shell_quote("a b"), "'a b'");
        assert_eq!(shell_quote("$HOME"), "'$HOME'");
    }
}
