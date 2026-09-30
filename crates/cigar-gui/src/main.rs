mod clipboard;
mod editor_view;
mod ime;
mod input;
mod line_layout;
mod presentation;
mod terminal_view;
mod viewport;

use cigar_core::{App, frontend::FrontendController};
use cigar_core::{app::CommandId, frontend::FrontendCommand};
use iced::{
    Element, Subscription, Task,
    widget::{button, column, container, pane_grid, row, scrollable, text},
};
use std::{path::PathBuf, sync::mpsc};
use std::hash::{Hash, Hasher};

#[derive(Clone)]
struct WakeReceiver(std::sync::Arc<std::sync::Mutex<mpsc::Receiver<()>>>);

impl PartialEq for WakeReceiver {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for WakeReceiver {}

impl Hash for WakeReceiver {
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::sync::Arc::as_ptr(&self.0).hash(state);
    }
}

struct SplitLayout {
    orientation: cigar_core::app::SplitOrientation,
    state: pane_grid::State<usize>,
}

fn new_split_layout(orientation: cigar_core::app::SplitOrientation) -> SplitLayout {
    let (mut state, first) = pane_grid::State::new(0usize);
    let axis = match orientation {
        cigar_core::app::SplitOrientation::Horizontal => pane_grid::Axis::Horizontal,
        cigar_core::app::SplitOrientation::Vertical => pane_grid::Axis::Vertical,
    };
    let _ = state.split(axis, first, 1usize);
    SplitLayout { orientation, state }
}

fn apply_pane_resize(state: &mut pane_grid::State<usize>, event: pane_grid::ResizeEvent) {
    state.resize(event.split, event.ratio.clamp(0.1, 0.9));
}

struct PreviewResult {
    generation: u64,
    path: PathBuf,
    text: String,
}

struct Desktop {
    core: App,
    pane_views: Vec<(cigar_core::frontend::PaneSnapshot, cigar_core::EditorState)>,
    poll_after: std::time::Duration,
    metrics: presentation::TextMetrics,
    ime: ime::Composition,
    window_focused: bool,
    preview_tx: mpsc::Sender<PreviewResult>,
    preview_rx: mpsc::Receiver<PreviewResult>,
    preview_generation: u64,
    preview_target: Option<PathBuf>,
    preview_text: Option<(PathBuf, String)>,
    wake_receiver: WakeReceiver,
    split_layout: Option<SplitLayout>,
}

#[derive(Clone, Debug)]
enum Message {
    Tick,
    WorkerWake,
    FontSize(f32),
    Split(char),
    ChooseCandidate(usize),
    Command(cigar_core::frontend::FrontendCommand),
    Event(iced::Event),
    ClipboardRead {
        request_id: u64,
        text: Option<String>,
    },
    Viewport {
        pane: usize,
        buffer_id: usize,
        revision: u64,
        top: usize,
        left: usize,
        rows: usize,
        columns: usize,
    },
    TerminalGrid {
        pane: usize,
        buffer_id: usize,
        revision: u64,
        rows: usize,
        columns: usize,
    },
    PaneResized(pane_grid::ResizeEvent),
    TerminalPointer {
        buffer_id: usize,
        revision: u64,
        row: usize,
        selecting: bool,
    },
}

impl Desktop {
    fn new() -> Self {
        let initial = std::env::args_os().nth(1).map(std::path::PathBuf::from);
        let mut core = App::new().expect("initialize editor");
        core.use_frontend_clipboard();
        core.use_frontend_file_previews();
        core.use_frontend_async_file_loading();
        if let Some(path) = initial {
            FrontendController::dispatch(&mut core, FrontendCommand::OpenPath(path));
        }
        request_syntax(&mut core);
        let pane_views = build_pane_views(&core, Vec::new());
        let (preview_tx, preview_rx) = mpsc::channel();
        let wake_receiver = WakeReceiver(core.frontend_wake_receiver());
        let mut desktop = Self {
            core,
            pane_views,
            poll_after: std::time::Duration::from_millis(50),
            metrics: presentation::TextMetrics::default(),
            ime: ime::Composition::default(),
            window_focused: true,
            preview_tx,
            preview_rx,
            preview_generation: 0,
            preview_target: None,
            preview_text: None,
            wake_receiver,
            split_layout: None,
        };
        desktop.reconcile_split_layout();
        desktop
    }

    fn reconcile_split_layout(&mut self) {
        let panes = self.core.frontend_panes();
        if panes.len() != 2 {
            self.split_layout = None;
            return;
        }
        let orientation = self
            .core
            .split_orientation()
            .unwrap_or(cigar_core::app::SplitOrientation::Vertical);
        if self
            .split_layout
            .as_ref()
            .is_some_and(|layout| layout.orientation == orientation)
        {
            return;
        }

        self.split_layout = Some(new_split_layout(orientation));
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::FontSize(size) => {
                self.ime.cancel();
                self.metrics = presentation::TextMetrics::new(size);
            }
            Message::Split(direction) => {
                self.ime.cancel();
                for key in [
                    cigar_core::keys::KeyPress::new(
                        cigar_core::keys::Key::Char('c'),
                        cigar_core::keys::KeyModifiers::CONTROL
                            | cigar_core::keys::KeyModifiers::ALT,
                    ),
                    cigar_core::keys::KeyPress::new(
                        cigar_core::keys::Key::Char(direction),
                        cigar_core::keys::KeyModifiers::NONE,
                    ),
                ] {
                    self.core.dispatch(FrontendCommand::Key(key));
                }
            }
            Message::ChooseCandidate(target) => {
                if !matches!(self.core.focus, cigar_core::app::Focus::Editor) {
                    let target =
                        target.min(self.core.minibuffer.candidates.len().saturating_sub(1));
                    let current = self.core.minibuffer.selected;
                    for key in candidate_selection_keys(current, target) {
                        self.core
                            .dispatch(FrontendCommand::Key(cigar_core::keys::KeyPress::new(
                                key,
                                cigar_core::keys::KeyModifiers::NONE,
                            )));
                    }
                }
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
            Message::Viewport {
                pane,
                buffer_id,
                revision,
                top,
                left,
                rows,
                columns,
            } => {
                self.core
                    .report_frontend_viewport(pane, buffer_id, revision, top, left, rows, columns);
            }
            Message::TerminalGrid {
                pane,
                buffer_id,
                revision,
                rows,
                columns,
            } => {
                self.core.report_frontend_terminal_grid(
                    pane, buffer_id, revision, rows, columns,
                );
            }
            Message::PaneResized(event) => {
                if let Some(layout) = &mut self.split_layout {
                    apply_pane_resize(&mut layout.state, event);
                }
            }
            Message::TerminalPointer {
                buffer_id,
                revision,
                row,
                selecting,
            } => {
                self.core
                    .place_terminal_scrollback_cursor(buffer_id, revision, row, selecting);
            }
            Message::Command(command) => {
                self.ime.cancel();
                self.core.dispatch(command);
            }
            Message::Tick => {}
            Message::WorkerWake => {}
        }
        let update = self.core.service_step();
        self.reconcile_split_layout();
        self.pane_views = build_pane_views(&self.core, std::mem::take(&mut self.pane_views));
        self.poll_preview_results();
        self.schedule_preview();
        self.ime.validate(&self.core);
        request_syntax(&mut self.core);
        self.poll_after = update.poll_after;
        if !update.running {
            return iced::exit();
        }
        clipboard::tasks(self.core.take_clipboard_requests())
    }

    fn poll_preview_results(&mut self) {
        while let Ok(result) = self.preview_rx.try_recv() {
            if result.generation == self.preview_generation
                && self.preview_target.as_ref() == Some(&result.path)
            {
                self.preview_text = Some((result.path, result.text));
            }
        }
    }

    fn schedule_preview(&mut self) {
        let target = if matches!(
            self.core.focus,
            cigar_core::app::Focus::Minibuffer(cigar_core::app::MinibufferMode::FindFile)
        ) {
            selected_find_file_path(&self.core)
        } else {
            mode_preview_path(self.core.editor.current())
        };
        if target == self.preview_target {
            return;
        }
        self.preview_generation = self.preview_generation.wrapping_add(1);
        self.preview_target = target.clone();
        self.preview_text = None;
        if let Some(path) = target {
            let generation = self.preview_generation;
            let tx = self.preview_tx.clone();
            std::thread::spawn(move || {
                let text = load_mode_preview(&path);
                let _ = tx.send(PreviewResult {
                    generation,
                    path,
                    text,
                });
            });
        }
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            iced::event::listen().map(Message::Event),
            iced::time::every(self.poll_after).map(|_| Message::Tick),
            iced::Subscription::run_with(self.wake_receiver.clone(), worker_wake_stream),
        ])
    }

    fn pane_surface<'a>(
        &'a self,
        pane: cigar_core::frontend::PaneSnapshot,
        editor: &'a cigar_core::EditorState,
    ) -> Element<'a, Message> {
        let view_buffer = editor.current();
        if view_buffer.is_terminal_mode() {
            let (rows, columns) = self
                .core
                .terminal_grid_for_frontend(view_buffer.id)
                .unwrap_or((24, 80));
            let start_line = self
                .core
                .terminal_viewport_start_for_frontend(view_buffer.id, rows);
            terminal_view::TerminalView {
                cells: self.core.terminal_cells_for_frontend(
                    view_buffer.id,
                    columns,
                    rows,
                    start_line,
                    0,
                ),
                cursor: self.core.terminal_cursor_for_frontend(view_buffer.id),
                selection: self
                    .core
                    .terminal_scrollback_selection_for_frontend(view_buffer.id),
                start_line,
                buffer_id: view_buffer.id,
                revision: view_buffer.text_revision,
                pane: pane.index,
                active: pane.active,
                scrollback_active: self.core.terminal_scrollback_active_for_frontend(),
                mouse_tracking: self
                    .core
                    .terminal_mouse_tracking_for_frontend(view_buffer.id)
                    .unwrap_or_default(),
                metrics: self.metrics,
                theme: self.core.theme,
            }
            .into()
        } else {
            let editor_surface: Element<'_, Message> = editor_view::EditorView {
                syntax: &self.core.syntax,
                preedit: if pane.active {
                    self.ime.preedit.as_ref()
                } else {
                    None
                },
                ime_reset: self.ime.reset,
                window_focused: self.window_focused,
                editor,
                pane_index: pane.index,
                enabled: pane.active
                    && matches!(self.core.focus, cigar_core::app::Focus::Editor),
                metrics: self.metrics,
                theme: self.core.theme,
                line_numbers: self.core.line_number_mode(),
                git_marks: self.core.git_gutter_marks(view_buffer.id),
                diagnostics: if pane.active {
                    self.core.current_inline_diagnostics()
                } else {
                    &[]
                },
                completion: if pane.active {
                    self.core.completion_popup()
                } else {
                    None
                },
                completion_selected: self.core.completion_popup_selected(),
                hover: if pane.active {
                    self.core.hover_overlay.as_deref()
                } else {
                    None
                },
                inlay_hints: if pane.active {
                    self.core.current_inline_inlay_hints()
                } else {
                    &[]
                },
            }
            .into();
            if let Some((title, details)) = mode_context(
                &self.core,
                view_buffer,
                if pane.active {
                    self.preview_text
                        .as_ref()
                        .map(|(path, text)| (path.as_path(), text.as_str()))
                } else {
                    None
                },
            ) {
                let mode_panel =
                    container(column![text(title).size(14), text(details).size(12)].spacing(2))
                        .padding(6);
                iced::widget::Column::with_children(vec![mode_panel.into(), editor_surface]).into()
            } else {
                editor_surface
            }
        }
    }

    fn view(&self) -> Element<'_, Message> {
        let buffer = self.core.editor.current();
        let surface: Element<'_, Message> = if let Some(layout) = &self.split_layout {
            pane_grid::PaneGrid::new(&layout.state, |_pane, pane_index, _maximized| {
                let (pane, editor) = self
                    .pane_views
                    .iter()
                    .find(|(pane, _)| pane.index == *pane_index)
                    .expect("split layout mirrors core panes");
                pane_grid::Content::new(self.pane_surface(*pane, editor))
            })
            .on_resize(10, Message::PaneResized)
            .into()
        } else if let Some((pane, editor)) = self.pane_views.first() {
            self.pane_surface(*pane, editor)
        } else {
            text("No editor pane").into()
        };
        let (line, column) = buffer.line_col();
        let panes = self.core.frontend_panes();
        let pane_label = panes
            .iter()
            .find(|pane| pane.active)
            .map(|pane| format!("Pane {}/{}", pane.index + 1, panes.len()))
            .unwrap_or_default();
        let status = format!(
            "{}{}  {}:{}  {}  {}",
            buffer.name,
            if buffer.dirty { " *" } else { "" },
            line + 1,
            column + 1,
            pane_label,
            self.core.status
        );
        let mut controls = row![
            button("Open").on_press(Message::Command(FrontendCommand::Execute(
                CommandId::FindFile
            ))),
            button("Buffers").on_press(Message::Command(FrontendCommand::Execute(
                CommandId::ConsultBuffer
            ))),
            button("Save").on_press(Message::Command(FrontendCommand::Save)),
            button("M-x").on_press(Message::Command(FrontendCommand::Execute(
                CommandId::ExecuteExtendedCommand
            ))),
            button("Dired").on_press(Message::Command(FrontendCommand::Execute(CommandId::Dired))),
            button("Agenda").on_press(Message::Command(FrontendCommand::Execute(
                CommandId::Agenda
            ))),
            button("Git").on_press(Message::Command(FrontendCommand::Execute(
                CommandId::GitStatus
            ))),
            button("Terminal").on_press(Message::Command(FrontendCommand::Execute(
                CommandId::Terminal
            ))),
            button("Keys").on_press(Message::Command(FrontendCommand::Execute(
                CommandId::Keybindings
            ))),
            button("Split H").on_press(Message::Split('h')),
            button("Split V").on_press(Message::Split('v')),
            button("Close split").on_press(Message::Command(FrontendCommand::Key(
                cigar_core::keys::KeyPress::new(
                    cigar_core::keys::Key::F(5),
                    cigar_core::keys::KeyModifiers::NONE,
                ),
            ))),
            button("Focus other pane").on_press(Message::Command(FrontendCommand::FocusPane(
                if self.core.active_pane() == 0 { 1 } else { 0 },
            ))),
            button("A−").on_press(Message::FontSize(self.metrics.font_size - 2.0)),
            button("Reset size").on_press(Message::FontSize(presentation::DEFAULT_FONT_SIZE)),
            button("A+").on_press(Message::FontSize(self.metrics.font_size + 2.0)),
            text(format!("{} px", self.metrics.font_size)).size(14),
        ]
        .spacing(6);
        for (label, key, modifiers) in mode_actions(buffer) {
            controls = controls.push(button(label).on_press(Message::Command(
                FrontendCommand::Key(cigar_core::keys::KeyPress::new(key, modifiers)),
            )));
        }
        let controls = scrollable(controls)
            .direction(iced::widget::scrollable::Direction::Horizontal(
                iced::widget::scrollable::Scrollbar::default(),
            ))
            .width(iced::Length::Fill);
        let mut content = column![controls];
        content = content.push(surface).push(text(status).size(14));
        if !matches!(self.core.focus, cigar_core::app::Focus::Editor) {
            content = content.push(text(format!(
                "{}{}",
                self.core.minibuffer.prompt, self.core.minibuffer.input
            )));
            if matches!(
                self.core.focus,
                cigar_core::app::Focus::Minibuffer(cigar_core::app::MinibufferMode::FindFile)
            ) && self.core.minibuffer.candidates.is_empty()
            {
                content = content.push(text("Searching project files…").size(12));
            }
            content = content.push(
                text(format!(
                    "{} of {}",
                    self.core.minibuffer.selected.saturating_add(1),
                    self.core.minibuffer.candidates.len()
                ))
                .size(12),
            );
            if matches!(
                self.core.focus,
                cigar_core::app::Focus::Minibuffer(cigar_core::app::MinibufferMode::FindFile)
            ) && let Some((path, preview)) = self
                .preview_text
                .as_ref()
                .filter(|(path, _)| selected_find_file_path(&self.core).as_ref() == Some(path))
            {
                content = content.push(
                    container(column![
                        text(path.display().to_string()).size(12),
                        text(preview.clone()).size(12)
                    ])
                    .padding(6),
                );
            }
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
                let candidate_row = container(
                    text(format!(
                        "{} {}",
                        if index == self.core.minibuffer.selected {
                            ">"
                        } else {
                            " "
                        },
                        if candidate.annotation.is_empty() {
                            candidate.label.clone()
                        } else {
                            format!("{}  — {}", candidate.label, candidate.annotation)
                        }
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
                                presentation::color(ui.minibuffer_selected_bg, iced::Color::BLACK)
                                    .into(),
                            ),
                            ..Default::default()
                        }
                    } else {
                        container::Style::default()
                    }
                });
                content =
                    content.push(button(candidate_row).on_press(Message::ChooseCandidate(index)));
            }
            let prompt_controls = row![
                button("Accept").on_press(Message::Command(FrontendCommand::Key(
                    cigar_core::keys::KeyPress::new(
                        cigar_core::keys::Key::Enter,
                        cigar_core::keys::KeyModifiers::NONE,
                    ),
                ))),
                button("Cancel").on_press(Message::Command(FrontendCommand::Key(
                    cigar_core::keys::KeyPress::new(
                        cigar_core::keys::Key::Esc,
                        cigar_core::keys::KeyModifiers::NONE,
                    ),
                ))),
            ]
            .spacing(6);
            content = content.push(prompt_controls);
            if let cigar_core::app::Focus::Minibuffer(mode) = self.core.focus {
                let mut choices = row![].spacing(6);
                for (label, ch) in confirmation_choices(mode) {
                    choices = choices.push(button(label).on_press(Message::Command(
                        FrontendCommand::Key(cigar_core::keys::KeyPress::new(
                            cigar_core::keys::Key::Char(ch),
                            cigar_core::keys::KeyModifiers::NONE,
                        )),
                    )));
                }
                content = content.push(choices);
            }
        }
        if self.core.is_leader_popup_visible() {
            let mut popup = column![text(self.core.leader_popup_title()).size(14)].spacing(2);
            for entry in self.core.leader_popup_entries() {
                popup = popup.push(text(entry).size(12));
            }
            content = content.push(container(popup).padding(8));
        }
        content.into()
    }
}

fn worker_wake_stream(
    receiver: &WakeReceiver,
) -> std::pin::Pin<Box<dyn iced::futures::Stream<Item = Message> + Send + 'static>> {
    use iced::futures::{SinkExt, StreamExt, channel::mpsc};

    let receiver = receiver.clone();
    Box::pin(iced::stream::channel(1, async move |mut output| {
        let (mut wake_tx, mut wake_rx) = mpsc::channel(1);
        std::thread::spawn(move || loop {
            let received = receiver
                .0
                .lock()
                .expect("GUI wake receiver poisoned")
                .recv();
            if received.is_err() {
                break;
            }
            // Coalesce notifications while the Iced stream is catching up.
            let _ = wake_tx.try_send(());
        });

        while wake_rx.next().await.is_some() {
            if output.send(Message::WorkerWake).await.is_err() {
                break;
            }
        }
    }))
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

fn mode_actions(
    buffer: &cigar_core::Buffer,
) -> Vec<(
    &'static str,
    cigar_core::keys::Key,
    cigar_core::keys::KeyModifiers,
)> {
    use cigar_core::{
        MajorMode,
        keys::{Key, KeyModifiers as M},
    };
    match &buffer.major_mode {
        MajorMode::Dired(_) => vec![
            ("Open entry", Key::Enter, M::NONE),
            ("Parent", Key::Left, M::NONE),
            ("Mark", Key::Char(' '), M::NONE),
            ("Filter", Key::Char('f'), M::NONE),
            ("Rename", Key::Char('r'), M::NONE),
            ("New", Key::Char('a'), M::NONE),
            ("Delete", Key::Char('D'), M::SHIFT),
            ("Copy", Key::Char('c'), M::CONTROL),
            ("Cut", Key::Char('x'), M::CONTROL),
            ("Paste", Key::Char('v'), M::CONTROL),
            ("Copy name", Key::Char('c'), M::NONE),
            ("Copy path", Key::Char('C'), M::SHIFT),
            ("Archive ZIP", Key::Char('z'), M::NONE),
            ("Archive tar.gz", Key::Char('Z'), M::SHIFT),
            ("Dotfiles", Key::Char('.'), M::NONE),
            ("Details", Key::Char('t'), M::NONE),
            ("Sort", Key::Char('s'), M::NONE),
        ],
        MajorMode::GitStatus(_) => vec![
            ("Open", Key::Enter, M::NONE),
            ("Refresh", Key::Char('g'), M::NONE),
            ("Stage", Key::Char('s'), M::NONE),
            ("Unstage", Key::Char('u'), M::NONE),
            ("Discard", Key::Char('k'), M::NONE),
            ("Diff", Key::Char('d'), M::NONE),
            ("Commit", Key::Char('c'), M::NONE),
            ("Branches", Key::Char('b'), M::NONE),
            ("Stash", Key::Char('z'), M::NONE),
            ("Log search", Key::Char('/'), M::NONE),
            ("Next section", Key::Char('n'), M::NONE),
            ("Prev section", Key::Char('p'), M::NONE),
            ("Toggle section", Key::Tab, M::NONE),
            ("Cycle visibility", Key::BackTab, M::NONE),
            ("Commit options", Key::Char('C'), M::SHIFT),
            ("Amend", Key::Char('A'), M::SHIFT),
            ("Remote options", Key::Char('P'), M::SHIFT),
            ("Drop stash", Key::Char('x'), M::NONE),
            ("Branch from stash", Key::Char('B'), M::SHIFT),
        ],
        MajorMode::GitDiff(_) => vec![
            ("Next hunk", Key::Char('n'), M::NONE),
            ("Prev hunk", Key::Char('p'), M::NONE),
            ("Stage hunk", Key::Char('s'), M::NONE),
            ("Unstage hunk", Key::Char('u'), M::NONE),
            ("Discard hunk", Key::Char('k'), M::NONE),
            ("Refresh", Key::Char('g'), M::NONE),
            ("Back", Key::Char('q'), M::NONE),
        ],
        MajorMode::Agenda(_) => vec![
            ("Open source", Key::Enter, M::NONE),
            ("Done", Key::Char('t'), M::NONE),
            ("Capture", Key::Char('a'), M::NONE),
            ("Edit", Key::Char('e'), M::NONE),
            ("Due date", Key::Char('d'), M::NONE),
            ("Category", Key::Char('c'), M::NONE),
            ("Follow link", Key::Char('l'), M::NONE),
            ("Refresh", Key::Char('g'), M::NONE),
        ],
        MajorMode::Keybindings(_) => vec![
            ("Next section", Key::Char('n'), M::NONE),
            ("Prev section", Key::Char('p'), M::NONE),
            ("Close", Key::Char('q'), M::NONE),
        ],
        MajorMode::GitBlame(_) => vec![
            ("Next commit", Key::Char('n'), M::NONE),
            ("Prev commit", Key::Char('p'), M::NONE),
            ("Visit commit", Key::Enter, M::NONE),
            ("Back", Key::Char('q'), M::NONE),
        ],
        MajorMode::Terminal(_) => vec![
            ("Scrollback", Key::Up, M::CONTROL | M::SHIFT),
            (
                "Copy screen/selection",
                Key::Char('c'),
                M::CONTROL | M::SHIFT,
            ),
        ],
        _ => Vec::new(),
    }
}

fn cached_file_preview(app: &App, path: &std::path::Path) -> Option<String> {
    let buffer = app
        .editor
        .buffers
        .iter()
        .find(|buffer| buffer.path.as_deref() == Some(path))?;
    let cursor_line = buffer.line_col().0;
    let first = cursor_line.saturating_sub(2);
    let last = first.saturating_add(5).min(buffer.line_count());
    let mut rows = Vec::new();
    for line in first..last {
        let start = buffer.text.line_to_char(line);
        let length = buffer.text.line(line).len_chars().min(120);
        let mut content = buffer.text.slice(start..start + length).to_string();
        while content.ends_with(['\n', '\r']) {
            content.pop();
        }
        rows.push(content);
    }
    (!rows.is_empty()).then(|| rows.join("\n"))
}

fn mode_preview_path(buffer: &cigar_core::Buffer) -> Option<PathBuf> {
    use cigar_core::{
        MajorMode,
        editor::{AgendaRow, GitStatusRow, GitTarget},
    };
    let (line, _) = buffer.line_col();
    match &buffer.major_mode {
        MajorMode::Dired(state) => state.entries.get(line).map(|entry| entry.path.clone()),
        MajorMode::Agenda(state) => match state.rows.get(line) {
            Some(AgendaRow::Task(task)) => task.link.as_ref().map(|link| link.path.clone()),
            _ => None,
        },
        MajorMode::GitStatus(state) => match state.rows.get(line) {
            Some(GitStatusRow::File { path, .. }) => Some(path.clone()),
            _ => None,
        },
        MajorMode::GitDiff(state) => match &state.source_target {
            GitTarget::File { path, .. } => Some(path.clone()),
            _ => None,
        },
        MajorMode::GitBlame(state) => Some(state.source_path.clone()),
        MajorMode::Text | MajorMode::Terminal(_) | MajorMode::Keybindings(_) => None,
    }
}

fn selected_find_file_path(core: &App) -> Option<PathBuf> {
    core.minibuffer
        .candidates
        .get(core.minibuffer.selected)
        .and_then(|candidate| match &candidate.action {
            cigar_core::app::CandidateAction::File(path) => Some(path.clone()),
            _ => None,
        })
}

fn load_mode_preview(path: &std::path::Path) -> String {
    use std::io::Read;
    if std::fs::metadata(path).is_ok_and(|metadata| metadata.is_dir()) {
        let mut names = std::fs::read_dir(path)
            .ok()
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .take(24)
            .map(|entry| {
                let mut name = entry.file_name().to_string_lossy().into_owned();
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    name.push('/');
                }
                name
            })
            .collect::<Vec<_>>();
        names.sort();
        return if names.is_empty() {
            "(empty directory or unavailable)".into()
        } else {
            names.join("\n")
        };
    }
    let Ok(mut file) = std::fs::File::open(path) else {
        return "(preview unavailable)".into();
    };
    let mut bytes = vec![0; 64 * 1024];
    let Ok(read) = file.read(&mut bytes) else {
        return "(preview unavailable)".into();
    };
    let source = String::from_utf8_lossy(&bytes[..read]);
    let mut lines = source
        .lines()
        .take(8)
        .map(|line| line.chars().take(120).collect::<String>())
        .collect::<Vec<_>>();
    if lines.is_empty() {
        lines.push("(empty file)".into());
    }
    lines.join("\n")
}

fn mode_context(
    app: &App,
    buffer: &cigar_core::Buffer,
    async_preview: Option<(&std::path::Path, &str)>,
) -> Option<(String, String)> {
    use cigar_core::{
        MajorMode,
        editor::{AgendaRow, GitStatusRow, KeybindingsRow},
    };
    let (line, _) = buffer.line_col();
    let result = match &buffer.major_mode {
        MajorMode::Dired(state) => {
            let selected = state
                .entries
                .get(line)
                .map(|entry| {
                    format!(
                        "{}{}  {} bytes{}",
                        if entry.is_dir {
                            "Directory: "
                        } else {
                            "File: "
                        },
                        entry.name,
                        entry.size_bytes,
                        if entry.marked { "  • marked" } else { "" }
                    )
                })
                .unwrap_or_else(|| format!("{} entries", state.entries.len()));
            Some((format!("Directory: {}", state.cwd.display()), selected))
        }
        MajorMode::Agenda(state) => {
            let details = match state.rows.get(line) {
                Some(AgendaRow::Header(category)) => format!("Category: {category}"),
                Some(AgendaRow::Task(task)) => {
                    let details = format!(
                        "{}  ·  {}  ·  {}{}",
                        task.description,
                        task.category,
                        task.due_date.as_deref().unwrap_or("no due date"),
                        if task.done { "  ·  done" } else { "" }
                    );
                    details
                }
                None => format!("{} rows", state.rows.len()),
            };
            Some(("Agenda".into(), details))
        }
        MajorMode::GitStatus(state) => {
            let details = match state.rows.get(line) {
                Some(GitStatusRow::Header(header)) => header.clone(),
                Some(GitStatusRow::Section { title, count }) => format!("{title}: {count} items"),
                Some(GitStatusRow::File {
                    path, kind, staged, ..
                }) => {
                    let details = format!(
                        "{}  ·  {:?}  ·  {}",
                        path.display(),
                        kind,
                        if *staged { "staged" } else { "unstaged" }
                    );
                    details
                }
                Some(GitStatusRow::Stash { name, .. }) => format!("Stash: {name}"),
                Some(GitStatusRow::Commit { summary, .. }) => summary.clone(),
                Some(GitStatusRow::Branch { name, current }) => format!(
                    "{}{}",
                    name,
                    if *current { "  ·  current branch" } else { "" }
                ),
                Some(GitStatusRow::Error(error) | GitStatusRow::Message(error)) => error.clone(),
                None => "No row selected".into(),
            };
            Some((
                format!("Git · {}", state.branch.as_deref().unwrap_or("detached")),
                details,
            ))
        }
        MajorMode::GitDiff(state) => Some((
            "Git diff".into(),
            format!(
                "{}  ·  {:?}",
                state.repo_root.display(),
                state.source_target
            ),
        )),
        MajorMode::GitBlame(state) => state.rows.get(line).map(|row| {
            (
                "Git blame".into(),
                format!(
                    "{}  ·  {}  ·  {}",
                    row.short_commit(),
                    row.author,
                    row.summary
                ),
            )
        }),
        MajorMode::Keybindings(state) => {
            let details = match state.rows.get(line) {
                Some(KeybindingsRow::Section(section)) => format!("Section: {section}"),
                Some(KeybindingsRow::Entry {
                    keys, description, ..
                }) => format!("{keys}  ·  {description}"),
                Some(KeybindingsRow::Title(title) | KeybindingsRow::Note(title)) => title.clone(),
                _ => "Navigate sections with n/p".into(),
            };
            Some(("Keybindings".into(), details))
        }
        MajorMode::Text | MajorMode::Terminal(_) => None,
    };
    result.map(|(title, mut details)| {
        if let Some(path) = mode_preview_path(buffer) {
            let preview = cached_file_preview(app, &path).or_else(|| {
                async_preview.and_then(|(preview_path, text)| {
                    (preview_path == path).then(|| text.to_string())
                })
            });
            if let Some(preview) = preview {
                details.push_str("\nPreview:\n");
                details.push_str(&preview);
            }
        }
        (title, details)
    })
}

fn candidate_selection_keys(current: usize, target: usize) -> Vec<cigar_core::keys::Key> {
    let direction = if target < current {
        cigar_core::keys::Key::Up
    } else {
        cigar_core::keys::Key::Down
    };
    let mut keys = vec![direction; current.abs_diff(target)];
    keys.push(cigar_core::keys::Key::Enter);
    keys
}

fn confirmation_choices(mode: cigar_core::app::MinibufferMode) -> Vec<(&'static str, char)> {
    use cigar_core::app::MinibufferMode as M;
    match mode {
        M::ConfirmQuitSave => vec![
            ("Save", 'y'),
            ("Quit", 'n'),
            ("Save all", 'a'),
            ("Cancel", 'c'),
        ],
        M::ConfirmQuitTerminal => vec![("Quit", 'y'), ("Cancel", 'c')],
        M::ConfirmKillBufferSave => vec![("Save", 'y'), ("Discard", 'n'), ("Cancel", 'c')],
        M::ConfirmKillTerminal => vec![("Close", 'y'), ("Keep", 'n'), ("Cancel", 'c')],
        M::ConfirmForceCloseBuffers => vec![("Force close", 'y'), ("Cancel", 'n')],
        M::ConfirmDiredDelete
        | M::ConfirmDiredArchive
        | M::ConfirmDiredExtract
        | M::ConfirmGitOperation
        | M::ConfirmGitStageAll
        | M::ConfirmCreateFile
        | M::ConfirmCreateNote
        | M::ConfirmCreateAgenda => vec![("Confirm", 'y'), ("Cancel", 'n')],
        _ => Vec::new(),
    }
}

fn build_pane_views(
    core: &App,
    mut previous: Vec<(cigar_core::frontend::PaneSnapshot, cigar_core::EditorState)>,
) -> Vec<(cigar_core::frontend::PaneSnapshot, cigar_core::EditorState)> {
    core.frontend_panes()
        .into_iter()
        .filter_map(|pane| {
            let source_index = core.editor.find_buffer_index_by_id(pane.buffer_id)?;
            let source = &core.editor.buffers[source_index];
            let old_index = previous
                .iter()
                .position(|(_, editor)| editor.current().id == pane.buffer_id);
            if let Some(index) = old_index {
                let (_, editor) = previous.swap_remove(index);
                let view = editor.current();
                if view.text_revision == source.text_revision
                    && view.cursor == source.cursor
                    && view.selection_ranges() == source.selection_ranges()
                    && view.secondary_cursors() == source.secondary_cursors()
                    && std::mem::discriminant(&view.major_mode)
                        == std::mem::discriminant(&source.major_mode)
                {
                    return Some((pane, editor));
                }
            }
            Some((pane, core.editor.frontend_view_for_buffer(pane.buffer_id)?))
        })
        .collect()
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

    fn desktop(core: App) -> Desktop {
        let (preview_tx, preview_rx) = mpsc::channel();
        let mut core = core;
        core.use_frontend_file_previews();
        let pane_views = build_pane_views(&core, Vec::new());
        let wake_receiver = WakeReceiver(core.frontend_wake_receiver());
        let mut desktop = Desktop {
            core,
            pane_views,
            poll_after: std::time::Duration::from_millis(50),
            metrics: presentation::TextMetrics::default(),
            ime: ime::Composition::default(),
            window_focused: true,
            preview_tx,
            preview_rx,
            preview_generation: 0,
            preview_target: None,
            preview_text: None,
            wake_receiver,
            split_layout: None,
        };
        desktop.reconcile_split_layout();
        desktop
    }

    #[test]
    fn split_layout_respects_orientation_and_applies_bounded_resize_events() {
        use cigar_core::app::SplitOrientation;

        let mut vertical = new_split_layout(SplitOrientation::Vertical);
        let split = *vertical.state.layout().splits().next().expect("split");
        assert!(matches!(
            vertical.state.layout(),
            pane_grid::Node::Split {
                axis: pane_grid::Axis::Vertical,
                ratio,
                ..
            } if (*ratio - 0.5).abs() < f32::EPSILON
        ));

        apply_pane_resize(
            &mut vertical.state,
            pane_grid::ResizeEvent { split, ratio: 0.72 },
        );
        assert!(matches!(
            vertical.state.layout(),
            pane_grid::Node::Split { ratio, .. } if (*ratio - 0.72).abs() < f32::EPSILON
        ));
        apply_pane_resize(
            &mut vertical.state,
            pane_grid::ResizeEvent { split, ratio: 0.01 },
        );
        assert!(matches!(
            vertical.state.layout(),
            pane_grid::Node::Split { ratio, .. } if (*ratio - 0.1).abs() < f32::EPSILON
        ));

        let horizontal = new_split_layout(SplitOrientation::Horizontal);
        assert!(matches!(
            horizontal.state.layout(),
            pane_grid::Node::Split {
                axis: pane_grid::Axis::Horizontal,
                ..
            }
        ));
    }

    #[test]
    fn split_layout_tracks_core_split_lifecycle_and_orientation() {
        let mut desktop = desktop(App::new().expect("app"));
        assert!(desktop.split_layout.is_none());

        let _ = desktop.update(Message::Split('v'));
        let vertical = desktop.split_layout.as_ref().expect("vertical layout");
        assert_eq!(vertical.orientation, cigar_core::app::SplitOrientation::Vertical);
        assert_eq!(vertical.state.len(), 2);
        assert!(matches!(
            vertical.state.layout(),
            pane_grid::Node::Split {
                axis: pane_grid::Axis::Vertical,
                ..
            }
        ));

        let _ = desktop.update(Message::Split('h'));
        let horizontal = desktop.split_layout.as_ref().expect("horizontal layout");
        assert_eq!(
            horizontal.orientation,
            cigar_core::app::SplitOrientation::Horizontal
        );
        assert!(matches!(
            horizontal.state.layout(),
            pane_grid::Node::Split {
                axis: pane_grid::Axis::Horizontal,
                ..
            }
        ));
    }

    #[test]
    fn composition_keys_do_not_double_insert_and_focus_loss_rejects_commit() {
        use iced::advanced::input_method::Event as Ime;
        let mut desktop = desktop(App::new().unwrap());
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

    #[test]
    fn split_controls_use_shared_pane_lifecycle() {
        let mut desktop = desktop(App::new().unwrap());
        let _ = desktop.update(Message::Split('v'));
        assert_eq!(desktop.core.pane_count(), 2);
        desktop.core.dispatch(FrontendCommand::FocusPane(0));
        assert_eq!(desktop.core.active_pane(), 0);
    }

    #[test]
    fn pane_views_keep_distinct_buffer_snapshots_without_editor_history() {
        let mut core = App::new().unwrap();
        let other_id = core.editor.alloc_id();
        core.editor
            .add_buffer(cigar_core::Buffer::scratch(other_id));
        core.editor.buffers[1].insert_str("second pane");
        let mut desktop = desktop(core);
        let _ = desktop.update(Message::Split('v'));
        assert_eq!(desktop.pane_views.len(), 2);
        assert_ne!(
            desktop.pane_views[0].1.current().id,
            desktop.pane_views[1].1.current().id
        );
        assert!(!desktop.pane_views[0].1.current_mut().undo());
    }

    #[test]
    fn contextual_dired_actions_map_to_shared_bindings() {
        let buffer = cigar_core::Buffer::dired(12, "/tmp".into(), Vec::new(), String::new());
        let actions = mode_actions(&buffer);
        assert!(actions.iter().any(|(label, key, _)| {
            *label == "Delete" && *key == cigar_core::keys::Key::Char('D')
        }));
        assert!(actions.iter().any(|(label, key, modifiers)| {
            *label == "Paste" && *key == cigar_core::keys::Key::Char('v') && modifiers.ctrl
        }));
        assert!(actions.iter().any(|(label, key, modifiers)| {
            *label == "Archive ZIP" && *key == cigar_core::keys::Key::Char('z') && !modifiers.shift
        }));
    }

    #[test]
    fn contextual_git_blame_and_terminal_actions_use_shared_bindings() {
        let blame = cigar_core::Buffer::git_blame(
            20,
            "/tmp".into(),
            "/tmp/source.rs".into(),
            Vec::new(),
            None,
        );
        assert!(mode_actions(&blame).iter().any(
            |(label, key, _)| *label == "Visit commit" && *key == cigar_core::keys::Key::Enter
        ));

        let terminal = cigar_core::Buffer::terminal(21, "*terminal*".into());
        assert!(
            mode_actions(&terminal)
                .iter()
                .any(|(label, key, modifiers)| {
                    *label == "Scrollback"
                        && *key == cigar_core::keys::Key::Up
                        && modifiers.ctrl
                        && modifiers.shift
                })
        );
    }

    #[test]
    fn candidate_click_navigation_uses_shared_move_then_accept_keys() {
        assert_eq!(
            candidate_selection_keys(2, 5),
            vec![
                cigar_core::keys::Key::Down,
                cigar_core::keys::Key::Down,
                cigar_core::keys::Key::Down,
                cigar_core::keys::Key::Enter,
            ]
        );
        assert_eq!(
            candidate_selection_keys(4, 1),
            vec![
                cigar_core::keys::Key::Up,
                cigar_core::keys::Key::Up,
                cigar_core::keys::Key::Up,
                cigar_core::keys::Key::Enter,
            ]
        );
    }

    #[test]
    fn file_picker_preview_target_tracks_the_selected_candidate_path() {
        let mut core = App::new().expect("app");
        core.focus = cigar_core::app::Focus::Minibuffer(
            cigar_core::app::MinibufferMode::FindFile,
        );
        core.minibuffer.candidates = vec![
            cigar_core::app::Candidate {
                label: "first.rs".into(),
                annotation: String::new(),
                action: cigar_core::app::CandidateAction::File("/tmp/first.rs".into()),
            },
            cigar_core::app::Candidate {
                label: "second.rs".into(),
                annotation: String::new(),
                action: cigar_core::app::CandidateAction::File("/tmp/second.rs".into()),
            },
        ];

        assert_eq!(selected_find_file_path(&core), Some("/tmp/first.rs".into()));
        core.minibuffer.selected = 1;
        assert_eq!(selected_find_file_path(&core), Some("/tmp/second.rs".into()));
    }

    #[test]
    fn destructive_confirmation_choices_match_core_confirmation_characters() {
        use cigar_core::app::MinibufferMode as M;
        assert_eq!(
            confirmation_choices(M::ConfirmQuitSave),
            vec![
                ("Save", 'y'),
                ("Quit", 'n'),
                ("Save all", 'a'),
                ("Cancel", 'c'),
            ]
        );
        assert_eq!(
            confirmation_choices(M::ConfirmDiredDelete),
            vec![("Confirm", 'y'), ("Cancel", 'n')]
        );
        assert!(confirmation_choices(M::FindFile).is_empty());
    }

    #[test]
    fn cached_previews_are_bounded_and_never_open_paths() {
        let mut app = App::new().unwrap();
        let mut open = cigar_core::Buffer::scratch(app.editor.alloc_id());
        open.path = Some("/tmp/already-open.rs".into());
        open.replace_text(
            &format!("{}\nsecond\nthird\nfourth\nfifth\nsixth\n", "x".repeat(300)),
            false,
        );
        let buffer_index = app.editor.add_buffer(open);
        app.editor.buffers[buffer_index].set_cursor_line_col(2, 0);
        let preview = cached_file_preview(&app, std::path::Path::new("/tmp/already-open.rs"))
            .expect("open buffer preview");
        let rows = preview.lines().collect::<Vec<_>>();
        assert!(rows.len() <= 5);
        assert!(rows.iter().all(|row| row.chars().count() <= 120));
        assert!(preview.contains("third"));
        assert!(cached_file_preview(&app, std::path::Path::new("/tmp/not-open.rs")).is_none());
    }

    #[test]
    fn preview_results_from_old_selection_are_discarded() {
        let mut desktop = desktop(App::new().unwrap());
        let old = PathBuf::from("/tmp/old-preview.rs");
        let current = PathBuf::from("/tmp/current-preview.rs");
        desktop.preview_generation = 2;
        desktop.preview_target = Some(current.clone());
        desktop
            .preview_tx
            .send(PreviewResult {
                generation: 1,
                path: old,
                text: "stale".into(),
            })
            .unwrap();
        desktop
            .preview_tx
            .send(PreviewResult {
                generation: 2,
                path: current.clone(),
                text: "current".into(),
            })
            .unwrap();
        desktop.poll_preview_results();
        assert_eq!(desktop.preview_text, Some((current, "current".into())));
    }

    #[test]
    fn asynchronous_preview_output_is_bounded() {
        let path = std::env::temp_dir().join(format!(
            "cigar-gui-preview-{}-{}.txt",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(&path, format!("{}\n", "x".repeat(500)).repeat(50)).unwrap();
        let preview = load_mode_preview(&path);
        let _ = std::fs::remove_file(&path);
        let rows = preview.lines().collect::<Vec<_>>();
        assert!(rows.len() <= 8);
        assert!(rows.iter().all(|row| row.chars().count() <= 120));
    }
}
