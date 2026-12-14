//! Dev Containers: open a folder inside the container its
//! `.devcontainer/devcontainer.json` (or `.devcontainer.json`) describes.
//!
//! [`config`] reads the file (JSONC), [`plan`] turns it into `docker`
//! argument lists, [`run`] brings the container up through the `docker`
//! CLI, and [`DockerExecTransport`] serves the editor from inside it.
//! [`open`] does all of it.

pub mod config;
mod exec;
pub mod jsonc;
pub mod plan;
pub mod run;

use std::io;
use std::path::{Path, PathBuf};

pub use config::{DevContainerConfig, LifecycleCommand, Source};
pub use exec::DockerExecTransport;
pub use plan::Plan;
pub use run::{Docker, Running};

use crate::{Installer, RemoteHost, connect_installing};

/// Where a folder's config may be, in order.
pub const CONFIG_PATHS: [&str; 2] = [".devcontainer/devcontainer.json", ".devcontainer.json"];

/// The folder's config file, if it has one.
pub fn find_config(folder: &Path) -> Option<PathBuf> {
    CONFIG_PATHS
        .iter()
        .map(|p| folder.join(p))
        .find(|p| p.is_file())
}

/// Reads and parses the folder's config: `(config file, config)`.
pub fn load(folder: &Path) -> io::Result<(PathBuf, DevContainerConfig)> {
    let file = find_config(folder).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "{} has no .devcontainer/devcontainer.json",
                folder.display()
            ),
        )
    })?;
    let text = std::fs::read_to_string(&file)?;
    let config = config::parse(&text).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{}: {e}", file.display()),
        )
    })?;
    Ok((file, config))
}

/// The plan for `folder` from the real environment.
pub fn plan(folder: &Path) -> io::Result<Plan> {
    let folder = folder.canonicalize()?;
    let (file, config) = load(&folder)?;
    Ok(Plan::new(
        config,
        &folder,
        &file,
        &|name| std::env::var(name).ok(),
        Path::exists,
    ))
}

/// Brings the folder's dev container up and connects to it. Blocking:
/// call off the UI thread.
pub fn open(
    folder: &Path,
    docker: &Docker,
    installer: Installer,
    progress: &mut dyn FnMut(&str),
) -> io::Result<(RemoteHost, Running)> {
    let plan = plan(folder)?;
    let running = run::up(docker, &plan, progress)?;
    progress("Connecting…");
    let transport = DockerExecTransport::new(
        docker.clone(),
        running.id.clone(),
        running.remote_user.clone(),
        installer,
    );
    let host = connect_installing(transport.host_id(), transport)?;
    Ok((host, running))
}
