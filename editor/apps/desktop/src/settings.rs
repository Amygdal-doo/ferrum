//! The user's settings of one profile: config, themes, icon themes,
//! keymap, snippets and the command catalogue. Reloaded whenever a file in
//! `~/.ferrum/editor/` (or its `themes/` / `icon-themes/` folders) changes.
//! Each open project's `.ferrum/editor.toml` (or `.vscode/settings.json`)
//! is laid over the config for that project's files, on top of the
//! settings of the multi-root workspace file it was opened with (user →
//! workspace file → root, the innermost winning). The files come from a
//! profile (see `ferrumeditor_core::profiles`): each window has its own,
//! kept with the others in [`WindowProfiles`] and read with [`of`].
//! Active extensions add themes, icon themes, snippets, commands (some run
//! by their code, see `extension_runtime`) and languages.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ferrumeditor_core::commands::{CommandInfo, CommandSource, builtin_commands};
use ferrumeditor_core::config::Config;
use ferrumeditor_core::extensions::store::{ExtensionDirs, ExtensionStore};
use ferrumeditor_core::extensions::{Contributions, ExtensionCommands};
use ferrumeditor_core::host::Fs;
use ferrumeditor_core::icons::{BUILTIN_ICON_THEME, IconTheme, IconThemeRegistry};
use ferrumeditor_core::keymap::{Keymap, UserKeymap};
use ferrumeditor_core::paths::UserFiles;
use ferrumeditor_core::profiles::{self, DEFAULT_PROFILE};
use ferrumeditor_core::project_config::ProjectLayer;
use ferrumeditor_core::snippets::SnippetSet;
use ferrumeditor_core::theme::registry::ThemeRegistry;
use ferrumeditor_core::theme::{Theme, ThemeOverrides};

use crate::extension_runtime::WasmPackage;
use crate::registry::{CommandRegistry, Package};

mod windows;

pub use windows::{
    WindowProfiles, all_mut, assign, assign_loaded, begin_draw, current, current_mut, focus,
    in_window, in_window_mut, install, is_focused, keymap_installed, loaded, loaded_names, of,
    of_mut, register, window_id, windows_on,
};

pub const MAC: bool = cfg!(target_os = "macos");

/// One open project's settings: its layer and the config with it applied.
pub struct ProjectSettings {
    pub root: PathBuf,
    /// The settings of the workspace file the root belongs to (laid under
    /// `layer`); empty without one.
    pub shared: toml::Table,
    pub layer: ProjectLayer,
    pub config: Config,
    /// The file system of the machine the project is on (read again when
    /// the user's settings reload).
    pub fs: Arc<dyn Fs>,
}

pub struct Settings {
    pub config: Config,
    /// Open projects with settings of their own (see [`Settings::config_for`]).
    pub projects: Vec<ProjectSettings>,
    pub theme: Arc<Theme>,
    pub themes: ThemeRegistry,
    pub icon_theme: Arc<IconTheme>,
    pub icon_themes: IconThemeRegistry,
    pub keymap: Keymap,
    pub snippets: SnippetSet,
    /// Built-in commands, then the extensions' ones.
    pub commands: Vec<CommandInfo>,
    /// The built-in commands alone (what [`Settings::load`] was given).
    base_commands: Vec<CommandInfo>,
    /// Installed extensions with their state (the Extensions page).
    pub extensions: ExtensionStore,
    /// Commands of the active extensions (run by `Workspace::run_command`).
    pub extension_commands: ExtensionCommands,
    /// Handlers of the commands extensions run in their code (packages).
    pub extension_registry: CommandRegistry,
    /// The active profile's files (see [`Settings::root_files`]).
    pub files: Option<UserFiles>,
    /// The editor folder's own files: the Default profile, and where the
    /// profiles, the session and other shared files are.
    pub root_files: Option<UserFiles>,
    /// The active profile's name ([`DEFAULT_PROFILE`] for the root files).
    pub profile: String,
    /// Problems found in the user files at the last load, for a notice.
    pub problems: Vec<String>,
    /// Runtime font-size adjustment (Cmd+= / Cmd+-), not persisted.
    pub font_size_delta: f32,
    /// Runtime theme choice (palette / preview), until config.toml changes.
    pub theme_override: Option<String>,
    /// Runtime icon theme choice (preview), until config.toml changes.
    pub icon_theme_override: Option<String>,
}

fn read(path: Option<&std::path::Path>) -> String {
    path.and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_default()
}

impl Settings {
    pub fn font_size(&self) -> f32 {
        (self.config.font_size + self.font_size_delta).clamp(6.0, 72.0)
    }

    /// Loads the profile `name` of the editor folder `root`; a profile
    /// that no longer exists falls back to Default, with a problem.
    pub fn load_profile(root: Option<UserFiles>, name: &str, commands: Vec<CommandInfo>) -> Self {
        let Some(root_files) = root.clone().filter(|_| !profiles::is_default(name)) else {
            return Self::load(root, commands);
        };
        let loaded = profiles::load(&root_files, name).and_then(|profile| {
            let files = profiles::user_files(&root_files, &profile.name)?;
            Ok((profile, files))
        });
        let (profile, files) = match loaded {
            Ok(loaded) => loaded,
            Err(error) => {
                let mut settings = Self::load(Some(root_files), commands);
                settings
                    .problems
                    .insert(0, format!("{error}: using the Default profile"));
                return settings;
            }
        };
        let mut settings = Self::load(Some(files), commands);
        settings.root_files = Some(root_files);
        let warnings = profile
            .warnings
            .iter()
            .map(|w| format!("Profile “{}”: {w}", profile.name));
        settings.problems.splice(0..0, warnings);
        settings.profile = profile.name;
        settings
    }

    /// At launch: the profile the session last used.
    pub fn load_startup(root: Option<UserFiles>, commands: Vec<CommandInfo>) -> Self {
        let profile = root
            .as_ref()
            .and_then(|r| ferrumeditor_core::session::load(&r.session).profile)
            .unwrap_or_else(|| DEFAULT_PROFILE.into());
        Self::load_profile(root, &profile, commands)
    }

    /// Whether a profile other than Default is active.
    pub fn in_profile(&self) -> bool {
        !profiles::is_default(&self.profile)
    }

    /// The folders to watch for settings changes: those holding the
    /// active profile's four files (a profile reading some from Default
    /// has two), then the themes and icon themes folders.
    pub fn watched_dirs(&self) -> Vec<(PathBuf, bool)> {
        let Some(files) = &self.files else {
            return Vec::new();
        };
        let mut dirs: Vec<(PathBuf, bool)> = Vec::new();
        for kind in profiles::FileKind::ALL {
            if let Some(dir) = kind.path(files).parent()
                && !dirs.iter().any(|(d, _)| d == dir)
            {
                dirs.push((dir.to_path_buf(), false));
            }
        }
        dirs.push((files.themes_dir.clone(), false));
        dirs.push((files.icon_themes_dir.clone(), true));
        dirs
    }

    /// Loads everything from `files` (creating defaults first), as the
    /// Default profile.
    pub fn load(files: Option<UserFiles>, commands: Vec<CommandInfo>) -> Self {
        let mut problems = Vec::new();
        if let Some(files) = &files
            && let Err(error) = files.ensure_defaults(&commands, MAC)
        {
            problems.push(format!("Could not write default settings: {error}"));
        }
        let extensions = match &files {
            Some(files) => ExtensionStore::load(ExtensionDirs::new(&files.extensions_dir)),
            None => ExtensionStore::empty(ExtensionDirs::new("")),
        };
        problems.extend(extensions.warnings.iter().cloned());
        problems.extend(
            extensions
                .broken
                .iter()
                .map(|b| format!("extensions: {}: {}", b.dir.display(), b.error)),
        );
        for ext in extensions.active() {
            problems.extend(
                ext.warnings
                    .iter()
                    .map(|w| format!("extensions/{}: {w}", ext.id())),
            );
        }
        let contributions = Contributions::collect(&extensions);
        // Before config.toml, so `[languages.<extension language>]` is known.
        problems.extend(contributions.activate_languages());
        let config = match Config::parse(&read(files.as_ref().map(|f| f.config.as_path()))) {
            Ok((config, warnings)) => {
                problems.extend(warnings.into_iter().map(|w| format!("config.toml: {w}")));
                config
            }
            Err(error) => {
                problems.push(format!("config.toml: {error}"));
                Config::default()
            }
        };
        let mut extension_registry = CommandRegistry::default();
        for package in WasmPackage::all(
            &contributions.code,
            &contributions.commands,
            files.as_ref().map(|f| f.extensions_dir.as_path()),
        ) {
            package.activate(&mut extension_registry);
        }
        let base_commands = commands.clone();
        let mut commands = commands;
        for command in CommandSource::commands(&contributions.commands) {
            if commands.iter().any(|c| c.name == command.name) {
                problems.push(format!("extensions: `{}` is taken; skipped", command.name));
            } else {
                commands.push(command);
            }
        }
        problems.extend(contributions.commands.check_targets(&base_commands));
        let mut keymap = Keymap::defaults(&commands, MAC);
        match UserKeymap::parse(&read(files.as_ref().map(|f| f.keymap.as_path()))) {
            Ok(user) => {
                let warnings = keymap.apply_user(&user, &commands, MAC);
                problems.extend(warnings.into_iter().map(|w| format!("keymap.toml: {w}")));
            }
            Err(error) => problems.push(format!("keymap.toml: {error}")),
        }
        let mut snippets = SnippetSet::parse(&read(files.as_ref().map(|f| f.snippets.as_path())))
            .unwrap_or_else(|error| {
                problems.push(format!("snippets.toml: {error}"));
                SnippetSet::default()
            });
        let (extension_snippets, warnings) = contributions.snippets();
        snippets.extend(extension_snippets);
        problems.extend(warnings);
        let (mut themes, warnings) =
            ThemeRegistry::load(files.as_ref().map(|f| f.themes_dir.as_path()));
        problems.extend(warnings);
        let (mut icon_themes, warnings) =
            IconThemeRegistry::load(files.as_ref().map(|f| f.icon_themes_dir.as_path()));
        problems.extend(warnings);
        problems.extend(contributions.apply_themes(&mut themes, &mut icon_themes));
        let theme = resolve_theme(&themes, &config.theme, &files, &mut problems);
        let icon_theme = icon_themes.get(&config.icon_theme).unwrap_or_else(|| {
            problems.push(format!(
                "config.toml: unknown icon theme `{}` (using {BUILTIN_ICON_THEME})",
                config.icon_theme
            ));
            Arc::new(IconTheme::builtin())
        });
        Self {
            config,
            projects: Vec::new(),
            theme: Arc::new(theme),
            themes,
            icon_theme,
            icon_themes,
            keymap,
            snippets,
            commands,
            base_commands,
            extensions,
            extension_commands: contributions.commands,
            extension_registry,
            root_files: files.clone(),
            files,
            profile: DEFAULT_PROFILE.into(),
            problems,
            font_size_delta: 0.0,
            theme_override: None,
            icon_theme_override: None,
        }
    }

    /// Reloads from the same files, keeping runtime adjustments.
    pub fn reload(&self) -> Self {
        let profile = self.profile.clone();
        self.with_profile(&profile)
    }

    /// The settings of the profile `name`, keeping runtime adjustments
    /// and open projects.
    pub fn with_profile(&self, name: &str) -> Self {
        let mut next =
            Self::load_profile(self.root_files.clone(), name, self.base_commands.clone());
        next.font_size_delta = self.font_size_delta;
        for project in &self.projects {
            let warnings =
                next.load_project_with(project.fs.clone(), &project.root, &project.shared);
            next.problems.extend(warnings);
        }
        // Runtime theme choices belong to the profile they were made in.
        let same = next.profile == self.profile;
        if same
            && next.config.theme == self.config.theme
            && let Some(name) = &self.theme_override
            && next.themes.get(name).is_some()
        {
            next.set_theme(name);
        }
        if same
            && next.config.icon_theme == self.config.icon_theme
            && let Some(name) = &self.icon_theme_override
        {
            next.set_icon_theme(name);
        }
        next
    }

    /// The config for a file: the user's, with the settings of the
    /// innermost open project that contains `path` laid over it.
    pub fn config_for(&self, path: Option<&Path>) -> &Config {
        path.and_then(|path| {
            self.projects
                .iter()
                .filter(|p| path.starts_with(&p.root))
                .max_by_key(|p| p.root.components().count())
        })
        .map_or(&self.config, |p| &p.config)
    }

    pub fn project(&self, root: &Path) -> Option<&ProjectSettings> {
        self.projects.iter().find(|p| p.root == root)
    }

    /// (Re)reads a project's own settings from `fs`; returns their
    /// problems. A root of a workspace file has its settings as `shared`
    /// (empty without one): the user's config, then `shared`, then the
    /// root's own file.
    pub fn load_project_with(
        &mut self,
        fs: Arc<dyn Fs>,
        root: &Path,
        shared: &toml::Table,
    ) -> Vec<String> {
        let layer = ProjectLayer::load_with(&*fs, root);
        let (base, shared_warnings) = self.config.with_project(shared);
        let (config, merge_warnings) = base.with_project(&layer.table);
        let mut warnings: Vec<String> = shared_warnings
            .into_iter()
            .map(|w| format!("workspace file: {w}"))
            .collect();
        warnings.extend(layer.warnings.clone());
        if let Some(source) = &layer.source {
            let name = source
                .path()
                .strip_prefix(root)
                .unwrap_or(source.path())
                .display()
                .to_string();
            warnings.extend(merge_warnings.into_iter().map(|w| format!("{name}: {w}")));
        }
        let project = ProjectSettings {
            root: root.to_path_buf(),
            shared: shared.clone(),
            layer,
            config,
            fs,
        };
        match self.projects.iter_mut().find(|p| p.root == root) {
            Some(existing) => *existing = project,
            None => self.projects.push(project),
        }
        warnings
    }

    /// Name of the theme in use (runtime choice or config).
    pub fn theme_name(&self) -> String {
        self.theme.name.clone()
    }

    pub fn icon_theme_name(&self) -> String {
        self.icon_theme.name.clone()
    }

    /// Switches the theme at runtime (keeps theme.toml overrides). Unknown
    /// names leave the theme unchanged and return false.
    pub fn set_theme(&mut self, name: &str) -> bool {
        if self.themes.get(name).is_none() {
            return false;
        }
        let mut problems = Vec::new();
        self.theme = Arc::new(resolve_theme(
            &self.themes,
            name,
            &self.files,
            &mut problems,
        ));
        self.theme_override = Some(self.theme.name.clone());
        true
    }

    /// Switches the icon theme at runtime; unknown names return false.
    pub fn set_icon_theme(&mut self, name: &str) -> bool {
        match self.icon_themes.get(name) {
            Some(theme) => {
                self.icon_theme_override = Some(theme.name.clone());
                self.icon_theme = theme;
                true
            }
            None => false,
        }
    }

    pub fn default_commands() -> Vec<CommandInfo> {
        builtin_commands()
    }
}

fn resolve_theme(
    themes: &ThemeRegistry,
    name: &str,
    files: &Option<UserFiles>,
    problems: &mut Vec<String>,
) -> Theme {
    let mut theme = themes.get(name).unwrap_or_else(|| {
        problems.push(format!(
            "config.toml: unknown theme `{name}` (see \"Theme: Select\")"
        ));
        Theme::dark()
    });
    let overrides = match ThemeOverrides::parse(&read(files.as_ref().map(|f| f.theme.as_path()))) {
        Ok((overrides, warnings)) => {
            problems.extend(warnings.into_iter().map(|w| format!("theme.toml: {w}")));
            overrides
        }
        Err(error) => {
            problems.push(format!("theme.toml: {error}"));
            ThemeOverrides::default()
        }
    };
    theme.apply(&overrides);
    theme
}
