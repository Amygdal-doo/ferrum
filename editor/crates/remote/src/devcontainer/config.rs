//! `devcontainer.json`, the part FerrumIDE supports in v1: `image`,
//! `build` (`dockerfile`, `context`, `args`, `target`; the legacy top-level
//! `dockerFile`/`context` too), `dockerComposeFile` + `service`
//! (+ `runServices`), `workspaceFolder`, `workspaceMount`, `mounts`,
//! `containerEnv`, `remoteUser`/`containerUser`, `forwardPorts`,
//! `postCreateCommand`, `postStartCommand`, `runArgs` and
//! `overrideCommand`. `features` are not supported yet: they are reported
//! as a warning and ignored.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

use super::jsonc;

/// Where the container comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Image(String),
    Build(BuildSpec),
    Compose(ComposeSpec),
}

/// `docker build` inputs; paths relative to the config file's directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildSpec {
    pub dockerfile: String,
    pub context: String,
    pub args: BTreeMap<String, String>,
    pub target: Option<String>,
}

/// `docker compose` inputs; files relative to the config file's directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposeSpec {
    pub files: Vec<String>,
    /// The service the editor attaches to.
    pub service: String,
    /// Services to start (empty: all).
    pub run_services: Vec<String>,
}

/// `postCreateCommand` and friends: a string runs in `sh -c`, an array
/// runs directly, an object holds named commands (run one after another).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LifecycleCommand {
    Shell(String),
    Exec(Vec<String>),
    Parallel(Vec<(String, LifecycleCommand)>),
}

/// A `forwardPorts` entry: `3000`, or `"db:5432"` (a compose service).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForwardPort {
    pub host: Option<String>,
    pub port: u16,
}

/// A parsed `devcontainer.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevContainerConfig {
    pub name: Option<String>,
    pub source: Source,
    pub workspace_folder: Option<String>,
    pub workspace_mount: Option<String>,
    /// `--mount` values (object mounts are written out as
    /// `type=…,source=…,target=…`).
    pub mounts: Vec<String>,
    pub container_env: BTreeMap<String, String>,
    pub remote_user: Option<String>,
    pub container_user: Option<String>,
    pub forward_ports: Vec<ForwardPort>,
    pub post_create_command: Option<LifecycleCommand>,
    pub post_start_command: Option<LifecycleCommand>,
    pub run_args: Vec<String>,
    pub override_command: Option<bool>,
    /// What was ignored (`features`, malformed entries).
    pub warnings: Vec<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct Raw {
    name: Option<String>,
    image: Option<String>,
    build: Option<RawBuild>,
    #[serde(rename = "dockerFile")]
    docker_file: Option<String>,
    context: Option<String>,
    docker_compose_file: Option<Value>,
    service: Option<String>,
    run_services: Vec<String>,
    workspace_folder: Option<String>,
    workspace_mount: Option<String>,
    mounts: Vec<Value>,
    container_env: BTreeMap<String, String>,
    remote_user: Option<String>,
    container_user: Option<String>,
    forward_ports: Vec<Value>,
    post_create_command: Option<Value>,
    post_start_command: Option<Value>,
    features: Option<Value>,
    run_args: Vec<String>,
    override_command: Option<bool>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawBuild {
    dockerfile: Option<String>,
    context: Option<String>,
    args: BTreeMap<String, String>,
    target: Option<String>,
}

fn strings(value: &Value) -> Option<Vec<String>> {
    match value {
        Value::String(s) => Some(vec![s.clone()]),
        Value::Array(items) => items
            .iter()
            .map(|v| v.as_str().map(str::to_owned))
            .collect(),
        _ => None,
    }
}

fn lifecycle(value: &Value) -> Option<LifecycleCommand> {
    match value {
        Value::String(s) if s.trim().is_empty() => None,
        Value::String(s) => Some(LifecycleCommand::Shell(s.clone())),
        Value::Array(_) => strings(value)
            .filter(|argv| !argv.is_empty())
            .map(LifecycleCommand::Exec),
        Value::Object(map) => {
            let named: Vec<(String, LifecycleCommand)> = map
                .iter()
                .filter_map(|(name, v)| Some((name.clone(), lifecycle(v)?)))
                .collect();
            (!named.is_empty()).then_some(LifecycleCommand::Parallel(named))
        }
        _ => None,
    }
}

fn mount(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Object(map) => {
            let field = |key: &str| map.get(key).and_then(Value::as_str);
            let target = field("target")?;
            let mut spec = format!("type={}", field("type").unwrap_or("bind"));
            if let Some(source) = field("source") {
                spec.push_str(&format!(",source={source}"));
            }
            spec.push_str(&format!(",target={target}"));
            Some(spec)
        }
        _ => None,
    }
}

fn forward_port(value: &Value) -> Option<ForwardPort> {
    match value {
        Value::Number(n) => Some(ForwardPort {
            host: None,
            port: u16::try_from(n.as_u64()?).ok()?,
        }),
        Value::String(s) => {
            let (host, port) = s.rsplit_once(':')?;
            Some(ForwardPort {
                host: Some(host.to_owned()).filter(|h| !h.is_empty()),
                port: port.parse().ok()?,
            })
        }
        _ => None,
    }
}

/// Parses `devcontainer.json` text.
pub fn parse(text: &str) -> Result<DevContainerConfig, String> {
    let value = jsonc::parse(text)?;
    let raw: Raw = serde_json::from_value(value).map_err(|e| e.to_string())?;
    let mut warnings = Vec::new();
    if raw
        .features
        .as_ref()
        .is_some_and(|f| f.as_object().is_none_or(|m| !m.is_empty()))
    {
        warnings.push(
            "Dev Container features are not supported yet; they were skipped. Put what they \
             install in the image or Dockerfile."
                .to_owned(),
        );
    }
    let source = if let Some(files) = &raw.docker_compose_file {
        let files = strings(files)
            .filter(|f| !f.is_empty())
            .ok_or("dockerComposeFile must be a path or a list of paths")?;
        let service = raw
            .service
            .clone()
            .ok_or("dockerComposeFile needs a \"service\" to attach to")?;
        Source::Compose(ComposeSpec {
            files,
            service,
            run_services: raw.run_services.clone(),
        })
    } else if let Some(dockerfile) = raw
        .build
        .as_ref()
        .and_then(|b| b.dockerfile.clone())
        .or_else(|| raw.docker_file.clone())
    {
        let build = raw.build.unwrap_or_default();
        Source::Build(BuildSpec {
            dockerfile,
            context: build
                .context
                .or_else(|| raw.context.clone())
                .unwrap_or_else(|| ".".to_owned()),
            args: build.args,
            target: build.target,
        })
    } else if let Some(image) = raw.image.clone() {
        Source::Image(image)
    } else {
        return Err(
            "devcontainer.json needs an \"image\", a \"build\" with a \"dockerfile\", or a \
             \"dockerComposeFile\""
                .to_owned(),
        );
    };
    let mut mounts = Vec::new();
    for value in &raw.mounts {
        match mount(value) {
            Some(m) => mounts.push(m),
            None => warnings.push(format!("skipped a mount Ferrum can't read: {value}")),
        }
    }
    let mut forward_ports = Vec::new();
    for value in &raw.forward_ports {
        match forward_port(value) {
            Some(p) => forward_ports.push(p),
            None => warnings.push(format!(
                "skipped a forwarded port Ferrum can't read: {value}"
            )),
        }
    }
    Ok(DevContainerConfig {
        name: raw.name,
        source,
        workspace_folder: raw.workspace_folder,
        workspace_mount: raw.workspace_mount,
        mounts,
        container_env: raw.container_env,
        remote_user: raw.remote_user,
        container_user: raw.container_user,
        forward_ports,
        post_create_command: raw.post_create_command.as_ref().and_then(lifecycle),
        post_start_command: raw.post_start_command.as_ref().and_then(lifecycle),
        run_args: raw.run_args,
        override_command: raw.override_command,
        warnings,
    })
}
