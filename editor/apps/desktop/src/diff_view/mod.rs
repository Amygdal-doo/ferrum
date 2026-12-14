//! A read-only side-by-side diff as a pane item: "Compare with HEAD" (the
//! active file, unsaved edits included, against its last commit) and
//! "Compare Selected Files" / "Compare with…" (two files). Rows come from
//! [`ferrumeditor_core::side_diff`]; drawing lives in `render`.

mod render;

use std::path::PathBuf;

use ferrumeditor_core::side_diff::{SideDiff, side_by_side};
use gpui::{
    App, Context, FocusHandle, Focusable, ScrollStrategy, SharedString, UniformListScrollHandle,
};

/// One side of a comparison: a heading and the text.
#[derive(Debug, Clone)]
pub struct DiffSide {
    pub label: SharedString,
    pub text: String,
}

pub struct DiffView {
    left: SharedString,
    right: SharedString,
    title: SharedString,
    /// The file the tab's icon is for.
    icon_path: Option<PathBuf>,
    diff: SideDiff,
    /// The change the ↑ / ↓ buttons went to last.
    current_change: Option<usize>,
    focus_handle: FocusHandle,
    scroll: UniformListScrollHandle,
}

impl DiffView {
    pub fn new(
        left: DiffSide,
        right: DiffSide,
        title: impl Into<SharedString>,
        icon_path: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            diff: side_by_side(&left.text, &right.text),
            left: left.label,
            right: right.label,
            title: title.into(),
            icon_path,
            current_change: None,
            focus_handle: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
        }
    }

    pub fn title(&self) -> SharedString {
        self.title.clone()
    }

    pub fn icon_path(&self) -> Option<PathBuf> {
        self.icon_path.clone()
    }

    #[cfg(test)]
    pub fn diff(&self) -> &SideDiff {
        &self.diff
    }

    /// Scrolls to the next (or previous) change, wrapping around.
    pub fn go_to_change(&mut self, forward: bool, cx: &mut Context<Self>) {
        let starts = &self.diff.change_starts;
        if starts.is_empty() {
            return;
        }
        let next = match (self.current_change, forward) {
            (None, true) => 0,
            (None, false) => starts.len() - 1,
            (Some(i), true) => (i + 1) % starts.len(),
            (Some(i), false) => (i + starts.len() - 1) % starts.len(),
        };
        self.current_change = Some(next);
        self.scroll
            .scroll_to_item(starts[next], ScrollStrategy::Center);
        cx.notify();
    }

    #[cfg(test)]
    pub fn current_change(&self) -> Option<usize> {
        self.current_change
    }
}

impl Focusable for DiffView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}
