//! The login shell's environment (an app started from the Dock has a
//! minimal `PATH`).

/// Asks the user's login shell for its `PATH` (a few seconds at most).
pub fn login_shell_path() -> Option<String> {
    if cfg!(windows) {
        return None;
    }
    let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty())?;
    let mut child = std::process::Command::new(shell)
        .args([
            "-l",
            "-i",
            "-c",
            "printf '\\n__FERRUM_PATH__%s\\n' \"$PATH\"",
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            _ => {
                child.kill().ok();
                child.wait().ok();
                return None;
            }
        }
    }
    let mut out = String::new();
    std::io::Read::read_to_string(&mut child.stdout.take()?, &mut out).ok()?;
    out.lines()
        .find_map(|l| l.strip_prefix("__FERRUM_PATH__"))
        .map(str::to_string)
        .filter(|p| !p.is_empty())
}
