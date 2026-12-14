//! The system's default-handler database behind one trait, so the Settings
//! page, the launcher and the tests share the logic in [`crate::ops`] and
//! only [`Handlers`] touches the system (LaunchServices on macOS,
//! `xdg-mime` on Linux, Settings on Windows). Tests use a mock; nothing
//! here is ever called against the real system in tests except read-only
//! queries.

use crate::table::{Associations, DocType};

/// What a default is set for.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Target {
    /// A macOS content type (UTI) or a Linux MIME type.
    ContentType(String),
    /// A URL scheme (`ssh`).
    Scheme(String),
    /// Linux: the terminal `xdg-terminal-exec` starts
    /// (`~/.config/xdg-terminals.list`).
    Terminal,
}

impl Target {
    /// A stable string key (the previous-handler store).
    #[must_use]
    pub fn key(&self) -> String {
        match self {
            Target::ContentType(t) => format!("type:{t}"),
            Target::Scheme(s) => format!("scheme:{s}"),
            Target::Terminal => "terminal".to_owned(),
        }
    }

    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        if key == "terminal" {
            return Some(Target::Terminal);
        }
        let (kind, value) = key.split_once(':')?;
        match kind {
            "type" => Some(Target::ContentType(value.to_owned())),
            "scheme" => Some(Target::Scheme(value.to_owned())),
            _ => None,
        }
    }

    /// How the target is shown (`public.plain-text`, `ssh://`).
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Target::ContentType(t) => t.clone(),
            Target::Scheme(s) => format!("{s}://"),
            Target::Terminal => "default terminal".to_owned(),
        }
    }
}

/// An app that handles a target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandlerApp {
    /// Bundle identifier (macOS), desktop file id (Linux).
    pub id: String,
    /// Display name ("TextEdit").
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    MacOs,
    Linux,
    Windows,
}

impl Platform {
    #[must_use]
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Platform::MacOs
        } else if cfg!(windows) {
            Platform::Windows
        } else {
            Platform::Linux
        }
    }
}

/// What a set call did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetOutcome {
    /// Done (Linux), or handed to macOS, which may still ask the user.
    Requested,
    /// Windows doesn't let apps set defaults: its Settings page opened.
    OpenedSettings,
}

/// The system's default handlers.
pub trait Handlers {
    fn platform(&self) -> Platform;

    /// The id the system knows `app` by (its bundle id, desktop file).
    fn app_handler_id(&self, app: &Associations) -> String {
        match self.platform() {
            Platform::MacOs => app.bundle_id(),
            Platform::Linux => app.desktop_id(),
            Platform::Windows => app.prog_id(),
        }
    }

    /// The content type macOS uses for files ending in `.ext` on this Mac
    /// (another app's declaration may win over ours).
    fn resolve_extension(&self, ext: &str) -> Option<String>;

    /// The current default for `target`; `None` when there is none or it
    /// can't be read.
    fn current(&self, target: &Target) -> Option<HandlerApp>;

    /// Makes the app with handler id `handler` the default for `target`.
    fn set(&self, target: &Target, handler: &str) -> Result<SetOutcome, String>;

    /// The display name of the app with handler id `handler`.
    fn app_name(&self, handler: &str) -> Option<String>;
}

/// The concrete targets of a row on `platform`: on macOS each type's UTI
/// plus what each extension resolves to on this Mac, on Linux its MIME
/// types, on Windows its extensions (shown only; Settings sets them).
pub fn targets_for(doc: &DocType, handlers: &dyn Handlers) -> Vec<Target> {
    let mut out: Vec<Target> = Vec::new();
    let mut push = |t: Target| {
        if !out.contains(&t) {
            out.push(t);
        }
    };
    match handlers.platform() {
        Platform::MacOs => {
            for ty in doc.types {
                if ty.extensions.is_empty() {
                    push(Target::ContentType(ty.uti.to_owned()));
                }
                for ext in ty.extensions {
                    let uti = handlers
                        .resolve_extension(ext)
                        .unwrap_or_else(|| ty.uti.to_owned());
                    push(Target::ContentType(uti));
                }
            }
        }
        Platform::Linux => {
            for mime in doc.mime_types() {
                push(Target::ContentType(mime.to_owned()));
            }
        }
        Platform::Windows => {
            for ext in doc.extensions() {
                push(Target::ContentType(format!(".{ext}")));
            }
        }
    }
    out
}

/// The target of a URL scheme: on Linux the `x-scheme-handler/` MIME type.
#[must_use]
pub fn scheme_target(scheme: &str, platform: Platform) -> Target {
    match platform {
        Platform::Linux => Target::ContentType(format!("x-scheme-handler/{scheme}")),
        _ => Target::Scheme(scheme.to_owned()),
    }
}

/// The real system's handlers.
#[must_use]
pub fn system() -> Box<dyn Handlers> {
    #[cfg(target_os = "macos")]
    {
        Box::new(crate::macos::MacHandlers)
    }
    #[cfg(windows)]
    {
        Box::new(crate::windows::WindowsHandlers)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        Box::new(crate::linux::LinuxHandlers::from_env())
    }
}
