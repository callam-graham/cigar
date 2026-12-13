//! Shared Cigar editor library and the existing terminal application.
//!
//! Frontends should build on [`editor`] and [`frontend`]. The current terminal
//! frontend remains available through [`app`]; it is intentionally not a
//! daemon and exposes no client/server transport.

pub mod app;
pub mod editor;
pub mod file_io;
pub mod frontend;
pub mod keys;
pub mod lsp;
pub mod style;
pub mod syntax;
pub mod text_metrics;
pub mod theme;
#[cfg(feature = "terminal-frontend")]
pub mod ui;

pub use app::{App, CommandId, CommandSpec, askpass_response};
pub use editor::{Buffer, EditorState, MajorMode};
