//! Frontend-neutral color and text-styling types.
//!
//! These mirror `ratatui::style::Color`/`Style` so domain code (themes,
//! syntax highlighting) can describe colors and styled text without
//! depending on a terminal-rendering crate. `ui.rs` converts these into
//! `ratatui` types at the point of drawing.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    Reset,
    Black,
    Red,
    Green,
    Yellow,
    Blue,
    Magenta,
    Cyan,
    Gray,
    DarkGray,
    LightRed,
    LightGreen,
    LightYellow,
    LightBlue,
    LightMagenta,
    LightCyan,
    White,
    Rgb(u8, u8, u8),
    Indexed(u8),
}
