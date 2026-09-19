mod clipboard;
mod editor_view;
mod ime;
mod input;
mod line_layout;
mod presentation;
mod viewport;

use cigar_core::{App, frontend::FrontendController};
use iced::{
    Element, Subscription, Task,
    widget::{button, column, container, row, text},
};

struct Desktop {
    core: App,
    poll_after: std::time::Duration,
    metrics: presentation::TextMetrics,
    ime: ime::Composition,
    window_focused: bool,
}

#[derive(Clone, Debug)]
enum Message {
    Tick,
    FontSize(f32),
    Command(cigar_core::frontend::FrontendCommand),
    Event(iced::Event),
    ClipboardRead {
        request_id: u64,
        text: Option<String>,
    },
}

impl Desktop {
    fn new() -> Self {
        let initial = std::env::args_os().nth(1).map(std::path::PathBuf::from);
        let mut core = App::new_with_initial_path(initial).unwrap_or_else(|error| {
            let mut core = App::new().expect("initialize editor");
            core.status = error.to_string();
            core
        });
        core.use_frontend_clipboard();
        request_syntax(&mut core);
        Self {
            core,
            poll_after: std::time::Duration::from_millis(50),
            metrics: presentation::TextMetrics::default(),
            ime: ime::Composition::default(),
            window_focused: true,
        }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::FontSize(size) => {
                self.ime.cancel();
                self.metrics = presentation::TextMetrics::new(size);
            }
            Message::Event(iced::Event::InputMethod(event)) => {
                if self.window_focused {
                    if let Some(command) = self.ime.event(event, &self.core, self.metrics.font_size)
                    {
                        self.core.dispatch(command);
                    }
                }
            }
            Message::Event(iced::Event::Window(iced::window::Event::Unfocused)) => {
                self.window_focused = false;
                self.ime.cancel();
            }
            Message::Event(iced::Event::Window(iced::window::Event::Focused)) => {
                self.window_focused = true
            }
            Message::Event(iced::Event::Window(iced::window::Event::CloseRequested)) => {
                self.ime.cancel();
                self.core
                    .dispatch(cigar_core::frontend::FrontendCommand::RequestQuit);
            }
            Message::Event(event) => {
                // Candidate-navigation/typing belongs to the IME while composing.
                // Shortcuts explicitly abandon composition before shared dispatch.
                if let iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                    ref key,
                    modifiers,
                    ..
                }) = event
                    && self.ime.composing()
                {
                    if *key == iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape) {
                        self.ime.cancel();
                        return Task::none();
                    }
                    if !modifiers.control() && !modifiers.alt() && !modifiers.logo() {
                        return Task::none();
                    }
                }
                for command in input::commands(event) {
                    if self.ime.composing() {
                        self.ime.cancel();
                    }
                    self.core.dispatch(command);
                }
            }
            Message::ClipboardRead { request_id, text } => {
                self.ime.cancel();
                self.core
                    .dispatch(cigar_core::frontend::FrontendCommand::ClipboardRead {
                        request_id,
                        text,
                    });
            }
            Message::Command(command) => {
                self.ime.cancel();
                self.core.dispatch(command);
            }
            Message::Tick => {}
        }
        let update = self.core.service_step();
        self.ime.validate(&self.core);
        request_syntax(&mut self.core);
        self.poll_after = update.poll_after;
        if !update.running {
            return iced::exit();
        }
        clipboard::tasks(self.core.take_clipboard_requests())
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            iced::event::listen().map(Message::Event),
            iced::time::every(self.poll_after).map(|_| Message::Tick),
        ])
    }

    fn view(&self) -> Element<'_, Message> {
        let buffer = self.core.editor.current();
        let surface: Element<'_, Message> = editor_view::EditorView {
            syntax: &self.core.syntax,
            preedit: self.ime.preedit.as_ref(),
            ime_reset: self.ime.reset,
            window_focused: self.window_focused,
            editor: &self.core.editor,
            enabled: matches!(self.core.focus, cigar_core::app::Focus::Editor),
            metrics: self.metrics,
            theme: self.core.theme,
            line_numbers: self.core.line_number_mode(),
            git_marks: self.core.git_gutter_marks(buffer.id),
        }
        .into();
        let (line, column) = buffer.line_col();
        let status = format!(
            "{}{}  {}:{}  {}",
            buffer.name,
            if buffer.dirty { " *" } else { "" },
            line + 1,
            column + 1,
            self.core.status
        );
        let controls = row![
            button("A−").on_press(Message::FontSize(self.metrics.font_size - 2.0)),
            button("Reset size").on_press(Message::FontSize(presentation::DEFAULT_FONT_SIZE)),
            button("A+").on_press(Message::FontSize(self.metrics.font_size + 2.0)),
            text(format!("{} px", self.metrics.font_size)).size(14),
        ]
        .spacing(6);
        let mut content = column![controls, surface, text(status).size(14)];
        if !matches!(self.core.focus, cigar_core::app::Focus::Editor) {
            content = content.push(text(format!(
                "{}{}",
                self.core.minibuffer.prompt, self.core.minibuffer.input
            )));
            for (index, candidate) in self
                .core
                .minibuffer
                .candidates
                .iter()
                .enumerate()
                .skip(self.core.minibuffer.selected.saturating_sub(4))
                .take(8)
            {
                let selected = index == self.core.minibuffer.selected;
                let ui = self.core.theme.ui;
                content = content.push(
                    container(
                        text(format!(
                            "{} {}",
                            if index == self.core.minibuffer.selected {
                                ">"
                            } else {
                                " "
                            },
                            candidate.label
                        ))
                        .size(14),
                    )
                    .style(move |_| {
                        if selected {
                            container::Style {
                                text_color: Some(presentation::color(
                                    ui.minibuffer_selected_fg,
                                    iced::Color::WHITE,
                                )),
                                background: Some(
                                    presentation::color(
                                        ui.minibuffer_selected_bg,
                                        iced::Color::BLACK,
                                    )
                                    .into(),
                                ),
                                ..Default::default()
                            }
                        } else {
                            container::Style::default()
                        }
                    }),
                );
            }
        }
        content.into()
    }
}

fn request_syntax(core: &mut App) {
    let buffer = core.editor.current();
    if buffer.is_text_mode() {
        let extension = buffer
            .path
            .as_ref()
            .and_then(|path| path.extension())
            .and_then(|ext| ext.to_str());
        core.syntax.request_buffer(buffer, extension);
    }
}

fn main() -> iced::Result {
    iced::application(Desktop::new, Desktop::update, Desktop::view)
        .title("Cigar — GUI prototype")
        .subscription(Desktop::subscription)
        .theme(|desktop: &Desktop| presentation::iced_theme(desktop.core.theme))
        .exit_on_close_request(false)
        .run()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composition_keys_do_not_double_insert_and_focus_loss_rejects_commit() {
        use iced::advanced::input_method::Event as Ime;
        let mut desktop = Desktop {
            core: App::new().unwrap(),
            poll_after: std::time::Duration::from_millis(50),
            metrics: presentation::TextMetrics::default(),
            ime: ime::Composition::default(),
            window_focused: true,
        };
        desktop.core.editor.current_mut().replace_text("", false);
        let _ = desktop.update(Message::Event(iced::Event::InputMethod(Ime::Opened)));
        let _ = desktop.update(Message::Event(iced::Event::InputMethod(Ime::Preedit(
            "に".into(),
            None,
        ))));
        let key = iced::keyboard::Key::Character("n".into());
        let _ = desktop.update(Message::Event(iced::Event::Keyboard(
            iced::keyboard::Event::KeyPressed {
                key: key.clone(),
                modified_key: key,
                physical_key: iced::keyboard::key::Physical::Unidentified(
                    iced::keyboard::key::NativeCode::Unidentified,
                ),
                location: iced::keyboard::Location::Standard,
                modifiers: iced::keyboard::Modifiers::empty(),
                text: Some("n".into()),
                repeat: false,
            },
        )));
        assert_eq!(desktop.core.editor.current().text.len_chars(), 0);
        let _ = desktop.update(Message::Event(iced::Event::InputMethod(Ime::Commit(
            "に".into(),
        ))));
        assert_eq!(desktop.core.editor.current().text.to_string(), "に");
        let _ = desktop.update(Message::Event(iced::Event::InputMethod(Ime::Preedit(
            "本".into(),
            None,
        ))));
        let _ = desktop.update(Message::Event(iced::Event::Window(
            iced::window::Event::Unfocused,
        )));
        let _ = desktop.update(Message::Event(iced::Event::InputMethod(Ime::Commit(
            "本".into(),
        ))));
        assert_eq!(desktop.core.editor.current().text.to_string(), "に");
        assert!(desktop.ime.preedit.is_none());
    }
}
