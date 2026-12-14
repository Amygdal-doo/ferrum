//! Write FerrumIDE extensions in Rust.
//!
//! An extension is a WebAssembly component of the `ferrum:extension@0.1.0`
//! world (`editor/crates/extension-host/wit/extension.wit`). Implement
//! [`Extension`] and export it:
//!
//! ```ignore
//! use ferrumeditor_extension_api::{Extension, export_extension, ui, worktree};
//!
//! struct Hello;
//!
//! impl Extension for Hello {
//!     fn init() -> Result<(), String> {
//!         Ok(())
//!     }
//!     fn language_server_command(_: String, _: String) -> Result<(String, Vec<String>), String> {
//!         Err("no language servers".into())
//!     }
//!     fn run_command(name: String, _: Vec<String>) -> Result<String, String> {
//!         let readme = worktree::read_file("README.md")?;
//!         ui::notify(&format!("{name}: README has {} lines", readme.lines().count()));
//!         Ok("done".into())
//!     }
//!     fn run_slash_command(_: String, args: String) -> Result<String, String> {
//!         Ok(args)
//!     }
//! }
//!
//! export_extension!(Hello);
//! ```
//!
//! Build it with `cargo build --release --target wasm32-wasip2` (crate type
//! `cdylib`) and name the `.wasm` in `extension.toml` (`wasm = "…"`), with
//! the capabilities its imports need.
//!
//! Inside the sandbox the project is at [`WORKTREE`] and the extension's
//! own writable folder at [`WORK`], for `std::fs`; there are no sockets.

#[doc(hidden)]
#[allow(unsafe_code, clippy::all)]
pub mod bindings {
    wit_bindgen::generate!({
        path: "../extension-host/wit",
        world: "extension",
        pub_export_macro: true,
        export_macro_name: "export_bindings",
        default_bindings_module: "ferrumeditor_extension_api::bindings",
    });
}

pub use bindings::Guest as Extension;
pub use bindings::ferrum::extension::{http, process, ui, worktree};

/// The project, read-only unless the user granted `worktree:write`.
pub const WORKTREE: &str = "/worktree";
/// The extension's own folder, always writable.
pub const WORK: &str = "/work";

/// Exports `$t`, an [`Extension`], as the component's implementation.
#[macro_export]
macro_rules! export_extension {
    ($t:ident) => {
        $crate::bindings::export_bindings!($t with_types_in $crate::bindings);
    };
}
