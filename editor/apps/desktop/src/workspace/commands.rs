//! Workspace-level command handlers, registered by name. Editor commands
//! (`editor:*`) are handled by the focused editor, or forwarded to the
//! active one by `Workspace::run_command`.

use ferrum_ui::prelude::*;
use ferrumeditor_core::session::SplitAxis;

use super::Workspace;
use crate::picker::PickerKind;
use crate::registry::CommandRegistry;

pub(super) fn builtin_registry() -> CommandRegistry {
    let mut r = CommandRegistry::default();
    r.register("application:new-file", |w, window, cx| {
        w.new_file(window, cx)
    });
    r.register("application:open-file", |w, window, cx| {
        w.open_file_dialog(window, cx)
    });
    r.register("application:open-folder", |w, window, cx| {
        w.open_folder_dialog(window, cx)
    });
    r.register("application:new-window", |w, _, cx| {
        crate::windows::open_window_from(Vec::new(), Some(w.window_id), cx)
    });
    r.register("application:open-settings", |_, _, cx| {
        ferrum_ui::open_settings(None, cx)
    });
    r.register("application:open-config", |w, window, cx| {
        w.open_settings_file(SettingsFile::Config, window, cx)
    });
    r.register("application:open-keymap", |w, window, cx| {
        w.open_keymap_page(window, cx)
    });
    r.register("application:open-snippets", |w, window, cx| {
        w.open_settings_file(SettingsFile::Snippets, window, cx)
    });
    r.register("application:open-theme", |w, window, cx| {
        w.open_settings_file(SettingsFile::Theme, window, cx)
    });
    r.register("application:open-project-config", |w, window, cx| {
        w.open_project_config(window, cx)
    });
    r.register("application:import-from-vscode", |w, window, cx| {
        w.import_from_vscode(window, cx)
    });
    r.register("application:about", |w, window, cx| {
        w.show_about(window, cx)
    });
    r.register("application:quit", |w, window, cx| w.quit(window, cx));
    r.register("core:save", |w, window, cx| {
        if let Some(notebook) = w.active_notebook() {
            w.save_notebook(&notebook, None, window, cx);
        } else if let Some(editor) = w.active_editor() {
            w.save_formatted(editor, window, cx);
        }
    });
    r.register("core:save-as", |w, window, cx| {
        if let Some(editor) = w.active_editor() {
            w.save_editor(editor, true, None, window, cx);
        }
    });
    r.register("core:save-all", |w, window, cx| {
        for notebook in w.all_notebooks() {
            if notebook.read(cx).is_dirty(cx) {
                w.save_notebook(&notebook, None, window, cx);
            }
        }
        w.save_all_formatted(window, cx)
    });
    r.register("core:close-tab", |w, window, cx| {
        w.close_active_tab(window, cx)
    });
    r.register("core:reopen-closed-tab", |w, window, cx| {
        w.reopen_closed_tab(window, cx)
    });
    r.register("core:reload-file", |w, _, cx| {
        if let Some(editor) = w.active_editor()
            && let Err(error) = editor.update(cx, |e, cx| e.reload_from_disk(cx))
        {
            w.error(format!("Reload failed: {error}"), cx);
        }
    });
    r.register("pane:next-tab", |w, window, cx| w.cycle_tab(1, window, cx));
    r.register("pane:previous-tab", |w, window, cx| {
        w.cycle_tab(-1, window, cx)
    });
    r.register("pane:split-right", |w, window, cx| {
        w.split(SplitAxis::Horizontal, window, cx)
    });
    r.register("pane:split-down", |w, window, cx| {
        w.split(SplitAxis::Vertical, window, cx)
    });
    r.register("pane:close", |w, window, cx| {
        let pane = w.active_pane;
        w.close_pane(pane, window, cx);
    });
    r.register("pane:focus-next", |w, window, cx| {
        w.focus_pane(1, window, cx)
    });
    r.register("pane:focus-previous", |w, window, cx| {
        w.focus_pane(-1, window, cx)
    });
    r.register("tree-view:toggle", |w, window, cx| {
        w.toggle_tree(window, cx)
    });
    r.register("tree-view:reveal-active-file", |w, window, cx| {
        w.reveal_active_file(window, cx)
    });
    r.register("tree-view:focus", |w, window, cx| w.focus_tree(window, cx));
    r.register("fuzzy-finder:toggle-file-finder", |w, window, cx| {
        w.toggle_picker(PickerKind::Files, window, cx)
    });
    r.register("command-palette:toggle", |w, window, cx| {
        w.toggle_picker(PickerKind::Commands, window, cx)
    });
    r.register("go-to-line:toggle", |w, window, cx| {
        w.toggle_picker(PickerKind::GoToLine, window, cx)
    });
    r.register("find-and-replace:show", |w, window, cx| {
        w.show_find_bar(false, window, cx)
    });
    r.register("find-and-replace:show-replace", |w, window, cx| {
        w.show_find_bar(true, window, cx)
    });
    r.register("find-and-replace:find-next", |w, window, cx| {
        w.find_in_active(true, window, cx)
    });
    r.register("find-and-replace:find-previous", |w, window, cx| {
        w.find_in_active(false, window, cx)
    });
    r.register("find-and-replace:use-selection-as-find", |w, window, cx| {
        w.use_selection_as_find(window, cx)
    });
    r.register("find-in-files:show", |w, window, cx| {
        w.toggle_search(ferrum_ui::search::SearchMode::FindInFiles, window, cx)
    });
    r.register("pane:toggle-pin-tab", |w, window, cx| {
        w.toggle_pin_tab(window, cx)
    });
    r.register("pane:show-tab-list", |w, window, cx| {
        w.toggle_picker(PickerKind::Tabs, window, cx)
    });
    r.register("find-in-files:show-panel", |w, window, cx| {
        w.show_project_find(window, cx)
    });
    r.register("find-in-files:replace", |w, window, cx| {
        w.show_project_replace(window, cx)
    });
    r.register("search-everywhere:toggle", |w, window, cx| {
        w.toggle_search(ferrum_ui::search::SearchMode::Everywhere, window, cx)
    });
    r.register("markdown-preview:toggle", |w, window, cx| {
        w.toggle_markdown_preview(window, cx)
    });
    super::git::register(&mut r);
    super::terminal::register(&mut r);
    r.register("tools:close-all", |w, window, cx| {
        w.close_all_tools(window, cx)
    });
    r.register("tools:reset-layout", |w, _, cx| w.reset_tool_layout(cx));
    super::ci::register(&mut r);
    super::logs::register(&mut r);
    super::agents::register(&mut r);
    super::debug::register(&mut r);
    // Breakpoint conditions / logpoints and workspace trust
    r.register("debug:edit-breakpoint", |w, window, cx| {
        if let Some(editor) = w.active_editor() {
            let line = editor.read(cx).cursor_point().row;
            w.edit_breakpoint_in(&editor, line, window, cx);
        }
    });
    r.register("workspace:trust-folder", |w, _, cx| {
        w.trust_folder(false, cx)
    });
    r.register("workspace:trust-parent-folder", |w, _, cx| {
        w.trust_folder(true, cx)
    });
    r.register("workspace:untrust-folder", |w, _, cx| w.untrust_folder(cx));
    r.register("tasks:build", |w, window, cx| w.run_build_task(window, cx));
    r.register("tasks:run", |w, window, cx| {
        w.toggle_picker(PickerKind::Tasks, window, cx)
    });
    r.register("tasks:test", |w, window, cx| w.run_test_task(window, cx));
    r.register("tasks:rerun-last", |w, window, cx| {
        w.rerun_last_task(window, cx)
    });
    super::symbols::register(&mut r);
    r.register("problems:show", |w, window, cx| {
        w.toggle_picker(PickerKind::Problems, window, cx)
    });
    r.register("language-server:install", |w, _, cx| {
        w.install_language_server(cx)
    });
    r.register("language-server:show-install-log", |w, window, cx| {
        w.show_install_log(window, cx)
    });
    r.register("language-server:restart", |w, _, cx| {
        w.restart_language_servers(cx)
    });
    r.register("navigation:back", |w, window, cx| {
        w.go_back(true, window, cx)
    });
    r.register("navigation:forward", |w, window, cx| {
        w.go_back(false, window, cx)
    });
    r.register("window:increase-font-size", |_, window, cx| {
        adjust_font(window, cx, Some(1.0))
    });
    r.register("window:decrease-font-size", |_, window, cx| {
        adjust_font(window, cx, Some(-1.0))
    });
    r.register("window:reset-font-size", |_, window, cx| {
        adjust_font(window, cx, None)
    });
    r.register("theme:select", |w, window, cx| {
        w.toggle_picker(PickerKind::Theme, window, cx)
    });
    r.register("theme:install-from-file", |w, window, cx| {
        w.install_theme_dialog(false, window, cx)
    });
    r.register("theme:import-vscode-theme", |w, window, cx| {
        w.install_theme_dialog(true, window, cx)
    });
    r.register("theme:open-themes-folder", |w, _, cx| {
        w.open_theme_folder(false, cx)
    });
    r.register("theme:reload", |w, _, cx| w.reload_settings(cx));
    r.register("icon-theme:select", |w, window, cx| {
        w.toggle_picker(PickerKind::IconTheme, window, cx)
    });
    r.register("icon-theme:open-folder", |w, _, cx| {
        w.open_theme_folder(true, cx)
    });
    r.register("icon-theme:reload", |w, _, cx| w.reload_settings(cx));
    r.register("theme:use-dark", |w, _, cx| w.use_theme("ferrum-dark", cx));
    r.register("theme:use-light", |w, _, cx| {
        w.use_theme("ferrum-light", cx)
    });
    super::local_history::register(&mut r);
    r.register("editor:toggle-ai-completions", |w, _, cx| {
        w.toggle_ai_completions(cx)
    });
    // Workbench views: the Problems pane, Zen mode, the keymap file.
    r.register("problems:toggle-panel", |w, window, cx| {
        w.toggle_problems(window, cx)
    });
    r.register("zen-mode:toggle", |w, window, cx| w.toggle_zen(window, cx));
    r.register("application:open-keymap-file", |w, window, cx| {
        w.open_settings_file(SettingsFile::Keymap, window, cx)
    });
    // Git in the editor: side-by-side diffs (see `diff.rs`).
    r.register("git:compare-with-head", |w, window, cx| {
        w.compare_with_head(window, cx)
    });
    r.register("git:compare-with", |w, window, cx| {
        w.compare_with_dialog(false, window, cx)
    });
    r.register("git:compare-selected-files", |w, window, cx| {
        w.compare_selected_files(window, cx)
    });
    // Agent context (@docs:<name>)
    r.register("agents:manage-docs", |w, window, cx| {
        w.manage_docs(window, cx)
    });
    // Extensions (see `extensions.rs`)
    r.register("extensions:open", |w, window, cx| {
        w.open_extensions_page(window, cx)
    });
    r.register("extensions:install-dev", |w, window, cx| {
        w.install_dev_extension(window, cx)
    });
    r.register("extensions:reload", |w, _, cx| w.reload_extensions(cx));
    // Jupyter notebooks: each runs on the active notebook.
    for name in crate::notebook::COMMANDS {
        r.register(name, move |w, window, cx| {
            w.run_notebook_command(name, window, cx)
        });
    }
    // Background agents (see `background_agents.rs`)
    super::background_agents::register(&mut r);
    // Profiles (switch, new, rename, delete, export, import)
    for name in [
        "profiles:switch",
        "profiles:new-empty",
        "profiles:new-from-current",
        "profiles:rename",
        "profiles:delete",
        "profiles:export",
        "profiles:import",
        "profiles:import-from-vscode",
    ] {
        r.register(name, move |w, window, cx| {
            w.run_profile_command(name, window, cx)
        });
    }
    // Multi-root workspaces (see `roots.rs`)
    r.register("workspace:open-workspace", |w, window, cx| {
        w.open_workspace_dialog(window, cx)
    });
    r.register("workspace:save-workspace-as", |w, window, cx| {
        w.save_workspace_dialog(window, cx)
    });
    r.register("workspace:add-folder", |w, window, cx| {
        w.add_folder_dialog(window, cx)
    });
    r.register("workspace:remove-folder", |w, window, cx| {
        w.remove_folder_picker(window, cx)
    });
    // Remote folders over SSH and in dev containers (see `remote/`)
    super::remote::register(&mut r);
    // Per-window profiles: switch every window at once
    r.register("profiles:switch-all-windows", |w, window, cx| {
        w.run_profile_command("profiles:switch-all-windows", window, cx)
    });
    r
}

fn adjust_font(window: &Window, cx: &mut Context<Workspace>, delta: Option<f32>) {
    let settings = crate::settings::of_mut(window, cx);
    settings.font_size_delta = match delta {
        Some(d) => (settings.font_size_delta + d).clamp(-6.0, 40.0),
        None => 0.0,
    };
    cx.refresh_windows();
}

#[derive(Clone, Copy)]
pub(super) enum SettingsFile {
    Config,
    Keymap,
    Snippets,
    Theme,
}

impl Workspace {
    fn open_settings_file(
        &mut self,
        which: SettingsFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(files) = self.settings(cx).files.clone() else {
            self.error("No home folder: settings live in memory only", cx);
            return;
        };
        let path = match which {
            SettingsFile::Config => files.config,
            SettingsFile::Keymap => files.keymap,
            SettingsFile::Snippets => files.snippets,
            SettingsFile::Theme => files.theme,
        };
        self.open_file(&path, window, cx);
    }

    fn use_theme(&mut self, name: &str, cx: &mut Context<Self>) {
        let settings = self.settings_mut(cx);
        settings.set_theme(name);
        let theme = settings.theme.clone();
        crate::theme_apply::apply(&theme, cx);
    }

    fn toggle_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tree.is_none() {
            self.info("Open a folder to show the tree view (⌘⇧O)", cx);
            return;
        }
        self.tree_visible = !self.tree_visible;
        if !self.tree_visible {
            self.focus_active(window, cx);
        }
        cx.notify();
    }

    fn focus_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tree) = self.tree.clone() else {
            return;
        };
        if tree.read(cx).is_focused(window) {
            self.focus_active(window, cx);
        } else {
            self.tree_visible = true;
            tree.update(cx, |tree, cx| tree.focus(window, cx));
        }
        cx.notify();
    }

    fn reveal_active_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(tree), Some(path)) = (self.tree.clone(), self.active_path(cx)) else {
            return;
        };
        self.tree_visible = true;
        let found = tree.update(cx, |tree, cx| tree.reveal(&path, cx));
        if found {
            tree.update(cx, |tree, cx| tree.focus(window, cx));
        } else {
            self.info("The active file is outside the open folder", cx);
        }
        cx.notify();
    }

    /// Marks the active editor's (or viewer's) file in the tree.
    pub(super) fn sync_tree_selection(&mut self, cx: &mut Context<Self>) {
        let path = self.active_path(cx);
        if let Some(tree) = self.tree.clone() {
            tree.update(cx, |tree, cx| tree.set_active_file(path, cx));
        }
    }
}
