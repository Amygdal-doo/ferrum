//! Editing key bindings from the Keyboard Shortcuts editor: the table of
//! every command with its keys and where they come from, conflicts between
//! commands on the same keys, and changes written to `keymap.toml` in its
//! own format (`"keys" = "command"` lines under `[bindings]`), keeping the
//! rest of the file — comments included — as it was.

use crate::commands::{CommandInfo, Scope, title_for};
use crate::keymap::{Keymap, UserKeymap, display_keys, for_platform, normalize_keys};

/// Where a binding comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingSource {
    Default,
    User,
}

impl BindingSource {
    pub fn label(self) -> &'static str {
        match self {
            BindingSource::Default => "Default",
            BindingSource::User => "User",
        }
    }
}

/// One command in the shortcuts table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutRow {
    pub command: String,
    pub title: String,
    pub scope: Scope,
    /// Current keys, in binding order, with their source.
    pub keys: Vec<(String, BindingSource)>,
    /// The user keymap changes this command (adds, replaces or removes keys).
    pub customized: bool,
}

impl ShortcutRow {
    /// Whether the row matches a search: title, name or keys (as typed,
    /// `cmd-k`, or as shown, `⌘K`), case-insensitively.
    pub fn matches(&self, query: &str, mac: bool) -> bool {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return true;
        }
        let shown = |keys: &str| display_keys(keys, mac).to_lowercase();
        self.title.to_lowercase().contains(&query)
            || self.command.contains(&query)
            || self
                .keys
                .iter()
                .any(|(keys, _)| keys.contains(&query) || shown(keys).contains(&query))
    }
}

/// Where a binding sits in the key contexts.
pub fn scope_label(scope: Scope) -> &'static str {
    match scope {
        Scope::Workspace => "Window",
        Scope::Editor => "Editor",
        Scope::TreeView => "Tree View",
        Scope::Terminal => "Terminal",
    }
}

/// A user keymap entry's keys as the keymap stores them.
fn user_keys(raw: &str, mac: bool) -> Option<String> {
    let keys = normalize_keys(raw).ok()?;
    Some(for_platform(&keys, mac).unwrap_or(keys))
}

/// The defaults with the user keymap applied (warnings dropped).
pub fn effective(commands: &[CommandInfo], user: &UserKeymap, mac: bool) -> Keymap {
    let mut keymap = Keymap::defaults(commands, mac);
    keymap.apply_user(user, commands, mac);
    keymap
}

/// Every command with its current keys, in catalogue order.
pub fn shortcut_rows(commands: &[CommandInfo], user: &UserKeymap, mac: bool) -> Vec<ShortcutRow> {
    let defaults = Keymap::defaults(commands, mac);
    let current = effective(commands, user, mac);
    commands
        .iter()
        .map(|command| {
            let name = command.name.as_str();
            let default_keys = defaults.keys_for(name);
            let keys = current
                .keys_for(name)
                .into_iter()
                .map(|keys| {
                    let source = if default_keys.contains(&keys) {
                        BindingSource::Default
                    } else {
                        BindingSource::User
                    };
                    (keys.to_string(), source)
                })
                .collect();
            let customized = user.bindings.iter().any(|(raw, bound)| {
                let bound = bound.trim();
                bound == name
                    || (bound.is_empty()
                        && user_keys(raw, mac).is_some_and(|k| default_keys.contains(&k.as_str())))
            });
            ShortcutRow {
                command: command.name.clone(),
                title: title_for(name),
                scope: command.scope,
                keys,
                customized,
            }
        })
        .collect()
}

/// Whether bindings in the two scopes can fire at the same time: the same
/// scope, or one of them window-wide.
fn scopes_overlap(a: Scope, b: Scope) -> bool {
    a == b || a == Scope::Workspace || b == Scope::Workspace
}

/// Commands other than `command` bound to exactly `keys` where a binding
/// in `scope` is active too.
pub fn conflicts<'a>(keymap: &'a Keymap, keys: &str, scope: Scope, command: &str) -> Vec<&'a str> {
    let mut out: Vec<&str> = Vec::new();
    for binding in &keymap.bindings {
        if binding.keys == keys
            && binding.command != command
            && scopes_overlap(binding.scope, scope)
            && !out.contains(&binding.command.as_str())
        {
            out.push(&binding.command);
        }
    }
    out
}

/// One recorded keystroke in keymap notation (`shift-cmd-p`), or `None`
/// for a modifier pressed alone.
pub fn keystroke_text(
    ctrl: bool,
    alt: bool,
    shift: bool,
    cmd: bool,
    function: bool,
    key: &str,
) -> Option<String> {
    let key = key.trim().to_lowercase();
    if key.is_empty()
        || matches!(
            key.as_str(),
            "shift"
                | "control"
                | "ctrl"
                | "alt"
                | "option"
                | "platform"
                | "cmd"
                | "function"
                | "fn"
        )
    {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for (on, name) in [
        (ctrl, "ctrl"),
        (alt, "alt"),
        (shift, "shift"),
        (cmd, "cmd"),
        (function, "fn"),
    ] {
        if on {
            parts.push(name);
        }
    }
    parts.push(&key);
    Some(parts.join("-"))
}

fn quoted(text: &str) -> String {
    toml::Value::String(text.to_string()).to_string()
}

/// The first key of a `key = value` line, if it is one.
fn line_key(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('[') {
        return None;
    }
    let table: toml::Table = toml::from_str(trimmed).ok()?;
    table.keys().next().cloned()
}

/// Sets (`Some`) or removes (`None`) the user entry for `keys` in a
/// `keymap.toml` document. Every other line stays as it was; a document
/// without a `[bindings]` table gets one at the end.
pub fn set_user_binding(source: &str, keys: &str, command: Option<&str>, mac: bool) -> String {
    let target = user_keys(keys, mac);
    let mut lines: Vec<String> = source.lines().map(str::to_string).collect();
    let header = match lines.iter().position(|l| l.trim() == "[bindings]") {
        Some(at) => at,
        None => {
            if lines.last().is_some_and(|l| !l.trim().is_empty()) {
                lines.push(String::new());
            }
            lines.push("[bindings]".into());
            lines.len() - 1
        }
    };
    let end = |lines: &[String]| {
        lines[header + 1..]
            .iter()
            .position(|l| l.trim_start().starts_with('['))
            .map_or(lines.len(), |i| header + 1 + i)
    };
    let mut i = header + 1;
    while i < end(&lines) {
        let same = line_key(&lines[i]).is_some_and(|k| user_keys(&k, mac) == target);
        if same {
            lines.remove(i);
        } else {
            i += 1;
        }
    }
    if let Some(command) = command {
        let mut at = end(&lines);
        while at > header + 1 && lines[at - 1].trim().is_empty() {
            at -= 1;
        }
        let keys = target.as_deref().unwrap_or(keys);
        lines.insert(at, format!("{} = {}", quoted(keys), quoted(command)));
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

/// Binds `new_keys` to `command`; with `old_keys`, that binding of the
/// command is replaced.
pub fn rebind(
    source: &str,
    commands: &[CommandInfo],
    mac: bool,
    command: &str,
    old_keys: Option<&str>,
    new_keys: &str,
) -> Result<String, String> {
    let new_keys = normalize_keys(new_keys)?;
    let mut out = source.to_string();
    if let Some(old) = old_keys
        && user_keys(old, mac).as_deref() != Some(new_keys.as_str())
    {
        out = unbind(&out, commands, mac, command, old)?;
    }
    Ok(set_user_binding(&out, &new_keys, Some(command), mac))
}

/// Takes `keys` away from `command`: the user's entry goes, and a default
/// binding is turned off with `"keys" = ""`.
pub fn unbind(
    source: &str,
    commands: &[CommandInfo],
    mac: bool,
    command: &str,
    keys: &str,
) -> Result<String, String> {
    let target = user_keys(keys, mac).ok_or_else(|| format!("`{keys}`: not a key binding"))?;
    let user = UserKeymap::parse(source)?;
    let mut out = source.to_string();
    if user.bindings.iter().any(|(raw, bound)| {
        bound.trim() == command && user_keys(raw, mac).as_ref() == Some(&target)
    }) {
        out = set_user_binding(&out, &target, None, mac);
    }
    let still = effective(commands, &UserKeymap::parse(&out)?, mac)
        .bindings
        .iter()
        .any(|b| b.keys == target && b.command == command);
    if still {
        out = set_user_binding(&out, &target, Some(""), mac);
    }
    Ok(out)
}

/// Back to the default keys: the user's entries for `command`, and the
/// ones that turned its default keys off, go.
pub fn reset(
    source: &str,
    commands: &[CommandInfo],
    mac: bool,
    command: &str,
) -> Result<String, String> {
    let defaults = Keymap::defaults(commands, mac);
    let default_keys = defaults.keys_for(command);
    let user = UserKeymap::parse(source)?;
    let mut out = source.to_string();
    for (raw, bound) in &user.bindings {
        let bound = bound.trim();
        let unbinds_default = bound.is_empty()
            && user_keys(raw, mac).is_some_and(|k| default_keys.contains(&k.as_str()));
        if bound == command || unbinds_default {
            out = set_user_binding(&out, raw, None, mac);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::builtin_commands;
    use crate::keymap::default_keymap_document;

    fn rows(source: &str) -> Vec<ShortcutRow> {
        let user = UserKeymap::parse(source).expect("valid keymap");
        shortcut_rows(&builtin_commands(), &user, true)
    }

    fn row<'a>(rows: &'a [ShortcutRow], command: &str) -> &'a ShortcutRow {
        rows.iter().find(|r| r.command == command).expect(command)
    }

    #[test]
    fn rows_show_keys_and_their_source() {
        let rows =
            rows("[bindings]\n\"cmd-k cmd-c\" = \"editor:toggle-comment\"\n\"cmd-d\" = \"\"");
        let comment = row(&rows, "editor:toggle-comment");
        assert_eq!(
            comment.keys,
            vec![
                ("cmd-/".to_string(), BindingSource::Default),
                ("cmd-k cmd-c".to_string(), BindingSource::User),
            ]
        );
        assert!(comment.customized);
        let next = row(&rows, "editor:select-next");
        assert!(
            next.keys.is_empty() && next.customized,
            "unbound by the user"
        );
        let undo = row(&rows, "editor:undo");
        assert!(!undo.customized);
        assert_eq!(undo.title, "Editor: Undo");
        assert_eq!(rows.len(), builtin_commands().len());
    }

    #[test]
    fn search_matches_titles_names_and_keys() {
        let rows = rows("");
        let palette = row(&rows, "command-palette:toggle");
        assert!(palette.matches("palette", true));
        assert!(palette.matches("COMMAND-PALETTE", true));
        assert!(palette.matches("⇧⌘p", true));
        assert!(palette.matches("shift-cmd-p", true));
        assert!(palette.matches("", true));
        assert!(!palette.matches("duplicate", true));
    }

    #[test]
    fn conflicts_are_other_commands_on_the_same_keys_in_overlapping_scopes() {
        let commands = builtin_commands();
        let user =
            UserKeymap::parse("[bindings]\n\"cmd-alt-x\" = \"editor:join-lines\"").expect("valid");
        let mut keymap = effective(&commands, &user, true);
        assert!(conflicts(&keymap, "cmd-alt-x", Scope::Editor, "editor:join-lines").is_empty());
        // A second command on the same keys.
        keymap.bindings.push(crate::keymap::Binding {
            keys: "cmd-alt-x".into(),
            command: "core:save".into(),
            scope: Scope::Workspace,
        });
        assert_eq!(
            conflicts(&keymap, "cmd-alt-x", Scope::Editor, "editor:join-lines"),
            vec!["core:save"]
        );
        // F2 renames in the tree and in the editor: different contexts.
        let defaults = Keymap::defaults(&commands, true);
        assert!(conflicts(&defaults, "f2", Scope::TreeView, "tree-view:rename").is_empty());
        assert_eq!(
            conflicts(&defaults, "cmd-d", Scope::Workspace, "core:save"),
            vec!["editor:select-next"]
        );
    }

    #[test]
    fn recorded_keystrokes_use_keymap_notation() {
        assert_eq!(
            keystroke_text(false, false, true, true, false, "p").as_deref(),
            Some("shift-cmd-p")
        );
        assert_eq!(
            keystroke_text(true, true, false, false, false, "F5").as_deref(),
            Some("ctrl-alt-f5")
        );
        assert_eq!(
            keystroke_text(false, false, true, false, false, "shift"),
            None
        );
        assert_eq!(
            keystroke_text(false, false, false, true, false, "platform"),
            None
        );
    }

    #[test]
    fn writing_keeps_the_document_and_replaces_entries() {
        let commands = builtin_commands();
        let doc = default_keymap_document(&commands, true);
        let out = set_user_binding(&doc, "Shift+Cmd+D", Some("editor:duplicate-lines"), true);
        assert!(out.starts_with(&doc), "comments and table kept");
        assert!(out.ends_with("[bindings]\n\"shift-cmd-d\" = \"editor:duplicate-lines\"\n"));
        // The same keys written another way replace the entry.
        let out = set_user_binding(&out, "cmd-shift-d", Some("editor:delete-line"), true);
        assert_eq!(out.matches("\"shift-cmd-d\" =").count(), 1);
        assert!(out.contains("\"shift-cmd-d\" = \"editor:delete-line\""));
        let out = set_user_binding(&out, "cmd-shift-d", None, true);
        assert_eq!(out, doc);
        // Other tables after [bindings] are left alone.
        let out = set_user_binding(
            "[bindings]\n\n[other]\nx = 1\n",
            "f4",
            Some("core:save"),
            true,
        );
        assert_eq!(
            out,
            "[bindings]\n\"f4\" = \"core:save\"\n\n[other]\nx = 1\n"
        );
        // No table yet: one is added.
        let out = set_user_binding("# mine\n", "f4", Some("core:save"), true);
        assert_eq!(out, "# mine\n\n[bindings]\n\"f4\" = \"core:save\"\n");
        assert!(UserKeymap::parse(&out).is_ok());
    }

    #[test]
    fn rebind_unbind_and_reset_round_trip() {
        let commands = builtin_commands();
        let doc = default_keymap_document(&commands, true);
        let keys = |source: &str, command: &str| -> Vec<String> {
            let user = UserKeymap::parse(source).expect("valid");
            effective(&commands, &user, true)
                .keys_for(command)
                .into_iter()
                .map(str::to_string)
                .collect()
        };
        // Replace ⇧⌘D on Duplicate Lines with ⌃⌥D.
        let out = rebind(
            &doc,
            &commands,
            true,
            "editor:duplicate-lines",
            Some("shift-cmd-d"),
            "ctrl-alt-d",
        )
        .expect("rebind");
        assert_eq!(keys(&out, "editor:duplicate-lines"), vec!["ctrl-alt-d"]);
        // Add a second binding.
        let out = rebind(&out, &commands, true, "editor:duplicate-lines", None, "f7").expect("add");
        assert_eq!(
            keys(&out, "editor:duplicate-lines"),
            vec!["ctrl-alt-d", "f7"]
        );
        // Remove a user binding: its line goes.
        let out = unbind(&out, &commands, true, "editor:duplicate-lines", "f7").expect("unbind");
        assert!(!out.contains("f7"));
        // Remove a default binding: turned off with "".
        let out = unbind(&out, &commands, true, "editor:undo", "cmd-z").expect("unbind");
        assert!(out.contains("\"cmd-z\" = \"\""));
        assert!(keys(&out, "editor:undo").is_empty());
        // Reset brings the defaults back and drops the entries.
        let out = reset(&out, &commands, true, "editor:duplicate-lines").expect("reset");
        let out = reset(&out, &commands, true, "editor:undo").expect("reset");
        assert_eq!(keys(&out, "editor:duplicate-lines"), vec!["shift-cmd-d"]);
        assert_eq!(keys(&out, "editor:undo"), vec!["cmd-z"]);
        assert_eq!(out, doc);
        assert!(rebind(&doc, &commands, true, "core:save", None, "  ").is_err());
    }
}
