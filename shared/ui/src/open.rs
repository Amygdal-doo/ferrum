//! Files, folders and links the system asks an app to open, delivered to
//! the app as [`Opened`] items on the main thread, whether it was cold-
//! launched with them or already running: Finder's Open With and
//! double-clicks, drops on the Dock icon, `ssh://` links (GPUI's
//! `on_open_urls`), and on Linux / Windows the `%U` / `%1` arguments of
//! the `.desktop` entry or registry verb ([`AppConfig::open_args`]).
//! Register with [`AppConfig::on_open`]; see `ferrum_defaults::open` for
//! what each app does with them.

use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use std::cell::RefCell;
use std::rc::Rc;

use gpui::{AnyWindowHandle, App, Context, Entity, WeakEntity, Window};

pub use ferrum_defaults::open::Opened;

use crate::AppConfig;

/// Handles what the system asks the running app to open.
pub type OpenHandler = Box<dyn FnMut(Vec<Opened>, &mut App)>;

impl AppConfig {
    /// Calls `handler` with the files, folders and links the system asks
    /// the app to open, at launch and while it runs.
    pub fn on_open(mut self, handler: impl FnMut(Vec<Opened>, &mut App) + 'static) -> Self {
        self.open_handler = Some(Box::new(handler));
        self
    }

    /// Also passes the paths and URLs on the command line to
    /// [`AppConfig::on_open`] (for apps that don't read their arguments
    /// themselves): how Linux and Windows hand over a double-clicked file.
    pub fn open_args(mut self) -> Self {
        self.open_args = true;
        self
    }
}

/// The channel between the platform callbacks and the app's handler.
pub(crate) struct OpenChannel {
    pub(crate) sender: UnboundedSender<Vec<Opened>>,
    receiver: UnboundedReceiver<Vec<Opened>>,
}

impl OpenChannel {
    pub(crate) fn new(open_args: bool) -> Self {
        let (sender, receiver) = unbounded();
        if open_args {
            let args: Vec<String> = std::env::args().skip(1).collect();
            let items = ferrum_defaults::open::parse_all(&args);
            if !items.is_empty() {
                sender.unbounded_send(items).ok();
            }
        }
        Self { sender, receiver }
    }

    /// Delivers everything sent so far and later to `handler`.
    pub(crate) fn serve(self, mut handler: OpenHandler, cx: &mut App) {
        let mut receiver = self.receiver;
        cx.spawn(async move |cx| {
            while let Some(items) = receiver.next().await {
                cx.update(|cx| handler(items, cx));
            }
        })
        .detach();
    }
}

/// The app's main view, for an [`AppConfig::on_open`] handler: set it in
/// `ferrum_ui::run`'s build closure, use it in the handler.
pub struct ViewSlot<V>(Rc<RefCell<Option<Slotted<V>>>>);

/// The view and the window it is in.
type Slotted<V> = (WeakEntity<V>, AnyWindowHandle);

impl<V> Clone for ViewSlot<V> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<V> Default for ViewSlot<V> {
    fn default() -> Self {
        Self(Rc::default())
    }
}

impl<V: 'static> ViewSlot<V> {
    pub fn set(&self, view: &Entity<V>, window: &Window) {
        *self.0.borrow_mut() = Some((view.downgrade(), window.window_handle()));
    }

    /// Runs `f` on the view in its window (nothing before [`Self::set`] or
    /// after the window closed), and brings the app forward.
    pub fn update(&self, cx: &mut App, f: impl FnOnce(&mut V, &mut Window, &mut Context<V>)) {
        let Some((view, handle)) = self.0.borrow().clone() else {
            return;
        };
        handle
            .update(cx, |_, window, cx| {
                view.update(cx, |view, cx| f(view, window, cx)).ok();
                window.activate_window();
            })
            .ok();
        cx.activate(true);
    }
}

/// The system's URLs (`file://…`, `ssh://…`) as items.
pub(crate) fn from_urls(urls: &[String]) -> Vec<Opened> {
    ferrum_defaults::open::parse_all(urls)
}
