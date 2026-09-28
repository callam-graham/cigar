//! GUI-only conversion of shared presentation settings to pixel geometry/colors.
use cigar_core::{app::LineNumberMode, style::Color as CoreColor};
use iced::{Color, Rectangle};

pub const DEFAULT_FONT_SIZE: f32 = 16.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextMetrics {
    pub font_size: f32,
}

impl Default for TextMetrics {
    fn default() -> Self {
        Self::new(DEFAULT_FONT_SIZE)
    }
}

impl TextMetrics {
    pub fn new(size: f32) -> Self {
        Self {
            font_size: if size.is_finite() {
                size.clamp(10.0, 32.0)
            } else {
                DEFAULT_FONT_SIZE
            },
        }
    }
    pub fn row_height(self) -> f32 {
        self.font_size * 22.0 / 16.0
    }
    // Budgeting only: actual caret and pointer geometry comes from shaping.
    pub fn column_width(self) -> f32 {
        self.font_size * 10.0 / 16.0
    }
}

#[derive(Clone, Copy)]
pub struct Gutters {
    pub mode: f32,
    pub numbers: f32,
    pub git: f32,
}

impl Gutters {
    pub fn new(
        text_mode: bool,
        mode: LineNumberMode,
        line_count: usize,
        git: bool,
        metrics: TextMetrics,
    ) -> Self {
        let numbers = if text_mode && mode != LineNumberMode::None {
            (line_count.max(1).ilog10() + 2) as f32 * metrics.column_width()
        } else {
            0.0
        };
        Self {
            mode: if text_mode { 0.0 } else { 24.0 },
            numbers,
            git: if text_mode && git { 8.0 } else { 0.0 },
        }
    }
    pub fn text_bounds(self, bounds: Rectangle) -> Rectangle {
        let width = (self.mode + self.numbers + self.git).min(bounds.width);
        Rectangle {
            x: bounds.x + width,
            width: (bounds.width - width).max(0.0),
            ..bounds
        }
    }
}

pub fn line_number(mode: LineNumberMode, line: usize, cursor_line: usize) -> Option<usize> {
    match mode {
        LineNumberMode::None => None,
        LineNumberMode::Absolute => Some(line + 1),
        LineNumberMode::Relative => Some(if line == cursor_line {
            line + 1
        } else {
            line.abs_diff(cursor_line)
        }),
    }
}

pub fn color(value: CoreColor, fallback: Color) -> Color {
    use CoreColor::*;
    let index = match value {
        Reset => return fallback,
        Rgb(r, g, b) => return Color::from_rgb8(r, g, b),
        Indexed(index) => index,
        Black => 0,
        Red => 1,
        Green => 2,
        Yellow => 3,
        Blue => 4,
        Magenta => 5,
        Cyan => 6,
        Gray => 7,
        DarkGray => 8,
        LightRed => 9,
        LightGreen => 10,
        LightYellow => 11,
        LightBlue => 12,
        LightMagenta => 13,
        LightCyan => 14,
        White => 15,
    };
    const ANSI: [(u8, u8, u8); 16] = [
        (0, 0, 0),
        (128, 0, 0),
        (0, 128, 0),
        (128, 128, 0),
        (0, 0, 128),
        (128, 0, 128),
        (0, 128, 128),
        (192, 192, 192),
        (128, 128, 128),
        (255, 0, 0),
        (0, 255, 0),
        (255, 255, 0),
        (0, 0, 255),
        (255, 0, 255),
        (0, 255, 255),
        (255, 255, 255),
    ];
    let (r, g, b) = if index < 16 {
        ANSI[index as usize]
    } else if index < 232 {
        let value = index - 16;
        let component = |n: u8| if n == 0 { 0 } else { 55 + n * 40 };
        (
            component(value / 36),
            component(value / 6 % 6),
            component(value % 6),
        )
    } else {
        let v = 8 + (index - 232) * 10;
        (v, v, v)
    };
    Color::from_rgb8(r, g, b)
}

pub fn iced_theme(theme: cigar_core::theme::Theme) -> iced::Theme {
    iced::Theme::custom(
        theme.name.to_string(),
        iced::theme::Palette {
            background: color(theme.ui.editor_bg, Color::BLACK),
            text: color(theme.syntax.variable, Color::WHITE),
            primary: color(theme.ui.selection_bg, Color::from_rgb8(48, 78, 128)),
            success: color(theme.ui.git_added, Color::WHITE),
            warning: color(theme.ui.git_modified, Color::WHITE),
            danger: color(theme.ui.git_removed, Color::WHITE),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gutters_reserve_text_space_and_respect_modes() {
        let metrics = TextMetrics::default();
        let bounds = Rectangle {
            x: 10.0,
            y: 20.0,
            width: 200.0,
            height: 100.0,
        };
        let gutters = Gutters::new(true, LineNumberMode::Absolute, 100, true, metrics);
        let text = gutters.text_bounds(bounds);
        assert_eq!(text.x, 58.0);
        assert_eq!(text.width, 152.0);
        assert_eq!(text.y, bounds.y);
        assert_eq!(
            Gutters::new(false, LineNumberMode::Absolute, 100, true, metrics).text_bounds(bounds),
            Rectangle { x: 34.0, width: 176.0, ..bounds }
        );
        assert_eq!(
            Gutters::new(true, LineNumberMode::None, 100, false, metrics).text_bounds(bounds),
            bounds
        );
        assert_eq!(
            gutters
                .text_bounds(Rectangle {
                    width: 1.0,
                    ..bounds
                })
                .width,
            0.0
        );
        assert_eq!(line_number(LineNumberMode::Relative, 49, 49), Some(50));
        assert_eq!(line_number(LineNumberMode::Relative, 47, 49), Some(2));
        assert_eq!(line_number(LineNumberMode::Absolute, 47, 49), Some(48));
    }

    #[test]
    fn colors_cover_rgb_ansi_cube_grayscale_and_reset() {
        let fallback = Color::from_rgb8(12, 34, 56);
        assert_eq!(color(CoreColor::Reset, fallback), fallback);
        assert_eq!(color(CoreColor::Rgb(12, 34, 56), Color::BLACK), fallback);
        assert_eq!(
            color(CoreColor::Indexed(196), fallback),
            Color::from_rgb8(255, 0, 0)
        );
        assert_eq!(
            color(CoreColor::Indexed(232), fallback),
            Color::from_rgb8(8, 8, 8)
        );
        assert_eq!(
            color(CoreColor::Indexed(255), fallback),
            Color::from_rgb8(238, 238, 238)
        );
        assert_eq!(
            color(CoreColor::LightCyan, fallback),
            color(CoreColor::Indexed(14), fallback)
        );
        for theme in cigar_core::theme::THEMES {
            let palette = iced_theme(*theme).palette();
            assert_eq!(palette.background, color(theme.ui.editor_bg, Color::BLACK));
            assert_eq!(palette.text, color(theme.syntax.variable, Color::WHITE));
        }
    }

    #[test]
    fn zoom_limits_are_finite_and_scale_all_metrics() {
        assert_eq!(TextMetrics::new(f32::NAN), TextMetrics::default());
        assert_eq!(TextMetrics::new(0.0).font_size, 10.0);
        assert_eq!(TextMetrics::new(1000.0).font_size, 32.0);
        let double = TextMetrics::new(32.0);
        assert_eq!(
            double.row_height(),
            TextMetrics::default().row_height() * 2.0
        );
        assert_eq!(
            double.column_width(),
            TextMetrics::default().column_width() * 2.0
        );
    }
}
