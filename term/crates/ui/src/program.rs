//! The program a tab runs, as its tab and header show it: Vim's tab reads
//! "Vim" with Vim's green until Vim exits, then the shell's name again. A
//! command that is not a full-screen tool (a build, a test run) counts as
//! running, and its tab and sidebar row get the running light.

use ferrum_ui::components::IconName;
use ferrum_ui::gpui::{Hsla, rgb};
use ferrumterm_protocol::{BlockInfo, ProgramState, WindowInfo};

/// How a known program shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Look {
    pub name: &'static str,
    pub icon: IconName,
    /// `0xRRGGBB`.
    pub color: u32,
    /// Waits for you (an editor, a pager, a monitor), so it is not "running".
    pub interactive: bool,
}

impl Look {
    pub fn hsla(&self) -> Hsla {
        rgb(self.color).into()
    }
}

const fn look(name: &'static str, icon: IconName, color: u32, interactive: bool) -> Look {
    Look {
        name,
        icon,
        color,
        interactive,
    }
}

/// Programs with a look of their own, by executable name.
pub(crate) fn known(program: &str) -> Option<Look> {
    Some(match program {
        "vim" | "vi" | "gvim" => look("Vim", IconName::FileCode, 0x57a143, true),
        "nvim" => look("Neovim", IconName::FileCode, 0x57a143, true),
        "hx" | "helix" => look("Helix", IconName::FileCode, 0x9b6bdf, true),
        "nano" | "micro" | "emacs" | "kak" => look("Editor", IconName::Pencil, 0x6cb6ff, true),
        "less" | "more" | "man" | "bat" => look("Reader", IconName::BookOpen, 0x9aa5b1, true),
        "htop" | "btop" | "top" | "btm" | "glances" => {
            look("Activity", IconName::Activity, 0x7aa2f7, true)
        }
        "lazygit" | "tig" | "gitui" => look("Git", IconName::GitBranch, 0xf05133, true),
        "lazydocker" | "k9s" => look("Containers", IconName::Container, 0x2496ed, true),
        "ssh" | "mosh" | "et" => look("SSH", IconName::Server, 0x56b6c2, true),
        "docker" | "podman" | "kubectl" => look("Containers", IconName::Container, 0x2496ed, false),
        "cargo" | "rustc" => look("Cargo", IconName::Hammer, 0xdea584, false),
        "npm" | "pnpm" | "yarn" | "bun" | "deno" | "node" | "npx" => {
            look("Node", IconName::Package, 0x8cc84b, false)
        }
        "python" | "python3" | "uv" | "pip" | "pytest" => {
            look("Python", IconName::Braces, 0x4b8bbe, false)
        }
        "go" => look("Go", IconName::Braces, 0x00add8, false),
        "make" | "just" | "cmake" | "ninja" => look("Build", IconName::Hammer, 0xe5c07b, false),
        "flutter" | "dart" => look("Flutter", IconName::Smartphone, 0x54c5f8, false),
        _ => return None,
    })
}

/// The pane a tab is about (its focused one).
pub(crate) fn focused(w: &WindowInfo) -> Option<&BlockInfo> {
    w.blocks
        .iter()
        .find(|b| b.id == w.focused)
        .or(w.blocks.first())
}

/// The program `b` runs now and how it shows (`None` for the shell).
pub(crate) fn of_block(b: &BlockInfo) -> Option<(&str, Option<Look>)> {
    let program = b.program.as_deref()?;
    Some((program, known(program)))
}

/// What the tab of `w` is called while a program runs in it: the
/// program's name (an agent's is left to the agent's own title).
pub(crate) fn tab_name(w: &WindowInfo) -> Option<String> {
    let b = focused(w)?;
    if b.agent.is_some() {
        return None;
    }
    let (program, look) = of_block(b)?;
    Some(look.map_or_else(|| program.to_owned(), |l| l.name.to_owned()))
}

/// The look of `w`'s tab and header: its program's, while one runs.
pub(crate) fn tab_look(w: &WindowInfo) -> Option<Look> {
    focused(w).and_then(of_block).and_then(|(_, look)| look)
}

/// Whether `b` is busy: an agent at work, or a command (not an editor or
/// another tool that waits for you) in the foreground.
pub(crate) fn running(b: &BlockInfo) -> bool {
    if b.exited.is_some() {
        return false;
    }
    if b.agent.is_some() {
        return b
            .status
            .as_ref()
            .is_some_and(|s| s.state == ProgramState::Working);
    }
    of_block(b).is_some_and(|(_, look)| !look.is_some_and(|l| l.interactive))
}

/// Whether any pane of `w` is busy.
pub(crate) fn window_running(w: &WindowInfo) -> bool {
    w.blocks.iter().any(running)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrumterm_protocol::ProgramStatus;

    fn block(program: Option<&str>, agent: Option<&str>) -> BlockInfo {
        BlockInfo {
            id: ferrumterm_protocol::BlockId(1),
            label: None,
            title: String::new(),
            command: Vec::new(),
            cwd: None,
            pid: None,
            cols: 80,
            rows: 24,
            status: None,
            exited: None,
            agent: agent.map(str::to_owned),
            program: program.map(str::to_owned),
        }
    }

    #[test]
    fn commands_run_editors_wait() {
        assert!(running(&block(Some("cargo"), None)));
        assert!(running(&block(Some("some-script"), None)));
        assert!(!running(&block(Some("nvim"), None)));
        assert!(!running(&block(None, None)));
    }

    #[test]
    fn an_agent_runs_while_it_works() {
        let mut b = block(Some("node"), Some("claude"));
        assert!(!running(&b));
        b.status = Some(ProgramStatus {
            state: ProgramState::Working,
            progress: None,
            kind: None,
            message: None,
            updated_ms: 0,
        });
        assert!(running(&b));
    }

    #[test]
    fn names_follow_the_program() {
        assert_eq!(known("nvim").map(|l| l.name), Some("Neovim"));
        assert_eq!(known("zsh"), None);
    }
}
