use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Block, Borders, List, ListItem, Paragraph};

use crate::app::{App, Focus};

pub fn draw(frame: &mut Frame, app: &App) {
    let layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(4),
        ])
        .split(frame.area());

    let buffer = app.editor.current();
    let title = format!(" {}  [{}] ", buffer.name, buffer.id);
    let text = buffer.text.to_string();
    let editor = Paragraph::new(text).block(Block::default().borders(Borders::ALL).title(title));
    frame.render_widget(editor, layout[0]);

    let (line, col) = buffer.line_col();
    let status = Paragraph::new(format!(
        " {} | line {} col {} | Ctrl-Q quit | M-x Alt-x | :",
        app.status,
        line + 1,
        col + 1
    ));
    frame.render_widget(status, layout[1]);

    let mini_block = Block::default().borders(Borders::ALL).title("Minibuffer");
    frame.render_widget(mini_block, layout[2]);
    let minibuffer_inner = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Length(1)])
        .split(layout[2]);
    let input = Paragraph::new(format!("{}{}", app.minibuffer.prompt, app.minibuffer.input));
    frame.render_widget(input, minibuffer_inner[0]);

    let preview_items = app
        .minibuffer
        .items
        .iter()
        .take(1)
        .enumerate()
        .map(|(idx, item)| {
            let style = if idx == app.minibuffer.selected {
                Style::default().add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            ListItem::new(item.as_str()).style(style)
        })
        .collect::<Vec<_>>();
    frame.render_widget(List::new(preview_items), minibuffer_inner[1]);

    if matches!(app.focus, Focus::Editor) {
        let (line, col) = buffer.line_col();
        let x = layout[0].x + 1 + col as u16;
        let y = layout[0].y + 1 + line as u16;
        frame.set_cursor_position((x, y));
    } else {
        let x = minibuffer_inner[0].x + (app.minibuffer.prompt.len() + app.minibuffer.input.len()) as u16;
        frame.set_cursor_position((x, minibuffer_inner[0].y));
    }
}
