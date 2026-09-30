//! Custom Iced widget: the same shaped paragraphs are drawn and hit-tested.
use cigar_core::syntax::{SyntaxEngine, SyntaxSpan};
use cigar_core::{
    EditorState, MajorMode,
    app::{GutterMark, GutterMarks, LineNumberMode},
    frontend::FrontendCommand,
};
use iced::advanced::text::Paragraph as _;
use iced::advanced::{
    self, Layout, Shell, Widget, layout, renderer,
    widget::{self, Tree},
};
use iced::advanced::{Renderer as _, text::Renderer as _};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Size, Theme, mouse};
use std::time::{Duration, Instant};
use std::{cell::RefCell, collections::HashMap};

use crate::{
    Message,
    line_layout::LineLayout,
    presentation::{Gutters, TextMetrics, color, line_number},
    viewport::{Viewports, Window},
};

pub struct EditorView<'a> {
    pub preedit: Option<&'a iced::advanced::input_method::Preedit>,
    pub ime_reset: u64,
    pub window_focused: bool,
    pub syntax: &'a SyntaxEngine,
    pub editor: &'a EditorState,
    pub pane_index: usize,
    pub enabled: bool,
    pub metrics: TextMetrics,
    pub theme: cigar_core::theme::Theme,
    pub line_numbers: LineNumberMode,
    pub git_marks: Option<&'a GutterMarks>,
    pub diagnostics: &'a [cigar_core::lsp::DiagnosticItem],
    pub completion: Option<&'a [cigar_core::lsp::CompletionItemData]>,
    pub completion_selected: usize,
    pub hover: Option<&'a [String]>,
    pub inlay_hints: &'a [cigar_core::lsp::InlayHintItem],
}

impl EditorView<'_> {
    fn gutters(&self) -> Gutters {
        Gutters::new(
            self.editor.current().is_text_mode(),
            self.line_numbers,
            self.editor.current().line_count(),
            self.git_marks.is_some(),
            self.metrics,
        )
    }
}
const PADDING: f32 = 4.0;
const DRAG_INTERVAL: Duration = Duration::from_millis(50);
const MAX_INLINE_HINTS_PER_LINE: usize = 8;
const MAX_INLINE_HINT_LABEL_CHARS: usize = 64;

fn mode_marker(
    buffer: &cigar_core::Buffer,
    line: usize,
) -> Option<(&'static str, cigar_core::style::Color)> {
    use cigar_core::style::Color as C;
    match &buffer.major_mode {
        MajorMode::Dired(state) => state.entries.get(line).map(|entry| {
            if entry.marked {
                ("*", C::LightYellow)
            } else if entry.is_dir {
                ("▸", C::LightBlue)
            } else {
                ("·", C::Gray)
            }
        }),
        MajorMode::Agenda(state) => state.rows.get(line).map(|row| match row {
            cigar_core::editor::AgendaRow::Header(_) => ("§", C::LightCyan),
            cigar_core::editor::AgendaRow::Task(task) if task.done => ("✓", C::LightGreen),
            cigar_core::editor::AgendaRow::Task(_) => ("○", C::Yellow),
        }),
        MajorMode::GitStatus(state) => state.rows.get(line).map(|row| match row {
            cigar_core::editor::GitStatusRow::Header(_) => ("G", C::LightMagenta),
            cigar_core::editor::GitStatusRow::Section { .. } => ("▾", C::LightCyan),
            cigar_core::editor::GitStatusRow::File { staged: true, .. } => ("+", C::LightGreen),
            cigar_core::editor::GitStatusRow::File { .. } => ("●", C::Yellow),
            cigar_core::editor::GitStatusRow::Error(_) => ("!", C::LightRed),
            _ => ("·", C::Gray),
        }),
        MajorMode::GitDiff(_) => {
            let ch = buffer.text.line(line).chars().next()?;
            match ch {
                '+' => Some(("+", C::LightGreen)),
                '-' => Some(("−", C::LightRed)),
                _ => Some(("│", C::Gray)),
            }
        }
        MajorMode::GitBlame(state) => state.rows.get(line).map(|_| ("│", C::DarkGray)),
        MajorMode::Keybindings(state) => state.rows.get(line).map(|row| match row {
            cigar_core::editor::KeybindingsRow::Title(_) => ("K", C::LightCyan),
            cigar_core::editor::KeybindingsRow::Section(_) => ("§", C::LightMagenta),
            cigar_core::editor::KeybindingsRow::Entry { .. } => ("⌘", C::Yellow),
            _ => ("·", C::Gray),
        }),
        MajorMode::Text | MajorMode::Terminal(_) => None,
    }
}

fn mode_styles(
    buffer: &cigar_core::Buffer,
    line: usize,
    source_start: usize,
    source: &str,
) -> Vec<SyntaxSpan> {
    use cigar_core::{
        MajorMode,
        editor::{AgendaPriority, AgendaRow, GitStatusRow, KeybindingsRow},
        style::{Color as C, Style},
    };
    let source_end = source_start.saturating_add(source.chars().count());
    let mut spans = Vec::new();
    let mut add = |start: usize, end: usize, fg: C| {
        let start = start.max(source_start);
        let end = end.min(source_end);
        if start < end {
            spans.push(SyntaxSpan {
                start,
                end,
                style: Style {
                    fg: Some(fg),
                    ..Style::default()
                },
            });
        }
    };
    match &buffer.major_mode {
        MajorMode::Dired(state) => {
            if let Some(entry) = state.entries.get(line) {
                let fg = if entry.marked {
                    C::LightYellow
                } else if entry.is_dir {
                    C::LightBlue
                } else {
                    C::Gray
                };
                add(source_start, source_end, fg);
            }
        }
        MajorMode::Agenda(state) => match state.rows.get(line) {
            Some(AgendaRow::Header(_)) => add(source_start, source_end, C::LightCyan),
            Some(AgendaRow::Task(task)) => {
                let fg = if task.done {
                    C::LightGreen
                } else {
                    match task.priority {
                        AgendaPriority::High => C::LightRed,
                        AgendaPriority::Low => C::Gray,
                        AgendaPriority::Neutral => C::White,
                    }
                };
                add(source_start, source_end, fg);
            }
            None => {}
        },
        MajorMode::GitStatus(state) => match state.rows.get(line) {
            Some(GitStatusRow::Header(_) | GitStatusRow::Section { .. }) => {
                add(source_start, source_end, C::LightCyan)
            }
            Some(GitStatusRow::File { kind, staged, .. }) => {
                let fg = if *staged {
                    C::LightGreen
                } else {
                    match kind {
                        cigar_core::editor::GitChangeKind::Added => C::LightGreen,
                        cigar_core::editor::GitChangeKind::Deleted
                        | cigar_core::editor::GitChangeKind::Conflicted => C::LightRed,
                        _ => C::Yellow,
                    }
                };
                add(source_start, source_end, fg);
            }
            Some(GitStatusRow::Error(_)) => add(source_start, source_end, C::LightRed),
            Some(GitStatusRow::Branch { current: true, .. }) => {
                add(source_start, source_end, C::LightGreen)
            }
            _ => {}
        },
        MajorMode::GitDiff(_) => match source.chars().next() {
            Some('+') => add(source_start, source_end, C::LightGreen),
            Some('-') => add(source_start, source_end, C::LightRed),
            _ => {}
        },
        MajorMode::GitBlame(state) => {
            if state.rows.get(line).is_some() {
                add(
                    source_start,
                    source_start + source.chars().count().min(53),
                    C::DarkGray,
                );
            }
        }
        MajorMode::Keybindings(state) => match state.rows.get(line) {
            Some(KeybindingsRow::Title(_)) => add(source_start, source_end, C::LightCyan),
            Some(KeybindingsRow::Section(_)) => add(source_start, source_end, C::LightMagenta),
            Some(KeybindingsRow::Entry { keys, .. }) => {
                if let Some(key_start) = source.find(keys.as_str()) {
                    let start = source_start + source[..key_start].chars().count();
                    add(start, start + keys.chars().count(), C::LightYellow);
                }
            }
            _ => {}
        },
        MajorMode::Text | MajorMode::Terminal(_) => {}
    }
    spans
}

fn pane_cursor_command(command: FrontendCommand, pane: usize) -> FrontendCommand {
    match command {
        FrontendCommand::PlaceCursor {
            buffer_id,
            revision,
            position,
            selecting,
        } => FrontendCommand::PlaceCursorInPane {
            pane,
            buffer_id,
            revision,
            position,
            selecting,
        },
        other => other,
    }
}

fn cursor_overlay_anchor(
    state: &SurfaceState,
    buffer: &cigar_core::Buffer,
    window: Window,
    bounds: Rectangle,
    metrics: TextMetrics,
) -> Option<Point> {
    let (line_index, _) = buffer.line_col();
    let line = state.lines.get(&line_index)?;
    Some(Point::new(
        bounds.x + PADDING + line.layout.x(buffer.cursor) - line.offset(window, metrics),
        bounds.y + line_index.saturating_sub(window.top) as f32 * metrics.row_height(),
    ))
}

fn popup_bounds(
    bounds: Rectangle,
    anchor: Point,
    rows: usize,
    max_width: f32,
    row_height: f32,
) -> Rectangle {
    let width = max_width.min(bounds.width.max(1.0));
    let height = (rows as f32 * row_height + 8.0).min(bounds.height.max(1.0));
    let x = anchor
        .x
        .clamp(bounds.x, (bounds.x + bounds.width - width).max(bounds.x));
    let y = (anchor.y + row_height).min((bounds.y + bounds.height - height).max(bounds.y));
    Rectangle::new(Point::new(x, y), Size::new(width, height))
}

fn completion_target(
    bounds: Rectangle,
    anchor: Point,
    point: Point,
    count: usize,
    selected: usize,
    row_height: f32,
) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let first = selected.saturating_sub(3);
    let visible = count.saturating_sub(first).min(7);
    let popup = popup_bounds(bounds, anchor, visible, 360.0, row_height);
    if !popup.contains(point) {
        return None;
    }
    let row = ((point.y - popup.y - 4.0) / row_height).floor().max(0.0) as usize;
    Some(first + row.min(visible.saturating_sub(1)))
}

#[derive(Clone, Debug, PartialEq)]
struct RenderKey {
    path: Option<std::path::PathBuf>,
    text_mode: bool,
    syntax_revision: u64,
    buffer_id: usize,
    revision: u64,
    window: Window,
    size: Size,
    inlay_hints: Vec<cigar_core::lsp::InlayHintItem>,
}

struct CachedLine {
    complete: bool,
    source: String,
    styles: Vec<SyntaxSpan>,
    inlays: Vec<cigar_core::lsp::InlayHintItem>,
    layout: LineLayout,
}

impl CachedLine {
    fn offset(&self, window: Window, metrics: TextMetrics) -> f32 {
        if self.complete {
            window.left as f32 * metrics.column_width()
        } else {
            0.0
        }
    }
}

#[derive(Default)]
struct SurfaceState {
    ime_reset_seen: u64,
    viewports: Viewports,
    key: Option<RenderKey>,
    lines: HashMap<usize, CachedLine>,
    inlay_hints: Vec<cigar_core::lsp::InlayHintItem>,
    modifiers: iced::keyboard::Modifiers,
    drag: Option<(usize, u64)>,
    drag_point: Option<Point>,
    drag_deadline: Option<Instant>,
    metrics: TextMetrics,
    reported_viewport: Option<(usize, usize, u64, Window)>,
}

impl SurfaceState {
    fn set_inlay_hints(&mut self, hints: &[cigar_core::lsp::InlayHintItem]) {
        if self.inlay_hints != hints {
            self.inlay_hints = hints.to_vec();
            self.key = None;
        }
    }

    fn set_metrics(&mut self, metrics: TextMetrics) {
        if self.metrics != metrics {
            self.metrics = metrics;
            self.invalidate();
            self.stop_drag();
        }
    }
    fn stop_drag(&mut self) {
        self.drag = None;
        self.drag_point = None;
        self.drag_deadline = None;
    }

    fn track_drag(&mut self, point: Point, bounds: Rectangle, now: Instant) {
        self.drag_point = Some(point);
        if drag_delta(point, bounds, self.metrics) == (0.0, 0.0) {
            self.drag_deadline = None;
        } else {
            self.drag_deadline.get_or_insert(now + DRAG_INTERVAL);
        }
    }

    fn autoscroll_styled(
        &mut self,
        editor: &EditorState,
        enabled: bool,
        bounds: Rectangle,
        now: Instant,
        syntax: Option<&SyntaxEngine>,
    ) -> Option<FrontendCommand> {
        let buffer = editor.current();
        if !enabled
            || self.drag != Some((buffer.id, buffer.text_revision))
            || !buffer.is_text_mode()
        {
            self.stop_drag();
            return None;
        }
        let deadline = self.drag_deadline?;
        if now < deadline {
            return None;
        }
        self.drag_deadline = None;
        let point = self.drag_point?;
        let (x, y) = drag_delta(point, bounds, self.metrics);
        self.sync_styled(editor, bounds, syntax);
        if !self.viewports.scroll(buffer, x, y) {
            return None;
        }
        self.drag_deadline = Some(now + DRAG_INTERVAL);
        self.drag_command_styled(editor, enabled, bounds, point, syntax)
    }

    fn sync_styled(
        &mut self,
        editor: &EditorState,
        bounds: Rectangle,
        syntax: Option<&SyntaxEngine>,
    ) -> Window {
        let reveal_after_resize = self.key.as_ref().is_some_and(|old| {
            old.buffer_id == editor.current().id
                && old.size != bounds.size()
                && self
                    .lines
                    .get(&editor.current().line_col().0)
                    .is_some_and(|line| {
                        let x = line.layout.x(editor.current().cursor)
                            - line.offset(old.window, self.metrics);
                        line.complete && x >= 0.0 && x + PADDING < old.size.width
                    })
        });
        let rows = (bounds.height / self.metrics.row_height()) as usize;
        let columns = ((bounds.width - PADDING).max(0.0) / self.metrics.column_width()) as usize;
        let mut window = self.viewports.sync(editor, rows, columns);
        self.prepare(editor, window, bounds.size(), syntax);
        let visual_columns = self
            .lines
            .values()
            .filter(|line| line.complete)
            .map(|line| {
                (line.layout.paragraph.min_width() / self.metrics.column_width()).ceil() as usize
            })
            .max()
            .unwrap_or(0);
        self.viewports
            .set_visual_columns(editor.current(), visual_columns);
        window = self.viewports.sync(editor, rows, columns);
        if self.viewports.take_reveal_request(editor.current()) || reveal_after_resize {
            let (line, column) = editor.current().line_col();
            if let Some(cached) = self.lines.get(&line)
                && cached.complete
            {
                self.viewports.reveal_visual(
                    editor.current(),
                    cached.layout.x(editor.current().cursor),
                    (bounds.width - PADDING - 2.0).max(1.0),
                    self.metrics.column_width(),
                );
                window = self.viewports.sync(editor, rows, columns);
            } else if let Some(cached) = self.lines.get(&line)
                && cached.layout.x(editor.current().cursor) + PADDING >= bounds.width
            {
                // Budgeting uses an approximate average width, but caret reveal
                // uses the actual shaped position. This also handles wide emoji.
                self.viewports.reveal_horizontal(editor.current(), column);
                window = self.viewports.sync(editor, rows, columns);
                self.prepare(editor, window, bounds.size(), syntax);
            }
        }
        self.prepare(editor, window, bounds.size(), syntax);
        window
    }

    fn prepare(
        &mut self,
        editor: &EditorState,
        window: Window,
        size: Size,
        syntax: Option<&SyntaxEngine>,
    ) {
        let buffer = editor.current();
        let key = RenderKey {
            path: buffer.path.clone(),
            text_mode: buffer.is_text_mode(),
            syntax_revision: syntax.map_or(0, SyntaxEngine::revision),
            buffer_id: buffer.id,
            revision: buffer.text_revision,
            window,
            size,
            inlay_hints: self.inlay_hints.clone(),
        };
        if self.key.as_ref() == Some(&key) {
            return;
        }
        let mut previous = if self
            .key
            .as_ref()
            .is_some_and(|old| old.buffer_id == buffer.id)
        {
            std::mem::take(&mut self.lines)
        } else {
            HashMap::new()
        };
        self.lines.clear();
        for line in window.top
            ..window
                .top
                .saturating_add(window.rows)
                .min(buffer.line_count())
        {
            let (start, source) = LineLayout::source(buffer, line, window.left, window.columns);
            let extension = buffer
                .path
                .as_ref()
                .and_then(|path| path.extension())
                .and_then(|ext| ext.to_str());
            let styles = if buffer.is_text_mode() {
                syntax.map_or_else(Vec::new, |syntax| {
                    syntax.styles_for_range(buffer, extension, start, source.chars().count())
                })
            } else {
                mode_styles(buffer, line, start, &source)
            };
            // Cache relative ranges so unchanged lines can be relocated after edits.
            let styles: Vec<_> = styles
                .into_iter()
                .map(|mut span| {
                    span.start -= start;
                    span.end -= start;
                    span
                })
                .collect();
            let line_start = buffer.text.line_to_char(line);
            let source_column_start = start.saturating_sub(line_start);
            let source_column_end = source_column_start.saturating_add(source.chars().count());
            let inlays = self
                .inlay_hints
                .iter()
                .filter(|hint| {
                    hint.line == line
                        && (source_column_start..=source_column_end).contains(&hint.col)
                })
                .take(MAX_INLINE_HINTS_PER_LINE)
                .cloned()
                .map(|mut hint| {
                    hint.col -= source_column_start;
                    hint.label = hint
                        .label
                        .chars()
                        .take(MAX_INLINE_HINT_LABEL_CHARS)
                        .collect();
                    hint
                })
                .collect::<Vec<_>>();
            let cached = match previous.remove(&line) {
                Some(mut cached)
                    if cached.source == source
                        && cached.styles == styles
                        && cached.inlays == inlays =>
                {
                    cached.complete =
                        buffer.text.line(line).len_chars() <= crate::viewport::MAX_COLUMNS;
                    let length = cached.layout.source_end - cached.layout.source_start;
                    cached.layout.source_start = start;
                    cached.layout.source_end = start + length;
                    cached
                }
                _ => CachedLine {
                    complete: buffer.text.line(line).len_chars() <= crate::viewport::MAX_COLUMNS,
                    layout: LineLayout::with_styles_and_inlays(
                        start,
                        &source,
                        self.metrics,
                        &styles,
                        &inlays,
                        cigar_core::style::Color::Gray,
                    ),
                    source,
                    styles,
                    inlays,
                },
            };
            self.lines.insert(line, cached);
        }
        self.key = Some(key);
    }

    fn invalidate(&mut self) {
        self.key = None;
        self.lines.clear();
    }

    fn hit(&self, window: Window, point: Point) -> Option<usize> {
        let row = (point.y.max(0.0) / self.metrics.row_height()) as usize;
        if row >= window.rows {
            return None;
        }
        let line = self.lines.get(&window.top.saturating_add(row))?;
        Some(
            line.layout
                .hit(point.x - PADDING + line.offset(window, self.metrics)),
        )
    }

    fn drag_command_styled(
        &mut self,
        editor: &EditorState,
        enabled: bool,
        bounds: Rectangle,
        point: Point,
        syntax: Option<&SyntaxEngine>,
    ) -> Option<FrontendCommand> {
        let buffer = editor.current();
        if !enabled
            || self.drag != Some((buffer.id, buffer.text_revision))
            || !buffer.is_text_mode()
        {
            self.stop_drag();
            return None;
        }
        let window = self.sync_styled(editor, bounds, syntax);
        let rows = window
            .rows
            .min(buffer.line_count().saturating_sub(window.top));
        if rows == 0 {
            return None;
        }
        let point = Point::new(
            point.x.clamp(0.0, bounds.width.max(0.0)),
            point.y.clamp(
                0.0,
                (rows as f32 * self.metrics.row_height() - 1.0).max(0.0),
            ),
        );
        self.hit(window, point)
            .map(|position| FrontendCommand::PlaceCursor {
                buffer_id: buffer.id,
                revision: buffer.text_revision,
                position,
                selecting: true,
            })
    }
}

// Scroll at 20 Hz, with bounded acceleration based on distance outside the
// surface. No accumulated catch-up work after a stalled frame.
fn drag_delta(point: Point, bounds: Rectangle, metrics: TextMetrics) -> (f64, f64) {
    fn axis(value: f32, extent: f32, unit: f32) -> f64 {
        if !value.is_finite() || extent <= 0.0 {
            return 0.0;
        }
        if value < 0.0 {
            -f64::from((1.0 + -value / unit).min(8.0))
        } else if value >= extent {
            f64::from((1.0 + (value - extent) / unit).min(8.0))
        } else {
            0.0
        }
    }
    (
        axis(point.x, bounds.width, metrics.column_width()),
        axis(point.y, bounds.height, metrics.row_height()),
    )
}

fn scroll_delta(delta: mouse::ScrollDelta, metrics: TextMetrics) -> (f64, f64) {
    match delta {
        mouse::ScrollDelta::Lines { x, y } => (-f64::from(x) * 3.0, -f64::from(y) * 3.0),
        mouse::ScrollDelta::Pixels { x, y } => (
            -f64::from(x) / f64::from(metrics.column_width()),
            -f64::from(y) / f64::from(metrics.row_height()),
        ),
    }
}

impl Widget<Message, Theme, Renderer> for EditorView<'_> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }
    fn tag(&self) -> widget::tree::Tag {
        widget::tree::Tag::of::<RefCell<SurfaceState>>()
    }
    fn state(&self) -> widget::tree::State {
        widget::tree::State::new(RefCell::new(SurfaceState::default()))
    }
    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fill)
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &iced::Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn advanced::Clipboard,
        shell: &mut Shell<'_, Message>,
        _: &Rectangle,
    ) {
        let bounds = self.gutters().text_bounds(layout.bounds());
        let mut state = tree
            .state
            .downcast_ref::<RefCell<SurfaceState>>()
            .borrow_mut();
        state.set_metrics(self.metrics);
        state.set_inlay_hints(self.inlay_hints);
        if !self.enabled
            || state.drag.is_some_and(|origin| {
                origin
                    != (
                        self.editor.current().id,
                        self.editor.current().text_revision,
                    )
            })
        {
            state.stop_drag();
        }
        match event {
            iced::Event::Window(iced::window::Event::RedrawRequested(now)) => {
                if let Some(command) = state.autoscroll_styled(
                    self.editor,
                    self.enabled,
                    bounds,
                    *now,
                    Some(self.syntax),
                ) {
                    shell.publish(Message::Command(pane_cursor_command(
                        command,
                        self.pane_index,
                    )));
                }
                if state.ime_reset_seen != self.ime_reset {
                    state.ime_reset_seen = self.ime_reset;
                    shell.request_input_method(&iced::advanced::InputMethod::<&str>::Disabled);
                    shell.request_redraw();
                } else if self.enabled
                    && self.window_focused
                    && self.editor.current().is_text_mode()
                {
                    let window = state.sync_styled(self.editor, bounds, Some(self.syntax));
                    let buffer = self.editor.current();
                    let line_index = buffer.line_col().0;
                    if let Some(line) = state.lines.get(&line_index)
                        && (line.layout.source_start..=line.layout.source_end)
                            .contains(&buffer.cursor)
                    {
                        let caret = Rectangle::new(
                            Point::new(
                                bounds.x + PADDING + line.layout.x(buffer.cursor)
                                    - line.offset(window, self.metrics),
                                bounds.y
                                    + line_index.saturating_sub(window.top) as f32
                                        * self.metrics.row_height(),
                            ),
                            Size::new(2.0, self.metrics.row_height()),
                        );
                        if let Some(caret) = caret.intersection(&bounds) {
                            shell.request_input_method(&iced::advanced::InputMethod::Enabled {
                                cursor: caret,
                                purpose: iced::advanced::input_method::Purpose::Normal,
                                preedit: self
                                    .preedit
                                    .map(iced::advanced::input_method::Preedit::as_ref),
                            });
                        }
                    }
                }
                let window = state.sync_styled(self.editor, bounds, Some(self.syntax));
                let buffer = self.editor.current();
                let report = (self.pane_index, buffer.id, buffer.text_revision, window);
                if state.reported_viewport != Some(report) {
                    state.reported_viewport = Some(report);
                    shell.publish(Message::Viewport {
                        pane: self.pane_index,
                        buffer_id: buffer.id,
                        revision: buffer.text_revision,
                        top: window.top,
                        left: window.left,
                        rows: window.rows,
                        columns: window.columns,
                    });
                }
            }
            iced::Event::Keyboard(iced::keyboard::Event::ModifiersChanged(modifiers)) => {
                state.modifiers = *modifiers
            }
            iced::Event::Keyboard(
                iced::keyboard::Event::KeyPressed { modifiers, .. }
                | iced::keyboard::Event::KeyReleased { modifiers, .. },
            ) => {
                state.modifiers = *modifiers;
                state.stop_drag();
            }
            iced::Event::Window(iced::window::Event::Unfocused) => {
                state.modifiers = iced::keyboard::Modifiers::empty();
                state.stop_drag();
            }
            iced::Event::Window(iced::window::Event::Rescaled(_)) => {
                state.invalidate();
                shell.request_redraw();
            }
            iced::Event::Mouse(mouse::Event::WheelScrolled { delta }) if cursor.is_over(bounds) => {
                state.sync_styled(self.editor, bounds, Some(self.syntax));
                let (x, y) = scroll_delta(*delta, self.metrics);
                if state.viewports.scroll(self.editor.current(), x, y) {
                    shell.request_redraw();
                }
                shell.capture_event();
            }
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
                if self.enabled
                    && !self.editor.current().is_terminal_mode()
                    && cursor.is_over(bounds) =>
            {
                let window = state.sync_styled(self.editor, bounds, Some(self.syntax));
                let buffer = self.editor.current();
                if buffer.is_text_mode()
                    && let Some(local_point) = cursor.position_in(bounds)
                {
                    let point = Point::new(bounds.x + local_point.x, bounds.y + local_point.y);
                    if let Some(anchor) =
                        cursor_overlay_anchor(&state, buffer, window, bounds, self.metrics)
                    {
                        if let Some(items) = self.completion.filter(|items| !items.is_empty()) {
                            if let Some(target) = completion_target(
                                bounds,
                                anchor,
                                point,
                                items.len(),
                                self.completion_selected,
                                self.metrics.row_height(),
                            ) {
                                let selected = self.completion_selected.min(items.len() - 1);
                                let key = if target < selected {
                                    cigar_core::keys::Key::Up
                                } else {
                                    cigar_core::keys::Key::Down
                                };
                                for _ in 0..target.abs_diff(selected) {
                                    shell.publish(Message::Command(FrontendCommand::Key(
                                        cigar_core::keys::KeyPress::new(
                                            key,
                                            cigar_core::keys::KeyModifiers::NONE,
                                        ),
                                    )));
                                }
                                shell.publish(Message::Command(FrontendCommand::Key(
                                    cigar_core::keys::KeyPress::new(
                                        cigar_core::keys::Key::Enter,
                                        cigar_core::keys::KeyModifiers::NONE,
                                    ),
                                )));
                                shell.capture_event();
                                return;
                            }
                        }
                        if let Some(lines) = self.hover
                            && !lines.is_empty()
                            && popup_bounds(
                                bounds,
                                anchor,
                                lines.len().min(6),
                                400.0,
                                self.metrics.row_height(),
                            )
                            .contains(point)
                        {
                            shell.capture_event();
                            return;
                        }
                    }
                }
                if let Some(position) = cursor
                    .position_in(bounds)
                    .and_then(|point| state.hit(window, point))
                {
                    let buffer = self.editor.current();
                    if buffer.is_text_mode() {
                        state.drag = Some((buffer.id, buffer.text_revision));
                        state.drag_point = cursor.position_in(bounds);
                        state.drag_deadline = None;
                    }
                    shell.publish(Message::Command(FrontendCommand::PlaceCursorInPane {
                        pane: self.pane_index,
                        buffer_id: buffer.id,
                        revision: buffer.text_revision,
                        position,
                        selecting: state.modifiers.shift(),
                    }));
                    shell.capture_event();
                }
            }
            iced::Event::Mouse(mouse::Event::CursorMoved { position }) if state.drag.is_some() => {
                state.track_drag(
                    Point::new(position.x - bounds.x, position.y - bounds.y),
                    bounds,
                    Instant::now(),
                );
                if let Some(command) = state.drag_command_styled(
                    self.editor,
                    self.enabled,
                    bounds,
                    Point::new(position.x - bounds.x, position.y - bounds.y),
                    Some(self.syntax),
                ) {
                    shell.publish(Message::Command(pane_cursor_command(
                        command,
                        self.pane_index,
                    )));
                    shell.capture_event();
                }
            }
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if state.drag.is_some() {
                    state.stop_drag();
                    shell.capture_event();
                }
            }
            _ => {}
        }
        if let Some(deadline) = state.drag_deadline {
            shell.request_redraw_at(deadline);
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let surface = layout.bounds();
        let gutters = self.gutters();
        let bounds = gutters.text_bounds(surface);
        let Some(clip) = surface.intersection(viewport) else {
            return;
        };
        let mut state = tree
            .state
            .downcast_ref::<RefCell<SurfaceState>>()
            .borrow_mut();
        state.set_metrics(self.metrics);
        state.set_inlay_hints(self.inlay_hints);
        let window = state.sync_styled(self.editor, bounds, Some(self.syntax));
        let buffer = self.editor.current();
        let selections = buffer.selection_ranges();
        let row_height = self.metrics.row_height();
        let foreground = color(self.theme.syntax.variable, Color::WHITE);
        renderer.with_layer(clip, |renderer| {
            renderer.fill_quad(
                renderer::Quad {
                    bounds: surface,
                    ..Default::default()
                },
                color(self.theme.ui.editor_bg, Color::BLACK),
            );
            if self.enabled {
                let focus = color(self.theme.ui.gutter_current, foreground);
                for edge in [
                    Rectangle::new(surface.position(), Size::new(surface.width, 1.0)),
                    Rectangle::new(
                        Point::new(surface.x, surface.y + surface.height - 1.0),
                        Size::new(surface.width, 1.0),
                    ),
                    Rectangle::new(surface.position(), Size::new(1.0, surface.height)),
                    Rectangle::new(
                        Point::new(surface.x + surface.width - 1.0, surface.y),
                        Size::new(1.0, surface.height),
                    ),
                ] {
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: edge,
                            ..Default::default()
                        },
                        focus,
                    );
                }
            }
            for row in 0..window.rows {
                let Some(cached) = state.lines.get(&(window.top + row)) else {
                    break;
                };
                let line = &cached.layout;
                let origin = Point::new(
                    bounds.x + PADDING - cached.offset(window, self.metrics),
                    bounds.y + row as f32 * row_height,
                );
                let line_index = window.top + row;
                if !buffer.is_text_mode() && line_index == buffer.line_col().0 {
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: Rectangle::new(
                                Point::new(surface.x, origin.y),
                                Size::new(surface.width, row_height),
                            ),
                            ..Default::default()
                        },
                        color(self.theme.ui.selection_bg, foreground),
                    );
                }
                if gutters.numbers > 0.0 {
                    let cursor_line = buffer.line_col().0;
                    if let Some(number) = line_number(self.line_numbers, line_index, cursor_line) {
                        renderer.fill_text(
                            iced::advanced::text::Text {
                                content: number.to_string(),
                                bounds: Size::new(gutters.numbers, row_height),
                                size: self.metrics.font_size.into(),
                                line_height: iced::advanced::text::LineHeight::Absolute(
                                    row_height.into(),
                                ),
                                font: iced::Font::MONOSPACE,
                                align_x: iced::advanced::text::Alignment::Right,
                                align_y: iced::alignment::Vertical::Top,
                                shaping: iced::advanced::text::Shaping::Basic,
                                wrapping: iced::advanced::text::Wrapping::None,
                            },
                            Point::new(
                                surface.x + gutters.mode + gutters.numbers - PADDING,
                                origin.y,
                            ),
                            color(
                                if line_index == cursor_line {
                                    self.theme.ui.gutter_current
                                } else {
                                    self.theme.ui.gutter_other
                                },
                                foreground,
                            ),
                            clip,
                        );
                    }
                }
                if gutters.mode > 0.0
                    && let Some((marker, marker_color)) = mode_marker(buffer, line_index)
                {
                    renderer.fill_text(
                        iced::advanced::text::Text {
                            content: marker.to_string(),
                            bounds: Size::new(gutters.mode, row_height),
                            size: self.metrics.font_size.into(),
                            line_height: iced::advanced::text::LineHeight::Absolute(
                                row_height.into(),
                            ),
                            font: iced::Font::MONOSPACE,
                            align_x: iced::advanced::text::Alignment::Center,
                            align_y: iced::alignment::Vertical::Top,
                            shaping: iced::advanced::text::Shaping::Basic,
                            wrapping: iced::advanced::text::Wrapping::None,
                        },
                        Point::new(surface.x, origin.y),
                        color(marker_color, foreground),
                        clip,
                    );
                }
                if gutters.git > 0.0
                    && let Some(mark) = self.git_marks.and_then(|marks| marks.get(&line_index))
                {
                    let (height, y, mark_color) = match mark {
                        GutterMark::Added => (row_height, origin.y, self.theme.ui.git_added),
                        GutterMark::Modified => (row_height, origin.y, self.theme.ui.git_modified),
                        GutterMark::Deleted => {
                            (2.0, origin.y + row_height - 2.0, self.theme.ui.git_removed)
                        }
                    };
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: Rectangle::new(
                                Point::new(surface.x + gutters.mode + gutters.numbers + 2.0, y),
                                Size::new(3.0, height),
                            ),
                            ..Default::default()
                        },
                        color(mark_color, foreground),
                    );
                }
                let Some(text_clip) = bounds.intersection(&clip) else {
                    continue;
                };
                renderer.with_layer(text_clip, |renderer| {
                    for &(start, end) in &selections {
                        for (left, right) in line.selection_segments(start, end) {
                            renderer.fill_quad(
                                renderer::Quad {
                                    bounds: Rectangle::new(
                                        Point::new(origin.x + left, origin.y),
                                        Size::new(right - left, row_height),
                                    ),
                                    ..Default::default()
                                },
                                color(self.theme.ui.selection_bg, foreground),
                            );
                        }
                    }
                    renderer.fill_paragraph(&line.paragraph, origin, foreground, text_clip);
                    for diagnostic in self
                        .diagnostics
                        .iter()
                        .filter(|item| item.line == line_index)
                    {
                        let line_start = buffer.text.line_to_char(line_index);
                        let line_len = buffer.text.line(line_index).len_chars().saturating_sub(1);
                        let position = line_start + diagnostic.col.min(line_len);
                        if (line.source_start..=line.source_end).contains(&position) {
                            let severity = match diagnostic.severity {
                                1 => self.theme.syntax.keyword,
                                2 => self.theme.syntax.number,
                                _ => self.theme.ui.gutter_other,
                            };
                            renderer.fill_quad(
                                renderer::Quad {
                                    bounds: Rectangle::new(
                                        Point::new(
                                            origin.x + line.x(position),
                                            origin.y + row_height - 2.0,
                                        ),
                                        Size::new(self.metrics.column_width().max(2.0), 1.5),
                                    ),
                                    ..Default::default()
                                },
                                color(severity, foreground),
                            );
                        }
                    }
                    for &caret in std::iter::once(&buffer.cursor).chain(buffer.secondary_cursors())
                    {
                        if self.enabled
                            && buffer.shows_editor_cursor()
                            && (line.source_start..=line.source_end).contains(&caret)
                            && buffer.text.char_to_line(caret) == window.top + row
                        {
                            renderer.fill_quad(
                                renderer::Quad {
                                    bounds: Rectangle::new(
                                        Point::new(origin.x + line.x(caret), origin.y),
                                        Size::new(2.0, row_height),
                                    ),
                                    ..Default::default()
                                },
                                color(
                                    if caret == buffer.cursor {
                                        self.theme.ui.gutter_current
                                    } else {
                                        self.theme.ui.secondary_cursor_bg
                                    },
                                    foreground,
                                ),
                            );
                        }
                    }
                });
            }
            if self.enabled {
                let anchor = cursor_overlay_anchor(&state, buffer, window, bounds, self.metrics);
                if let (Some(items), Some(anchor)) = (self.completion, anchor)
                    && !items.is_empty()
                {
                    let first = self.completion_selected.saturating_sub(3);
                    let visible = items.len().saturating_sub(first).min(7);
                    let popup = popup_bounds(bounds, anchor, visible, 360.0, row_height);
                    let x = popup.x;
                    let y = popup.y;
                    let width = popup.width;
                    let height = popup.height;
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: Rectangle::new(Point::new(x, y), Size::new(width, height)),
                            ..Default::default()
                        },
                        color(self.theme.ui.editor_bg, Color::BLACK),
                    );
                    for (index, item) in items.iter().enumerate().skip(first).take(visible) {
                        let item_y = y + 4.0 + (index - first) as f32 * row_height;
                        if index == self.completion_selected {
                            renderer.fill_quad(
                                renderer::Quad {
                                    bounds: Rectangle::new(
                                        Point::new(x + 2.0, item_y),
                                        Size::new(width - 4.0, row_height),
                                    ),
                                    ..Default::default()
                                },
                                color(self.theme.ui.minibuffer_selected_bg, Color::BLACK),
                            );
                        }
                        renderer.fill_text(
                            iced::advanced::text::Text {
                                content: format!(
                                    "{}{}",
                                    item.label,
                                    if item.detail.is_empty() {
                                        String::new()
                                    } else {
                                        format!(" — {}", item.detail)
                                    }
                                ),
                                bounds: Size::new(width - 12.0, row_height),
                                size: (self.metrics.font_size * 0.85).into(),
                                line_height: iced::advanced::text::LineHeight::Absolute(
                                    row_height.into(),
                                ),
                                font: iced::Font::MONOSPACE,
                                align_x: iced::advanced::text::Alignment::Left,
                                align_y: iced::alignment::Vertical::Top,
                                shaping: iced::advanced::text::Shaping::Basic,
                                wrapping: iced::advanced::text::Wrapping::None,
                            },
                            Point::new(x + 6.0, item_y),
                            if index == self.completion_selected {
                                color(self.theme.ui.minibuffer_selected_fg, foreground)
                            } else {
                                foreground
                            },
                            clip,
                        );
                    }
                } else if let (Some(lines), Some(anchor)) = (self.hover, anchor)
                    && !lines.is_empty()
                {
                    let visible = lines.len().min(6);
                    let popup = popup_bounds(bounds, anchor, visible, 400.0, row_height);
                    let width = popup.width;
                    let height = popup.height;
                    let x = popup.x;
                    let y = popup.y;
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: Rectangle::new(Point::new(x, y), Size::new(width, height)),
                            ..Default::default()
                        },
                        color(self.theme.ui.editor_bg, Color::BLACK),
                    );
                    for (index, line_text) in lines.iter().take(visible).enumerate() {
                        renderer.fill_text(
                            iced::advanced::text::Text {
                                content: line_text.clone(),
                                bounds: Size::new(width - 12.0, row_height),
                                size: (self.metrics.font_size * 0.85).into(),
                                line_height: iced::advanced::text::LineHeight::Absolute(
                                    row_height.into(),
                                ),
                                font: iced::Font::MONOSPACE,
                                align_x: iced::advanced::text::Alignment::Left,
                                align_y: iced::alignment::Vertical::Top,
                                shaping: iced::advanced::text::Shaping::Basic,
                                wrapping: iced::advanced::text::Wrapping::None,
                            },
                            Point::new(x + 6.0, y + 4.0 + index as f32 * row_height),
                            foreground,
                            clip,
                        );
                    }
                }
            }
        });
    }

    fn mouse_interaction(
        &self,
        _: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Rectangle,
        _: &Renderer,
    ) -> mouse::Interaction {
        if self.enabled
            && !self.editor.current().is_terminal_mode()
            && cursor.is_over(self.gutters().text_bounds(layout.bounds()))
        {
            mouse::Interaction::Text
        } else {
            mouse::Interaction::default()
        }
    }
}

impl<'a> From<EditorView<'a>> for Element<'a, Message> {
    fn from(view: EditorView<'a>) -> Self {
        Element::new(view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn major_mode_markers_reflect_dired_and_keybindings_rows() {
        let dired = cigar_core::Buffer::dired(
            10,
            "/tmp".into(),
            vec![cigar_core::editor::DiredEntry {
                path: "/tmp/folder".into(),
                name: "folder".into(),
                is_dir: true,
                marked: false,
                extension: None,
                size_bytes: 0,
                modified_unix_secs: None,
            }],
            "folder/\n".into(),
        );
        assert_eq!(mode_marker(&dired, 0).map(|(marker, _)| marker), Some("▸"));
        assert_eq!(
            mode_styles(&dired, 0, 0, "folder/")[0].style.fg,
            Some(cigar_core::style::Color::LightBlue)
        );

        let mut manual = cigar_core::Buffer::scratch(11);
        manual.major_mode = MajorMode::Keybindings(cigar_core::editor::KeybindingsState {
            rows: vec![cigar_core::editor::KeybindingsRow::Section(
                "Editing".into(),
            )],
            section_lines: vec![0],
            origin_buffer_id: None,
        });
        assert_eq!(mode_marker(&manual, 0).map(|(marker, _)| marker), Some("§"));
        assert_eq!(
            mode_styles(&manual, 0, 0, "Editing")[0].style.fg,
            Some(cigar_core::style::Color::LightMagenta)
        );

        let diff = cigar_core::Buffer::git_diff(
            12,
            "*git-diff*".into(),
            "+added".into(),
            "/tmp".into(),
            cigar_core::editor::GitTarget::Section {
                title: "Files".into(),
            },
            None,
        );
        assert_eq!(
            mode_styles(&diff, 0, 0, "+added")[0].style.fg,
            Some(cigar_core::style::Color::LightGreen)
        );
    }

    #[test]
    fn completion_popup_hit_maps_visible_rows_back_to_candidate_indices() {
        let bounds = Rectangle::new(Point::new(10.0, 20.0), Size::new(500.0, 300.0));
        let anchor = Point::new(80.0, 60.0);
        let row_height = 20.0;
        let popup = popup_bounds(bounds, anchor, 7, 360.0, row_height);
        let point = Point::new(popup.x + 20.0, popup.y + 4.0 + row_height * 2.2);
        assert_eq!(
            completion_target(bounds, anchor, point, 20, 8, row_height),
            Some(7)
        );
        assert_eq!(
            completion_target(bounds, anchor, Point::new(499.0, 319.0), 20, 8, row_height),
            None
        );
    }

    #[test]
    fn syntax_results_restyle_cached_lines_and_edits_keep_current_text() {
        let mut editor = EditorState::new();
        editor.current_mut().path = Some("sample.rs".into());
        editor.current_mut().replace_text("fn main() {}\n", false);
        editor.current_mut().place_cursor(0, false);
        let mut syntax = SyntaxEngine::new(cigar_core::theme::default_theme());
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(800.0, 440.0));
        let mut state = SurfaceState::default();
        syntax.request_buffer(editor.current(), Some("rs"));
        state.sync_styled(&editor, bounds, Some(&syntax));
        assert!(state.lines[&0].styles.is_empty());
        syntax.wait_for_idle();
        state.sync_styled(&editor, bounds, Some(&syntax));
        assert!(!state.lines[&0].styles.is_empty());
        let old_styles = state.lines[&0].styles.clone();
        editor.current_mut().insert_str("// é ");
        state.sync_styled(&editor, bounds, Some(&syntax));
        assert!(state.lines[&0].source.starts_with("// é fn"));
        assert!(state.lines[&0].styles.is_empty());
        syntax.request_buffer(editor.current(), Some("rs"));
        syntax.wait_for_idle();
        state.sync_styled(&editor, bounds, Some(&syntax));
        assert_ne!(state.lines[&0].styles, old_styles);
        syntax.set_theme(cigar_core::theme::THEMES[0]);
        state.sync_styled(&editor, bounds, Some(&syntax));
        assert!(state.lines[&0].styles.is_empty());
        syntax.request_buffer(editor.current(), Some("rs"));
        syntax.wait_for_idle();
        state.sync_styled(&editor, bounds, Some(&syntax));
        assert_eq!(
            state.lines[&0].styles[0].style.fg,
            Some(cigar_core::theme::THEMES[0].syntax.comment)
        );
        editor.current_mut().path = Some("sample.txt".into());
        state.sync_styled(&editor, bounds, Some(&syntax));
        assert!(
            state.lines[&0].styles.is_empty(),
            "path changes invalidate style lookup"
        );
    }

    #[test]
    fn inline_hint_changes_rebuild_paragraph_width_and_source_caret_geometry() {
        let mut editor = EditorState::new();
        editor.current_mut().replace_text("let value = 1\n", false);
        editor.current_mut().place_cursor(5, false);
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(800.0, 440.0));
        let mut state = SurfaceState::default();
        let before = state.sync_styled(&editor, bounds, None);
        let before_x = state.lines[&0].layout.x(5);

        state.set_inlay_hints(&[cigar_core::lsp::InlayHintItem {
            line: 0,
            col: 5,
            label: ": String".into(),
            padding_left: true,
            padding_right: true,
        }]);
        let after = state.sync_styled(&editor, bounds, None);
        let layout = &state.lines[&0].layout;

        assert_eq!(before.columns, after.columns);
        assert!(layout.paragraph.min_width() > before_x);
        assert!(layout.x(5) > before_x);
        assert_eq!(state.lines[&0].inlays.len(), 1);

        state.set_inlay_hints(&[]);
        state.sync_styled(&editor, bounds, None);
        assert!(state.lines[&0].inlays.is_empty());
        assert!((state.lines[&0].layout.x(5) - before_x).abs() < 0.01);
    }

    impl SurfaceState {
        fn sync(&mut self, editor: &EditorState, bounds: Rectangle) -> Window {
            self.sync_styled(editor, bounds, None)
        }
        fn drag_command(
            &mut self,
            editor: &EditorState,
            enabled: bool,
            bounds: Rectangle,
            point: Point,
        ) -> Option<FrontendCommand> {
            self.drag_command_styled(editor, enabled, bounds, point, None)
        }
        fn autoscroll(
            &mut self,
            editor: &EditorState,
            enabled: bool,
            bounds: Rectangle,
            now: Instant,
        ) -> Option<FrontendCommand> {
            self.autoscroll_styled(editor, enabled, bounds, now, None)
        }
    }

    #[test]
    fn zoom_rebuilds_shaped_lines_and_pointer_geometry_without_editing() {
        let mut editor = EditorState::new();
        editor.current_mut().insert_str("abcdef\nsecond line\n");
        editor.current_mut().place_cursor(0, false);
        let revision = editor.current().text_revision;
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(800.0, 440.0));
        let mut state = SurfaceState::default();
        let before = state.sync(&editor, bounds);
        let x = state.lines[&0].layout.x(4);
        state.drag = Some((editor.current().id, revision));
        state.set_metrics(TextMetrics::new(32.0));
        assert!(state.key.is_none());
        assert!(state.drag.is_none());
        let after = state.sync(&editor, bounds);
        assert_eq!(after.rows * 2, before.rows);
        assert!(after.columns < before.columns);
        let zoomed_x = state.lines[&0].layout.x(4);
        assert!(zoomed_x > x * 1.9);
        assert_eq!(
            state.hit(after, Point::new(PADDING + zoomed_x + 0.01, 5.0)),
            Some(4)
        );
        assert_eq!(editor.current().text_revision, revision);
        assert_eq!(editor.current().cursor, 0);
        assert_eq!(
            scroll_delta(
                mouse::ScrollDelta::Pixels { x: -20.0, y: -44.0 },
                state.metrics
            ),
            (1.0, 1.0)
        );
    }

    #[test]
    fn gutter_offset_and_zoom_share_the_same_pointer_origin() {
        let editor = EditorState::new();
        let metrics = TextMetrics::new(24.0);
        let bounds = Rectangle::new(Point::new(10.0, 30.0), Size::new(800.0, 440.0));
        let text_bounds = Gutters::new(
            true,
            LineNumberMode::Absolute,
            editor.current().line_count(),
            true,
            metrics,
        )
        .text_bounds(bounds);
        let mut state = SurfaceState::default();
        state.set_metrics(metrics);
        let window = state.sync(&editor, text_bounds);
        let x = text_bounds.x + PADDING + state.lines[&0].layout.x(3) + 0.01;
        assert_eq!(
            state.hit(window, Point::new(x - text_bounds.x, 5.0)),
            Some(3)
        );
        assert!(!text_bounds.contains(Point::new(bounds.x + 1.0, bounds.y + 5.0)));
    }

    #[test]
    fn stationary_drag_scrolls_on_deadlines_and_extends_selection() {
        let mut editor = EditorState::new();
        editor
            .current_mut()
            .insert_str(&format!("{}\n", "x".repeat(200)).repeat(100));
        editor.current_mut().place_cursor(0, false);
        let revision = editor.current().text_revision;
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(200.0, 88.0));
        let mut state = SurfaceState::default();
        state.sync(&editor, bounds);
        state.drag = Some((editor.current().id, revision));
        let now = Instant::now();
        state.track_drag(Point::new(220.0, 110.0), bounds, now);
        assert!(state.autoscroll(&editor, true, bounds, now).is_none());
        let mut previous = 0;
        for step in 1..=3 {
            let command = state
                .autoscroll(&editor, true, bounds, now + DRAG_INTERVAL * step)
                .unwrap();
            let FrontendCommand::PlaceCursor {
                position,
                selecting,
                ..
            } = command
            else {
                panic!("expected placement");
            };
            assert!(position > previous);
            editor.current_mut().place_cursor(position, selecting);
            assert_eq!(
                editor.current().primary_selection_range(),
                Some((0, position))
            );
            assert_eq!(editor.current().text_revision, revision);
            previous = position;
        }
        let window = state.sync(&editor, bounds);
        assert!(window.top > 0 && window.left > 0);
        state.track_drag(Point::new(-30.0, -44.0), bounds, now + DRAG_INTERVAL * 3);
        let command = state
            .autoscroll(&editor, true, bounds, now + DRAG_INTERVAL * 4)
            .unwrap();
        let FrontendCommand::PlaceCursor {
            position,
            selecting,
            ..
        } = command
        else {
            panic!("expected placement");
        };
        assert!(
            position < previous,
            "reversing direction contracts selection"
        );
        editor.current_mut().place_cursor(position, selecting);
        let reversed = state.sync(&editor, bounds);
        assert!(reversed.top < window.top && reversed.left < window.left);
        state.track_drag(Point::new(50.0, 40.0), bounds, now);
        assert!(state.drag_deadline.is_none());
        assert!(
            state
                .autoscroll(&editor, true, bounds, now + Duration::from_secs(10))
                .is_none()
        );
    }

    #[test]
    fn autoscroll_stops_at_edges_and_cancels_stale_drags() {
        let mut editor = EditorState::new();
        editor.current_mut().place_cursor(0, false);
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(200.0, 88.0));
        let mut state = SurfaceState::default();
        state.sync(&editor, bounds);
        state.drag = Some((editor.current().id, editor.current().text_revision));
        let now = Instant::now();
        state.track_drag(Point::new(-100.0, -100.0), bounds, now);
        assert!(
            state
                .autoscroll(&editor, true, bounds, now + DRAG_INTERVAL)
                .is_none()
        );
        assert!(
            state.drag_deadline.is_none(),
            "no redraw loop at document start"
        );
        state.track_drag(Point::new(100.0, 1000.0), bounds, now);
        assert!(
            state
                .autoscroll(&editor, false, bounds, now + DRAG_INTERVAL)
                .is_none()
        );
        assert!(state.drag.is_none());
        assert!(state.drag_point.is_none());
        assert!(state.drag_deadline.is_none());
        state.drag = Some((editor.current().id, editor.current().text_revision));
        state.track_drag(Point::new(100.0, 1000.0), bounds, now);
        editor.current_mut().insert_str("changed");
        assert!(
            state
                .autoscroll(&editor, true, bounds, now + DRAG_INTERVAL)
                .is_none()
        );
        assert!(state.drag_deadline.is_none());
    }

    #[test]
    fn autoscroll_at_document_end_stops_scheduling_and_release_clears_timer() {
        let mut editor = EditorState::new();
        editor.current_mut().insert_str(&"long line\n".repeat(100));
        let end = editor.current().text.len_chars();
        editor.current_mut().place_cursor(end, false);
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(200.0, 88.0));
        let mut state = SurfaceState::default();
        state.sync(&editor, bounds);
        state.drag = Some((editor.current().id, editor.current().text_revision));
        let now = Instant::now();
        state.track_drag(Point::new(50.0, 120.0), bounds, now);
        assert!(
            state
                .autoscroll(&editor, true, bounds, now + DRAG_INTERVAL)
                .is_none()
        );
        assert!(state.drag_deadline.is_none());
        state.track_drag(Point::new(50.0, -30.0), bounds, now);
        assert!(state.drag_deadline.is_some());
        state.stop_drag();
        assert!(
            state
                .autoscroll(&editor, true, bounds, now + DRAG_INTERVAL)
                .is_none()
        );
        assert!(state.drag_deadline.is_none());
        assert_eq!(editor.current().cursor, end);
    }

    #[test]
    fn dragging_extends_and_reverses_selection_without_editing_text() {
        let mut editor = EditorState::new();
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(800.0, 440.0));
        let mut state = SurfaceState::default();
        state.sync(&editor, bounds);
        let buffer = editor.current_mut();
        buffer.place_cursor(3, false);
        let revision = buffer.text_revision;
        state.drag = Some((buffer.id, revision));
        for target in [5, 1] {
            let x = state.lines[&0].layout.x(target) + PADDING + 0.01;
            let command = state
                .drag_command(&editor, true, bounds, Point::new(x, 5.0))
                .unwrap();
            let FrontendCommand::PlaceCursor {
                position,
                selecting,
                ..
            } = command
            else {
                panic!("expected placement");
            };
            editor.current_mut().place_cursor(position, selecting);
            assert_eq!(
                editor.current().primary_selection_range(),
                Some((target.min(3), target.max(3)))
            );
            assert_eq!(editor.current().text_revision, revision);
        }
        assert!(
            state
                .drag_command(&editor, false, bounds, Point::ORIGIN)
                .is_none()
        );
        assert!(state.drag.is_none());
    }

    #[test]
    fn drag_is_cancelled_when_document_changes() {
        let mut editor = EditorState::new();
        let mut state = SurfaceState::default();
        state.drag = Some((editor.current().id, editor.current().text_revision));
        editor.current_mut().insert_str("changed");
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(800.0, 440.0));
        assert!(
            state
                .drag_command(&editor, true, bounds, Point::ORIGIN)
                .is_none()
        );
        assert!(state.drag.is_none());
    }

    #[test]
    fn scroll_delta_handles_fractional_trackpad_motion() {
        assert_eq!(
            scroll_delta(
                mouse::ScrollDelta::Pixels {
                    x: -TextMetrics::default().column_width(),
                    y: -TextMetrics::default().row_height() / 4.0
                },
                TextMetrics::default()
            ),
            (1.0, 0.25)
        );
    }

    #[test]
    fn layouts_follow_current_text_and_source_offsets_after_edits() {
        let mut editor = EditorState::new();
        let mut state = SurfaceState::default();
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(800.0, 440.0));
        let window = state.sync(&editor, bounds);
        assert_eq!(state.hit(window, Point::new(PADDING, 5.0)), Some(0));
        editor.current_mut().insert_str("é");
        state.sync(&editor, bounds);
        assert!(state.lines[&0].layout.content.starts_with('é'));
        let line2 = editor.current().text.line_to_char(2);
        assert_eq!(state.lines[&2].layout.source_start, line2);
        state.invalidate();
        assert!(state.lines.is_empty());
    }

    #[test]
    fn wide_glyph_cursor_is_revealed_using_shaped_width() {
        let mut editor = EditorState::new();
        editor.current_mut().insert_str(&"🦀".repeat(20));
        let mut state = SurfaceState::default();
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(150.0, 44.0));
        let window = state.sync(&editor, bounds);
        let line = &state.lines[&0];
        assert!(
            line.layout.x(editor.current().cursor) - line.offset(window, state.metrics) + PADDING
                < bounds.width
        );
    }

    #[test]
    fn rtl_scrolling_keeps_paragraph_context_and_reveals_both_ends() {
        let mut editor = EditorState::new();
        editor.current_mut().replace_text(&"אבג".repeat(30), false);
        editor.current_mut().place_cursor(0, false);
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(180.0, 88.0));
        let mut state = SurfaceState::default();
        let window = state.sync(&editor, bounds);
        let line = &state.lines[&0];
        assert!(line.complete);
        assert_eq!(line.layout.source_start, 0);
        let x = line.layout.x(0) - line.offset(window, state.metrics);
        assert!(x >= 0.0 && x + PADDING < bounds.width);
        assert_eq!(
            state.hit(window, Point::new(PADDING + x - 0.01, 5.0)),
            Some(0)
        );
        let smaller = Rectangle::new(Point::ORIGIN, Size::new(80.0, 88.0));
        let resized = state.sync(&editor, smaller);
        let line = &state.lines[&0];
        let x = line.layout.x(0) - line.offset(resized, state.metrics);
        assert!(x >= 0.0 && x + PADDING < smaller.width);
        let length = editor.current().text.len_chars();
        editor.current_mut().place_cursor(length, false);
        let window = state.sync(&editor, bounds);
        assert_eq!(window.left, 0);
        assert_eq!(state.lines[&0].layout.source_end, length);
    }
}
