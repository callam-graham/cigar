use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, Paragraph};

use crate::app::{App, Focus};

pub fn draw(frame: &mut Frame, app: &mut App) {
    let (title, total_lines, cursor_line, cursor_col, source, extension) = {
        let buffer = app.editor.current();
        let title = match &buffer.path {
            Some(path) => format!(" {}  [{}] {} ", buffer.display_name(), buffer.id, path.display()),
            None => format!(" {}  [{}] ", buffer.display_name(), buffer.id),
        };
        let (line, col) = buffer.line_col();
        (
            title,
            buffer.line_count(),
            line,
            col,
            buffer.text.to_string(),
            app.current_buffer_extension().map(ToString::to_string),
        )
    };

    let layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(6),
        ])
        .split(frame.area());

    let block = Block::default().borders(Borders::ALL).title(title);
    let inner = block.inner(layout[0]);
    frame.render_widget(block, layout[0]);

    let rows = inner.height as usize;
    app.update_viewport_rows(rows);

    let gutter_width = total_lines.to_string().len().max(2) as u16 + 1;
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Length(gutter_width), Constraint::Min(1)])
        .split(inner);

    let highlighted = app.syntax.highlight(&source, extension.as_deref());

    let mut gutter_lines = Vec::new();
    let mut text_lines = Vec::new();

    for visual_row in 0..rows {
        let line_idx = app.viewport_top + visual_row;
        if line_idx >= total_lines {
            break;
        }

        let rel = if line_idx == cursor_line {
            0
        } else {
            cursor_line.abs_diff(line_idx)
        };
        let gutter_style = if line_idx == cursor_line {
            Style::default().fg(Color::White).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        gutter_lines.push(Line::from(Span::styled(
            format!("{:>width$}", rel, width = (gutter_width as usize).saturating_sub(1)),
            gutter_style,
        )));

        if let Some(line) = highlighted.lines.get(line_idx) {
            text_lines.push(line.clone());
        } else {
            text_lines.push(Line::default());
        }
    }

    frame.render_widget(Paragraph::new(Text::from(gutter_lines)), cols[0]);
    frame.render_widget(Paragraph::new(Text::from(text_lines)), cols[1]);

    let status = Paragraph::new(format!(
        " {} | line {} col {} | Ctrl-S save | Ctrl-Q quit | Alt-x M-x | Alt-; jump | :",
        app.status,
        cursor_line + 1,
        cursor_col + 1
    ));
    frame.render_widget(status, layout[1]);

    let mini_block = Block::default().borders(Borders::ALL).title("Minibuffer");
    frame.render_widget(mini_block, layout[2]);

    let inner_mini = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .split(layout[2]);

    let input = Paragraph::new(format!("{}{}", app.minibuffer.prompt, app.minibuffer.input));
    frame.render_widget(input, inner_mini[0]);

    let preview = app
        .minibuffer
        .candidates
        .iter()
        .skip(app.minibuffer.selected)
        .take(3)
        .enumerate()
        .map(|(offset, candidate)| {
            let selected = offset == 0;
            let style = if selected {
                Style::default().add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let line = Line::from(vec![
                Span::styled(candidate.label.clone(), style),
                Span::raw("  "),
                Span::styled(candidate.annotation.clone(), Style::default().fg(Color::DarkGray)),
            ]);
            ListItem::new(line)
        })
        .collect::<Vec<_>>();
    frame.render_widget(List::new(preview), inner_mini[1]);

    if matches!(app.focus, Focus::Jump) {
        draw_jump_overlay(frame, app);
    }

    match app.focus {
        Focus::Editor => {
            let clamped_line = cursor_line.saturating_sub(app.viewport_top) as u16;
            let x = cols[1].x + cursor_col as u16;
            let y = cols[1].y + clamped_line;
            frame.set_cursor_position((x, y));
        }
        Focus::Minibuffer(_) => {
            let x = inner_mini[0].x + (app.minibuffer.prompt.len() + app.minibuffer.input.len()) as u16;
            frame.set_cursor_position((x, inner_mini[0].y));
        }
        Focus::Jump => {
            if let Some(jump) = &app.jump {
                let area = centered_rect(frame.area(), 64, 10);
                let x = area.x + 7 + jump.input.len() as u16;
                frame.set_cursor_position((x, area.y + 1));
            }
        }
    }
}

fn draw_jump_overlay(frame: &mut Frame, app: &App) {
    let area = centered_rect(frame.area(), 64, 10);
    frame.render_widget(Clear, area);

    let block = Block::default().title("Jump").borders(Borders::ALL);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let input = app
        .jump
        .as_ref()
        .map(|j| format!("Hint: {}", j.input))
        .unwrap_or_else(|| "Hint:".to_string());
    frame.render_widget(Paragraph::new(input), Rect::new(inner.x, inner.y, inner.width, 1));

    let matches = app.filtered_jump_targets();
    let items = matches
        .into_iter()
        .take(inner.height.saturating_sub(1) as usize)
        .map(|target| {
            let line = Line::from(vec![
                Span::styled(target.hint, Style::default().fg(Color::Yellow)),
                Span::raw("  "),
                Span::styled(
                    format!("{}:{}", target.line + 1, target.col + 1),
                    Style::default().fg(Color::DarkGray),
                ),
                Span::raw("  "),
                Span::raw(target.preview),
            ]);
            ListItem::new(line)
        })
        .collect::<Vec<_>>();

    if inner.height > 1 {
        frame.render_widget(
            List::new(items),
            Rect::new(inner.x, inner.y + 1, inner.width, inner.height - 1),
        );
    }
}

fn centered_rect(area: Rect, width: u16, height: u16) -> Rect {
    let w = width.min(area.width.saturating_sub(2)).max(10);
    let h = height.min(area.height.saturating_sub(2)).max(3);
    Rect {
        x: area.x + (area.width.saturating_sub(w)) / 2,
        y: area.y + (area.height.saturating_sub(h)) / 2,
        width: w,
        height: h,
    }
}
