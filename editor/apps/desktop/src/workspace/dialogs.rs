//! Modal dialogs (new file / folder, rename, about; the rename preview is
//! in `edit_preview`) and the tree view's file operations, including Move
//! to Trash.

use std::path::{Path, PathBuf};

use ferrum_ui::components::{Button, ButtonCommon, ButtonStyle, Clickable};
use ferrum_ui::prelude::*;
use ferrum_ui::{Modal, TextInput, TextInputEvent};
use ferrumeditor_core::file_tree::{create_dir_with, create_file_with, rename_with};
use gpui::PromptLevel;

use super::Workspace;
use crate::tree_view::TreeEvent;

pub enum DialogKind {
    NewFile,
    NewFolder,
    Rename(PathBuf),
    /// A profile's name (see `profiles`).
    Profile(super::profiles::ProfileDialog),
    /// The folder to open on a connected remote host (see `remote`).
    RemoteFolder,
    /// A port to forward from a remote host (see `remote`).
    ForwardPort,
}

pub enum Dialog {
    Input {
        kind: DialogKind,
        input: Entity<TextInput>,
        _subscription: Subscription,
    },
    About,
    /// A rename's changes, waiting for Apply / Cancel.
    EditPreview(Box<super::edit_preview::EditPreview>),
    /// A breakpoint's condition, hit count and log message.
    Breakpoint(Box<super::breakpoint_edit::BreakpointEditor>),
    /// Which VS Code-like editor to import from (also the first-run offer).
    ImportVsCode {
        sources: Vec<ferrumeditor_core::vscode_import::Source>,
        first_run: bool,
    },
    /// An ssh prompt (host key, password, passphrase; see `remote`).
    Askpass(Box<super::remote::AskpassDialog>),
}

impl Workspace {
    pub(super) fn on_tree_event(
        &mut self,
        _: &Entity<crate::tree_view::TreeView>,
        event: &TreeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TreeEvent::Open(path) => {
                self.open_file(path, window, cx);
            }
            TreeEvent::NewFile { dir } => {
                self.open_input_dialog(DialogKind::NewFile, dir, window, cx)
            }
            TreeEvent::NewFolder { dir } => {
                self.open_input_dialog(DialogKind::NewFolder, dir, window, cx)
            }
            TreeEvent::Rename(path) => {
                self.open_input_dialog(DialogKind::Rename(path.clone()), path, window, cx)
            }
            TreeEvent::Delete(path) => self.trash(path.clone(), window, cx),
            TreeEvent::Move { from, to_dir } => {
                self.move_tree_entry(from.clone(), to_dir.clone(), window, cx)
            }
            TreeEvent::RevealInFinder(path) => {
                if self.local_only("Reveal in Finder", cx) {
                    cx.reveal_path(path)
                }
            }
            TreeEvent::CompareWithActive(path) => {
                self.compare_active_with(path.clone(), window, cx)
            }
            TreeEvent::RemoveRoot(path) => self.remove_root(path, window, cx),
        }
    }

    pub(super) fn open_input_dialog(
        &mut self,
        kind: DialogKind,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let initial = match &kind {
            DialogKind::Rename(_) | DialogKind::RemoteFolder | DialogKind::ForwardPort => {
                path.to_string_lossy().to_string()
            }
            _ => format!("{}/", path.to_string_lossy().trim_end_matches('/')),
        };
        let input = cx.new(|cx| TextInput::new(window, cx).with_text(initial.clone()));
        input.update(cx, |input, cx| {
            if let DialogKind::Rename(_) = &kind {
                // Select the file name without its extension, like Finder.
                let name_start = initial.rfind('/').map_or(0, |i| i + 1);
                let name_end = initial[name_start..]
                    .rfind('.')
                    .filter(|i| *i > 0)
                    .map_or(initial.len(), |i| name_start + i);
                input.select_range(name_start..name_end, cx);
            }
            input.focus(window, cx);
        });
        let subscription =
            cx.subscribe_in(&input, window, |this: &mut Self, _, event, window, cx| {
                if *event == TextInputEvent::Submit {
                    this.submit_dialog(window, cx);
                }
            });
        self.dialog = Some(Dialog::Input {
            kind,
            input,
            _subscription: subscription,
        });
        cx.notify();
    }

    pub(super) fn show_about(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.dialog = Some(Dialog::About);
        cx.notify();
    }

    fn close_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(
            self.dialog,
            Some(Dialog::Input {
                kind: DialogKind::RemoteFolder,
                ..
            })
        ) {
            self.drop_pending_remote();
        }
        // An ssh prompt closed without an answer refuses it (its reply
        // channel is dropped with it).
        self.dialog = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    pub(super) fn submit_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dialog::Input { kind, input, .. }) = &self.dialog else {
            return;
        };
        if matches!(kind, DialogKind::ForwardPort) {
            let text = input.read(cx).text().to_string();
            self.submit_forward_port(&text, window, cx);
            cx.notify();
            return;
        }
        if matches!(kind, DialogKind::RemoteFolder) {
            let path = input.read(cx).text().to_string();
            self.submit_remote_folder(&path, window, cx);
            cx.notify();
            return;
        }
        if matches!(kind, DialogKind::Profile(_)) {
            let name = input.read(cx).text().trim().to_string();
            // Taken out while it runs; put back when the name is refused.
            let Some(Dialog::Input {
                kind: DialogKind::Profile(profile),
                input,
                _subscription,
            }) = self.dialog.take()
            else {
                return;
            };
            if !self.submit_profile_dialog(&profile, &name, window, cx) && self.dialog.is_none() {
                self.dialog = Some(Dialog::Input {
                    kind: DialogKind::Profile(profile),
                    input,
                    _subscription,
                });
            }
            cx.notify();
            return;
        }
        let target = PathBuf::from(input.read(cx).text().trim());
        let host = self.host.clone();
        let result = match kind {
            DialogKind::NewFile => {
                create_file_with(host.fs(), &target).map(|()| Some(target.clone()))
            }
            DialogKind::NewFolder => create_dir_with(host.fs(), &target).map(|()| None),
            DialogKind::Rename(from) => {
                let from = from.clone();
                rename_with(host.fs(), &from, &target).map(|()| {
                    self.retarget_editors(&from, &target, cx);
                    None
                })
            }
            DialogKind::Profile(_) | DialogKind::RemoteFolder | DialogKind::ForwardPort => return,
        };
        match result {
            Ok(open) => {
                self.dialog = None;
                if let Some(tree) = self.tree.clone() {
                    tree.update(cx, |tree, cx| {
                        tree.refresh(cx);
                        tree.reveal(&target, cx);
                    });
                }
                self.file_list = None;
                match open {
                    Some(path) => {
                        self.open_file(&path, window, cx);
                    }
                    None => self.focus_active(window, cx),
                }
            }
            Err(error) => self.error(format!("{}: {error}", target.display()), cx),
        }
        cx.notify();
    }

    /// Points open editors at a renamed file (or files inside a renamed folder).
    pub(super) fn retarget_editors(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        for editor in self.all_editors() {
            editor.update(cx, |editor, cx| {
                let Some(path) = editor.path.clone() else {
                    return;
                };
                if let Ok(rest) = path.strip_prefix(from) {
                    editor.path = Some(if rest.as_os_str().is_empty() {
                        to.to_path_buf()
                    } else {
                        to.join(rest)
                    });
                    editor.refresh_disk_stamp();
                    cx.notify();
                }
            });
        }
    }

    fn trash(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("Move “{name}” to the Trash?"),
            Some("Open tabs for it will be closed."),
            &["Move to Trash", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            this.update_in(cx, |this, window, cx| {
                if let Err(error) = this.host.fs().trash(&path) {
                    this.error(format!("Could not move to Trash: {error}"), cx);
                    return;
                }
                for p in 0..this.panes.len() {
                    let doomed: Vec<usize> = this.panes[p]
                        .items
                        .iter()
                        .enumerate()
                        .filter(|(_, item)| item.path(cx).is_some_and(|f| f.starts_with(&path)))
                        .map(|(i, _)| i)
                        .collect();
                    for i in doomed.into_iter().rev() {
                        this.remove_item(p, i, window, cx);
                    }
                }
                if let Some(tree) = this.tree.clone() {
                    tree.update(cx, |tree, cx| tree.refresh(cx));
                }
                this.file_list = None;
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn render_dialog(
        &mut self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let dismiss = cx.listener(|this, _, window, cx| this.close_dialog(window, cx));
        match self.dialog.as_ref()? {
            Dialog::Input { kind, input, .. } => {
                let (title, action) = match kind {
                    DialogKind::NewFile => ("New File", "Create"),
                    DialogKind::NewFolder => ("New Folder", "Create"),
                    DialogKind::Rename(_) => ("Rename", "Rename"),
                    DialogKind::Profile(profile) => (profile.title(), profile.action()),
                    DialogKind::RemoteFolder => ("Open Remote Folder", "Open"),
                    DialogKind::ForwardPort => ("Forward a Port (3000 or host:5432)", "Forward"),
                };
                Some(
                    Modal::new(title)
                        .width(px(560.))
                        .on_dismiss(dismiss)
                        .child(div().on_action(cx.listener(|this, _: &ferrum_ui::menu::Cancel, window, cx| this.close_dialog(window, cx))).child(input.clone()))
                        .footer(Button::new("dialog-cancel", "Cancel").on_click(cx.listener(|this, _, window, cx| this.close_dialog(window, cx))))
                        .footer(
                            Button::new("dialog-ok", action)
                                .style(ButtonStyle::Filled)
                                .on_click(cx.listener(|this, _, window, cx| this.submit_dialog(window, cx))),
                        )
                        .into_any_element(),
                )
            }
            Dialog::EditPreview(preview) => Some(self.render_edit_preview(preview, cx)),
            Dialog::Askpass(dialog) => Some(self.render_askpass(dialog, cx)),
            Dialog::Breakpoint(editor) => Some(self.render_breakpoint_editor(editor, cx)),
            Dialog::ImportVsCode { sources, first_run } => {
                Some(self.render_import_dialog(sources, *first_run, cx))
            }
            Dialog::About => Some(
                Modal::new("FerrumIDE")
                    .on_dismiss(dismiss)
                    .dismiss_on_backdrop(true)
                    .child(Label::new(format!("Version {}", crate::VERSION)))
                    .child(Label::new("A small, hackable text editor written in Rust on GPUI.").color(Color::Muted))
                    .child(
                        Label::new("Settings, keymap, theme and snippets live in ~/.ferrum/editor/ and apply as you save.")
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    )
                    .into_any_element(),
            ),
        }
    }
}
