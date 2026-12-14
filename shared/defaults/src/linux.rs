//! Linux: `xdg-mime` for file types and `x-scheme-handler/*`, and
//! `~/.config/xdg-terminals.list` (xdg-terminal-exec) for the default
//! terminal. Compiled everywhere so the tests run on any machine; the
//! command runner and folders are injected.

use std::path::{Path, PathBuf};

use crate::handlers::{HandlerApp, Handlers, Platform, SetOutcome, Target};

/// Runs `xdg-mime` with the given arguments; stdout on success.
pub type Runner = Box<dyn Fn(&[&str]) -> Result<String, String>>;

pub struct LinuxHandlers {
    /// `$XDG_CONFIG_HOME` (`~/.config`).
    pub config_dir: PathBuf,
    /// Where desktop entries are looked up (`$XDG_DATA_HOME` and
    /// `$XDG_DATA_DIRS`, each with `applications/`).
    pub data_dirs: Vec<PathBuf>,
    pub run: Runner,
}

fn xdg_mime(args: &[&str]) -> Result<String, String> {
    let output = std::process::Command::new("xdg-mime")
        .args(args)
        .output()
        .map_err(|e| format!("xdg-mime: {e}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

impl LinuxHandlers {
    /// The real folders and `xdg-mime`.
    #[must_use]
    pub fn from_env() -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        let config_dir = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        let mut data_dirs = vec![
            std::env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".local/share")),
        ];
        let system = std::env::var("XDG_DATA_DIRS")
            .unwrap_or_else(|_| "/usr/local/share:/usr/share".to_owned());
        data_dirs.extend(
            system
                .split(':')
                .filter(|d| !d.is_empty())
                .map(PathBuf::from),
        );
        Self {
            config_dir,
            data_dirs,
            run: Box::new(xdg_mime),
        }
    }

    fn terminals_list(&self) -> PathBuf {
        self.config_dir.join("xdg-terminals.list")
    }

    /// The entries of `xdg-terminals.list`, comments and blanks left out.
    fn terminals(&self) -> Vec<String> {
        std::fs::read_to_string(self.terminals_list())
            .unwrap_or_default()
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(str::to_owned)
            .collect()
    }

    fn desktop_name(&self, id: &str) -> Option<String> {
        self.data_dirs.iter().find_map(|dir| {
            let text = std::fs::read_to_string(dir.join("applications").join(id)).ok()?;
            text.lines()
                .find_map(|l| l.strip_prefix("Name="))
                .map(str::to_owned)
        })
    }
}

/// `xdg-terminals.list` with `id` first and every other line kept.
#[must_use]
pub fn put_terminal_first(list: &str, id: &str) -> String {
    let mut out = format!("{id}\n");
    for line in list.lines() {
        if line.trim() != id {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(path, text).map_err(|e| e.to_string())
}

impl Handlers for LinuxHandlers {
    fn platform(&self) -> Platform {
        Platform::Linux
    }

    fn resolve_extension(&self, _ext: &str) -> Option<String> {
        None
    }

    fn current(&self, target: &Target) -> Option<HandlerApp> {
        let id = match target {
            Target::ContentType(mime) => (self.run)(&["query", "default", mime]).ok()?,
            Target::Scheme(scheme) => {
                (self.run)(&["query", "default", &format!("x-scheme-handler/{scheme}")]).ok()?
            }
            Target::Terminal => self.terminals().into_iter().next()?,
        };
        if id.is_empty() {
            return None;
        }
        let name = self.app_name(&id).unwrap_or_else(|| id.clone());
        Some(HandlerApp { id, name })
    }

    fn set(&self, target: &Target, handler: &str) -> Result<SetOutcome, String> {
        match target {
            Target::ContentType(mime) => (self.run)(&["default", handler, mime])?,
            Target::Scheme(scheme) => {
                (self.run)(&["default", handler, &format!("x-scheme-handler/{scheme}")])?
            }
            Target::Terminal => {
                let path = self.terminals_list();
                let list = std::fs::read_to_string(&path).unwrap_or_default();
                write(&path, &put_terminal_first(&list, handler))?;
                String::new()
            }
        };
        Ok(SetOutcome::Requested)
    }

    fn app_name(&self, handler: &str) -> Option<String> {
        self.desktop_name(handler)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::rc::Rc;

    #[test]
    fn the_terminal_goes_first_and_the_rest_stays() {
        assert_eq!(
            put_terminal_first(
                "# mine\nkitty.desktop\nferrum-term.desktop\n",
                "ferrum-term.desktop"
            ),
            "ferrum-term.desktop\n# mine\nkitty.desktop\n"
        );
        assert_eq!(put_terminal_first("", "a.desktop"), "a.desktop\n");
    }

    #[test]
    fn mime_defaults_go_through_xdg_mime_and_terminals_through_the_list() {
        let dir = tempfile::tempdir().expect("tmp");
        let defaults: Rc<RefCell<HashMap<String, String>>> = Rc::default();
        let seen = defaults.clone();
        let apps = dir.path().join("data/applications");
        std::fs::create_dir_all(&apps).expect("mkdir");
        std::fs::write(
            apps.join("gedit.desktop"),
            "[Desktop Entry]\nName=Text Editor\n",
        )
        .expect("entry");
        let handlers = LinuxHandlers {
            config_dir: dir.path().join("config"),
            data_dirs: vec![dir.path().join("data")],
            run: Box::new(move |args| match args {
                ["query", "default", mime] => {
                    Ok(seen.borrow().get(*mime).cloned().unwrap_or_default())
                }
                ["default", app, mime] => {
                    seen.borrow_mut()
                        .insert((*mime).to_owned(), (*app).to_owned());
                    Ok(String::new())
                }
                _ => Err("unexpected".into()),
            }),
        };
        let markdown = Target::ContentType("text/markdown".into());
        assert_eq!(handlers.current(&markdown), None);
        defaults
            .borrow_mut()
            .insert("text/markdown".into(), "gedit.desktop".into());
        assert_eq!(
            handlers.current(&markdown).map(|h| h.name),
            Some("Text Editor".to_owned())
        );
        handlers
            .set(&markdown, "ferrum-editor.desktop")
            .expect("set");
        assert_eq!(
            defaults.borrow().get("text/markdown").map(String::as_str),
            Some("ferrum-editor.desktop")
        );
        handlers
            .set(&Target::Scheme("ssh".into()), "ferrum-term.desktop")
            .expect("scheme");
        assert!(defaults.borrow().contains_key("x-scheme-handler/ssh"));

        assert_eq!(handlers.current(&Target::Terminal), None);
        handlers
            .set(&Target::Terminal, "ferrum-term.desktop")
            .expect("terminal");
        assert_eq!(
            handlers.current(&Target::Terminal).map(|h| h.id),
            Some("ferrum-term.desktop".to_owned())
        );
    }
}
