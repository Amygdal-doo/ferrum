//! Forwarded ports of a remote folder: a dev container's `forwardPorts`
//! start with the connection, and "Remote: Forward a Port…" adds one (a
//! port, or `host:port` as the remote side sees it). Each listens on this
//! machine's loopback, on the same port when it is free. The status menu
//! lists them; picking one stops it.

use std::path::Path;

use ferrum_ui::prelude::*;

use super::super::Workspace;
use super::super::dialogs::DialogKind;

/// `3000` (on the remote side's localhost) or `db:5432`.
pub(crate) fn parse_forward(text: &str) -> Option<(String, u16)> {
    let text = text.trim();
    let (host, port) = match text.rsplit_once(':') {
        Some((host, port)) if !host.is_empty() => (host.trim(), port),
        Some(_) => return None,
        None => ("localhost", text),
    };
    let port = port.trim().parse::<u16>().ok().filter(|p| *p > 0)?;
    Some((host.to_string(), port))
}

impl Workspace {
    /// Starts forwarding each of `ports`.
    pub(super) fn start_forwards(&mut self, ports: &[(String, u16)], cx: &mut Context<Self>) {
        for (host, port) in ports {
            self.add_forward(host, *port, cx);
        }
    }

    fn add_forward(&mut self, host: &str, port: u16, cx: &mut Context<Self>) -> bool {
        let Some(session) = self.remote.session.as_mut() else {
            return false;
        };
        match session.host.forward_port(port, host, port) {
            Ok(forward) => {
                let line = format!(
                    "Forwarding localhost:{} → {host}:{port}",
                    forward.local().port()
                );
                session.forwards.push(forward);
                self.remote_log(line.clone());
                self.info(line, cx);
                true
            }
            Err(error) => {
                let line = format!("Could not forward port {port}: {error}");
                self.remote_log(line.clone());
                self.error(line, cx);
                false
            }
        }
    }

    /// "Remote: Forward a Port…"
    pub(super) fn forward_port_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.remote.session.is_none() {
            self.info("Forwarding ports needs a remote folder", cx);
            return;
        }
        self.open_input_dialog(DialogKind::ForwardPort, Path::new(""), window, cx);
    }

    /// The dialog's port was confirmed.
    pub(in crate::workspace) fn submit_forward_port(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((host, port)) = parse_forward(text) else {
            self.error(format!("“{}” is not a port or host:port", text.trim()), cx);
            return;
        };
        if self.add_forward(&host, port, cx) {
            self.dialog = None;
            self.focus_active(window, cx);
        }
    }

    /// Stops the `index`-th forward.
    pub(crate) fn stop_forward(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(session) = self.remote.session.as_mut() else {
            return;
        };
        if index < session.forwards.len() {
            let forward = session.forwards.remove(index);
            let (host, port) = forward.remote();
            let line = format!(
                "Stopped forwarding localhost:{} → {host}:{port}",
                forward.local().port()
            );
            self.remote_log(line.clone());
            self.info(line, cx);
        }
    }

    /// "localhost:3000 → db:5432" for each forward, in order.
    pub(crate) fn forward_labels(&self) -> Vec<String> {
        self.remote
            .session
            .iter()
            .flat_map(|s| &s.forwards)
            .map(|f| {
                let (host, port) = f.remote();
                format!("localhost:{} → {host}:{port}", f.local().port())
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::parse_forward;

    #[test]
    fn ports_and_hosts() {
        assert_eq!(parse_forward(" 3000 "), Some(("localhost".into(), 3000)));
        assert_eq!(parse_forward("db:5432"), Some(("db".into(), 5432)));
        assert_eq!(parse_forward(":80"), None);
        assert_eq!(parse_forward("web:0"), None);
        assert_eq!(parse_forward("web"), None);
        assert_eq!(parse_forward("70000"), None);
    }
}
