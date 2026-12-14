//! The associations table: for each Ferrum app, the files it can open
//! (grouped as the Settings page shows them), the URL schemes it handles
//! and the folder actions it offers. Everything else (Info.plist,
//! `.desktop` `MimeType=`, the Windows installer's registry entries, the
//! Default Apps page) is generated from it. The data is in [`crate::data`].

/// What the app does with a file type (`CFBundleTypeRole`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Editor,
    Viewer,
    /// Runs it (`public.unix-executable` in a terminal).
    Shell,
}

impl Role {
    #[must_use]
    pub const fn plist(self) -> &'static str {
        match self {
            Role::Editor => "Editor",
            Role::Viewer => "Viewer",
            Role::Shell => "Shell",
        }
    }
}

/// How strongly the app claims a type (`LSHandlerRank`). `Default` only for
/// formats that are clearly Ferrum's; generic ones are `Alternate`, so
/// installing an app never takes over the user's defaults silently.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rank {
    Default,
    Alternate,
}

impl Rank {
    #[must_use]
    pub const fn plist(self) -> &'static str {
        match self {
            Rank::Default => "Default",
            Rank::Alternate => "Alternate",
        }
    }
}

/// A type macOS has no identifier for, declared in the Info.plist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Declaration {
    pub description: &'static str,
    pub conforms_to: &'static [&'static str],
    /// Ferrum's own format (`UTExportedTypeDeclarations`), else imported.
    pub exported: bool,
}

/// One content type: its UTI, file name extensions and MIME types.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileType {
    pub uti: &'static str,
    pub extensions: &'static [&'static str],
    pub mime_types: &'static [&'static str],
    /// Declared in the app's Info.plist (macOS has no such type).
    pub declare: Option<Declaration>,
}

/// A row of the Default Apps page: one or more content types the app opens
/// the same way (`CFBundleDocumentTypes` entry).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DocType {
    /// Stable id (preferences, tests).
    pub id: &'static str,
    /// The heading it is listed under ("Markdown", "Source code", …).
    pub group: &'static str,
    /// `CFBundleTypeName`, and the row's title.
    pub name: &'static str,
    pub types: &'static [FileType],
    pub role: Role,
    pub rank: Rank,
    /// Whether "Make … default" is offered. Off for folders and
    /// executables: those are only offered in Open With, never taken over.
    pub settable: bool,
}

impl DocType {
    /// Every extension of its types, in order.
    pub fn extensions(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.types.iter().flat_map(|t| t.extensions.iter().copied())
    }

    /// Every MIME type of its types, without repeats.
    #[must_use]
    pub fn mime_types(&self) -> Vec<&'static str> {
        let mut out: Vec<&'static str> = Vec::new();
        for mime in self.types.iter().flat_map(|t| t.mime_types.iter().copied()) {
            if !out.contains(&mime) {
                out.push(mime);
            }
        }
        out
    }
}

/// A URL scheme the app opens (`ssh://`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scheme {
    pub scheme: &'static str,
    /// Row title, e.g. "SSH links".
    pub name: &'static str,
}

/// An action on folders: an Explorer context-menu verb on Windows.
/// (macOS Services need a services provider object, which can't be
/// installed without `unsafe`; see the README.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FolderAction {
    /// Stable id, also the verb's key.
    pub id: &'static str,
    pub title: &'static str,
}

/// Everything one app opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Associations {
    /// Catalog id (`editor`, `term`, …).
    pub app_id: &'static str,
    pub name: &'static str,
    pub binary: &'static str,
    pub docs: &'static [DocType],
    pub schemes: &'static [Scheme],
    pub folder_actions: &'static [FolderAction],
}

impl Associations {
    /// The macOS bundle identifier (`dev.ferrum.<id>`, as in
    /// `scripts/bundle-macos.sh`).
    #[must_use]
    pub fn bundle_id(&self) -> String {
        format!("dev.ferrum.{}", self.app_id)
    }

    /// The Linux desktop entry (`ferrum-<id>.desktop`, as in
    /// `scripts/package-deb.sh`).
    #[must_use]
    pub fn desktop_id(&self) -> String {
        format!("ferrum-{}.desktop", self.app_id)
    }

    /// The Windows ProgID of its documents.
    #[must_use]
    pub fn prog_id(&self) -> String {
        format!("Ferrum.{}.Document", self.app_id)
    }

    /// Group headings in table order, without repeats.
    #[must_use]
    pub fn groups(&self) -> Vec<&'static str> {
        let mut out: Vec<&'static str> = Vec::new();
        for doc in self.docs {
            if !out.contains(&doc.group) {
                out.push(doc.group);
            }
        }
        out
    }

    /// The types to declare in the Info.plist, without repeats.
    #[must_use]
    pub fn declared_types(&self) -> Vec<&'static FileType> {
        let mut out: Vec<&'static FileType> = Vec::new();
        for ty in self.docs.iter().flat_map(|d| d.types.iter()) {
            if ty.declare.is_some() && out.iter().all(|t| t.uti != ty.uti) {
                out.push(ty);
            }
        }
        out
    }

    /// Every MIME type for the `.desktop` entry: the documents' and
    /// `x-scheme-handler/<scheme>` for each scheme.
    #[must_use]
    pub fn desktop_mime_types(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for mime in self.docs.iter().flat_map(DocType::mime_types) {
            if !out.iter().any(|m| m == mime) {
                out.push(mime.to_owned());
            }
        }
        out.extend(
            self.schemes
                .iter()
                .map(|s| format!("x-scheme-handler/{}", s.scheme)),
        );
        out
    }

    /// Whether the app opens anything at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.docs.is_empty() && self.schemes.is_empty()
    }
}

/// The associations of the app with catalog id `app_id`.
#[must_use]
pub fn for_app(app_id: &str) -> Option<&'static Associations> {
    crate::data::ALL.iter().find(|a| a.app_id == app_id)
}

/// The associations of the app whose executable is `binary`.
#[must_use]
pub fn for_binary(binary: &str) -> Option<&'static Associations> {
    crate::data::ALL.iter().find(|a| a.binary == binary)
}

/// Every app with associations.
#[must_use]
pub fn all() -> &'static [Associations] {
    crate::data::ALL
}
