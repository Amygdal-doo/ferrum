//! Docker in the "+" menu, as Warp's Docker extension: the running
//! containers, each opening a tab with a shell inside it (`docker exec`),
//! and FerrumContainers for everything else.

/// A running container: (name, image).
pub(crate) type Container = (String, String);

/// Most containers listed.
const MAX: usize = 12;

/// The running containers, by the `docker` CLI; empty without Docker (or
/// with its engine stopped).
pub(crate) fn running() -> Vec<Container> {
    if ferrum_ui::integrations::find_executable("docker").is_none() {
        return Vec::new();
    }
    let output = std::process::Command::new("docker")
        .args(["ps", "--format", "{{.Names}}\t{{.Image}}"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    match output {
        Ok(out) if out.status.success() => parse_ps(&String::from_utf8_lossy(&out.stdout)),
        _ => Vec::new(),
    }
}

fn parse_ps(text: &str) -> Vec<Container> {
    text.lines()
        .filter_map(|line| {
            let (name, image) = line.split_once('\t')?;
            let name = name.trim();
            (!name.is_empty()).then(|| (name.to_owned(), image.trim().to_owned()))
        })
        .take(MAX)
        .collect()
}

/// The command opening a shell in container `name` (bash when it has one).
pub(crate) fn shell_command(name: &str) -> String {
    format!(
        "docker exec -it {} sh -c 'command -v bash >/dev/null && exec bash || exec sh'",
        quote(name)
    )
}

fn quote(word: &str) -> String {
    if word
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

/// Opens FerrumContainers (installed by FerrumLauncher).
pub(crate) fn open_containers_app() -> Result<(), String> {
    let missing = || "FerrumContainers is not installed. Install it in FerrumLauncher.".to_owned();
    if cfg!(target_os = "macos") {
        // `open` fails at once when the app is missing.
        let status = std::process::Command::new("open")
            .args(["-a", "FerrumContainers"])
            .status()
            .map_err(|_| missing())?;
        return if status.success() {
            Ok(())
        } else {
            Err(missing())
        };
    }
    std::process::Command::new("ferrumdock")
        .spawn()
        .map(drop)
        .map_err(|_| missing())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_names_and_images() {
        assert_eq!(
            parse_ps("web\tnginx:1.27\ndb\tpostgres:16\n\n"),
            [
                ("web".to_owned(), "nginx:1.27".to_owned()),
                ("db".to_owned(), "postgres:16".to_owned())
            ]
        );
        assert!(shell_command("web").starts_with("docker exec -it web sh -c"));
        assert_eq!(quote("odd name"), "'odd name'");
    }
}
