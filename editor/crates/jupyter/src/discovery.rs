//! Finding kernels: the project's `.venv` (when ipykernel is installed in
//! it), `jupyter kernelspec list --json`, and failing that the kernelspec
//! folders Jupyter itself searches.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// How long `jupyter kernelspec list` may take.
const LIST_TIMEOUT: Duration = Duration::from_secs(10);

/// How a kernel wants to be interrupted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InterruptMode {
    /// SIGINT to the kernel process.
    #[default]
    Signal,
    /// An `interrupt_request` on the control channel.
    Message,
}

/// A `kernel.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KernelSpec {
    pub argv: Vec<String>,
    pub display_name: String,
    #[serde(default)]
    pub language: String,
    #[serde(default)]
    pub interrupt_mode: InterruptMode,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub metadata: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpecSource {
    /// The project's virtual environment.
    ProjectVenv,
    /// `jupyter kernelspec list`.
    Jupyter,
    /// A kernelspec folder.
    Directory,
}

/// A kernel that can be started.
#[derive(Debug, Clone, PartialEq)]
pub struct KernelSpecEntry {
    pub name: String,
    pub resource_dir: Option<PathBuf>,
    pub spec: KernelSpec,
    pub source: SpecSource,
}

/// All kernels for a project, project venv first, each name once.
pub async fn discover(project: Option<&Path>) -> Vec<KernelSpecEntry> {
    let mut found: Vec<KernelSpecEntry> = project.and_then(venv_kernel).into_iter().collect();
    let listed = match list_with_jupyter(project).await {
        Some(listed) => listed,
        None => {
            let mut dirs = data_dirs();
            if let Some(venv) = project.and_then(find_venv) {
                dirs.insert(0, venv.join("share").join("jupyter"));
            }
            scan_kernel_dirs(&dirs.iter().map(|d| d.join("kernels")).collect::<Vec<_>>())
        }
    };
    for entry in listed {
        if !found.iter().any(|e| e.name == entry.name) {
            found.push(entry);
        }
    }
    found
}

async fn list_with_jupyter(project: Option<&Path>) -> Option<Vec<KernelSpecEntry>> {
    let jupyter = project
        .and_then(find_venv)
        .map(|venv| venv_bin(&venv, "jupyter"))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("jupyter"));
    let output = tokio::process::Command::new(jupyter)
        .args(["kernelspec", "list", "--json"])
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(LIST_TIMEOUT, output)
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    parse_kernelspec_list(&String::from_utf8_lossy(&output.stdout))
}

/// Parses `jupyter kernelspec list --json`.
pub fn parse_kernelspec_list(json: &str) -> Option<Vec<KernelSpecEntry>> {
    #[derive(Deserialize)]
    struct Listed {
        resource_dir: Option<PathBuf>,
        spec: KernelSpec,
    }
    #[derive(Deserialize)]
    struct List {
        kernelspecs: BTreeMap<String, Listed>,
    }
    let list: List = serde_json::from_str(json).ok()?;
    Some(
        list.kernelspecs
            .into_iter()
            .map(|(name, listed)| KernelSpecEntry {
                name,
                resource_dir: listed.resource_dir,
                spec: listed.spec,
                source: SpecSource::Jupyter,
            })
            .collect(),
    )
}

/// Every `<root>/<name>/kernel.json`, earlier roots winning.
pub fn scan_kernel_dirs(roots: &[PathBuf]) -> Vec<KernelSpecEntry> {
    let mut found: Vec<KernelSpecEntry> = Vec::new();
    for root in roots {
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        dirs.sort();
        for dir in dirs {
            let Some(entry) = read_kernel_dir(&dir) else {
                continue;
            };
            if !found.iter().any(|e| e.name == entry.name) {
                found.push(entry);
            }
        }
    }
    found
}

/// The kernelspec in `dir/kernel.json`; the folder name is the kernel name.
pub fn read_kernel_dir(dir: &Path) -> Option<KernelSpecEntry> {
    let text = std::fs::read_to_string(dir.join("kernel.json")).ok()?;
    let spec: KernelSpec = serde_json::from_str(&text).ok()?;
    Some(KernelSpecEntry {
        name: dir.file_name()?.to_string_lossy().to_lowercase(),
        resource_dir: Some(dir.to_path_buf()),
        spec,
        source: SpecSource::Directory,
    })
}

/// A kernel for the project's `.venv` / `venv` when ipykernel is in it.
pub fn venv_kernel(project: &Path) -> Option<KernelSpecEntry> {
    let venv = find_venv(project)?;
    if !has_ipykernel(&venv) {
        return None;
    }
    let python = venv_bin(&venv, "python");
    let folder = venv.file_name()?.to_string_lossy().into_owned();
    Some(KernelSpecEntry {
        name: "project-venv".into(),
        resource_dir: None,
        spec: KernelSpec {
            argv: [
                python.to_string_lossy().as_ref(),
                "-m",
                "ipykernel_launcher",
                "-f",
                "{connection_file}",
            ]
            .map(String::from)
            .to_vec(),
            display_name: format!("Python ({folder})"),
            language: "python".into(),
            interrupt_mode: InterruptMode::Signal,
            env: BTreeMap::new(),
            metadata: Value::Null,
        },
        source: SpecSource::ProjectVenv,
    })
}

fn find_venv(project: &Path) -> Option<PathBuf> {
    [".venv", "venv"]
        .iter()
        .map(|name| project.join(name))
        .find(|venv| venv_bin(venv, "python").is_file())
}

fn venv_bin(venv: &Path, program: &str) -> PathBuf {
    if cfg!(windows) {
        venv.join("Scripts").join(format!("{program}.exe"))
    } else {
        venv.join("bin").join(program)
    }
}

fn has_ipykernel(venv: &Path) -> bool {
    if cfg!(windows) {
        return venv.join("Lib/site-packages/ipykernel").is_dir();
    }
    let Ok(entries) = std::fs::read_dir(venv.join("lib")) else {
        return false;
    };
    entries
        .flatten()
        .any(|e| e.path().join("site-packages/ipykernel").is_dir())
}

/// Jupyter's per-user data folder (`$JUPYTER_DATA_DIR`, else the
/// platform's).
pub fn user_data_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("JUPYTER_DATA_DIR") {
        return Some(PathBuf::from(dir));
    }
    if cfg!(windows) {
        return std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("jupyter"));
    }
    let home = PathBuf::from(std::env::var_os("HOME")?);
    if cfg!(target_os = "macos") {
        return Some(home.join("Library/Jupyter"));
    }
    Some(match std::env::var_os("XDG_DATA_HOME") {
        Some(data) => PathBuf::from(data).join("jupyter"),
        None => home.join(".local/share/jupyter"),
    })
}

/// The folders Jupyter searches for data (kernelspecs are in `kernels/`),
/// in its order: `$JUPYTER_PATH`, the user's, the active environment's,
/// then the system's.
pub fn data_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("JUPYTER_PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    dirs.extend(user_data_dir());
    for var in ["VIRTUAL_ENV", "CONDA_PREFIX"] {
        if let Some(prefix) = std::env::var_os(var) {
            dirs.push(PathBuf::from(prefix).join("share/jupyter"));
        }
    }
    if cfg!(windows) {
        if let Some(data) = std::env::var_os("PROGRAMDATA") {
            dirs.push(PathBuf::from(data).join("jupyter"));
        }
    } else {
        dirs.push(PathBuf::from("/usr/local/share/jupyter"));
        dirs.push(PathBuf::from("/usr/share/jupyter"));
    }
    dirs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_kernelspec_list_json() {
        let json = r#"{"kernelspecs": {"python3": {"resource_dir": "/k/python3", "spec": {
            "argv": ["python", "-m", "ipykernel_launcher", "-f", "{connection_file}"],
            "env": {}, "display_name": "Python 3 (ipykernel)", "language": "python",
            "interrupt_mode": "signal", "metadata": {"debugger": true}}},
          "ir": {"resource_dir": "/k/ir", "spec": {"argv": ["R", "--slave"],
            "display_name": "R", "language": "R", "interrupt_mode": "message"}}}}"#;
        let specs = parse_kernelspec_list(json).expect("parses");
        assert_eq!(specs.len(), 2);
        let ir = specs.iter().find(|s| s.name == "ir").expect("ir");
        assert_eq!(ir.spec.interrupt_mode, InterruptMode::Message);
        assert_eq!(specs[1].spec.display_name, "Python 3 (ipykernel)");
        assert!(parse_kernelspec_list("not json").is_none());
    }

    #[test]
    fn scans_folders_and_finds_a_project_venv() {
        let dir = tempfile::tempdir().expect("tempdir");
        let kernels = dir.path().join("kernels");
        std::fs::create_dir_all(kernels.join("Julia-1.10")).expect("mkdir");
        std::fs::write(
            kernels.join("Julia-1.10/kernel.json"),
            r#"{"argv": ["julia", "{connection_file}"], "display_name": "Julia 1.10", "language": "julia"}"#,
        )
        .expect("write");
        std::fs::create_dir_all(kernels.join("broken")).expect("mkdir");
        let found = scan_kernel_dirs(&[kernels]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "julia-1.10");
        assert_eq!(found[0].spec.interrupt_mode, InterruptMode::Signal);

        let project = dir.path().join("project");
        assert!(venv_kernel(&project).is_none());
        let venv = project.join(".venv");
        std::fs::create_dir_all(venv.join("bin")).expect("mkdir");
        std::fs::write(venv.join("bin/python"), "").expect("write");
        std::fs::create_dir_all(venv.join("lib/python3.12/site-packages/ipykernel"))
            .expect("mkdir");
        if !cfg!(windows) {
            let entry = venv_kernel(&project).expect("venv kernel");
            assert_eq!(entry.spec.display_name, "Python (.venv)");
            assert!(entry.spec.argv[0].ends_with(".venv/bin/python"));
        }
    }
}
