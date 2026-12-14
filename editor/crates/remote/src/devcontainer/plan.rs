//! From a config to `docker` argument lists, without running anything.
//!
//! Containers carry VS Code's labels (`devcontainer.local_folder`,
//! `devcontainer.config_file`), so a container either editor created is
//! found and reused. Compose containers are found by compose's own
//! project and service labels; the project is `<folder>_devcontainer`, as
//! VS Code names it.

use std::path::{Path, PathBuf};

use ferrumdock_engine::compose::{self, ComposeAction, ComposeProject};

use super::config::{DevContainerConfig, LifecycleCommand, Source};
use crate::install::sha256_hex;

pub const LOCAL_FOLDER_LABEL: &str = "devcontainer.local_folder";
pub const CONFIG_FILE_LABEL: &str = "devcontainer.config_file";

/// Keeps a container with an overridden command alive, as VS Code does.
pub const KEEP_ALIVE: &str =
    "echo Container started; trap \"exit 0\" 15; while sleep 1 & wait $!; do :; done";

/// How to get the container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Create {
    /// `docker run …` (after `docker build …` when `build` is set).
    Run {
        build: Option<Vec<String>>,
        run: Vec<String>,
    },
    /// `docker compose … up -d …`, then find the service's container.
    Compose { up: Vec<String>, find: Vec<String> },
}

/// Everything needed to bring a dev container up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub local_folder: PathBuf,
    pub config_file: PathBuf,
    /// `docker ps -a -q --filter …`: an existing container for this folder.
    pub find: Vec<String>,
    pub create: Create,
    /// Where the project is inside the container.
    pub workspace_folder: String,
    /// The user the editor's server and commands run as (`None`: the
    /// container's default).
    pub remote_user: Option<String>,
    pub post_create: Option<LifecycleCommand>,
    pub post_start: Option<LifecycleCommand>,
    pub config: DevContainerConfig,
}

/// Replaces `${localWorkspaceFolder}`, `${localWorkspaceFolderBasename}`,
/// `${containerWorkspaceFolder}`, `${containerWorkspaceFolderBasename}`
/// and `${localEnv:NAME}` / `${localEnv:NAME:default}`; others stay.
pub fn substitute(
    text: &str,
    local: &Path,
    container: &str,
    env: &dyn Fn(&str) -> Option<String>,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let name = &after[..end];
        let basename = |p: &str| {
            Path::new(p)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let value = match name {
            "localWorkspaceFolder" => Some(local.display().to_string()),
            "localWorkspaceFolderBasename" => Some(basename(&local.display().to_string())),
            "containerWorkspaceFolder" => Some(container.to_owned()),
            "containerWorkspaceFolderBasename" => Some(basename(container)),
            _ => name
                .strip_prefix("localEnv:")
                .or_else(|| name.strip_prefix("env:"))
                .map(|var| {
                    let (var, default) = var.split_once(':').unwrap_or((var, ""));
                    env(var).unwrap_or_else(|| default.to_owned())
                }),
        };
        match value {
            Some(value) => out.push_str(&value),
            None => out.push_str(&rest[start..start + 2 + end + 1]),
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

fn folder_name(local: &Path) -> String {
    local
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "workspace".to_owned())
}

/// `<folder>_devcontainer`, lower case, only what compose accepts.
pub fn compose_project_name(local: &Path) -> String {
    let name: String = folder_name(local)
        .to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        .collect();
    format!("{name}_devcontainer")
}

/// The tag a `build` config's image gets (stable per folder and config).
pub fn image_tag(local: &Path, config_file: &Path) -> String {
    let key = format!("{}\n{}", local.display(), config_file.display());
    format!("ferrum-devcontainer-{}", &sha256_hex(key.as_bytes())[..12])
}

impl Plan {
    /// `exists` decides whether compose files are passed with `-f` (see
    /// `ferrumdock_engine::compose::base_args`).
    pub fn new(
        config: DevContainerConfig,
        local_folder: &Path,
        config_file: &Path,
        env: &dyn Fn(&str) -> Option<String>,
        exists: impl Fn(&Path) -> bool,
    ) -> Self {
        let config_dir = config_file.parent().unwrap_or(local_folder);
        let is_compose = matches!(config.source, Source::Compose(_));
        let default_folder = if is_compose {
            "/".to_owned()
        } else {
            format!("/workspaces/{}", folder_name(local_folder))
        };
        let workspace_folder = config
            .workspace_folder
            .as_deref()
            .map_or(default_folder, |f| substitute(f, local_folder, "", env));
        let sub = |text: &str| substitute(text, local_folder, &workspace_folder, env);
        let labels = [
            format!("{LOCAL_FOLDER_LABEL}={}", local_folder.display()),
            format!("{CONFIG_FILE_LABEL}={}", config_file.display()),
        ];
        let label_find = || {
            let mut args = vec!["ps".to_owned(), "-a".to_owned(), "-q".to_owned()];
            for label in &labels {
                args.extend(["--filter".to_owned(), format!("label={label}")]);
            }
            args
        };
        let run_args = |image: String| {
            let mut run = vec!["run".to_owned(), "-d".to_owned()];
            for label in &labels {
                run.extend(["--label".to_owned(), label.clone()]);
            }
            let workspace_mount = config.workspace_mount.as_deref().map_or_else(
                || {
                    format!(
                        "type=bind,source={},target={workspace_folder},consistency=cached",
                        local_folder.display()
                    )
                },
                sub,
            );
            if !workspace_mount.is_empty() {
                run.extend(["--mount".to_owned(), workspace_mount]);
            }
            for mount in &config.mounts {
                run.extend(["--mount".to_owned(), sub(mount)]);
            }
            for (key, value) in &config.container_env {
                run.extend(["-e".to_owned(), format!("{key}={}", sub(value))]);
            }
            if let Some(user) = &config.container_user {
                run.extend(["-u".to_owned(), user.clone()]);
            }
            run.extend(config.run_args.iter().map(|a| sub(a)));
            if config.override_command.unwrap_or(true) {
                run.extend([
                    "--entrypoint".to_owned(),
                    "/bin/sh".to_owned(),
                    image,
                    "-c".to_owned(),
                    KEEP_ALIVE.to_owned(),
                ]);
            } else {
                run.push(image);
            }
            run
        };
        let (find, create) = match &config.source {
            Source::Compose(spec) => {
                let project = ComposeProject {
                    name: compose_project_name(local_folder),
                    working_dir: Some(config_dir.display().to_string()),
                    config_files: spec
                        .files
                        .iter()
                        .map(|f| config_dir.join(sub(f)).display().to_string())
                        .collect(),
                };
                let mut up = compose::compose_args(&project, ComposeAction::Up, exists);
                if !spec.run_services.is_empty() {
                    up.extend(spec.run_services.iter().cloned());
                    if !spec.run_services.contains(&spec.service) {
                        up.push(spec.service.clone());
                    }
                }
                let find = vec![
                    "ps".to_owned(),
                    "-a".to_owned(),
                    "-q".to_owned(),
                    "--filter".to_owned(),
                    format!("label=com.docker.compose.project={}", project.name),
                    "--filter".to_owned(),
                    format!("label=com.docker.compose.service={}", spec.service),
                ];
                (find.clone(), Create::Compose { up, find })
            }
            Source::Image(image) => (
                label_find(),
                Create::Run {
                    build: None,
                    run: run_args(image.clone()),
                },
            ),
            Source::Build(spec) => {
                let tag = image_tag(local_folder, config_file);
                let mut build = vec![
                    "build".to_owned(),
                    "-f".to_owned(),
                    config_dir.join(sub(&spec.dockerfile)).display().to_string(),
                    "-t".to_owned(),
                    tag.clone(),
                ];
                if let Some(target) = &spec.target {
                    build.extend(["--target".to_owned(), target.clone()]);
                }
                for (key, value) in &spec.args {
                    build.extend(["--build-arg".to_owned(), format!("{key}={}", sub(value))]);
                }
                build.push(config_dir.join(sub(&spec.context)).display().to_string());
                (
                    label_find(),
                    Create::Run {
                        build: Some(build),
                        run: run_args(tag),
                    },
                )
            }
        };
        Self {
            local_folder: local_folder.to_path_buf(),
            config_file: config_file.to_path_buf(),
            find,
            create,
            remote_user: config
                .remote_user
                .clone()
                .or_else(|| config.container_user.clone()),
            post_create: config.post_create_command.clone(),
            post_start: config.post_start_command.clone(),
            workspace_folder,
            config,
        }
    }
}

/// `docker exec` for `argv` in `container`: `-i` when stdin is fed, `-u`
/// and `-w` when given.
pub fn exec_args(
    container: &str,
    user: Option<&str>,
    workdir: Option<&str>,
    interactive: bool,
    argv: &[String],
) -> Vec<String> {
    let mut args = vec!["exec".to_owned()];
    if interactive {
        args.push("-i".to_owned());
    }
    if let Some(user) = user {
        args.extend(["-u".to_owned(), user.to_owned()]);
    }
    if let Some(dir) = workdir {
        args.extend(["-w".to_owned(), dir.to_owned()]);
    }
    args.push(container.to_owned());
    args.extend(argv.iter().cloned());
    args
}

/// The commands of a lifecycle hook, in order, as argv lists (named ones
/// run one after another).
pub fn lifecycle_argvs(command: &LifecycleCommand) -> Vec<Vec<String>> {
    match command {
        LifecycleCommand::Shell(script) => {
            vec![vec!["/bin/sh".to_owned(), "-c".to_owned(), script.clone()]]
        }
        LifecycleCommand::Exec(argv) => vec![argv.clone()],
        LifecycleCommand::Parallel(named) => named
            .iter()
            .flat_map(|(_, command)| lifecycle_argvs(command))
            .collect(),
    }
}
