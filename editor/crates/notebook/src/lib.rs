//! FerrumIDE notebooks without a window or a kernel: the nbformat v4 model
//! (`.ipynb`) that writes back byte for byte what it read, cell outputs and
//! how they are shown and updated, and the `# %%` percent script format.
//! No GPUI and no I/O; the kernel side is `ferrumeditor-jupyter`.

pub mod area;
mod fields;
pub mod html;
pub mod json;
pub mod multiline;
pub mod nbformat;
pub mod output;
pub mod percent;

pub use area::{OutputArea, fix_stream_text};
pub use json::{Json, Object, Style};
pub use multiline::MultilineString;
pub use nbformat::{Cell, CellType, Notebook, NotebookError};
pub use output::{MIME_PRIORITY, MimeBundle, Output, OutputKind, Rich};
pub use percent::{PercentCell, PercentScript};
