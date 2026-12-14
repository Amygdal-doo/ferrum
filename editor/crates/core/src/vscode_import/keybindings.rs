//! VS Code `keybindings.json` → `[bindings]` in `keymap.toml`, through a
//! table of the common VS Code command ids. `when` clauses are dropped
//! (each of our commands already has its scope); removals (`-command`)
//! only undo VS Code defaults, so they are skipped.

use crate::keymap::normalize_keys;

/// VS Code command id → our command name.
pub const COMMANDS: &[(&str, &str)] = &[
    // Files and the window
    (
        "workbench.action.files.newUntitledFile",
        "application:new-file",
    ),
    ("workbench.action.files.openFile", "application:open-file"),
    (
        "workbench.action.files.openFolder",
        "application:open-folder",
    ),
    (
        "workbench.action.files.openFileFolder",
        "application:open-folder",
    ),
    ("workbench.action.newWindow", "application:new-window"),
    ("workbench.action.openSettings", "application:open-settings"),
    (
        "workbench.action.openSettingsJson",
        "application:open-config",
    ),
    (
        "workbench.action.openGlobalKeybindingsFile",
        "application:open-keymap",
    ),
    ("workbench.action.quit", "application:quit"),
    ("workbench.action.files.save", "core:save"),
    ("workbench.action.files.saveAs", "core:save-as"),
    ("workbench.action.files.saveAll", "core:save-all"),
    ("workbench.action.closeActiveEditor", "core:close-tab"),
    (
        "workbench.action.reopenClosedEditor",
        "core:reopen-closed-tab",
    ),
    ("workbench.action.files.revert", "core:reload-file"),
    // Panes and tabs
    ("workbench.action.nextEditor", "pane:next-tab"),
    ("workbench.action.previousEditor", "pane:previous-tab"),
    ("workbench.action.splitEditor", "pane:split-right"),
    ("workbench.action.splitEditorRight", "pane:split-right"),
    ("workbench.action.splitEditorDown", "pane:split-down"),
    ("workbench.action.closeEditorsInGroup", "pane:close"),
    ("workbench.action.focusNextGroup", "pane:focus-next"),
    ("workbench.action.focusPreviousGroup", "pane:focus-previous"),
    // Side bar, pickers, search
    (
        "workbench.action.toggleSidebarVisibility",
        "tree-view:toggle",
    ),
    (
        "workbench.files.action.showActiveFileInExplorer",
        "tree-view:reveal-active-file",
    ),
    ("workbench.view.explorer", "tree-view:focus"),
    (
        "workbench.action.quickOpen",
        "fuzzy-finder:toggle-file-finder",
    ),
    ("workbench.action.showCommands", "command-palette:toggle"),
    ("workbench.action.gotoLine", "go-to-line:toggle"),
    ("actions.find", "find-and-replace:show"),
    (
        "editor.action.startFindReplaceAction",
        "find-and-replace:show-replace",
    ),
    (
        "editor.action.nextMatchFindAction",
        "find-and-replace:find-next",
    ),
    (
        "editor.action.previousMatchFindAction",
        "find-and-replace:find-previous",
    ),
    (
        "editor.action.nextSelectionMatchFindAction",
        "find-and-replace:find-next",
    ),
    (
        "actions.findWithSelection",
        "find-and-replace:use-selection-as-find",
    ),
    ("workbench.action.findInFiles", "find-in-files:show"),
    ("workbench.view.search", "find-in-files:show"),
    ("markdown.showPreviewToSide", "markdown-preview:toggle"),
    ("markdown.showPreview", "markdown-preview:toggle"),
    // Tool panes, tasks, debugging, problems
    ("workbench.view.scm", "git:toggle-view"),
    (
        "workbench.action.terminal.toggleTerminal",
        "terminal:toggle",
    ),
    ("workbench.action.terminal.new", "terminal:new"),
    ("workbench.action.tasks.build", "tasks:build"),
    ("workbench.action.tasks.runTask", "tasks:run"),
    ("workbench.action.tasks.test", "tasks:test"),
    ("workbench.action.tasks.reRunTask", "tasks:rerun-last"),
    ("workbench.action.debug.start", "debug:start"),
    ("workbench.action.debug.continue", "debug:continue"),
    ("workbench.action.debug.stop", "debug:stop"),
    ("workbench.action.debug.restart", "debug:restart"),
    ("workbench.action.debug.pause", "debug:pause"),
    ("workbench.action.debug.stepOver", "debug:step-over"),
    ("workbench.action.debug.stepInto", "debug:step-into"),
    ("workbench.action.debug.stepOut", "debug:step-out"),
    (
        "editor.debug.action.toggleBreakpoint",
        "debug:toggle-breakpoint",
    ),
    (
        "workbench.debug.viewlet.action.removeAllBreakpoints",
        "debug:remove-all-breakpoints",
    ),
    ("workbench.actions.view.problems", "problems:show"),
    ("workbench.action.navigateBack", "navigation:back"),
    ("workbench.action.navigateForward", "navigation:forward"),
    // View
    ("workbench.action.zoomIn", "window:increase-font-size"),
    ("workbench.action.zoomOut", "window:decrease-font-size"),
    ("workbench.action.zoomReset", "window:reset-font-size"),
    ("editor.action.fontZoomIn", "window:increase-font-size"),
    ("editor.action.fontZoomOut", "window:decrease-font-size"),
    ("editor.action.fontZoomReset", "window:reset-font-size"),
    ("workbench.action.selectTheme", "theme:select"),
    ("workbench.action.selectIconTheme", "icon-theme:select"),
    ("editor.action.toggleWordWrap", "editor:toggle-soft-wrap"),
    ("editor.action.toggleMinimap", "editor:toggle-minimap"),
    // Editing
    ("undo", "editor:undo"),
    ("redo", "editor:redo"),
    ("editor.action.clipboardCopyAction", "editor:copy"),
    ("editor.action.clipboardCutAction", "editor:cut"),
    ("editor.action.clipboardPasteAction", "editor:paste"),
    ("editor.action.selectAll", "editor:select-all"),
    ("expandLineSelection", "editor:select-line"),
    ("editor.action.insertLineAfter", "editor:newline-below"),
    ("editor.action.insertLineBefore", "editor:newline-above"),
    ("deleteWordLeft", "editor:delete-word-left"),
    ("deleteWordRight", "editor:delete-word-right"),
    ("deleteAllLeft", "editor:delete-to-line-start"),
    ("deleteAllRight", "editor:delete-to-line-end"),
    ("editor.action.deleteLines", "editor:delete-line"),
    ("editor.action.indentLines", "editor:indent"),
    ("editor.action.outdentLines", "editor:outdent"),
    ("editor.action.commentLine", "editor:toggle-comment"),
    (
        "editor.action.copyLinesDownAction",
        "editor:duplicate-lines",
    ),
    ("editor.action.copyLinesUpAction", "editor:duplicate-lines"),
    ("editor.action.duplicateSelection", "editor:duplicate-lines"),
    ("editor.action.moveLinesUpAction", "editor:move-line-up"),
    ("editor.action.moveLinesDownAction", "editor:move-line-down"),
    ("editor.action.joinLines", "editor:join-lines"),
    ("editor.action.transformToUppercase", "editor:upper-case"),
    ("editor.action.transformToLowercase", "editor:lower-case"),
    (
        "editor.action.addSelectionToNextFindMatch",
        "editor:select-next",
    ),
    (
        "editor.action.selectHighlights",
        "editor:select-all-occurrences",
    ),
    ("editor.action.changeAll", "editor:select-all-occurrences"),
    (
        "editor.action.insertCursorAtEndOfEachLineSelected",
        "editor:split-selection-into-lines",
    ),
    ("editor.action.insertCursorAbove", "editor:add-cursor-above"),
    ("editor.action.insertCursorBelow", "editor:add-cursor-below"),
    (
        "editor.action.jumpToBracket",
        "editor:go-to-matching-bracket",
    ),
    ("editor.fold", "editor:fold"),
    ("editor.unfold", "editor:unfold"),
    ("editor.toggleFold", "editor:toggle-fold"),
    ("editor.foldAll", "editor:fold-all"),
    ("editor.unfoldAll", "editor:unfold-all"),
    ("cursorUndo", "editor:cancel"),
    // Language features
    ("editor.action.triggerSuggest", "editor:show-completions"),
    ("editor.action.revealDefinition", "editor:go-to-definition"),
    ("editor.action.goToDeclaration", "editor:go-to-definition"),
    ("editor.action.rename", "editor:rename-symbol"),
    ("editor.action.goToReferences", "editor:find-references"),
    (
        "editor.action.referenceSearch.trigger",
        "editor:find-references",
    ),
    ("references-view.findReferences", "editor:find-references"),
    ("editor.action.quickFix", "editor:show-code-actions"),
    ("editor.action.formatDocument", "editor:format-document"),
    (
        "editor.action.triggerParameterHints",
        "editor:show-signature-help",
    ),
    ("editor.action.showHover", "editor:show-hover"),
    (
        "editor.action.marker.nextInFiles",
        "editor:go-to-next-problem",
    ),
    ("editor.action.marker.next", "editor:go-to-next-problem"),
    (
        "editor.action.marker.prevInFiles",
        "editor:go-to-previous-problem",
    ),
    ("editor.action.marker.prev", "editor:go-to-previous-problem"),
    // Motions
    ("cursorHome", "editor:move-to-line-start"),
    ("cursorEnd", "editor:move-to-line-end"),
    ("cursorHomeSelect", "editor:select-to-line-start"),
    ("cursorEndSelect", "editor:select-to-line-end"),
    ("cursorTop", "editor:move-to-top"),
    ("cursorBottom", "editor:move-to-bottom"),
    ("cursorTopSelect", "editor:select-to-top"),
    ("cursorBottomSelect", "editor:select-to-bottom"),
    ("cursorWordLeft", "editor:move-to-previous-word"),
    ("cursorWordRight", "editor:move-to-next-word"),
    ("cursorWordEndRight", "editor:move-to-next-word"),
    ("cursorWordLeftSelect", "editor:select-to-previous-word"),
    ("cursorWordRightSelect", "editor:select-to-next-word"),
    ("cursorWordEndRightSelect", "editor:select-to-next-word"),
    ("cursorPageUp", "editor:page-up"),
    ("cursorPageDown", "editor:page-down"),
];

/// Our command for a VS Code command id.
pub fn command_for(vscode: &str) -> Option<&'static str> {
    COMMANDS
        .iter()
        .find(|(from, _)| *from == vscode)
        .map(|(_, to)| *to)
}

/// What a `keybindings.json` maps to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MappedKeys {
    /// (keys, command) for `[bindings]`, in file order (a later entry for
    /// the same keys wins, as in VS Code).
    pub bindings: Vec<(String, String)>,
    /// `"cmd+shift+d editor.action.copyLinesDownAction → editor:duplicate-lines"`.
    pub mapped: Vec<String>,
    pub unmapped: Vec<String>,
    /// Removals of VS Code defaults, skipped.
    pub removals: usize,
    /// Bindings whose `when` clause was dropped.
    pub conditions_dropped: usize,
}

/// Maps the bindings in `source` (JSONC).
pub fn map(source: &str) -> Result<MappedKeys, String> {
    let value = crate::theme::jsonc::parse(source)?;
    let entries = value
        .as_array()
        .ok_or("keybindings.json is not a JSON array")?;
    let mut out = MappedKeys::default();
    for entry in entries {
        let (Some(key), Some(command)) = (entry["key"].as_str(), entry["command"].as_str()) else {
            continue;
        };
        if command.starts_with('-') {
            out.removals += 1;
            continue;
        }
        let Some(ours) = command_for(command) else {
            out.unmapped
                .push(format!("{key} → {command} (no equivalent command)"));
            continue;
        };
        let keys = match normalize_keys(key) {
            Ok(keys) if keys.split(' ').all(known_key) => keys,
            _ => {
                out.unmapped
                    .push(format!("{key} → {command} (keys not supported here)"));
                continue;
            }
        };
        if entry["when"].as_str().is_some_and(|w| !w.trim().is_empty()) {
            out.conditions_dropped += 1;
        }
        out.mapped.push(format!("{key} {command} → {ours}"));
        out.bindings.retain(|(k, _)| *k != keys);
        out.bindings.push((keys, ours.to_string()));
    }
    Ok(out)
}

/// Whether the key of a normalised keystroke is one GPUI knows (VS Code
/// also has `numpad_add`, `oem_8`, `capslock`…).
fn known_key(stroke: &str) -> bool {
    let key = stroke.rsplit('-').next().unwrap_or_default();
    let key = if key.is_empty() { "-" } else { key };
    if key.chars().count() == 1 {
        return !key.chars().any(char::is_whitespace);
    }
    if let Some(n) = key.strip_prefix('f') {
        return n.parse::<u8>().is_ok_and(|n| (1..=24).contains(&n));
    }
    matches!(
        key,
        "escape"
            | "enter"
            | "tab"
            | "space"
            | "backspace"
            | "delete"
            | "insert"
            | "up"
            | "down"
            | "left"
            | "right"
            | "home"
            | "end"
            | "pageup"
            | "pagedown"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::builtin_commands;

    const FIXTURE: &str = r#"// Place your key bindings in this file to override the defaults
[
    { "key": "cmd+shift+d", "command": "editor.action.copyLinesDownAction",
      "when": "editorTextFocus && !editorReadonly" },
    { "key": "cmd+k cmd+c", "command": "editor.action.commentLine" },
    { "key": "ctrl+shift+`", "command": "workbench.action.terminal.new" },
    { "key": "cmd+d", "command": "-editor.action.addSelectionToNextFindMatch" },
    { "key": "cmd+alt+p", "command": "gitlens.showQuickCommitFileDetails" },
    { "key": "numpad_add", "command": "workbench.action.zoomIn" },
    { "key": "f12", "command": "editor.action.revealDefinition" },
    { "key": "cmd+-", "command": "workbench.action.zoomOut" },
    { "key": "cmd+shift+d", "command": "editor.action.duplicateSelection" },
]"#;

    #[test]
    fn every_target_is_a_real_command() {
        let names: Vec<String> = builtin_commands().into_iter().map(|c| c.name).collect();
        for (from, to) in COMMANDS {
            assert!(names.iter().any(|n| n == to), "{from} → {to}");
        }
    }

    #[test]
    fn maps_bindings_and_lists_the_rest() {
        let mapped = map(FIXTURE).expect("valid");
        assert_eq!(
            mapped.bindings,
            vec![
                (
                    "cmd-k cmd-c".to_string(),
                    "editor:toggle-comment".to_string()
                ),
                ("ctrl-shift-`".to_string(), "terminal:new".to_string()),
                ("f12".to_string(), "editor:go-to-definition".to_string()),
                ("cmd--".to_string(), "window:decrease-font-size".to_string()),
                (
                    "shift-cmd-d".to_string(),
                    "editor:duplicate-lines".to_string()
                ),
            ]
        );
        assert_eq!(mapped.removals, 1);
        assert_eq!(mapped.conditions_dropped, 1);
        assert_eq!(mapped.unmapped.len(), 2, "{:?}", mapped.unmapped);
        assert!(mapped.unmapped[0].contains("gitlens"));
        assert!(mapped.unmapped[1].contains("numpad_add"));
    }

    #[test]
    fn the_bindings_load_as_a_keymap() {
        let mapped = map(FIXTURE).expect("valid");
        let user = crate::keymap::UserKeymap {
            bindings: mapped.bindings,
        };
        let commands = builtin_commands();
        let mut keymap = crate::keymap::Keymap::defaults(&commands, true);
        assert!(keymap.apply_user(&user, &commands, true).is_empty());
        assert_eq!(
            keymap.keys_for("editor:toggle-comment"),
            vec!["cmd-/", "cmd-k cmd-c"]
        );
        assert!(map("{}").is_err());
    }
}
