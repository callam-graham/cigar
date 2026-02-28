use std::fs;
use std::io::{self, Stdout};
use std::path::{Path, PathBuf};
use std::process::Command as ProcessCommand;
use std::time::Duration;

use anyhow::Result;
use crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyModifiers, KeyboardEnhancementFlags,
    PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ignore::WalkBuilder;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use regex::RegexBuilder;
use ropey::Rope;

use crate::lsp::{CompletionItemData, DiagnosticItem, LspManager};
use crate::syntax::SyntaxEngine;

const POLL_MS: u64 = 100;
const MAX_CANDIDATES: usize = 200;
const JUMP_ALPHABET: &str = "arstneioqwfpluy;dgjkhzxcvbmn";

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
    FindFile,
    ConfirmCreateFile,
    Ripgrep,
    LspCompletion,
    JumpCharTarget,
    JumpCharHint,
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
    LspDefinition,
    LspHover,
    LspComplete,
    LspDiagnostics,
    LspDiagnosticNext,
    LspDiagnosticPrev,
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
        annotation: "F4 dispatcher",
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
        id: CommandId::LspDefinition,
        name: "lsp-definition",
        annotation: "Go to symbol definition",
    },
    CommandSpec {
        id: CommandId::LspHover,
        name: "lsp-hover",
        annotation: "Show hover docs at cursor",
    },
    CommandSpec {
        id: CommandId::LspComplete,
        name: "lsp-complete",
        annotation: "Show LSP completion candidates",
    },
    CommandSpec {
        id: CommandId::LspDiagnostics,
        name: "lsp-diagnostics",
        annotation: "Toggle diagnostics panel",
    },
    CommandSpec {
        id: CommandId::LspDiagnosticNext,
        name: "lsp-diagnostic-next",
        annotation: "Jump to next diagnostic",
    },
    CommandSpec {
        id: CommandId::LspDiagnosticPrev,
        name: "lsp-diagnostic-prev",
        annotation: "Jump to previous diagnostic",
    },
    CommandSpec {
        id: CommandId::Quit,
        name: "quit",
        annotation: "Exit editor",
    },
];

#[derive(Clone, Debug)]
struct BufferSnapshot {
    text: String,
    cursor: usize,
}

#[derive(Clone, Debug)]
pub struct Buffer {
    pub id: usize,
    pub name: String,
    pub path: Option<PathBuf>,
    pub text: Rope,
    pub cursor: usize,
    pub mark_ring: Vec<usize>,
    pub dirty: bool,
    pub lsp_version: i32,
    undo_stack: Vec<BufferSnapshot>,
    redo_stack: Vec<BufferSnapshot>,
}

impl Buffer {
    pub fn scratch(id: usize) -> Self {
        Self {
            id,
            name: "*scratch*".to_string(),
            path: None,
            text: Rope::from_str("Welcome to Cigar.\n\nAlt+X or F4 opens the command minibuffer.\n"),
            cursor: 0,
            mark_ring: Vec::new(),
            dirty: false,
            lsp_version: 1,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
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
            lsp_version: 1,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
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
            lsp_version: 1,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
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
        self.record_undo_snapshot();
        self.text.insert_char(self.cursor, ch);
        self.cursor += 1;
        self.dirty = true;
    }

    pub fn insert_str(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.record_undo_snapshot();
        self.text.insert(self.cursor, text);
        self.cursor += text.chars().count();
        self.dirty = true;
    }

    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            self.record_undo_snapshot();
            let start = self.cursor - 1;
            self.text.remove(start..self.cursor);
            self.cursor = start;
            self.dirty = true;
        }
    }

    pub fn delete_range(&mut self, start: usize, end: usize) {
        if start >= end || end > self.len_chars() {
            return;
        }
        self.record_undo_snapshot();
        self.text.remove(start..end);
        self.cursor = start;
        self.dirty = true;
    }

    pub fn replace_range(&mut self, start: usize, end: usize, insert: &str) {
        if start > end || end > self.len_chars() {
            return;
        }
        self.record_undo_snapshot();
        self.text.remove(start..end);
        self.text.insert(start, insert);
        self.cursor = start + insert.chars().count();
        self.dirty = true;
    }

    pub fn text_range(&self, start: usize, end: usize) -> String {
        if start >= end || end > self.len_chars() {
            return String::new();
        }
        self.text.slice(start..end).to_string()
    }

    pub fn undo(&mut self) -> bool {
        let Some(snapshot) = self.undo_stack.pop() else {
            return false;
        };
        self.redo_stack.push(BufferSnapshot {
            text: self.text.to_string(),
            cursor: self.cursor,
        });
        self.text = Rope::from_str(&snapshot.text);
        self.cursor = snapshot.cursor.min(self.text.len_chars());
        self.dirty = true;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(snapshot) = self.redo_stack.pop() else {
            return false;
        };
        self.undo_stack.push(BufferSnapshot {
            text: self.text.to_string(),
            cursor: self.cursor,
        });
        self.text = Rope::from_str(&snapshot.text);
        self.cursor = snapshot.cursor.min(self.text.len_chars());
        self.dirty = true;
        true
    }

    fn record_undo_snapshot(&mut self) {
        self.undo_stack.push(BufferSnapshot {
            text: self.text.to_string(),
            cursor: self.cursor,
        });
        self.redo_stack.clear();
    }

    pub fn line_col(&self) -> (usize, usize) {
        if self.len_chars() == 0 {
            return (0, 0);
        }
        let len = self.len_chars();
        let cursor = self.cursor.min(len);
        if cursor == len {
            let line = self.text.len_lines().saturating_sub(1);
            let start = self.text.line_to_char(line);
            let end = self.text.line_to_char(line + 1);
            let mut max_col = end.saturating_sub(start);
            if end > start && self.text.char(end.saturating_sub(1)) == '\n' {
                max_col = max_col.saturating_sub(1);
            }
            return (line, max_col);
        }

        let line = self.text.char_to_line(cursor);
        let col = cursor.saturating_sub(self.text.line_to_char(line));
        (line, col)
    }

    pub fn set_cursor_line_col(&mut self, line: usize, col: usize) {
        let line = line.min(self.text.len_lines().saturating_sub(1));
        let start = self.text.line_to_char(line);
        let end = self.text.line_to_char(line + 1);
        let mut max_col = end.saturating_sub(start);
        if end > start && self.text.char(end.saturating_sub(1)) == '\n' {
            max_col = max_col.saturating_sub(1);
        }
        self.cursor = start + col.min(max_col);
    }

    pub fn move_left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub fn move_right(&mut self) {
        self.cursor = (self.cursor + 1).min(self.len_chars().saturating_sub(1));
    }

    pub fn move_line_start(&mut self) {
        let (line, _) = self.line_col();
        self.cursor = self.text.line_to_char(line);
    }

    pub fn move_line_end(&mut self) {
        let (line, _) = self.line_col();
        let start = self.text.line_to_char(line);
        let end = self.text.line_to_char(line + 1);
        let mut pos = end.saturating_sub(1).max(start);
        if end > start && self.text.char(end.saturating_sub(1)) == '\n' {
            pos = end.saturating_sub(2).max(start);
        }
        self.cursor = pos;
    }

    pub fn move_word_left(&mut self) {
        if self.cursor == 0 {
            return;
        }

        let mut idx = self.cursor.saturating_sub(1);
        while idx > 0 && !is_word_char(self.text.char(idx)) {
            idx = idx.saturating_sub(1);
        }
        while idx > 0 && is_word_char(self.text.char(idx.saturating_sub(1))) {
            idx = idx.saturating_sub(1);
        }
        self.cursor = idx;
    }

    pub fn move_word_right(&mut self) {
        let len = self.len_chars();
        if self.cursor >= len.saturating_sub(1) {
            self.cursor = len.saturating_sub(1);
            return;
        }

        let mut idx = self.cursor;
        if is_word_char(self.text.char(idx)) {
            while idx < len && is_word_char(self.text.char(idx)) {
                idx += 1;
            }
        }
        while idx < len && !is_word_char(self.text.char(idx)) {
            idx += 1;
        }
        self.cursor = idx.min(len.saturating_sub(1));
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
    GotoLine(usize),
    File(PathBuf),
    Ripgrep { path: PathBuf, line: usize, col: usize },
    Completion(CompletionItemData),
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
    pub hover_overlay: Option<Vec<String>>,
    pub diagnostics_panel: bool,
    pub status: String,
    pub syntax: SyntaxEngine,
    running: bool,
    clipboard: String,
    preferred_col: Option<usize>,
    pub root_dir: PathBuf,
    git_branch: Option<String>,
    pub lsp: LspManager,
    lsp_completion_cache: Vec<Candidate>,
    pub viewport_top: usize,
    pub viewport_rows: usize,
    selection_anchor: Option<usize>,
    leader_pending: bool,
    preview_origin: Option<(usize, usize)>,
    pending_create_path: Option<PathBuf>,
}

impl App {
    pub fn new() -> Result<Self> {
        let root_dir = std::env::current_dir()?;
        let git_branch = detect_git_branch(&root_dir);
        Ok(Self {
            editor: EditorState::new(),
            focus: Focus::Editor,
            minibuffer: MinibufferState::new(),
            jump: None,
            hover_overlay: None,
            diagnostics_panel: false,
            status: "Ready".to_string(),
            syntax: SyntaxEngine::new(),
            running: true,
            clipboard: String::new(),
            preferred_col: None,
            root_dir,
            git_branch,
            lsp: LspManager::default(),
            lsp_completion_cache: Vec::new(),
            viewport_top: 0,
            viewport_rows: 1,
            selection_anchor: None,
            leader_pending: false,
            preview_origin: None,
            pending_create_path: None,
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
            self.lsp.poll();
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
        }
    }

    fn handle_editor_key(&mut self, key: KeyEvent) {
        if self.leader_pending {
            self.leader_pending = false;
            self.handle_leader_key(key);
            return;
        }

        if key.code == KeyCode::Char('c')
            && key.modifiers.contains(KeyModifiers::CONTROL)
            && key.modifiers.contains(KeyModifiers::ALT)
        {
            self.leader_pending = true;
            self.status = "Leader active: Ctrl+Alt+C buffer, f find, r ripgrep".to_string();
            return;
        }

        if key.code == KeyCode::Esc {
            if self.hover_overlay.take().is_some() {
                self.status = "Hover closed".to_string();
                return;
            }
            if self.diagnostics_panel {
                self.diagnostics_panel = false;
                self.status = "Diagnostics panel closed".to_string();
                return;
            }
        }
        let selecting = key.modifiers.contains(KeyModifiers::SHIFT);
        match (key.code, key.modifiers) {
            (KeyCode::Char('q'), KeyModifiers::CONTROL) => self.running = false,
            (KeyCode::Char('x'), m)
                if m.contains(KeyModifiers::ALT) && !m.contains(KeyModifiers::CONTROL) =>
            {
                self.clear_selection();
                self.open_command_prompt("M-x ".to_string())
            }
            (KeyCode::Char('s'), KeyModifiers::CONTROL) => {
                let _ = self.save_current_buffer();
            }
            (KeyCode::Char('x'), KeyModifiers::CONTROL) => {
                self.cut_selection();
            }
            (KeyCode::Char('c'), KeyModifiers::CONTROL) => {
                self.copy_selection();
            }
            (KeyCode::Char('v'), KeyModifiers::CONTROL) => {
                self.paste_clipboard();
            }
            (KeyCode::Char(ch), m)
                if m.contains(KeyModifiers::CONTROL)
                    && m.contains(KeyModifiers::SHIFT)
                    && ch.eq_ignore_ascii_case(&'z') =>
            {
                self.redo_edit();
            }
            (KeyCode::Char('z'), KeyModifiers::CONTROL) => {
                self.undo_edit();
            }
            (KeyCode::F(4), _) => {
                self.clear_selection();
                self.open_command_prompt("F4 ".to_string())
            }
            (KeyCode::Char('.'), m) if m.contains(KeyModifiers::ALT) => {
                self.clear_selection();
                self.lsp_goto_definition();
            }
            (KeyCode::Char('/'), m) if m.contains(KeyModifiers::ALT) => {
                self.clear_selection();
                self.lsp_complete();
            }
            (KeyCode::Char('k'), m) if m.contains(KeyModifiers::ALT) => {
                self.clear_selection();
                self.lsp_hover();
            }
            (KeyCode::Char('n'), m) if m.contains(KeyModifiers::ALT) => {
                self.clear_selection();
                self.lsp_diag_jump(true);
            }
            (KeyCode::Char('p'), m) if m.contains(KeyModifiers::ALT) => {
                self.clear_selection();
                self.lsp_diag_jump(false);
            }
            (KeyCode::Char(';'), m) if m.contains(KeyModifiers::ALT) => {
                self.clear_selection();
                self.open_jump_char_prompt();
            }
            (KeyCode::Char('f'), KeyModifiers::CONTROL) => {
                self.clear_selection();
                self.open_goto_line_prompt();
            }
            (KeyCode::Char('d'), m)
                if m.contains(KeyModifiers::CONTROL) && m.contains(KeyModifiers::ALT) =>
            {
                self.clear_selection();
                self.open_mark_picker();
            }
            (KeyCode::Char(' '), KeyModifiers::CONTROL) => {
                self.push_mark_current();
                self.status = "Mark pushed".to_string();
            }
            (KeyCode::Left, m) if m.contains(KeyModifiers::CONTROL) => {
                self.move_with_selection(selecting, |buffer| buffer.move_word_left());
            }
            (KeyCode::Right, m) if m.contains(KeyModifiers::CONTROL) => {
                self.move_with_selection(selecting, |buffer| buffer.move_word_right());
            }
            (KeyCode::Left, _) => {
                self.move_with_selection(selecting, |buffer| buffer.move_left());
            }
            (KeyCode::Right, _) => {
                self.move_with_selection(selecting, |buffer| buffer.move_right());
            }
            (KeyCode::Up, _) => self.move_vertical(-1, selecting),
            (KeyCode::Down, _) => self.move_vertical(1, selecting),
            (KeyCode::PageUp, _) => self.move_vertical(-(self.viewport_rows as isize), selecting),
            (KeyCode::PageDown, _) => self.move_vertical(self.viewport_rows as isize, selecting),
            (KeyCode::Home, _) => {
                self.move_with_selection(selecting, |buffer| buffer.move_line_start());
            }
            (KeyCode::End, _) => {
                self.move_with_selection(selecting, |buffer| buffer.move_line_end());
            }
            (KeyCode::Backspace, _) => {
                if !self.delete_selection_if_any() {
                    self.editor.current_mut().backspace();
                }
                self.on_current_buffer_changed();
                self.clear_selection();
                self.preferred_col = None;
                self.ensure_cursor_visible();
            }
            (KeyCode::Enter, _) => {
                self.delete_selection_if_any();
                self.editor.current_mut().insert_char('\n');
                self.on_current_buffer_changed();
                self.clear_selection();
                self.preferred_col = None;
                self.ensure_cursor_visible();
            }
            (KeyCode::Char(ch), KeyModifiers::NONE | KeyModifiers::SHIFT) => {
                self.delete_selection_if_any();
                self.editor.current_mut().insert_char(ch);
                self.on_current_buffer_changed();
                self.clear_selection();
                self.preferred_col = None;
                self.ensure_cursor_visible();
            }
            _ => {}
        }
    }

    fn handle_leader_key(&mut self, key: KeyEvent) {
        match (key.code, key.modifiers) {
            (KeyCode::Char('c'), m)
                if m.contains(KeyModifiers::CONTROL) && m.contains(KeyModifiers::ALT) =>
            {
                self.clear_selection();
                self.open_buffer_picker();
            }
            (KeyCode::Char(ch), _) if ch.eq_ignore_ascii_case(&'f') => {
                self.clear_selection();
                self.open_find_file_picker();
            }
            (KeyCode::Char(ch), _) if ch.eq_ignore_ascii_case(&'r') => {
                self.clear_selection();
                self.open_ripgrep_picker();
            }
            (KeyCode::PageUp, _) => {
                self.clear_selection();
                self.editor.current_mut().set_cursor_line_col(0, 0);
                self.center_cursor_in_view();
                self.status = "Moved to top of file".to_string();
            }
            (KeyCode::PageDown, _) => {
                self.clear_selection();
                let last = self.editor.current().line_count().saturating_sub(1);
                self.editor.current_mut().set_cursor_line_col(last, usize::MAX);
                self.center_cursor_in_view();
                self.status = "Moved to end of file".to_string();
            }
            (KeyCode::Esc, _) => {
                self.status = "Leader cancelled".to_string();
            }
            _ => {
                self.status = "Unknown leader key".to_string();
            }
        }
    }

    fn handle_minibuffer_key(&mut self, key: KeyEvent, mode: MinibufferMode) {
        match key.code {
            KeyCode::Esc => self.cancel_minibuffer("Cancelled"),
            KeyCode::Enter => self.accept_minibuffer(mode),
            KeyCode::Backspace => {
                self.minibuffer.input.pop();
                if matches!(mode, MinibufferMode::JumpCharHint) {
                    if let Some(state) = &mut self.jump {
                        state.input = self.minibuffer.input.clone();
                    }
                } else if self.minibuffer_has_completions() {
                    self.refresh_candidates(mode);
                    self.apply_minibuffer_preview(mode);
                }
            }
            KeyCode::Up if self.minibuffer_has_completions() => {
                self.minibuffer.selected = self.minibuffer.selected.saturating_sub(1);
                self.apply_minibuffer_preview(mode);
            }
            KeyCode::Down if self.minibuffer_has_completions() => {
                if self.minibuffer.selected + 1 < self.minibuffer.candidates.len() {
                    self.minibuffer.selected += 1;
                }
                self.apply_minibuffer_preview(mode);
            }
            KeyCode::Tab if self.minibuffer_has_completions() => {
                if let Some(next) = self
                    .minibuffer
                    .candidates
                    .get(self.minibuffer.selected)
                    .map(|c| c.label.clone())
                {
                    self.minibuffer.input = next;
                    self.refresh_candidates(mode);
                    self.apply_minibuffer_preview(mode);
                }
            }
            KeyCode::Char(ch) => {
                if matches!(mode, MinibufferMode::ConfirmCreateFile) {
                    match ch.to_ascii_lowercase() {
                        'y' => self.resolve_create_file_confirmation(true),
                        'n' => self.resolve_create_file_confirmation(false),
                        _ => self.status = "Type y or n".to_string(),
                    }
                    return;
                }
                if matches!(mode, MinibufferMode::JumpCharTarget) {
                    self.open_jump_hint_prompt(ch);
                    return;
                }
                self.minibuffer.input.push(ch);
                if matches!(mode, MinibufferMode::JumpCharHint) {
                    if let Some(state) = &mut self.jump {
                        state.input = self.minibuffer.input.to_lowercase();
                    }
                    let matches = self.filtered_jump_targets();
                    if matches.len() == 1 && matches[0].hint == self.minibuffer.input.to_lowercase() {
                        self.jump_to_target(&matches[0]);
                    } else if matches.is_empty() {
                        self.status = "No jump matches".to_string();
                    }
                } else if self.minibuffer_has_completions() {
                    self.refresh_candidates(mode);
                    self.apply_minibuffer_preview(mode);
                }
            }
            _ => {}
        }
    }

    fn jump_to_target(&mut self, target: &JumpTarget) {
        self.editor.current_mut().cursor = target.char_idx;
        self.clear_selection();
        self.ensure_cursor_visible();
        self.status = format!("Jumped to line {} col {}", target.line + 1, target.col + 1);
        self.jump = None;
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.focus = Focus::Editor;
    }

    fn open_jump_char_prompt(&mut self) {
        self.jump = None;
        self.focus = Focus::Minibuffer(MinibufferMode::JumpCharTarget);
        self.minibuffer.prompt = "avy-char ".to_string();
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status = "Type a target character".to_string();
    }

    fn open_jump_hint_prompt(&mut self, ch: char) {
        let targets = self.collect_jump_targets(ch);
        if targets.is_empty() {
            self.status = format!("No visible '{ch}' matches");
            self.focus = Focus::Editor;
            return;
        }
        self.jump = Some(JumpState {
            input: String::new(),
            targets,
        });
        self.focus = Focus::Minibuffer(MinibufferMode::JumpCharHint);
        self.minibuffer.prompt = format!("avy [{ch}] ");
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.status = "Type jump hint".to_string();
    }

    fn collect_jump_targets(&self, target: char) -> Vec<JumpTarget> {
        let buffer = self.editor.current();
        let start_line = self.viewport_top;
        let end_line = (self.viewport_top + self.viewport_rows).min(buffer.line_count());

        let mut raw_targets = Vec::new();
        for line_idx in start_line..end_line {
            let line_text = buffer.text.line(line_idx).to_string();
            for (col, ch) in line_text.chars().enumerate() {
                if ch.eq_ignore_ascii_case(&target) {
                    let char_idx = buffer.text.line_to_char(line_idx) + col;
                    raw_targets.push((line_idx, col, char_idx));
                }
            }
        }

        let hints = generate_hints(raw_targets.len());
        raw_targets
            .into_iter()
            .zip(hints)
            .map(|((line, col, char_idx), hint)| JumpTarget {
                hint,
                line,
                col,
                char_idx,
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

    pub fn minibuffer_has_completions(&self) -> bool {
        matches!(
            self.focus,
            Focus::Minibuffer(
                MinibufferMode::Command
                    | MinibufferMode::BufferPicker
                    | MinibufferMode::GotoLine
                    | MinibufferMode::MarkPicker
                    | MinibufferMode::FindFile
                    | MinibufferMode::Ripgrep
                    | MinibufferMode::LspCompletion
            )
        )
    }

    fn move_vertical(&mut self, direction: isize, selecting: bool) {
        self.update_selection_for_motion(selecting);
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
        self.collapse_empty_selection();
        self.preferred_col = Some(preferred);
        self.ensure_cursor_visible();
    }

    fn move_with_selection<F>(&mut self, selecting: bool, f: F)
    where
        F: FnOnce(&mut Buffer),
    {
        self.update_selection_for_motion(selecting);
        f(self.editor.current_mut());
        self.collapse_empty_selection();
        self.preferred_col = None;
        self.ensure_cursor_visible();
    }

    fn update_selection_for_motion(&mut self, selecting: bool) {
        if selecting {
            if self.selection_anchor.is_none() {
                self.selection_anchor = Some(self.editor.current().cursor);
            }
        } else {
            self.clear_selection();
        }
    }

    fn collapse_empty_selection(&mut self) {
        if let Some(anchor) = self.selection_anchor
            && anchor == self.editor.current().cursor
        {
            self.selection_anchor = None;
        }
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

    fn center_cursor_in_view(&mut self) {
        let cursor_line = self.editor.current().line_col().0;
        let half = self.viewport_rows / 2;
        let mut top = cursor_line.saturating_sub(half);
        let max_top = self
            .editor
            .current()
            .line_count()
            .saturating_sub(self.viewport_rows);
        if top > max_top {
            top = max_top;
        }
        self.viewport_top = top;
    }

    fn start_minibuffer_preview(&mut self) {
        if self.preview_origin.is_none() {
            let cursor = self.editor.current().cursor;
            self.preview_origin = Some((self.editor.current_buffer, cursor));
        }
    }

    fn finish_minibuffer_preview(&mut self, commit: bool) {
        let Some((buffer_idx, cursor)) = self.preview_origin.take() else {
            return;
        };
        if commit {
            return;
        }
        if buffer_idx < self.editor.buffers.len() {
            self.editor.current_buffer = buffer_idx;
            self.editor.current_mut().cursor = cursor;
            self.center_cursor_in_view();
        }
    }

    fn apply_minibuffer_preview(&mut self, mode: MinibufferMode) {
        match mode {
            MinibufferMode::BufferPicker => {
                if let Some(Candidate {
                    action: CandidateAction::Buffer(idx),
                    ..
                }) = self.minibuffer.candidates.get(self.minibuffer.selected)
                    && *idx < self.editor.buffers.len()
                {
                    self.editor.current_buffer = *idx;
                    self.center_cursor_in_view();
                }
            }
            MinibufferMode::GotoLine => {
                if let Some(Candidate {
                    action: CandidateAction::GotoLine(line),
                    ..
                }) = self.minibuffer.candidates.get(self.minibuffer.selected)
                {
                    self.editor.current_mut().set_cursor_line_col(*line, 0);
                    self.center_cursor_in_view();
                }
            }
            MinibufferMode::MarkPicker => {
                if let Some(Candidate {
                    action: CandidateAction::Mark(pos),
                    ..
                }) = self.minibuffer.candidates.get(self.minibuffer.selected)
                {
                    self.editor.current_mut().cursor = *pos;
                    self.center_cursor_in_view();
                }
            }
            MinibufferMode::FindFile => {
                let path = self
                    .minibuffer
                    .candidates
                    .get(self.minibuffer.selected)
                    .and_then(|c| match &c.action {
                        CandidateAction::File(path) => Some(path.clone()),
                        _ => None,
                    });
                if let Some(path) = path {
                    let _ = self.open_path_internal(path, false);
                    self.center_cursor_in_view();
                }
            }
            _ => {}
        }
    }

    fn open_command_prompt(&mut self, prompt: String) {
        self.focus = Focus::Minibuffer(MinibufferMode::Command);
        self.minibuffer.prompt = prompt;
        self.minibuffer.input.clear();
        self.refresh_candidates(MinibufferMode::Command);
    }

    fn open_buffer_picker(&mut self) {
        self.start_minibuffer_preview();
        self.focus = Focus::Minibuffer(MinibufferMode::BufferPicker);
        self.minibuffer.prompt = "consult-buffer ".to_string();
        self.minibuffer.input.clear();
        self.refresh_candidates(MinibufferMode::BufferPicker);
        self.apply_minibuffer_preview(MinibufferMode::BufferPicker);
    }

    fn open_mark_picker(&mut self) {
        self.start_minibuffer_preview();
        self.focus = Focus::Minibuffer(MinibufferMode::MarkPicker);
        self.minibuffer.prompt = "consult-mark ".to_string();
        self.minibuffer.input.clear();
        self.refresh_candidates(MinibufferMode::MarkPicker);
        self.apply_minibuffer_preview(MinibufferMode::MarkPicker);
    }

    fn open_goto_line_prompt(&mut self) {
        self.start_minibuffer_preview();
        self.focus = Focus::Minibuffer(MinibufferMode::GotoLine);
        self.minibuffer.prompt = "consult-line ".to_string();
        self.minibuffer.input.clear();
        self.refresh_candidates(MinibufferMode::GotoLine);
        self.apply_minibuffer_preview(MinibufferMode::GotoLine);
    }

    fn open_find_file_picker(&mut self) {
        self.start_minibuffer_preview();
        self.focus = Focus::Minibuffer(MinibufferMode::FindFile);
        self.minibuffer.prompt = "consult-find ".to_string();
        self.minibuffer.input.clear();
        self.refresh_candidates(MinibufferMode::FindFile);
        self.apply_minibuffer_preview(MinibufferMode::FindFile);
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
        self.finish_minibuffer_preview(false);
        self.status = msg.to_string();
        self.focus = Focus::Editor;
        self.jump = None;
        self.pending_create_path = None;
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
    }

    fn accept_minibuffer(&mut self, mode: MinibufferMode) {
        match mode {
            MinibufferMode::FindFile => {
                let input = self.minibuffer.input.trim().to_string();
                if !input.is_empty() && !self.find_candidate_exact_match(&input) {
                    self.open_create_file_confirm(input);
                    return;
                }
                let action = self
                    .minibuffer
                    .candidates
                    .get(self.minibuffer.selected)
                    .map(|c| c.action.clone());
                if let Some(action) = action {
                    self.execute_candidate(action);
                    self.finish_minibuffer_preview(true);
                } else if !input.is_empty() {
                    self.finish_minibuffer_preview(true);
                    let _ = self.open_path(input);
                } else {
                    self.status = "Expected file path".to_string();
                }
            }
            MinibufferMode::Command
            | MinibufferMode::BufferPicker
            | MinibufferMode::GotoLine
            | MinibufferMode::MarkPicker
            | MinibufferMode::Ripgrep
            | MinibufferMode::LspCompletion => {
                let action = self
                    .minibuffer
                    .candidates
                    .get(self.minibuffer.selected)
                    .map(|c| c.action.clone());
                if let Some(action) = action {
                    self.execute_candidate(action);
                    self.finish_minibuffer_preview(true);
                } else {
                    self.finish_minibuffer_preview(false);
                    self.status = "No candidate selected".to_string();
                    self.focus = Focus::Editor;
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
                    Ok(msg) => {
                        self.sync_all_lsp_documents();
                        self.status = msg;
                    }
                    Err(err) => self.status = err,
                }
                self.focus = Focus::Editor;
            }
            MinibufferMode::JumpCharTarget => {
                if let Some(ch) = self.minibuffer.input.chars().next() {
                    self.open_jump_hint_prompt(ch);
                } else {
                    self.status = "Type a target character".to_string();
                }
            }
            MinibufferMode::JumpCharHint => {
                if let Some(target) = self.filtered_jump_targets().first().cloned() {
                    self.jump_to_target(&target);
                } else {
                    self.status = "No jump matches".to_string();
                }
            }
            MinibufferMode::ConfirmCreateFile => {
                self.status = "Type y or n".to_string();
            }
        }
    }

    fn execute_candidate(&mut self, action: CandidateAction) {
        match action {
            CandidateAction::Command(id) => self.run_command(id),
            CandidateAction::Buffer(idx) => {
                self.push_mark_from_preview_origin();
                self.editor.current_buffer = idx;
                self.clear_selection();
                self.center_cursor_in_view();
                self.status = format!("Switched to {}", self.editor.current().name);
                self.focus = Focus::Editor;
            }
            CandidateAction::Mark(pos) => {
                self.editor.current_mut().cursor = pos;
                self.clear_selection();
                self.center_cursor_in_view();
                self.status = "Moved to mark".to_string();
                self.focus = Focus::Editor;
            }
            CandidateAction::GotoLine(line) => {
                self.push_mark_from_preview_origin();
                self.editor.current_mut().set_cursor_line_col(line, 0);
                self.clear_selection();
                self.center_cursor_in_view();
                self.status = format!("Moved to line {}", line + 1);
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
                self.clear_selection();
                self.ensure_cursor_visible();
                self.status = format!(
                    "Jumped to {}:{}:{}",
                    path.display(),
                    line.max(1),
                    col.max(1)
                );
                self.focus = Focus::Editor;
            }
            CandidateAction::Completion(item) => {
                self.apply_completion(item);
                self.on_current_buffer_changed();
                self.focus = Focus::Editor;
            }
        }
    }

    fn run_command(&mut self, id: CommandId) {
        match id {
            CommandId::ExecuteExtendedCommand => self.open_command_prompt("F4 ".to_string()),
            CommandId::ConsultBuffer => self.open_buffer_picker(),
            CommandId::ConsultGotoLine => self.open_goto_line_prompt(),
            CommandId::ConsultMark => self.open_mark_picker(),
            CommandId::ConsultFind => self.open_find_file_picker(),
            CommandId::ConsultRipgrep => self.open_ripgrep_picker(),
            CommandId::JumpWord => self.open_jump_char_prompt(),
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
            CommandId::LspDefinition => {
                self.lsp_goto_definition();
            }
            CommandId::LspHover => {
                self.lsp_hover();
            }
            CommandId::LspComplete => {
                self.lsp_complete();
            }
            CommandId::LspDiagnostics => {
                self.diagnostics_panel = !self.diagnostics_panel;
                self.status = if self.diagnostics_panel {
                    "Diagnostics panel open".to_string()
                } else {
                    "Diagnostics panel closed".to_string()
                };
                self.focus = Focus::Editor;
            }
            CommandId::LspDiagnosticNext => {
                self.lsp_diag_jump(true);
            }
            CommandId::LspDiagnosticPrev => {
                self.lsp_diag_jump(false);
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
                    let buffer = self.editor.current();
                    let line_idx = buffer.text.char_to_line(pos);
                    let mut text = buffer.text.line(line_idx).to_string();
                    if text.ends_with('\n') {
                        text.pop();
                    }
                    if text.ends_with('\r') {
                        text.pop();
                    }
                    let preview = text.chars().take(160).collect::<String>();
                    Candidate {
                        label: format!("line {}: {}", line_idx + 1, preview),
                        annotation: format!("char {}", pos + 1),
                        action: CandidateAction::Mark(pos),
                    }
                })
                .collect(),
            MinibufferMode::GotoLine => self.goto_line_candidates(),
            MinibufferMode::FindFile => self.find_file_candidates(),
            MinibufferMode::Ripgrep => self.ripgrep_candidates(),
            MinibufferMode::LspCompletion => self.lsp_completion_candidates(),
            MinibufferMode::OpenFile
            | MinibufferMode::ConfirmCreateFile
            | MinibufferMode::LspStart
            | MinibufferMode::JumpCharTarget
            | MinibufferMode::JumpCharHint => Vec::new(),
        };

        if !input.is_empty() && !matches!(mode, MinibufferMode::Ripgrep) {
            let mut scored = candidates
                .into_iter()
                .filter_map(|candidate| {
                    let label_score = fuzzy_match_score(&candidate.label, &input);
                    let annotation_score = fuzzy_match_score(&candidate.annotation, &input);
                    let score = match (label_score, annotation_score) {
                        (Some(a), Some(b)) => Some(a.min(b)),
                        (Some(a), None) => Some(a),
                        (None, Some(b)) => Some(b),
                        (None, None) => None,
                    }?;
                    Some((score, candidate))
                })
                .collect::<Vec<_>>();
            scored.sort_by(|(sa, ca), (sb, cb)| sa.cmp(sb).then_with(|| ca.label.cmp(&cb.label)));
            candidates = scored.into_iter().map(|(_, candidate)| candidate).collect();
        }

        candidates.truncate(MAX_CANDIDATES);
        self.minibuffer.candidates = candidates;
        self.minibuffer.selected = self
            .minibuffer
            .selected
            .min(self.minibuffer.candidates.len().saturating_sub(1));
    }

    fn open_path(&mut self, path: impl AsRef<Path>) -> Result<()> {
        self.open_path_internal(path, true)
    }

    fn open_path_internal(&mut self, path: impl AsRef<Path>, focus_editor: bool) -> Result<()> {
        let path = normalize_path(path.as_ref(), &self.root_dir);
        if let Some(existing) = self.editor.find_buffer_by_path(&path) {
            self.editor.current_buffer = existing;
            self.clear_selection();
            self.ensure_cursor_visible();
            self.status = format!("Switched to {}", path.display());
            if focus_editor {
                self.focus = Focus::Editor;
            }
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
        self.clear_selection();
        self.sync_current_lsp_open();
        self.viewport_top = 0;
        self.status = format!("Opened {}", path.display());
        if focus_editor {
            self.focus = Focus::Editor;
        }
        Ok(())
    }

    fn save_current_buffer(&mut self) -> Result<()> {
        let (path, text) = {
            let buffer = self.editor.current_mut();
            let Some(path) = buffer.path.clone() else {
                self.status = "Current buffer has no file path. Use F4 find-file.".to_string();
                return Ok(());
            };
            let text = buffer.text.to_string();
            fs::write(&path, &text)?;
            buffer.dirty = false;
            (path, text)
        };
        self.lsp.did_save(&path, Some(text));
        self.status = format!("Saved {}", path.display());
        Ok(())
    }

    fn find_file_candidates(&self) -> Vec<Candidate> {
        let mut out = Vec::new();
        for result in WalkBuilder::new(&self.root_dir)
            .hidden(false)
            .ignore(true)
            .parents(true)
            .git_ignore(true)
            .git_exclude(true)
            .git_global(true)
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

    fn goto_line_candidates(&self) -> Vec<Candidate> {
        let buffer = self.editor.current();
        let mut out = Vec::new();
        for line_idx in 0..buffer.line_count() {
            let mut text = buffer.text.line(line_idx).to_string();
            if text.ends_with('\n') {
                text.pop();
            }
            if text.ends_with('\r') {
                text.pop();
            }
            if text.trim().is_empty() {
                continue;
            }
            let preview = text.chars().take(160).collect::<String>();
            out.push(Candidate {
                label: format!("{:>5}: {}", line_idx + 1, preview),
                annotation: "line".to_string(),
                action: CandidateAction::GotoLine(line_idx),
            });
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

    pub fn git_branch(&self) -> Option<&str> {
        self.git_branch.as_deref()
    }

    fn on_current_buffer_changed(&mut self) {
        if let Some(path) = self.editor.current().path.clone() {
            let text = self.editor.current().text.to_string();
            let buffer = self.editor.current_mut();
            buffer.lsp_version += 1;
            let version = buffer.lsp_version;
            self.lsp.did_change(&path, version, text);
        }
    }

    fn sync_current_lsp_open(&mut self) {
        let Some(path) = self.editor.current().path.clone() else {
            return;
        };
        let text = self.editor.current().text.to_string();
        self.lsp
            .did_open(&path, language_id_for_path(&path), text);
    }

    fn sync_all_lsp_documents(&mut self) {
        for buffer in &self.editor.buffers {
            let Some(path) = &buffer.path else {
                continue;
            };
            self.lsp.did_open(
                path,
                language_id_for_path(path),
                buffer.text.to_string(),
            );
        }
    }

    fn lsp_hover(&mut self) {
        let Some(path) = self.editor.current().path.clone() else {
            self.status = "Current buffer has no file path".to_string();
            return;
        };
        let (line, col) = self.editor.current().line_col();
        match self.lsp.hover(&path, line, col) {
            Ok(Some(text)) => {
                let lines = text
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(ToString::to_string)
                    .take(20)
                    .collect::<Vec<_>>();
                if lines.is_empty() {
                    self.hover_overlay = None;
                    self.status = "No hover information".to_string();
                } else {
                    self.hover_overlay = Some(lines);
                    self.status = "Hover shown (Esc to close)".to_string();
                }
            }
            Ok(None) => {
                self.hover_overlay = None;
                self.status = "No hover information".to_string();
            }
            Err(err) => {
                self.hover_overlay = None;
                self.status = err;
            }
        }
        self.focus = Focus::Editor;
    }

    fn lsp_complete(&mut self) {
        let Some(path) = self.editor.current().path.clone() else {
            self.status = "Current buffer has no file path".to_string();
            return;
        };
        let (line, col) = self.editor.current().line_col();
        match self.lsp.completion(&path, line, col) {
            Ok(items) => {
                if items.is_empty() {
                    self.status = "No completion candidates".to_string();
                    self.focus = Focus::Editor;
                    return;
                }
                self.lsp_completion_cache = items
                    .into_iter()
                    .map(|item| Candidate {
                        label: item.label.clone(),
                        annotation: item.detail.clone(),
                        action: CandidateAction::Completion(item),
                    })
                    .collect();
                self.focus = Focus::Minibuffer(MinibufferMode::LspCompletion);
                self.minibuffer.prompt = "lsp-complete ".to_string();
                self.minibuffer.input.clear();
                self.refresh_candidates(MinibufferMode::LspCompletion);
                self.status = "LSP completion".to_string();
            }
            Err(err) => {
                self.status = err;
                self.focus = Focus::Editor;
            }
        }
    }

    fn lsp_completion_candidates(&self) -> Vec<Candidate> {
        self.lsp_completion_cache.clone()
    }

    fn apply_completion(&mut self, item: CompletionItemData) {
        self.delete_selection_if_any();
        let edit = item.edit;
        let buffer = self.editor.current_mut();
        let start = line_col_to_char(&buffer.text, edit.start_line, edit.start_col);
        let end = line_col_to_char(&buffer.text, edit.end_line, edit.end_col);
        if start <= end && end <= buffer.text.len_chars() {
            buffer.replace_range(start, end, &edit.insert_text);
            self.status = format!("Inserted completion: {}", item.label);
        } else {
            buffer.insert_str(&edit.insert_text);
            self.status = format!("Inserted completion: {}", item.label);
        }
    }

    fn lsp_diag_jump(&mut self, forward: bool) {
        let Some(path) = self.editor.current().path.clone() else {
            self.status = "Current buffer has no file path".to_string();
            return;
        };
        let diagnostics = self.lsp.diagnostics_for_path(&path);
        if diagnostics.is_empty() {
            self.status = "No diagnostics".to_string();
            return;
        }

        let (line, col) = self.editor.current().line_col();
        let mut ordered = diagnostics.clone();
        ordered.sort_by(|a, b| (a.line, a.col).cmp(&(b.line, b.col)));

        let mut target = None;
        if forward {
            for diag in &ordered {
                if (diag.line, diag.col) > (line, col) {
                    target = Some(diag.clone());
                    break;
                }
            }
            if target.is_none() {
                target = ordered.first().cloned();
            }
        } else {
            for diag in ordered.iter().rev() {
                if (diag.line, diag.col) < (line, col) {
                    target = Some(diag.clone());
                    break;
                }
            }
            if target.is_none() {
                target = ordered.last().cloned();
            }
        }

        if let Some(diag) = target {
            self.editor.current_mut().set_cursor_line_col(diag.line, diag.col);
            self.clear_selection();
            self.ensure_cursor_visible();
            self.status = format!(
                "Diagnostic {}:{} {}",
                diag.line + 1,
                diag.col + 1,
                diag.message
            );
        }
    }

    pub fn current_buffer_diagnostic_items(&self) -> Vec<DiagnosticItem> {
        let Some(path) = &self.editor.current().path else {
            return Vec::new();
        };
        self.lsp.diagnostics_for_path(path)
    }

    fn lsp_goto_definition(&mut self) {
        let Some(path) = self.editor.current().path.clone() else {
            self.status = "Current buffer has no file path".to_string();
            return;
        };
        let (line, col) = self.editor.current().line_col();
        match self.lsp.goto_definition(&path, line, col) {
            Ok(Some(location)) => {
                let _ = self.open_path(location.path.clone());
                self.editor
                    .current_mut()
                    .set_cursor_line_col(location.line, location.col);
                self.clear_selection();
                self.ensure_cursor_visible();
                self.status = format!(
                    "Definition: {}:{}:{}",
                    location.path.display(),
                    location.line + 1,
                    location.col + 1
                );
            }
            Ok(None) => {
                self.status = "No definition found".to_string();
            }
            Err(err) => {
                self.status = err;
            }
        }
        self.focus = Focus::Editor;
    }

    fn clear_selection(&mut self) {
        self.selection_anchor = None;
    }

    pub fn selection_range(&self) -> Option<(usize, usize)> {
        let anchor = self.selection_anchor?;
        let cursor = self.editor.current().cursor;
        if anchor == cursor {
            return None;
        }
        Some((anchor.min(cursor), anchor.max(cursor)))
    }

    fn delete_selection_if_any(&mut self) -> bool {
        let Some((start, end)) = self.selection_range() else {
            return false;
        };
        self.editor.current_mut().delete_range(start, end);
        self.clear_selection();
        true
    }

    fn push_mark_current(&mut self) {
        let cursor = self.editor.current().cursor;
        self.push_mark_at(self.editor.current_buffer, cursor);
    }

    fn push_mark_at(&mut self, buffer_idx: usize, cursor: usize) {
        if buffer_idx >= self.editor.buffers.len() {
            return;
        }
        let mark_ring = &mut self.editor.buffers[buffer_idx].mark_ring;
        if mark_ring.last().copied() == Some(cursor) {
            return;
        }
        mark_ring.push(cursor);
        const MAX_MARKS: usize = 64;
        if mark_ring.len() > MAX_MARKS {
            let drop_n = mark_ring.len() - MAX_MARKS;
            mark_ring.drain(0..drop_n);
        }
    }

    fn push_mark_from_preview_origin(&mut self) {
        if let Some((buffer_idx, cursor)) = self.preview_origin {
            self.push_mark_at(buffer_idx, cursor);
        } else {
            self.push_mark_current();
        }
    }

    fn find_candidate_exact_match(&self, input: &str) -> bool {
        let normalized = normalize_path(Path::new(input), &self.root_dir);
        self.minibuffer.candidates.iter().any(|candidate| {
            if let CandidateAction::File(path) = &candidate.action {
                *path == normalized
            } else {
                false
            }
        })
    }

    fn open_create_file_confirm(&mut self, input: String) {
        let path = normalize_path(Path::new(&input), &self.root_dir);
        self.pending_create_path = Some(path.clone());
        self.focus = Focus::Minibuffer(MinibufferMode::ConfirmCreateFile);
        self.minibuffer.prompt = format!("Create {}? (y/n) ", path.display());
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status = "Type y to create or n to cancel".to_string();
    }

    fn resolve_create_file_confirmation(&mut self, create: bool) {
        let path = self.pending_create_path.take();
        if create {
            if let Some(path) = path {
                self.finish_minibuffer_preview(true);
                let _ = self.open_path(path);
            } else {
                self.status = "No pending file path".to_string();
                self.focus = Focus::Editor;
            }
            return;
        }
        self.finish_minibuffer_preview(false);
        self.status = "File creation cancelled".to_string();
        self.focus = Focus::Editor;
    }

    fn copy_selection(&mut self) {
        let Some((start, end)) = self.selection_range() else {
            self.status = "No selection to copy".to_string();
            return;
        };
        self.clipboard = self.editor.current().text_range(start, end);
        self.status = format!("Copied {} chars", self.clipboard.chars().count());
    }

    fn cut_selection(&mut self) {
        let Some((start, end)) = self.selection_range() else {
            self.status = "No selection to cut".to_string();
            return;
        };
        self.clipboard = self.editor.current().text_range(start, end);
        self.editor.current_mut().delete_range(start, end);
        self.on_current_buffer_changed();
        self.clear_selection();
        self.preferred_col = None;
        self.ensure_cursor_visible();
        self.status = format!("Cut {} chars", self.clipboard.chars().count());
    }

    fn paste_clipboard(&mut self) {
        if self.clipboard.is_empty() {
            self.status = "Clipboard is empty".to_string();
            return;
        }
        self.delete_selection_if_any();
        let clip = self.clipboard.clone();
        self.editor.current_mut().insert_str(&clip);
        self.on_current_buffer_changed();
        self.clear_selection();
        self.preferred_col = None;
        self.ensure_cursor_visible();
        self.status = format!("Pasted {} chars", clip.chars().count());
    }

    fn undo_edit(&mut self) {
        if self.editor.current_mut().undo() {
            self.on_current_buffer_changed();
            self.clear_selection();
            self.preferred_col = None;
            self.ensure_cursor_visible();
            self.status = "Undo".to_string();
        } else {
            self.status = "Nothing to undo".to_string();
        }
    }

    fn redo_edit(&mut self) {
        if self.editor.current_mut().redo() {
            self.on_current_buffer_changed();
            self.clear_selection();
            self.preferred_col = None;
            self.ensure_cursor_visible();
            self.status = "Redo".to_string();
        } else {
            self.status = "Nothing to redo".to_string();
        }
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

fn detect_git_branch(root: &Path) -> Option<String> {
    let output = ProcessCommand::new("git")
        .arg("-C")
        .arg(root)
        .arg("rev-parse")
        .arg("--abbrev-ref")
        .arg("HEAD")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let branch = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if branch.is_empty() {
        None
    } else {
        Some(branch)
    }
}

fn fuzzy_match_score(candidate: &str, input: &str) -> Option<usize> {
    let needle: Vec<char> = input.chars().flat_map(|c| c.to_lowercase()).collect();
    if needle.is_empty() {
        return Some(0);
    }

    let hay: Vec<char> = candidate.chars().flat_map(|c| c.to_lowercase()).collect();
    let mut score = 0usize;
    let mut needle_idx = 0usize;
    let mut prev_match = 0usize;
    let mut first = true;

    for (i, ch) in hay.iter().enumerate() {
        if *ch != needle[needle_idx] {
            continue;
        }
        if first {
            score += i;
            first = false;
        } else {
            score += i.saturating_sub(prev_match).saturating_sub(1);
        }
        prev_match = i;
        needle_idx += 1;
        if needle_idx == needle.len() {
            return Some(score);
        }
    }
    None
}

fn line_col_to_char(text: &Rope, line: usize, col: usize) -> usize {
    let line = line.min(text.len_lines().saturating_sub(1));
    let line_start = text.line_to_char(line);
    let line_end = text.line_to_char(line + 1);
    (line_start + col).min(line_end)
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

fn is_word_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

fn language_id_for_path(path: &Path) -> &'static str {
    match path.extension().and_then(|ext| ext.to_str()) {
        Some("rs") => "rust",
        Some("json") => "json",
        Some("toml") => "toml",
        Some("md") => "markdown",
        Some("js") => "javascript",
        Some("ts") => "typescript",
        _ => "plaintext",
    }
}

fn setup_terminal() -> Result<Terminal<CrosstermBackend<Stdout>>> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(
        stdout,
        EnterAlternateScreen,
        PushKeyboardEnhancementFlags(
            KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                | KeyboardEnhancementFlags::REPORT_EVENT_TYPES
        )
    )?;
    let backend = CrosstermBackend::new(stdout);
    Ok(Terminal::new(backend)?)
}

fn restore_terminal(mut terminal: Terminal<CrosstermBackend<Stdout>>) -> Result<()> {
    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        PopKeyboardEnhancementFlags,
        LeaveAlternateScreen
    )?;
    terminal.show_cursor()?;
    Ok(())
}
