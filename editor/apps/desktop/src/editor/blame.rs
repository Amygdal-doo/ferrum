//! Inline blame: "author, 3 days ago • summary" dimmed after the end of
//! the caret line, from `git blame --porcelain` run in the background once
//! per file (again after a save or a HEAD change) and mapped onto edits
//! made since. Hovering it shows the whole commit message and hash.

use std::collections::HashMap;
use std::sync::Arc;

use ferrumeditor_core::git_blame::{self, Blame, BlameCommit};
use ferrumeditor_core::theme::Theme;
use gpui::{
    Anchor, AnyElement, Bounds, Context, InteractiveElement, IntoElement, ParentElement, Pixels,
    Point, SharedString, StatefulInteractiveElement, Styled, Task, TextRun, Window, div, point,
    prelude::FluentBuilder as _, px, size,
};

use super::element::{Frame, FrameStyle};
use super::{EditorView, LayoutSnapshot};
use crate::theme_apply::ui;

/// Files larger than this are not blamed.
const BLAME_SIZE_LIMIT: usize = 2 * 1024 * 1024;
/// Lines changed since the blame beyond which it is hidden until a save.
pub(super) const DIRTY_LIMIT: usize = 200;

#[derive(Default)]
pub(crate) struct BlameState {
    blame: Option<Arc<Blame>>,
    /// The text blamed, and its buffer version.
    blamed_text: Option<Arc<String>>,
    blamed_version: Option<u64>,
    /// Current line → blamed line after edits since the blame.
    line_map: Option<Arc<Vec<Option<usize>>>>,
    /// Edited too much since the blame to show it.
    stale: bool,
    task: Option<Task<()>>,
    /// Where the annotation was painted, for hovering.
    bounds: Option<Bounds<Pixels>>,
    hover: bool,
    pointer_in_popup: bool,
    /// Full commit messages by hash, fetched on hover.
    messages: HashMap<String, String>,
}

impl BlameState {
    /// The blamed text when the buffer (at `version`) changed since.
    pub(super) fn map_source(&self, version: u64) -> Option<Arc<String>> {
        self.blamed_text
            .clone()
            .filter(|_| self.blamed_version != Some(version))
    }

    pub(super) fn set_map(&mut self, map: Option<Vec<Option<usize>>>) {
        self.stale = map.is_none();
        self.line_map = map.map(Arc::new);
    }

    fn clear(&mut self) {
        *self = Self {
            messages: std::mem::take(&mut self.messages),
            ..Self::default()
        };
    }
}

fn enabled(editor: &EditorView, cx: &Context<EditorView>) -> bool {
    editor.settings(cx).config.inline_blame
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

impl EditorView {
    /// Blames the buffer as it is now, in the background (tracked files
    /// only; called once the HEAD version is known).
    pub(super) fn load_blame(&mut self, cx: &mut Context<Self>) {
        let (Some(repo), Some(path)) = (self.git_repo.clone(), self.path.clone()) else {
            self.git_ui.blame.clear();
            return;
        };
        if !enabled(self, cx)
            || self.git_base.is_none()
            || self.state.buffer().len() > BLAME_SIZE_LIMIT
        {
            self.git_ui.blame.clear();
            return;
        }
        let text = Arc::new(self.state.text());
        let version = self.state.buffer().version();
        let contents = text.clone();
        let host = self.host.clone();
        self.git_ui.blame.task = Some(cx.spawn(async move |this, cx| {
            let blame = cx
                .background_executor()
                .spawn(async move { git_blame::blame_with(&*host, &repo, &path, &contents) })
                .await;
            this.update(cx, |this, cx| {
                let state = &mut this.git_ui.blame;
                state.blame = blame.map(Arc::new);
                state.blamed_text = Some(text);
                state.blamed_version = Some(version);
                state.line_map = None;
                state.stale = false;
                state.task = None;
                if this.state.buffer().version() != version {
                    // Map the blame onto the edits made meanwhile.
                    this.git_version = None;
                    this.schedule_git_diff(cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Starts or drops the blame after `inline_blame` changed.
    pub(super) fn sync_blame_setting(&mut self, cx: &mut Context<Self>) {
        let blame = &self.git_ui.blame;
        let loaded = blame.blame.is_some() || blame.task.is_some();
        if enabled(self, cx) && !loaded {
            self.load_blame(cx);
        } else if !enabled(self, cx) && loaded {
            self.git_ui.blame.clear();
            cx.notify();
        }
    }

    /// The caret line's commit: `Some(None)` for a line edited since the
    /// blame; `None` when there is nothing to show.
    fn blame_at_row(&self, row: usize) -> Option<Option<&BlameCommit>> {
        let state = &self.git_ui.blame;
        let blame = state.blame.as_ref()?;
        let current = state.blamed_version == Some(self.state.buffer().version());
        if state.stale && !current {
            return None;
        }
        let line = match &state.line_map {
            Some(map) if !current => *map.get(row)?,
            _ => Some(row),
        };
        Some(match line {
            Some(line) => Some(blame.line(line)?),
            None => None,
        })
    }

    /// The annotation text for the caret line (also used by tests).
    pub fn inline_blame_text(&self) -> Option<String> {
        let row = self.cursor_point().row;
        let commit = self.blame_at_row(row)?;
        Some(git_blame::annotation(commit, now()))
    }

    /// Shapes the annotation after the caret line's end.
    pub(super) fn paint_blame(
        &mut self,
        frame: &mut Frame,
        style: &FrameStyle,
        theme: &Theme,
        window: &mut Window,
        cx: &Context<Self>,
    ) {
        self.git_ui.blame.bounds = None;
        if !enabled(self, cx) || self.inline.is_some() || self.state.selections().len() > 1 {
            return;
        }
        let row = self.cursor_point().row;
        let Some(text) = self.inline_blame_text() else {
            return;
        };
        let layout = &frame.layout;
        let Some(line) = layout
            .rows
            .iter()
            .rfind(|r| r.buffer_row == row && r.last_segment)
        else {
            return;
        };
        let x = layout.text_left - layout.scroll_x + line.shaped.width + layout.char_width * 4.;
        let run = TextRun {
            len: text.len(),
            font: style.font.clone(),
            color: ui(theme, "text_muted").opacity(0.7),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shaped = window
            .text_system()
            .shape_line(text.into(), style.font_size, &[run], None);
        self.git_ui.blame.bounds = Some(Bounds::new(
            point(x, line.top),
            size(shaped.width, layout.line_height),
        ));
        frame.annotations.push((shaped, point(x, line.top)));
    }

    /// The pointer moved over the editor: show or hide the blame details.
    pub(super) fn blame_hover_moved(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let state = &self.git_ui.blame;
        let over = state.bounds.is_some_and(|b| b.contains(&position));
        if over == state.hover || (!over && state.pointer_in_popup) {
            return;
        }
        self.git_ui.blame.hover = over;
        if over {
            self.fetch_commit_message(cx);
        }
        cx.notify();
    }

    fn fetch_commit_message(&mut self, cx: &mut Context<Self>) {
        let row = self.cursor_point().row;
        let Some(Some(commit)) = self.blame_at_row(row) else {
            return;
        };
        let hash = commit.hash.clone();
        if commit.is_uncommitted() || self.git_ui.blame.messages.contains_key(&hash) {
            return;
        }
        let Some(repo) = self.git_repo.clone() else {
            return;
        };
        let host = self.host.clone();
        cx.spawn(async move |this, cx| {
            let lookup = hash.clone();
            let message = cx
                .background_executor()
                .spawn(async move { git_blame::commit_message_with(&*host, &repo, &lookup) })
                .await;
            if let Some(message) = message {
                this.update(cx, |this, cx| {
                    this.git_ui.blame.messages.insert(hash, message);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// Author, date, the whole message and the hash, under the annotation.
    pub(super) fn render_blame_popup(
        &self,
        _layout: &LayoutSnapshot,
        theme: &Theme,
        font: SharedString,
        font_size: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = &self.git_ui.blame;
        if !state.hover {
            return None;
        }
        let bounds = state.bounds?;
        let commit = self.blame_at_row(self.cursor_point().row)?;
        let muted = ui(theme, "text_muted");
        let text = ui(theme, "text");
        let (heading, message, hash) = match commit.filter(|c| !c.is_uncommitted()) {
            Some(commit) => {
                let date = chrono::DateTime::from_timestamp(commit.author_time, 0)
                    .map(|d| d.format("%Y-%m-%d %H:%M UTC").to_string())
                    .unwrap_or_default();
                let heading = format!(
                    "{} <{}> · {} ({})",
                    commit.author,
                    commit.author_mail,
                    git_blame::relative_time(now() - commit.author_time),
                    date
                );
                let message = state
                    .messages
                    .get(&commit.hash)
                    .cloned()
                    .unwrap_or_else(|| commit.summary.clone());
                (heading, message, Some(commit.hash.clone()))
            }
            None => ("You".to_string(), "Uncommitted changes".to_string(), None),
        };
        let body = div()
            .id("blame-popup")
            .occlude()
            .max_w(px(560.))
            .max_h(px(320.))
            .overflow_y_scroll()
            .bg(ui(theme, "surface"))
            .border_1()
            .border_color(ui(theme, "border"))
            .rounded_md()
            .shadow_md()
            .px_2()
            .py_1()
            .flex()
            .flex_col()
            .gap_1()
            .text_size(font_size * 0.92)
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.git_ui.blame.pointer_in_popup = *hovered;
                if !hovered {
                    this.git_ui.blame.hover = false;
                    cx.notify();
                }
            }))
            .child(div().text_color(muted).child(heading))
            .children(
                message
                    .lines()
                    .map(|line| {
                        div()
                            .min_h(font_size)
                            .text_color(text)
                            .child(line.to_string())
                    })
                    .collect::<Vec<_>>(),
            )
            .when_some(hash, |d, hash| {
                d.child(
                    div()
                        .font_family(font.clone())
                        .text_size(font_size * 0.85)
                        .text_color(muted)
                        .child(hash),
                )
            });
        Some(super::popups::popup(
            Anchor::TopLeft,
            point(bounds.left(), bounds.bottom()),
            body.into_any_element(),
        ))
    }
}
