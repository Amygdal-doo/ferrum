//! Dev Containers: devcontainer.json fixtures, the docker argument lists
//! of a plan, and bringing a container up against a fake runner (no
//! docker is started).

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use common::{FakeRunner, binaries, is_probe, is_upload};
use ferrumdock_engine::{DockerCli, Endpoint};
use ferrumeditor_host::HostId;
use ferrumeditor_remote::devcontainer::config::{BuildSpec, ComposeSpec, ForwardPort, parse};
use ferrumeditor_remote::devcontainer::plan::{
    Create, KEEP_ALIVE, compose_project_name, image_tag, lifecycle_argvs, substitute,
};
use ferrumeditor_remote::devcontainer::{
    Docker, DockerExecTransport, LifecycleCommand, Plan, Source, find_config, run,
};
use ferrumeditor_remote::install::sha256_hex;
use ferrumeditor_remote::runner::{Invocation, Output};
use ferrumeditor_remote::{Installer, Platform};

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|s| (*s).to_owned()).collect()
}

const IMAGE: &str = r#"
// Image-based, VS Code style.
{
    "name": "Rust", /* the toolchain image */
    "image": "mcr.microsoft.com/devcontainers/rust:1",
    "features": { "ghcr.io/devcontainers/features/node:1": {} },
    "mounts": [
        "source=cargo-cache,target=/usr/local/cargo/registry,type=volume",
        { "source": "${localEnv:HOME}/.ssh", "target": "/home/vscode/.ssh", "type": "bind" },
        42,
    ],
    "containerEnv": { "PROJECT": "${localWorkspaceFolderBasename}", "TZ": "UTC", },
    "remoteUser": "vscode",
    "forwardPorts": [3000, "db:5432", "nonsense"],
    "postCreateCommand": "cargo fetch",
    "postStartCommand": ["git", "status"],
    "runArgs": ["--cap-add=SYS_PTRACE"],
}
"#;

#[test]
fn image_config_with_comments_and_trailing_commas() {
    let config = parse(IMAGE).expect("parse");
    assert_eq!(config.name.as_deref(), Some("Rust"));
    assert_eq!(
        config.source,
        Source::Image("mcr.microsoft.com/devcontainers/rust:1".into())
    );
    assert_eq!(
        config.mounts,
        [
            "source=cargo-cache,target=/usr/local/cargo/registry,type=volume",
            "type=bind,source=${localEnv:HOME}/.ssh,target=/home/vscode/.ssh",
        ]
    );
    assert_eq!(config.container_env.len(), 2);
    assert_eq!(config.remote_user.as_deref(), Some("vscode"));
    assert_eq!(
        config.forward_ports,
        [
            ForwardPort {
                host: None,
                port: 3000
            },
            ForwardPort {
                host: Some("db".into()),
                port: 5432
            },
        ]
    );
    assert_eq!(
        config.post_create_command,
        Some(LifecycleCommand::Shell("cargo fetch".into()))
    );
    assert_eq!(
        config.post_start_command,
        Some(LifecycleCommand::Exec(strings(&["git", "status"])))
    );
    assert_eq!(config.run_args, ["--cap-add=SYS_PTRACE"]);
    // features, the bad mount and the bad port are reported, not fatal.
    assert_eq!(config.warnings.len(), 3, "{:?}", config.warnings);
    assert!(config.warnings[0].contains("features are not supported"));
}

#[test]
fn build_config_and_the_legacy_form() {
    let config = parse(
        r#"{
            "build": {
                "dockerfile": "Dockerfile",
                "context": "..",
                "args": { "VARIANT": "bookworm" },
                "target": "dev",
            },
            "features": {},
        }"#,
    )
    .expect("parse");
    assert_eq!(
        config.source,
        Source::Build(BuildSpec {
            dockerfile: "Dockerfile".into(),
            context: "..".into(),
            args: BTreeMap::from([("VARIANT".into(), "bookworm".into())]),
            target: Some("dev".into()),
        })
    );
    assert!(config.warnings.is_empty(), "empty features are fine");

    let legacy = parse(r#"{ "dockerFile": "Dockerfile.dev" }"#).expect("legacy");
    assert_eq!(
        legacy.source,
        Source::Build(BuildSpec {
            dockerfile: "Dockerfile.dev".into(),
            context: ".".into(),
            args: BTreeMap::new(),
            target: None,
        })
    );
}

#[test]
fn compose_config() {
    let config = parse(
        r#"{
            // compose wins over image
            "dockerComposeFile": ["../docker-compose.yml", "docker-compose.extend.yml"],
            "service": "app",
            "runServices": ["app", "db"],
            "workspaceFolder": "/workspaces/${localWorkspaceFolderBasename}",
            "postCreateCommand": { "deps": "npm ci", "db": ["./migrate", "--yes"] },
        }"#,
    )
    .expect("parse");
    assert_eq!(
        config.source,
        Source::Compose(ComposeSpec {
            files: strings(&["../docker-compose.yml", "docker-compose.extend.yml"]),
            service: "app".into(),
            run_services: strings(&["app", "db"]),
        })
    );
    let hook = config.post_create_command.expect("hook");
    assert_eq!(
        lifecycle_argvs(&hook),
        [
            strings(&["/bin/sh", "-c", "npm ci"]),
            strings(&["./migrate", "--yes"]),
        ]
    );
}

#[test]
fn bad_configs_are_explained() {
    assert!(parse("{}").expect_err("empty").contains("\"image\""));
    assert!(
        parse(r#"{ "dockerComposeFile": "c.yml" }"#)
            .expect_err("no service")
            .contains("service")
    );
    assert!(parse("{ \"image\": ").is_err());
}

#[test]
fn the_config_is_found_in_either_place() {
    let tmp = tempfile::tempdir().expect("tmp");
    assert_eq!(find_config(tmp.path()), None);
    std::fs::write(tmp.path().join(".devcontainer.json"), "{}").expect("write");
    assert_eq!(
        find_config(tmp.path()),
        Some(tmp.path().join(".devcontainer.json"))
    );
    std::fs::create_dir(tmp.path().join(".devcontainer")).expect("dir");
    std::fs::write(tmp.path().join(".devcontainer/devcontainer.json"), "{}").expect("write");
    assert_eq!(
        find_config(tmp.path()),
        Some(tmp.path().join(".devcontainer/devcontainer.json"))
    );
}

#[test]
fn variables_are_substituted() {
    let env = |name: &str| (name == "HOME").then(|| "/Users/me".to_owned());
    let local = Path::new("/src/My App");
    assert_eq!(
        substitute(
            "${localWorkspaceFolder}|${localWorkspaceFolderBasename}|${containerWorkspaceFolder}|${containerWorkspaceFolderBasename}",
            local,
            "/workspaces/app",
            &env
        ),
        "/src/My App|My App|/workspaces/app|app"
    );
    assert_eq!(
        substitute(
            "${localEnv:HOME}/x ${localEnv:NOPE:fallback} ${localEnv:NOPE}|${devcontainerId}|${open",
            local,
            "",
            &env
        ),
        "/Users/me/x fallback |${devcontainerId}|${open"
    );
}

const LOCAL: &str = "/src/app";
const CONFIG: &str = "/src/app/.devcontainer/devcontainer.json";

fn no_env(_: &str) -> Option<String> {
    None
}

fn plan_for(text: &str) -> Plan {
    Plan::new(
        parse(text).expect("parse"),
        Path::new(LOCAL),
        Path::new(CONFIG),
        &no_env,
        |_| true,
    )
}

#[test]
fn image_plan_labels_mounts_and_keeps_the_container_alive() {
    let plan = Plan::new(
        parse(IMAGE).expect("parse"),
        Path::new(LOCAL),
        Path::new(CONFIG),
        &|name| (name == "HOME").then(|| "/Users/me".to_owned()),
        |_| true,
    );
    assert_eq!(plan.workspace_folder, "/workspaces/app");
    assert_eq!(plan.remote_user.as_deref(), Some("vscode"));
    assert_eq!(
        plan.find,
        strings(&[
            "ps",
            "-a",
            "-q",
            "--filter",
            "label=devcontainer.local_folder=/src/app",
            "--filter",
            "label=devcontainer.config_file=/src/app/.devcontainer/devcontainer.json",
        ])
    );
    let Create::Run { build, run } = &plan.create else {
        panic!("a run plan");
    };
    assert_eq!(build, &None);
    assert_eq!(
        run,
        &strings(&[
            "run",
            "-d",
            "--label",
            "devcontainer.local_folder=/src/app",
            "--label",
            "devcontainer.config_file=/src/app/.devcontainer/devcontainer.json",
            "--mount",
            "type=bind,source=/src/app,target=/workspaces/app,consistency=cached",
            "--mount",
            "source=cargo-cache,target=/usr/local/cargo/registry,type=volume",
            "--mount",
            "type=bind,source=/Users/me/.ssh,target=/home/vscode/.ssh",
            "-e",
            "PROJECT=app",
            "-e",
            "TZ=UTC",
            "--cap-add=SYS_PTRACE",
            "--entrypoint",
            "/bin/sh",
            "mcr.microsoft.com/devcontainers/rust:1",
            "-c",
            KEEP_ALIVE,
        ])
    );
}

#[test]
fn custom_workspace_and_no_override() {
    let plan = plan_for(
        r#"{
            "image": "alpine",
            "workspaceFolder": "/code",
            "workspaceMount": "source=${localWorkspaceFolder},target=${containerWorkspaceFolder},type=bind",
            "containerUser": "dev",
            "overrideCommand": false,
        }"#,
    );
    assert_eq!(plan.workspace_folder, "/code");
    assert_eq!(plan.remote_user.as_deref(), Some("dev"));
    let Create::Run { run, .. } = &plan.create else {
        panic!("a run plan");
    };
    assert_eq!(
        run[run.len() - 5..],
        strings(&[
            "--mount",
            "source=/src/app,target=/code,type=bind",
            "-u",
            "dev",
            "alpine",
        ])
    );
}

#[test]
fn build_plan_builds_a_tagged_image_first() {
    let plan = plan_for(
        r#"{ "build": { "dockerfile": "Dockerfile", "context": "..", "args": { "V": "1" }, "target": "dev" } }"#,
    );
    let tag = image_tag(Path::new(LOCAL), Path::new(CONFIG));
    assert!(tag.starts_with("ferrum-devcontainer-"));
    assert_eq!(
        tag,
        image_tag(Path::new(LOCAL), Path::new(CONFIG)),
        "stable"
    );
    let Create::Run { build, run } = &plan.create else {
        panic!("a run plan");
    };
    assert_eq!(
        build.as_ref().expect("build"),
        &strings(&[
            "build",
            "-f",
            "/src/app/.devcontainer/Dockerfile",
            "-t",
            &tag,
            "--target",
            "dev",
            "--build-arg",
            "V=1",
            "/src/app/.devcontainer/..",
        ])
    );
    assert!(run.contains(&tag));
}

#[test]
fn compose_plan_uses_the_compose_labels_and_project() {
    let plan = plan_for(
        r#"{ "dockerComposeFile": "docker-compose.yml", "service": "app", "runServices": ["db"] }"#,
    );
    assert_eq!(
        compose_project_name(Path::new("/src/My App!")),
        "myapp_devcontainer"
    );
    assert_eq!(plan.workspace_folder, "/");
    let Create::Compose { up, find } = &plan.create else {
        panic!("a compose plan");
    };
    assert_eq!(
        up,
        &strings(&[
            "compose",
            "-p",
            "app_devcontainer",
            "--project-directory",
            "/src/app/.devcontainer",
            "-f",
            "/src/app/.devcontainer/docker-compose.yml",
            "up",
            "-d",
            "db",
            "app",
        ])
    );
    assert_eq!(
        find,
        &strings(&[
            "ps",
            "-a",
            "-q",
            "--filter",
            "label=com.docker.compose.project=app_devcontainer",
            "--filter",
            "label=com.docker.compose.service=app",
        ])
    );
    assert_eq!(&plan.find, find);
}

/// A docker that answers by subcommand; `ps` gives `ids` in turn.
fn fake_docker(ids: Vec<&'static str>, running: &'static str) -> (Docker, FakeRunner) {
    let ids = Arc::new(Mutex::new(ids.into_iter()));
    let runner = FakeRunner::new(move |inv: &Invocation| match inv.args[0].as_str() {
        "ps" => Output::ok(ids.lock().expect("ids").next().unwrap_or("")),
        "inspect" => Output::ok(format!("{running}\n")),
        "run" => Output::ok("c0ffee\n"),
        "exec" if inv.args.iter().any(|a| a == "false") => Output::failed(1, "hook failed"),
        _ => Output::ok(""),
    });
    let docker = Docker {
        cli: DockerCli {
            path: PathBuf::from("/usr/local/bin/docker"),
        },
        endpoint: Endpoint::parse("unix:///var/run/docker.sock"),
        runner: Arc::new(runner.clone()),
    };
    (docker, runner)
}

fn subcommands(runner: &FakeRunner) -> Vec<String> {
    runner.calls().iter().map(|c| c.args[0].clone()).collect()
}

#[test]
fn a_new_container_is_created_then_its_hooks_run() {
    let plan = plan_for(
        r#"{ "image": "alpine", "remoteUser": "dev", "postCreateCommand": "make", "postStartCommand": ["false"] }"#,
    );
    let (docker, runner) = fake_docker(vec![""], "true");
    let mut steps = Vec::new();
    let running = run::up(&docker, &plan, &mut |s| steps.push(s.to_owned())).expect("up");
    assert_eq!(running.id, "c0ffee");
    assert!(running.created);
    assert_eq!(subcommands(&runner), ["ps", "run", "exec", "exec"]);
    let calls = runner.calls();
    assert_eq!(calls[0].program, PathBuf::from("/usr/local/bin/docker"));
    assert!(
        calls[0]
            .env
            .iter()
            .any(|(k, v)| k == "DOCKER_HOST" && v == "unix:///var/run/docker.sock")
    );
    assert!(calls[0].env.iter().any(|(k, _)| k == "PATH"));
    assert_eq!(
        calls[2].args,
        strings(&[
            "exec",
            "-u",
            "dev",
            "-w",
            "/workspaces/app",
            "c0ffee",
            "/bin/sh",
            "-c",
            "make"
        ])
    );
    // A failing hook is a warning, not a failure.
    assert_eq!(running.warnings.len(), 1);
    assert!(running.warnings[0].contains("hook failed"));
    assert_eq!(steps.len(), 3);
}

#[test]
fn an_existing_container_is_reused_and_started_when_stopped() {
    let plan = plan_for(
        r#"{ "image": "alpine", "postCreateCommand": "make", "postStartCommand": "echo hi" }"#,
    );
    let (docker, runner) = fake_docker(vec!["abc\n"], "true");
    let running = run::up(&docker, &plan, &mut |_| {}).expect("up");
    assert!(!running.created);
    // postCreateCommand only runs for a new container.
    assert_eq!(subcommands(&runner), ["ps", "inspect", "exec"]);

    let (docker, runner) = fake_docker(vec!["abc\n"], "false");
    run::up(&docker, &plan, &mut |_| {}).expect("up");
    assert_eq!(subcommands(&runner), ["ps", "inspect", "start", "exec"]);
    assert_eq!(runner.calls()[2].args, strings(&["start", "abc"]));
}

#[test]
fn build_and_compose_plans_run_in_order() {
    let plan = plan_for(r#"{ "build": { "dockerfile": "Dockerfile" } }"#);
    let (docker, runner) = fake_docker(vec![""], "true");
    run::up(&docker, &plan, &mut |_| {}).expect("up");
    assert_eq!(subcommands(&runner), ["ps", "build", "run"]);

    let plan = plan_for(r#"{ "dockerComposeFile": "c.yml", "service": "app" }"#);
    let (docker, runner) = fake_docker(vec!["", "d00d\n"], "true");
    let running = run::up(&docker, &plan, &mut |_| {}).expect("up");
    assert_eq!(running.id, "d00d");
    assert_eq!(subcommands(&runner), ["ps", "compose", "ps"]);

    let (docker, _) = fake_docker(vec!["", ""], "true");
    let error = run::up(&docker, &plan, &mut |_| {}).expect_err("no container");
    assert!(error.to_string().contains("container is missing"));
}

#[test]
fn docker_failures_carry_its_stderr() {
    let plan = plan_for(r#"{ "image": "nope" }"#);
    let runner = FakeRunner::new(|inv| match inv.args[0].as_str() {
        "ps" => Output::ok(""),
        _ => Output::failed(125, "Unable to find image 'nope:latest' locally\n"),
    });
    let docker = Docker {
        runner: Arc::new(runner),
        ..Docker::new(DockerCli {
            path: PathBuf::from("docker"),
        })
    };
    let error = run::up(&docker, &plan, &mut |_| {}).expect_err("failed");
    assert!(error.to_string().contains("docker run failed"));
    assert!(error.to_string().contains("Unable to find image"));
}

#[test]
fn the_exec_transport_installs_with_docker_exec() {
    const BINARY: &[u8] = b"server";
    let tmp = tempfile::tempdir().expect("tmp");
    let sha = sha256_hex(BINARY);
    let uploads = Arc::new(AtomicUsize::new(0));
    let counter = uploads.clone();
    let runner = FakeRunner::new(move |inv| {
        if is_probe(inv) {
            Output::ok("Linux aarch64\nhome:/home/dev\n")
        } else {
            counter.fetch_add(1, Ordering::SeqCst);
            Output::ok(format!("sha256:{sha}\n"))
        }
    });
    let docker = Docker {
        runner: Arc::new(runner.clone()),
        ..Docker::new(DockerCli {
            path: PathBuf::from("docker"),
        })
    };
    let transport = DockerExecTransport::new(
        docker,
        "c0ffee",
        Some("dev".into()),
        Installer::with_version(
            "1.2.3",
            binaries(tmp.path(), Platform::LinuxAarch64, BINARY),
        ),
    );
    assert_eq!(transport.host_id(), HostId::Container("c0ffee".into()));
    let installed = transport.ensure_installed().expect("installed");
    assert_eq!(
        installed.path,
        "/home/dev/.ferrum/remote/1.2.3/ferrum-remote-server"
    );
    assert_eq!(uploads.load(Ordering::SeqCst), 1);
    let calls = runner.calls();
    assert_eq!(
        calls[0].args[..6],
        strings(&["exec", "-u", "dev", "c0ffee", "sh", "-c"])
    );
    assert!(is_upload(&calls[1]));
    assert_eq!(
        calls[1].args[..7],
        strings(&["exec", "-i", "-u", "dev", "c0ffee", "sh", "-c"])
    );
    assert_eq!(calls[1].stdin.as_deref(), Some(BINARY));
    assert_eq!(
        transport.exec_args(true, &[installed.path.clone(), "--stdio".into()]),
        strings(&[
            "exec",
            "-i",
            "-u",
            "dev",
            "c0ffee",
            "/home/dev/.ferrum/remote/1.2.3/ferrum-remote-server",
            "--stdio",
        ])
    );
}
