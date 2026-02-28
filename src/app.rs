use std::fs;
use std::io::{self, Stdout};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ignore::WalkBuilder;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use regex::RegexBuilder;
use ropey::Rope;

use crate::lsp::LspManager;
use crate::syntax::SyntaxEngine;

const POLL_MS: u64 = 100;
const MAX_CANDIDATES: usize = 200;
const JUMP_ALPHABET: &str = "arstneioqwfpluy;dgjkhzxcvbmn";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Editor,
    Minibuffer(MinibufferMode),
    Jump,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MinibufferMode {
    Command,
    BufferPicker,
    GotoLine,
    MarkPicker,
    FindFile,
    Ripgrep,
    OpenFile,
    LspStart,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandId {
    ExecuteExtendedCommand,
    ConsultBuffer,
    ConsultGotoLine,
    ConsultMark,
    ConsultFind,
    ConsultRipgrep,
    JumpWord,
    FindFile,
    OpenFile,
    SaveBuffer,
    LspStart,
    LspStop,
    LspStatus,
    Quit,
}

#[derive(Clone, Copy, Debug)]
pub struct CommandSpec {
    pub id: CommandId,
    pub name: &'static str,
    pub annotation: &'static str,
}

const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        id: CommandId::ExecuteExtendedCommand,
        name: "execute-extended-command",
        annotation: "M-x dispatcher",
    },
    CommandSpec {
        id: CommandId::ConsultBuffer,
        name: "consult-buffer",
        annotation: "Switch buffers",
    },
    CommandSpec {
        id: CommandId::ConsultGotoLine,
        name: "consult-goto-line",
        annotation: "Jump to line",
    },
    CommandSpec {
        id: CommandId::ConsultMark,
        name: "consult-mark",
        annotation: "Jump to mark ring",
    },
    CommandSpec {
        id: CommandId::ConsultFind,
        name: "consult-find",
        annotation: "Project file picker",
    },
    CommandSpec {
        id: CommandId::ConsultRipgrep,
        name: "consult-ripgrep",
        annotation: "Project text search",
    },
    CommandSpec {
        id: CommandId::JumpWord,
        name: "jump-word",
        annotation: "Avy-style visible word jump",
    },
    CommandSpec {
        id: CommandId::FindFile,
        name: "find-file",
        annotation: "Open file path",
    },
    CommandSpec {
        id: CommandId::OpenFile,
        name: "open-file",
        annotation: "Alias for find-file",
    },
    CommandSpec {
        id: CommandId::SaveBuffer,
        name: "save-buffer",
        annotation: "Write current buffer",
    },
    CommandSpec {
        id: CommandId::LspStart,
        name: "lsp-start",
        annotation: "Start LSP server",
    },
    CommandSpec {
        id: CommandId::LspStop,
        name: "lsp-stop",
        annotation: "Stop LSP server",
    },
    CommandSpec {
        id: CommandId::LspStatus,
        name: "lsp-status",
        annotation: "Show LSP state",
    },
    CommandSpec {
        id: CommandId::Quit,
        name: "quit",
        annotation: "Exit editor",
    },
];

#[derive(Clone, Debug)]
pub struct Buffer {
    pub id: usize,
    pub name: String,
    pub path: Option<PathBuf>,
    pub text: Rope,
    pub cursor: usize,
    pub mark_ring: Vec<usize>,
    pub dirty: bool,
}

impl Buffer {
    pub fn scratch(id: usize) -> Self {
        Self {
            id,
            name: "*scratch*".to_string(),
            path: None,
            text: Rope::from_str("Welcome to Cigar.\n\nM-x or : opens the minibuffer.\n"),
            cursor: 0,
            mark_ring: Vec::new(),
            dirty: false,
        }
    }

    pub fn from_path(id: usize, path: PathBuf) -> Result<Self> {
        let content = fs::read_to_string(&path)?;
        let name = path
            .file_name()
            .and_then(|v| v.to_str())
            .unwrap_or("*buffer*")
            .to_string();
        Ok(Self {
            id,
            name,
            path: Some(path),
            text: Rope::from_str(&content),
            cursor: 0,
            mark_ring: Vec::new(),
            dirty: false,
        })
    }

    pub fn empty_for_path(id: usize, path: PathBuf) -> Self {
        let name = path
            .file_name()
            .and_then(|v| v.to_str())
            .unwrap_or("*buffer*")
            .to_string();
        Self {
            id,
            name,
            path: Some(path),
            text: Rope::new(),
            cursor: 0,
            mark_ring: Vec::new(),
            dirty: false,
        }
    }

    pub fn display_name(&self) -> String {
        if self.dirty {
            format!("{}*", self.name)
        } else {
            self.name.clone()
        }
    }

    pub fn len_chars(&self) -> usize {
        self.text.len_chars()
    }

    pub fn line_count(&self) -> usize {
        self.text.len_lines().max(1)
    }

    pub fn insert_char(&mut self, ch: char) {
        self.text.insert_char(self.cursor, ch);
        self.cursor += 1;
        self.dirty = true;
    }

    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            let start = self.cursor - 1;
            self.text.remove(start..self.cursor);
            self.cursor = start;
            self.dirty = true;
        }
    }

    pub fn line_col(&self) -> (usize, usize) {
        if self.len_chars() == 0 {
            return (0, 0);
        }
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
    next_id: usize,
}

impl EditorState {
    pub fn new() -> Self {
        Self {
            buffers: vec![Buffer::scratch(0)],
            current_buffer: 0,
            next_id: 1,
        }
    }

    pub fn current(&self) -> &Buffer {
        &self.buffers[self.current_buffer]
    }

    pub fn current_mut(&mut self) -> &mut Buffer {
        &mut self.buffers[self.current_buffer]
    }

    pub fn alloc_id(&mut self) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn find_buffer_by_path(&self, path: &Path) -> Option<usize> {
        self.buffers
            .iter()
            .enumerate()
            .find(|(_, buffer)| buffer.path.as_deref() == Some(path))
            .map(|(idx, _)| idx)
    }

    pub fn add_buffer(&mut self, buffer: Buffer) -> usize {
        self.buffers.push(buffer);
        self.buffers.len() - 1
    }
}

#[derive(Clone, Debug)]
pub enum CandidateAction {
    Command(CommandId),
    Buffer(usize),
    Mark(usize),
    File(PathBuf),
    Ripgrep { path: PathBuf, line: usize, col: usize },
}

#[derive(Clone, Debug)]
pub struct Candidate {
    pub label: String,
    pub annotation: String,
    pub action: CandidateAction,
}

#[derive(Debug)]
pub struct MinibufferState {
    pub prompt: String,
    pub input: String,
    pub candidates: Vec<Candidate>,
    pub selected: usize,
}

impl MinibufferState {
    fn new() -> Self {
        Self {
            prompt: String::new(),
            input: String::new(),
            candidates: Vec::new(),
            selected: 0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct JumpTarget {
    pub hint: String,
    pub line: usize,
    pub col: usize,
    pub char_idx: usize,
    pub preview: String,
}

#[derive(Clone, Debug)]
pub struct JumpState {
    pub input: String,
    pub targets: Vec<JumpTarget>,
}

pub struct App {
    pub editor: EditorState,
    pub focus: Focus,
    pub minibuffer: MinibufferState,
    pub jump: Option<JumpState>,
    pub status: String,
    pub syntax: SyntaxEngine,
    running: bool,
    preferred_col: Option<usize>,
    pub root_dir: PathBuf,
    pub lsp: LspManager,
    pub viewport_top: usize,
    pub viewport_rows: usize,
}

impl App {
    pub fn new() -> Result<Self> {
        let root_dir = std::env::current_dir()?;
        Ok(Self {
            editor: EditorState::new(),
            focus: Focus::Editor,
            minibuffer: MinibufferState::new(),
            jump: None,
            status: "Ready".to_string(),
            syntax: SyntaxEngine::new(),
            running: true,
            preferred_col: None,
            root_dir,
            lsp: LspManager::default(),
            viewport_top: 0,
            viewport_rows: 1,
        })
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
            if event::poll(Duration::from_millis(POLL_MS))?
                && let Event::Key(key) = event::read()?
            {
                self.handle_key(key);
            }
        }
        Ok(())
    }

    fn handle_key(&mut self, key: KeyEvent) {
        match self.focus {
            Focus::Editor => self.handle_editor_key(key),
            Focus::Minibuffer(mode) => self.handle_minibuffer_key(key, mode),
            Focus::Jump => self.handle_jump_key(key),
        }
    }

    fn handle_editor_key(&mut self, key: KeyEvent) {
        match (key.code, key.modifiers) {
            (KeyCode::Char('q'), KeyModifiers::CONTROL) => self.running = false,
            (KeyCode::Char('s'), KeyModifiers::CONTROL) => {
                let _ = self.save_current_buffer();
            }
            (KeyCode::Char('x'), m) if m.contains(KeyModifiers::ALT) => {
                self.open_command_prompt("M-x ".to_string())
            }
            (KeyCode::Char(':'), KeyModifiers::NONE) => self.open_command_prompt(":".to_string()),
            (KeyCode::Char(';'), m) if m.contains(KeyModifiers::ALT) => self.open_jump_mode(),
            (KeyCode::Char(' '), KeyModifiers::CONTROL) => {
                let cursor = self.editor.current().cursor;
                self.editor.current_mut().mark_ring.push(cursor);
                self.status = "Mark pushed".to_string();
            }
            (KeyCode::Left, _) => {
                self.editor.current_mut().move_left();
                self.preferred_col = None;
                self.ensure_cursor_visible();
            }
            (KeyCode::Right, _) => {
                self.editor.current_mut().move_right();
                self.preferred_col = None;
                self.ensure_cursor_visible();
            }
            (KeyCode::Up, _) => self.move_vertical(-1),
            (KeyCode::Down, _) => self.move_vertical(1),
            (KeyCode::PageUp, _) => self.move_vertical(-(self.viewport_rows as isize)),
            (KeyCode::PageDown, _) => self.move_vertical(self.viewport_rows as isize),
            (KeyCode::Backspace, _) => {
                self.editor.current_mut().backspace();
                self.preferred_col = None;
                self.ensure_cursor_visible();
            }
            (KeyCode::Enter, _) => {
                self.editor.current_mut().insert_char('\n');
                self.preferred_col = None;
                self.ensure_cursor_visible();
            }
            (KeyCode::Char(ch), KeyModifiers::NONE | KeyModifiers::SHIFT) => {
                self.editor.current_mut().insert_char(ch);
                self.preferred_col = None;
                self.ensure_cursor_visible();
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
                self.refresh_candidates(mode);
            }
            KeyCode::Up => {
                self.minibuffer.selected = self.minibuffer.selected.saturating_sub(1);
            }
            KeyCode::Down => {
                if self.minibuffer.selected + 1 < self.minibuffer.candidates.len() {
                    self.minibuffer.selected += 1;
                }
            }
            KeyCode::Tab => {
                if let Some(next) = self
                    .minibuffer
                    .candidates
                    .get(self.minibuffer.selected)
                    .map(|c| c.label.clone())
                {
                    self.minibuffer.input = next;
                    self.refresh_candidates(mode);
                }
            }
            KeyCode::Char(ch) => {
                self.minibuffer.input.push(ch);
                self.refresh_candidates(mode);
            }
            _ => {}
        }
    }

    fn handle_jump_key(&mut self, key: KeyEvent) {
        let Some(state) = &mut self.jump else {
            self.focus = Focus::Editor;
            return;
        };

        match key.code {
            KeyCode::Esc => {
                self.jump = None;
                self.focus = Focus::Editor;
                self.status = "Jump cancelled".to_string();
            }
            KeyCode::Backspace => {
                state.input.pop();
            }
            KeyCode::Enter => {
                if let Some(target) = self.filtered_jump_targets().first().cloned() {
                    self.jump_to_target(&target);
                }
            }
            KeyCode::Char(ch) if ch.is_ascii_alphabetic() || ch == ';' => {
                state.input.push(ch.to_ascii_lowercase());
                let matches = state
                    .targets
                    .iter()
                    .filter(|target| target.hint.starts_with(&state.input))
                    .cloned()
                    .collect::<Vec<_>>();
                if matches.len() == 1 && matches[0].hint == state.input {
                    let target = matches[0].clone();
                    self.jump_to_target(&target);
                } else if matches.is_empty() {
                    self.status = "No jump matches".to_string();
                }
            }
            _ => {}
        }
    }

    fn jump_to_target(&mut self, target: &JumpTarget) {
        self.editor.current_mut().cursor = target.char_idx;
        self.ensure_cursor_visible();
        self.status = format!("Jumped to line {} col {}", target.line + 1, target.col + 1);
        self.jump = None;
        self.focus = Focus::Editor;
    }

    fn open_jump_mode(&mut self) {
        let targets = self.collect_jump_targets();
        if targets.is_empty() {
            self.status = "No visible jump targets".to_string();
            return;
        }
        self.jump = Some(JumpState {
            input: String::new(),
            targets,
        });
        self.focus = Focus::Jump;
        self.status = "Jump mode: type hint".to_string();
    }

    fn collect_jump_targets(&self) -> Vec<JumpTarget> {
        let buffer = self.editor.current();
        let start_line = self.viewport_top;
        let end_line = (self.viewport_top + self.viewport_rows).min(buffer.line_count());

        let mut raw_targets = Vec::new();
        for line_idx in start_line..end_line {
            let line_text = buffer.text.line(line_idx).to_string();
            let mut prev_word = false;
            for (col, ch) in line_text.chars().enumerate() {
                let is_word = ch.is_ascii_alphanumeric() || ch == '_';
                if is_word && !prev_word {
                    let char_idx = buffer.text.line_to_char(line_idx) + col;
                    raw_targets.push((line_idx, col, char_idx, line_text.trim().to_string()));
                }
                prev_word = is_word;
            }
        }

        let hints = generate_hints(raw_targets.len());
        raw_targets
            .into_iter()
            .zip(hints)
            .map(|((line, col, char_idx, preview), hint)| JumpTarget {
                hint,
                line,
                col,
                char_idx,
                preview,
            })
            .collect()
    }

    pub fn filtered_jump_targets(&self) -> Vec<JumpTarget> {
        let Some(state) = &self.jump else {
            return Vec::new();
        };
        if state.input.is_empty() {
            return state.targets.clone();
        }
        state
            .targets
            .iter()
            .filter(|target| target.hint.starts_with(&state.input))
            .cloned()
            .collect()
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
        self.ensure_cursor_visible();
    }

    pub fn update_viewport_rows(&mut self, rows: usize) {
        self.viewport_rows = rows.max(1);
        self.ensure_cursor_visible();
    }

    fn ensure_cursor_visible(&mut self) {
        let cursor_line = self.editor.current().line_col().0;
        if cursor_line < self.viewport_top {
            self.viewport_top = cursor_line;
            return;
        }
        let end = self.viewport_top + self.viewport_rows;
        if cursor_line >= end {
            self.viewport_top = cursor_line + 1 - self.viewport_rows;
        }
    }

    fn open_command_prompt(&mut self, prompt: String) {
        self.focus = Focus::Minibuffer(MinibufferMode::Command);
        self.minibuffer.prompt = prompt;
        self.minibuffer.input.clear();
        self.refresh_candidates(MinibufferMode::Command);
    }

    fn open_buffer_picker(&mut self) {
        self.focus = Focus::Minibuffer(MinibufferMode::BufferPicker);
        self.minibuffer.prompt = "consult-buffer ".to_string();
        self.minibuffer.input.clear();
        self.refresh_candidates(MinibufferMode::BufferPicker);
    }

    fn open_mark_picker(&mut self) {
        self.focus = Focus::Minibuffer(MinibufferMode::MarkPicker);
        self.minibuffer.prompt = "consult-mark ".to_string();
        self.minibuffer.input.clear();
        self.refresh_candidates(MinibufferMode::MarkPicker);
    }

    fn open_goto_line_prompt(&mut self) {
        self.focus = Focus::Minibuffer(MinibufferMode::GotoLine);
        self.minibuffer.prompt = "consult-goto-line ".to_string();
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
    }

    fn open_find_file_picker(&mut self) {
        self.focus = Focus::Minibuffer(MinibufferMode::FindFile);
        self.minibuffer.prompt = "consult-find ".to_string();
        self.minibuffer.input.clear();
        self.refresh_candidates(MinibufferMode::FindFile);
    }

    fn open_ripgrep_picker(&mut self) {
        self.focus = Focus::Minibuffer(MinibufferMode::Ripgrep);
        self.minibuffer.prompt = "consult-ripgrep ".to_string();
        self.minibuffer.input.clear();
        self.refresh_candidates(MinibufferMode::Ripgrep);
    }

    fn open_open_file_prompt(&mut self) {
        self.focus = Focus::Minibuffer(MinibufferMode::OpenFile);
        self.minibuffer.prompt = "find-file ".to_string();
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
    }

    fn open_lsp_start_prompt(&mut self) {
        self.focus = Focus::Minibuffer(MinibufferMode::LspStart);
        self.minibuffer.prompt = "lsp-start ".to_string();
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
    }

    fn cancel_minibuffer(&mut self, msg: &str) {
        self.status = msg.to_string();
        self.focus = Focus::Editor;
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
    }

    fn accept_minibuffer(&mut self, mode: MinibufferMode) {
        match mode {
            MinibufferMode::Command
            | MinibufferMode::BufferPicker
            | MinibufferMode::MarkPicker
            | MinibufferMode::FindFile
            | MinibufferMode::Ripgrep => {
                let action = self
                    .minibuffer
                    .candidates
                    .get(self.minibuffer.selected)
                    .map(|c| c.action.clone());
                if let Some(action) = action {
                    self.execute_candidate(action);
                } else {
                    self.status = "No candidate selected".to_string();
                    self.focus = Focus::Editor;
                }
            }
            MinibufferMode::GotoLine => {
                if let Ok(line) = self.minibuffer.input.trim().parse::<usize>() {
                    let zero_based = line.saturating_sub(1);
                    self.editor.current_mut().set_cursor_line_col(zero_based, 0);
                    self.ensure_cursor_visible();
                    self.status = format!("Moved to line {line}");
                    self.focus = Focus::Editor;
                } else {
                    self.status = "Expected a line number".to_string();
                }
            }
            MinibufferMode::OpenFile => {
                let input = self.minibuffer.input.trim().to_string();
                if input.is_empty() {
                    self.status = "Expected file path".to_string();
                } else {
                    let _ = self.open_path(input);
                }
            }
            MinibufferMode::LspStart => {
                let cmd = self.minibuffer.input.trim().to_string();
                match self.lsp.start(cmd, &self.root_dir) {
                    Ok(msg) => self.status = msg,
                    Err(err) => self.status = err,
                }
                self.focus = Focus::Editor;
            }
        }
    }

    fn execute_candidate(&mut self, action: CandidateAction) {
        match action {
            CandidateAction::Command(id) => self.run_command(id),
            CandidateAction::Buffer(idx) => {
                self.editor.current_buffer = idx;
                self.ensure_cursor_visible();
                self.status = format!("Switched to {}", self.editor.current().name);
                self.focus = Focus::Editor;
            }
            CandidateAction::Mark(pos) => {
                self.editor.current_mut().cursor = pos;
                self.ensure_cursor_visible();
                self.status = "Moved to mark".to_string();
                self.focus = Focus::Editor;
            }
            CandidateAction::File(path) => {
                let _ = self.open_path(path);
            }
            CandidateAction::Ripgrep { path, line, col } => {
                let _ = self.open_path(path.clone());
                self.editor
                    .current_mut()
                    .set_cursor_line_col(line.saturating_sub(1), col.saturating_sub(1));
                self.ensure_cursor_visible();
                self.status = format!(
                    "Jumped to {}:{}:{}",
                    path.display(),
                    line.max(1),
                    col.max(1)
                );
                self.focus = Focus::Editor;
            }
        }
    }

    fn run_command(&mut self, id: CommandId) {
        match id {
            CommandId::ExecuteExtendedCommand => self.open_command_prompt("M-x ".to_string()),
            CommandId::ConsultBuffer => self.open_buffer_picker(),
            CommandId::ConsultGotoLine => self.open_goto_line_prompt(),
            CommandId::ConsultMark => self.open_mark_picker(),
            CommandId::ConsultFind => self.open_find_file_picker(),
            CommandId::ConsultRipgrep => self.open_ripgrep_picker(),
            CommandId::JumpWord => self.open_jump_mode(),
            CommandId::FindFile | CommandId::OpenFile => self.open_open_file_prompt(),
            CommandId::SaveBuffer => {
                let _ = self.save_current_buffer();
                self.focus = Focus::Editor;
            }
            CommandId::LspStart => self.open_lsp_start_prompt(),
            CommandId::LspStop => {
                self.status = self.lsp.stop();
                self.focus = Focus::Editor;
            }
            CommandId::LspStatus => {
                self.status = self.lsp.status();
                self.focus = Focus::Editor;
            }
            CommandId::Quit => {
                self.status = "Bye".to_string();
                self.running = false;
            }
        }
    }

    fn refresh_candidates(&mut self, mode: MinibufferMode) {
        let input = self.minibuffer.input.trim().to_string();
        let mut candidates = match mode {
            MinibufferMode::Command => command_candidates(),
            MinibufferMode::BufferPicker => self
                .editor
                .buffers
                .iter()
                .enumerate()
                .map(|(idx, buffer)| Candidate {
                    label: buffer.display_name(),
                    annotation: buffer
                        .path
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| "scratch".to_string()),
                    action: CandidateAction::Buffer(idx),
                })
                .collect(),
            MinibufferMode::MarkPicker => self
                .editor
                .current()
                .mark_ring
                .iter()
                .rev()
                .copied()
                .map(|pos| {
                    let line = self.editor.current().text.char_to_line(pos) + 1;
                    Candidate {
                        label: format!("line {line}"),
                        annotation: format!("char {}", pos + 1),
                        action: CandidateAction::Mark(pos),
                    }
                })
                .collect(),
            MinibufferMode::FindFile => self.find_file_candidates(),
            MinibufferMode::Ripgrep => self.ripgrep_candidates(),
            MinibufferMode::GotoLine | MinibufferMode::OpenFile | MinibufferMode::LspStart => {
                Vec::new()
            }
        };

        if !input.is_empty() && !matches!(mode, MinibufferMode::Ripgrep) {
            candidates.retain(|candidate| {
                orderless_match(&candidate.label, &input)
                    || orderless_match(&candidate.annotation, &input)
            });
        }

        candidates.truncate(MAX_CANDIDATES);
        self.minibuffer.candidates = candidates;
        self.minibuffer.selected = self
            .minibuffer
            .selected
            .min(self.minibuffer.candidates.len().saturating_sub(1));
    }

    fn open_path(&mut self, path: impl AsRef<Path>) -> Result<()> {
        let path = normalize_path(path.as_ref(), &self.root_dir);
        if let Some(existing) = self.editor.find_buffer_by_path(&path) {
            self.editor.current_buffer = existing;
            self.ensure_cursor_visible();
            self.status = format!("Switched to {}", path.display());
            self.focus = Focus::Editor;
            return Ok(());
        }

        let id = self.editor.alloc_id();
        let buffer = if path.exists() {
            Buffer::from_path(id, path.clone())?
        } else {
            Buffer::empty_for_path(id, path.clone())
        };

        let idx = self.editor.add_buffer(buffer);
        self.editor.current_buffer = idx;
        self.viewport_top = 0;
        self.status = format!("Opened {}", path.display());
        self.focus = Focus::Editor;
        Ok(())
    }

    fn save_current_buffer(&mut self) -> Result<()> {
        let buffer = self.editor.current_mut();
        if let Some(path) = &buffer.path {
            fs::write(path, buffer.text.to_string())?;
            buffer.dirty = false;
            self.status = format!("Saved {}", path.display());
        } else {
            self.status = "Current buffer has no file path. Use M-x find-file.".to_string();
        }
        Ok(())
    }

    fn find_file_candidates(&self) -> Vec<Candidate> {
        let mut out = Vec::new();
        for result in WalkBuilder::new(&self.root_dir)
            .hidden(false)
            .git_ignore(true)
            .build()
        {
            let Ok(entry) = result else {
                continue;
            };
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let rel = path.strip_prefix(&self.root_dir).unwrap_or(path);
            out.push(Candidate {
                label: rel.display().to_string(),
                annotation: "file".to_string(),
                action: CandidateAction::File(path.to_path_buf()),
            });
            if out.len() >= MAX_CANDIDATES {
                break;
            }
        }
        out
    }

    fn ripgrep_candidates(&self) -> Vec<Candidate> {
        let pattern = self.minibuffer.input.trim();
        if pattern.len() < 2 {
            return Vec::new();
        }

        let Ok(regex) = RegexBuilder::new(pattern).case_insensitive(true).build() else {
            return Vec::new();
        };

        let mut out = Vec::new();
        for result in WalkBuilder::new(&self.root_dir)
            .hidden(false)
            .git_ignore(true)
            .build()
        {
            let Ok(entry) = result else {
                continue;
            };
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Ok(content) = fs::read_to_string(path) else {
                continue;
            };
            for (line_idx, line) in content.lines().enumerate() {
                if let Some(mat) = regex.find(line) {
                    let rel = path.strip_prefix(&self.root_dir).unwrap_or(path);
                    out.push(Candidate {
                        label: format!("{}:{}", rel.display(), line_idx + 1),
                        annotation: line.trim().to_string(),
                        action: CandidateAction::Ripgrep {
                            path: path.to_path_buf(),
                            line: line_idx + 1,
                            col: mat.start() + 1,
                        },
                    });
                    if out.len() >= MAX_CANDIDATES {
                        return out;
                    }
                }
            }
        }
        out
    }

    pub fn current_buffer_extension(&self) -> Option<&str> {
        self.editor
            .current()
            .path
            .as_ref()
            .and_then(|path| path.extension())
            .and_then(|ext| ext.to_str())
    }
}

fn command_candidates() -> Vec<Candidate> {
    COMMANDS
        .iter()
        .map(|spec| Candidate {
            label: spec.name.to_string(),
            annotation: spec.annotation.to_string(),
            action: CandidateAction::Command(spec.id),
        })
        .collect()
}

fn orderless_match(candidate: &str, input: &str) -> bool {
    let hay = candidate.to_lowercase();
    input
        .split_whitespace()
        .all(|part| hay.contains(&part.to_lowercase()))
}

fn normalize_path(path: &Path, root: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    }
}

fn generate_hints(count: usize) -> Vec<String> {
    let alphabet: Vec<char> = JUMP_ALPHABET.chars().collect();
    if count == 0 || alphabet.is_empty() {
        return Vec::new();
    }

    let base = alphabet.len();
    let mut hints = Vec::with_capacity(count);
    let mut n = 0usize;
    while hints.len() < count {
        let mut x = n;
        let mut chars = vec![alphabet[x % base]];
        x /= base;
        while x > 0 {
            chars.push(alphabet[x % base]);
            x /= base;
        }
        chars.reverse();
        hints.push(chars.into_iter().collect());
        n += 1;
    }
    hints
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
