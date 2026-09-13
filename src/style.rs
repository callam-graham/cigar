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

/// A text style: foreground/background color plus attribute flags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub fg: Option<Color>,
    pub bg: Option<Color>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub dim: bool,
}

impl Style {
    pub fn fg(mut self, color: Color) -> Self {
        self.fg = Some(color);
        self
    }

    pub fn bg(mut self, color: Color) -> Self {
        self.bg = Some(color);
        self
    }
}

/// A run of text sharing one style, the building block of a [`StyledLine`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StyledSpan {
    pub text: String,
    pub style: Style,
}

impl StyledSpan {
    pub fn styled(text: impl Into<String>, style: Style) -> Self {
        Self {
            text: text.into(),
            style,
        }
    }

    pub fn raw(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            style: Style::default(),
        }
    }
}

/// One line of styled text, independent of any rendering library.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StyledLine {
    pub spans: Vec<StyledSpan>,
}

impl StyledLine {
    pub fn raw(text: impl Into<String>) -> Self {
        Self {
            spans: vec![StyledSpan::raw(text)],
        }
    }
}

impl From<String> for StyledLine {
    fn from(text: String) -> Self {
        StyledLine::raw(text)
    }
}

impl From<&str> for StyledLine {
    fn from(text: &str) -> Self {
        StyledLine::raw(text.to_string())
    }
}
