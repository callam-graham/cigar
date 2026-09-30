//! Bounded source-to-display mapping shared by drawing and pointer hit testing.
use cigar_core::Buffer;
use iced::{
    Font, Size,
    advanced::{
        graphics::text::Paragraph,
        text::{self, Paragraph as _},
    },
};
use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete, UnicodeSegmentation};

pub const TAB_SPACES: usize = 4;

pub struct LineLayout {
    pub content: String,
    pub paragraph: Paragraph,
    pub source_start: usize,
    pub source_end: usize,
    // Display byte offsets for each source character boundary. Tabs expand to
    // four spaces and inlay labels occupy layout space, but remain outside the
    // authoritative Rope.
    boundaries: Vec<usize>,
    inlay_ranges: Vec<(usize, usize, usize)>,
    source_ranges: Vec<(usize, usize, usize)>,
    cells: Vec<VisualCell>,
}

// Logical grapheme order, with visual extents from the shaped glyph advances.
// A fallback font may split a grapheme across glyphs; a ligature may cover
// several graphemes. Aggregate the former and divide the latter for hit testing.
struct VisualCell {
    start: usize,
    end: usize,
    left: f32,
    right: f32,
    rtl: bool,
}

impl VisualCell {
    fn leading(&self) -> f32 {
        if self.rtl { self.right } else { self.left }
    }
    fn trailing(&self) -> f32 {
        if self.rtl { self.left } else { self.right }
    }
}

fn visual_cells(content: &str, paragraph: &Paragraph) -> Vec<VisualCell> {
    let mut cells: Vec<_> = content
        .grapheme_indices(true)
        .map(|(start, cluster)| VisualCell {
            start,
            end: start + cluster.len(),
            left: f32::INFINITY,
            right: f32::NEG_INFINITY,
            rtl: false,
        })
        .collect();
    for run in paragraph.buffer().layout_runs() {
        for glyph in run.glyphs {
            let first = cells.partition_point(|cell| cell.end <= glyph.start);
            let end = cells.partition_point(|cell| cell.start < glyph.end);
            let count = end.saturating_sub(first);
            if count == 0 {
                continue;
            }
            for (index, cell) in cells[first..end].iter_mut().enumerate() {
                let visual_index = if glyph.level.is_rtl() {
                    count - index - 1
                } else {
                    index
                };
                let left = glyph.x + glyph.w * visual_index as f32 / count as f32;
                let right = glyph.x + glyph.w * (visual_index + 1) as f32 / count as f32;
                cell.left = cell.left.min(left);
                cell.right = cell.right.max(right);
                cell.rtl = glyph.level.is_rtl();
            }
        }
    }
    // Invisible formatting characters need no paint/hit region.
    cells.retain(|cell| cell.left.is_finite() && cell.right.is_finite());
    cells
}

impl LineLayout {
    pub fn source(
        buffer: &Buffer,
        line_index: usize,
        left: usize,
        count: usize,
    ) -> (usize, String) {
        let line = buffer.text.line(line_index);
        let mut length = line.len_chars();
        while length > 0
            && matches!(
                line.char(length - 1),
                '\r' | '\n' | '\u{0085}' | '\u{2028}' | '\u{2029}'
            )
        {
            length -= 1;
        }
        // Complete bounded lines retain paragraph-wide bidi and grapheme context.
        if line.len_chars() <= crate::viewport::MAX_COLUMNS {
            return (
                buffer.text.line_to_char(line_index),
                line.slice(..length).to_string(),
            );
        }
        let mut start = left.min(length);
        let mut end = start
            .saturating_add(count.min(crate::viewport::MAX_COLUMNS))
            .min(length);
        // Ask for true boundaries using Rope chunks, with a fixed context budget.
        // If a pathological cluster needs more context, omit it rather than
        // splitting it or scanning an arbitrarily long paragraph on the UI thread.
        let boundary = |position: usize| {
            let byte = line.char_to_byte(position);
            let mut cursor = GraphemeCursor::new(byte, line.len_bytes(), true);
            let (chunk, offset, _, _) = line.chunk_at_byte(byte);
            let mut budget = 4096usize;
            loop {
                match cursor.is_boundary(chunk, offset) {
                    Ok(boundary) => return boundary,
                    Err(GraphemeIncomplete::PreContext(end)) if end > 0 => {
                        let (previous, begin, _, _) = line.chunk_at_byte(end - 1);
                        let length = end - begin;
                        if length > budget {
                            return false;
                        }
                        budget -= length;
                        cursor.provide_context(&previous[..length], begin);
                    }
                    _ => return false,
                }
            }
        };
        let start_limit = start.saturating_add(64).min(end);
        while start < start_limit && !boundary(start) {
            start += 1;
        }
        let end_limit = end.saturating_sub(64).max(start);
        while end > end_limit && !boundary(end) {
            end -= 1;
        }
        if !boundary(start) || !boundary(end) || start > end {
            return (buffer.text.line_to_char(line_index) + start, String::new());
        }
        (
            buffer.text.line_to_char(line_index) + start,
            line.slice(start..end).to_string(),
        )
    }

    #[cfg(test)]
    pub fn new(source_start: usize, source: &str) -> Self {
        Self::with_metrics(
            source_start,
            source,
            crate::presentation::TextMetrics::default(),
        )
    }

    #[cfg(test)]
    pub fn with_metrics(
        source_start: usize,
        source: &str,
        metrics: crate::presentation::TextMetrics,
    ) -> Self {
        Self::with_styles(source_start, source, metrics, &[])
    }

    /// Styles use character offsets relative to this bounded source window.
    #[cfg(test)]
    pub fn with_styles(
        source_start: usize,
        source: &str,
        metrics: crate::presentation::TextMetrics,
        styles: &[cigar_core::syntax::SyntaxSpan],
    ) -> Self {
        Self::with_styles_and_inlays(
            source_start,
            source,
            metrics,
            styles,
            &[],
            cigar_core::style::Color::Reset,
        )
    }

    /// Build one shaped paragraph with source-mapped inline hints. Hint labels
    /// take layout width but map hit tests back to their anchored source offset.
    pub fn with_styles_and_inlays(
        source_start: usize,
        source: &str,
        metrics: crate::presentation::TextMetrics,
        styles: &[cigar_core::syntax::SyntaxSpan],
        inlays: &[cigar_core::lsp::InlayHintItem],
        inlay_color: cigar_core::style::Color,
    ) -> Self {
        let source_chars = source.chars().collect::<Vec<_>>();
        let mut content = String::new();
        let mut boundaries = vec![0; source_chars.len() + 1];
        let mut before_inlays = vec![0; source_chars.len() + 1];
        let mut inlay_ranges = Vec::new();
        let mut source_ranges = Vec::with_capacity(source_chars.len());
        let mut sorted_inlays = inlays.iter().collect::<Vec<_>>();
        sorted_inlays.sort_by_key(|hint| hint.col);
        let mut next_inlay = 0;
        for position in 0..=source_chars.len() {
            before_inlays[position] = content.len();
            while let Some(hint) = sorted_inlays.get(next_inlay)
                && hint.col.min(source_chars.len()) == position
            {
                let start = content.len();
                if hint.padding_left {
                    content.push(' ');
                }
                content.push_str(&hint.label);
                if hint.padding_right {
                    content.push(' ');
                }
                let end = content.len();
                if start < end {
                    inlay_ranges.push((start, end, position));
                }
                next_inlay += 1;
            }
            boundaries[position] = content.len();
            if let Some(ch) = source_chars.get(position) {
                let display_start = content.len();
                if *ch == '\t' {
                    content.extend(std::iter::repeat_n(' ', TAB_SPACES));
                } else {
                    content.push(*ch);
                }
                source_ranges.push((
                    display_start,
                    content.len(),
                    position,
                ));
            }
        }

        let mut colored_ranges = Vec::new();
        let inlay_color = if inlay_color == cigar_core::style::Color::Reset {
            None
        } else {
            Some(crate::presentation::color(inlay_color, iced::Color::WHITE))
        };
        colored_ranges.extend(
            inlay_ranges
                .iter()
                .map(|&(start, end, _)| (start, end, inlay_color)),
        );
        let mut spans: Vec<text::Span<'_, ()>> = Vec::new();
        for style in styles {
            let start = style.start.min(boundaries.len() - 1);
            let end = style.end.min(boundaries.len() - 1);
            if start >= end {
                continue;
            }
            let fg = style
                .style
                .fg
                .filter(|color| *color != cigar_core::style::Color::Reset)
                .map(|color| crate::presentation::color(color, iced::Color::WHITE));
            let display_start = boundaries[start];
            let display_end = before_inlays[end];
            if display_start < display_end {
                colored_ranges.push((display_start, display_end, fg));
            }
        }

        let mut cuts = vec![0, content.len()];
        for (start, end, _) in &colored_ranges {
            cuts.push(*start);
            cuts.push(*end);
        }
        cuts.sort_unstable();
        cuts.dedup();
        for pair in cuts.windows(2) {
            let (start, end) = (pair[0], pair[1]);
            if start == end {
                continue;
            }
            let fg = colored_ranges
                .iter()
                .find(|(range_start, range_end, _)| *range_start <= start && end <= *range_end)
                .and_then(|(_, _, fg)| *fg);
            spans.push(text::Span::new(&content[start..end]).color_maybe(fg));
        }
        if spans.is_empty() {
            spans.push(text::Span::new(&content));
        }
        let mut paragraph = Paragraph::with_spans(text::Text {
            content: &spans,
            bounds: Size::new(0.0, metrics.row_height()),
            size: metrics.font_size.into(),
            line_height: text::LineHeight::Absolute(metrics.row_height().into()),
            font: Font::MONOSPACE,
            align_x: text::Alignment::Left,
            align_y: iced::alignment::Vertical::Top,
            shaping: text::Shaping::Advanced,
            wrapping: text::Wrapping::None,
        });
        // Unwrapped text still needs a finite layout width: cosmic-text places
        // an RTL paragraph relative to its right edge. Infinity gives infinite
        // glyph positions. Measure once, then lay out at the actual advance.
        paragraph.resize(Size::new(paragraph.min_width(), metrics.row_height()));
        let cells = visual_cells(&content, &paragraph);
        Self {
            source_start,
            source_end: source_start + boundaries.len() - 1,
            content,
            paragraph,
            boundaries,
            inlay_ranges,
            source_ranges,
            cells,
        }
    }

    pub fn hit(&self, x: f32) -> usize {
        if !x.is_finite() {
            return self.source_start;
        }
        let Some(cell) = self
            .cells
            .iter()
            .filter(|cell| cell.right > cell.left)
            .min_by(|a, b| {
                let distance = |cell: &VisualCell| (x - x.clamp(cell.left, cell.right)).abs();
                distance(a).total_cmp(&distance(b))
            })
        else {
            return self.source_start;
        };
        if let Some((_, _, source_position)) = self
            .inlay_ranges
            .iter()
            .find(|(start, end, _)| cell.start < *end && cell.end > *start)
        {
            return self.source_start + source_position;
        }
        let left_half = x < (cell.left + cell.right) / 2.0;
        self.source_offset(if left_half != cell.rtl {
            cell.start
        } else {
            cell.end
        })
    }

    fn source_offset(&self, byte: usize) -> usize {
        let byte = byte.min(self.content.len());
        let index = self
            .source_ranges
            .partition_point(|(_, end, _)| *end <= byte);
        let Some(&(start, end, source_index)) = self.source_ranges.get(index) else {
            return self.source_end;
        };
        if byte <= start {
            self.source_start + source_index
        } else if byte >= end {
            self.source_start + source_index + 1
        } else if byte - start < end - byte {
            self.source_start + source_index
        } else {
            self.source_start + source_index + 1
        }
    }

    pub fn x(&self, position: usize) -> f32 {
        let index = position
            .saturating_sub(self.source_start)
            .min(self.boundaries.len() - 1);
        let byte = self.boundaries[index];
        // At a bidi boundary use the following logical grapheme (downstream
        // affinity). Inside a grapheme, retain the core scalar position but draw
        // at its trailing edge. At EOF use the last *logical*, not visual, cell.
        let next = self.cells.partition_point(|cell| cell.end <= byte);
        if let Some(cell) = self.cells.get(next) {
            return if byte <= cell.start {
                cell.leading()
            } else {
                cell.trailing()
            };
        }
        self.cells.last().map_or(0.0, VisualCell::trailing)
    }

    /// A logical range may have several disjoint visual pieces on a bidi line.
    /// Paint whole intersected graphemes, even for scalar-based core selections.
    pub fn selection_segments(&self, start: usize, end: usize) -> Vec<(f32, f32)> {
        let start = start.max(self.source_start);
        let end = end.min(self.source_end);
        if start >= end {
            return Vec::new();
        }
        let start = self.boundaries[start - self.source_start];
        let end = self.boundaries[end - self.source_start];
        let mut segments: Vec<_> = self
            .cells
            .iter()
            .filter(|cell| {
                cell.start < end
                    && cell.end > start
                    && cell.right > cell.left
                    && !self
                        .inlay_ranges
                        .iter()
                        .any(|(inlay_start, inlay_end, _)| {
                            cell.start < *inlay_end && cell.end > *inlay_start
                        })
            })
            .map(|cell| (cell.left, cell.right))
            .collect();
        segments.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut merged: Vec<(f32, f32)> = Vec::new();
        for (left, right) in segments {
            if let Some(last) = merged.last_mut()
                && left <= last.1 + 0.01
            {
                last.1 = last.1.max(right);
            } else {
                merged.push((left, right));
            }
        }
        merged
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn styled_paragraph_preserves_source_and_pointer_geometry() {
        let source = "é\t🦀z";
        let style = cigar_core::syntax::SyntaxSpan {
            start: 1,
            end: 3,
            style: cigar_core::style::Style::default()
                .fg(cigar_core::style::Color::Rgb(12, 34, 56)),
        };
        let plain = LineLayout::new(50, source);
        let styled = LineLayout::with_styles(
            50,
            source,
            crate::presentation::TextMetrics::default(),
            &[style],
        );
        assert_eq!(styled.content, "é    🦀z");
        for position in 50..=54 {
            assert!((plain.x(position) - styled.x(position)).abs() < 0.01);
        }
        assert_eq!(styled.hit(styled.x(52) + 0.01), 52);
        assert_eq!(
            styled.selection_segments(51, 53),
            plain.selection_segments(51, 53)
        );
        let glyphs: Vec<_> = styled
            .paragraph
            .buffer()
            .layout_runs()
            .flat_map(|run| run.glyphs)
            .collect();
        assert!(glyphs.iter().any(|glyph| glyph.color_opt.is_some()));
        for glyph in glyphs {
            assert_eq!(
                glyph.color_opt.map(|color| color.as_rgba_tuple()),
                if (2..10).contains(&glyph.start) {
                    Some((12, 34, 56, 255))
                } else {
                    None
                }
            );
        }
    }

    #[test]
    fn inlay_hints_occupy_shaped_width_and_map_hits_back_to_source() {
        let metrics = crate::presentation::TextMetrics::default();
        let source = "let x=1";
        let plain = LineLayout::with_metrics(100, source, metrics);
        let inlay = cigar_core::lsp::InlayHintItem {
            line: 0,
            col: 5,
            label: ": i32".into(),
            padding_left: true,
            padding_right: true,
        };
        let layout = LineLayout::with_styles_and_inlays(
            100,
            source,
            metrics,
            &[],
            &[inlay],
            cigar_core::style::Color::DarkGray,
        );

        assert_eq!(layout.content, "let x : i32 =1");
        assert!(layout.x(105) > plain.x(105));
        let (inlay_start, inlay_end, source_position) = layout.inlay_ranges[0];
        assert_eq!(source_position, 5);
        let hint_glyphs = layout
            .paragraph
            .buffer()
            .layout_runs()
            .flat_map(|run| run.glyphs)
            .filter(|glyph| glyph.start < inlay_end && glyph.end > inlay_start)
            .collect::<Vec<_>>();
        let glyph = hint_glyphs.first().expect("hint glyph");
        assert_eq!(layout.hit(glyph.x + glyph.w / 2.0), 105);

        let hint_left = hint_glyphs
            .iter()
            .map(|glyph| glyph.x)
            .reduce(f32::min)
            .unwrap();
        let hint_right = hint_glyphs
            .iter()
            .map(|glyph| glyph.x + glyph.w)
            .reduce(f32::max)
            .unwrap();
        let selected = layout.selection_segments(104, 106);
        assert!(!selected.is_empty());
        assert!(selected.iter().all(|(left, right)| {
            *right <= hint_left || *left >= hint_right
        }));
    }

    #[test]
    fn byte_hits_map_to_rope_characters_and_tab_halves() {
        let line = LineLayout::new(20, "é\t🦀z");
        assert_eq!(line.content, "é    🦀z");
        for (byte, position) in [
            (0, 20),
            (2, 21),
            (3, 21),
            (5, 22),
            (6, 22),
            (10, 23),
            (11, 24),
        ] {
            assert_eq!(line.source_offset(byte), position);
        }
        assert_eq!(line.source_offset(usize::MAX), 24);
    }

    #[test]
    fn shaped_hits_and_carets_roundtrip_unicode_clusters() {
        for source in ["abc", "é日🦀z", "e\u{301}x", "👩\u{200d}💻x", "\tX"] {
            let line = LineLayout::new(0, source);
            assert!(
                line.paragraph.min_width() > 0.0,
                "test requires a system font"
            );
            for (byte, _) in source.grapheme_indices(true) {
                let position = source[..byte].chars().count();
                assert_eq!(
                    line.hit(line.x(position) + 0.01),
                    position,
                    "{source:?} at {position}"
                );
            }
            assert_eq!(
                line.hit(line.paragraph.min_width() + 30.0),
                source.chars().count()
            );
        }
    }

    #[test]
    fn rtl_logical_end_is_the_left_edge_and_carets_follow_logical_order() {
        let line = LineLayout::new(10, "אבג");
        let run = line.paragraph.buffer().layout_runs().next().unwrap();
        let left = run
            .glyphs
            .iter()
            .map(|glyph| glyph.x)
            .reduce(f32::min)
            .unwrap();
        assert!(
            (line.x(13) - left).abs() < 0.01,
            "caret={} left={left} glyphs={:?}",
            line.x(13),
            run.glyphs
        );
        for position in 10..13 {
            assert!(line.x(position).is_finite());
            assert!(line.x(position) > line.x(position + 1));
            assert_eq!(line.hit(line.x(position) - 0.01), position);
        }
        assert_eq!(line.hit(left - 20.0), 13);
    }

    #[test]
    fn mixed_direction_selection_has_disjoint_visual_pieces() {
        let source = "ab אבג cd";
        let line = LineLayout::new(20, source);
        // Select b, a space, and alef. Bet/gimel lie visually between the Latin
        // prefix and alef and must remain unpainted.
        let pieces = line.selection_segments(21, 24);
        assert_eq!(pieces.len(), 2);
        assert!(pieces[0].1 < pieces[1].0);
        let run = line.paragraph.buffer().layout_runs().next().unwrap();
        for glyph in run.glyphs {
            let midpoint = glyph.x + glyph.w / 2.0;
            let selected = pieces
                .iter()
                .any(|&(left, right)| left < midpoint && midpoint < right);
            let logical = source[..glyph.start].chars().count();
            assert_eq!(
                selected,
                (1..4).contains(&logical),
                "glyph at logical {logical}"
            );
        }
        assert_eq!(line.selection_segments(0, usize::MAX).len(), 1);
        assert!(line.selection_segments(24, 24).is_empty());
        assert!(line.selection_segments(0, 20).is_empty());
        assert!(line.selection_segments(29, usize::MAX).is_empty());
    }

    #[test]
    fn mixed_rtl_and_arabic_text_has_finite_geometry_and_logical_hits() {
        for source in ["אבג abc 123", "مرحبا abc 123", "abc مرحبا 123"] {
            let line = LineLayout::new(0, source);
            assert!(line.paragraph.min_width().is_finite());
            for position in 0..=source.chars().count() {
                assert!(line.x(position).is_finite(), "{source:?} at {position}");
            }
            for glyph in line
                .paragraph
                .buffer()
                .layout_runs()
                .flat_map(|run| run.glyphs)
            {
                assert!(glyph.x.is_finite());
                if glyph.w <= 0.0 {
                    continue;
                }
                // A point just inside a glyph's logical leading edge maps to
                // its source start, irrespective of the surrounding direction.
                let x = glyph.x + glyph.w * if glyph.level.is_rtl() { 0.99 } else { 0.01 };
                assert_eq!(
                    line.hit(x),
                    source[..glyph.start].chars().count(),
                    "{source:?}"
                );
            }
        }
    }

    #[test]
    fn partial_grapheme_selections_paint_the_whole_cluster_and_tabs_stay_atomic() {
        for cluster in ["e\u{301}", "👩\u{200d}💻"] {
            let line = LineLayout::new(10, &format!("{cluster}x"));
            let end = 10 + cluster.chars().count();
            let whole = line.selection_segments(10, end);
            assert_eq!(whole.len(), 1);
            for position in 11..end {
                assert_eq!(line.selection_segments(position, position + 1), whole);
                assert!((line.x(position) - whole[0].1).abs() < 0.01);
            }
        }
        let line = LineLayout::new(10, "a\tb");
        let pieces = line.selection_segments(11, 12);
        assert_eq!(pieces.len(), 1);
        let (left, right) = pieces[0];
        assert_eq!(line.hit(left + (right - left) * 0.1), 11);
        assert_eq!(line.hit(left + (right - left) * 0.9), 12);
    }

    #[test]
    fn reused_layout_geometry_follows_relocated_source_offsets() {
        let mut line = LineLayout::new(0, "ab אבג cd");
        let pieces = line.selection_segments(1, 4);
        let caret = line.x(4);
        line.source_start += 100;
        line.source_end += 100;
        assert_eq!(line.selection_segments(101, 104), pieces);
        assert_eq!(line.x(104), caret);
        assert_eq!(line.hit(line.x(100) + 0.01), 100);
    }

    #[test]
    fn long_window_edges_never_split_combining_or_joined_clusters() {
        let mut buffer = Buffer::scratch(0);
        buffer.replace_text(
            &format!(
                "{}e\u{301}👩\u{200d}💻{}",
                "x".repeat(1100),
                "z".repeat(1100)
            ),
            false,
        );
        let (start, text) = LineLayout::source(&buffer, 0, 1101, 20);
        assert_eq!(start, 1102, "skip partial combining cluster");
        assert!(text.starts_with("👩\u{200d}💻"));
        let (start, text) = LineLayout::source(&buffer, 0, 1099, 5);
        assert_eq!(start, 1099);
        assert_eq!(text, "xe\u{301}", "omit partial joined emoji at right edge");
        buffer.replace_text(&format!("x{}z", "\u{301}".repeat(100_000)), false);
        let (_, text) = LineLayout::source(&buffer, 0, 40_000, 80);
        assert!(
            text.is_empty(),
            "pathological cluster stays bounded and unsplit"
        );
    }

    #[test]
    fn long_lines_are_bounded_and_crlf_is_not_clickable_text() {
        let mut buffer = Buffer::scratch(0);
        buffer.insert_str(&format!("{}\r\n", "🦀".repeat(100_000)));
        let (start, source) = LineLayout::source(&buffer, 0, 90_000, usize::MAX);
        assert_eq!(start, 90_000);
        assert_eq!(source.chars().count(), crate::viewport::MAX_COLUMNS);
        let (start, source) = LineLayout::source(&buffer, 0, usize::MAX, 80);
        assert_eq!(start, 100_000);
        assert!(source.is_empty());
    }
}
