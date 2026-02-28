use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span, Text};
use tree_sitter_highlight::{HighlightConfiguration, HighlightEvent, Highlighter};

pub struct SyntaxEngine {
    rust_config: Option<HighlightConfiguration>,
    json_config: Option<HighlightConfiguration>,
}

impl SyntaxEngine {
    pub fn new() -> Self {
        Self {
            rust_config: setup_rust_config(),
            json_config: setup_json_config(),
        }
    }

    pub fn highlight(&self, source: &str, extension: Option<&str>) -> Text<'static> {
        let config = match extension {
            Some("rs") => self.rust_config.as_ref(),
            Some("json") => self.json_config.as_ref(),
            _ => None,
        };

        let Some(config) = config else {
            return Text::from(source.to_string());
        };

        let mut highlighter = Highlighter::new();
        let Ok(events) = highlighter.highlight(config, source.as_bytes(), None, |_| None) else {
            return Text::from(source.to_string());
        };

        let mut style_stack = vec![Style::default()];
        let mut lines: Vec<Line<'static>> = vec![Line::default()];

        for event in events {
            match event {
                Ok(HighlightEvent::HighlightStart(highlight)) => {
                    let capture = capture_name(highlight.0);
                    style_stack.push(capture_style(capture));
                }
                Ok(HighlightEvent::HighlightEnd) => {
                    if style_stack.len() > 1 {
                        style_stack.pop();
                    }
                }
                Ok(HighlightEvent::Source { start, end }) => {
                    let style = *style_stack.last().unwrap_or(&Style::default());
                    push_segment(&mut lines, &source[start..end], style);
                }
                Err(_) => return Text::from(source.to_string()),
            }
        }

        Text::from(lines)
    }
}

fn setup_rust_config() -> Option<HighlightConfiguration> {
    let rust_lang = tree_sitter_rust::LANGUAGE.into();
    let mut config = HighlightConfiguration::new(
        rust_lang,
        "rust",
        tree_sitter_rust::HIGHLIGHTS_QUERY,
        tree_sitter_rust::INJECTIONS_QUERY,
        "",
    )
    .ok()?;
    config.configure(HIGHLIGHT_NAMES);
    Some(config)
}

fn setup_json_config() -> Option<HighlightConfiguration> {
    let json_lang = tree_sitter_json::LANGUAGE.into();
    let mut config = HighlightConfiguration::new(
        json_lang,
        "json",
        tree_sitter_json::HIGHLIGHTS_QUERY,
        "",
        "",
    )
    .ok()?;
    config.configure(HIGHLIGHT_NAMES);
    Some(config)
}

fn push_segment(lines: &mut Vec<Line<'static>>, segment: &str, style: Style) {
    let mut parts = segment.split('\n').peekable();
    while let Some(part) = parts.next() {
        if !part.is_empty() {
            let span = Span::styled(part.to_string(), style);
            if let Some(last) = lines.last_mut() {
                last.spans.push(span);
            }
        }
        if parts.peek().is_some() {
            lines.push(Line::default());
        }
    }
}

const HIGHLIGHT_NAMES: &[&str] = &[
    "attribute",
    "comment",
    "constant",
    "constant.builtin",
    "constructor",
    "function",
    "function.builtin",
    "keyword",
    "label",
    "operator",
    "property",
    "punctuation",
    "punctuation.bracket",
    "punctuation.delimiter",
    "string",
    "type",
    "type.builtin",
    "variable",
    "variable.builtin",
];

fn capture_name(index: usize) -> &'static str {
    HIGHLIGHT_NAMES.get(index).copied().unwrap_or("")
}

fn capture_style(name: &str) -> Style {
    if name.starts_with("comment") {
        return Style::default().fg(Color::DarkGray);
    }
    if name.starts_with("keyword") {
        return Style::default().fg(Color::Cyan);
    }
    if name.starts_with("string") {
        return Style::default().fg(Color::Green);
    }
    if name.starts_with("type") {
        return Style::default().fg(Color::Yellow);
    }
    if name.starts_with("function") {
        return Style::default().fg(Color::Blue);
    }
    if name.starts_with("constant") {
        return Style::default().fg(Color::Magenta);
    }
    if name.starts_with("variable") {
        return Style::default().fg(Color::White);
    }
    Style::default()
}
