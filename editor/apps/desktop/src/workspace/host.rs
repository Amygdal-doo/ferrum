//! The machine the window's project lives on (`Workspace::host`): this
//! one, or another reached through `ferrum-remote-server`. Files, the
//! tree, search, tasks, git and language servers go through it; features
//! that only make sense on this machine check [`Workspace::local_only`].

use std::sync::Arc;

use ferrum_ui::prelude::*;
use ferrumeditor_core::host::Host;

use super::Workspace;

impl Workspace {
    /// Makes `host` the project's machine (before a folder is opened on
    /// it): the tree, the watcher and new editors use it from now on.
    /// "Open Remote Folder…" (remote PR4) calls it; tests do now.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn set_host(&mut self, host: Arc<dyn Host>, window: &mut Window, cx: &mut Context<Self>) {
        self.host = host;
        self.tree = None;
        self.file_list = None;
        self.start_watcher(window, cx);
        cx.notify();
    }

    /// True on this machine; otherwise shows that `feature` needs a local
    /// project and returns false.
    pub(crate) fn local_only(&mut self, feature: &str, cx: &mut Context<Self>) -> bool {
        if self.host.id().is_local() {
            return true;
        }
        self.info(
            format!(
                "{feature} works on local projects only (this one is on {})",
                self.host.id()
            ),
            cx,
        );
        false
    }
}
