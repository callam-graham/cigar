use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::{self, Stdout};
use std::path::{Path, PathBuf};
use std::process::Command as ProcessCommand;
use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::event::{
    self, Event, KeyEvent, KeyEventKind, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags,
    PushKeyboardEnhancementFlags,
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
use unicode_width::UnicodeWidthChar;

use crate::editor::{Buffer, EditorState, MajorMode};
use crate::lsp::{CompletionItemData, DiagnosticItem, LspManager};
use crate::syntax::SyntaxEngine;
use crate::theme::{THEMES, Theme, default_theme, find_theme};

pub(crate) mod dired;
pub(crate) mod agenda;
mod editor_input;
mod helpers;
mod panes;
mod terminal;

use self::agenda::{
    CalendarPopupState, PendingAgendaAction, PendingAgendaCapture, PendingAgendaEdit,
};
use self::dired::{FileSystem, PendingInput, RealFileSystem};
use self::helpers::{
    char_col_to_utf16_col, command_candidates, detect_git_branch, fuzzy_match_score,
    generate_hints, language_id_for_path, line_utf16_col_to_char, normalize_path,
    utf16_col_to_char_col,
};
use self::panes::PaneState;
use self::terminal::{
    TerminalCommand, TerminalSession, TerminalView, terminal_launch_info,
    terminal_exited_state,
};
pub use self::panes::SplitOrientation;

const POLL_MS: u64 = 16;
const MAX_CANDIDATES: usize = 200;
const JUMP_ALPHABET: &str = "123456789";
const RIPGREP_DEBOUNCE_MS: u64 = 120;
const LSP_CHANGE_DEBOUNCE_MS: u64 = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Editor,
    Minibuffer(MinibufferMode),
    Calendar(MinibufferMode),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MinibufferMode {
    Command,
    BufferPicker,
    GotoLine,
    MarkPicker,
    ThemePicker,
    FindFile,
    ConfirmCreateFile,
    ConfirmCreateNote,
    ConfirmQuitSave,
    ConfirmQuitTerminal,
    ConfirmKillBufferSave,
    ConfirmKillTerminal,
    ConfirmForceCloseBuffers,
    DiredRename,
    DiredAdd,
    ConfirmDiredDelete,
    ConfirmDiredArchive,
    ConfirmDiredExtract,
    Ripgrep,
    LspCompletion,
    JumpCharTarget,
    JumpCharHint,
    RegexMultiCursor,
    MoveToCharForward,
    MoveToCharBackward,
    GotoLineDirect,
    OpenFile,
    BufferClosePicker,
    LspStart,
    DiredFilter,
    ConfirmCreateAgenda,
    AgendaCaptureDescription,
    AgendaCaptureDueDate,
    AgendaCaptureCategory,
    AgendaCapturePriority,
    AgendaEditDescription,
    AgendaEditDueDate,
    AgendaEditCategory,
    NewNoteTitle,
    QueryReplaceSearch,
    QueryReplaceReplace,
    QueryReplaceConfirm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineNumberMode {
    None,
    Relative,
    Absolute,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandId {
    ExecuteExtendedCommand,
    Dired,
    Agenda,
    AgendaCapture,
    NewNote,
    ConsultBuffer,
    ConsultBufferClose,
    ConsultGotoLine,
    ConsultMark,
    ConsultFind,
    ConsultRipgrep,
    SetTheme,
    JumpWord,
    JumpLine,
    MultiCursorRegex,
    MultiCursorLines,
    MoveToCharForward,
    MoveToCharBackward,
    GotoLine,
    FindFile,
    OpenFile,
    SaveBuffer,
    Terminal,
    LspHealth,
    LspStart,
    LspStop,
    LspStatus,
    LspDefinition,
    LspHover,
    LspComplete,
    LspDiagnostics,
    LspDiagnosticNext,
    LspDiagnosticPrev,
    ExpandRegion,
    ExpandRegionFunction,
    ExpandRegionArgument,
    ExpandRegionClass,
    QueryReplace,
    ShowKeybinds,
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
        id: CommandId::Dired,
        name: "dired",
        annotation: "Open directory browser in current directory",
    },
    CommandSpec {
        id: CommandId::Agenda,
        name: "agenda",
        annotation: "Open markdown agenda summary",
    },
    CommandSpec {
        id: CommandId::AgendaCapture,
        name: "agenda-capture",
        annotation: "Capture a task into ~/Notes/agenda.md",
    },
    CommandSpec {
        id: CommandId::NewNote,
        name: "new-note",
        annotation: "Create and open a timestamped markdown note in ~/Notes",
    },
    CommandSpec {
        id: CommandId::ConsultBuffer,
        name: "consult-buffer",
        annotation: "Switch buffers",
    },
    CommandSpec {
        id: CommandId::ConsultBufferClose,
        name: "consult-buffer-close",
        annotation: "Tag and close open buffers",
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
        id: CommandId::SetTheme,
        name: "set-theme",
        annotation: "Switch UI/syntax theme",
    },
    CommandSpec {
        id: CommandId::JumpWord,
        name: "jump-word",
        annotation: "Avy-style visible word jump",
    },
    CommandSpec {
        id: CommandId::JumpLine,
        name: "jump-line",
        annotation: "Avy-style visible line jump",
    },
    CommandSpec {
        id: CommandId::MultiCursorRegex,
        name: "multi-cursor-regex",
        annotation: "Add cursors on regex matches in selection",
    },
    CommandSpec {
        id: CommandId::MultiCursorLines,
        name: "multi-cursor-lines",
        annotation: "Add cursors on each selected line",
    },
    CommandSpec {
        id: CommandId::MoveToCharForward,
        name: "move-to-char-forward",
        annotation: "Prompt for character and jump forward",
    },
    CommandSpec {
        id: CommandId::MoveToCharBackward,
        name: "move-to-char-backward",
        annotation: "Prompt for character and jump backward",
    },
    CommandSpec {
        id: CommandId::GotoLine,
        name: "goto-line",
        annotation: "Prompt for line number and jump",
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
        id: CommandId::Terminal,
        name: "terminal",
        annotation: "Open an interactive shell in a terminal buffer",
    },
    CommandSpec {
        id: CommandId::LspHealth,
        name: "lsp-health",
        annotation: "Check Rust/Python LSP server availability",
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
        id: CommandId::ExpandRegion,
        name: "expand-region",
        annotation: "Expand selection semantically",
    },
    CommandSpec {
        id: CommandId::ExpandRegionFunction,
        name: "expand-region-function",
        annotation: "Expand selection to the current function",
    },
    CommandSpec {
        id: CommandId::ExpandRegionArgument,
        name: "expand-region-argument",
        annotation: "Expand selection to the current argument",
    },
    CommandSpec {
        id: CommandId::ExpandRegionClass,
        name: "expand-region-class",
        annotation: "Expand selection to the current class",
    },
    CommandSpec {
        id: CommandId::QueryReplace,
        name: "query-replace",
        annotation: "Preview and confirm text replacements in the current buffer",
    },
    CommandSpec {
        id: CommandId::ShowKeybinds,
        name: "show-keybinds",
        annotation: "Show current-buffer keybindings popup",
    },
    CommandSpec {
        id: CommandId::Quit,
        name: "quit",
        annotation: "Exit editor",
    },
];

#[derive(Clone, Debug)]
pub enum CandidateAction {
    Command(CommandId),
    Buffer(usize),
    Mark(usize),
    GotoLine(usize),
    File(PathBuf),
    Ripgrep {
        path: PathBuf,
        line: usize,
        col: usize,
    },
    Theme(String),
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
    pub line_mode: bool,
}

#[derive(Clone, Debug)]
struct PendingLspChange {
    buffer_id: usize,
    version: i32,
    requested_at: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FileClipboardMode {
    Copy,
    Cut,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiredArchiveFormat {
    Zip,
    TarGz,
}

#[derive(Clone, Debug)]
struct PendingDiredArchive {
    paths: Vec<PathBuf>,
    output_path: PathBuf,
    format: DiredArchiveFormat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiredExtractFormat {
    Zip,
    TarGz,
}

#[derive(Clone, Debug)]
struct PendingDiredExtract {
    archive_path: PathBuf,
    output_dir: PathBuf,
    format: DiredExtractFormat,
}

#[derive(Clone, Debug, Default)]
struct FileClipboardState {
    paths: Vec<PathBuf>,
    mode: Option<FileClipboardMode>,
}

#[derive(Clone, Debug, Default)]
struct TextClipboardState {
    text: String,
}

#[derive(Clone, Debug, Default)]
struct ClipboardState {
    text: TextClipboardState,
    files: FileClipboardState,
}

#[derive(Clone, Debug)]
struct WorkingContext {
    search_root: PathBuf,
}

#[derive(Clone, Debug)]
enum PendingConfirm {
    CreateFile(PathBuf),
    CreateNote(PathBuf),
    QuitSave { buffer_id: usize },
    QuitTerminal { buffer_id: usize },
    KillSave { buffer_id: usize },
    KillTerminal { buffer_id: usize },
    ForceCloseBuffers { ids: Vec<usize> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiredSortMode {
    ModifiedDesc,
    Alphabetical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SemanticExpandTarget {
    Function,
    Argument,
    Class,
}

#[derive(Clone, Debug)]
struct PendingNewNote {
    path: PathBuf,
    title: Option<String>,
    created_at: String,
}

#[derive(Clone, Debug)]
struct PendingQueryReplace {
    search: String,
    replace: String,
    matches: Vec<(usize, usize)>,
}

#[derive(Clone, Debug)]
enum PendingDiredAction {
    Rename { source: PathBuf },
    Add { cwd: PathBuf },
    Delete { paths: Vec<PathBuf> },
    Archive(PendingDiredArchive),
    Extract(PendingDiredExtract),
}

#[derive(Clone, Debug)]
enum PendingAgendaState {
    Create(PendingAgendaAction),
    Capture(PendingAgendaCapture),
    Edit(PendingAgendaEdit),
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
    pub theme: Theme,
    line_number_mode: LineNumberMode,
    running: bool,
    clipboard: ClipboardState,
    pub root_dir: PathBuf,
    dired_show_dotfiles: bool,
    dired_show_details: bool,
    dired_sort_mode: DiredSortMode,
    git_branch: Option<String>,
    pub lsp: LspManager,
    lsp_completion_cache: Vec<Candidate>,
    viewport_rows: usize,
    pending_input: PendingInput,
    split_orientation: Option<SplitOrientation>,
    primary_pane: PaneState,
    secondary_pane: Option<PaneState>,
    active_pane: usize,
    macro_recording: bool,
    macro_replaying: bool,
    recorded_macro: Vec<KeyEvent>,
    preview_origin: Option<(usize, usize)>,
    theme_preview_origin: Option<&'static str>,
    find_preview_buffer_id: Option<usize>,
    pending_confirm: Option<PendingConfirm>,
    pending_dired: Option<PendingDiredAction>,
    pending_agenda: Option<PendingAgendaState>,
    pending_new_note: Option<PendingNewNote>,
    pending_query_replace: Option<PendingQueryReplace>,
    pub calendar_popup: Option<CalendarPopupState>,
    dired_filter_query: Option<String>,
    dired_filter_preview_origin: Option<Option<String>>,
    previous_buffer_id: Option<usize>,
    quit_unsaved_queue: VecDeque<usize>,
    kill_buffer_queue: VecDeque<usize>,
    kill_closed_count: usize,
    buffer_close_tagged: HashSet<usize>,
    project_files_cache: Option<Vec<PathBuf>>,
    ripgrep_cache_query: Option<String>,
    ripgrep_cache_results: Vec<Candidate>,
    ripgrep_last_compute: Option<Instant>,
    pending_lsp_change: Option<PendingLspChange>,
    terminal_sessions: HashMap<usize, TerminalSession>,
    fs: Box<dyn FileSystem>,
}

impl App {
    pub fn new() -> Result<Self> {
        Self::new_with_initial_path(None)
    }

    pub fn new_with_initial_path(initial_path: Option<PathBuf>) -> Result<Self> {
        let root_dir = std::env::current_dir()?;
        let git_branch = detect_git_branch(&root_dir);
        let theme = default_theme();
        let editor = EditorState::new();
        let initial_buffer_id = editor.current().id;
        let mut app = Self {
            editor,
            focus: Focus::Editor,
            minibuffer: MinibufferState::new(),
            jump: None,
            hover_overlay: None,
            diagnostics_panel: false,
            status: "Ready".to_string(),
            syntax: SyntaxEngine::new(theme),
            theme,
            line_number_mode: LineNumberMode::None,
            running: true,
            clipboard: ClipboardState::default(),
            root_dir,
            dired_show_dotfiles: false,
            dired_show_details: false,
            dired_sort_mode: DiredSortMode::ModifiedDesc,
            git_branch,
            lsp: LspManager::default(),
            lsp_completion_cache: Vec::new(),
            viewport_rows: 1,
            pending_input: PendingInput::None,
            split_orientation: None,
            primary_pane: PaneState {
                buffer_id: initial_buffer_id,
                viewport_top: 0,
                viewport_left: 0,
                viewport_cols: 1,
            },
            secondary_pane: None,
            active_pane: 0,
            macro_recording: false,
            macro_replaying: false,
            recorded_macro: Vec::new(),
            preview_origin: None,
            theme_preview_origin: None,
            find_preview_buffer_id: None,
            pending_confirm: None,
            pending_dired: None,
            pending_agenda: None,
            pending_new_note: None,
            pending_query_replace: None,
            calendar_popup: None,
            dired_filter_query: None,
            dired_filter_preview_origin: None,
            previous_buffer_id: None,
            quit_unsaved_queue: VecDeque::new(),
            kill_buffer_queue: VecDeque::new(),
            kill_closed_count: 0,
            buffer_close_tagged: HashSet::new(),
            project_files_cache: None,
            ripgrep_cache_query: None,
            ripgrep_cache_results: Vec::new(),
            ripgrep_last_compute: None,
            pending_lsp_change: None,
            terminal_sessions: HashMap::new(),
            fs: Box::new(RealFileSystem),
        };
        if let Some(path) = initial_path {
            app.open_path(path)?;
        }
        Ok(app)
    }

    pub fn run(&mut self) -> Result<()> {
        let mut terminal = setup_terminal()?;
        let result = self.run_loop(&mut terminal);
        let restore = restore_terminal(terminal);
        result.and(restore)
    }

    fn run_loop(&mut self, terminal: &mut Terminal<CrosstermBackend<Stdout>>) -> Result<()> {
        while self.running {
            self.poll_terminal_sessions();
            self.flush_pending_lsp_changes(false);
            self.lsp.poll();
            terminal.draw(|frame| crate::ui::draw(frame, self))?;
            if event::poll(Duration::from_millis(POLL_MS))?
                && let Event::Key(key) = event::read()?
                && matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat)
            {
                self.handle_key(key);
            }
        }
        Ok(())
    }

    fn jump_to_target(&mut self, target: &JumpTarget) {
        if self
            .jump
            .as_ref()
            .map(|jump| jump.line_mode)
            .unwrap_or(false)
        {
            self.push_mark_current();
        }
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
            line_mode: false,
        });
        self.focus = Focus::Minibuffer(MinibufferMode::JumpCharHint);
        self.minibuffer.prompt = format!("avy [{ch}] ");
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.status = "Type jump hint".to_string();
    }

    fn open_jump_line_prompt(&mut self) {
        let targets = self.collect_jump_line_targets();
        if targets.is_empty() {
            self.status = "No visible lines to jump to".to_string();
            self.focus = Focus::Editor;
            return;
        }
        self.jump = Some(JumpState {
            input: String::new(),
            targets,
            line_mode: true,
        });
        self.focus = Focus::Minibuffer(MinibufferMode::JumpCharHint);
        self.minibuffer.prompt = "avy-line ".to_string();
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.status = "Type line jump hint".to_string();
    }

    fn collect_jump_targets(&self, target: char) -> Vec<JumpTarget> {
        let buffer = self.editor.current();
        let start_line = self.active_viewport_top();
        let end_line = (start_line + self.viewport_rows).min(buffer.line_count());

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

    fn collect_jump_line_targets(&self) -> Vec<JumpTarget> {
        let buffer = self.editor.current();
        let start_line = self.active_viewport_top();
        let end_line = (start_line + self.viewport_rows).min(buffer.line_count());
        let pad = JUMP_ALPHABET.chars().next().unwrap_or('1');
        let hints = generate_hints(end_line.saturating_sub(start_line));
        (start_line..end_line)
            .zip(hints)
            .map(|(line, hint)| JumpTarget {
                hint: if hint.chars().count() < 2 {
                    format!("{pad}{hint}")
                } else {
                    hint
                },
                line,
                col: 0,
                char_idx: buffer.text.line_to_char(line),
            })
            .collect()
    }

    pub fn jump_is_line_mode(&self) -> bool {
        self.jump.as_ref().map(|j| j.line_mode).unwrap_or(false)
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

    pub fn is_leader_popup_visible(&self) -> bool {
        matches!(
            self.pending_input,
            PendingInput::Leader
                | PendingInput::LeaderHelp
                | PendingInput::LeaderExpand
                | PendingInput::ShowKeybinds
        )
    }

    pub fn leader_popup_title(&self) -> &'static str {
        match self.pending_input {
            PendingInput::LeaderExpand => "Leader x",
            PendingInput::ShowKeybinds => "Keybinds",
            _ => "Leader",
        }
    }

    pub fn is_dired_goto_pending(&self) -> bool {
        matches!(self.pending_input, PendingInput::DiredGoto)
    }

    pub fn leader_popup_entries(&self) -> Vec<&'static str> {
        if matches!(self.pending_input, PendingInput::LeaderExpand) {
            return vec![
                "f            expand function",
                "a            expand argument",
                "c            expand class",
                "Esc          cancel",
            ];
        }
        let mut entries = vec![
            "?            show this help",
            "%            select whole buffer",
            "a / k        agenda / capture",
            "n / N        new-note / lines",
            "c / C-c      find-file / buffers",
            "r            ripgrep",
            "C-v          query-replace",
            "l            goto-line",
            "x            expand-region submenu",
            "h / v        split h / v",
        ];
        if self.editor.current().is_text_mode() {
            entries.extend([
                "s / S        regex-cursor / line-cursors",
                "C-z          definition",
                "C-A-Left     prev word end",
                "C-A-Right    next word end",
                "Home         text-start",
                "PgUp/PgDn    top / end",
            ]);
        } else if self.editor.current().is_dired_mode() {
            entries.extend([
                "s            sort files",
                "g            dired goto",
                ". / t        dotfiles / details",
                "Space        mark entry",
                "Preview      right-side preview",
            ]);
        } else if self.editor.current().is_agenda_mode() {
            entries.extend([
                "Enter        open source task",
                "x            toggle done",
                "g            refresh agenda",
            ]);
        } else if self.editor.current().is_terminal_mode() {
            entries.extend([
                "F7           new terminal",
                "C-S-v        paste clipboard",
                "h / v        split h / v",
            ]);
        }
        entries
    }

    pub fn query_replace_matches(&self) -> &[(usize, usize)] {
        self.pending_query_replace
            .as_ref()
            .map(|pending| pending.matches.as_slice())
            .unwrap_or(&[])
    }

    pub fn minibuffer_has_completions(&self) -> bool {
        matches!(
            self.focus,
            Focus::Minibuffer(
                MinibufferMode::Command
                    | MinibufferMode::BufferPicker
                    | MinibufferMode::BufferClosePicker
                    | MinibufferMode::GotoLine
                    | MinibufferMode::MarkPicker
                    | MinibufferMode::ThemePicker
                    | MinibufferMode::FindFile
                    | MinibufferMode::Ripgrep
                    | MinibufferMode::LspCompletion
                    | MinibufferMode::DiredFilter
                    | MinibufferMode::AgendaCaptureCategory
                    | MinibufferMode::AgendaCapturePriority
                    | MinibufferMode::AgendaEditCategory
            )
        )
    }

    pub fn is_macro_recording(&self) -> bool {
        self.macro_recording
    }

    pub fn line_number_mode(&self) -> LineNumberMode {
        self.line_number_mode
    }

    #[cfg(test)]
    pub fn update_viewport_rows(&mut self, rows: usize) {
        self.viewport_rows = rows.max(1);
        self.ensure_cursor_visible();
    }

    fn ensure_cursor_visible(&mut self) {
        let buffer_id = self.editor.current().id;
        let is_terminal = self.editor.current().is_terminal_mode();
        let (cursor_line, cursor_col) = if is_terminal {
            self.terminal_cursor_for_buffer(buffer_id).unwrap_or((0, 0))
        } else {
            self.editor.current().line_col()
        };
        let top = self.active_viewport_top();
        if cursor_line < top {
            self.set_active_viewport_top(cursor_line);
        } else {
            let end = top + self.viewport_rows;
            if cursor_line >= end {
                self.set_active_viewport_top(cursor_line + 1 - self.viewport_rows);
            }
        }

        if self.editor.current().is_dired_mode() {
            self.set_active_viewport_left(0);
            return;
        }

        let screen_col = if is_terminal {
            cursor_col
        } else {
            screen_col_for_buffer(self.editor.current(), cursor_line, cursor_col)
        };
        let left = self.active_viewport_left();
        let cols = self.active_viewport_cols().max(1);
        if screen_col < left {
            self.set_active_viewport_left(screen_col);
            return;
        }
        let right = left + cols;
        if screen_col >= right {
            self.set_active_viewport_left(screen_col + 1 - cols);
        }
    }

    fn center_cursor_in_view(&mut self) {
        let buffer_id = self.editor.current().id;
        let is_terminal = self.editor.current().is_terminal_mode();
        let cursor_line = if is_terminal {
            self.terminal_cursor_for_buffer(buffer_id)
                .map(|(line, _)| line)
                .unwrap_or(0)
        } else {
            self.editor.current().line_col().0
        };
        let half = self.viewport_rows / 2;
        let mut top = cursor_line.saturating_sub(half);
        let total_lines = if is_terminal {
            self.terminal_line_count_for_buffer(buffer_id).unwrap_or(1)
        } else {
            self.editor.current().line_count()
        };
        let max_top = total_lines.saturating_sub(self.viewport_rows);
        if top > max_top {
            top = max_top;
        }
        self.set_active_viewport_top(top);
        self.ensure_cursor_visible();
    }

    fn start_minibuffer_preview(&mut self) {
        if self.preview_origin.is_none() {
            let cursor = self.editor.current().cursor;
            self.preview_origin = Some((self.editor.current_buffer, cursor));
        }
    }

    fn finish_minibuffer_preview(&mut self, commit: bool) {
        if !commit {
            if let Some(theme_name) = self.theme_preview_origin {
                self.apply_theme(theme_name, false);
            }
            self.drop_find_preview_buffer();
        }
        let Some((buffer_idx, cursor)) = self.preview_origin.take() else {
            self.theme_preview_origin = None;
            return;
        };
        if commit {
            self.find_preview_buffer_id = None;
            self.theme_preview_origin = None;
            return;
        }
        if buffer_idx < self.editor.buffers.len() {
            self.switch_current_buffer(buffer_idx, false);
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
                    self.switch_current_buffer(*idx, false);
                    self.center_cursor_in_view();
                }
            }
            MinibufferMode::BufferClosePicker => {
                if let Some(Candidate {
                    action: CandidateAction::Buffer(idx),
                    ..
                }) = self.minibuffer.candidates.get(self.minibuffer.selected)
                    && *idx < self.editor.buffers.len()
                {
                    self.switch_current_buffer(*idx, false);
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
            MinibufferMode::ThemePicker => {
                let theme_name = self
                    .minibuffer
                    .candidates
                    .get(self.minibuffer.selected)
                    .and_then(|c| match &c.action {
                        CandidateAction::Theme(name) => Some(name.clone()),
                        _ => None,
                    });
                if let Some(theme_name) = theme_name {
                    self.apply_theme(&theme_name, false);
                }
            }
            MinibufferMode::FindFile => {
                let path = self
                    .find_file_selected_candidate_action()
                    .and_then(|action| {
                        if let CandidateAction::File(path) = action {
                            Some(path)
                        } else {
                            None
                        }
                    });
                if let Some(path) = path {
                    let _ = self.preview_find_path(path);
                    self.center_cursor_in_view();
                } else {
                    self.drop_find_preview_buffer();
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
        if let Some(prev_id) = self.previous_buffer_id
            && let Some(prev_idx) = self.editor.find_buffer_index_by_id(prev_id)
            && let Some(selected) =
                self.minibuffer.candidates.iter().position(
                    |candidate| matches!(candidate.action, CandidateAction::Buffer(idx) if idx == prev_idx),
                )
        {
            self.minibuffer.selected = selected;
        }
        self.apply_minibuffer_preview(MinibufferMode::BufferPicker);
    }

    fn open_buffer_close_picker(&mut self) {
        self.buffer_close_tagged.clear();
        self.start_minibuffer_preview();
        self.focus = Focus::Minibuffer(MinibufferMode::BufferClosePicker);
        self.minibuffer.prompt = "consult-buffer-close ".to_string();
        self.minibuffer.input.clear();
        self.refresh_candidates(MinibufferMode::BufferClosePicker);
        self.apply_minibuffer_preview(MinibufferMode::BufferClosePicker);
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
        self.drop_find_preview_buffer();
        self.start_minibuffer_preview();
        self.focus = Focus::Minibuffer(MinibufferMode::FindFile);
        self.minibuffer.prompt = "consult-find ".to_string();
        self.minibuffer.input.clear();
        self.refresh_candidates(MinibufferMode::FindFile);
        self.minibuffer.selected = if self.minibuffer.candidates.is_empty() {
            0
        } else {
            1
        };
        self.apply_minibuffer_preview(MinibufferMode::FindFile);
    }

    fn open_theme_picker(&mut self) {
        if self.theme_preview_origin.is_none() {
            self.theme_preview_origin = Some(self.theme.name);
        }
        self.focus = Focus::Minibuffer(MinibufferMode::ThemePicker);
        self.minibuffer.prompt = "set-theme ".to_string();
        self.minibuffer.input.clear();
        self.refresh_candidates(MinibufferMode::ThemePicker);
        self.apply_minibuffer_preview(MinibufferMode::ThemePicker);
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
        self.minibuffer.input = self
            .editor
            .current()
            .path
            .as_deref()
            .and_then(Self::preferred_lsp_command_for_path)
            .unwrap_or_default()
            .to_string();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
    }

    fn open_regex_multi_cursor_prompt(&mut self) {
        self.focus = Focus::Minibuffer(MinibufferMode::RegexMultiCursor);
        self.minibuffer.prompt = "multi-cursor-regex ".to_string();
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status = "Type regex and press Enter".to_string();
    }

    fn open_move_to_char_forward_prompt(&mut self) {
        self.focus = Focus::Minibuffer(MinibufferMode::MoveToCharForward);
        self.minibuffer.prompt = "move-to-char-forward ".to_string();
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status = "Type target character".to_string();
    }

    fn open_move_to_char_backward_prompt(&mut self) {
        self.focus = Focus::Minibuffer(MinibufferMode::MoveToCharBackward);
        self.minibuffer.prompt = "move-to-char-backward ".to_string();
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status = "Type target character".to_string();
    }

    fn open_goto_line_number_prompt(&mut self) {
        self.focus = Focus::Minibuffer(MinibufferMode::GotoLineDirect);
        self.minibuffer.prompt = "goto-line ".to_string();
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status = "Type line number".to_string();
    }

    fn toggle_line_number_mode(&mut self) {
        self.line_number_mode = match self.line_number_mode {
            LineNumberMode::None => LineNumberMode::Relative,
            LineNumberMode::Relative => LineNumberMode::Absolute,
            LineNumberMode::Absolute => LineNumberMode::None,
        };
        self.status = match self.line_number_mode {
            LineNumberMode::None => "Line numbers off".to_string(),
            LineNumberMode::Relative => "Line numbers: relative".to_string(),
            LineNumberMode::Absolute => "Line numbers: absolute".to_string(),
        };
    }

    fn cancel_minibuffer(&mut self, msg: &str) {
        if matches!(self.focus, Focus::Minibuffer(MinibufferMode::DiredFilter)) {
            self.restore_dired_filter_preview();
        }
        self.finish_minibuffer_preview(false);
        self.status = msg.to_string();
        self.focus = Focus::Editor;
        self.jump = None;
        self.pending_confirm = None;
        self.pending_dired = None;
        self.pending_agenda = None;
        self.pending_new_note = None;
        self.pending_query_replace = None;
        self.dired_filter_preview_origin = None;
        self.quit_unsaved_queue.clear();
        self.kill_buffer_queue.clear();
        self.kill_closed_count = 0;
        self.buffer_close_tagged.clear();
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
    }

    fn accept_minibuffer(&mut self, mode: MinibufferMode) {
        match mode {
            MinibufferMode::FindFile => {
                let input = self.minibuffer.input.trim().to_string();
                let action = self.find_file_selected_candidate_action();
                if let Some(action) = action {
                    self.execute_candidate(action);
                    self.finish_minibuffer_preview(true);
                } else if !input.is_empty() {
                    self.open_create_file_confirm(input);
                } else {
                    self.status = "Expected file path".to_string();
                }
            }
            MinibufferMode::Command
            | MinibufferMode::BufferPicker
            | MinibufferMode::GotoLine
            | MinibufferMode::MarkPicker
            | MinibufferMode::ThemePicker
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
            MinibufferMode::BufferClosePicker => {
                let has_selection = self
                    .minibuffer
                    .candidates
                    .get(self.minibuffer.selected)
                    .is_some()
                    || !self.buffer_close_tagged.is_empty();
                if has_selection {
                    self.close_tagged_or_selected_buffers();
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
            MinibufferMode::DiredRename => {
                self.resolve_dired_rename_submit();
            }
            MinibufferMode::DiredAdd => {
                self.resolve_dired_add_submit();
            }
            MinibufferMode::DiredFilter => {
                self.resolve_dired_filter_submit();
            }
            MinibufferMode::ConfirmCreateAgenda => {
                self.status = "Type y or n".to_string();
            }
            MinibufferMode::ConfirmCreateNote => {
                self.status = "Type y or n".to_string();
            }
            MinibufferMode::ConfirmDiredDelete => {
                self.status = "Type y or n".to_string();
            }
            MinibufferMode::ConfirmDiredArchive => {
                self.status = "Type y or n".to_string();
            }
            MinibufferMode::ConfirmDiredExtract => {
                self.status = "Type y or n".to_string();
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
            MinibufferMode::RegexMultiCursor => {
                let pattern = self.minibuffer.input.trim().to_string();
                if pattern.is_empty() {
                    self.status = "Expected regex pattern".to_string();
                } else {
                    self.apply_regex_multi_cursor(&pattern);
                }
                self.focus = Focus::Editor;
            }
            MinibufferMode::MoveToCharForward => {
                if let Some(ch) = self.minibuffer.input.chars().next() {
                    self.move_to_char_forward(ch);
                } else {
                    self.status = "Type a target character".to_string();
                }
                self.focus = Focus::Editor;
            }
            MinibufferMode::MoveToCharBackward => {
                if let Some(ch) = self.minibuffer.input.chars().next() {
                    self.move_to_char_backward(ch);
                } else {
                    self.status = "Type a target character".to_string();
                }
                self.focus = Focus::Editor;
            }
            MinibufferMode::GotoLineDirect => {
                let input = self.minibuffer.input.trim();
                match input.parse::<usize>() {
                    Ok(line) if line > 0 => {
                        let target = line.saturating_sub(1);
                        self.push_mark_current();
                        self.editor.current_mut().set_cursor_line_col(target, 0);
                        self.clear_selection();
                        self.center_cursor_in_view();
                        self.status = format!("Moved to line {}", line);
                    }
                    _ => {
                        self.status = "Expected positive line number".to_string();
                    }
                }
                self.focus = Focus::Editor;
            }
            MinibufferMode::AgendaCaptureDescription => {
                self.resolve_agenda_capture_description();
            }
            MinibufferMode::AgendaCaptureDueDate => {
                self.resolve_agenda_capture_due_date();
            }
            MinibufferMode::AgendaCaptureCategory => {
                self.resolve_agenda_capture_category();
            }
            MinibufferMode::AgendaCapturePriority => {
                self.resolve_agenda_capture_priority();
            }
            MinibufferMode::AgendaEditDescription
            | MinibufferMode::AgendaEditDueDate
            | MinibufferMode::AgendaEditCategory => {
                self.resolve_agenda_edit_submit();
            }
            MinibufferMode::NewNoteTitle => {
                self.resolve_new_note_title_submit();
            }
            MinibufferMode::QueryReplaceSearch => {
                let search = self.minibuffer.input.clone();
                if search.is_empty() {
                    self.status = "Expected search text".to_string();
                } else {
                    self.open_query_replace_replace_prompt(search);
                }
            }
            MinibufferMode::QueryReplaceReplace => {
                if let Some(pending) = &mut self.pending_query_replace {
                    pending.replace = self.minibuffer.input.clone();
                    self.open_query_replace_confirm_prompt();
                } else {
                    self.status = "No pending query replace".to_string();
                    self.focus = Focus::Editor;
                }
            }
            MinibufferMode::QueryReplaceConfirm => {
                self.status = "Type y or n".to_string();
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
            MinibufferMode::ConfirmQuitSave => {
                self.status = "Type y, n, a, or c".to_string();
            }
            MinibufferMode::ConfirmQuitTerminal => {
                self.status = "Type y or c".to_string();
            }
            MinibufferMode::ConfirmKillBufferSave => {
                self.status = "Type y, n, or c".to_string();
            }
            MinibufferMode::ConfirmKillTerminal => {
                self.status = "Type y, n, or c".to_string();
            }
            MinibufferMode::ConfirmForceCloseBuffers => {
                self.status = "Type y or n".to_string();
            }
        }
    }

    fn execute_candidate(&mut self, action: CandidateAction) {
        match action {
            CandidateAction::Command(id) => self.run_command(id),
            CandidateAction::Buffer(idx) => {
                self.push_mark_from_preview_origin();
                if let Some((origin_idx, _)) = self.preview_origin {
                    if origin_idx < self.editor.buffers.len() && origin_idx != idx {
                        self.previous_buffer_id = Some(self.editor.buffers[origin_idx].id);
                    }
                    self.switch_current_buffer(idx, false);
                } else {
                    self.switch_current_buffer(idx, true);
                }
                self.clear_selection();
                if self.editor.current().is_text_mode() {
                    self.sync_current_lsp_open();
                }
                self.center_cursor_in_view();
                self.status = format!("Switched to {}", self.editor.current().name);
                self.focus = Focus::Editor;
            }
            CandidateAction::Mark(pos) => {
                self.push_mark_current();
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
                self.push_mark_current();
                let _ = self.open_path(path.clone());
                self.editor
                    .current_mut()
                    .set_cursor_line_col(line.saturating_sub(1), col.saturating_sub(1));
                self.clear_selection();
                self.center_cursor_in_view();
                self.status = format!(
                    "Jumped to {}:{}:{}",
                    path.display(),
                    line.max(1),
                    col.max(1)
                );
                self.focus = Focus::Editor;
            }
            CandidateAction::Theme(name) => {
                self.apply_theme(&name, true);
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
            CommandId::Dired => {
                let dir = self.dired_command_dir();
                let _ = self.open_dired(dir, true);
            }
            CommandId::Agenda => self.open_agenda_command(),
            CommandId::AgendaCapture => self.capture_agenda_command(),
            CommandId::NewNote => self.new_note_command(),
            CommandId::ConsultBuffer => self.open_buffer_picker(),
            CommandId::ConsultBufferClose => self.open_buffer_close_picker(),
            CommandId::ConsultGotoLine => self.open_goto_line_prompt(),
            CommandId::ConsultMark => self.open_mark_picker(),
            CommandId::ConsultFind => self.open_find_file_picker(),
            CommandId::ConsultRipgrep => self.open_ripgrep_picker(),
            CommandId::SetTheme => self.open_theme_picker(),
            CommandId::JumpWord => self.open_jump_char_prompt(),
            CommandId::JumpLine => self.open_jump_line_prompt(),
            CommandId::MultiCursorRegex => self.open_regex_multi_cursor_prompt(),
            CommandId::MultiCursorLines => {
                self.apply_line_multi_cursor();
                self.focus = Focus::Editor;
            }
            CommandId::MoveToCharForward => self.open_move_to_char_forward_prompt(),
            CommandId::MoveToCharBackward => self.open_move_to_char_backward_prompt(),
            CommandId::GotoLine => self.open_goto_line_number_prompt(),
            CommandId::FindFile | CommandId::OpenFile => self.open_open_file_prompt(),
            CommandId::SaveBuffer => {
                let _ = self.save_current_buffer();
                self.focus = Focus::Editor;
            }
            CommandId::Terminal => self.open_terminal_command(),
            CommandId::LspHealth => {
                self.status = self.lsp.health_check();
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
            CommandId::ExpandRegion => {
                self.expand_region();
            }
            CommandId::ExpandRegionFunction => {
                self.expand_region_semantic(SemanticExpandTarget::Function);
            }
            CommandId::ExpandRegionArgument => {
                self.expand_region_semantic(SemanticExpandTarget::Argument);
            }
            CommandId::ExpandRegionClass => {
                self.expand_region_semantic(SemanticExpandTarget::Class);
            }
            CommandId::QueryReplace => {
                self.open_query_replace_search_prompt();
            }
            CommandId::ShowKeybinds => {
                self.pending_input = PendingInput::ShowKeybinds;
                self.status = "Keybindings".to_string();
            }
            CommandId::Quit => {
                self.request_quit();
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
                        .map(|p| format!("#{} {}", buffer.id, p.display()))
                        .unwrap_or_else(|| format!("#{} scratch", buffer.id)),
                    action: CandidateAction::Buffer(idx),
                })
                .collect(),
            MinibufferMode::BufferClosePicker => {
                let current_idx = self.editor.current_buffer;
                let len = self.editor.buffers.len();
                (0..len)
                    .map(|offset| {
                        if offset == 0 {
                            current_idx
                        } else if offset <= current_idx {
                            offset - 1
                        } else {
                            offset
                        }
                    })
                    .map(|idx| {
                        let buffer = &self.editor.buffers[idx];
                        let marker = if self.buffer_close_tagged.contains(&buffer.id) {
                            "[x]"
                        } else {
                            "[ ]"
                        };
                        Candidate {
                            label: format!("{marker} {}", buffer.display_name()),
                            annotation: buffer
                                .path
                                .as_ref()
                                .map(|p| format!("#{} {}", buffer.id, p.display()))
                                .unwrap_or_else(|| format!("#{} scratch", buffer.id)),
                            action: CandidateAction::Buffer(idx),
                        }
                    })
                    .collect()
            }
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
            MinibufferMode::ThemePicker => self.theme_candidates(),
            MinibufferMode::FindFile => self.find_file_candidates(),
            MinibufferMode::Ripgrep => self.ripgrep_candidates(),
            MinibufferMode::LspCompletion => self.lsp_completion_candidates(),
            MinibufferMode::AgendaCaptureCategory | MinibufferMode::AgendaEditCategory => {
                self.agenda_categories_candidates()
            }
            MinibufferMode::AgendaCapturePriority => self.agenda_priority_candidates(),
            MinibufferMode::OpenFile
            | MinibufferMode::ConfirmCreateFile
            | MinibufferMode::ConfirmCreateNote
            | MinibufferMode::ConfirmCreateAgenda
            | MinibufferMode::ConfirmQuitSave
            | MinibufferMode::ConfirmQuitTerminal
            | MinibufferMode::ConfirmKillBufferSave
            | MinibufferMode::ConfirmKillTerminal
            | MinibufferMode::ConfirmForceCloseBuffers
            | MinibufferMode::DiredRename
            | MinibufferMode::DiredAdd
            | MinibufferMode::DiredFilter
            | MinibufferMode::ConfirmDiredDelete
            | MinibufferMode::ConfirmDiredArchive
            | MinibufferMode::ConfirmDiredExtract
            | MinibufferMode::LspStart
            | MinibufferMode::RegexMultiCursor
            | MinibufferMode::MoveToCharForward
            | MinibufferMode::MoveToCharBackward
            | MinibufferMode::GotoLineDirect
            | MinibufferMode::AgendaCaptureDescription
            | MinibufferMode::AgendaCaptureDueDate
            | MinibufferMode::AgendaEditDescription
            | MinibufferMode::AgendaEditDueDate
            | MinibufferMode::JumpCharTarget
            | MinibufferMode::JumpCharHint
            | MinibufferMode::NewNoteTitle
            | MinibufferMode::QueryReplaceSearch
            | MinibufferMode::QueryReplaceReplace
            | MinibufferMode::QueryReplaceConfirm => Vec::new(),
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
        if matches!(mode, MinibufferMode::FindFile) {
            let max_idx = self.minibuffer.candidates.len();
            self.minibuffer.selected = self.minibuffer.selected.min(max_idx);
        } else {
            self.minibuffer.selected = self
                .minibuffer
                .selected
                .min(self.minibuffer.candidates.len().saturating_sub(1));
        }
    }

    pub(super) fn find_file_virtual_count(&self) -> usize {
        self.minibuffer.candidates.len() + 1
    }

    pub(super) fn find_file_selected_candidate_action(&self) -> Option<CandidateAction> {
        self.minibuffer
            .selected
            .checked_sub(1)
            .and_then(|idx| self.minibuffer.candidates.get(idx))
            .map(|candidate| candidate.action.clone())
    }

    fn theme_candidates(&self) -> Vec<Candidate> {
        THEMES
            .iter()
            .map(|theme| Candidate {
                label: theme.name.to_string(),
                annotation: if theme.name == self.theme.name {
                    "active".to_string()
                } else {
                    "theme".to_string()
                },
                action: CandidateAction::Theme(theme.name.to_string()),
            })
            .collect()
    }

    fn apply_theme(&mut self, theme_name: &str, committed: bool) {
        let Some(theme) = find_theme(theme_name) else {
            self.status = format!("Unknown theme: {theme_name}");
            return;
        };
        self.theme = theme;
        self.syntax.set_theme(theme);
        if committed {
            self.status = format!("Theme set to {}", theme.name);
        } else {
            self.status = format!("Previewing theme {}", theme.name);
        }
    }

    fn open_path(&mut self, path: impl AsRef<Path>) -> Result<()> {
        self.open_path_internal(path, true)
    }

    fn open_terminal_command(&mut self) {
        match self.open_terminal_from_command(TerminalCommand::DefaultShell) {
            Ok(()) => {
                self.focus = Focus::Editor;
            }
            Err(err) => {
                self.status = format!("Failed to open terminal: {err}");
                self.focus = Focus::Editor;
            }
        }
    }

    fn open_terminal_from_command(&mut self, command: TerminalCommand) -> Result<()> {
        let cwd = self.dired_command_dir();
        self.open_terminal(command, cwd)
    }

    fn open_terminal(&mut self, command: TerminalCommand, cwd: PathBuf) -> Result<()> {
        let id = self.editor.alloc_id();
        let launch = terminal_launch_info(&command);
        let mut buffer = Buffer::terminal(id, launch.title.clone());
        if let MajorMode::Terminal(state) = &mut buffer.major_mode {
            state.shell_name = launch.shell_name;
        }
        let rows = self.viewport_rows.max(1) as u16;
        let cols = self.active_viewport_cols().max(1) as u16;
        let session = TerminalSession::spawn(command, &cwd, rows, cols)?;

        let idx = self.editor.add_buffer(buffer);
        self.terminal_sessions.insert(id, session);
        self.switch_current_buffer(idx, true);
        self.set_active_viewport_top(0);
        self.set_active_viewport_left(0);
        self.ensure_cursor_visible();
        self.status = format!("Opened terminal in {}", cwd.display());
        Ok(())
    }

    fn poll_terminal_sessions(&mut self) {
        let buffer_ids = self.terminal_sessions.keys().copied().collect::<Vec<_>>();
        let mut active_updated = false;
        let mut exited_names = Vec::new();
        for buffer_id in buffer_ids {
            let Some(session) = self.terminal_sessions.get_mut(&buffer_id) else {
                continue;
            };
            if !session.poll() {
                continue;
            }
            let Some(idx) = self.editor.find_buffer_index_by_id(buffer_id) else {
                continue;
            };
            terminal_exited_state(&mut self.editor.buffers[idx], session.exited());
            if self.editor.current().id == buffer_id {
                active_updated = true;
            }
            if session.exited() {
                exited_names.push(self.editor.buffers[idx].name.clone());
            }
        }
        if active_updated {
            self.ensure_cursor_visible();
        }
        if let Some(name) = exited_names.into_iter().last() {
            self.status = format!("Terminal exited: {name}");
        }
    }

    fn terminal_session_for_current_buffer(&mut self) -> Option<&mut TerminalSession> {
        let buffer_id = self.editor.current().id;
        self.terminal_sessions.get_mut(&buffer_id)
    }

    pub(crate) fn terminal_view_for_buffer(&self, buffer_id: usize) -> Option<&TerminalView> {
        self.terminal_sessions.get(&buffer_id).map(TerminalSession::view)
    }

    pub(crate) fn terminal_cursor_for_buffer(&self, buffer_id: usize) -> Option<(usize, usize)> {
        self.terminal_view_for_buffer(buffer_id)
            .map(|view| (view.cursor_row, view.cursor_col))
    }

    pub(crate) fn terminal_line_count_for_buffer(&self, buffer_id: usize) -> Option<usize> {
        self.terminal_view_for_buffer(buffer_id).map(|view| view.line_count)
    }

    fn terminal_requires_confirmation(&self, buffer_id: usize) -> bool {
        self.terminal_sessions
            .get(&buffer_id)
            .map(|session| !session.exited())
            .unwrap_or(false)
    }

    fn open_path_internal(&mut self, path: impl AsRef<Path>, focus_editor: bool) -> Result<()> {
        let path = normalize_path(path.as_ref(), &self.root_dir);
        if path.is_dir() {
            return self.open_dired(path, focus_editor);
        }
        if let Some(existing) = self.editor.find_buffer_by_path(&path) {
            self.switch_current_buffer(existing, true);
            self.clear_selection();
            if self.editor.current().is_text_mode() {
                self.sync_current_lsp_open();
            }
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
        self.switch_current_buffer(idx, true);
        self.clear_selection();
        self.ensure_lsp_for_current_path();
        self.sync_current_lsp_open();
        self.set_active_viewport_top(0);
        self.set_active_viewport_left(0);
        self.status = format!("Opened {}", path.display());
        if focus_editor {
            self.focus = Focus::Editor;
        }
        Ok(())
    }

    fn preview_find_path(&mut self, path: impl AsRef<Path>) -> Result<()> {
        let path = normalize_path(path.as_ref(), &self.root_dir);
        if path.is_dir() {
            return Ok(());
        }
        let current_path = self.editor.current().path.clone();
        if current_path.as_deref() == Some(path.as_path()) {
            return Ok(());
        }
        self.drop_find_preview_buffer();
        if let Some(existing) = self.editor.find_buffer_by_path(&path) {
            self.switch_current_buffer(existing, false);
            self.clear_selection();
            self.ensure_cursor_visible();
            self.status = format!("Previewing {}", path.display());
            return Ok(());
        }

        let id = self.editor.alloc_id();
        let buffer = if path.exists() {
            Buffer::from_path(id, path.clone())?
        } else {
            Buffer::empty_for_path(id, path.clone())
        };

        let idx = self.editor.add_buffer(buffer);
        self.switch_current_buffer(idx, false);
        self.find_preview_buffer_id = Some(id);
        self.clear_selection();
        self.set_active_viewport_top(0);
        self.set_active_viewport_left(0);
        self.status = format!("Previewing {}", path.display());
        Ok(())
    }

    fn drop_find_preview_buffer(&mut self) {
        let Some(id) = self.find_preview_buffer_id.take() else {
            return;
        };
        if self.remove_buffer_with_cleanup(id).is_some() {
            self.normalize_panes_after_buffer_change();
            self.ensure_cursor_visible();
        }
    }

    fn save_current_buffer(&mut self) -> Result<()> {
        if !self.editor.current().is_text_mode() {
            self.status = "Current buffer is not a file buffer".to_string();
            return Ok(());
        }
        self.flush_pending_lsp_changes(true);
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
        self.invalidate_project_search_cache();
        self.lsp.did_save(&path, Some(text));
        self.status = format!("Saved {}", path.display());
        Ok(())
    }

    fn find_file_candidates(&mut self) -> Vec<Candidate> {
        let search_root = self.working_context().search_root;
        self.project_file_paths()
            .iter()
            .take(MAX_CANDIDATES)
            .map(|path| {
                let rel = path.strip_prefix(&search_root).unwrap_or(path);
                Candidate {
                    label: rel.display().to_string(),
                    annotation: "file".to_string(),
                    action: CandidateAction::File(path.clone()),
                }
            })
            .collect()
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

    fn ripgrep_candidates(&mut self) -> Vec<Candidate> {
        let pattern = self.minibuffer.input.trim().to_string();
        let pattern = pattern.as_str();
        if pattern.len() < 2 {
            self.ripgrep_cache_query = None;
            self.ripgrep_cache_results.clear();
            return Vec::new();
        }
        if self.ripgrep_cache_query.as_deref() == Some(pattern) {
            return self.ripgrep_cache_results.clone();
        }
        if let Some(last) = self.ripgrep_last_compute
            && last.elapsed() < Duration::from_millis(RIPGREP_DEBOUNCE_MS)
        {
            return self.ripgrep_cache_results.clone();
        }

        let Ok(regex) = RegexBuilder::new(pattern).case_insensitive(true).build() else {
            return Vec::new();
        };

        let mut out = Vec::new();
        let search_root = self.working_context().search_root;
        for path in self.project_file_paths() {
            let Ok(content) = fs::read_to_string(&path) else {
                continue;
            };
            for (line_idx, line) in content.lines().enumerate() {
                if let Some(mat) = regex.find(line) {
                    let rel = path.strip_prefix(&search_root).unwrap_or(path.as_path());
                    out.push(Candidate {
                        label: format!("{}:{}", rel.display(), line_idx + 1),
                        annotation: line.trim().to_string(),
                        action: CandidateAction::Ripgrep {
                            path: path.clone(),
                            line: line_idx + 1,
                            col: mat.start() + 1,
                        },
                    });
                    if out.len() >= MAX_CANDIDATES {
                        self.ripgrep_cache_query = Some(pattern.to_string());
                        self.ripgrep_cache_results = out.clone();
                        self.ripgrep_last_compute = Some(Instant::now());
                        return out;
                    }
                }
            }
        }
        self.ripgrep_cache_query = Some(pattern.to_string());
        self.ripgrep_cache_results = out.clone();
        self.ripgrep_last_compute = Some(Instant::now());
        out
    }

    fn project_file_paths(&mut self) -> Vec<PathBuf> {
        let search_root = self.working_context().search_root;
        if search_root == self.root_dir
            && let Some(cached) = &self.project_files_cache
        {
            return cached.clone();
        }
        let mut out = Vec::new();
        for result in WalkBuilder::new(&search_root)
            .hidden(false)
            .ignore(true)
            .parents(true)
            .require_git(false)
            .git_ignore(true)
            .git_exclude(true)
            .git_global(true)
            .build()
        {
            let Ok(entry) = result else {
                continue;
            };
            let path = entry.path();
            if !path.is_file() || is_in_git_dir(path) {
                continue;
            }
            out.push(path.to_path_buf());
        }
        if search_root == self.root_dir {
            self.project_files_cache = Some(out.clone());
        }
        out
    }

    pub fn git_branch(&self) -> Option<&str> {
        self.git_branch.as_deref()
    }

    pub fn dired_file_clipboard_indicator(&self) -> Option<String> {
        let mode = self.clipboard.files.mode?;
        let paths = &self.clipboard.files.paths;
        if paths.is_empty() {
            return None;
        }
        let action = match mode {
            FileClipboardMode::Copy => "Copy",
            FileClipboardMode::Cut => "Cut",
        };
        if paths.len() == 1 {
            let path = &paths[0];
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| path.display().to_string());
            Some(format!("{action}: {name}"))
        } else {
            Some(format!("{action}: {} files", paths.len()))
        }
    }

    fn status_info(&mut self, msg: impl Into<String>) {
        self.status = msg.into();
    }

    fn status_warn(&mut self, msg: impl Into<String>) {
        self.status = msg.into();
    }

    fn status_error(&mut self, msg: impl Into<String>) {
        self.status = msg.into();
    }

    fn invalidate_ripgrep_cache(&mut self) {
        self.ripgrep_cache_query = None;
        self.ripgrep_cache_results.clear();
        self.ripgrep_last_compute = None;
    }

    fn invalidate_project_search_cache(&mut self) {
        self.project_files_cache = None;
        self.invalidate_ripgrep_cache();
    }

    fn comment_current_line(&mut self) {
        if !self.editor.current().is_text_mode() {
            self.status = "Current buffer is not a text buffer".to_string();
            return;
        }

        let path = self.editor.current().path.as_deref();
        let (prefix, suffix) = comment_tokens_for_path(path);
        let (line, _) = self.editor.current().line_col();
        let line_start = self.editor.current().text.line_to_char(line);
        let line_end = self.editor.current().text.line_to_char(line + 1);
        let mut insert_at = line_start;
        while insert_at < line_end {
            let ch = self.editor.current().text.char(insert_at);
            if ch == ' ' || ch == '\t' {
                insert_at += 1;
                continue;
            }
            break;
        }

        {
            let buffer = self.editor.current_mut();
            buffer.record_undo_snapshot();
            if !suffix.is_empty() {
                let mut suffix_at = line_end;
                if suffix_at > line_start {
                    let ch = buffer.text.char(suffix_at.saturating_sub(1));
                    if ch == '\n' {
                        suffix_at = suffix_at.saturating_sub(1);
                        if suffix_at > line_start
                            && buffer.text.char(suffix_at.saturating_sub(1)) == '\r'
                        {
                            suffix_at = suffix_at.saturating_sub(1);
                        }
                    }
                }
                buffer.text.insert(suffix_at, suffix);
            }
            buffer.text.insert(insert_at, prefix);
            buffer.cursor = if buffer.cursor >= insert_at {
                buffer.cursor + prefix.chars().count()
            } else {
                buffer.cursor
            };
            buffer.dirty = true;
            buffer.text_revision = buffer.text_revision.saturating_add(1);
            buffer.clear_selection();
        }

        self.on_current_buffer_changed();
        self.ensure_cursor_visible();
        self.status = "Commented current line".to_string();
    }

    fn working_context(&self) -> WorkingContext {
        WorkingContext {
            search_root: self.active_working_dir(),
        }
    }

    fn on_current_buffer_changed(&mut self) {
        self.invalidate_ripgrep_cache();
        if !self.editor.current().is_text_mode() {
            return;
        }
        if self.editor.current().path.is_some() {
            let buffer = self.editor.current_mut();
            buffer.lsp_version += 1;
            self.pending_lsp_change = Some(PendingLspChange {
                buffer_id: buffer.id,
                version: buffer.lsp_version,
                requested_at: Instant::now(),
            });
        }
    }

    fn sync_current_lsp_open(&mut self) {
        if !self.editor.current().is_text_mode() {
            return;
        }
        let Some(path) = self.editor.current().path.clone() else {
            return;
        };
        self.ensure_lsp_for_current_path();
        let text = self.editor.current().text.to_string();
        self.lsp.did_open(&path, language_id_for_path(&path), text);
    }

    fn flush_pending_lsp_changes(&mut self, force: bool) {
        let Some(pending) = self.pending_lsp_change.clone() else {
            return;
        };
        if !force && pending.requested_at.elapsed() < Duration::from_millis(LSP_CHANGE_DEBOUNCE_MS)
        {
            return;
        }

        let Some(buffer_idx) = self.editor.find_buffer_index_by_id(pending.buffer_id) else {
            self.pending_lsp_change = None;
            return;
        };
        let Some(path) = self.editor.buffers[buffer_idx].path.clone() else {
            self.pending_lsp_change = None;
            return;
        };
        let text = self.editor.buffers[buffer_idx].text.to_string();
        self.lsp.did_change(&path, pending.version, text);
        self.pending_lsp_change = None;
    }

    fn sync_all_lsp_documents(&mut self) {
        for buffer in &self.editor.buffers {
            if !buffer.is_text_mode() {
                continue;
            }
            let Some(path) = &buffer.path else {
                continue;
            };
            self.lsp
                .did_open(path, language_id_for_path(path), buffer.text.to_string());
        }
    }

    fn lsp_hover(&mut self) {
        self.flush_pending_lsp_changes(true);
        let Some(path) = self.editor.current().path.clone() else {
            self.status = "Current buffer has no file path".to_string();
            return;
        };
        let (line, col) = self.editor.current().line_col();
        let utf16_col = char_col_to_utf16_col(&self.editor.current().text, line, col);
        match self.lsp.hover(&path, line, utf16_col) {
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
        self.flush_pending_lsp_changes(true);
        let Some(path) = self.editor.current().path.clone() else {
            self.status = "Current buffer has no file path".to_string();
            return;
        };
        let (line, col) = self.editor.current().line_col();
        let utf16_col = char_col_to_utf16_col(&self.editor.current().text, line, col);
        match self.lsp.completion(&path, line, utf16_col) {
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
        let start = line_utf16_col_to_char(&buffer.text, edit.start_line, edit.start_col);
        let end = line_utf16_col_to_char(&buffer.text, edit.end_line, edit.end_col);
        if start <= end && end <= buffer.text.len_chars() {
            buffer.replace_range(start, end, &edit.insert_text);
            self.status = format!("Inserted completion: {}", item.label);
        } else {
            buffer.insert_str(&edit.insert_text);
            self.status = format!("Inserted completion: {}", item.label);
        }
        self.on_current_buffer_changed();
        self.ensure_cursor_visible();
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
        let text = &self.editor.current().text;
        for diag in &mut ordered {
            diag.col = utf16_col_to_char_col(text, diag.line, diag.col);
        }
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
            self.push_mark_current();
            self.editor
                .current_mut()
                .set_cursor_line_col(diag.line, diag.col);
            self.clear_selection();
            self.center_cursor_in_view();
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
        let mut diagnostics = self.lsp.diagnostics_for_path(path);
        let text = &self.editor.current().text;
        for diag in &mut diagnostics {
            diag.col = utf16_col_to_char_col(text, diag.line, diag.col);
        }
        diagnostics
    }

    fn lsp_goto_definition(&mut self) {
        self.flush_pending_lsp_changes(true);
        let Some(path) = self.editor.current().path.clone() else {
            self.status = "Current buffer has no file path".to_string();
            return;
        };
        let (line, col) = self.editor.current().line_col();
        let utf16_col = char_col_to_utf16_col(&self.editor.current().text, line, col);
        match self.lsp.goto_definition(&path, line, utf16_col) {
            Ok(Some(location)) => {
                self.push_mark_current();
                let _ = self.open_path(location.path.clone());
                let char_col =
                    utf16_col_to_char_col(&self.editor.current().text, location.line, location.col);
                self.editor
                    .current_mut()
                    .set_cursor_line_col(location.line, char_col);
                self.clear_selection();
                self.center_cursor_in_view();
                self.status = format!(
                    "Definition: {}:{}:{}",
                    location.path.display(),
                    location.line + 1,
                    char_col + 1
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
        self.editor.current_mut().clear_selection();
    }

    fn request_quit(&mut self) {
        self.quit_unsaved_queue.clear();
        self.pending_confirm = None;
        for buffer in &self.editor.buffers {
            if buffer.dirty || self.terminal_requires_confirmation(buffer.id) {
                self.quit_unsaved_queue.push_back(buffer.id);
            }
        }
        if self.quit_unsaved_queue.is_empty() {
            self.status = "Bye".to_string();
            self.running = false;
            return;
        }
        self.prompt_next_quit_buffer();
    }

    fn prompt_next_quit_buffer(&mut self) {
        while let Some(buffer_id) = self.quit_unsaved_queue.pop_front() {
            let Some(idx) = self.editor.find_buffer_index_by_id(buffer_id) else {
                continue;
            };
            let is_running_terminal = self.terminal_requires_confirmation(buffer_id);
            if !self.editor.buffers[idx].dirty && !is_running_terminal {
                continue;
            }
            self.switch_current_buffer(idx, false);
            self.center_cursor_in_view();
            if is_running_terminal {
                self.pending_confirm = Some(PendingConfirm::QuitTerminal { buffer_id });
                self.focus = Focus::Minibuffer(MinibufferMode::ConfirmQuitTerminal);
                self.minibuffer.prompt = format!(
                    "Close running terminal {} before quitting? (y/c) ",
                    self.editor.buffers[idx].display_name()
                );
                self.minibuffer.input.clear();
                self.minibuffer.candidates.clear();
                self.minibuffer.selected = 0;
                self.status = "Type y to close terminal and quit, c to cancel quit".to_string();
                return;
            }
            self.pending_confirm = Some(PendingConfirm::QuitSave { buffer_id });
            self.focus = Focus::Minibuffer(MinibufferMode::ConfirmQuitSave);
            self.minibuffer.prompt = format!(
                "Save changes to {}? (y/n/c) ",
                self.editor.buffers[idx].display_name()
            );
            self.minibuffer.input.clear();
            self.minibuffer.candidates.clear();
            self.minibuffer.selected = 0;
            self.status =
                "Type y to save, n to discard, a to save all, c to cancel quit".to_string();
            return;
        }
        self.pending_confirm = None;
        self.focus = Focus::Editor;
        self.status = "Bye".to_string();
        self.running = false;
    }

    fn resolve_quit_save_confirmation(&mut self, action: char) {
        let Some(PendingConfirm::QuitSave { buffer_id }) = self.pending_confirm.take() else {
            self.status = "No pending quit confirmation".to_string();
            self.focus = Focus::Editor;
            return;
        };
        let Some(idx) = self.editor.find_buffer_index_by_id(buffer_id) else {
            self.prompt_next_quit_buffer();
            return;
        };
        self.switch_current_buffer(idx, false);
        match action {
            'y' => {
                let _ = self.save_current_buffer();
                if self.editor.current().dirty {
                    self.quit_unsaved_queue.clear();
                    self.focus = Focus::Editor;
                    self.status = "Quit cancelled: could not save current buffer".to_string();
                    return;
                }
                self.prompt_next_quit_buffer();
            }
            'n' => {
                self.prompt_next_quit_buffer();
            }
            'a' => {
                self.save_all_pending_quit_buffers(buffer_id);
            }
            _ => {
                self.quit_unsaved_queue.clear();
                self.focus = Focus::Editor;
                self.status = "Quit cancelled".to_string();
            }
        }
    }

    fn resolve_quit_terminal_confirmation(&mut self, confirm: bool) {
        let Some(PendingConfirm::QuitTerminal { buffer_id }) = self.pending_confirm.take() else {
            self.status = "No pending terminal quit confirmation".to_string();
            self.focus = Focus::Editor;
            return;
        };
        if !confirm {
            self.quit_unsaved_queue.clear();
            self.focus = Focus::Editor;
            self.status = "Quit cancelled".to_string();
            return;
        }
        if self.remove_buffer_with_cleanup(buffer_id).is_some() {
            self.normalize_panes_after_buffer_change();
        }
        self.prompt_next_quit_buffer();
    }

    fn save_all_pending_quit_buffers(&mut self, current_buffer_id: usize) {
        let mut pending = vec![current_buffer_id];
        pending.extend(self.quit_unsaved_queue.iter().copied());
        pending.sort_unstable();
        pending.dedup();

        for id in pending {
            let Some(idx) = self.editor.find_buffer_index_by_id(id) else {
                continue;
            };
            if !self.editor.buffers[idx].dirty {
                continue;
            }
            self.switch_current_buffer(idx, false);
            let _ = self.save_current_buffer();
            if self.editor.current().dirty {
                self.quit_unsaved_queue.clear();
                self.focus = Focus::Editor;
                self.status = "Quit cancelled: could not save all buffers".to_string();
                return;
            }
        }

        self.pending_confirm = None;
        self.prompt_next_quit_buffer();
    }

    fn toggle_tag_current_buffer_close_candidate(&mut self) {
        let selected_buffer_id = self
            .minibuffer
            .candidates
            .get(self.minibuffer.selected)
            .and_then(|candidate| match candidate.action {
                CandidateAction::Buffer(idx) => self.editor.buffers.get(idx).map(|b| b.id),
                _ => None,
            });
        let Some(buffer_id) = selected_buffer_id else {
            return;
        };
        if !self.buffer_close_tagged.insert(buffer_id) {
            self.buffer_close_tagged.remove(&buffer_id);
        }
        self.refresh_candidates(MinibufferMode::BufferClosePicker);
        self.apply_minibuffer_preview(MinibufferMode::BufferClosePicker);
    }

    fn close_tagged_or_selected_buffers(&mut self) {
        let mut to_close = self.tagged_or_selected_buffer_ids();
        to_close.sort_unstable();
        to_close.dedup();
        self.buffer_close_tagged.clear();
        if to_close.is_empty() {
            self.focus = Focus::Editor;
            self.status = "No buffers selected for close".to_string();
            return;
        }
        self.begin_kill_buffer_flow(to_close);
    }

    fn request_force_close_tagged_buffers(&mut self) {
        let mut to_close = self.tagged_or_selected_buffer_ids();
        to_close.sort_unstable();
        to_close.dedup();
        if to_close.is_empty() {
            self.status = "No buffers selected for close".to_string();
            return;
        }

        let dirty_count = to_close
            .iter()
            .filter(|id| {
                self.editor
                    .find_buffer_index_by_id(**id)
                    .map(|idx| self.editor.buffers[idx].dirty)
                    .unwrap_or(false)
            })
            .count();

        self.pending_confirm = Some(PendingConfirm::ForceCloseBuffers {
            ids: to_close.clone(),
        });
        self.focus = Focus::Minibuffer(MinibufferMode::ConfirmForceCloseBuffers);
        self.minibuffer.prompt = if dirty_count > 0 {
            format!(
                "Force close {} buffers ({} unsaved)? (y/n) ",
                to_close.len(),
                dirty_count
            )
        } else {
            format!(
                "Close {} selected buffers? (y/n) ",
                to_close.len()
            )
        };
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status = "Type y to confirm, n to cancel".to_string();
    }

    fn resolve_force_close_confirmation(&mut self, confirm: bool) {
        if !confirm {
            self.focus = Focus::Minibuffer(MinibufferMode::BufferClosePicker);
            self.minibuffer.prompt = "consult-buffer-close ".to_string();
            self.refresh_candidates(MinibufferMode::BufferClosePicker);
            self.status = "Force close cancelled".to_string();
            self.pending_confirm = None;
            return;
        }
        let Some(PendingConfirm::ForceCloseBuffers { ids }) = self.pending_confirm.take() else {
            self.status = "No pending force close confirmation".to_string();
            self.focus = Focus::Editor;
            return;
        };
        let (closed, _) = self.close_buffers_by_ids(&ids, true);
        self.buffer_close_tagged.clear();
        self.focus = Focus::Editor;
        self.status = format!("Force-closed {closed} buffers");
        self.center_cursor_in_view();
    }

    fn tagged_or_selected_buffer_ids(&self) -> Vec<usize> {
        if self.buffer_close_tagged.is_empty() {
            self.minibuffer
                .candidates
                .get(self.minibuffer.selected)
                .and_then(|candidate| match candidate.action {
                    CandidateAction::Buffer(idx) => {
                        self.editor.buffers.get(idx).map(|b| vec![b.id])
                    }
                    _ => None,
                })
                .unwrap_or_default()
        } else {
            self.buffer_close_tagged.iter().copied().collect::<Vec<_>>()
        }
    }

    fn begin_kill_buffer_flow(&mut self, ids: Vec<usize>) {
        self.kill_buffer_queue.clear();
        self.kill_closed_count = 0;
        self.pending_confirm = None;
        self.kill_buffer_queue.extend(ids);
        self.advance_kill_buffer_flow();
    }

    fn advance_kill_buffer_flow(&mut self) {
        while let Some(buffer_id) = self.kill_buffer_queue.pop_front() {
            let Some(idx) = self.editor.find_buffer_index_by_id(buffer_id) else {
                continue;
            };
            if self.editor.buffers[idx].dirty {
                self.switch_current_buffer(idx, false);
                self.center_cursor_in_view();
                self.pending_confirm = Some(PendingConfirm::KillSave { buffer_id });
                self.focus = Focus::Minibuffer(MinibufferMode::ConfirmKillBufferSave);
                self.minibuffer.prompt = format!(
                    "Save changes to {} before killing? (y/n/c) ",
                    self.editor.buffers[idx].display_name()
                );
                self.minibuffer.input.clear();
                self.minibuffer.candidates.clear();
                self.minibuffer.selected = 0;
                self.status =
                    "Type y to save+kill, n to kill without saving, c to cancel".to_string();
                return;
            }
            if self.terminal_requires_confirmation(buffer_id) {
                self.switch_current_buffer(idx, false);
                self.center_cursor_in_view();
                self.pending_confirm = Some(PendingConfirm::KillTerminal { buffer_id });
                self.focus = Focus::Minibuffer(MinibufferMode::ConfirmKillTerminal);
                self.minibuffer.prompt = format!(
                    "Kill running terminal {}? (y/n/c) ",
                    self.editor.buffers[idx].display_name()
                );
                self.minibuffer.input.clear();
                self.minibuffer.candidates.clear();
                self.minibuffer.selected = 0;
                self.status = "Type y to kill terminal, n to skip, c to cancel".to_string();
                return;
            }
            if self.remove_buffer_with_cleanup(buffer_id).is_some() {
                self.kill_closed_count += 1;
                self.normalize_panes_after_buffer_change();
            }
        }
        self.pending_confirm = None;
        self.focus = Focus::Editor;
        self.status = format!("Killed {} buffers", self.kill_closed_count);
        self.kill_closed_count = 0;
    }

    fn resolve_kill_buffer_confirmation(&mut self, action: char) {
        let Some(PendingConfirm::KillSave { buffer_id }) = self.pending_confirm.take() else {
            self.status = "No pending kill confirmation".to_string();
            self.focus = Focus::Editor;
            return;
        };
        let Some(idx) = self.editor.find_buffer_index_by_id(buffer_id) else {
            self.advance_kill_buffer_flow();
            return;
        };
        self.switch_current_buffer(idx, false);
        match action {
            'y' => {
                let _ = self.save_current_buffer();
                if self.editor.current().dirty {
                    self.kill_buffer_queue.clear();
                    self.focus = Focus::Editor;
                    self.status = "Kill cancelled: could not save current buffer".to_string();
                    self.kill_closed_count = 0;
                    return;
                }
                if self.remove_buffer_with_cleanup(buffer_id).is_some() {
                    self.kill_closed_count += 1;
                    self.normalize_panes_after_buffer_change();
                }
                self.advance_kill_buffer_flow();
            }
            'n' => {
                if self.remove_buffer_with_cleanup(buffer_id).is_some() {
                    self.kill_closed_count += 1;
                    self.normalize_panes_after_buffer_change();
                }
                self.advance_kill_buffer_flow();
            }
            _ => {
                self.kill_buffer_queue.clear();
                self.focus = Focus::Editor;
                self.status = format!(
                    "Kill cancelled after closing {} buffers",
                    self.kill_closed_count
                );
                self.kill_closed_count = 0;
            }
        }
    }

    fn resolve_kill_terminal_confirmation(&mut self, action: char) {
        let Some(PendingConfirm::KillTerminal { buffer_id }) = self.pending_confirm.take() else {
            self.status = "No pending terminal kill confirmation".to_string();
            self.focus = Focus::Editor;
            return;
        };
        match action {
            'y' => {
                if self.remove_buffer_with_cleanup(buffer_id).is_some() {
                    self.kill_closed_count += 1;
                    self.normalize_panes_after_buffer_change();
                }
                self.advance_kill_buffer_flow();
            }
            'n' => {
                self.advance_kill_buffer_flow();
            }
            _ => {
                self.kill_buffer_queue.clear();
                self.focus = Focus::Editor;
                self.status = format!(
                    "Kill cancelled after closing {} buffers",
                    self.kill_closed_count
                );
                self.kill_closed_count = 0;
            }
        }
    }

    fn close_buffers_by_ids(&mut self, ids: &[usize], allow_dirty: bool) -> (usize, usize) {
        let mut closed = 0usize;
        let mut skipped_dirty = 0usize;
        for id in ids {
            let Some(idx) = self.editor.find_buffer_index_by_id(*id) else {
                continue;
            };
            if !allow_dirty && self.editor.buffers[idx].dirty {
                skipped_dirty += 1;
                continue;
            }
            if self.remove_buffer_with_cleanup(*id).is_some() {
                closed += 1;
                self.normalize_panes_after_buffer_change();
            }
        }
        (closed, skipped_dirty)
    }

    fn remove_buffer_with_cleanup(&mut self, id: usize) -> Option<Buffer> {
        if self
            .pending_lsp_change
            .as_ref()
            .map(|pending| pending.buffer_id == id)
            .unwrap_or(false)
        {
            self.pending_lsp_change = None;
        }
        self.terminal_sessions.remove(&id);
        let removed = self.editor.remove_buffer_by_id(id)?;
        if let MajorMode::Text = removed.major_mode
            && let Some(path) = removed.path.as_ref()
        {
            self.lsp.did_close(path);
        }
        Some(removed)
    }

    fn insert_newline(&mut self) {
        self.delete_selection_if_any();
        let use_smart_indent =
            current_path_uses_smart_indent(self.editor.current().path.as_deref());
        let preferred_indent_unit =
            current_path_preferred_indent_unit(self.editor.current().path.as_deref());
        let use_markdown_lists = current_path_is_markdown(self.editor.current().path.as_deref());
        self.editor.current_mut().insert_newline_with_smart_indent(
            use_smart_indent,
            preferred_indent_unit,
            use_markdown_lists,
        );
        self.on_current_buffer_changed();
        self.ensure_cursor_visible();
    }

    fn expand_region(&mut self) {
        let Some((start, end)) = self.editor.current().expand_region_next() else {
            self.status = "No larger region".to_string();
            return;
        };
        self.editor.current_mut().set_primary_selection(start, end);
        self.ensure_cursor_visible();
        self.status = format!("Expanded region to {} chars", end.saturating_sub(start));
    }

    fn expand_region_semantic(&mut self, target: SemanticExpandTarget) {
        let extension = self
            .editor
            .current()
            .path
            .as_ref()
            .and_then(|path| path.extension())
            .and_then(|ext| ext.to_str());
        let cursor = self.editor.current().cursor;
        let kind = match target {
            SemanticExpandTarget::Function => crate::syntax::SemanticRegionKind::Function,
            SemanticExpandTarget::Argument => crate::syntax::SemanticRegionKind::Argument,
            SemanticExpandTarget::Class => crate::syntax::SemanticRegionKind::Class,
        };
        let Some((start, end)) = self
            .syntax
            .semantic_region(self.editor.current(), extension, cursor, kind)
        else {
            self.status = match target {
                SemanticExpandTarget::Function => {
                    "No treesitter function region at cursor".to_string()
                }
                SemanticExpandTarget::Argument => {
                    "No treesitter argument region at cursor".to_string()
                }
                SemanticExpandTarget::Class => {
                    "No treesitter class region at cursor".to_string()
                }
            };
            return;
        };
        self.editor.current_mut().set_primary_selection(start, end);
        self.ensure_cursor_visible();
        self.status = match target {
            SemanticExpandTarget::Function => "Expanded region to function".to_string(),
            SemanticExpandTarget::Argument => "Expanded region to argument".to_string(),
            SemanticExpandTarget::Class => "Expanded region to class".to_string(),
        };
    }

    fn open_query_replace_search_prompt(&mut self) {
        if !self.editor.current().is_text_mode() {
            self.status = "Query replace works in text buffers only".to_string();
            return;
        }
        self.pending_query_replace = None;
        self.focus = Focus::Minibuffer(MinibufferMode::QueryReplaceSearch);
        self.minibuffer.prompt = "query-replace search ".to_string();
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status = "Type the text to replace".to_string();
    }

    fn open_query_replace_replace_prompt(&mut self, search: String) {
        self.pending_query_replace = Some(PendingQueryReplace {
            search,
            replace: String::new(),
            matches: Vec::new(),
        });
        self.focus = Focus::Minibuffer(MinibufferMode::QueryReplaceReplace);
        self.minibuffer.prompt = "query-replace with ".to_string();
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status = "Type replacement text".to_string();
    }

    fn open_query_replace_confirm_prompt(&mut self) {
        let Some(pending) = &mut self.pending_query_replace else {
            self.status = "No pending query replace".to_string();
            self.focus = Focus::Editor;
            return;
        };
        pending.matches = find_literal_matches(self.editor.current(), &pending.search);
        let count = pending.matches.len();
        self.focus = Focus::Minibuffer(MinibufferMode::QueryReplaceConfirm);
        self.minibuffer.prompt = format!("Replace {count} matches? (y/n) ");
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status = format!("Found {count} matches");
    }

    fn resolve_query_replace_confirm(&mut self, confirm: bool) {
        let Some(pending) = self.pending_query_replace.take() else {
            self.status = "No pending query replace".to_string();
            self.focus = Focus::Editor;
            return;
        };
        if !confirm {
            self.status = "Query replace cancelled".to_string();
            self.focus = Focus::Editor;
            return;
        }
        if pending.matches.is_empty() {
            self.status = "No matches to replace".to_string();
            self.focus = Focus::Editor;
            return;
        }
        let buffer = self.editor.current_mut();
        for (start, end) in pending.matches.iter().rev().copied() {
            buffer.replace_range(start, end, &pending.replace);
        }
        self.on_current_buffer_changed();
        self.ensure_cursor_visible();
        self.status = format!("Replaced {} matches", pending.matches.len());
        self.focus = Focus::Editor;
    }

    pub fn selection_ranges(&self) -> Vec<(usize, usize)> {
        self.editor.current().selection_ranges()
    }

    fn delete_selection_if_any(&mut self) -> bool {
        self.editor.current_mut().delete_selections()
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

    fn open_create_file_confirm(&mut self, input: String) {
        let path = normalize_path(Path::new(&input), &self.root_dir);
        self.pending_confirm = Some(PendingConfirm::CreateFile(path.clone()));
        self.focus = Focus::Minibuffer(MinibufferMode::ConfirmCreateFile);
        self.minibuffer.prompt = format!("Create {}? (y/n) ", path.display());
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status = "Type y to create or n to cancel".to_string();
    }

    fn resolve_create_file_confirmation(&mut self, create: bool) {
        let path = match self.pending_confirm.take() {
            Some(PendingConfirm::CreateFile(path)) => Some(path),
            _ => None,
        };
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

    fn new_note_command(&mut self) {
        let Some(notes_dir) = crate::app::agenda::notes_directory() else {
            self.status = "Home directory is not available".to_string();
            return;
        };
        self.pending_new_note = Some(PendingNewNote {
            path: notes_dir.join(crate::app::agenda::note_filename_with_title(None)),
            title: None,
            created_at: crate::app::agenda::current_note_created_at(),
        });
        self.focus = Focus::Minibuffer(MinibufferMode::NewNoteTitle);
        self.minibuffer.prompt = "new-note title (optional) ".to_string();
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status = "Type an optional note title and press Enter".to_string();
    }

    fn resolve_new_note_title_submit(&mut self) {
        let Some(pending) = &mut self.pending_new_note else {
            self.status = "No pending note path".to_string();
            self.focus = Focus::Editor;
            return;
        };
        let title = self.minibuffer.input.trim();
        pending.title = (!title.is_empty()).then(|| title.to_string());
        if let Some(notes_dir) = crate::app::agenda::notes_directory() {
            pending.path =
                notes_dir.join(crate::app::agenda::note_filename_with_title(pending.title.as_deref()));
        }
        self.pending_confirm = Some(PendingConfirm::CreateNote(pending.path.clone()));
        self.focus = Focus::Minibuffer(MinibufferMode::ConfirmCreateNote);
        self.minibuffer.prompt = format!("Create new note {}? (y/n) ", pending.path.display());
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status = "Type y to create or n to cancel".to_string();
    }

    fn resolve_create_note_confirmation(&mut self, create: bool) {
        let Some(PendingConfirm::CreateNote(path)) = self.pending_confirm.take() else {
            self.status = "No pending note path".to_string();
            self.focus = Focus::Editor;
            return;
        };
        if !create {
            self.status = "Note creation cancelled".to_string();
            self.focus = Focus::Editor;
            return;
        }
        let existed_before = path.exists();
        if let Some(parent) = path.parent()
            && let Err(err) = self.fs.create_dir_all(parent)
        {
            self.status = format!("Failed to create {}: {err}", parent.display());
            self.focus = Focus::Editor;
            return;
        }
        if !path.exists()
            && let Err(err) = self.fs.create_file(&path)
        {
            self.status = format!("Failed to create {}: {err}", path.display());
            self.focus = Focus::Editor;
            return;
        }
        if let Some(pending) = self.pending_new_note.take()
            && !existed_before
        {
            let template =
                crate::app::agenda::new_note_template(pending.title.as_deref(), &pending.created_at);
            if self.editor.find_buffer_by_path(&path).is_none()
                && let Err(err) = fs::write(&path, template)
            {
                self.status = format!("Failed to initialize {}: {err}", path.display());
                self.focus = Focus::Editor;
                return;
            }
        }
        let _ = self.open_path(path);
    }

    fn copy_selection(&mut self) {
        let ranges = self.selection_ranges();
        if ranges.is_empty() {
            self.status = "No selection to copy".to_string();
            return;
        }
        self.clipboard.text.text = ranges
            .into_iter()
            .map(|(start, end)| self.editor.current().text_range(start, end))
            .collect::<Vec<_>>()
            .join("\n");
        self.status = format!("Copied {} chars", self.clipboard.text.text.chars().count());
    }

    fn cut_selection(&mut self) {
        let ranges = self.selection_ranges();
        if ranges.is_empty() {
            self.status = "No selection to cut".to_string();
            return;
        }
        self.clipboard.text.text = ranges
            .into_iter()
            .map(|(start, end)| self.editor.current().text_range(start, end))
            .collect::<Vec<_>>()
            .join("\n");
        self.editor.current_mut().delete_selections();
        self.on_current_buffer_changed();
        self.ensure_cursor_visible();
        self.status = format!("Cut {} chars", self.clipboard.text.text.chars().count());
    }

    fn paste_clipboard(&mut self) {
        if self.clipboard.text.text.is_empty() {
            self.status = "Clipboard is empty".to_string();
            return;
        }
        self.delete_selection_if_any();
        let clip = self.clipboard.text.text.clone();
        self.editor.current_mut().insert_str(&clip);
        self.on_current_buffer_changed();
        self.ensure_cursor_visible();
        self.status = format!("Pasted {} chars", clip.chars().count());
    }

    fn undo_edit(&mut self) {
        if self.editor.current_mut().undo() {
            self.on_current_buffer_changed();
            self.ensure_cursor_visible();
            self.status = "Undo".to_string();
        } else {
            self.status = "Nothing to undo".to_string();
        }
    }

    fn redo_edit(&mut self) {
        if self.editor.current_mut().redo() {
            self.on_current_buffer_changed();
            self.ensure_cursor_visible();
            self.status = "Redo".to_string();
        } else {
            self.status = "Nothing to redo".to_string();
        }
    }

    fn preferred_lsp_command_for_path(path: &Path) -> Option<&'static str> {
        match path.extension().and_then(|ext| ext.to_str()) {
            Some("rs") => Some("rust-analyzer"),
            Some("py") => Some("pylsp"),
            Some("md") | Some("markdown") => Some("markdown-oxide"),
            _ => None,
        }
    }

    fn ensure_lsp_for_current_path(&mut self) {
        if !self.editor.current().is_text_mode() {
            return;
        }
        let Some(path) = self.editor.current().path.as_deref() else {
            return;
        };
        let Some(cmd) = Self::preferred_lsp_command_for_path(path) else {
            return;
        };
        if self.lsp.current_command() != Some(cmd) {
            match self.lsp.start(cmd.to_string(), &self.root_dir) {
                Ok(msg) => {
                    self.status = msg;
                }
                Err(err) => {
                    self.status = err;
                }
            }
        }
    }

    fn apply_regex_multi_cursor(&mut self, pattern: &str) {
        let Some((start, end)) = self.editor.current().primary_selection_range() else {
            self.status = "Select a region first".to_string();
            return;
        };
        let Ok(regex) = RegexBuilder::new(pattern).build() else {
            self.status = "Invalid regex".to_string();
            return;
        };
        let segment = self.editor.current().text_range(start, end);
        let mut positions = Vec::new();
        for mat in regex.find_iter(&segment) {
            let rel = segment[..mat.start()].chars().count();
            positions.push(start + rel);
        }
        if positions.is_empty() {
            self.status = "No regex matches in selection".to_string();
            return;
        }
        let primary = positions[0];
        let secondary = positions.into_iter().skip(1).collect();
        self.editor.current_mut().set_cursors(primary, secondary);
        self.ensure_cursor_visible();
        self.status = format!(
            "Added {} cursors from regex",
            1 + self.editor.current().secondary_cursors().len()
        );
    }

    fn apply_line_multi_cursor(&mut self) {
        let Some(count) = self.editor.current_mut().set_cursors_for_selected_lines() else {
            self.status = "Select a region first".to_string();
            return;
        };
        self.ensure_cursor_visible();
        self.status = format!("Added {count} cursors from selection lines");
    }

    fn move_to_char_forward(&mut self, ch: char) {
        let moved = self.editor.current_mut().move_to_char_forward(ch);
        self.ensure_cursor_visible();
        self.status = if moved {
            format!("Moved forward to '{ch}'")
        } else {
            format!("No forward '{ch}' match")
        };
    }

    fn move_to_char_backward(&mut self, ch: char) {
        let moved = self.editor.current_mut().move_to_char_backward(ch);
        self.ensure_cursor_visible();
        self.status = if moved {
            format!("Moved backward to '{ch}'")
        } else {
            format!("No backward '{ch}' match")
        };
    }
}

fn screen_col_for_buffer(buffer: &Buffer, line: usize, char_col: usize) -> usize {
    let line = line.min(buffer.line_count().saturating_sub(1));
    let start = buffer.text.line_to_char(line);
    let end = buffer.text.line_to_char(line + 1);
    let stop = (start + char_col).min(end);
    let mut out = 0usize;
    for idx in start..stop {
        let ch = buffer.text.char(idx);
        if ch == '\n' || ch == '\r' {
            break;
        }
        out += display_width(ch, out);
    }
    out
}

fn display_width(ch: char, current_col: usize) -> usize {
    const TAB_WIDTH: usize = 4;
    if ch == '\t' {
        let step = TAB_WIDTH - (current_col % TAB_WIDTH);
        return step.max(1);
    }
    UnicodeWidthChar::width(ch).unwrap_or(0)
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

fn is_in_git_dir(path: &Path) -> bool {
    path.components()
        .any(|component| component.as_os_str() == ".git")
}

fn current_path_uses_smart_indent(path: Option<&Path>) -> bool {
    let Some(path) = path else {
        return false;
    };
    let Some(ext) = path.extension().and_then(|ext| ext.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "rs" | "py"
            | "js"
            | "mjs"
            | "cjs"
            | "jsx"
            | "ts"
            | "tsx"
            | "java"
            | "c"
            | "h"
            | "cc"
            | "cpp"
            | "cxx"
            | "hpp"
            | "go"
            | "rb"
            | "php"
            | "swift"
            | "kt"
            | "kts"
            | "scala"
            | "cs"
            | "lua"
            | "sh"
            | "bash"
            | "zsh"
            | "css"
            | "scss"
            | "sass"
            | "html"
            | "xml"
            | "json"
            | "jsonc"
            | "yaml"
            | "yml"
            | "toml"
    )
}

fn current_path_is_markdown(path: Option<&Path>) -> bool {
    let Some(path) = path else {
        return false;
    };
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some("md") | Some("markdown")
    )
}

fn current_path_preferred_indent_unit(path: Option<&Path>) -> Option<&'static str> {
    let ext = path
        .and_then(|p| p.extension())
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase());
    match ext.as_deref() {
        Some("py") => Some("\t"),
        _ => None,
    }
}

fn comment_tokens_for_path(path: Option<&Path>) -> (&'static str, &'static str) {
    let ext = path
        .and_then(|p| p.extension())
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase());
    match ext.as_deref() {
        Some(
            "rs" | "js" | "jsx" | "ts" | "tsx" | "c" | "cc" | "cpp" | "cxx" | "h" | "hpp" | "java"
            | "go" | "swift" | "kt" | "kts" | "scala" | "php",
        ) => ("// ", ""),
        Some("html" | "htm" | "xhtml" | "xml" | "svg") => ("<!-- ", " -->"),
        Some("css" | "scss" | "sass") => ("/* ", " */"),
        Some("sql" | "lua" | "hs") => ("-- ", ""),
        Some("tex" | "cls" | "sty") => ("% ", ""),
        _ => ("# ", ""),
    }
}

fn find_literal_matches(buffer: &Buffer, needle: &str) -> Vec<(usize, usize)> {
    if needle.is_empty() {
        return Vec::new();
    }
    let haystack = buffer.text.to_string();
    let mut out = Vec::new();
    let mut byte_start = 0usize;
    while let Some(rel) = haystack[byte_start..].find(needle) {
        let start_byte = byte_start + rel;
        let end_byte = start_byte + needle.len();
        let start = haystack[..start_byte].chars().count();
        let end = haystack[..end_byte].chars().count();
        out.push((start, end));
        byte_start = end_byte;
    }
    out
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

#[cfg(test)]
mod tests;
