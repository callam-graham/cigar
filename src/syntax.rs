use ratatui::style::Style;
use ratatui::text::{Line, Span, Text};
use tree_sitter::{Language, Parser};
use tree_sitter_highlight::{HighlightConfiguration, HighlightEvent, Highlighter};
use unicode_width::UnicodeWidthChar;

use crate::editor::Buffer;
use crate::theme::Theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SemanticRegionKind {
    Function,
    Argument,
    Class,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct HighlightCacheKey {
    buffer_id: usize,
    text_revision: u64,
    language_key: Option<&'static str>,
    theme_name: &'static str,
}

pub struct SyntaxEngine {
    rust_config: Option<HighlightConfiguration>,
    markdown_config: Option<HighlightConfiguration>,
    python_config: Option<HighlightConfiguration>,
    javascript_config: Option<HighlightConfiguration>,
    html_config: Option<HighlightConfiguration>,
    xml_config: Option<HighlightConfiguration>,
    toml_config: Option<HighlightConfiguration>,
    yaml_config: Option<HighlightConfiguration>,
    json_config: Option<HighlightConfiguration>,
    theme: Theme,
    cache_key: Option<HighlightCacheKey>,
    cache_text: Text<'static>,
}

impl SyntaxEngine {
    pub fn new(theme: Theme) -> Self {
        Self {
            rust_config: setup_rust_config(),
            markdown_config: setup_markdown_config(),
            python_config: setup_python_config(),
            javascript_config: setup_javascript_config(),
            html_config: setup_html_config(),
            xml_config: setup_xml_config(),
            toml_config: setup_toml_config(),
            yaml_config: setup_yaml_config(),
            json_config: setup_json_config(),
            theme,
            cache_key: None,
            cache_text: Text::default(),
        }
    }

    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
        self.cache_key = None;
        self.cache_text = Text::default();
    }

    pub fn highlight_buffer(&mut self, buffer: &Buffer, extension: Option<&str>) -> Text<'static> {
        let language_key = language_key(extension);
        let key = HighlightCacheKey {
            buffer_id: buffer.id,
            text_revision: buffer.text_revision,
            language_key,
            theme_name: self.theme.name,
        };

        if self.cache_key.as_ref() == Some(&key) {
            return self.cache_text.clone();
        }

        let source = buffer.text.to_string();
        let highlighted = self.highlight_source(&source, language_key);
        self.cache_key = Some(key);
        self.cache_text = highlighted.clone();
        highlighted
    }

    pub fn semantic_region(
        &self,
        buffer: &Buffer,
        extension: Option<&str>,
        cursor: usize,
        kind: SemanticRegionKind,
    ) -> Option<(usize, usize)> {
        let language = parser_language(extension)?;
        let mut parser = Parser::new();
        parser.set_language(&language).ok()?;
        let source = buffer.text.to_string();
        let tree = parser.parse(&source, None)?;
        let cursor_byte = char_to_byte_idx(&source, cursor);
        let mut node = tree
            .root_node()
            .descendant_for_byte_range(cursor_byte, cursor_byte)?;

        loop {
            if matches_semantic_node(node.kind(), kind) {
                let start = source[..node.start_byte()].chars().count();
                let end = source[..node.end_byte()].chars().count();
                if start < end {
                    return Some((start, end));
                }
            }
            node = node.parent()?;
        }
    }

    fn highlight_source(&self, source: &str, language_key: Option<&str>) -> Text<'static> {
        let config = match language_key {
            Some("rust") => self.rust_config.as_ref(),
            Some("markdown") => self.markdown_config.as_ref(),
            Some("python") => self.python_config.as_ref(),
            Some("javascript") => self.javascript_config.as_ref(),
            Some("html") => self.html_config.as_ref(),
            Some("xml") => self.xml_config.as_ref(),
            Some("toml") => self.toml_config.as_ref(),
            Some("yaml") => self.yaml_config.as_ref(),
            Some("json") => self.json_config.as_ref(),
            _ => None,
        };

        let Some(config) = config else {
            return expand_tabs(Text::from(source.to_string()));
        };

        let mut highlighter = Highlighter::new();
        let Ok(events) = highlighter.highlight(config, source.as_bytes(), None, |_| None) else {
            return expand_tabs(Text::from(source.to_string()));
        };

        let mut style_stack = vec![Style::default()];
        let mut lines: Vec<Line<'static>> = vec![Line::default()];

        for event in events {
            match event {
                Ok(HighlightEvent::HighlightStart(highlight)) => {
                    let capture = capture_name(highlight.0);
                    style_stack.push(capture_style(capture, &self.theme));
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
                Err(_) => return expand_tabs(Text::from(source.to_string())),
            }
        }

        expand_tabs(Text::from(lines))
    }
}

const TAB_WIDTH: usize = 4;

fn expand_tabs(text: Text<'static>) -> Text<'static> {
    let lines = text
        .lines
        .into_iter()
        .map(expand_tabs_in_line)
        .collect::<Vec<_>>();
    Text::from(lines)
}

fn expand_tabs_in_line(line: Line<'static>) -> Line<'static> {
    let mut visual_col = 0usize;
    let spans = line
        .spans
        .into_iter()
        .map(|span| {
            let mut expanded = String::new();
            for ch in span.content.chars() {
                if ch == '\t' {
                    let width = (TAB_WIDTH - (visual_col % TAB_WIDTH)).max(1);
                    expanded.extend(std::iter::repeat_n(' ', width));
                    visual_col += width;
                } else {
                    expanded.push(ch);
                    visual_col += UnicodeWidthChar::width(ch).unwrap_or(0);
                }
            }
            Span::styled(expanded, span.style)
        })
        .collect::<Vec<_>>();
    let mut out = Line::from(spans).style(line.style);
    if let Some(alignment) = line.alignment {
        out = out.alignment(alignment);
    }
    out
}

fn language_key(extension: Option<&str>) -> Option<&'static str> {
    let ext = extension?;
    if ext.eq_ignore_ascii_case("rs") || ext.eq_ignore_ascii_case("rust") {
        return Some("rust");
    }
    if ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown") {
        return Some("markdown");
    }
    if ext.eq_ignore_ascii_case("py") {
        return Some("python");
    }
    if ext.eq_ignore_ascii_case("js")
        || ext.eq_ignore_ascii_case("mjs")
        || ext.eq_ignore_ascii_case("cjs")
        || ext.eq_ignore_ascii_case("jsx")
    {
        return Some("javascript");
    }
    if ext.eq_ignore_ascii_case("html")
        || ext.eq_ignore_ascii_case("htm")
        || ext.eq_ignore_ascii_case("xhtml")
    {
        return Some("html");
    }
    if ext.eq_ignore_ascii_case("xml")
        || ext.eq_ignore_ascii_case("xsd")
        || ext.eq_ignore_ascii_case("svg")
    {
        return Some("xml");
    }
    if ext.eq_ignore_ascii_case("toml") {
        return Some("toml");
    }
    if ext.eq_ignore_ascii_case("yaml") || ext.eq_ignore_ascii_case("yml") {
        return Some("yaml");
    }
    if ext.eq_ignore_ascii_case("json") || ext.eq_ignore_ascii_case("jsonc") {
        return Some("json");
    }
    None
}

fn parser_language(extension: Option<&str>) -> Option<Language> {
    match language_key(extension)? {
        "rust" => Some(tree_sitter_rust::LANGUAGE.into()),
        "python" => Some(tree_sitter_python::LANGUAGE.into()),
        "javascript" => Some(tree_sitter_javascript::LANGUAGE.into()),
        "html" => Some(tree_sitter_html::LANGUAGE.into()),
        "xml" => Some(tree_sitter_xml::LANGUAGE_XML.into()),
        "toml" => Some(tree_sitter_toml_ng::LANGUAGE.into()),
        "yaml" => Some(tree_sitter_yaml::LANGUAGE.into()),
        "json" => Some(tree_sitter_json::LANGUAGE.into()),
        _ => None,
    }
}

fn matches_semantic_node(kind_name: &str, kind: SemanticRegionKind) -> bool {
    match kind {
        SemanticRegionKind::Function => {
            kind_name.contains("function")
                || kind_name.contains("method")
                || kind_name == "function_definition"
                || kind_name == "method_definition"
        }
        SemanticRegionKind::Argument => {
            kind_name.contains("argument")
                || kind_name == "arguments"
                || kind_name == "parameter"
                || kind_name == "parameters"
        }
        SemanticRegionKind::Class => {
            kind_name.contains("class") || kind_name == "struct_item" || kind_name == "impl_item"
        }
    }
}

fn char_to_byte_idx(source: &str, char_idx: usize) -> usize {
    source
        .char_indices()
        .nth(char_idx)
        .map(|(idx, _)| idx)
        .unwrap_or(source.len())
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

fn setup_markdown_config() -> Option<HighlightConfiguration> {
    let lang = tree_sitter_md::LANGUAGE.into();
    let mut config = HighlightConfiguration::new(
        lang,
        "markdown",
        tree_sitter_md::HIGHLIGHT_QUERY_BLOCK,
        tree_sitter_md::INJECTION_QUERY_BLOCK,
        "",
    )
    .ok()?;
    config.configure(HIGHLIGHT_NAMES);
    Some(config)
}

fn setup_python_config() -> Option<HighlightConfiguration> {
    let lang = tree_sitter_python::LANGUAGE.into();
    let mut config =
        HighlightConfiguration::new(lang, "python", tree_sitter_python::HIGHLIGHTS_QUERY, "", "")
            .ok()?;
    config.configure(HIGHLIGHT_NAMES);
    Some(config)
}

fn setup_javascript_config() -> Option<HighlightConfiguration> {
    let lang = tree_sitter_javascript::LANGUAGE.into();
    let mut config = HighlightConfiguration::new(
        lang,
        "javascript",
        tree_sitter_javascript::HIGHLIGHT_QUERY,
        tree_sitter_javascript::INJECTIONS_QUERY,
        tree_sitter_javascript::LOCALS_QUERY,
    )
    .ok()?;
    config.configure(HIGHLIGHT_NAMES);
    Some(config)
}

fn setup_html_config() -> Option<HighlightConfiguration> {
    let lang = tree_sitter_html::LANGUAGE.into();
    let mut config = HighlightConfiguration::new(
        lang,
        "html",
        tree_sitter_html::HIGHLIGHTS_QUERY,
        tree_sitter_html::INJECTIONS_QUERY,
        "",
    )
    .ok()?;
    config.configure(HIGHLIGHT_NAMES);
    Some(config)
}

fn setup_xml_config() -> Option<HighlightConfiguration> {
    let lang = tree_sitter_xml::LANGUAGE_XML.into();
    let mut config =
        HighlightConfiguration::new(lang, "xml", tree_sitter_xml::XML_HIGHLIGHT_QUERY, "", "")
            .ok()?;
    config.configure(HIGHLIGHT_NAMES);
    Some(config)
}

fn setup_toml_config() -> Option<HighlightConfiguration> {
    let lang = tree_sitter_toml_ng::LANGUAGE.into();
    let mut config =
        HighlightConfiguration::new(lang, "toml", tree_sitter_toml_ng::HIGHLIGHTS_QUERY, "", "")
            .ok()?;
    config.configure(HIGHLIGHT_NAMES);
    Some(config)
}

fn setup_yaml_config() -> Option<HighlightConfiguration> {
    let lang = tree_sitter_yaml::LANGUAGE.into();
    let mut config =
        HighlightConfiguration::new(lang, "yaml", tree_sitter_yaml::HIGHLIGHTS_QUERY, "", "")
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
    "boolean",
    "comment",
    "comment.documentation",
    "constant",
    "constant.builtin",
    "constructor",
    "embedded",
    "error",
    "escape",
    "function",
    "function.builtin",
    "function.macro",
    "function.method",
    "keyword",
    "label",
    "markup",
    "markup.heading",
    "markup.link",
    "markup.raw",
    "number",
    "operator",
    "property",
    "punctuation",
    "punctuation.bracket",
    "punctuation.delimiter",
    "punctuation.special",
    "string",
    "string.escape",
    "string.special",
    "string.special.key",
    "string.special.symbol",
    "tag",
    "tag.error",
    "text.emphasis",
    "text.literal",
    "text.reference",
    "text.strong",
    "text.title",
    "text.uri",
    "type",
    "type.builtin",
    "variable",
    "variable.builtin",
    "variable.parameter",
];

fn capture_name(index: usize) -> &'static str {
    HIGHLIGHT_NAMES.get(index).copied().unwrap_or("")
}

fn capture_style(name: &str, theme: &Theme) -> Style {
    if name.starts_with("comment") {
        return Style::default().fg(theme.syntax.comment);
    }
    if name.starts_with("keyword") {
        return Style::default().fg(theme.syntax.keyword);
    }
    if name.starts_with("string") {
        return Style::default().fg(theme.syntax.string);
    }
    if name.starts_with("type") {
        return Style::default().fg(theme.syntax.ty);
    }
    if name.starts_with("function") {
        return Style::default().fg(theme.syntax.function);
    }
    if name.starts_with("constant") {
        return Style::default().fg(theme.syntax.constant);
    }
    if name.starts_with("number") || name.starts_with("boolean") {
        return Style::default().fg(theme.syntax.number);
    }
    if name.starts_with("variable") {
        return Style::default().fg(theme.syntax.variable);
    }
    if name.starts_with("tag") || name.starts_with("attribute") {
        return Style::default().fg(theme.syntax.tag);
    }
    if name.starts_with("markup") || name.starts_with("text.") {
        return Style::default().fg(theme.syntax.markup);
    }
    if name.starts_with("punctuation.special") {
        return Style::default().fg(theme.syntax.punctuation_special);
    }
    Style::default()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use ropey::Rope;

    use super::*;
    use crate::editor::Buffer;
    use crate::theme::default_theme;

    #[test]
    fn language_key_maps_expected_extensions() {
        assert_eq!(language_key(Some("rs")), Some("rust"));
        assert_eq!(language_key(Some("md")), Some("markdown"));
        assert_eq!(language_key(Some("py")), Some("python"));
        assert_eq!(language_key(Some("js")), Some("javascript"));
        assert_eq!(language_key(Some("html")), Some("html"));
        assert_eq!(language_key(Some("xml")), Some("xml"));
        assert_eq!(language_key(Some("toml")), Some("toml"));
        assert_eq!(language_key(Some("yaml")), Some("yaml"));
        assert_eq!(language_key(Some("yml")), Some("yaml"));
        assert_eq!(language_key(Some("jsonc")), Some("json"));
        assert_eq!(language_key(Some("txt")), None);
    }

    #[test]
    fn rust_highlight_produces_styled_spans() {
        let mut syntax = SyntaxEngine::new(default_theme());
        let mut buffer = Buffer::empty_for_path(42, PathBuf::from("sample.rs"));
        buffer.text = Rope::from_str("fn main() { let n = 42; }\n");
        let highlighted = syntax.highlight_buffer(&buffer, Some("rs"));
        assert!(has_non_default_style(&highlighted));
    }

    #[test]
    fn html_highlight_produces_styled_spans() {
        let mut syntax = SyntaxEngine::new(default_theme());
        let mut buffer = Buffer::empty_for_path(43, PathBuf::from("sample.html"));
        buffer.text = Rope::from_str("<h1 class=\"title\">Hello</h1>\n");
        let highlighted = syntax.highlight_buffer(&buffer, Some("html"));
        assert!(has_non_default_style(&highlighted));
    }

    #[test]
    fn javascript_highlight_produces_styled_spans() {
        let mut syntax = SyntaxEngine::new(default_theme());
        let mut buffer = Buffer::empty_for_path(44, PathBuf::from("sample.js"));
        buffer.text = Rope::from_str("function greet(name) { return `hi ${name}`; }\n");
        let highlighted = syntax.highlight_buffer(&buffer, Some("js"));
        assert!(has_non_default_style(&highlighted));
    }

    #[test]
    fn xml_highlight_produces_styled_spans() {
        let mut syntax = SyntaxEngine::new(default_theme());
        let mut buffer = Buffer::empty_for_path(45, PathBuf::from("sample.xml"));
        buffer.text = Rope::from_str("<note><to>User</to></note>\n");
        let highlighted = syntax.highlight_buffer(&buffer, Some("xml"));
        assert!(has_non_default_style(&highlighted));
    }

    #[test]
    fn markdown_highlight_produces_styled_spans() {
        let mut syntax = SyntaxEngine::new(default_theme());
        let mut buffer = Buffer::empty_for_path(46, PathBuf::from("sample.md"));
        buffer.text = Rope::from_str("# Heading\n- item\n");
        let highlighted = syntax.highlight_buffer(&buffer, Some("md"));
        assert!(has_non_default_style(&highlighted));
    }

    #[test]
    fn markdown_highlight_expands_tabs_before_rendering() {
        let mut syntax = SyntaxEngine::new(default_theme());
        let mut buffer = Buffer::empty_for_path(47, PathBuf::from("sample.md"));
        buffer.text = Rope::from_str("\t- item\n");

        let highlighted = syntax.highlight_buffer(&buffer, Some("md"));

        let rendered = highlighted.lines[0]
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<String>();
        assert_eq!(rendered, "    - item");
    }

    #[test]
    fn plain_text_fallback_expands_tabs_before_rendering() {
        let mut syntax = SyntaxEngine::new(default_theme());
        let mut buffer = Buffer::empty_for_path(48, PathBuf::from("sample.txt"));
        buffer.text = Rope::from_str("a\tb\n");

        let highlighted = syntax.highlight_buffer(&buffer, Some("txt"));

        let rendered = highlighted.lines[0]
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<String>();
        assert_eq!(rendered, "a   b");
    }

    fn has_non_default_style(text: &Text<'_>) -> bool {
        text.lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .any(|span| span.style != Style::default())
    }
}
