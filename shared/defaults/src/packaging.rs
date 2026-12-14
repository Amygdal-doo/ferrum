//! Packaging fragments generated from the table and checked in under
//! `packaging/` (regenerate with `cargo run -p ferrum-defaults --bin
//! ferrum-assoc`; a test fails while they are stale):
//!
//! - `packaging/macos/associations/<id>.plist`: keys spliced into the
//!   Info.plist by `scripts/bundle-macos.sh`;
//! - `packaging/linux/mime/<id>.txt`: the `MimeType=` value
//!   `scripts/package-deb.sh` puts in the `.desktop` entry;
//! - `packaging/windows/assoc/<id>.iss`: the `[Registry]` section
//!   `packaging/windows/ferrum.iss` includes.

use std::fmt::Write as _;

use crate::table::{Associations, FileType};

/// Relative paths (from the repository root) and contents of every
/// fragment, for every app with associations.
#[must_use]
pub fn fragments() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for app in crate::table::all() {
        let id = app.app_id;
        out.push((
            format!("packaging/macos/associations/{id}.plist"),
            plist_fragment(app),
        ));
        out.push((
            format!("packaging/linux/mime/{id}.txt"),
            format!("{}\n", desktop_mime_value(app)),
        ));
        out.push((
            format!("packaging/windows/assoc/{id}.iss"),
            windows_registry(app),
        ));
    }
    out
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn string_array(out: &mut String, indent: &str, items: &[&str]) {
    let _ = writeln!(out, "{indent}<array>");
    for item in items {
        let _ = writeln!(out, "{indent}  <string>{}</string>", escape(item));
    }
    let _ = writeln!(out, "{indent}</array>");
}

fn key(out: &mut String, indent: &str, name: &str) {
    let _ = writeln!(out, "{indent}<key>{name}</key>");
}

fn string(out: &mut String, indent: &str, name: &str, value: &str) {
    key(out, indent, name);
    let _ = writeln!(out, "{indent}<string>{}</string>", escape(value));
}

/// The Info.plist keys for `app`, as `<key>…</key><value>` pairs indented
/// for the top-level `<dict>`: `CFBundleDocumentTypes`,
/// `UTImportedTypeDeclarations` / `UTExportedTypeDeclarations` and
/// `CFBundleURLTypes`. Empty for an app that opens nothing.
#[must_use]
pub fn plist_fragment(app: &Associations) -> String {
    let mut out = String::new();
    if !app.docs.is_empty() {
        key(&mut out, "  ", "CFBundleDocumentTypes");
        out.push_str("  <array>\n");
        for doc in app.docs {
            out.push_str("    <dict>\n");
            string(&mut out, "      ", "CFBundleTypeName", doc.name);
            string(&mut out, "      ", "CFBundleTypeRole", doc.role.plist());
            string(&mut out, "      ", "LSHandlerRank", doc.rank.plist());
            key(&mut out, "      ", "LSItemContentTypes");
            let utis: Vec<&str> = doc.types.iter().map(|t| t.uti).collect();
            string_array(&mut out, "      ", &utis);
            out.push_str("    </dict>\n");
        }
        out.push_str("  </array>\n");
    }
    let declared = app.declared_types();
    for (exported, plist_key) in [
        (false, "UTImportedTypeDeclarations"),
        (true, "UTExportedTypeDeclarations"),
    ] {
        let types: Vec<&FileType> = declared
            .iter()
            .copied()
            .filter(|t| t.declare.is_some_and(|d| d.exported == exported))
            .collect();
        if types.is_empty() {
            continue;
        }
        key(&mut out, "  ", plist_key);
        out.push_str("  <array>\n");
        for ty in types {
            type_declaration(&mut out, ty);
        }
        out.push_str("  </array>\n");
    }
    if !app.schemes.is_empty() {
        key(&mut out, "  ", "CFBundleURLTypes");
        out.push_str("  <array>\n");
        for scheme in app.schemes {
            out.push_str("    <dict>\n");
            string(&mut out, "      ", "CFBundleTypeRole", "Viewer");
            string(
                &mut out,
                "      ",
                "CFBundleURLName",
                &format!("{}.{}", app.bundle_id(), scheme.scheme),
            );
            key(&mut out, "      ", "CFBundleURLSchemes");
            string_array(&mut out, "      ", &[scheme.scheme]);
            out.push_str("    </dict>\n");
        }
        out.push_str("  </array>\n");
    }
    out
}

fn type_declaration(out: &mut String, ty: &FileType) {
    let Some(declare) = ty.declare else { return };
    out.push_str("    <dict>\n");
    string(out, "      ", "UTTypeIdentifier", ty.uti);
    string(out, "      ", "UTTypeDescription", declare.description);
    key(out, "      ", "UTTypeConformsTo");
    string_array(out, "      ", declare.conforms_to);
    key(out, "      ", "UTTypeTagSpecification");
    out.push_str("      <dict>\n");
    key(out, "        ", "public.filename-extension");
    string_array(out, "        ", ty.extensions);
    if !ty.mime_types.is_empty() {
        key(out, "        ", "public.mime-type");
        string_array(out, "        ", ty.mime_types);
    }
    out.push_str("      </dict>\n");
    out.push_str("    </dict>\n");
}

/// The `.desktop` entry's `MimeType=` value: `a;b;` (empty when none).
#[must_use]
pub fn desktop_mime_value(app: &Associations) -> String {
    app.desktop_mime_types()
        .iter()
        .map(|m| format!("{m};"))
        .collect()
}

/// Inno Setup `[Registry]` lines for `app` (per user, `HKA`): a ProgID
/// that opens documents with the app, `OpenWithProgids` for each
/// extension (listed in Open With, never taken over), the folder verbs,
/// and the Capabilities Windows Settings › Default apps lists.
#[must_use]
pub fn windows_registry(app: &Associations) -> String {
    let mut out = String::from(
        "; Generated by `cargo run -p ferrum-defaults --bin ferrum-assoc`; do not edit.\n[Registry]\n",
    );
    let prog = app.prog_id();
    let caps = format!("Software\\Ferrum\\{}\\Capabilities", app.name);
    // `""` is a quote inside an Inno Setup string: "<exe>" "%1".
    let command = r#"""{app}\{#ExeName}"" ""%1"""#;
    let row = |subkey: &str, name: &str, data: &str, flags: &str| {
        let name = if name.is_empty() {
            "\"\"".to_owned()
        } else {
            format!("\"{name}\"")
        };
        format!(
            "Root: HKA; Subkey: \"{subkey}\"; ValueType: string; ValueName: {name}; ValueData: \"{data}\"; Flags: {flags}\n"
        )
    };
    out.push_str(&row(
        &format!("Software\\Classes\\{prog}"),
        "",
        &format!("{} document", app.name),
        "uninsdeletekey",
    ));
    out.push_str(&row(
        &format!("Software\\Classes\\{prog}\\DefaultIcon"),
        "",
        "{app}\\{#AppId}.ico,0",
        "uninsdeletekey",
    ));
    out.push_str(&row(
        &format!("Software\\Classes\\{prog}\\shell\\open\\command"),
        "",
        command,
        "uninsdeletekey",
    ));
    out.push_str(&row(&caps, "ApplicationName", app.name, "uninsdeletekey"));
    out.push_str(&row(
        &caps,
        "ApplicationDescription",
        &format!("{} by Ferrum", app.name),
        "uninsdeletekey",
    ));
    let mut seen: Vec<&str> = Vec::new();
    for ext in app.docs.iter().flat_map(|d| d.extensions()) {
        if seen.contains(&ext) {
            continue;
        }
        seen.push(ext);
        out.push_str(&row(
            &format!("Software\\Classes\\.{ext}\\OpenWithProgids"),
            &prog,
            "",
            "uninsdeletevalue",
        ));
        out.push_str(&row(
            &format!("{caps}\\FileAssociations"),
            &format!(".{ext}"),
            &prog,
            "uninsdeletevalue",
        ));
    }
    for scheme in app.schemes {
        out.push_str(&row(
            &format!("{caps}\\URLAssociations"),
            scheme.scheme,
            &prog,
            "uninsdeletevalue",
        ));
    }
    for action in app.folder_actions {
        let verb = format!(
            "Software\\Classes\\Directory\\shell\\Ferrum.{}.{}",
            app.app_id, action.id
        );
        out.push_str(&row(&verb, "", action.title, "uninsdeletekey"));
        out.push_str(&row(&verb, "Icon", "{app}\\{#AppId}.ico", "uninsdeletekey"));
        out.push_str(&row(
            &format!("{verb}\\command"),
            "",
            command,
            "uninsdeletekey",
        ));
    }
    out.push_str(&row(
        "Software\\RegisteredApplications",
        &format!("Ferrum{}", app.app_id),
        &caps,
        "uninsdeletevalue",
    ));
    out
}
