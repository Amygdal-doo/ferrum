//! Saving support around the buffer: local history snapshots on save,
//! read-only snapshot views (Local History: Show), auto-save, and putting
//! hot-exit contents back.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ferrum_ui::components::{Button, ButtonCommon, ButtonStyle, Clickable};
use ferrum_ui::prelude::*;
use ferrumeditor_core::config::AutoSave;
use ferrumeditor_core::language::Language;
use ferrumeditor_core::local_history::{Limits, LocalHistory};
use gpui::{AnyElement, App, Context, Window};

use super::{EditorEvent, EditorView};
use crate::settings::Settings;

/// What a read-only snapshot view shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotOf {
    /// The file the snapshot belongs to.
    pub source: PathBuf,
    /// The snapshot's own file.
    pub file: PathBuf,
    /// When it was taken, for the tab title.
    pub label: String,
}

/// The local history store, when there is a user folder and it is on.
pub fn local_history(cx: &App) -> Option<LocalHistory> {
    let settings = cx.global::<Settings>();
    if !settings.config.local_history {
        return None;
    }
    let dir = settings.files.as_ref()?.history_dir.clone();
    Some(LocalHistory::new(
        dir,
        Limits {
            max_entries: settings.config.local_history_max_entries,
            ..Limits::default()
        },
    ))
}

/// Commands that change the buffer; a snapshot view ignores them.
fn edits_buffer(name: &str) -> bool {
    matches!(
        name,
        "editor:undo"
            | "editor:redo"
            | "editor:cut"
            | "editor:paste"
            | "editor:newline"
            | "editor:newline-below"
            | "editor:newline-above"
            | "editor:backspace"
            | "editor:delete"
            | "editor:delete-word-left"
            | "editor:delete-word-right"
            | "editor:delete-to-line-start"
            | "editor:delete-to-line-end"
            | "editor:delete-line"
            | "editor:tab"
            | "editor:shift-tab"
            | "editor:indent"
            | "editor:outdent"
            | "editor:toggle-comment"
            | "editor:duplicate-lines"
            | "editor:move-line-up"
            | "editor:move-line-down"
            | "editor:join-lines"
            | "editor:upper-case"
            | "editor:lower-case"
            | "editor:format-document"
            | "editor:rename-symbol"
            | "editor:inline-edit"
            | "editor:show-code-actions"
            | "editor:show-completions"
    )
}

impl EditorView {
    /// A read-only view of a local history snapshot of `source`.
    pub fn snapshot_view(
        text: &str,
        snapshot: SnapshotOf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::new(text, None, window, cx);
        let first_line = text.lines().next().unwrap_or("");
        let language = Language::detect(&snapshot.source, first_line);
        this.snapshot = Some(snapshot);
        this.set_language(language, cx);
        this
    }

    /// Snapshot views can't be edited or saved.
    pub fn read_only(&self) -> bool {
        self.snapshot.is_some()
    }

    /// Whether `name` must be swallowed because the view is read-only.
    pub(super) fn blocks_command(&self, name: &str) -> bool {
        (self.read_only() || self.offline) && edits_buffer(name)
    }

    /// No edits or saves while the file's remote host is out of reach.
    pub fn set_offline(&mut self, offline: bool, cx: &mut Context<Self>) {
        if self.offline != offline {
            self.offline = offline;
            if offline {
                self.auto_save_task = None;
            }
            cx.notify();
        }
    }

    #[cfg(test)]
    pub fn is_offline(&self) -> bool {
        self.offline
    }

    /// Stores the bytes just written to `path` in local history (in the
    /// background).
    pub(super) fn record_history(&self, path: &Path, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let Some(history) = local_history(cx) else {
            return;
        };
        let path = path.to_path_buf();
        cx.background_spawn(async move {
            if let Err(error) = history.record(&path, &bytes) {
                tracing::warn!("local history for {}: {error}", path.display());
            }
        })
        .detach();
    }

    /// Replaces the buffer with unsaved contents kept by hot exit (undoable;
    /// the buffer is dirty unless they match the file).
    pub fn restore_unsaved(&mut self, text: &str, cx: &mut Context<Self>) {
        self.state.set_text_preserving(text);
        self.after_edit(cx);
    }

    /// Saves now if auto-save may: a file with a path, unsaved edits, not
    /// read-only, and unchanged on disk since it was loaded or saved.
    pub fn auto_save(&mut self, cx: &mut Context<Self>) {
        self.auto_save_task = None;
        let Some(path) = self.path.clone() else {
            return;
        };
        if self.read_only() || self.offline || !self.is_dirty() {
            return;
        }
        let on_disk = ferrumeditor_core::files::disk_stamp_with(self.host.fs(), &path);
        if on_disk.is_some() && on_disk != self.disk_stamp {
            return;
        }
        if let Err(error) = self.save(None, cx) {
            cx.emit(EditorEvent::Notice(format!("Auto-save failed: {error}")));
        }
    }

    fn auto_save_mode(cx: &App) -> AutoSave {
        cx.global::<Settings>().config.auto_save
    }

    /// After an edit: with `after_delay`, (re)starts the save timer.
    pub(super) fn schedule_auto_save(&mut self, cx: &mut Context<Self>) {
        if Self::auto_save_mode(cx) != AutoSave::AfterDelay
            || self.path.is_none()
            || self.read_only()
            || !self.is_dirty()
        {
            self.auto_save_task = None;
            return;
        }
        let delay = Duration::from_millis(cx.global::<Settings>().config.auto_save_delay_ms);
        self.auto_save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update(cx, |this, cx| this.auto_save(cx)).ok();
        }));
    }

    /// The editor lost focus.
    pub(super) fn on_focus_out(&mut self, cx: &mut Context<Self>) {
        if Self::auto_save_mode(cx) == AutoSave::OnFocusChange {
            self.auto_save(cx);
        }
    }

    /// The window lost focus.
    pub fn on_window_deactivated(&mut self, cx: &mut Context<Self>) {
        if matches!(
            Self::auto_save_mode(cx),
            AutoSave::OnFocusChange | AutoSave::OnWindowChange
        ) {
            self.auto_save(cx);
        }
    }

    /// The bar over a snapshot view: what it is, and Restore.
    pub(super) fn render_snapshot_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let snapshot = self.snapshot.as_ref()?;
        let colors = cx.theme().colors();
        Some(
            h_flex()
                .absolute()
                .top(px(8.))
                .right(px(24.))
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(colors.border)
                .bg(colors.elevated_surface_background)
                .shadow_md()
                .child(
                    Label::new(format!("Read-only snapshot · {}", snapshot.label))
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                )
                .child(
                    Button::new("restore-snapshot", "Restore")
                        .style(ButtonStyle::Filled)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(EditorEvent::RestoreSnapshot))),
                )
                .into_any_element(),
        )
    }
}
