use std::io::{self, Stdout};
use std::time::Duration;

use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ropey::Rope;

const POLL_MS: u64 = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Editor,
    Minibuffer(MinibufferMode),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MinibufferMode {
    Command,
    BufferPicker,
    GotoLine,
    MarkPicker,
}

#[derive(Clone, Debug)]
pub struct Buffer {
    pub id: usize,
    pub name: String,
    pub text: Rope,
    pub cursor: usize,
    pub mark_ring: Vec<usize>,
}

impl Buffer {
    pub fn new(id: usize, name: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            text: Rope::from_str(&text.into()),
            cursor: 0,
            mark_ring: Vec::new(),
        }
    }

    pub fn len_chars(&self) -> usize {
        self.text.len_chars()
    }

    pub fn insert_char(&mut self, ch: char) {
        self.text.insert_char(self.cursor, ch);
        self.cursor += 1;
    }

    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            let start = self.cursor - 1;
            self.text.remove(start..self.cursor);
            self.cursor = start;
        }
    }

    pub fn line_col(&self) -> (usize, usize) {
        let line = self.text.char_to_line(self.cursor.min(self.len_chars().saturating_sub(1)));
        let col = self.cursor.saturating_sub(self.text.line_to_char(line));
        (line, col)
    }

    pub fn set_cursor_line_col(&mut self, line: usize, col: usize) {
        let line = line.min(self.text.len_lines().saturating_sub(1));
        let start = self.text.line_to_char(line);
        let end = self.text.line_to_char(line + 1);
        let max_col = end.saturating_sub(start);
        self.cursor = start + col.min(max_col);
    }

    pub fn move_left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub fn move_right(&mut self) {
        self.cursor = (self.cursor + 1).min(self.len_chars().saturating_sub(1));
    }
}

#[derive(Debug)]
pub struct EditorState {
    pub buffers: Vec<Buffer>,
    pub current_buffer: usize,
}

impl EditorState {
    pub fn new() -> Self {
        Self {
            buffers: vec![
                Buffer::new(
                    0,
                    "*scratch*",
                    "Welcome to Cigar.\n\nM-x or : opens the minibuffer.\n",
                ),
                Buffer::new(1, "*notes*", "Second buffer for consult-buffer.\n"),
            ],
            current_buffer: 0,
        }
    }

    pub fn current(&self) -> &Buffer {
        &self.buffers[self.current_buffer]
    }

    pub fn current_mut(&mut self) -> &mut Buffer {
        &mut self.buffers[self.current_buffer]
    }
}

#[derive(Debug)]
pub struct MinibufferState {
    pub prompt: String,
    pub input: String,
    pub items: Vec<String>,
    pub selected: usize,
}

impl MinibufferState {
    fn new() -> Self {
        Self {
            prompt: String::new(),
            input: String::new(),
            items: Vec::new(),
            selected: 0,
        }
    }
}

pub struct App {
    pub editor: EditorState,
    pub focus: Focus,
    pub minibuffer: MinibufferState,
    pub status: String,
    running: bool,
    preferred_col: Option<usize>,
    minibuffer_positions: Vec<usize>,
}

impl App {
    pub fn new() -> Self {
        Self {
            editor: EditorState::new(),
            focus: Focus::Editor,
            minibuffer: MinibufferState::new(),
            status: "Ready".to_string(),
            running: true,
            preferred_col: None,
            minibuffer_positions: Vec::new(),
        }
    }

    pub fn run(&mut self) -> Result<()> {
        let mut terminal = setup_terminal()?;
        let result = self.run_loop(&mut terminal);
        let restore = restore_terminal(terminal);
        result.and(restore)
    }

    fn run_loop(&mut self, terminal: &mut Terminal<CrosstermBackend<Stdout>>) -> Result<()> {
        while self.running {
            terminal.draw(|frame| crate::ui::draw(frame, self))?;
            if event::poll(Duration::from_millis(POLL_MS))? {
                if let Event::Key(key) = event::read()? {
                    self.handle_key(key);
                }
            }
        }
        Ok(())
    }

    fn handle_key(&mut self, key: KeyEvent) {
        match self.focus {
            Focus::Editor => self.handle_editor_key(key),
            Focus::Minibuffer(mode) => self.handle_minibuffer_key(key, mode),
        }
    }

    fn handle_editor_key(&mut self, key: KeyEvent) {
        match (key.code, key.modifiers) {
            (KeyCode::Char('q'), KeyModifiers::CONTROL) => self.running = false,
            (KeyCode::Char('x'), m) if m.contains(KeyModifiers::ALT) => {
                self.open_command_prompt("M-x ".to_string())
            }
            (KeyCode::Char(':'), KeyModifiers::NONE) => self.open_command_prompt(":".to_string()),
            (KeyCode::Char(' '), KeyModifiers::CONTROL) => {
                let cursor = self.editor.current().cursor;
                self.editor.current_mut().mark_ring.push(cursor);
                self.status = "Mark pushed".to_string();
            }
            (KeyCode::Left, _) => {
                self.editor.current_mut().move_left();
                self.preferred_col = None;
            }
            (KeyCode::Right, _) => {
                self.editor.current_mut().move_right();
                self.preferred_col = None;
            }
            (KeyCode::Up, _) => self.move_vertical(-1),
            (KeyCode::Down, _) => self.move_vertical(1),
            (KeyCode::Backspace, _) => {
                self.editor.current_mut().backspace();
                self.preferred_col = None;
            }
            (KeyCode::Enter, _) => {
                self.editor.current_mut().insert_char('\n');
                self.preferred_col = None;
            }
            (KeyCode::Char(ch), KeyModifiers::NONE | KeyModifiers::SHIFT) => {
                self.editor.current_mut().insert_char(ch);
                self.preferred_col = None;
            }
            _ => {}
        }
    }

    fn handle_minibuffer_key(&mut self, key: KeyEvent, mode: MinibufferMode) {
        match key.code {
            KeyCode::Esc => self.cancel_minibuffer("Cancelled"),
            KeyCode::Enter => self.accept_minibuffer(mode),
            KeyCode::Backspace => {
                self.minibuffer.input.pop();
                self.refresh_items(mode);
            }
            KeyCode::Up => {
                self.minibuffer.selected = self.minibuffer.selected.saturating_sub(1);
            }
            KeyCode::Down => {
                if self.minibuffer.selected + 1 < self.minibuffer.items.len() {
                    self.minibuffer.selected += 1;
                }
            }
            KeyCode::Tab => {
                if let Some(next) = self.minibuffer.items.get(self.minibuffer.selected).cloned() {
                    self.minibuffer.input = next;
                    self.refresh_items(mode);
                }
            }
            KeyCode::Char(ch) => {
                self.minibuffer.input.push(ch);
                self.refresh_items(mode);
            }
            _ => {}
        }
    }

    fn move_vertical(&mut self, direction: isize) {
        let (line, col) = self.editor.current().line_col();
        let preferred = self.preferred_col.unwrap_or(col);
        let target_line = if direction < 0 {
            line.saturating_sub(direction.unsigned_abs())
        } else {
            line.saturating_add(direction as usize)
        };
        self.editor
            .current_mut()
            .set_cursor_line_col(target_line, preferred);
        self.preferred_col = Some(preferred);
    }

    fn open_command_prompt(&mut self, prompt: String) {
        self.focus = Focus::Minibuffer(MinibufferMode::Command);
        self.minibuffer.prompt = prompt;
        self.minibuffer.input.clear();
        self.minibuffer.items = command_list();
        self.minibuffer.selected = 0;
    }

    fn open_buffer_picker(&mut self) {
        self.focus = Focus::Minibuffer(MinibufferMode::BufferPicker);
        self.minibuffer.prompt = "consult-buffer ".to_string();
        self.minibuffer.input.clear();
        self.refresh_items(MinibufferMode::BufferPicker);
    }

    fn open_goto_line(&mut self) {
        self.focus = Focus::Minibuffer(MinibufferMode::GotoLine);
        self.minibuffer.prompt = "consult-goto-line ".to_string();
        self.minibuffer.input.clear();
        self.minibuffer.items.clear();
        self.minibuffer.selected = 0;
    }

    fn open_mark_picker(&mut self) {
        self.focus = Focus::Minibuffer(MinibufferMode::MarkPicker);
        self.minibuffer.prompt = "consult-mark ".to_string();
        self.minibuffer.input.clear();
        self.refresh_items(MinibufferMode::MarkPicker);
    }

    fn cancel_minibuffer(&mut self, msg: &str) {
        self.status = msg.to_string();
        self.focus = Focus::Editor;
        self.minibuffer.input.clear();
        self.minibuffer.items.clear();
        self.minibuffer.selected = 0;
    }

    fn accept_minibuffer(&mut self, mode: MinibufferMode) {
        match mode {
            MinibufferMode::Command => {
                let cmd = self.minibuffer.input.trim();
                let fallback = self.minibuffer.items.get(self.minibuffer.selected);
                let cmd = if cmd.is_empty() {
                    fallback.cloned().unwrap_or_default()
                } else {
                    cmd.to_string()
                };
                self.run_command(&cmd);
            }
            MinibufferMode::BufferPicker => {
                if let Some(name) = self.minibuffer.items.get(self.minibuffer.selected) {
                    if let Some((idx, _)) = self
                        .editor
                        .buffers
                        .iter()
                        .enumerate()
                        .find(|(_, b)| &b.name == name)
                    {
                        self.editor.current_buffer = idx;
                        self.status = format!("Switched to {name}");
                    }
                }
                self.focus = Focus::Editor;
            }
            MinibufferMode::GotoLine => {
                let parsed = self.minibuffer.input.trim().parse::<usize>();
                if let Ok(line) = parsed {
                    let zero_based = line.saturating_sub(1);
                    self.editor.current_mut().set_cursor_line_col(zero_based, 0);
                    self.status = format!("Moved to line {line}");
                    self.focus = Focus::Editor;
                } else {
                    self.status = "Expected a line number".to_string();
                }
            }
            MinibufferMode::MarkPicker => {
                if let Some(pos) = self.minibuffer_positions.get(self.minibuffer.selected).copied() {
                    self.editor.current_mut().cursor = pos;
                    self.status = "Moved to mark".to_string();
                }
                self.focus = Focus::Editor;
            }
        }
    }

    fn run_command(&mut self, cmd: &str) {
        match cmd {
            "quit" => {
                self.status = "Bye".to_string();
                self.running = false;
            }
            "consult-buffer" => self.open_buffer_picker(),
            "consult-goto-line" => self.open_goto_line(),
            "consult-mark" => {
                self.open_mark_picker();
            }
            "consult-find" => {
                self.status = "consult-find stub".to_string();
                self.focus = Focus::Editor;
            }
            "consult-ripgrep" => {
                self.status = "consult-ripgrep stub".to_string();
                self.focus = Focus::Editor;
            }
            "execute-extended-command" => self.open_command_prompt("M-x ".to_string()),
            _ => {
                self.status = format!("Unknown command: {cmd}");
                self.focus = Focus::Editor;
            }
        }
    }

    fn refresh_items(&mut self, mode: MinibufferMode) {
        let mut items = match mode {
            MinibufferMode::Command => {
                self.minibuffer_positions.clear();
                command_list()
            }
            MinibufferMode::BufferPicker => {
                self.minibuffer_positions.clear();
                self.editor
                    .buffers
                    .iter()
                    .map(|b| b.name.clone())
                    .collect::<Vec<_>>()
            }
            MinibufferMode::MarkPicker => {
                let buffer = self.editor.current();
                let marks = buffer.mark_ring.iter().rev().copied().collect::<Vec<_>>();
                let labels = marks
                    .iter()
                    .map(|pos| {
                        let line = buffer.text.char_to_line(*pos) + 1;
                        format!("line {line} (char {})", pos + 1)
                    })
                    .collect::<Vec<_>>();
                self.minibuffer_positions = marks;
                labels
            }
            MinibufferMode::GotoLine => {
                self.minibuffer_positions.clear();
                Vec::new()
            }
        };
        if !self.minibuffer.input.trim().is_empty() {
            items.retain(|item| orderless_match(item, &self.minibuffer.input));
        }
        self.minibuffer.items = items;
        self.minibuffer.selected = self
            .minibuffer
            .selected
            .min(self.minibuffer.items.len().saturating_sub(1));
    }
}

fn command_list() -> Vec<String> {
    [
        "execute-extended-command",
        "consult-buffer",
        "consult-goto-line",
        "consult-mark",
        "consult-find",
        "consult-ripgrep",
        "quit",
    ]
    .into_iter()
    .map(ToString::to_string)
    .collect()
}

fn orderless_match(candidate: &str, input: &str) -> bool {
    let hay = candidate.to_lowercase();
    input
        .split_whitespace()
        .all(|part| hay.contains(&part.to_lowercase()))
}

fn setup_terminal() -> Result<Terminal<CrosstermBackend<Stdout>>> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    Ok(Terminal::new(backend)?)
}

fn restore_terminal(mut terminal: Terminal<CrosstermBackend<Stdout>>) -> Result<()> {
    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    Ok(())
}
