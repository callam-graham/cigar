use ratatui::style::Color;

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub name: &'static str,
    pub syntax: SyntaxTheme,
    pub ui: UiTheme,
}

#[derive(Clone, Copy, Debug)]
pub struct SyntaxTheme {
    pub comment: Color,
    pub keyword: Color,
    pub string: Color,
    pub ty: Color,
    pub function: Color,
    pub constant: Color,
    pub number: Color,
    pub variable: Color,
    pub tag: Color,
    pub markup: Color,
    pub punctuation_special: Color,
}

#[derive(Clone, Copy, Debug)]
pub struct UiTheme {
    pub editor_bg: Color,
    pub gutter_current: Color,
    pub gutter_other: Color,
    pub minibuffer_selected_fg: Color,
    pub minibuffer_selected_bg: Color,
    pub minibuffer_annotation: Color,
    pub secondary_cursor_fg: Color,
    pub secondary_cursor_bg: Color,
    pub selection_bg: Color,
    pub jump_hint_fg: Color,
    pub jump_hint_bg: Color,
    pub git_added: Color,
    pub git_modified: Color,
    pub git_removed: Color,
}

pub const THEMES: &[Theme] = &[
    Theme {
        name: "cigar-dark",
        syntax: SyntaxTheme {
            comment: Color::DarkGray,
            keyword: Color::Cyan,
            string: Color::Green,
            ty: Color::Yellow,
            function: Color::Blue,
            constant: Color::Magenta,
            number: Color::Magenta,
            variable: Color::White,
            tag: Color::LightBlue,
            markup: Color::LightCyan,
            punctuation_special: Color::LightYellow,
        },
        ui: UiTheme {
            editor_bg: Color::Rgb(16, 18, 22),
            gutter_current: Color::White,
            gutter_other: Color::DarkGray,
            minibuffer_selected_fg: Color::Black,
            minibuffer_selected_bg: Color::White,
            minibuffer_annotation: Color::DarkGray,
            secondary_cursor_fg: Color::Black,
            secondary_cursor_bg: Color::LightYellow,
            selection_bg: Color::Rgb(48, 78, 128),
            jump_hint_fg: Color::Black,
            jump_hint_bg: Color::Yellow,
            git_added: Color::Green,
            git_modified: Color::Yellow,
            git_removed: Color::Red,
        },
    },
    Theme {
        name: "gruvbox-dark",
        syntax: SyntaxTheme {
            comment: Color::Rgb(146, 131, 116),
            keyword: Color::Rgb(251, 73, 52),
            string: Color::Rgb(184, 187, 38),
            ty: Color::Rgb(250, 189, 47),
            function: Color::Rgb(131, 165, 152),
            constant: Color::Rgb(211, 134, 155),
            number: Color::Rgb(211, 134, 155),
            variable: Color::Rgb(235, 219, 178),
            tag: Color::Rgb(142, 192, 124),
            markup: Color::Rgb(131, 165, 152),
            punctuation_special: Color::Rgb(254, 128, 25),
        },
        ui: UiTheme {
            editor_bg: Color::Rgb(40, 40, 40),
            gutter_current: Color::Rgb(251, 241, 199),
            gutter_other: Color::Rgb(146, 131, 116),
            minibuffer_selected_fg: Color::Rgb(40, 40, 40),
            minibuffer_selected_bg: Color::Rgb(250, 189, 47),
            minibuffer_annotation: Color::Rgb(146, 131, 116),
            secondary_cursor_fg: Color::Rgb(40, 40, 40),
            secondary_cursor_bg: Color::Rgb(184, 187, 38),
            selection_bg: Color::Rgb(69, 133, 136),
            jump_hint_fg: Color::Rgb(40, 40, 40),
            jump_hint_bg: Color::Rgb(254, 128, 25),
            git_added: Color::Rgb(184, 187, 38),
            git_modified: Color::Rgb(250, 189, 47),
            git_removed: Color::Rgb(251, 73, 52),
        },
    },
    Theme {
        name: "nord",
        syntax: SyntaxTheme {
            comment: Color::Rgb(129, 161, 193),
            keyword: Color::Rgb(180, 142, 173),
            string: Color::Rgb(163, 190, 140),
            ty: Color::Rgb(143, 188, 187),
            function: Color::Rgb(136, 192, 208),
            constant: Color::Rgb(191, 97, 106),
            number: Color::Rgb(191, 97, 106),
            variable: Color::Rgb(236, 239, 244),
            tag: Color::Rgb(94, 129, 172),
            markup: Color::Rgb(143, 188, 187),
            punctuation_special: Color::Rgb(235, 203, 139),
        },
        ui: UiTheme {
            editor_bg: Color::Rgb(46, 52, 64),
            gutter_current: Color::Rgb(236, 239, 244),
            gutter_other: Color::Rgb(76, 86, 106),
            minibuffer_selected_fg: Color::Rgb(46, 52, 64),
            minibuffer_selected_bg: Color::Rgb(136, 192, 208),
            minibuffer_annotation: Color::Rgb(129, 161, 193),
            secondary_cursor_fg: Color::Rgb(46, 52, 64),
            secondary_cursor_bg: Color::Rgb(163, 190, 140),
            selection_bg: Color::Rgb(67, 76, 94),
            jump_hint_fg: Color::Rgb(46, 52, 64),
            jump_hint_bg: Color::Rgb(235, 203, 139),
            git_added: Color::Rgb(163, 190, 140),
            git_modified: Color::Rgb(235, 203, 139),
            git_removed: Color::Rgb(191, 97, 106),
        },
    },
];

pub fn default_theme() -> Theme {
    THEMES[1]
}

pub fn find_theme(name: &str) -> Option<Theme> {
    THEMES.iter().copied().find(|theme| theme.name == name)
}
