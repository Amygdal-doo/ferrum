//! Running a [`Plan`] with the `docker` CLI (found the way FerrumContainers
//! finds it): reuse a labelled container (starting it when stopped) or
//! build and create one, then run the lifecycle commands.

use std::io;
use std::sync::Arc;

use ferrumdock_engine::{DockerCli, Endpoint};

use super::plan::{Create, Plan, exec_args, lifecycle_argvs};
use crate::runner::{Invocation, Runner, SystemRunner};

/// The `docker` CLI against one engine.
#[derive(Clone)]
pub struct Docker {
    pub cli: DockerCli,
    /// `DOCKER_HOST` for every command (`None`: the CLI's own context).
    pub endpoint: Option<Endpoint>,
    pub runner: Arc<dyn Runner>,
}

impl Docker {
    pub fn new(cli: DockerCli) -> Self {
        Self {
            cli,
            endpoint: None,
            runner: Arc::new(SystemRunner),
        }
    }

    /// `docker` from `PATH` or a well-known install location.
    pub fn detect() -> io::Result<Self> {
        DockerCli::detect().map(Self::new).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "the docker CLI was not found (install Docker Desktop, OrbStack or Colima)",
            )
        })
    }

    pub fn invocation(&self, args: Vec<String>) -> Invocation {
        let mut invocation = Invocation::new(&self.cli.path, args);
        invocation
            .env
            .push(("PATH".to_owned(), self.cli.child_path()));
        if let Some(endpoint) = &self.endpoint {
            invocation
                .env
                .push(("DOCKER_HOST".to_owned(), endpoint.docker_host().into()));
        }
        invocation
    }

    /// Runs `docker <args>`; stdout, or an error with docker's stderr.
    pub fn run(&self, args: Vec<String>, what: &str) -> io::Result<String> {
        self.runner.run(&self.invocation(args))?.check(what)
    }
}

/// A dev container that is up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Running {
    pub id: String,
    /// False when an existing container was reused.
    pub created: bool,
    pub remote_user: Option<String>,
    pub workspace_folder: String,
    /// Lifecycle commands that failed (the container is usable anyway).
    pub warnings: Vec<String>,
}

fn first_id(stdout: &str) -> Option<String> {
    stdout
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(str::to_owned)
}

/// Brings `plan` up. `progress` gets one line per step.
pub fn up(docker: &Docker, plan: &Plan, progress: &mut dyn FnMut(&str)) -> io::Result<Running> {
    let existing = first_id(&docker.run(plan.find.clone(), "docker ps")?);
    let (id, created) = match existing {
        Some(id) => {
            let running = docker.run(
                vec![
                    "inspect".into(),
                    "-f".into(),
                    "{{.State.Running}}".into(),
                    id.clone(),
                ],
                "docker inspect",
            )?;
            if running.trim() != "true" {
                progress("Starting the dev container…");
                docker.run(vec!["start".into(), id.clone()], "docker start")?;
            }
            (id, false)
        }
        None => (create(docker, plan, progress)?, true),
    };
    let mut warnings = plan.config.warnings.clone();
    let hooks = [
        (
            "postCreateCommand",
            plan.post_create.as_ref().filter(|_| created),
        ),
        ("postStartCommand", plan.post_start.as_ref()),
    ];
    for (name, command) in hooks {
        let Some(command) = command else { continue };
        progress(&format!("Running {name}…"));
        for argv in lifecycle_argvs(command) {
            let args = exec_args(
                &id,
                plan.remote_user.as_deref(),
                Some(&plan.workspace_folder),
                false,
                &argv,
            );
            if let Err(error) = docker.run(args, name) {
                warnings.push(error.to_string());
            }
        }
    }
    Ok(Running {
        id,
        created,
        remote_user: plan.remote_user.clone(),
        workspace_folder: plan.workspace_folder.clone(),
        warnings,
    })
}

fn create(docker: &Docker, plan: &Plan, progress: &mut dyn FnMut(&str)) -> io::Result<String> {
    match &plan.create {
        Create::Run { build, run } => {
            if let Some(build) = build {
                progress("Building the dev container image…");
                docker.run(build.clone(), "docker build")?;
            }
            progress("Creating the dev container…");
            first_id(&docker.run(run.clone(), "docker run")?)
                .ok_or_else(|| io::Error::other("docker run printed no container id"))
        }
        Create::Compose { up, find } => {
            progress("Starting the compose services…");
            docker.run(up.clone(), "docker compose up")?;
            first_id(&docker.run(find.clone(), "docker ps")?).ok_or_else(|| {
                io::Error::other("docker compose started, but the service's container is missing")
            })
        }
    }
}
