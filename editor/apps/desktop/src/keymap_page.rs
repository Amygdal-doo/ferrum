//! The Keyboard Shortcuts editor (⌘K ⌘S): a searchable table of every
//! command with its keys, where they come from (default or user) and the
//! context they work in. Click a key to record a new one in its place, +
//! to add one, × to remove one, ↺ to go back to the defaults. Keys another
//! command uses too are marked, and recording shows who else has the keys
//! being pressed. Changes go to `keymap.toml` in its own format (the
//! "Open Keymap File" command still opens it).

use ferrum_ui::components::{Button, ButtonStyle, IconButton, IconName, IconSize};
use ferrum_ui::prelude::*;
use ferrum_ui::{TextInput, TextInputEvent};
use ferrumeditor_core::commands::{Scope, title_for};
use ferrumeditor_core::keymap::{Keymap, UserKeymap, default_keymap_document, display_keys};
use ferrumeditor_core::keymap_edit::{
    BindingSource, ShortcutRow, conflicts, keystroke_text, rebind, reset, scope_label,
    shortcut_rows, unbind,
};
use gpui::{Keystroke, ScrollHandle};

use crate::settings::MAC;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeymapPageEvent {
    /// `keymap.toml` was written: reload the settings.
    Changed,
    Close,
}

/// Keys being recorded for a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recording {
    pub command: String,
    /// The binding the new keys replace; `None` adds one.
    pub replace: Option<String>,
    /// Keystrokes so far (a chord has two).
    pub strokes: Vec<String>,
}

impl Recording {
    pub fn keys(&self) -> String {
        self.strokes.join(" ")
    }
}

pub struct KeymapPage {
    focus_handle: FocusHandle,
    search: Entity<TextInput>,
    query: String,
    recording: Option<Recording>,
    /// The user keymap as last read.
    user: UserKeymap,
    error: Option<String>,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<KeymapPageEvent> for KeymapPage {}

fn read_keymap(cx: &App) -> Result<String, String> {
    let settings = crate::settings::current(cx);
    let Some(files) = &settings.files else {
        return Err("No home folder: key bindings live in memory only".into());
    };
    match std::fs::read_to_string(&files.keymap) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(default_keymap_document(&settings.commands, MAC))
        }
        Err(error) => Err(format!("{}: {error}", files.keymap.display())),
    }
}

impl KeymapPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            TextInput::new(window, cx)
                .placeholder("Search commands or keys (e.g. save, ⌘S, cmd-s)…")
        });
        let weak = cx.weak_entity();
        let handle = window.window_handle();
        let subscriptions = vec![
            cx.subscribe_in(&search, window, |this, input, event, _, cx| {
                if *event == TextInputEvent::Changed {
                    this.query = input.read(cx).text().to_string();
                    cx.notify();
                }
            }),
            // The settings reloaded (this page, or the file edited by hand).
            cx.observe_global::<crate::settings::WindowProfiles>(|this, cx| {
                this.reload_user(cx);
                cx.notify();
            }),
            // While recording, keystrokes are the new keys, not commands.
            cx.intercept_keystrokes(move |event, window, cx| {
                if window.window_handle() != handle {
                    return;
                }
                let consumed = weak
                    .update(cx, |page, cx| page.on_keystroke(&event.keystroke, cx))
                    .unwrap_or(false);
                if consumed {
                    cx.stop_propagation();
                }
            }),
        ];
        let mut this = Self {
            focus_handle: cx.focus_handle(),
            search,
            query: String::new(),
            recording: None,
            user: UserKeymap::default(),
            error: None,
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        this.reload_user(cx);
        this
    }

    fn reload_user(&mut self, cx: &App) {
        match read_keymap(cx).and_then(|text| UserKeymap::parse(&text)) {
            Ok(user) => self.user = user,
            Err(error) => self.error = Some(error),
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        let search = self.search.clone();
        search.update(cx, |s, cx| s.focus(window, cx));
    }

    #[cfg(test)]
    pub fn set_query(&mut self, query: &str, cx: &mut Context<Self>) {
        self.query = query.to_string();
        let text = query.to_string();
        self.search.update(cx, |s, cx| s.set_text(text, cx));
        cx.notify();
    }

    #[cfg(test)]
    pub fn recording(&self) -> Option<&Recording> {
        self.recording.as_ref()
    }

    #[cfg(test)]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// The table's rows matching the search.
    pub fn rows(&self, cx: &App) -> Vec<ShortcutRow> {
        let settings = crate::settings::current(cx);
        shortcut_rows(&settings.commands, &self.user, MAC)
            .into_iter()
            .filter(|row| row.matches(&self.query, MAC))
            .collect()
    }

    pub fn start_recording(
        &mut self,
        command: &str,
        replace: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.recording = Some(Recording {
            command: command.to_string(),
            replace,
            strokes: Vec::new(),
        });
        self.error = None;
        cx.notify();
    }

    pub fn cancel_recording(&mut self, cx: &mut Context<Self>) {
        self.recording = None;
        cx.notify();
    }

    /// A key pressed in this window. True when the page used it.
    fn on_keystroke(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(recording) = self.recording.as_mut() else {
            return false;
        };
        let m = keystroke.modifiers;
        let plain = !(m.control || m.alt || m.shift || m.platform || m.function);
        match keystroke.key.as_str() {
            "escape" if plain => {
                self.cancel_recording(cx);
                return true;
            }
            "enter" if plain && !recording.strokes.is_empty() => {
                self.save_recording(cx);
                return true;
            }
            _ => {}
        }
        if let Some(stroke) = keystroke_text(
            m.control,
            m.alt,
            m.shift,
            m.platform,
            m.function,
            &keystroke.key,
        ) {
            if recording.strokes.len() >= 2 {
                recording.strokes.clear();
            }
            recording.strokes.push(stroke);
            cx.notify();
        }
        true
    }

    /// Writes the recorded keys.
    pub fn save_recording(&mut self, cx: &mut Context<Self>) {
        let Some(recording) = self.recording.take() else {
            return;
        };
        if recording.strokes.is_empty() {
            cx.notify();
            return;
        }
        let keys = recording.keys();
        let commands = crate::settings::current(cx).commands.clone();
        self.edit(cx, |source| {
            rebind(
                source,
                &commands,
                MAC,
                &recording.command,
                recording.replace.as_deref(),
                &keys,
            )
        });
    }

    pub fn remove_binding(&mut self, command: &str, keys: &str, cx: &mut Context<Self>) {
        let commands = crate::settings::current(cx).commands.clone();
        self.edit(cx, |source| unbind(source, &commands, MAC, command, keys));
    }

    pub fn reset_command(&mut self, command: &str, cx: &mut Context<Self>) {
        let commands = crate::settings::current(cx).commands.clone();
        self.edit(cx, |source| reset(source, &commands, MAC, command));
    }

    /// Rewrites `keymap.toml` with `change`, then asks for a reload.
    fn edit(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&str) -> Result<String, String>,
    ) {
        let result = read_keymap(cx).and_then(|source| {
            let next = change(&source)?;
            let path = crate::settings::current(cx)
                .files
                .as_ref()
                .map(|f| f.keymap.clone())
                .ok_or("No home folder")?;
            std::fs::write(&path, &next).map_err(|e| format!("{}: {e}", path.display()))?;
            UserKeymap::parse(&next)
        });
        match result {
            Ok(user) => {
                self.user = user;
                self.error = None;
                cx.emit(KeymapPageEvent::Changed);
            }
            Err(error) => self.error = Some(error),
        }
        cx.notify();
    }

    fn keymap(cx: &App) -> &Keymap {
        &crate::settings::current(cx).keymap
    }

    fn recording_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let recording = self.recording.as_ref()?;
        let colors = cx.theme().colors().clone();
        let keys = recording.keys();
        let scope = crate::settings::current(cx)
            .commands
            .iter()
            .find(|c| c.name == recording.command)
            .map_or(Scope::Workspace, |c| c.scope);
        let others: Vec<String> = if keys.is_empty() {
            Vec::new()
        } else {
            conflicts(Self::keymap(cx), &keys, scope, &recording.command)
                .into_iter()
                .map(title_for)
                .collect()
        };
        let pressed = if keys.is_empty() {
            "Press the keys…".to_string()
        } else {
            display_keys(&keys, MAC)
        };
        Some(
            v_flex()
                .flex_none()
                .mx_3()
                .mb_2()
                .p_2()
                .gap_1()
                .rounded_md()
                .border_1()
                .border_color(colors.border_focused)
                .bg(colors.element_background)
                .debug_selector(|| "keymap-recording".into())
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Label::new(format!("Keys for {}", title_for(&recording.command)))
                                .size(LabelSize::Small),
                        )
                        .child(div().flex_1())
                        .child(
                            Button::new("keymap-record-cancel", "Cancel")
                                .on_click(cx.listener(|this, _, _, cx| this.cancel_recording(cx))),
                        )
                        .child(
                            Button::new("keymap-record-save", "Save")
                                .style(ButtonStyle::Filled)
                                .disabled(keys.is_empty())
                                .on_click(cx.listener(|this, _, _, cx| this.save_recording(cx))),
                        ),
                )
                .child(
                    Label::new(pressed)
                        .size(LabelSize::Large)
                        .weight(gpui::FontWeight::SEMIBOLD),
                )
                .child(
                    Label::new("Enter saves, Escape cancels. A second key makes a chord (⌘K ⌘C).")
                        .size(LabelSize::XSmall)
                        .color(Color::Muted),
                )
                .when(!others.is_empty(), |d| {
                    d.child(
                        h_flex()
                            .gap_1()
                            .child(
                                Icon::new(IconName::Warning)
                                    .size(IconSize::XSmall)
                                    .color(Color::Warning),
                            )
                            .child(
                                Label::new(format!("Also bound to {}", others.join(", ")))
                                    .size(LabelSize::Small)
                                    .color(Color::Warning),
                            ),
                    )
                })
                .into_any_element(),
        )
    }

    fn render_row(&self, index: usize, row: ShortcutRow, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors().clone();
        let keymap = Self::keymap(cx);
        // Highlighted: the commands on the keys being recorded.
        let clashing = self.recording.as_ref().is_some_and(|r| {
            !r.strokes.is_empty()
                && r.command != row.command
                && keymap
                    .bindings
                    .iter()
                    .any(|b| b.command == row.command && b.keys == r.keys())
        });
        let recording_here = self
            .recording
            .as_ref()
            .is_some_and(|r| r.command == row.command);
        let mut keys = h_flex().gap_1().flex_wrap();
        for (k, (binding, source)) in row.keys.iter().enumerate() {
            let others: Vec<String> = conflicts(keymap, binding, row.scope, &row.command)
                .into_iter()
                .map(title_for)
                .collect();
            let command = row.command.clone();
            let replace = binding.clone();
            let remove_command = row.command.clone();
            let remove_keys = binding.clone();
            let tip = if others.is_empty() {
                format!("{} binding; click to change", source.label())
            } else {
                format!("Also bound to {}", others.join(", "))
            };
            keys = keys.child(
                h_flex()
                    .id(("keymap-key", index * 16 + k))
                    .gap_0p5()
                    .pl_1p5()
                    .pr_0p5()
                    .rounded_sm()
                    .border_1()
                    .border_color(if others.is_empty() {
                        colors.border_variant
                    } else {
                        colors.border_focused
                    })
                    .when(!others.is_empty(), |d| d.bg(colors.element_selected))
                    .cursor_pointer()
                    .tooltip(Tooltip::text(tip))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.start_recording(&command, Some(replace.clone()), cx)
                    }))
                    .when(!others.is_empty(), |d| {
                        d.child(
                            Icon::new(IconName::Warning)
                                .size(IconSize::XSmall)
                                .color(Color::Warning),
                        )
                    })
                    .child(
                        Label::new(display_keys(binding, MAC))
                            .size(LabelSize::Small)
                            .color(if *source == BindingSource::User {
                                Color::Accent
                            } else {
                                Color::Default
                            }),
                    )
                    .child(
                        IconButton::new(("keymap-remove", index * 16 + k), IconName::Close)
                            .icon_size(IconSize::XSmall)
                            .tooltip(Tooltip::text("Remove this binding"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.remove_binding(&remove_command, &remove_keys, cx)
                            })),
                    ),
            );
        }
        let source = if row.keys.iter().any(|(_, s)| *s == BindingSource::User) || row.customized {
            "User"
        } else if row.keys.is_empty() {
            ""
        } else {
            "Default"
        };
        let add_command = row.command.clone();
        let reset_command = row.command.clone();
        let name = row.command.clone();
        h_flex()
            .id(("keymap-row", index))
            .debug_selector(move || format!("keymap-row-{name}"))
            .px_3()
            .py_1()
            .gap_2()
            .border_b_1()
            .border_color(colors.border_variant)
            .when(clashing, |d| d.bg(colors.element_selected))
            .when(recording_here, |d| d.bg(colors.element_hover))
            .hover(|s| s.bg(colors.element_hover))
            .child(
                v_flex()
                    .w(px(300.))
                    .flex_none()
                    .min_w_0()
                    .child(
                        Label::new(row.title.clone())
                            .size(LabelSize::Small)
                            .truncate(),
                    )
                    .child(
                        Label::new(row.command.clone())
                            .size(LabelSize::XSmall)
                            .color(Color::Muted)
                            .truncate(),
                    ),
            )
            .child(div().flex_1().min_w_0().child(keys))
            .child(
                div().w(px(64.)).flex_none().child(
                    Label::new(source)
                        .size(LabelSize::XSmall)
                        .color(if source == "User" {
                            Color::Accent
                        } else {
                            Color::Muted
                        }),
                ),
            )
            .child(
                div().w(px(72.)).flex_none().child(
                    Label::new(scope_label(row.scope))
                        .size(LabelSize::XSmall)
                        .color(Color::Muted),
                ),
            )
            .child(
                h_flex()
                    .w(px(48.))
                    .flex_none()
                    .justify_end()
                    .child(
                        IconButton::new(("keymap-add", index), IconName::Plus)
                            .icon_size(IconSize::Small)
                            .tooltip(Tooltip::text("Add a binding"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.start_recording(&add_command, None, cx)
                            })),
                    )
                    .when(row.customized, |d| {
                        d.child(
                            IconButton::new(("keymap-reset", index), IconName::Undo)
                                .icon_size(IconSize::Small)
                                .tooltip(Tooltip::text("Reset to the default keys"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.reset_command(&reset_command, cx)
                                })),
                        )
                    }),
            )
            .into_any_element()
    }
}

impl Focusable for KeymapPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for KeymapPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors().clone();
        let rows = self.rows(cx);
        let count = rows.len();
        let elements: Vec<AnyElement> = rows
            .into_iter()
            .enumerate()
            .map(|(i, row)| self.render_row(i, row, cx))
            .collect();
        v_flex()
            .id("keymap-page")
            .track_focus(&self.focus_handle)
            .key_context("FerrumKeymapPage")
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && this.recording.is_none() {
                    cx.emit(KeymapPageEvent::Close);
                }
            }))
            .on_action(cx.listener(|this, _: &ferrum_ui::menu::Cancel, _, cx| {
                if this.recording.is_none() {
                    cx.emit(KeymapPageEvent::Close);
                }
            }))
            .size_full()
            .child(
                h_flex()
                    .flex_none()
                    .px_3()
                    .pt_3()
                    .pb_2()
                    .gap_2()
                    .child(
                        Icon::new(IconName::Key)
                            .size(IconSize::Small)
                            .color(Color::Accent),
                    )
                    .child(
                        Label::new("Keyboard Shortcuts")
                            .size(LabelSize::Large)
                            .weight(gpui::FontWeight::SEMIBOLD),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("keymap-open-file", "Open Keymap File").on_click(
                            |_, window, cx| {
                                window.dispatch_action(
                                    Box::new(crate::actions::run("application:open-keymap-file")),
                                    cx,
                                )
                            },
                        ),
                    )
                    .child(
                        IconButton::new("keymap-close", IconName::Close)
                            .tooltip(Tooltip::text("Close (Escape)"))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(KeymapPageEvent::Close))),
                    ),
            )
            .child(div().flex_none().px_3().pb_2().child(self.search.clone()))
            .children(self.recording_banner(cx))
            .when_some(self.error.clone(), |d, error| {
                d.child(
                    div()
                        .px_3()
                        .pb_2()
                        .child(Label::new(error).size(LabelSize::Small).color(Color::Error)),
                )
            })
            .child(
                h_flex()
                    .flex_none()
                    .px_3()
                    .py_1()
                    .gap_2()
                    .border_b_1()
                    .border_color(colors.border)
                    .child(header("Command").w(px(300.)).flex_none())
                    .child(header(&format!("Keys ({count} commands)")).flex_1())
                    .child(header("Source").w(px(64.)).flex_none())
                    .child(header("When").w(px(72.)).flex_none())
                    .child(div().w(px(48.)).flex_none()),
            )
            .child(
                div()
                    .id("keymap-rows")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(elements),
            )
    }
}

fn header(text: &str) -> Div {
    div().child(
        Label::new(text.to_string())
            .size(LabelSize::XSmall)
            .color(Color::Muted),
    )
}
