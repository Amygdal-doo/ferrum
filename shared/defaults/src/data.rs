//! The data of [`crate::table`]. System UTIs where macOS has one; the rest
//! are declared (`dev.ferrum.*`, or the identifier the community uses,
//! such as `net.daringfireball.markdown`). Setting a default resolves each
//! extension to whatever type macOS uses for it on that Mac, so another
//! app's declaration of `.rs` works as well as ours.

use crate::table::{
    Associations, Declaration, DocType, FileType, FolderAction, Rank, Role, Scheme,
};

const fn sys(
    uti: &'static str,
    extensions: &'static [&'static str],
    mime_types: &'static [&'static str],
) -> FileType {
    FileType {
        uti,
        extensions,
        mime_types,
        declare: None,
    }
}

/// A type declared in our Info.plist (`UTImportedTypeDeclarations`).
const fn imported(
    uti: &'static str,
    description: &'static str,
    conforms_to: &'static [&'static str],
    extensions: &'static [&'static str],
    mime_types: &'static [&'static str],
) -> FileType {
    FileType {
        uti,
        extensions,
        mime_types,
        declare: Some(Declaration {
            description,
            conforms_to,
            exported: false,
        }),
    }
}

const TEXT: &[&str] = &["public.plain-text"];
const SOURCE: &[&str] = &["public.source-code", "public.plain-text"];
const SCRIPT: &[&str] = &["public.shell-script"];

// Text
const PLAIN: FileType = sys("public.plain-text", &["txt", "text"], &["text/plain"]);
const LOG: FileType = sys("public.log", &["log"], &["text/x-log"]);
const CONFIG: FileType = imported(
    "dev.ferrum.config",
    "Configuration file",
    TEXT,
    &["conf", "cfg", "ini", "properties", "editorconfig"],
    &["text/x-ini", "text/x-properties"],
);
const MARKDOWN: FileType = imported(
    "net.daringfireball.markdown",
    "Markdown document",
    TEXT,
    &["md", "markdown", "mdown", "mkd"],
    &["text/markdown", "text/x-markdown"],
);
// Data
const JSON: FileType = sys(
    "public.json",
    &["json", "jsonc", "json5"],
    &["application/json"],
);
const YAML: FileType = imported(
    "public.yaml",
    "YAML document",
    TEXT,
    &["yaml", "yml"],
    &["application/yaml", "application/x-yaml", "text/yaml"],
);
const TOML: FileType = imported(
    "dev.ferrum.toml",
    "TOML document",
    TEXT,
    &["toml"],
    &["application/toml", "text/x-toml"],
);
const XML: FileType = sys("public.xml", &["xml"], &["application/xml", "text/xml"]);
const CSV: FileType = sys(
    "public.comma-separated-values-text",
    &["csv"],
    &["text/csv"],
);
const TSV: FileType = sys(
    "public.tab-separated-values-text",
    &["tsv"],
    &["text/tab-separated-values"],
);
// Web
const HTML: FileType = sys("public.html", &["html", "htm"], &["text/html"]);
const CSS: FileType = imported(
    "public.css",
    "CSS style sheet",
    SOURCE,
    &["css"],
    &["text/css"],
);
const JS: FileType = sys(
    "com.netscape.javascript-source",
    &["js", "mjs", "cjs"],
    &["text/javascript", "application/javascript"],
);
const JSX: FileType = imported(
    "dev.ferrum.jsx-source",
    "JSX source",
    SOURCE,
    &["jsx"],
    &["text/jsx"],
);
const TS: FileType = imported(
    "dev.ferrum.typescript-source",
    "TypeScript source",
    SOURCE,
    &["ts", "mts", "cts"],
    &["application/typescript", "text/x-typescript"],
);
const TSX: FileType = imported(
    "dev.ferrum.tsx-source",
    "TSX source",
    SOURCE,
    &["tsx"],
    &["text/tsx"],
);
// Languages
const RUST: FileType = imported(
    "dev.ferrum.rust-source",
    "Rust source",
    SOURCE,
    &["rs"],
    &["text/rust", "text/x-rust"],
);
const GO: FileType = imported(
    "dev.ferrum.go-source",
    "Go source",
    SOURCE,
    &["go"],
    &["text/x-go"],
);
const PYTHON: FileType = sys("public.python-script", &["py", "pyi"], &["text/x-python"]);
const RUBY: FileType = sys("public.ruby-script", &["rb"], &["application/x-ruby"]);
const C: FileType = sys("public.c-source", &["c"], &["text/x-csrc"]);
const C_HEADER: FileType = sys("public.c-header", &["h"], &["text/x-chdr"]);
const CPP: FileType = sys(
    "public.c-plus-plus-source",
    &["cpp", "cc", "cxx"],
    &["text/x-c++src"],
);
const CPP_HEADER: FileType = sys(
    "public.c-plus-plus-header",
    &["hpp", "hh", "hxx"],
    &["text/x-c++hdr"],
);
const SWIFT: FileType = sys("public.swift-source", &["swift"], &["text/x-swift"]);
const JAVA: FileType = sys("com.sun.java-source", &["java"], &["text/x-java"]);
const KOTLIN: FileType = imported(
    "dev.ferrum.kotlin-source",
    "Kotlin source",
    SOURCE,
    &["kt", "kts"],
    &["text/x-kotlin"],
);
const PHP: FileType = sys("public.php-script", &["php"], &["application/x-php"]);
const LUA: FileType = imported(
    "dev.ferrum.lua-source",
    "Lua source",
    SOURCE,
    &["lua"],
    &["text/x-lua"],
);
const SQL: FileType = imported(
    "dev.ferrum.sql",
    "SQL script",
    SOURCE,
    &["sql"],
    &["application/sql", "text/x-sql"],
);
// Shell
const SH: FileType = sys(
    "public.shell-script",
    &["sh"],
    &["application/x-shellscript"],
);
const BASH: FileType = sys(
    "public.bash-script",
    &["bash"],
    &["application/x-shellscript"],
);
const ZSH: FileType = sys(
    "public.zsh-script",
    &["zsh"],
    &["application/x-shellscript"],
);
const CSH: FileType = sys("public.csh-script", &["csh"], &["application/x-csh"]);
const FISH: FileType = imported(
    "dev.ferrum.fish-script",
    "fish script",
    SCRIPT,
    &["fish"],
    &["application/x-fish"],
);
const TERMINAL_SCRIPT: FileType = sys(
    "com.apple.terminal.shell-script",
    &["command", "tool"],
    &["application/x-shellscript"],
);
const EXECUTABLE: FileType = sys("public.unix-executable", &[], &[]);
const FOLDER: FileType = sys("public.folder", &[], &["inode/directory"]);
// Other apps' formats
const HTTP: FileType = imported(
    "dev.ferrum.http-request",
    "HTTP request file",
    TEXT,
    &["http", "rest"],
    &["application/x-http-request"],
);
const HAR: FileType = imported(
    "dev.ferrum.har",
    "HTTP Archive",
    &["public.json"],
    &["har"],
    &["application/har+json"],
);
const SQLITE: FileType = imported(
    "dev.ferrum.sqlite",
    "SQLite database",
    &["public.data"],
    &["sqlite", "sqlite3", "db"],
    &["application/vnd.sqlite3", "application/x-sqlite3"],
);
const PATCH: FileType = imported(
    "dev.ferrum.patch",
    "Patch",
    TEXT,
    &["patch", "diff"],
    &["text/x-patch", "text/x-diff"],
);
const DOCKERFILE: FileType = imported(
    "dev.ferrum.dockerfile",
    "Dockerfile",
    TEXT,
    &["dockerfile"],
    &["text/x-dockerfile"],
);
const DOTENV: FileType = imported(
    "dev.ferrum.dotenv",
    "Environment file",
    TEXT,
    &["env"],
    &["text/x-dotenv"],
);
/// FerrumVariables' encrypted bundle: Ferrum's own format.
const FENV: FileType = FileType {
    uti: "dev.ferrum.fenv-bundle",
    extensions: &["fenv"],
    mime_types: &["application/x-ferrum-fenv"],
    declare: Some(Declaration {
        description: "FerrumVariables bundle",
        conforms_to: TEXT,
        exported: true,
    }),
};

const fn doc(
    id: &'static str,
    group: &'static str,
    name: &'static str,
    types: &'static [FileType],
    role: Role,
    rank: Rank,
) -> DocType {
    DocType {
        id,
        group,
        name,
        types,
        role,
        rank,
        settable: true,
    }
}

/// Offered in Open With only, never made the default.
const fn open_with(
    id: &'static str,
    group: &'static str,
    name: &'static str,
    types: &'static [FileType],
    role: Role,
) -> DocType {
    DocType {
        id,
        group,
        name,
        types,
        role,
        rank: Rank::Alternate,
        settable: false,
    }
}

use Rank::{Alternate, Default};
use Role::{Editor, Shell, Viewer};

const EDITOR_DOCS: &[DocType] = &[
    doc(
        "text",
        "Text",
        "Plain text",
        &[PLAIN, LOG],
        Editor,
        Alternate,
    ),
    doc(
        "config",
        "Text",
        "Configuration files",
        &[CONFIG],
        Editor,
        Alternate,
    ),
    doc(
        "markdown",
        "Markdown",
        "Markdown",
        &[MARKDOWN],
        Editor,
        Alternate,
    ),
    doc("json", "Data", "JSON", &[JSON], Editor, Alternate),
    doc("yaml", "Data", "YAML", &[YAML], Editor, Alternate),
    doc("toml", "Data", "TOML", &[TOML], Editor, Alternate),
    doc("xml", "Data", "XML", &[XML], Editor, Alternate),
    doc("csv", "Data", "CSV and TSV", &[CSV, TSV], Editor, Alternate),
    doc("html", "Web", "HTML", &[HTML], Editor, Alternate),
    doc("css", "Web", "CSS", &[CSS], Editor, Alternate),
    doc(
        "javascript",
        "Web",
        "JavaScript",
        &[JS, JSX],
        Editor,
        Alternate,
    ),
    doc(
        "typescript",
        "Web",
        "TypeScript",
        &[TS, TSX],
        Editor,
        Alternate,
    ),
    doc("rust", "Source code", "Rust", &[RUST], Editor, Alternate),
    doc("go", "Source code", "Go", &[GO], Editor, Alternate),
    doc(
        "python",
        "Source code",
        "Python",
        &[PYTHON],
        Editor,
        Alternate,
    ),
    doc("ruby", "Source code", "Ruby", &[RUBY], Editor, Alternate),
    doc(
        "c",
        "Source code",
        "C and C++",
        &[C, C_HEADER, CPP, CPP_HEADER],
        Editor,
        Alternate,
    ),
    doc("swift", "Source code", "Swift", &[SWIFT], Editor, Alternate),
    doc(
        "java",
        "Source code",
        "Java and Kotlin",
        &[JAVA, KOTLIN],
        Editor,
        Alternate,
    ),
    doc("php", "Source code", "PHP", &[PHP], Editor, Alternate),
    doc("lua", "Source code", "Lua", &[LUA], Editor, Alternate),
    doc("sql", "Source code", "SQL", &[SQL], Editor, Alternate),
    doc(
        "scripts",
        "Shell scripts",
        "Shell scripts",
        &[SH, BASH, ZSH, FISH],
        Editor,
        Alternate,
    ),
    open_with("folders", "Folders", "Folders", &[FOLDER], Viewer),
];

const TERM_DOCS: &[DocType] = &[
    doc(
        "terminal-scripts",
        "Shell scripts",
        "Terminal scripts (.command, .tool)",
        &[TERMINAL_SCRIPT],
        Shell,
        Alternate,
    ),
    doc(
        "scripts",
        "Shell scripts",
        "Shell scripts",
        &[SH, BASH, ZSH, CSH, FISH],
        Shell,
        Alternate,
    ),
    open_with(
        "executables",
        "Shell scripts",
        "Unix executables",
        &[EXECUTABLE],
        Shell,
    ),
    open_with("folders", "Folders", "Folders", &[FOLDER], Viewer),
];

const API_DOCS: &[DocType] = &[
    doc(
        "http",
        "Requests",
        "HTTP request files (.http, .rest)",
        &[HTTP],
        Viewer,
        Alternate,
    ),
    doc(
        "har",
        "Requests",
        "HTTP Archives (.har)",
        &[HAR],
        Viewer,
        Alternate,
    ),
];

const DATA_DOCS: &[DocType] = &[
    doc(
        "sqlite",
        "Databases",
        "SQLite databases",
        &[SQLITE],
        Editor,
        Alternate,
    ),
    doc("sql", "Databases", "SQL scripts", &[SQL], Editor, Alternate),
];

const GIT_DOCS: &[DocType] = &[
    doc(
        "patch",
        "Patches",
        "Patches and diffs",
        &[PATCH],
        Viewer,
        Alternate,
    ),
    open_with(
        "folders",
        "Folders",
        "Repositories (folders)",
        &[FOLDER],
        Viewer,
    ),
];

const DOCK_DOCS: &[DocType] = &[doc(
    "dockerfile",
    "Containers",
    "Dockerfiles (.dockerfile)",
    &[DOCKERFILE],
    Viewer,
    Alternate,
)];

const ENV_DOCS: &[DocType] = &[
    doc(
        "fenv",
        "Variables",
        "FerrumVariables bundles",
        &[FENV],
        Editor,
        Default,
    ),
    doc(
        "dotenv",
        "Variables",
        "Environment files (.env)",
        &[DOTENV],
        Editor,
        Alternate,
    ),
];

const fn app(
    app_id: &'static str,
    name: &'static str,
    binary: &'static str,
    docs: &'static [DocType],
    schemes: &'static [Scheme],
    folder_actions: &'static [FolderAction],
) -> Associations {
    Associations {
        app_id,
        name,
        binary,
        docs,
        schemes,
        folder_actions,
    }
}

/// Every app that opens something. FerrumKit, FerrumPorts, FerrumSystem,
/// FerrumEngineer and the launcher open nothing.
pub const ALL: &[Associations] = &[
    app(
        "editor",
        "FerrumIDE",
        "ferrumeditor",
        EDITOR_DOCS,
        &[],
        &[FolderAction {
            id: "open",
            title: "Open in FerrumIDE",
        }],
    ),
    app(
        "term",
        "FerrumTerm",
        "ferrumterm",
        TERM_DOCS,
        &[Scheme {
            scheme: "ssh",
            name: "SSH links (ssh://)",
        }],
        &[FolderAction {
            id: "open",
            title: "Open in FerrumTerm",
        }],
    ),
    app("api", "FerrumAPI", "ferrumapi", API_DOCS, &[], &[]),
    app("data", "FerrumData", "ferrumdata", DATA_DOCS, &[], &[]),
    app(
        "git",
        "FerrumGIT",
        "ferrumgit",
        GIT_DOCS,
        &[],
        &[FolderAction {
            id: "open",
            title: "Open in FerrumGIT",
        }],
    ),
    app(
        "dock",
        "FerrumContainers",
        "ferrumdock",
        DOCK_DOCS,
        &[],
        &[],
    ),
    app("env", "FerrumVariables", "ferrumenv", ENV_DOCS, &[], &[]),
];
