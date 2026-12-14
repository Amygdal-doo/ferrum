//! Several windows in one process, one project each. [`open_window`]
//! builds a window around a new [`Workspace`]; [`route`] sends paths that
//! arrive while the app runs (another `ferrumeditor` call, Finder's Open
//! With, a drop on the Dock icon) to the window of their project, or to a
//! new window. A window's project is all its root folders; a workspace file
//! (`.ferrum-workspace`, `.code-workspace`) goes to the window that has it
//! open, else to a new window. A new window takes the profile of the window
//! it was opened from (see `crate::settings::WindowProfiles`).

use std::path::{Path, PathBuf};

use ferrumeditor_core::cli::OpenTarget;
use gpui::{AnyWindowHandle, App, AppContext as _, Entity, Global, WeakEntity, Window, WindowId};

use crate::workspace::Workspace;

/// Every open workspace window, in the order they were opened.
#[derive(Default)]
struct WorkspaceWindows(Vec<(AnyWindowHandle, WeakEntity<Workspace>)>);

impl Global for WorkspaceWindows {}

/// The open workspaces with their windows (closed ones dropped).
pub fn all(cx: &mut App) -> Vec<(AnyWindowHandle, Entity<Workspace>)> {
    let open = cx.windows();
    let windows = &mut cx.default_global::<WorkspaceWindows>().0;
    windows.retain(|(handle, workspace)| {
        open.iter().any(|h| h.window_id() == handle.window_id()) && workspace.upgrade().is_some()
    });
    windows
        .iter()
        .filter_map(|(handle, workspace)| Some((*handle, workspace.upgrade()?)))
        .collect()
}

/// Builds the workspace of a new window: opens `targets` (or restores the
/// last session when `restore` and there are none), reports `problems`,
/// and asks before the window closes with unsaved changes.
pub fn build_workspace(
    targets: Vec<OpenTarget>,
    restore: bool,
    problems: &[String],
    window: &mut Window,
    cx: &mut App,
) -> Entity<Workspace> {
    let workspace = cx.new(|cx| {
        let mut workspace = Workspace::new(window, cx);
        // Unsaved buffers from a hot exit always come back.
        let unsaved = Workspace::unsaved_session_pending(cx);
        if targets.is_empty() {
            if restore || unsaved {
                workspace.restore_session(window, cx);
            }
        } else {
            if unsaved {
                workspace.restore_session(window, cx);
            }
            workspace.open_targets(targets, window, cx);
        }
        // Coming from VS Code? Offered once (tests never look at the real
        // home folder).
        if !cfg!(test) {
            workspace.offer_vscode_import(cx);
        }
        if let Some(first) = problems.first() {
            workspace.error(
                format!("{first} (+{} more)", problems.len() - 1).replace(" (+0 more)", ""),
                cx,
            );
        }
        workspace
    });
    let weak = workspace.downgrade();
    window.on_window_should_close(cx, move |window, cx| {
        // The last window quits (asking about unsaved changes and saving
        // the session); others close on their own.
        weak.update(cx, |workspace, cx| workspace.close_window(window, cx))
            .is_err()
    });
    cx.default_global::<WorkspaceWindows>()
        .0
        .push((window.window_handle(), workspace.downgrade()));
    workspace
}

/// Opens a new window with `targets`, on the profile of the window in
/// front.
pub fn open_window(targets: Vec<OpenTarget>, cx: &mut App) {
    open_window_from(targets, None, cx);
}

/// [`open_window`] on the profile of the window `from`.
pub fn open_window_from(targets: Vec<OpenTarget>, from: Option<WindowId>, cx: &mut App) {
    open_with(
        from,
        move |window: &mut Window, cx: &mut App| build_workspace(targets, false, &[], window, cx),
        cx,
    );
}

/// Opens a new window on a remote folder, over a connection made already.
pub(crate) fn open_remote_window(
    target: ferrumeditor_core::session::RemoteTarget,
    connected: crate::workspace::Connected,
    path: PathBuf,
    from: Option<WindowId>,
    cx: &mut App,
) {
    open_with(
        from,
        move |window: &mut Window, cx: &mut App| {
            let workspace = build_workspace(Vec::new(), false, &[], window, cx);
            workspace.update(cx, |w, cx| {
                w.adopt_remote(target, connected, path, window, cx)
            });
            workspace
        },
        cx,
    );
}

fn open_with(
    from: Option<WindowId>,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<Workspace> + 'static,
    cx: &mut App,
) {
    let profile = crate::settings::in_window(from, cx).profile.clone();
    let build = move |window: &mut Window, cx: &mut App| {
        crate::settings::assign(crate::settings::window_id(window), &profile, cx);
        build(window, cx)
    };
    // Headless tests have no main window style (and no onboarding).
    let opened = if cfg!(test) {
        cx.open_window(gpui::WindowOptions::default(), build)
            .map(|_| ())
    } else {
        ferrum_ui::open_app_window(cx, build).map(|_| ())
    };
    if let Err(error) = opened {
        tracing::error!("could not open a window: {error:#}");
    }
}

/// Where a request's paths go.
#[derive(Debug, PartialEq, Eq)]
pub enum Route {
    /// The window at this index of [`all`] (front-most first, see [`route`]).
    Existing(usize, Vec<OpenTarget>),
    New(Vec<OpenTarget>),
}

/// What a window has open: its root folders (none without a folder) and
/// its workspace file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Projects {
    pub roots: Vec<PathBuf>,
    pub workspace_file: Option<PathBuf>,
}

/// Whether `target` opens as a project (a folder or a workspace file)
/// rather than in a tab.
fn opens_project(target: &OpenTarget) -> bool {
    target.path.is_dir()
        || (target.path.is_file()
            && ferrumeditor_core::workspace_file::is_workspace_file(&target.path))
}

/// Splits `targets` between open windows (front-most first). A folder
/// argument picks the window with a root containing it (with all the
/// files), a workspace file the window that has it open, else a new
/// window; a lone file goes to the window with a root containing it, else
/// to a window without a folder, else a new one.
pub fn plan(targets: Vec<OpenTarget>, windows: &[Projects]) -> Vec<Route> {
    let project_of = |path: &Path| {
        windows
            .iter()
            .enumerate()
            .flat_map(|(i, w)| w.roots.iter().map(move |root| (i, root)))
            .filter(|(_, root)| path.starts_with(root))
            .max_by_key(|(_, root)| root.as_os_str().len())
            .map(|(i, _)| i)
    };
    if let Some(project) = targets.iter().find(|t| opens_project(t)) {
        let window = if project.path.is_dir() {
            project_of(&project.path)
        } else {
            windows
                .iter()
                .position(|w| w.workspace_file.as_deref() == Some(project.path.as_path()))
        };
        return vec![match window {
            Some(index) => Route::Existing(
                index,
                targets.into_iter().filter(|t| !opens_project(t)).collect(),
            ),
            None => Route::New(targets),
        }];
    }
    let mut routes: Vec<Route> = Vec::new();
    let mut add = |route_index: Option<usize>, target: OpenTarget| {
        for route in &mut routes {
            match (route, route_index) {
                (Route::Existing(i, list), Some(j)) if *i == j => {
                    list.push(target);
                    return;
                }
                (Route::New(list), None) => {
                    list.push(target);
                    return;
                }
                _ => {}
            }
        }
        routes.push(match route_index {
            Some(i) => Route::Existing(i, vec![target]),
            None => Route::New(vec![target]),
        });
    };
    let loose = windows.iter().position(|w| w.roots.is_empty());
    for target in targets {
        add(project_of(&target.path).or(loose), target);
    }
    routes
}

/// Opens `targets` in the right windows and brings them forward. No
/// targets: brings the front-most window forward.
pub fn route(targets: Vec<OpenTarget>, cx: &mut App) {
    let mut windows = all(cx);
    // Front-most first, where the platform knows the order.
    if let Some(stack) = cx.window_stack() {
        windows.sort_by_key(|(handle, _)| {
            stack
                .iter()
                .position(|h| h.window_id() == handle.window_id())
                .unwrap_or(usize::MAX)
        });
    }
    cx.activate(true);
    if targets.is_empty() {
        match windows.first() {
            Some((handle, _)) => {
                handle
                    .update(cx, |_, window, _| window.activate_window())
                    .ok();
            }
            None => open_window(Vec::new(), cx),
        }
        return;
    }
    // Paths of this machine never go to a remote folder's window.
    windows.retain(|(_, workspace)| workspace.read(cx).host.id().is_local());
    // Project roots are canonical; so are the paths compared with them.
    let targets: Vec<OpenTarget> = targets
        .into_iter()
        .map(|t| OpenTarget {
            path: t.path.canonicalize().unwrap_or(t.path),
            ..t
        })
        .collect();
    let projects: Vec<Projects> = windows
        .iter()
        .map(|(_, workspace)| {
            let workspace = workspace.read(cx);
            Projects {
                roots: workspace.root_paths(),
                workspace_file: workspace.workspace_file().map(Path::to_path_buf),
            }
        })
        .collect();
    for route in plan(targets, &projects) {
        match route {
            Route::Existing(index, targets) => {
                let (handle, workspace) = windows[index].clone();
                handle
                    .update(cx, |_, window, cx| {
                        window.activate_window();
                        workspace.update(cx, |w, cx| w.open_targets(targets, window, cx));
                    })
                    .ok();
            }
            Route::New(targets) => open_window(targets, cx),
        }
    }
}

/// `file://` URLs from the platform (Finder, the Dock) as open targets.
pub fn targets_from_urls(urls: &[String]) -> Vec<OpenTarget> {
    urls.iter()
        .filter_map(|url| ferrumeditor_core::lsp::uri_to_path(url))
        .map(|path| OpenTarget {
            path,
            line: None,
            column: None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(path: &Path) -> OpenTarget {
        OpenTarget {
            path: path.to_path_buf(),
            line: None,
            column: None,
        }
    }

    fn window(roots: &[&Path]) -> Projects {
        Projects {
            roots: roots.iter().map(|r| r.to_path_buf()).collect(),
            workspace_file: None,
        }
    }

    #[test]
    fn plans_by_project() {
        let dir = tempfile::tempdir().expect("tempdir");
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        std::fs::create_dir_all(a.join("src")).expect("mkdir");
        std::fs::create_dir_all(&b).expect("mkdir");
        let roots = vec![window(&[&a]), window(&[])];
        // A folder of an open project goes to its window, with the files.
        let file = a.join("src/main.rs");
        assert_eq!(
            plan(vec![target(&a), target(&file)], &roots),
            vec![Route::Existing(0, vec![target(&file)])]
        );
        // A folder no window has: a new window with everything.
        assert_eq!(
            plan(vec![target(&b)], &roots),
            vec![Route::New(vec![target(&b)])]
        );
        // Lone files: their project's window, else the window without a
        // folder; with none of those, a new window.
        let loose = dir.path().join("notes.md");
        assert_eq!(
            plan(vec![target(&file), target(&loose)], &roots),
            vec![
                Route::Existing(0, vec![target(&file)]),
                Route::Existing(1, vec![target(&loose)]),
            ]
        );
        assert_eq!(
            plan(vec![target(&loose)], &[window(&[&a])]),
            vec![Route::New(vec![target(&loose)])]
        );
        // The innermost project wins.
        let nested = vec![window(&[dir.path()]), window(&[&a])];
        assert_eq!(
            plan(vec![target(&file)], &nested),
            vec![Route::Existing(1, vec![target(&file)])]
        );
    }

    #[test]
    fn plans_by_any_root_and_workspace_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (a, b, c) = (
            dir.path().join("a"),
            dir.path().join("b"),
            dir.path().join("c"),
        );
        for folder in [&a, &b, &c] {
            std::fs::create_dir_all(folder).expect("mkdir");
        }
        let file_in_b = b.join("lib.rs");
        let workspace = dir.path().join("both.ferrum-workspace");
        std::fs::write(&workspace, "folders = []").expect("write");
        let other = dir.path().join("other.code-workspace");
        std::fs::write(&other, "{}").expect("write");
        let windows = vec![
            window(&[&c]),
            Projects {
                roots: vec![a.clone(), b.clone()],
                workspace_file: Some(workspace.clone()),
            },
        ];
        // The second root of a window is its project too.
        assert_eq!(
            plan(vec![target(&file_in_b)], &windows),
            vec![Route::Existing(1, vec![target(&file_in_b)])]
        );
        assert_eq!(
            plan(vec![target(&b)], &windows),
            vec![Route::Existing(1, Vec::new())]
        );
        // A workspace file: the window that has it, else a new one.
        assert_eq!(
            plan(vec![target(&workspace), target(&file_in_b)], &windows),
            vec![Route::Existing(1, vec![target(&file_in_b)])]
        );
        assert_eq!(
            plan(vec![target(&other)], &windows),
            vec![Route::New(vec![target(&other)])]
        );
    }
}
