use ratatui::Frame;
use ratatui::layout::Alignment;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::calendar::{CalendarEventStore, Monthly};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, Paragraph};
use time::Date;
use unicode_width::UnicodeWidthStr;

use crate::app::GutterMark;
use crate::app::dired::{self, DiredStyleKey};
use crate::app::git_workflow::{
    BLAME_AUTHOR_WIDTH, BLAME_COMMIT_WIDTH, BLAME_SEPARATOR, BLAME_SUMMARY_WIDTH,
};
use crate::app::keybindings::{
    entry_columns as keybindings_entry_columns, row_text as keybindings_row_text,
};
use crate::app::{App, Focus, LineNumberMode, MinibufferMode, SplitOrientation};
use crate::editor::{AgendaRow, Buffer, GitBlameState, GitStatusRow, KeybindingsRow, MajorMode};
use crate::text_metrics::{char_col_to_screen_col, char_width, expand_tabs};
const EDITOR_HORIZONTAL_PADDING: u16 = 1;

impl From<crate::style::Color> for Color {
    fn from(color: crate::style::Color) -> Self {
        match color {
            crate::style::Color::Reset => Color::Reset,
            crate::style::Color::Black => Color::Black,
            crate::style::Color::Red => Color::Red,
            crate::style::Color::Green => Color::Green,
            crate::style::Color::Yellow => Color::Yellow,
            crate::style::Color::Blue => Color::Blue,
            crate::style::Color::Magenta => Color::Magenta,
            crate::style::Color::Cyan => Color::Cyan,
            crate::style::Color::Gray => Color::Gray,
            crate::style::Color::DarkGray => Color::DarkGray,
            crate::style::Color::LightRed => Color::LightRed,
            crate::style::Color::LightGreen => Color::LightGreen,
            crate::style::Color::LightYellow => Color::LightYellow,
            crate::style::Color::LightBlue => Color::LightBlue,
            crate::style::Color::LightMagenta => Color::LightMagenta,
            crate::style::Color::LightCyan => Color::LightCyan,
            crate::style::Color::White => Color::White,
            crate::style::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
            crate::style::Color::Indexed(i) => Color::Indexed(i),
        }
    }
}

impl From<crate::style::Style> for Style {
    fn from(style: crate::style::Style) -> Self {
        let mut out = Style::default();
        if let Some(fg) = style.fg {
            out = out.fg(fg.into());
        }
        if let Some(bg) = style.bg {
            out = out.bg(bg.into());
        }
        if style.bold {
            out = out.add_modifier(Modifier::BOLD);
        }
        if style.italic {
            out = out.add_modifier(Modifier::ITALIC);
        }
        if style.underline {
            out = out.add_modifier(Modifier::UNDERLINED);
        }
        if style.dim {
            out = out.add_modifier(Modifier::DIM);
        }
        out
    }
}

impl From<crate::style::StyledSpan> for Span<'static> {
    fn from(span: crate::style::StyledSpan) -> Self {
        Span::styled(span.text, span.style)
    }
}

impl From<crate::style::StyledLine> for Line<'static> {
    fn from(line: crate::style::StyledLine) -> Self {
        Line::from(line.spans.into_iter().map(Span::from).collect::<Vec<_>>())
    }
}

pub fn draw(frame: &mut Frame, app: &mut App) {
    draw_editor(frame, app);
    neutralize_control_characters(frame.buffer_mut());
}

/// The backend writes cell contents to the terminal as they are, so a control
/// character from a file, file name or commit message would be executed there.
/// Runs over the finished frame so that no widget can be missed.
fn neutralize_control_characters(buffer: &mut ratatui::buffer::Buffer) {
    for cell in &mut buffer.content {
        if !cell.symbol().contains(char::is_control) {
            continue;
        }
        let visible = cell
            .symbol()
            .chars()
            .map(|ch| match ch {
                '\t' => ' ',
                '\0'..='\x1f' => char::from_u32(0x2400 + ch as u32).unwrap_or('\u{fffd}'),
                '\x7f' => '\u{2421}',
                ch if ch.is_control() => '\u{fffd}',
                ch => ch,
            })
            .collect::<String>();
        cell.set_symbol(&visible);
    }
}

/// Popups keep a minimum size, which can exceed a very small terminal.
fn popup_area(frame: &Frame, area: Rect) -> Rect {
    area.intersection(frame.area())
}

fn draw_editor(frame: &mut Frame, app: &mut App) {
    frame.render_widget(
        Block::default().style(Style::default().bg(app.theme.ui.editor_bg.into())),
        frame.area(),
    );

    let show_minibuffer = matches!(app.focus, Focus::Minibuffer(_) | Focus::Calendar(_));
    let minibuffer_has_completions = app.minibuffer_has_completions();
    let status_height = 3;
    let layout = if show_minibuffer {
        if matches!(app.focus, Focus::Calendar(_)) {
            let minibuffer_height = 13u16.min(frame.area().height.saturating_sub(4)).max(8);
            Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Min(1),
                    Constraint::Length(minibuffer_height),
                    Constraint::Length(status_height),
                ])
                .split(frame.area())
        } else if minibuffer_has_completions {
            let minibuffer_height = (frame.area().height / 4).max(6);
            Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Min(1),
                    Constraint::Length(minibuffer_height.max(4)),
                    Constraint::Length(status_height),
                ])
                .split(frame.area())
        } else {
            Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Min(1),
                    Constraint::Length(1),
                    Constraint::Length(status_height),
                ])
                .split(frame.area())
        }
    } else {
        Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(1), Constraint::Length(status_height)])
            .split(frame.area())
    };

    let editor_area = layout[0];
    let pane_count = app.pane_count();
    let pane_areas = match (pane_count, app.split_orientation()) {
        (2, Some(SplitOrientation::Vertical)) => Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(editor_area)
            .to_vec(),
        (2, Some(SplitOrientation::Horizontal)) => Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(editor_area)
            .to_vec(),
        _ => vec![editor_area],
    };
    let active_pane = app.active_pane().min(pane_areas.len().saturating_sub(1));

    let mut active_cursor_line = 0usize;
    let mut active_cursor_col = 0usize;
    let mut active_buffer_name = String::new();
    let mut active_text_area = pane_areas[active_pane];
    let mut active_viewport_top = 0usize;
    let mut active_viewport_left = 0usize;
    let mut active_buffer_index = None;

    for (pane_idx, pane_area) in pane_areas.iter().copied().enumerate() {
        let content_area = if pane_count > 1 {
            let border_style = if pane_idx == active_pane {
                Style::default().fg(app.theme.ui.gutter_current.into())
            } else {
                Style::default().fg(app.theme.ui.gutter_other.into())
            };
            let pane_block = Block::default()
                .borders(Borders::ALL)
                .border_style(border_style);
            let inner = pane_block.inner(pane_area);
            frame.render_widget(pane_block, pane_area);
            inner
        } else {
            pane_area
        };
        let content_area = inset_rect(content_area, EDITOR_HORIZONTAL_PADDING, 0);
        if content_area.width == 0 || content_area.height == 0 {
            continue;
        }
        let Some(buffer_idx) = app.pane_buffer_index(pane_idx) else {
            continue;
        };
        let (buffer_id, total_lines, cursor_line, cursor_col, extension, is_special_mode) = {
            let buffer = &app.editor.buffers[buffer_idx];
            let terminal_view = if buffer.is_terminal_mode() {
                app.terminal_view_for_buffer(buffer.id)
            } else {
                None
            };
            let (line, col, total_lines) = if let Some(view) = terminal_view {
                (view.cursor_row, view.cursor_col, view.line_count)
            } else {
                let (line, col) = buffer.line_col();
                (line, col, buffer.line_count())
            };
            (
                buffer.id,
                total_lines,
                line,
                col,
                buffer
                    .path
                    .as_ref()
                    .and_then(|path| path.extension())
                    .and_then(|ext| ext.to_str())
                    .map(ToString::to_string),
                !buffer.shows_line_numbers(),
            )
        };
        let is_dired = app.editor.buffers[buffer_idx].is_dired_mode();
        let pane_sections = if is_dired && content_area.width >= 32 {
            Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(56), Constraint::Percentage(44)])
                .split(content_area)
                .to_vec()
        } else {
            vec![content_area]
        };
        let editor_content_area = pane_sections[0];
        let preview_area = pane_sections.get(1).copied();
        let show_line_numbers =
            !is_special_mode && !is_dired && app.line_number_mode() != LineNumberMode::None;
        let show_git_gutter = !is_special_mode && !is_dired && app.has_git_gutter(buffer_id);
        let line_number_width = if show_line_numbers {
            total_lines.to_string().len().max(2) as u16 + 1
        } else {
            0
        };
        // One column for the marker plus one blank separator column, so text
        // never sits flush against a `+`/`~`/`_` glyph.
        let git_gutter_width = if show_git_gutter { 2 } else { 0 };
        let mut constraints = Vec::new();
        if line_number_width > 0 {
            constraints.push(Constraint::Length(line_number_width));
        }
        if git_gutter_width > 0 {
            constraints.push(Constraint::Length(git_gutter_width));
        }
        constraints.push(Constraint::Min(1));
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints(constraints)
            .split(editor_content_area)
            .to_vec();
        let line_number_area = if line_number_width > 0 {
            Some(cols[0])
        } else {
            None
        };
        let git_gutter_area = if git_gutter_width > 0 {
            Some(cols[usize::from(line_number_width > 0)])
        } else {
            None
        };
        let text_area = cols[cols.len() - 1];
        app.update_pane_viewport_size(
            pane_idx,
            editor_content_area.height as usize,
            text_area.width as usize,
        );
        let viewport_top = app.pane_viewport_top(pane_idx);
        let viewport_left = app.pane_viewport_left(pane_idx);
        let text_lines = {
            let buffer = &app.editor.buffers[buffer_idx];
            match &buffer.major_mode {
                MajorMode::Terminal(_) => Vec::new(),
                MajorMode::Text => {
                    let visible = (content_area.height as usize)
                        .min(total_lines.saturating_sub(viewport_top));
                    let mut text_lines: Vec<Line> = app
                        .syntax
                        .highlight_buffer_lines(buffer, extension.as_deref(), viewport_top, visible)
                        .into_iter()
                        .map(Line::from)
                        .collect();
                    text_lines.resize(visible, Line::default());
                    text_lines
                }
                MajorMode::GitStatus(state) => git_status_lines(
                    app,
                    state,
                    cursor_line,
                    viewport_top,
                    content_area.height as usize,
                ),
                MajorMode::GitDiff(_) => git_diff_lines(
                    app,
                    buffer,
                    cursor_line,
                    viewport_top,
                    content_area.height as usize,
                ),
                MajorMode::GitBlame(state) => git_blame_lines(
                    app,
                    state,
                    cursor_line,
                    viewport_top,
                    content_area.height as usize,
                ),
                _ => {
                    let height = content_area.height as usize;
                    let highlighted = match &buffer.major_mode {
                        MajorMode::Dired(state) => {
                            dired_text(app, state, cursor_line, viewport_top, height)
                        }
                        MajorMode::Agenda(state) => {
                            agenda_text(app, &state.rows, cursor_line, viewport_top, height)
                        }
                        MajorMode::Keybindings(state) => {
                            keybindings_text(app, &state.rows, cursor_line, viewport_top, height)
                        }
                        MajorMode::Text
                        | MajorMode::Terminal(_)
                        | MajorMode::GitStatus(_)
                        | MajorMode::GitDiff(_)
                        | MajorMode::GitBlame(_) => unreachable!(),
                    };
                    highlighted.lines
                }
            }
        };

        if let Some(gutter_area) = line_number_area {
            let gutter_width = line_number_width;
            let mut gutter_lines = Vec::new();
            for visual_row in 0..(content_area.height as usize) {
                let line_idx = viewport_top + visual_row;
                if line_idx >= total_lines {
                    break;
                }
                let number = match app.line_number_mode() {
                    LineNumberMode::Relative => {
                        if line_idx == cursor_line {
                            0
                        } else {
                            cursor_line.abs_diff(line_idx)
                        }
                    }
                    LineNumberMode::Absolute => line_idx + 1,
                    LineNumberMode::None => 0,
                };
                let gutter_style = if line_idx == cursor_line {
                    Style::default()
                        .fg(app.theme.ui.gutter_current.into())
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(app.theme.ui.gutter_other.into())
                };
                gutter_lines.push(Line::from(Span::styled(
                    format!(
                        "{:>width$}",
                        number,
                        width = (gutter_width as usize).saturating_sub(1)
                    ),
                    gutter_style,
                )));
            }
            frame.render_widget(Paragraph::new(Text::from(gutter_lines)), gutter_area);
        }
        if let Some(gutter_area) = git_gutter_area {
            let marks =
                app.git_gutter_row_marks(buffer_id, viewport_top, content_area.height as usize);
            let mut marker_lines = Vec::new();
            for (visual_row, mark) in marks.into_iter().enumerate() {
                if viewport_top + visual_row >= total_lines {
                    break;
                }
                match mark {
                    Some(mark) => marker_lines.push(Line::from(Span::styled(
                        mark.symbol(),
                        Style::default().fg(git_gutter_color(app, mark)),
                    ))),
                    None => marker_lines.push(Line::default()),
                }
            }
            frame.render_widget(Paragraph::new(Text::from(marker_lines)), gutter_area);
        }
        if app.editor.buffers[buffer_idx].is_terminal_mode() {
            let cells = app.terminal_visible_cells(
                buffer_id,
                text_area.width as usize,
                text_area.height as usize,
                viewport_top,
                viewport_left,
            );
            let buf = frame.buffer_mut();
            for (y_off, row) in cells.into_iter().enumerate() {
                for (x_off, cell) in row.into_iter().enumerate() {
                    let Some(cell) = cell else { continue };
                    if let Some(target) = buf.cell_mut((
                        text_area.x + x_off as u16,
                        text_area.y + y_off as u16,
                    )) {
                        target.set_char(cell.ch);
                        target.set_style(Style::from(cell.style));
                    }
                }
            }
            if let Some((start, end)) = app.terminal_scrollback_selection(buffer_id) {
                highlight_rows(
                    frame,
                    text_area,
                    viewport_top,
                    start,
                    end,
                    app.theme.ui.selection_bg.into(),
                );
            }
        } else {
            frame.render_widget(
                Paragraph::new(Text::from(text_lines))
                    .scroll((0, viewport_left.min(u16::MAX as usize) as u16)),
                text_area,
            );
        }
        if pane_idx == active_pane
            && app.focus == Focus::Minibuffer(MinibufferMode::GotoLine)
            && let Some(crate::app::Candidate {
                action: crate::app::CandidateAction::GotoLine(line),
                ..
            }) = app.minibuffer.candidates.get(app.minibuffer.selected)
        {
            highlight_rows(
                frame,
                text_area,
                viewport_top,
                *line,
                *line,
                app.theme.ui.selection_bg.into(),
            );
        }
        {
            let buffer = &app.editor.buffers[buffer_idx];
            draw_selection_overlay(
                frame,
                buffer,
                viewport_top,
                viewport_left,
                text_area,
                app.theme.ui.selection_bg.into(),
            );
            draw_ranges_overlay(
                frame,
                buffer,
                app.query_replace_matches(),
                viewport_top,
                viewport_left,
                text_area,
                app.theme.ui.jump_hint_bg.into(),
            );
            draw_ranges_overlay(
                frame,
                buffer,
                app.regex_preview_matches(buffer.id),
                viewport_top,
                viewport_left,
                text_area,
                app.theme.ui.jump_hint_bg.into(),
            );
            draw_secondary_cursors(
                frame,
                buffer,
                viewport_top,
                viewport_left,
                text_area,
                buffer.secondary_cursors(),
                app.theme.ui.secondary_cursor_bg.into(),
                app.theme.ui.secondary_cursor_fg.into(),
            );
            if buffer.is_text_mode() && buffer.id == app.editor.current().id {
                draw_inline_lsp_annotations(
                    frame,
                    app,
                    buffer,
                    viewport_top,
                    viewport_left,
                    text_area,
                );
            }
            if app.jump.is_some() && pane_idx == active_pane {
                let gutter_area = line_number_area.unwrap_or(text_area);
                draw_jump_labels(
                    frame,
                    app,
                    buffer,
                    viewport_top,
                    viewport_left,
                    gutter_area,
                    text_area,
                );
            }
        }

        if pane_idx == active_pane {
            active_cursor_line = cursor_line;
            active_cursor_col = cursor_col;
            active_buffer_name = app.editor.buffers[buffer_idx].display_name();
            active_text_area = text_area;
            active_viewport_top = viewport_top;
            active_viewport_left = viewport_left;
            active_buffer_index = Some(buffer_idx);
        }

        if let Some(preview_area) = preview_area {
            frame.render_widget(Clear, preview_area);
            let block = Block::default()
                .title("Preview")
                .borders(Borders::LEFT)
                .border_style(Style::default().fg(app.theme.ui.gutter_other.into()));
            let inner = block.inner(preview_area);
            frame.render_widget(block, preview_area);
            let preview = app
                .dired_preview_text_for_buffer(buffer_idx)
                .unwrap_or("(preview unavailable)")
                .lines()
                .map(|line| Line::from(expand_tabs(line, 0)))
                .collect::<Vec<_>>();
            frame.render_widget(Clear, inner);
            frame.render_widget(Paragraph::new(preview), inner);
        }
    }

    let status_area = if show_minibuffer {
        layout[2]
    } else {
        layout[1]
    };
    let status_right = format!(
        "Ln {} Col {}",
        active_cursor_line + 1,
        active_cursor_col + 1
    );
    let dired_clipboard = active_buffer_index
        .and_then(|idx| app.editor.buffers.get(idx))
        .filter(|buffer| buffer.is_dired_mode())
        .and_then(|_| app.dired_file_clipboard_indicator());
    let dired_sort = active_buffer_index
        .and_then(|idx| app.editor.buffers.get(idx))
        .filter(|buffer| buffer.is_dired_mode())
        .map(|_| app.dired_sort_label());
    let dired_filter = active_buffer_index
        .and_then(|idx| app.editor.buffers.get(idx))
        .filter(|buffer| buffer.is_dired_mode())
        .and_then(|_| app.dired_filter_indicator());
    let status_left = status_left_text(
        &active_buffer_name,
        app.git_branch(),
        &app.lsp.status_brief(),
        app.is_macro_recording(),
        app.terminal_scrollback_is_active(),
        dired_clipboard.as_deref(),
        dired_sort,
        dired_filter,
    );
    let status_style = Style::default().fg(app.theme.ui.gutter_current.into());
    let status_block = Block::default()
        .borders(Borders::ALL)
        .title(status_title(&app.status, status_area.width))
        .style(status_style)
        .border_style(Style::default().fg(app.theme.ui.minibuffer_annotation.into()));
    frame.render_widget(status_block, status_area);
    let status_inner = Block::default().borders(Borders::ALL).inner(status_area);
    let status_cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Min(1),
            Constraint::Length((status_right.chars().count() as u16).saturating_add(1)),
        ])
        .split(status_inner);
    frame.render_widget(
        Paragraph::new(status_left).style(status_style),
        status_cols[0],
    );
    frame.render_widget(
        Paragraph::new(status_right)
            .alignment(Alignment::Right)
            .style(status_style),
        status_cols[1],
    );

    let mut mini_input_area = None;
    if show_minibuffer {
        let mini_area = layout[1];
        if matches!(app.focus, Focus::Calendar(_)) {
            let mini_block = Block::default().borders(Borders::ALL).title("Agenda Date");
            let mini_inner = mini_block.inner(mini_area);
            frame.render_widget(mini_block, mini_area);
            if let Some(calendar) = &app.calendar_popup {
                draw_calendar_panel(frame, app, mini_inner, calendar.selected, calendar.today);
            }
        } else if minibuffer_has_completions {
            let mini_block = Block::default().borders(Borders::ALL).title("Minibuffer");
            let mini_inner = mini_block.inner(mini_area);
            frame.render_widget(mini_block, mini_area);

            let inner_mini = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Length(1), Constraint::Min(1)])
                .split(mini_inner);
            mini_input_area = Some(inner_mini[0]);

            let input = Paragraph::new(format!(
                "{}{}",
                app.minibuffer.prompt,
                minibuffer_display_input(app)
            ));
            frame.render_widget(input, inner_mini[0]);

            let max_rows = inner_mini[1].height as usize;
            let active_mode = match app.focus {
                Focus::Minibuffer(mode) => Some(mode),
                _ => None,
            };
            let preview = if matches!(active_mode, Some(MinibufferMode::FindFile)) {
                let total = app.find_file_virtual_count();
                let start = if app.minibuffer.selected >= max_rows {
                    app.minibuffer.selected + 1 - max_rows
                } else {
                    0
                };
                let end = (start + max_rows).min(total);
                (start..end)
                    .map(|idx| {
                        let selected = idx == app.minibuffer.selected;
                        let style = if selected {
                            Style::default()
                                .fg(app.theme.ui.minibuffer_selected_fg.into())
                                .bg(app.theme.ui.minibuffer_selected_bg.into())
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default()
                        };
                        if idx == 0 {
                            let line = Line::from(vec![
                                Span::styled(app.minibuffer.input.clone(), style),
                                Span::raw("  "),
                                Span::styled(
                                    "create file",
                                    if selected {
                                        style
                                    } else {
                                        Style::default().fg(app.theme.ui.minibuffer_annotation.into())
                                    },
                                ),
                            ]);
                            ListItem::new(line)
                        } else if let Some(candidate) = app.minibuffer.candidates.get(idx - 1) {
                            let line = Line::from(vec![
                                Span::styled(candidate.label.clone(), style),
                                Span::raw("  "),
                                Span::styled(
                                    candidate.annotation.clone(),
                                    if selected {
                                        style
                                    } else {
                                        Style::default().fg(app.theme.ui.minibuffer_annotation.into())
                                    },
                                ),
                            ]);
                            ListItem::new(line)
                        } else {
                            ListItem::new(Line::default())
                        }
                    })
                    .collect::<Vec<_>>()
            } else {
                let start = if app.minibuffer.selected >= max_rows {
                    app.minibuffer.selected + 1 - max_rows
                } else {
                    0
                };
                app.minibuffer
                    .candidates
                    .iter()
                    .skip(start)
                    .take(max_rows)
                    .enumerate()
                    .map(|(offset, candidate)| {
                        let idx = start + offset;
                        let selected = idx == app.minibuffer.selected;
                        let style = if selected {
                            Style::default()
                                .fg(app.theme.ui.minibuffer_selected_fg.into())
                                .bg(app.theme.ui.minibuffer_selected_bg.into())
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default()
                        };
                        let line = Line::from(vec![
                            Span::styled(candidate.label.clone(), style),
                            Span::raw("  "),
                            Span::styled(
                                candidate.annotation.clone(),
                                if selected {
                                    style
                                } else {
                                    Style::default().fg(app.theme.ui.minibuffer_annotation.into())
                                },
                            ),
                        ]);
                        ListItem::new(line)
                    })
                    .collect::<Vec<_>>()
            };
            frame.render_widget(List::new(preview), inner_mini[1]);
        } else {
            mini_input_area = Some(mini_area);
            let line = Paragraph::new(format!(
                "{}{}",
                app.minibuffer.prompt,
                minibuffer_display_input(app)
            ));
            frame.render_widget(line, mini_area);
        }
    }

    if app.diagnostics_panel {
        draw_diagnostics_panel(frame, app);
    }
    if let Some(lines) = &app.hover_overlay {
        draw_hover_overlay(frame, lines);
    }
    if app.completion_popup_is_visible() {
        if let Some(idx) = active_buffer_index.and_then(|idx| app.editor.buffers.get(idx)) {
            draw_completion_popup(
                frame,
                app,
                idx,
                active_text_area,
                active_cursor_line,
                active_cursor_col,
                active_viewport_top,
                active_viewport_left,
            );
        }
    }
    if app.is_leader_popup_visible() {
        draw_leader_popup(frame, app);
    }
    if app.is_dired_goto_pending() {
        draw_dired_goto_popup(frame, app);
    }
    if let Some(lines) = app.git_destructive_confirmation_lines() {
        draw_git_destructive_confirmation(frame, app, &lines);
    }
    match app.focus {
        Focus::Editor => {
            let Some(buffer) = active_buffer_index.and_then(|idx| app.editor.buffers.get(idx))
            else {
                return;
            };
            let shows_cursor = buffer.shows_editor_cursor() || buffer.is_terminal_mode();
            if !shows_cursor {
                return;
            }
            if buffer.is_terminal_mode() && app.terminal_scrollback_is_active() {
                // Scrollback highlights the selected rows instead.
                return;
            }
            let clamped_line = active_cursor_line.saturating_sub(active_viewport_top) as u16;
            let col = if buffer.is_terminal_mode() {
                active_cursor_col.saturating_sub(active_viewport_left)
            } else {
                char_col_to_screen_col(buffer, active_cursor_line, active_cursor_col)
                    .saturating_sub(active_viewport_left)
            } as u16;
            let x = active_text_area
                .x
                .saturating_add(col.min(active_text_area.width.saturating_sub(1)));
            let y = active_text_area
                .y
                .saturating_add(clamped_line.min(active_text_area.height.saturating_sub(1)));
            frame.set_cursor_position((x, y));
        }
        Focus::Minibuffer(_) => {
            if let Some(area) = mini_input_area {
                let x_off = UnicodeWidthStr::width(app.minibuffer.prompt.as_str()).saturating_add(
                    UnicodeWidthStr::width(
                        minibuffer_display_input(app)
                            .chars()
                            .take(app.minibuffer.cursor)
                            .collect::<String>()
                            .as_str(),
                    ),
                ) as u16;
                let x = area
                    .x
                    .saturating_add(x_off.min(area.width.saturating_sub(1)));
                frame.set_cursor_position((x, area.y));
            }
        }
        Focus::Calendar(_) => {}
    }
}

fn draw_git_destructive_confirmation(frame: &mut Frame, app: &App, lines: &[String]) {
    let max_line_width = lines
        .iter()
        .map(|line| UnicodeWidthStr::width(line.as_str()))
        .max()
        .unwrap_or(20);
    let width = (max_line_width as u16 + 4)
        .min(frame.area().width.saturating_sub(2))
        .max(24);
    let height = (lines.len() as u16 + 2)
        .min(frame.area().height.saturating_sub(2))
        .max(5);
    let frame_area = frame.area();
    let area = Rect {
        x: frame_area.x + frame_area.width.saturating_sub(width) / 2,
        y: frame_area.y + frame_area.height.saturating_sub(height) / 2,
        width,
        height,
    };
    let area = popup_area(frame, area);
    frame.render_widget(Clear, area);
    let block = Block::default()
        .title(" Confirm destructive Git operation ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(app.theme.ui.git_removed.into()));
    frame.render_widget(
        Paragraph::new(lines.join("\n"))
            .block(block)
            .wrap(ratatui::widgets::Wrap { trim: false }),
        area,
    );
}

fn minibuffer_display_input(app: &App) -> String {
    if app.minibuffer_input_is_sensitive() {
        "*".repeat(app.minibuffer.input.chars().count())
    } else {
        app.minibuffer.input.clone()
    }
}

fn dired_text(
    app: &App,
    state: &crate::editor::DiredState,
    cursor_line: usize,
    top: usize,
    height: usize,
) -> Text<'static> {
    if height == 0 {
        return Text::default();
    }
    if state.entries.is_empty() && top == 0 {
        return Text::from(Line::from(Span::styled(
            "(empty)",
            Style::default().fg(app.theme.ui.gutter_other.into()),
        )));
    }

    let rows = dired::build_rows_window(
        &state.entries,
        app.dired_show_details(),
        state.details_name_width(),
        top,
        height,
    );
    let lines = rows
        .into_iter()
        .enumerate()
        .map(|(idx, row)| {
            let row_style = if top + idx == cursor_line {
                Style::default()
                    .fg(app.theme.ui.minibuffer_selected_fg.into())
                    .bg(app.theme.ui.minibuffer_selected_bg.into())
            } else {
                Style::default()
            };
            let name_style = dired_name_style(app, row.style_key);
            let mut spans = vec![
                Span::styled(
                    row.mark.to_string(),
                    Style::default()
                        .fg(app.theme.ui.gutter_other.into())
                        .patch(row_style),
                ),
                Span::raw(" "),
                Span::styled(row.icon.to_string(), name_style.patch(row_style)),
                Span::raw(" "),
                Span::styled(row.name, name_style.patch(row_style)),
            ];
            if let Some(details) = row.details {
                spans.push(Span::styled(
                    details,
                    Style::default()
                        .fg(app.theme.ui.minibuffer_annotation.into())
                        .patch(row_style),
                ));
            }
            Line::from(spans).style(row_style)
        })
        .collect::<Vec<_>>();

    Text::from(lines)
}

fn agenda_text(
    app: &App,
    rows: &[AgendaRow],
    cursor_line: usize,
    top: usize,
    height: usize,
) -> Text<'static> {
    if height == 0 {
        return Text::default();
    }
    if rows.is_empty() && top == 0 {
        return Text::from(Line::from(Span::styled(
            "(no pending tasks)",
            Style::default().fg(app.theme.ui.gutter_other.into()),
        )));
    }

    let lines = rows
        .iter()
        .enumerate()
        .skip(top)
        .take(height)
        .map(|(idx, row)| {
            let row_style = if idx == cursor_line {
                Style::default()
                    .fg(app.theme.ui.minibuffer_selected_fg.into())
                    .bg(app.theme.ui.minibuffer_selected_bg.into())
            } else {
                Style::default()
            };
            match row {
                AgendaRow::Header(category) => Line::from(Span::styled(
                    category.clone(),
                    Style::default()
                        .fg(app.theme.syntax.markup.into())
                        .add_modifier(Modifier::BOLD)
                        .patch(row_style),
                ))
                .style(row_style),
                AgendaRow::Task(task) => {
                    let due = task.due_date.as_deref().unwrap_or("-");
                    let link = task
                        .link
                        .as_ref()
                        .map(crate::app::agenda::render_agenda_link_label)
                        .unwrap_or_else(|| "-".to_string());
                    let done_style = if task.done {
                        Style::default().add_modifier(Modifier::DIM)
                    } else {
                        Style::default()
                    };
                    Line::from(vec![
                        Span::styled(
                            if task.done { "[x] " } else { "[ ] " },
                            Style::default().patch(done_style).patch(row_style),
                        ),
                        Span::styled(
                            format!("{due:<10} "),
                            Style::default()
                                .fg(app.theme.syntax.constant.into())
                                .patch(done_style)
                                .patch(row_style),
                        ),
                        Span::styled(
                            format!(
                                "{:<7} ",
                                crate::app::agenda::agenda_priority_label(task.priority)
                            ),
                            Style::default()
                                .fg(app.theme.syntax.keyword.into())
                                .patch(done_style)
                                .patch(row_style),
                        ),
                        Span::styled(
                            format!("{:<13} ", task.category),
                            Style::default()
                                .fg(app.theme.syntax.ty.into())
                                .patch(done_style)
                                .patch(row_style),
                        ),
                        Span::styled(
                            task.description.clone(),
                            Style::default().patch(done_style).patch(row_style),
                        ),
                        Span::raw(" "),
                        Span::styled(
                            format!("[{link}]"),
                            Style::default()
                                .fg(app.theme.ui.minibuffer_annotation.into())
                                .patch(done_style)
                                .patch(row_style),
                        ),
                    ])
                    .style(row_style)
                }
            }
        })
        .collect::<Vec<_>>();

    Text::from(lines)
}

fn git_status_lines(
    app: &App,
    state: &crate::editor::GitStatusState,
    cursor_line: usize,
    top: usize,
    height: usize,
) -> Vec<Line<'static>> {
    if state.visible_row_indices.is_empty() {
        return vec![Line::from(Span::styled(
            "(no git changes)",
            Style::default().fg(app.theme.ui.gutter_other.into()),
        ))];
    }

    state.visible_row_indices[top.min(state.visible_row_indices.len())..]
        .iter()
        .take(height)
        .enumerate()
        .map(|(offset, row_idx)| {
            let idx = top + offset;
            let row = &state.rows[*row_idx];
            let row_style = if idx == cursor_line {
                Style::default()
                    .fg(app.theme.ui.minibuffer_selected_fg.into())
                    .bg(app.theme.ui.minibuffer_selected_bg.into())
            } else {
                Style::default()
            };
            match row {
                GitStatusRow::Header(text) => Line::from(Span::styled(
                    text.clone(),
                    Style::default()
                        .fg(app.theme.syntax.markup.into())
                        .add_modifier(Modifier::BOLD)
                        .patch(row_style),
                ))
                .style(row_style),
                GitStatusRow::Section { title, count } => {
                    let marker = if state.collapsed_sections.contains(title) {
                        "[+]"
                    } else {
                        "[-]"
                    };
                    Line::from(Span::styled(
                        format!("{marker} {title} ({count})"),
                        Style::default()
                            .fg(app.theme.ui.gutter_current.into())
                            .add_modifier(Modifier::BOLD)
                            .patch(row_style),
                    ))
                    .style(row_style)
                }
                GitStatusRow::File {
                    path,
                    source_path,
                    kind,
                    staged,
                } => {
                    let area = if *staged { "S" } else { "W" };
                    let spans = vec![
                        Span::styled(
                            format!("{area} "),
                            Style::default()
                                .fg(app.theme.ui.minibuffer_annotation.into())
                                .patch(row_style),
                        ),
                        Span::styled(
                            format!("{kind:?} "),
                            Style::default()
                                .fg(app.theme.syntax.keyword.into())
                                .patch(row_style),
                        ),
                        Span::styled(
                            match source_path {
                                Some(source) => {
                                    format!("{} -> {}", source.display(), path.display())
                                }
                                None => path.display().to_string(),
                            },
                            Style::default().patch(row_style),
                        ),
                    ];
                    Line::from(spans).style(row_style)
                }
                GitStatusRow::Stash { index, name, .. } => Line::from(Span::styled(
                    format!("stash@{{{index}}} {name}"),
                    Style::default()
                        .fg(app.theme.syntax.string.into())
                        .patch(row_style),
                ))
                .style(row_style),
                GitStatusRow::Commit { id, summary, .. } => {
                    let spans = vec![
                        Span::styled(
                            format!("{id} "),
                            Style::default()
                                .fg(app.theme.syntax.number.into())
                                .add_modifier(Modifier::BOLD)
                                .patch(row_style),
                        ),
                        Span::styled(
                            summary.clone(),
                            Style::default()
                                .fg(app.theme.syntax.variable.into())
                                .patch(row_style),
                        ),
                    ];
                    Line::from(spans).style(row_style)
                }
                GitStatusRow::Branch { name, current } => {
                    let marker = if *current { "* " } else { "  " };
                    let spans = vec![
                        Span::styled(
                            marker,
                            Style::default()
                                .fg(app.theme.syntax.keyword.into())
                                .add_modifier(Modifier::BOLD)
                                .patch(row_style),
                        ),
                        Span::styled(
                            name.clone(),
                            Style::default()
                                .fg(app.theme.syntax.function.into())
                                .patch(row_style),
                        ),
                    ];
                    Line::from(spans).style(row_style)
                }
                GitStatusRow::Message(text) => Line::from(Span::styled(
                    text.clone(),
                    Style::default()
                        .fg(app.theme.ui.minibuffer_annotation.into())
                        .patch(row_style),
                ))
                .style(row_style),
                GitStatusRow::Error(text) => Line::from(Span::styled(
                    format!("Error: {text}"),
                    Style::default()
                        .fg(app.theme.syntax.constant.into())
                        .add_modifier(Modifier::BOLD)
                        .patch(row_style),
                ))
                .style(row_style),
            }
        })
        .collect()
}

/// The latest message belongs in the border: it stays visible without taking a
/// row or competing with the status fields.
fn status_title(status: &str, area_width: u16) -> String {
    let message = status.split_whitespace().collect::<Vec<_>>().join(" ");
    if message.is_empty() || message == "Ready" {
        return "Status".to_string();
    }
    let title = format!("Status: {message}");
    let available = usize::from(area_width.saturating_sub(2));
    if UnicodeWidthStr::width(title.as_str()) <= available {
        return title;
    }
    let mut width = 1;
    let mut short = title
        .chars()
        .take_while(|ch| {
            width += char_width(*ch);
            width <= available
        })
        .collect::<String>();
    short.push('…');
    short
}

fn git_diff_lines(
    app: &App,
    buffer: &Buffer,
    cursor_line: usize,
    top: usize,
    height: usize,
) -> Vec<Line<'static>> {
    let end = top.saturating_add(height).min(buffer.text.len_lines());
    (top..end)
        .map(|idx| {
            let line = buffer.text.line(idx);
            let row_style = if idx == cursor_line {
                Style::default().bg(app.theme.ui.selection_bg.into())
            } else {
                Style::default()
            };
            let text = line.to_string();
            let text = text.strip_suffix('\n').unwrap_or(&text);
            let style = if text.starts_with("diff --git ") {
                Style::default()
                    .fg(app.theme.ui.gutter_current.into())
                    .add_modifier(Modifier::BOLD)
            } else if text.starts_with("@@") {
                Style::default()
                    .fg(app.theme.syntax.keyword.into())
                    .add_modifier(Modifier::BOLD)
            } else if text.starts_with('+') && !text.starts_with("+++") {
                Style::default().fg(app.theme.syntax.string.into())
            } else if text.starts_with('-') && !text.starts_with("---") {
                Style::default().fg(app.theme.syntax.keyword.into())
            } else if text.starts_with("--- ") || text.starts_with("+++ ") {
                Style::default().fg(app.theme.syntax.comment.into())
            } else {
                Style::default().fg(app.theme.syntax.variable.into())
            };
            Line::from(Span::styled(expand_tabs(text, 0), style.patch(row_style))).style(row_style)
        })
        .collect()
}

/// Renders blame rows directly from `GitBlameState`, one row per buffer line and
/// only for the visible window. Blame has its own columns, so it cannot reuse the
/// diff renderer: a blamed line starting with `-` or `@@` is ordinary source, not
/// a diff marker.
fn git_blame_lines(
    app: &App,
    state: &GitBlameState,
    cursor_line: usize,
    top: usize,
    height: usize,
) -> Vec<Line<'static>> {
    let end = top.saturating_add(height).min(state.rows.len());
    let cursor_commit = state.rows.get(cursor_line).map(|row| row.commit.as_str());
    (top..end)
        .map(|idx| {
            let row = &state.rows[idx];
            let row_style = if idx == cursor_line {
                Style::default().bg(app.theme.ui.selection_bg.into())
            } else {
                Style::default()
            };
            let columns = row.columns();
            let text_col = BLAME_COMMIT_WIDTH
                + 1
                + BLAME_AUTHOR_WIDTH
                + 1
                + BLAME_SUMMARY_WIDTH
                + BLAME_SEPARATOR.len();
            // The cursor row's commit is highlighted on every line it owns, so
            // `n`/`p` commit navigation shows the extent of the jump target.
            let same_commit = cursor_commit == Some(row.commit.as_str());
            let commit_style = if row.is_uncommitted() {
                Style::default()
                    .fg(app.theme.ui.git_modified.into())
                    .add_modifier(Modifier::ITALIC)
            } else if same_commit {
                Style::default()
                    .fg(app.theme.ui.gutter_current.into())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(app.theme.syntax.constant.into())
            };
            let spans = vec![
                Span::styled(columns.commit, commit_style.patch(row_style)),
                Span::styled(" ", row_style),
                Span::styled(
                    columns.author,
                    Style::default()
                        .fg(app.theme.syntax.function.into())
                        .patch(row_style),
                ),
                Span::styled(" ", row_style),
                Span::styled(
                    columns.summary,
                    Style::default()
                        .fg(app.theme.syntax.comment.into())
                        .patch(row_style),
                ),
                Span::styled(
                    BLAME_SEPARATOR,
                    Style::default()
                        .fg(app.theme.syntax.punctuation_special.into())
                        .patch(row_style),
                ),
                Span::styled(
                    expand_tabs(&columns.text, text_col),
                    Style::default()
                        .fg(app.theme.syntax.variable.into())
                        .patch(row_style),
                ),
            ];
            Line::from(spans).style(row_style)
        })
        .collect()
}

fn keybindings_text(
    app: &App,
    rows: &[KeybindingsRow],
    cursor_line: usize,
    top: usize,
    height: usize,
) -> Text<'static> {
    let lines = rows
        .iter()
        .enumerate()
        .skip(top)
        .take(height)
        .map(|(idx, row)| {
            let row_style = if idx == cursor_line {
                Style::default().bg(app.theme.ui.selection_bg.into())
            } else {
                Style::default()
            };
            let spans = match row {
                KeybindingsRow::Title(title) => vec![Span::styled(
                    title.clone(),
                    Style::default()
                        .fg(app.theme.syntax.markup.into())
                        .add_modifier(Modifier::BOLD)
                        .patch(row_style),
                )],
                KeybindingsRow::Section(title) => vec![Span::styled(
                    title.clone(),
                    Style::default()
                        .fg(app.theme.ui.gutter_current.into())
                        .add_modifier(Modifier::BOLD)
                        .patch(row_style),
                )],
                KeybindingsRow::Entry {
                    keys,
                    description,
                    key_width,
                } => {
                    let (keys, description) =
                        keybindings_entry_columns(keys, description, *key_width);
                    vec![
                        Span::styled(
                            keys,
                            Style::default()
                                .fg(app.theme.syntax.keyword.into())
                                .patch(row_style),
                        ),
                        Span::styled(
                            description,
                            Style::default()
                                .fg(app.theme.syntax.variable.into())
                                .patch(row_style),
                        ),
                    ]
                }
                KeybindingsRow::Note(_) => vec![Span::styled(
                    keybindings_row_text(row),
                    Style::default()
                        .fg(app.theme.syntax.comment.into())
                        .add_modifier(Modifier::ITALIC)
                        .patch(row_style),
                )],
                KeybindingsRow::Blank => vec![Span::styled(String::new(), row_style)],
            };
            Line::from(spans).style(row_style)
        })
        .collect::<Vec<_>>();
    Text::from(lines)
}

fn dired_name_style(app: &App, style_key: DiredStyleKey) -> Style {
    let color = match style_key {
        DiredStyleKey::Directory => app.theme.syntax.tag,
        DiredStyleKey::Rust => app.theme.syntax.keyword,
        DiredStyleKey::Python => app.theme.syntax.function,
        DiredStyleKey::Markdown => app.theme.syntax.markup,
        DiredStyleKey::JsTs => app.theme.syntax.number,
        DiredStyleKey::Data => app.theme.syntax.constant,
        DiredStyleKey::Markup => app.theme.syntax.tag,
        DiredStyleKey::Default => app.theme.syntax.variable,
    };
    Style::default().fg(color.into())
}

fn draw_leader_popup(frame: &mut Frame, app: &App) {
    let entries = app.leader_popup_entries();
    let width = 50u16.min(frame.area().width.saturating_sub(2));
    let height = (entries.len() as u16 + 2)
        .min(frame.area().height.saturating_sub(2))
        .max(3);
    let area = Rect {
        x: frame
            .area()
            .x
            .saturating_add(frame.area().width.saturating_sub(width + 1)),
        y: frame
            .area()
            .y
            .saturating_add(frame.area().height.saturating_sub(height + 4)),
        width,
        height,
    };
    let area = popup_area(frame, area);
    frame.render_widget(Clear, area);
    let block = Block::default()
        .title(app.leader_popup_title())
        .borders(Borders::ALL)
        .border_style(Style::default().fg(app.theme.ui.gutter_other.into()));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let items = entries
        .into_iter()
        .take(inner.height as usize)
        .map(|line| {
            ListItem::new(Span::styled(
                line,
                Style::default().fg(app.theme.ui.gutter_current.into()),
            ))
        })
        .collect::<Vec<_>>();
    frame.render_widget(List::new(items), inner);
}

fn draw_dired_goto_popup(frame: &mut Frame, app: &App) {
    let items = app
        .dired_goto_popup_entries()
        .into_iter()
        .map(|line| {
            Line::styled(
                line,
                Style::default().fg(app.theme.ui.gutter_current.into()),
            )
        })
        .collect::<Vec<_>>();
    let content_width = items.iter().map(Line::width).max().unwrap_or(0);
    let width = u16::try_from(content_width + 2)
        .unwrap_or(u16::MAX)
        .max(36)
        .min(frame.area().width.saturating_sub(2));
    let height = u16::try_from(items.len() + 2)
        .unwrap_or(u16::MAX)
        .min(frame.area().height.saturating_sub(2));
    let area = Rect {
        x: frame
            .area()
            .x
            .saturating_add(frame.area().width.saturating_sub(width + 1)),
        y: frame
            .area()
            .y
            .saturating_add(frame.area().height.saturating_sub(height + 4)),
        width,
        height,
    };
    frame.render_widget(Clear, area);
    let block = Block::default()
        .title("Dired Goto")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(app.theme.ui.gutter_other.into()));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    frame.render_widget(List::new(items), inner);
}

fn draw_calendar_panel(frame: &mut Frame, app: &App, area: Rect, selected: Date, today: Date) {
    let mut events = CalendarEventStore::default();
    events.add(
        today,
        Style::default()
            .fg(app.theme.syntax.constant.into())
            .add_modifier(Modifier::BOLD),
    );
    events.add(
        selected,
        Style::default()
            .fg(app.theme.ui.minibuffer_selected_fg.into())
            .bg(app.theme.ui.minibuffer_selected_bg.into())
            .add_modifier(Modifier::BOLD),
    );

    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(2),
        ])
        .split(area);
    let title = Paragraph::new(format!(
        "Selected {}",
        crate::app::agenda::format_agenda_date(selected)
    ))
    .alignment(Alignment::Center);
    frame.render_widget(title, sections[0]);
    let monthly = Monthly::new(selected, events)
        .show_surrounding(Style::default().fg(app.theme.ui.gutter_other.into()))
        .show_month_header(Style::default().add_modifier(Modifier::BOLD))
        .show_weekdays_header(Style::default().fg(app.theme.ui.minibuffer_annotation.into()))
        .default_style(Style::default().fg(app.theme.syntax.variable.into()));
    frame.render_widget(monthly, sections[1]);
    frame.render_widget(
        Paragraph::new("Arrows move  Enter accept  Backspace clear  Esc cancel")
            .alignment(Alignment::Center)
            .style(Style::default().fg(app.theme.ui.minibuffer_annotation.into())),
        sections[2],
    );
}

fn draw_secondary_cursors(
    frame: &mut Frame,
    buffer: &Buffer,
    viewport_top: usize,
    viewport_left: usize,
    text_area: Rect,
    cursors: &[usize],
    cursor_bg: ratatui::style::Color,
    cursor_fg: ratatui::style::Color,
) {
    if cursors.is_empty() {
        return;
    }

    let buf = frame.buffer_mut();
    for &cursor in cursors {
        let (line, col) = buffer.line_col_for_cursor(cursor);
        if line < viewport_top {
            continue;
        }
        let y_off = line - viewport_top;
        let col = char_col_to_screen_col(buffer, line, col);
        if col < viewport_left {
            continue;
        }
        let col = col - viewport_left;
        if y_off as u16 >= text_area.height || col as u16 >= text_area.width {
            continue;
        }
        let x = text_area.x + col as u16;
        let y = text_area.y + y_off as u16;
        if let Some(cell) = buf.cell_mut((x, y)) {
            cell.set_bg(cursor_bg);
            cell.set_fg(cursor_fg);
        }
    }
}

fn draw_selection_overlay(
    frame: &mut Frame,
    buffer: &Buffer,
    viewport_top: usize,
    viewport_left: usize,
    text_area: Rect,
    highlight: ratatui::style::Color,
) {
    let ranges = buffer.selection_ranges();
    draw_ranges_overlay(
        frame,
        buffer,
        &ranges,
        viewport_top,
        viewport_left,
        text_area,
        highlight,
    );
}

/// Intersect an inclusive document line range with the half-open viewport before
/// walking it. Traversal must depend on viewport height, not selection length.
fn visible_overlay_lines(
    start_line: usize,
    end_line: usize,
    viewport_top: usize,
    height: u16,
) -> std::ops::Range<usize> {
    start_line.max(viewport_top)
        ..end_line
            .saturating_add(1)
            .min(viewport_top.saturating_add(usize::from(height)))
}

fn draw_ranges_overlay(
    frame: &mut Frame,
    buffer: &Buffer,
    ranges: &[(usize, usize)],
    viewport_top: usize,
    viewport_left: usize,
    text_area: Rect,
    highlight: ratatui::style::Color,
) {
    if buffer.len_chars() == 0 || text_area.is_empty() {
        return;
    }
    let viewport_right = viewport_left.saturating_add(usize::from(text_area.width));
    let buf = frame.buffer_mut();
    for &(sel_start, sel_end) in ranges {
        let sel_start = sel_start.min(buffer.len_chars());
        let sel_end = sel_end.min(buffer.len_chars());
        if sel_start >= sel_end {
            continue;
        }
        let start_line = buffer.text.char_to_line(sel_start);
        let end_line = buffer.text.char_to_line(sel_end.saturating_sub(1));
        for line_idx in visible_overlay_lines(start_line, end_line, viewport_top, text_area.height)
        {
            let y_off = line_idx - viewport_top;

            let line_start = buffer.text.line_to_char(line_idx);
            let line_end = buffer.text.line_to_char(line_idx + 1);
            let sel_line_start = sel_start.max(line_start);
            let sel_line_end = sel_end.min(line_end);
            let col_start = sel_line_start.saturating_sub(line_start);
            let col_end = sel_line_end.saturating_sub(line_start);
            let visual_start = char_col_to_screen_col(buffer, line_idx, col_start);
            let visual_end = char_col_to_screen_col(buffer, line_idx, col_end);
            // Both offsets are bounded before narrowing to terminal coordinates.
            for col in visual_start.max(viewport_left)..visual_end.min(viewport_right) {
                let visible_col = col - viewport_left;
                let x = text_area.x + visible_col as u16;
                let y = text_area.y + y_off as u16;
                if let Some(cell) = buf.cell_mut((x, y)) {
                    cell.set_bg(highlight);
                }
            }
        }
    }
}
fn draw_jump_labels(
    frame: &mut Frame,
    app: &App,
    buffer: &Buffer,
    viewport_top: usize,
    viewport_left: usize,
    gutter_area: Rect,
    text_area: Rect,
) {
    let filtered = app.filtered_jump_targets();
    let buf = frame.buffer_mut();
    if app.jump_is_line_mode() {
        for target in filtered {
            if target.line < viewport_top {
                continue;
            }
            let y_off = target.line - viewport_top;
            if y_off as u16 >= gutter_area.height {
                continue;
            }
            let x = gutter_area.x;
            let y = gutter_area.y + y_off as u16;
            let style = Style::default()
                .fg(app.theme.ui.jump_hint_fg.into())
                .bg(app.theme.ui.jump_hint_bg.into())
                .add_modifier(Modifier::BOLD);
            buf.set_stringn(x, y, target.hint, gutter_area.width as usize, style);
        }
        return;
    }
    for target in filtered {
        if target.line < viewport_top {
            continue;
        }
        let y_off = target.line - viewport_top;
        if y_off >= usize::from(text_area.height) {
            continue;
        }
        let screen_col = char_col_to_screen_col(buffer, target.line, target.col);
        if screen_col < viewport_left {
            continue;
        }
        let visible_col = screen_col - viewport_left;
        let x = text_area.x + visible_col as u16;
        let y = text_area.y + y_off as u16;
        if x >= text_area.x + text_area.width {
            continue;
        }
        let style = Style::default()
            .fg(app.theme.ui.jump_hint_fg.into())
            .bg(app.theme.ui.jump_hint_bg.into())
            .add_modifier(Modifier::BOLD);
        buf.set_stringn(x, y, target.hint, text_area.width as usize, style);
    }
}

fn draw_hover_overlay(frame: &mut Frame, lines: &[String]) {
    let area = popup_area(frame, centered_rect(frame.area(), 90, 12));
    frame.render_widget(Clear, area);
    let block = Block::default().title("Hover").borders(Borders::ALL);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let items = lines
        .iter()
        .take(inner.height as usize)
        .map(|line| ListItem::new(line.clone()))
        .collect::<Vec<_>>();
    frame.render_widget(List::new(items), inner);
}

fn draw_inline_lsp_annotations(
    frame: &mut Frame,
    app: &App,
    buffer: &Buffer,
    viewport_top: usize,
    viewport_left: usize,
    text_area: Rect,
) {
    let buf = frame.buffer_mut();
    for diag in app.current_inline_diagnostics() {
        // The server may still be describing a longer, earlier version.
        if diag.line < viewport_top || diag.line >= buffer.line_count() {
            continue;
        }
        let y_off = diag.line - viewport_top;
        if y_off >= usize::from(text_area.height) {
            continue;
        }
        let line_char_len = visible_line_char_len(buffer, diag.line);
        let start_col = diag.col.min(line_char_len);
        let end_col = start_col
            .saturating_add(1)
            .min(line_char_len.saturating_add(1));
        let start_visual = char_col_to_screen_col(buffer, diag.line, start_col);
        let end_visual = char_col_to_screen_col(buffer, diag.line, end_col).max(start_visual + 1);
        let severity_color = match diag.severity {
            1 => app.theme.syntax.keyword,
            2 => app.theme.syntax.number,
            _ => app.theme.ui.gutter_other,
        };
        for col in start_visual.max(viewport_left)..end_visual {
            let visible_col = col - viewport_left;
            if visible_col >= usize::from(text_area.width) {
                break;
            }
            if let Some(cell) =
                buf.cell_mut((text_area.x + visible_col as u16, text_area.y + y_off as u16))
            {
                cell.set_style(
                    Style::default()
                        .fg(severity_color.into())
                        .add_modifier(Modifier::UNDERLINED),
                );
            }
        }
    }

    let mut line_notes = Vec::new();
    for diag in app.current_inline_diagnostics() {
        line_notes.push((
            diag.line,
            format!(
                "{} {}",
                match diag.severity {
                    1 => "E",
                    2 => "W",
                    3 => "I",
                    _ => "H",
                },
                diag.message
            ),
            match diag.severity {
                1 => app.theme.syntax.keyword,
                2 => app.theme.syntax.number,
                _ => app.theme.ui.gutter_other,
            },
        ));
    }
    for hint in app.current_inline_inlay_hints() {
        let mut label = String::new();
        if hint.padding_left {
            label.push(' ');
        }
        label.push_str(&hint.label);
        if hint.padding_right {
            label.push(' ');
        }
        line_notes.push((hint.line, label, app.theme.ui.gutter_other));
    }

    line_notes.sort_by(|a, b| a.0.cmp(&b.0));
    let mut rendered_lines = std::collections::HashSet::new();
    for (line, label, color) in line_notes {
        if line < viewport_top || line >= buffer.line_count() || !rendered_lines.insert(line) {
            continue;
        }
        let y_off = line - viewport_top;
        if y_off >= usize::from(text_area.height) {
            continue;
        }
        let line_char_len = visible_line_char_len(buffer, line);
        let line_visual_end = char_col_to_screen_col(buffer, line, line_char_len);
        if line_visual_end < viewport_left {
            continue;
        }
        let visible_col = line_visual_end
            .saturating_sub(viewport_left)
            .saturating_add(1);
        if visible_col >= usize::from(text_area.width) {
            continue;
        }
        buf.set_stringn(
            text_area.x + visible_col as u16,
            text_area.y + y_off as u16,
            label,
            text_area.width.saturating_sub(visible_col as u16) as usize,
            Style::default().fg(color.into()).add_modifier(Modifier::DIM),
        );
    }
}

fn draw_completion_popup(
    frame: &mut Frame,
    app: &App,
    buffer: &Buffer,
    text_area: Rect,
    cursor_line: usize,
    cursor_col: usize,
    viewport_top: usize,
    viewport_left: usize,
) {
    let Some(items) = app.completion_popup() else {
        return;
    };
    if items.is_empty() {
        return;
    }
    if text_area.width < 8 || text_area.height < 3 {
        return;
    }

    let visible_rows = items.len().min(8);
    let selected = app
        .completion_popup_selected()
        .min(items.len().saturating_sub(1));
    let start = selected.saturating_sub(visible_rows.saturating_sub(1));
    let end = (start + visible_rows).min(items.len());
    let popup_items = &items[start..end];
    let max_width = text_area.width.saturating_sub(1).max(8) as usize;
    let width = popup_items
        .iter()
        .map(|item| item.label.len() + item.detail.len() + 3)
        .max()
        .unwrap_or(16)
        .min(max_width)
        .max(8) as u16;
    let height = popup_items.len() as u16 + 2;
    let cursor_screen_col = char_col_to_screen_col(buffer, cursor_line, cursor_col)
        .saturating_sub(viewport_left) as u16;
    let mut x = text_area.x + cursor_screen_col.min(text_area.width.saturating_sub(1));
    if x + width > text_area.x + text_area.width {
        x = text_area.x + text_area.width.saturating_sub(width);
    }
    let cursor_screen_row = cursor_line.saturating_sub(viewport_top) as u16;
    let below_y = text_area.y + cursor_screen_row.saturating_add(1);
    let y = if below_y + height <= text_area.y + text_area.height {
        below_y
    } else {
        text_area
            .y
            .saturating_add(cursor_screen_row.saturating_sub(height))
    };
    let area = Rect {
        x,
        y,
        width,
        height,
    };
    let area = popup_area(frame, area);
    frame.render_widget(Clear, area);
    let block = Block::default()
        .title("Completion")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(app.theme.ui.gutter_other.into()));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let lines = popup_items
        .iter()
        .enumerate()
        .map(|(idx, item)| {
            let actual_idx = start + idx;
            let selected_style = if actual_idx == selected {
                Style::default()
                    .fg(app.theme.ui.minibuffer_selected_fg.into())
                    .bg(app.theme.ui.minibuffer_selected_bg.into())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            ListItem::new(Line::from(vec![
                Span::styled(item.label.clone(), selected_style),
                Span::raw(" "),
                Span::styled(
                    item.detail.clone(),
                    Style::default()
                        .fg(app.theme.ui.minibuffer_annotation.into())
                        .patch(selected_style),
                ),
            ]))
        })
        .collect::<Vec<_>>();
    frame.render_widget(List::new(lines), inner);
}

fn visible_line_char_len(buffer: &Buffer, line: usize) -> usize {
    let mut len = buffer.text.line(line).len_chars();
    if len > 0 {
        let end = buffer.text.line_to_char(line) + len - 1;
        let ch = buffer.text.char(end);
        if ch == '\n' || ch == '\r' {
            len -= 1;
            if len > 0 {
                let end = buffer.text.line_to_char(line) + len - 1;
                if buffer.text.char(end) == '\r' {
                    len -= 1;
                }
            }
        }
    }
    len
}

fn draw_diagnostics_panel(frame: &mut Frame, app: &App) {
    let area = Rect {
        x: frame.area().x + frame.area().width.saturating_sub(50),
        y: frame.area().y + 1,
        width: 48.min(frame.area().width.saturating_sub(2)),
        height: frame.area().height.saturating_sub(3),
    };
    let area = popup_area(frame, area);
    frame.render_widget(Clear, area);
    let block = Block::default().title("Diagnostics").borders(Borders::ALL);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let diagnostics = app.current_buffer_diagnostic_items();
    let items = diagnostics
        .into_iter()
        .take(inner.height as usize)
        .map(|diag| {
            let sev = match diag.severity {
                1 => "E",
                2 => "W",
                3 => "I",
                _ => "H",
            };
            ListItem::new(format!(
                "{} {}:{} {}",
                sev,
                diag.line + 1,
                diag.col + 1,
                diag.message
            ))
        })
        .collect::<Vec<_>>();
    frame.render_widget(List::new(items), inner);
}

fn centered_rect(area: Rect, width_pct: u16, height: u16) -> Rect {
    let w = ((area.width as u32 * width_pct as u32) / 100) as u16;
    let w = w.min(area.width.saturating_sub(2)).max(10);
    let h = height.min(area.height.saturating_sub(2)).max(3);
    Rect {
        x: area.x + (area.width.saturating_sub(w)) / 2,
        y: area.y + (area.height.saturating_sub(h)) / 2,
        width: w,
        height: h,
    }
}

fn git_gutter_color(app: &App, mark: GutterMark) -> Color {
    match mark {
        GutterMark::Added => app.theme.ui.git_added,
        GutterMark::Modified => app.theme.ui.git_modified,
        GutterMark::Deleted => app.theme.ui.git_removed,
    }
    .into()
}

/// Paints a background over already-rendered rows, including empty cells.
/// `start`/`end` are inclusive absolute document rows.
fn highlight_rows(
    frame: &mut Frame,
    area: Rect,
    viewport_top: usize,
    start: usize,
    end: usize,
    bg: Color,
) {
    let buf = frame.buffer_mut();
    for y_off in 0..area.height {
        let row = viewport_top + y_off as usize;
        if row < start || row > end {
            continue;
        }
        for x_off in 0..area.width {
            if let Some(cell) = buf.cell_mut((area.x + x_off, area.y + y_off)) {
                cell.set_bg(bg);
            }
        }
    }
}

fn inset_rect(area: Rect, horizontal: u16, vertical: u16) -> Rect {
    let twice_horizontal = horizontal.saturating_mul(2);
    let twice_vertical = vertical.saturating_mul(2);
    if area.width <= twice_horizontal || area.height <= twice_vertical {
        return area;
    }
    Rect {
        x: area.x.saturating_add(horizontal),
        y: area.y.saturating_add(vertical),
        width: area.width.saturating_sub(twice_horizontal),
        height: area.height.saturating_sub(twice_vertical),
    }
}

fn status_left_text(
    buffer_name: &str,
    git_branch: Option<&str>,
    lsp_brief: &str,
    macro_recording: bool,
    terminal_scrollback: bool,
    dired_clipboard: Option<&str>,
    dired_sort: Option<&str>,
    dired_filter: Option<&str>,
) -> String {
    let mut status = match git_branch {
        Some(branch) => format!(" {} | {} | {}", buffer_name, branch, lsp_brief),
        None => format!(" {} | {}", buffer_name, lsp_brief),
    };
    if macro_recording {
        status.push_str(" | REC");
    }
    if terminal_scrollback {
        status.push_str(" | SCROLLBACK");
    }
    if let Some(indicator) = dired_clipboard {
        status.push_str(" | ");
        status.push_str(indicator);
    }
    if let Some(sort) = dired_sort {
        status.push_str(" | sort:");
        status.push_str(sort);
    }
    if let Some(filter) = dired_filter {
        status.push_str(" | filter:");
        status.push_str(filter);
    }
    status
}

#[cfg(test)]
mod tests {
    use super::{
        agenda_text, dired_text, draw, draw_ranges_overlay, draw_selection_overlay,
        git_blame_lines, git_diff_lines, keybindings_text, status_left_text, visible_overlay_lines,
    };
    use crate::app::App;
    use crate::app::git_workflow::BlameLine;
    use crate::editor::{
        AgendaPriority, AgendaRow, AgendaTask, Buffer, DiredEntry, DiredState, GitBlameState,
        GitTarget, KeybindingsRow, MajorMode,
    };
    use crate::text_metrics::char_col_to_screen_col;
    use ratatui::{Terminal, backend::TestBackend, layout::Rect, style::Color};
    use ropey::Rope;
    use std::fs;
    use std::path::PathBuf;

    #[test]
    fn screen_col_counts_wide_characters() {
        let mut buffer = Buffer::empty_for_path(1, PathBuf::from("wide.txt"));
        buffer.text = Rope::from_str("a😀b\n");
        assert_eq!(char_col_to_screen_col(&buffer, 0, 2), 3);
    }

    #[test]
    fn regex_preview_is_painted_and_removed_on_escape() {
        use crate::app::CommandId;
        use crate::frontend::{FrontendCommand, FrontendController};
        use crate::keys::{Key, KeyModifiers, KeyPress};
        let mut app = App::new().unwrap();
        app.editor.current_mut().text = Rope::from_str("foo bar foo");
        app.editor.current_mut().set_primary_selection(0, 11);
        app.dispatch(FrontendCommand::Execute(CommandId::MultiCursorRegex));
        let mut terminal = Terminal::new(TestBackend::new(40, 10)).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        for ch in "foo".chars() {
            app.dispatch(FrontendCommand::Key(KeyPress::new(
                Key::Char(ch),
                KeyModifiers::NONE,
            )));
        }
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let highlight: Color = app.theme.ui.jump_hint_bg.into();
        let cells = terminal.backend().buffer();
        let x = super::EDITOR_HORIZONTAL_PADDING;
        assert_eq!(cells[(x, 0)].bg, highlight);
        assert_eq!(cells[(x + 2, 0)].bg, highlight);
        assert_eq!(cells[(x + 8, 0)].bg, highlight);
        assert_ne!(cells[(x + 4, 0)].bg, highlight);
        app.dispatch(FrontendCommand::Key(KeyPress::new(
            Key::Esc,
            KeyModifiers::NONE,
        )));
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        assert_ne!(terminal.backend().buffer()[(x, 0)].bg, highlight);
    }

    #[test]
    fn screen_col_expands_tabs() {
        let mut buffer = Buffer::empty_for_path(2, PathBuf::from("tabs.txt"));
        buffer.text = Rope::from_str("\tX\n");
        assert_eq!(char_col_to_screen_col(&buffer, 0, 1), 4);
        assert_eq!(char_col_to_screen_col(&buffer, 0, 2), 5);
    }

    #[test]
    fn overlay_line_traversal_is_bounded_by_the_viewport() {
        assert_eq!(
            visible_overlay_lines(0, 1_000_000, 500_000, 3),
            500_000..500_003
        );
        assert_eq!(
            visible_overlay_lines(500_001, 500_001, 500_000, 3),
            500_001..500_002
        );
        assert_eq!(
            visible_overlay_lines(0, 500_000, 500_000, 3),
            500_000..500_001
        );
        assert_eq!(visible_overlay_lines(0, 499_999, 500_000, 3).count(), 0);
        assert_eq!(
            visible_overlay_lines(565_536, 565_536, 500_000, 3).count(),
            0
        );
        assert_eq!(visible_overlay_lines(0, 1_000_000, 500_000, 0).count(), 0);
        assert_eq!(
            visible_overlay_lines(0, usize::MAX, usize::MAX - 2, 3).count(),
            2
        );
    }

    fn assert_overlay_cells(
        buffer: &Buffer,
        viewport_top: usize,
        viewport_left: usize,
        area: Rect,
        highlighted: &[(u16, u16)],
    ) {
        // Exercise the actual selection and replacement-match drawing paths.
        // Also check cells outside the text surface so clipping cannot silently
        // overwrite another pane, gutter, or status row.
        for selection in [true, false] {
            let mut terminal = Terminal::new(TestBackend::new(12, 6)).expect("terminal");
            terminal
                .draw(|frame| {
                    if selection {
                        draw_selection_overlay(
                            frame,
                            buffer,
                            viewport_top,
                            viewport_left,
                            area,
                            Color::Red,
                        );
                    } else {
                        draw_ranges_overlay(
                            frame,
                            buffer,
                            &buffer.selection_ranges(),
                            viewport_top,
                            viewport_left,
                            area,
                            Color::Red,
                        );
                    }
                })
                .expect("draw overlay");
            for y in 0..6 {
                for x in 0..12 {
                    assert_eq!(
                        terminal.backend().buffer()[(x, y)].bg == Color::Red,
                        highlighted.contains(&(x, y)),
                        "cell ({x}, {y}), selection={selection}"
                    );
                }
            }
        }
    }

    #[test]
    fn overlays_clip_large_selections_and_do_not_wrap_offscreen_rows() {
        let mut buffer = Buffer::empty_for_path(3, PathBuf::from("large.txt"));
        buffer.text = Rope::from_str(&"ab\n".repeat(140_000));
        let area = Rect::new(2, 1, 4, 2);

        buffer.set_primary_selection(0, buffer.len_chars());
        assert_overlay_cells(&buffer, 70_000, 0, area, &[(2, 1), (3, 1), (2, 2), (3, 2)]);

        // An offset of 65,536 rows used to wrap to row zero on narrowing to u16.
        let offscreen = buffer.text.line_to_char(135_536);
        buffer.set_primary_selection(offscreen, offscreen + 2);
        assert_overlay_cells(&buffer, 70_000, 0, area, &[]);

        buffer.set_primary_selection(0, 2);
        assert_overlay_cells(&buffer, 70_000, 0, area, &[]);
    }

    #[test]
    fn overlays_do_not_wrap_offscreen_columns() {
        let mut buffer = Buffer::empty_for_path(4, PathBuf::from("long-line.txt"));
        buffer.text = Rope::from_str(&"x".repeat(70_000));
        buffer.set_primary_selection(65_536, 65_538);
        let area = Rect::new(2, 1, 4, 2);
        assert_overlay_cells(&buffer, 0, 0, area, &[]);
        assert_overlay_cells(&buffer, 0, 65_536, area, &[(2, 1), (3, 1)]);
    }

    #[test]
    fn overlays_preserve_partial_rows_tabs_wide_characters_and_exclusive_ends() {
        let mut buffer = Buffer::empty_for_path(5, PathBuf::from("unicode.txt"));
        buffer.text = Rope::from_str("a\t😀bc\nnext\nlast");
        let area = Rect::new(2, 1, 4, 2);
        buffer.set_primary_selection(1, 8);
        assert_overlay_cells(
            &buffer,
            0,
            0,
            area,
            &[(3, 1), (4, 1), (5, 1), (2, 2), (3, 2)],
        );
        assert_overlay_cells(&buffer, 0, 3, area, &[(2, 1), (3, 1), (4, 1), (5, 1)]);

        // Ending at the next line's start must not paint any of that next line.
        buffer.set_primary_selection(1, 6);
        assert_overlay_cells(&buffer, 0, 0, area, &[(3, 1), (4, 1), (5, 1)]);

        buffer.set_primary_selection(11, buffer.len_chars());
        assert_overlay_cells(&buffer, 2, 0, area, &[(2, 1), (3, 1), (4, 1), (5, 1)]);
        assert_overlay_cells(&buffer, 2, 0, Rect::new(2, 1, 4, 0), &[]);
        assert_overlay_cells(&buffer, 2, 0, Rect::new(2, 1, 0, 2), &[]);
        buffer.set_primary_selection(0, 0);
        assert_overlay_cells(&buffer, 0, 0, area, &[]);
        buffer.text = Rope::new();
        assert_overlay_cells(&buffer, 0, 0, area, &[]);
    }

    #[test]
    fn overlays_paint_disjoint_primary_and_secondary_selections() {
        let mut buffer = Buffer::empty_for_path(6, PathBuf::from("cursors.txt"));
        buffer.text = Rope::from_str("abc\ndef\nghi");
        buffer.set_cursors(1, vec![9]);
        buffer.move_right(true);
        assert_overlay_cells(&buffer, 0, 0, Rect::new(2, 1, 4, 3), &[(3, 1), (3, 3)]);
    }

    #[test]
    fn git_diff_rendering_materializes_only_the_requested_window() {
        let app = App::new().expect("app");
        let body = (0..10_000)
            .map(|line| format!("+line {line}\n"))
            .collect::<String>();
        let buffer = Buffer::git_diff(
            99,
            "*large-diff*".to_string(),
            body,
            PathBuf::from("/tmp/repo"),
            GitTarget::File {
                path: PathBuf::from("large.txt"),
                source_path: None,
                kind: crate::editor::GitChangeKind::Modified,
                staged: false,
            },
            None,
        );

        let lines = git_diff_lines(&app, &buffer, 5_001, 5_000, 3);

        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].spans[0].content.as_ref(), "+line 5000");
        assert_eq!(lines[2].spans[0].content.as_ref(), "+line 5002");
    }

    fn blame_rows() -> Vec<BlameLine> {
        vec![
            BlameLine {
                commit: "0123456789abcdef0123456789abcdef01234567".to_string(),
                author: "Ada Lovelace".to_string(),
                summary: "Explain the engine".to_string(),
                source_line: 0,
                text: "-- not a diff marker".to_string(),
            },
            BlameLine {
                commit: "0123456789abcdef0123456789abcdef01234567".to_string(),
                author: "中文作者名".to_string(),
                summary: "宽字符摘要".to_string(),
                source_line: 1,
                text: "@@ also not a diff marker".to_string(),
            },
            BlameLine {
                commit: "0".repeat(40),
                author: "Not Committed Yet".to_string(),
                summary: "Version in the worktree".to_string(),
                source_line: 2,
                text: "draft".to_string(),
            },
        ]
    }

    fn blame_state(rows: Vec<BlameLine>) -> GitBlameState {
        GitBlameState {
            repo_root: PathBuf::from("/tmp/repo"),
            source_path: PathBuf::from("/tmp/repo/tracked.txt"),
            rows,
            origin_buffer_id: None,
        }
    }

    fn metadata_width(line: &ratatui::text::Line<'_>) -> usize {
        line.spans[..5]
            .iter()
            .map(|span| unicode_width::UnicodeWidthStr::width(span.content.as_ref()))
            .sum()
    }

    #[test]
    fn blame_rendering_is_windowed_and_styles_its_own_columns() {
        let app = App::new().expect("app");
        let rows = blame_rows();
        let state = blame_state(rows.clone());

        let lines = git_blame_lines(&app, &state, 0, 1, 2);
        assert_eq!(lines.len(), 2, "only the window is rendered");

        // Blame columns are their own spans; the code column is not styled as a
        // diff even though it starts with `@@` or `--`.
        let wide_row = &lines[0];
        assert_eq!(wide_row.spans.len(), 7);
        let code: &str = wide_row.spans[6].content.as_ref();
        assert_eq!(code, "@@ also not a diff marker");
        let commit_fg = wide_row.spans[0].style.fg;
        let code_fg = wide_row.spans[6].style.fg;
        assert_ne!(commit_fg, code_fg);

        // The uncommitted row gets its own commit styling.
        let uncommitted_fg = lines[1].spans[0].style.fg;
        assert_ne!(uncommitted_fg, commit_fg);

        // Metadata columns align by display width across scripts.
        assert_eq!(metadata_width(&lines[0]), metadata_width(&lines[1]));

        // Rendered spans reproduce the buffer text exactly, so the cursor column
        // keeps matching what is on screen.
        let source = PathBuf::from("/tmp/repo/tracked.txt");
        let root = PathBuf::from("/tmp/repo");
        let buffer = Buffer::git_blame(7, root, source, rows, None);
        for (idx, line) in lines.iter().enumerate() {
            let rendered = line
                .spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>();
            let text = buffer.text.line(idx + 1).to_string();
            assert_eq!(rendered, text.trim_end());
        }
    }

    #[test]
    fn blame_rendering_highlights_the_cursor_commit() {
        let app = App::new().expect("app");
        let state = blame_state(blame_rows());

        // Rows 0 and 1 share the cursor row's commit; row 2 does not.
        let lines = git_blame_lines(&app, &state, 0, 0, 3);
        let cursor_fg = lines[0].spans[0].style.fg;
        assert_eq!(cursor_fg, lines[1].spans[0].style.fg);
        assert_ne!(cursor_fg, lines[2].spans[0].style.fg);
        assert_eq!(lines[0].style.bg, Some(app.theme.ui.selection_bg.into()));
        assert_eq!(lines[1].style.bg, None);
    }

    fn status_text_with_flags(macro_recording: bool, terminal_scrollback: bool) -> String {
        status_left_text(
            "file.rs",
            Some("main"),
            "lsp:ready",
            macro_recording,
            terminal_scrollback,
            None,
            None,
            None,
        )
    }

    #[test]
    fn status_text_includes_macro_recording_indicator() {
        let status = status_text_with_flags(true, false);
        assert!(status.contains("| REC"));
        assert!(!status.contains("SCROLLBACK"));
    }

    #[test]
    fn status_text_includes_terminal_scrollback_indicator() {
        let status = status_text_with_flags(false, true);
        assert!(status.contains("| SCROLLBACK"));
        assert!(!status.contains("| REC"));
    }

    #[test]
    fn status_text_includes_dired_clipboard_indicator() {
        let status = status_left_text(
            "*dired:/tmp*",
            Some("main"),
            "lsp:ready",
            false,
            false,
            Some("Copy: file.txt"),
            Some("modified"),
            Some("\\.rs$"),
        );
        assert!(status.contains("| Copy: file.txt"));
        assert!(status.contains("| sort:modified"));
        assert!(status.contains("| filter:\\.rs$"));
    }

    #[test]
    fn dired_row_rendering_uses_mark_column_not_cursor_marker() {
        let app = App::new().expect("app");
        let text = dired_text(
            &app,
            &DiredState::new(
                PathBuf::from("/tmp"),
                vec![DiredEntry {
                    path: PathBuf::from("/tmp/a.txt"),
                    name: "a.txt".to_string(),
                    is_dir: false,
                    marked: false,
                    extension: Some("txt".to_string()),
                    size_bytes: 1,
                    modified_unix_secs: None,
                }],
            ),
            0,
            0,
            1,
        );
        let line = text.lines.first().expect("line");
        let rendered = line
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<String>();
        assert!(!rendered.starts_with("> "));
        assert!(rendered.starts_with(" "));
    }

    #[test]
    fn agenda_row_rendering_shows_header_and_done_marker() {
        let app = App::new().expect("app");
        let text = agenda_text(
            &app,
            &[
                AgendaRow::Header("Work".to_string()),
                AgendaRow::Task(AgendaTask {
                    source_line: 0,
                    description: "Ship release".to_string(),
                    created_at: "2026-03-19".to_string(),
                    due_date: Some("2026-03-20".to_string()),
                    category: "Work".to_string(),
                    priority: AgendaPriority::High,
                    link: None,
                    done: true,
                }),
            ],
            1,
            0,
            2,
        );
        let header = text.lines.first().expect("header");
        let task = text.lines.get(1).expect("task");
        let header_text = header
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<String>();
        let task_text = task
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<String>();

        assert_eq!(header_text, "Work");
        assert!(task_text.contains("[x]"));
        assert!(task_text.contains("Ship release"));
        assert!(task_text.contains("high"));
    }

    fn line_text(line: &ratatui::text::Line<'_>) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    #[test]
    fn dired_rendering_windows_keep_global_row_indices_and_buffer_text() {
        let app = App::new().expect("app");
        let entries = (0..10_000)
            .map(|idx| DiredEntry {
                path: PathBuf::from(format!("/tmp/entry-{idx}")),
                name: format!("entry-{idx}"),
                is_dir: idx % 2 == 0,
                marked: idx == 5_001,
                extension: None,
                size_bytes: 42,
                modified_unix_secs: None,
            })
            .collect();
        let state = DiredState::new(PathBuf::from("/tmp"), entries);
        let buffer_text =
            crate::app::dired::render_text(&crate::app::dired::build_rows(&state.entries, false));
        let window = dired_text(&app, &state, 5_001, 5_000, 3);
        assert_eq!(window.lines.len(), 3);
        assert_eq!(
            window.lines.iter().map(line_text).collect::<Vec<_>>(),
            buffer_text.lines().skip(5_000).take(3).collect::<Vec<_>>()
        );
        assert!(line_text(&window.lines[1]).starts_with("* "));
        assert_eq!(window.lines[0].style.bg, None);
        assert_eq!(
            window.lines[1].style.bg,
            Some(app.theme.ui.minibuffer_selected_bg.into())
        );
        assert_eq!(window.lines[2].style.bg, None);
        assert_eq!(dired_text(&app, &state, 0, 9_999, 3).lines.len(), 1);
        assert!(dired_text(&app, &state, 0, 10_000, 3).lines.is_empty());
        assert!(dired_text(&app, &state, 0, usize::MAX, 3).lines.is_empty());
        assert!(dired_text(&app, &state, 0, 5_000, 0).lines.is_empty());
    }

    #[test]
    fn agenda_rendering_windows_keep_global_cursor_styling() {
        let app = App::new().expect("app");
        let rows = (0..10_000)
            .map(|idx| AgendaRow::Header(format!("category-{idx}")))
            .collect::<Vec<_>>();
        let window = agenda_text(&app, &rows, 5_001, 5_000, 3);
        assert_eq!(window.lines.len(), 3);
        assert_eq!(line_text(&window.lines[0]), "category-5000");
        assert_eq!(line_text(&window.lines[2]), "category-5002");
        assert_eq!(window.lines[0].style.bg, None);
        assert_eq!(
            window.lines[1].style.bg,
            Some(app.theme.ui.minibuffer_selected_bg.into())
        );
        assert_eq!(window.lines[2].style.bg, None);
        assert_eq!(agenda_text(&app, &rows, 0, 9_999, 3).lines.len(), 1);
        assert!(agenda_text(&app, &rows, 0, 10_000, 3).lines.is_empty());
        assert!(agenda_text(&app, &rows, 0, usize::MAX, 3).lines.is_empty());
        assert!(agenda_text(&app, &rows, 0, 5_000, 0).lines.is_empty());
    }

    #[test]
    fn dired_goto_popup_fits_any_window() {
        let app = App::new().expect("app");
        for width in 1..60 {
            for height in 1..20 {
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                terminal
                    .draw(|frame| super::draw_dired_goto_popup(frame, &app))
                    .unwrap();
            }
        }
    }

    #[test]
    fn keybindings_rendering_windows_match_buffer_text_and_cursor_styling() {
        let app = App::new().expect("app");
        let rows = crate::app::keybindings::manual_rows();
        let text = crate::app::keybindings::rows_to_text(&rows);
        let full = keybindings_text(&app, &rows, 31, 0, rows.len());
        let window = keybindings_text(&app, &rows, 31, 30, 5);
        assert_eq!(window.lines.len(), 5);
        assert_eq!(window.lines, full.lines[30..35]);
        assert_eq!(
            window.lines.iter().map(line_text).collect::<Vec<_>>(),
            text.lines().skip(30).take(5).collect::<Vec<_>>()
        );
        assert_eq!(window.lines[0].style.bg, None);
        assert_eq!(
            window.lines[1].style.bg,
            Some(app.theme.ui.selection_bg.into())
        );
        assert_eq!(
            keybindings_text(&app, &rows, 0, rows.len() - 1, 5)
                .lines
                .len(),
            1
        );
        assert!(
            keybindings_text(&app, &rows, 0, rows.len(), 5)
                .lines
                .is_empty()
        );
        assert!(
            keybindings_text(&app, &rows, 0, usize::MAX, 5)
                .lines
                .is_empty()
        );
        assert!(keybindings_text(&app, &rows, 0, 30, 0).lines.is_empty());
    }

    #[test]
    fn empty_major_modes_show_placeholders_only_in_the_first_visible_row() {
        let app = App::new().expect("app");
        let state = DiredState::new(PathBuf::from("/tmp"), Vec::new());
        assert_eq!(
            line_text(&dired_text(&app, &state, 0, 0, 3).lines[0]),
            "(empty)"
        );
        assert_eq!(
            line_text(&agenda_text(&app, &[], 0, 0, 3).lines[0]),
            "(no pending tasks)"
        );
        assert!(dired_text(&app, &state, 0, 1, 3).lines.is_empty());
        assert!(agenda_text(&app, &[], 0, 1, 3).lines.is_empty());
        assert!(dired_text(&app, &state, 0, 0, 0).lines.is_empty());
        assert!(agenda_text(&app, &[], 0, 0, 0).lines.is_empty());
        assert!(keybindings_text(&app, &[], 0, 0, 3).lines.is_empty());
    }

    #[test]
    fn keybindings_rendering_matches_the_buffer_text() {
        let app = App::new().expect("app");
        let rows = crate::app::keybindings::manual_rows();
        let buffer_text = crate::app::keybindings::rows_to_text(&rows);

        let text = keybindings_text(&app, &rows, 0, 0, rows.len());

        // Styling may lag or vary, but rendered text must always equal the buffer.
        let rendered = text
            .lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(rendered, buffer_text);
    }

    #[test]
    fn keybindings_entry_splits_keys_from_description() {
        let app = App::new().expect("app");

        let text = keybindings_text(
            &app,
            &[KeybindingsRow::Entry {
                keys: "Ctrl+Q".to_string(),
                description: "Quit".to_string(),
                key_width: 12,
            }],
            0,
            0,
            1,
        );

        let spans = &text.lines.first().expect("entry line").spans;
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].content.as_ref(), "  Ctrl+Q");
        assert!(spans[1].content.ends_with("Quit"));
    }

    #[test]
    fn dired_preview_redraw_clears_longer_previous_content() {
        let dir = std::env::temp_dir().join(format!("cigar-preview-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("mkdir");
        let long_path = dir.join("a-long.txt");
        let short_path = dir.join("b-short.txt");
        fs::write(&long_path, "STALE-MARKER\n".repeat(30)).expect("write long");
        fs::write(&short_path, "short\n").expect("write short");
        let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).expect("terminal");

        let entry_line = |app: &App, path: &std::path::Path| {
            let MajorMode::Dired(state) = &app.editor.current().major_mode else {
                panic!("expected dired")
            };
            state
                .entries
                .iter()
                .position(|entry| entry.path == path)
                .expect("entry")
        };
        let long_line = entry_line(&app, &long_path);
        app.editor.current_mut().set_cursor_line_col(long_line, 0);
        app.service_step();
        terminal
            .draw(|frame| draw(frame, &mut app))
            .expect("draw long");

        let short_line = entry_line(&app, &short_path);
        app.editor.current_mut().set_cursor_line_col(short_line, 0);
        app.service_step();
        terminal
            .draw(|frame| draw(frame, &mut app))
            .expect("draw short");
        let rendered = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(rendered.contains("short"));
        assert!(!rendered.contains("STALE-MARKER"));
        let _ = fs::remove_dir_all(dir);
    }
}
