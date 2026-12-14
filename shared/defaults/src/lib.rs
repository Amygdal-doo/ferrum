//! Making a Ferrum app the default, the way Ghostty is for terminals:
//!
//! - [`table`] / [`data`]: which files, URL schemes and folder actions each
//!   app opens, in one place;
//! - [`packaging`]: the Info.plist keys, `.desktop` `MimeType=` and Windows
//!   registry entries generated from it (checked in under `packaging/`);
//! - [`handlers`] / [`ops`]: reading and setting the system's defaults
//!   behind a trait (LaunchServices, `xdg-mime`, Windows Settings), and
//!   restoring what a Ferrum app replaced ([`store`]);
//! - [`open`]: what an app does with the files and links it is asked to
//!   open;
//! - [`preferred`]: the terminal and editor Ferrum's own buttons use.
//!
//! No GUI: `ferrum-ui` draws the Settings page and the launcher its view.

mod data;
pub mod handlers;
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod mock;
pub mod open;
pub mod ops;
pub mod packaging;
pub mod preferred;
pub mod store;
pub mod table;
#[cfg(windows)]
pub mod windows;

pub use handlers::{HandlerApp, Handlers, Platform, SetOutcome, Target};
pub use open::Opened;
pub use preferred::{EditorChoice, TerminalChoice};
pub use store::DefaultApps;
pub use table::{Associations, DocType, for_app, for_binary};

#[cfg(test)]
mod tests;
