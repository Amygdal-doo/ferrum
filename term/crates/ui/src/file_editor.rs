//! A small file editor beside the terminal, opened from the "+" menu's
//! "New file…" / "Open file…" (a path relative to the focused pane's
//! folder): the file's text in a monospace field, Save (⌘S) and Close. For
//! more, "Open in FerrumIDE".

use std::path::{Path, PathBuf};

use ferrum_ui::components::{
    Button, ButtonCommon, ButtonSize, ButtonStyle, Clickable, Color, Icon, IconButton, IconName,
    IconSize, Label, LabelCommon, LabelSize, Tooltip, h_flex, v_flex,
};
use ferrum_ui::theme::ActiveTheme;
use ferrum_ui::{TextInput, TextInputEvent};
use gpui::{
    Context, Entity, IntoElement, KeyDownEvent, ParentElement, Styled, Subscription, Window, div,
    prelude::*, px,
};

use crate::view::TermView;

/// Files larger than this are not opened here.
const MAX_BYTES: u64 = 1024 * 1024;

pub(crate) struct FileEditor {
    path: PathBuf,
    input: Entity<TextInput>,
    /// Edited since it was opened or saved.
    dirty: bool,
    _events: Subscription,
}

/// `line` (a path, `~/…` or relative to `cwd`) as an absolute path.
pub(crate) fn resolve(line: &str, cwd: &str) -> PathBuf {
    let line = line.trim();
    if let Some(rest) = line.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return Path::new(&home).join(rest);
    }
    let path = Path::new(line);
    if path.is_absolute() || cwd.is_empty() {
        path.to_path_buf()
    } else {
        Path::new(cwd).join(path)
    }
}

/// The text of `path`: empty for a new file, an error for a folder, a
/// binary or a big file.
fn read(path: &Path) -> Result<String, String> {
    match std::fs::metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Err(e) => return Err(e.to_string()),
        Ok(m) if m.is_dir() => return Err("that is a folder".into()),
        Ok(m) if m.len() > MAX_BYTES => {
            return Err("it is over 1 MB; open it in FerrumIDE".into());
        }
        Ok(_) => {}
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    String::from_utf8(bytes).map_err(|_| "it is not a text file".into())
}

impl TermView {
    /// Opens `line` (created on Save when it doesn't exist) in the editor.
    pub(crate) fn open_file_editor(
        &mut self,
        line: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cwd = self
            .app
            .window()
            .map(|w| w.focused)
            .map(|b| self.pane_cwd(b))
            .unwrap_or_default();
        let path = resolve(line, &cwd);
        let text = match read(&path) {
            Ok(text) => text,
            Err(why) => {
                self.app
                    .notify(format!("Can't open {}: {why}", path.display()));
                return;
            }
        };
        let input = cx.new(|cx| {
            TextInput::new(window, cx)
                .multiline(12)
                .monospace()
                .borderless()
                .with_text(text)
        });
        let events = cx.subscribe(&input, |view, _, event, cx| {
            if matches!(event, TextInputEvent::Changed)
                && let Some(editor) = &mut view.file_editor
            {
                editor.dirty = true;
                cx.notify();
            }
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        self.file_editor = Some(FileEditor {
            path,
            input,
            dirty: false,
            _events: events,
        });
        cx.notify();
    }

    fn save_file(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.file_editor else {
            return;
        };
        let text = editor.input.read(cx).text().to_owned();
        let result = editor
            .path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&editor.path, text));
        let name = editor.path.display().to_string();
        match result {
            Ok(()) => {
                editor.dirty = false;
                self.app.notify(format!("Saved {name}"));
            }
            Err(e) => self.app.notify(format!("Can't save {name}: {e}")),
        }
        cx.notify();
    }

    fn close_file_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.file_editor = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// The editor, when open: a card to the right of the terminal.
    pub(crate) fn file_editor_card(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let editor = self.file_editor.as_ref()?;
        let colors = cx.theme().colors().clone();
        let name = editor.path.file_name().map_or_else(
            || editor.path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let folder = editor
            .path
            .parent()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let exists = editor.path.exists();
        let path = editor.path.clone();
        Some(
            ferrum_ui::pane_card(false, cx)
                .h_full()
                .flex_basis(gpui::relative(0.4))
                .flex_shrink(1.)
                .min_w(px(320.))
                .overflow_hidden()
                .on_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                    let k = &event.keystroke;
                    if k.modifiers.platform && k.key == "s" {
                        view.save_file(cx);
                        cx.stop_propagation();
                    } else if k.key == "escape"
                        && !view.file_editor.as_ref().is_some_and(|e| e.dirty)
                    {
                        view.close_file_editor(window, cx);
                        cx.stop_propagation();
                    }
                }))
                .child(
                    h_flex()
                        .flex_none()
                        .h(px(34.))
                        .px_2()
                        .gap_1p5()
                        .border_b_1()
                        .border_color(colors.border_variant)
                        .child(
                            Icon::new(IconName::File)
                                .size(IconSize::Small)
                                .color(Color::Muted),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(13.))
                                        .text_color(colors.text)
                                        .child(if editor.dirty {
                                            format!("{name} •")
                                        } else if exists {
                                            name
                                        } else {
                                            format!("{name} (new)")
                                        }),
                                )
                                .child(
                                    Label::new(folder)
                                        .size(LabelSize::XSmall)
                                        .color(Color::Muted)
                                        .truncate(),
                                ),
                        )
                        .child(
                            IconButton::new("file-in-ide", IconName::ExternalLink)
                                .icon_size(IconSize::Small)
                                .tooltip(Tooltip::text("Open in FerrumIDE"))
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    let project = view.project.as_ref().and_then(|p| p.root());
                                    if let Err(error) = ferrum_ui::project::open_file_in_editor(
                                        project.as_deref(),
                                        &path,
                                        None,
                                    ) {
                                        view.app.notify(error);
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            Button::new("save-file", "Save")
                                .style(ButtonStyle::Filled)
                                .size(ButtonSize::Compact)
                                .tooltip(Tooltip::text("Save (⌘S)"))
                                .on_click(cx.listener(|view, _, _, cx| view.save_file(cx))),
                        )
                        .child(
                            IconButton::new("close-file", IconName::Close)
                                .icon_size(IconSize::Small)
                                .tooltip(Tooltip::text("Close (Esc when saved)"))
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.close_file_editor(window, cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .id("file-editor-body")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .p_2()
                        .child(editor.input.clone()),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_resolve_against_the_pane_folder() {
        assert_eq!(
            resolve("notes.md", "/src/app"),
            PathBuf::from("/src/app/notes.md")
        );
        assert_eq!(resolve(" /etc/hosts ", "/src"), PathBuf::from("/etc/hosts"));
        let home = std::env::var("HOME").expect("HOME");
        assert_eq!(resolve("~/a.txt", "/src"), Path::new(&home).join("a.txt"));
    }

    #[test]
    fn missing_files_open_empty_and_folders_do_not() {
        let dir = std::env::temp_dir();
        assert_eq!(
            read(&dir.join("ferrum-no-such-file.txt")),
            Ok(String::new())
        );
        assert!(read(&dir).is_err());
    }
}
