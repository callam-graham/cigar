//! Bounded Iced renderer for the shared terminal screen model.
use std::cell::RefCell;

use cigar_core::app::VisibleCell;
use iced::advanced::{
    self, Layout, Shell, Widget, layout, renderer,
    widget::{self, Tree},
};
use iced::advanced::{Renderer as _, text::Renderer as _};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Size, Theme, mouse};

use crate::{
    Message,
    presentation::{TextMetrics, color},
};

pub struct TerminalView {
    pub cells: Vec<Vec<Option<VisibleCell>>>,
    pub cursor: Option<(usize, usize)>,
    pub start_line: usize,
    pub selection: Option<(usize, usize)>,
    pub buffer_id: usize,
    pub revision: u64,
    pub pane: usize,
    pub active: bool,
    pub scrollback_active: bool,
    pub mouse_tracking: cigar_core::app::TerminalMouseTracking,
    pub metrics: TextMetrics,
    pub theme: cigar_core::theme::Theme,
}

#[derive(Default)]
struct TerminalWidgetState {
    reported: Option<(usize, usize, u64, usize, usize)>,
    dragging: bool,
    mouse_button: Option<u8>,
    modifiers: iced::keyboard::Modifiers,
}

fn terminal_button_code(button: mouse::Button) -> Option<u8> {
    match button {
        mouse::Button::Left => Some(0),
        mouse::Button::Middle => Some(1),
        mouse::Button::Right => Some(2),
        _ => None,
    }
}

impl TerminalView {
    fn publish_mouse(
        &self,
        shell: &mut Shell<'_, Message>,
        button: u8,
        point: Point,
        pressed: bool,
        motion: bool,
        modifiers: iced::keyboard::Modifiers,
    ) {
        shell.publish(Message::Command(
            cigar_core::frontend::FrontendCommand::TerminalMouse {
                buffer_id: self.buffer_id,
                revision: self.revision,
                event: cigar_core::app::TerminalMouseEvent {
                    button,
                    column: (point.x.max(0.0) / self.metrics.column_width()) as usize,
                    row: self.start_line + (point.y.max(0.0) / self.metrics.row_height()) as usize,
                    pressed,
                    motion,
                    button_down: self.active,
                    shift: modifiers.shift(),
                    alt: modifiers.alt(),
                    ctrl: modifiers.control(),
                },
            },
        ));
    }
}

impl Widget<Message, Theme, Renderer> for TerminalView {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn tag(&self) -> widget::tree::Tag {
        widget::tree::Tag::of::<RefCell<TerminalWidgetState>>()
    }

    fn state(&self) -> widget::tree::State {
        widget::tree::State::new(RefCell::new(TerminalWidgetState::default()))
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
        let bounds = layout.bounds();
        let state = tree.state.downcast_ref::<RefCell<TerminalWidgetState>>();
        let mut state = state.borrow_mut();
        match event {
            iced::Event::Keyboard(iced::keyboard::Event::ModifiersChanged(modifiers)) => {
                state.modifiers = *modifiers;
            }
            iced::Event::Window(iced::window::Event::RedrawRequested(_)) => {
                let rows = (bounds.height / self.metrics.row_height()).floor().max(1.0) as usize;
                let columns = (bounds.width / self.metrics.column_width())
                    .floor()
                    .max(1.0) as usize;
                let signature = (self.pane, self.buffer_id, self.revision, rows, columns);
                if state.reported != Some(signature) {
                    state.reported = Some(signature);
                    shell.publish(Message::Viewport {
                        pane: self.pane,
                        buffer_id: self.buffer_id,
                        revision: self.revision,
                        top: 0,
                        left: 0,
                        rows,
                        columns,
                    });
                }
            }
            iced::Event::Mouse(mouse::Event::WheelScrolled { delta }) if self.active => {
                let dy = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => -*y * 3.0,
                    mouse::ScrollDelta::Pixels { y, .. } => -*y / self.metrics.row_height(),
                };
                if self.mouse_tracking.button_events
                    || self.mouse_tracking.button_motion
                    || self.mouse_tracking.any_motion
                {
                    if let Some(point) = cursor.position_in(bounds) {
                        self.publish_mouse(
                            shell,
                            if dy <= 0.0 { 64 } else { 65 },
                            point,
                            true,
                            false,
                            state.modifiers,
                        );
                    }
                } else {
                    let steps = (dy.round() as isize).clamp(-8, 8);
                    if steps == 0 || (!self.scrollback_active && steps > 0) {
                        return;
                    }
                    if !self.scrollback_active {
                        shell.publish(Message::Command(
                            cigar_core::frontend::FrontendCommand::Key(
                                cigar_core::keys::KeyPress::new(
                                    cigar_core::keys::Key::Up,
                                    cigar_core::keys::KeyModifiers::CONTROL
                                        | cigar_core::keys::KeyModifiers::SHIFT,
                                ),
                            ),
                        ));
                    }
                    let key = if steps < 0 {
                        cigar_core::keys::Key::Up
                    } else {
                        cigar_core::keys::Key::Down
                    };
                    for _ in 0..steps.unsigned_abs() {
                        shell.publish(Message::Command(
                            cigar_core::frontend::FrontendCommand::Key(
                                cigar_core::keys::KeyPress::new(
                                    key,
                                    cigar_core::keys::KeyModifiers::NONE,
                                ),
                            ),
                        ));
                    }
                }
                shell.capture_event();
            }
            iced::Event::Mouse(mouse::Event::ButtonPressed(button)) if self.active => {
                if let Some(point) = cursor.position_in(bounds) {
                    if self.scrollback_active && *button == mouse::Button::Left {
                        state.dragging = true;
                        shell.publish(Message::TerminalPointer {
                            buffer_id: self.buffer_id,
                            revision: self.revision,
                            row: self.start_line + (point.y / self.metrics.row_height()) as usize,
                            selecting: false,
                        });
                        shell.capture_event();
                    } else if (self.mouse_tracking.button_events
                        || self.mouse_tracking.button_motion
                        || self.mouse_tracking.any_motion)
                        && let Some(button) = terminal_button_code(*button)
                    {
                        state.mouse_button = Some(button);
                        self.publish_mouse(shell, button, point, true, false, state.modifiers);
                        shell.capture_event();
                    }
                }
            }
            iced::Event::Mouse(mouse::Event::CursorMoved { position }) if self.active => {
                let point = Point::new(position.x - bounds.x, position.y - bounds.y);
                if state.dragging {
                    let y = point.y.clamp(0.0, bounds.height.max(0.0));
                    shell.publish(Message::TerminalPointer {
                        buffer_id: self.buffer_id,
                        revision: self.revision,
                        row: self.start_line + (y / self.metrics.row_height()) as usize,
                        selecting: true,
                    });
                    shell.capture_event();
                } else if let Some(button) = state.mouse_button
                    && self.mouse_tracking.button_motion
                {
                    self.publish_mouse(shell, button, point, true, true, state.modifiers);
                    shell.capture_event();
                } else if self.mouse_tracking.any_motion {
                    self.publish_mouse(shell, 3, point, true, true, state.modifiers);
                    shell.capture_event();
                }
            }
            iced::Event::Mouse(mouse::Event::ButtonReleased(button)) if self.active => {
                state.dragging = false;
                if let Some(code) = state.mouse_button.take()
                    && let Some(point) = cursor.position_in(bounds)
                {
                    self.publish_mouse(shell, code, point, false, false, state.modifiers);
                    shell.capture_event();
                } else if *button == mouse::Button::Left && self.scrollback_active {
                    shell.capture_event();
                }
            }
            iced::Event::Window(iced::window::Event::Unfocused) => {
                state.dragging = false;
                state.mouse_button = None;
            }
            _ => {}
        }
    }

    fn draw(
        &self,
        _: &Tree,
        renderer: &mut Renderer,
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        let cell_width = self.metrics.column_width();
        let row_height = self.metrics.row_height();
        let foreground = color(self.theme.syntax.variable, Color::WHITE);
        renderer.with_layer(clip, |renderer| {
            renderer.fill_quad(
                renderer::Quad {
                    bounds,
                    ..Default::default()
                },
                color(self.theme.ui.editor_bg, Color::BLACK),
            );
            if self.active {
                let focus = color(self.theme.ui.gutter_current, foreground);
                for edge in [
                    Rectangle::new(bounds.position(), Size::new(bounds.width, 1.0)),
                    Rectangle::new(
                        Point::new(bounds.x, bounds.y + bounds.height - 1.0),
                        Size::new(bounds.width, 1.0),
                    ),
                    Rectangle::new(bounds.position(), Size::new(1.0, bounds.height)),
                    Rectangle::new(
                        Point::new(bounds.x + bounds.width - 1.0, bounds.y),
                        Size::new(1.0, bounds.height),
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
            for (row_index, row) in self.cells.iter().enumerate() {
                let y = bounds.y + row_index as f32 * row_height;
                let selected = self.selection.is_some_and(|(start, end)| {
                    (start.min(end)..=start.max(end)).contains(&(row_index + self.start_line))
                });
                let mut column = 0;
                while column < row.len() {
                    let style = row[column].map_or_default(|cell| cell.style);
                    let start = column;
                    let mut run = String::new();
                    while column < row.len()
                        && row[column].map_or_default(|cell| cell.style) == style
                    {
                        run.push(row[column].map_or(' ', |cell| cell.ch));
                        column += 1;
                    }
                    let run_bounds = Rectangle::new(
                        Point::new(bounds.x + start as f32 * cell_width, y),
                        Size::new((column - start) as f32 * cell_width, row_height),
                    );
                    let background = if selected {
                        color(self.theme.ui.selection_bg, Color::BLACK)
                    } else {
                        style
                            .bg
                            .map_or(color(self.theme.ui.editor_bg, Color::BLACK), |bg| {
                                color(bg, Color::BLACK)
                            })
                    };
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: run_bounds,
                            ..Default::default()
                        },
                        background,
                    );
                    let mut foreground = style.fg.map_or(foreground, |fg| color(fg, foreground));
                    if style.dim {
                        foreground.a *= 0.65;
                    }
                    renderer.fill_text(
                        iced::advanced::text::Text {
                            content: run,
                            bounds: run_bounds.size(),
                            size: self.metrics.font_size.into(),
                            line_height: iced::advanced::text::LineHeight::Absolute(
                                row_height.into(),
                            ),
                            font: iced::Font {
                                weight: if style.bold {
                                    iced::font::Weight::Bold
                                } else {
                                    iced::font::Weight::Normal
                                },
                                style: if style.italic {
                                    iced::font::Style::Italic
                                } else {
                                    iced::font::Style::Normal
                                },
                                ..iced::Font::MONOSPACE
                            },
                            align_x: iced::advanced::text::Alignment::Left,
                            align_y: iced::alignment::Vertical::Top,
                            shaping: iced::advanced::text::Shaping::Basic,
                            wrapping: iced::advanced::text::Wrapping::None,
                        },
                        run_bounds.position(),
                        foreground,
                        clip,
                    );
                    if style.underline {
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: Rectangle::new(
                                    Point::new(run_bounds.x, run_bounds.y + row_height - 2.0),
                                    Size::new(run_bounds.width, 1.0),
                                ),
                                ..Default::default()
                            },
                            foreground,
                        );
                    }
                }
            }
            if self.active
                && let Some((row, column)) = self.cursor
                && row >= self.start_line
                && row.saturating_sub(self.start_line) < self.cells.len()
                && column < self.cells[row.saturating_sub(self.start_line)].len()
            {
                let visible_row = row - self.start_line;
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: Rectangle::new(
                            Point::new(
                                bounds.x + column as f32 * cell_width,
                                bounds.y + visible_row as f32 * row_height,
                            ),
                            Size::new(2.0, row_height),
                        ),
                        ..Default::default()
                    },
                    color(self.theme.ui.gutter_current, foreground),
                );
            }
        });
    }

    fn mouse_interaction(
        &self,
        _: &Tree,
        _: Layout<'_>,
        _: mouse::Cursor,
        _: &Rectangle,
        _: &Renderer,
    ) -> mouse::Interaction {
        mouse::Interaction::default()
    }
}

impl<'a> From<TerminalView> for Element<'a, Message> {
    fn from(view: TerminalView) -> Self {
        Self::new(view)
    }
}
