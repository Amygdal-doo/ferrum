//! Local History: Show (the timeline of the current file's saved
//! snapshots, in a picker), read-only snapshot tabs and Restore.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use ferrum_ui::prelude::*;
use ferrumeditor_core::images::format_size;
use ferrumeditor_core::local_history::Snapshot;

use super::{PaneItem, Workspace};
use crate::editor::{EditorView, SnapshotOf, local_history};
use crate::picker::PickerItem;
use crate::registry::CommandRegistry;

pub(super) fn register(r: &mut CommandRegistry) {
    r.register("local-history:show", |w, window, cx| {
        w.toggle_picker(crate::picker::PickerKind::LocalHistory, window, cx)
    });
    r.register("local-history:restore", |w, window, cx| {
        match w.active_editor() {
            Some(editor) if editor.read(cx).read_only() => w.restore_snapshot(&editor, window, cx),
            _ => w.info(
                "Open a snapshot first (Local History: Show), then restore it",
                cx,
            ),
        }
    });
}

/// "2026-12-14 13:05:22" in local time.
fn when(time: SystemTime) -> String {
    chrono::DateTime::<chrono::Local>::from(time)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

/// "just now", "5 min ago", "3 h ago", "2 days ago".
fn age(time: SystemTime, now: SystemTime) -> String {
    let secs = now.duration_since(time).unwrap_or_default().as_secs();
    match secs {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", secs / 60),
        3600..86_400 => format!("{} h ago", secs / 3600),
        _ => match secs / 86_400 {
            1 => "1 day ago".into(),
            days => format!("{days} days ago"),
        },
    }
}

/// Picker rows for `source`'s `snapshots`, newest first; the payload is
/// the snapshot file and the source, a line each.
pub(crate) fn snapshot_items(
    source: &Path,
    snapshots: &[Snapshot],
    now: SystemTime,
) -> Vec<PickerItem> {
    snapshots
        .iter()
        .map(|s| {
            PickerItem::new(
                when(s.time),
                format!("{} · {}", age(s.time, now), format_size(s.size)),
                format!("{}\n{}", s.file.display(), source.display()),
            )
        })
        .collect()
}

impl Workspace {
    /// The file whose history to show: the active file, or the file of the
    /// active snapshot view.
    fn history_source(&self, cx: &App) -> Option<PathBuf> {
        let editor = self.active_editor()?;
        let editor = editor.read(cx);
        editor
            .snapshot
            .as_ref()
            .map(|s| s.source.clone())
            .or_else(|| editor.path.clone())
    }

    /// Rows for the Local History picker, or `None` (with a notice) when
    /// there is nothing to show.
    pub(super) fn local_history_items(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<Vec<PickerItem>> {
        let Some(history) = local_history(cx) else {
            self.info("Local history is off (local_history in config.toml)", cx);
            return None;
        };
        let Some(source) = self.history_source(cx) else {
            self.info("Local history is kept for saved files", cx);
            return None;
        };
        let snapshots = history.list(&source);
        if snapshots.is_empty() {
            self.info(
                "No local history yet: a snapshot is kept each time you save",
                cx,
            );
            return None;
        }
        Some(snapshot_items(&source, &snapshots, SystemTime::now()))
    }

    /// Opens the snapshot `payload` (see [`snapshot_items`]) read-only in a
    /// new tab.
    pub(super) fn open_snapshot_payload(
        &mut self,
        payload: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((file, source)) = payload.split_once('\n') else {
            return;
        };
        let (file, source) = (PathBuf::from(file), PathBuf::from(source));
        let Some(snapshot) = local_history(cx)
            .map(|h| h.list(&source))
            .and_then(|list| list.into_iter().find(|s| s.file == file))
        else {
            self.error("That snapshot is gone", cx);
            return;
        };
        self.open_snapshot(&source, &snapshot, window, cx);
    }

    /// Shows `snapshot` of `source` in a read-only tab.
    pub fn open_snapshot(
        &mut self,
        source: &Path,
        snapshot: &Snapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<EditorView>> {
        let bytes = match snapshot.read() {
            Ok(bytes) => bytes,
            Err(error) => {
                self.error(format!("Can't read the snapshot: {error}"), cx);
                return None;
            }
        };
        let text = String::from_utf8_lossy(&bytes).replace("\r\n", "\n");
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text).to_string();
        let of = SnapshotOf {
            source: source.to_path_buf(),
            file: snapshot.file.clone(),
            label: when(snapshot.time),
        };
        let editor = cx.new(|cx| EditorView::snapshot_view(&text, of, window, cx));
        self.add_item(PaneItem::Editor(editor.clone()), window, cx);
        Some(editor)
    }

    /// Puts the snapshot shown by `view` back into its file's editor (as
    /// an undoable, unsaved edit) and closes the snapshot tab.
    pub(super) fn restore_snapshot(
        &mut self,
        view: &Entity<EditorView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(snapshot) = view.read(cx).snapshot.clone() else {
            return;
        };
        let text = view.read(cx).state.text();
        if let Some((p, i)) = self.locate(view) {
            self.remove_item(p, i, window, cx);
        }
        let Some(editor) = self.open_text_file(&snapshot.source, window, cx) else {
            return;
        };
        editor.update(cx, |e, cx| e.restore_unsaved(&text, cx));
        self.info(
            format!(
                "Restored the version of {} — save to keep it",
                snapshot.label
            ),
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn ages_read_naturally() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let ago = |secs| age(now - Duration::from_secs(secs), now);
        assert_eq!(ago(5), "just now");
        assert_eq!(ago(300), "5 min ago");
        assert_eq!(ago(7200), "2 h ago");
        assert_eq!(ago(86_400), "1 day ago");
        assert_eq!(ago(3 * 86_400), "3 days ago");
        // A clock that went backwards.
        assert_eq!(age(now + Duration::from_secs(10), now), "just now");
    }
}
