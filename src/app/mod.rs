use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::{self, Stdout};
use std::path::{Path, PathBuf};
use std::process::{Command as ProcessCommand, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SendError, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::editor::{Buffer, EditorState, GitTarget, MajorMode};
use crate::lsp::{CompletionItemData, DiagnosticItem, InlayHintItem, LspManager};
use crate::syntax::SyntaxEngine;
use crate::text_metrics::char_col_to_screen_col;
use crate::theme::{THEMES, Theme, default_theme, find_theme};
use anyhow::Result;
#[cfg(feature = "terminal-frontend")]
use crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyEvent, KeyEventKind, KeyModifiers,
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
#[cfg(feature = "terminal-frontend")]
use crossterm::execute;
#[cfg(feature = "terminal-frontend")]
use crossterm::terminal::{
    DisableLineWrap, EnableLineWrap, EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode,
    enable_raw_mode, supports_keyboard_enhancement,
};
use ignore::WalkBuilder;
#[cfg(feature = "terminal-frontend")]
use ratatui::layout::Rect;
#[cfg(feature = "terminal-frontend")]
use ratatui::{
    Terminal,
    backend::{Backend, CrosstermBackend},
};
use regex::RegexBuilder;
use ropey::Rope;

pub(crate) mod agenda;
mod commands;
mod consult_line;
pub(crate) mod dired;
mod editor_input;
mod frontend_clipboard;
mod frontend_controller;
pub(crate) mod git_gutter;
pub(crate) mod git_status;
pub mod git_workflow;
mod helpers;
pub(crate) mod keybindings;
mod lsp_requests;
mod minibuffer;
mod panes;
mod previews;
mod regex_preview;
mod region;
mod system_clipboard;
mod terminal;

use self::agenda::{
    CalendarPopupState, PendingAgendaAction, PendingAgendaCapture, PendingAgendaEdit,
};
use self::commands::run as run_command;
use self::dired::{DiredCrumb, FileSystem, PendingInput, RealFileSystem};
pub use self::git_gutter::{GutterMark, GutterMarks};
use self::git_status::{
    checkout_branch_repo as git_checkout_branch_repo,
    checkout_previous_branch_repo as git_checkout_previous_branch_repo,
    commit_repo as git_commit_repo,
    create_branch_and_checkout_repo as git_create_branch_and_checkout_repo,
    current_row as current_git_status_row, delete_branch_repo as git_delete_branch_repo,
    diff_for_target as git_diff_for_target, discard_hunk as git_discard_hunk,
    discard_path as git_discard_path, has_http_remote as git_has_http_remote,
    merge_branch_repo as git_merge_branch_repo, open_status_buffer,
    pull_current_branch_repo as git_pull_current_branch_repo,
    pull_current_branch_with_http_auth as git_pull_current_branch_with_http_auth,
    push_current_branch_repo as git_push_current_branch_repo,
    push_current_branch_with_http_auth as git_push_current_branch_with_http_auth,
    render_rows as render_git_status_rows, stage_hunk as git_stage_hunk,
    stage_path as git_stage_path, status_snapshot_with_sections,
    target_for_row as git_target_for_row, unstage_hunk as git_unstage_hunk,
    unstage_path as git_unstage_path,
};
use self::helpers::{
    char_col_to_utf16_col, detect_git_branch, generate_hints, language_id_for_path,
    line_utf16_col_to_char, normalize_path, utf16_col_to_char_col,
};
use self::minibuffer::MinibufferController;
use self::panes::PaneState;
pub use self::panes::SplitOrientation;
use self::terminal::{
    TerminalCommand, TerminalSession, TerminalView, terminal_exited_state, terminal_launch_info,
};
pub use self::terminal::{TerminalMouseEvent, TerminalMouseTracking, VisibleCell};

const POLL_MS: u64 = 16;
/// Upper bound on events applied between draws, so a flood of input cannot
/// starve rendering entirely.
const MAX_EVENTS_PER_FRAME: usize = 64;
const IDLE_TERMINAL_POLL_MS: u64 = 48;
const RECENT_TERMINAL_ACTIVITY_MS: u64 = 250;
const MAX_CANDIDATES: usize = 200;
const JUMP_ALPHABET: &str = "123456789";
const LSP_CHANGE_DEBOUNCE_MS: u64 = 200;
const GIT_GUTTER_DEBOUNCE_MS: u64 = 300;
const TERMINAL_SCROLLBACK_HINT: &str =
    "Terminal scrollback: arrows/PgUp/PgDn/Home/End move, v select, c copy, Esc/q live input";
const INLINE_HINT_DEBOUNCE_MS: u64 = 200;
/// Extra lines fetched above and below the viewport so scrolling within a screen
/// or two does not re-request inlay hints.
const INLINE_HINT_RANGE_MARGIN: usize = 200;
const TERMINAL_GLOBAL_BYTE_BUDGET: usize = 64 * 1024;
const TERMINAL_SESSION_QUANTUM: usize = 16 * 1024;

fn fair_terminal_allowances(pending: &[usize], total: usize, quantum: usize) -> Vec<usize> {
    let mut remaining = total;
    pending
        .iter()
        .map(|queued| {
            let allowance = (*queued).min(quantum).min(remaining);
            remaining -= allowance;
            allowance
        })
        .collect()
}

#[derive(Debug)]
pub(crate) enum AppEvent {
    Input(crate::keys::KeyPress),
    /// Verbatim terminal bracketed-paste text. Paste must bypass key dispatch:
    /// typed `(` auto-pairs its closer, but pasted text is inserted as-is.
    PasteText(String),
    Resize(u16, u16),
    TerminalWake,
    LspWake,
    RegexPreviewWake,
    RegionExpanded(Box<region::Reply>),
    #[cfg_attr(test, allow(dead_code))]
    GitStatusReady {
        generation: u64,
        result: std::result::Result<git_status::GitStatusSnapshot, String>,
    },
    #[cfg_attr(test, allow(dead_code))]
    GitRemoteReady {
        generation: u64,
        operation: GitRemoteOperation,
        result: std::result::Result<String, String>,
    },
    #[cfg_attr(test, allow(dead_code))]
    GitRemoteProbeReady {
        generation: u64,
        repo_root: PathBuf,
        operation: GitRemoteOperation,
        result: std::result::Result<bool, String>,
    },
    #[cfg_attr(test, allow(dead_code))]
    GitPreviewReady {
        generation: u64,
        origin_buffer_id: usize,
        repo_root: PathBuf,
        target: GitTarget,
        result: std::result::Result<(String, String), String>,
    },
    #[cfg_attr(test, allow(dead_code))]
    GitSectionReady {
        generation: u64,
        buffer_id: usize,
        title: String,
        result: std::result::Result<Vec<crate::editor::GitStatusRow>, String>,
    },
    #[cfg_attr(test, allow(dead_code))]
    GitLogReady {
        generation: u64,
        buffer_id: usize,
        query: String,
        result: std::result::Result<Vec<crate::editor::GitStatusRow>, String>,
    },
    #[cfg_attr(test, allow(dead_code))]
    GitHunkReady {
        generation: u64,
        buffer_id: usize,
        success_status: String,
        result: std::result::Result<(String, String), String>,
    },
    #[cfg_attr(test, allow(dead_code))]
    GitFileWorkflowReady {
        generation: u64,
        buffer_id: usize,
        revision: u64,
        repo_root: PathBuf,
        replacement: Option<String>,
        result: std::result::Result<String, String>,
    },
    #[cfg_attr(test, allow(dead_code))]
    GitBlameReady {
        generation: u64,
        origin_buffer_id: usize,
        repo_root: PathBuf,
        source_path: PathBuf,
        result: std::result::Result<Vec<git_workflow::BlameLine>, String>,
    },
    #[cfg_attr(test, allow(dead_code))]
    GitOperationReady {
        generation: u64,
        repo_root: PathBuf,
        result: std::result::Result<String, String>,
    },
    #[cfg_attr(test, allow(dead_code))]
    GitBranchesReady {
        generation: u64,
        repo_root: PathBuf,
        result: std::result::Result<Vec<git_status::BranchEntry>, String>,
    },
    #[cfg_attr(test, allow(dead_code))]
    ProjectSearchReady {
        generation: u64,
        query: String,
        root: PathBuf,
        outcome: ProjectSearchOutcome,
    },
    #[cfg_attr(test, allow(dead_code))]
    ProjectFilesReady {
        generation: u64,
        requested_root: PathBuf,
        root: PathBuf,
        files: Vec<PathBuf>,
    },
    #[cfg_attr(test, allow(dead_code))]
    DiredDirectoryReady {
        generation: u64,
        buffer_id: usize,
        cwd: PathBuf,
        selected: Option<PathBuf>,
        marked_paths: Vec<PathBuf>,
        result: std::result::Result<Vec<crate::editor::DiredEntry>, String>,
    },
    #[cfg_attr(test, allow(dead_code))]
    DiredOperationReady {
        generation: u64,
        cwd: PathBuf,
        selected: Option<PathBuf>,
        result: std::result::Result<String, String>,
    },
    #[cfg_attr(test, allow(dead_code))]
    DiredPreviewReady {
        generation: u64,
        key: previews::DiredPreviewKey,
        text: String,
    },
    #[cfg_attr(test, allow(dead_code))]
    FindPreviewReady {
        request: previews::FindPreviewRequest,
        result: std::result::Result<Buffer, String>,
    },
    #[cfg_attr(test, allow(dead_code))]
    ConsultLineReady {
        request: consult_line::LineRequest,
        candidates: Vec<Candidate>,
    },
    #[cfg_attr(test, allow(dead_code))]
    FileOpenReady {
        generation: u64,
        buffer_id: usize,
        origin_buffer_id: usize,
        path: PathBuf,
        result: std::result::Result<Buffer, String>,
    },
    #[cfg_attr(test, allow(dead_code))]
    GitGutterReady {
        generation: u64,
        buffer_id: usize,
        revision: u64,
        repo_root: Option<PathBuf>,
        marks: Option<git_gutter::GutterMarks>,
    },
}

/// Event sender that also wakes frontends which can subscribe to notifications.
#[derive(Clone)]
pub(crate) struct AppEventSender {
    events: Sender<AppEvent>,
    wake: SyncSender<()>,
}

impl AppEventSender {
    pub(crate) fn with_wake(events: Sender<AppEvent>, wake: SyncSender<()>) -> Self {
        Self { events, wake }
    }

    pub(crate) fn send(&self, event: AppEvent) -> Result<(), SendError<AppEvent>> {
        self.events.send(event)?;
        let _ = self.wake.try_send(());
        Ok(())
    }
}

/// Result of one background project-search pass: the walked file list (so the
/// UI thread can refresh its cache) plus the matching candidates.
#[derive(Debug)]
pub(crate) struct ProjectSearchOutcome {
    files: Vec<PathBuf>,
    results: Vec<Candidate>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Editor,
    Minibuffer(MinibufferMode),
    Calendar(MinibufferMode),
}

/// Terminal scrollback navigation. While this is active for the focused
/// terminal buffer, keys are handled by the editor instead of being forwarded
/// to the PTY, so navigation never reaches the running program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TerminalScrollbackState {
    buffer_id: usize,
    cursor_line: usize,
    anchor_line: Option<usize>,
}

impl TerminalScrollbackState {
    /// Inclusive line range currently highlighted.
    fn selection(&self) -> (usize, usize) {
        match self.anchor_line {
            Some(anchor) => (anchor.min(self.cursor_line), anchor.max(self.cursor_line)),
            None => (self.cursor_line, self.cursor_line),
        }
    }
}

/// Cached git gutter markers for one buffer, keyed by the buffer revision the
/// diff was produced from so stale results can be discarded.
#[derive(Clone, Debug)]
struct GitGutterEntry {
    path: PathBuf,
    revision: u64,
    repo_root: Option<PathBuf>,
    marks: Option<git_gutter::GutterMarks>,
}

#[derive(Clone)]
struct GitStatusRefreshRequest {
    path: PathBuf,
    opening: bool,
    origin_buffer_id: usize,
    origin_focus: Focus,
    success_status: Option<String>,
    expanded_sections: HashSet<String>,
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
    ConfirmGitOperation,
    ConfirmGitStageAll,
    ConfirmDiredDelete,
    ConfirmDiredArchive,
    ConfirmDiredExtract,
    Ripgrep,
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
    GitCommitMessage,
    GitStashMessage,
    GitBranchName,
    GitBranchCheckout,
    GitLogSearch,
    GitStashBranchName,
    GitHttpUsername,
    GitHttpPassword,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GitRemoteOperation {
    Push,
    Pull,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GitHunkOperation {
    Stage,
    Unstage,
    Discard,
}

impl GitRemoteOperation {
    fn label(self) -> &'static str {
        match self {
            Self::Push => "Push",
            Self::Pull => "Pull",
        }
    }
}

#[derive(Clone, Debug)]
struct PendingGitHttpAuth {
    repo_root: PathBuf,
    operation: GitRemoteOperation,
    username: String,
}

#[derive(Clone, Debug)]
struct PendingGitStashBranch {
    repo_root: PathBuf,
    index: usize,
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
    GitStatus,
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
    FindFileAtPoint,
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
    CommentCurrentLine,
    ExpandRegion,
    ExpandRegionFunction,
    ExpandRegionArgument,
    ExpandRegionClass,
    QueryReplace,
    DuplicateLine,
    DeleteLine,
    MoveLineUp,
    MoveLineDown,
    IndentRegion,
    DedentRegion,
    CommentRegion,
    GitGutter,
    GitGutterNextHunk,
    GitGutterPrevHunk,
    GitGutterStageHunk,
    GitGutterUnstageHunk,
    GitGutterRevertHunk,
    GitConflictNext,
    GitConflictAcceptOurs,
    GitConflictAcceptTheirs,
    GitConflictAcceptCurrent,
    GitConflictMarkResolved,
    GitBlame,
    GitBlameNextCommit,
    GitBlamePrevCommit,
    GitBlameVisitCommit,
    GitBlameQuit,
    TerminalScrollback,
    TerminalCopyScreen,
    ShowKeybinds,
    Keybindings,
    CopyToSystemClipboard,
    PasteFromSystemClipboard,
    Quit,
}

#[derive(Clone, Copy, Debug)]
pub struct CommandSpec {
    pub id: CommandId,
    pub name: &'static str,
    pub annotation: &'static str,
}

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
    GitBranchCheckout {
        repo_root: PathBuf,
        name: String,
    },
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
    pub cursor: usize,
    candidate_chosen: bool,
}

impl MinibufferState {
    fn new() -> Self {
        Self {
            prompt: String::new(),
            input: String::new(),
            candidates: Vec::new(),
            selected: 0,
            cursor: 0,
            candidate_chosen: false,
        }
    }

    fn len_chars(&self) -> usize {
        self.input.chars().count()
    }

    fn clamp_cursor(&mut self) {
        self.cursor = self.cursor.min(self.len_chars());
    }

    pub(crate) fn set_cursor_to_end(&mut self) {
        self.cursor = self.len_chars();
    }

    pub(crate) fn set_input(&mut self, input: String) {
        self.candidate_chosen = false;
        self.input = input;
        self.set_cursor_to_end();
    }

    fn move_cursor_left(&mut self) {
        self.clamp_cursor();
        self.cursor = self.cursor.saturating_sub(1);
    }

    fn move_cursor_right(&mut self) {
        self.clamp_cursor();
        if self.cursor < self.len_chars() {
            self.cursor += 1;
        }
    }

    fn move_cursor_word_left(&mut self) {
        self.clamp_cursor();
        let chars: Vec<char> = self.input.chars().collect();
        let mut idx = self.cursor.saturating_sub(1);
        while idx > 0 && !is_minibuffer_word_char(chars[idx]) {
            idx -= 1;
        }
        while idx > 0 && is_minibuffer_word_char(chars[idx - 1]) {
            idx -= 1;
        }
        self.cursor = idx;
    }

    fn move_cursor_word_right(&mut self) {
        self.clamp_cursor();
        let chars: Vec<char> = self.input.chars().collect();
        let mut idx = self.cursor;
        if idx < chars.len() && is_minibuffer_word_char(chars[idx]) {
            while idx < chars.len() && is_minibuffer_word_char(chars[idx]) {
                idx += 1;
            }
        }
        while idx < chars.len() && !is_minibuffer_word_char(chars[idx]) {
            idx += 1;
        }
        self.cursor = idx;
    }

    pub(crate) fn cursor_byte_index(&self) -> usize {
        self.input
            .char_indices()
            .nth(self.cursor)
            .map(|(idx, _)| idx)
            .unwrap_or(self.input.len())
    }

    fn insert_char(&mut self, ch: char) {
        self.candidate_chosen = false;
        self.clamp_cursor();
        let byte_idx = self.cursor_byte_index();
        self.input.insert(byte_idx, ch);
        self.cursor += 1;
    }

    /// Inserts pasted text at the cursor as one verbatim block.
    fn insert_str_at_cursor(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.candidate_chosen = false;
        self.clamp_cursor();
        let byte_idx = self.cursor_byte_index();
        self.input.insert_str(byte_idx, text);
        self.cursor += text.chars().count();
    }

    fn backspace(&mut self) {
        self.clamp_cursor();
        if self.cursor == 0 {
            return;
        }
        let start = self
            .input
            .char_indices()
            .nth(self.cursor - 1)
            .map(|(idx, _)| idx)
            .unwrap_or(0);
        let end = self.cursor_byte_index();
        self.input.drain(start..end);
        self.cursor -= 1;
    }
}

fn is_minibuffer_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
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
    segments: Option<Vec<String>>,
}

impl TextClipboardState {
    fn set_plain(&mut self, text: String) {
        self.text = text;
        self.segments = None;
    }

    fn set_segments(&mut self, segments: Vec<String>) {
        self.text = segments.join("\n");
        self.segments = (segments.len() > 1).then_some(segments);
    }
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
    GitDestructive(GitDestructiveConfirmation),
    GitStageAll { repo_root: PathBuf },
    QuitSave { buffer_id: usize },
    QuitTerminal { buffer_id: usize },
    KillSave { buffer_id: usize },
    KillTerminal { buffer_id: usize },
    ForceCloseBuffers { ids: Vec<usize> },
}

#[derive(Clone, Debug)]
struct GitDestructiveConfirmation {
    repo_root: PathBuf,
    /// Branch name, or an explicit detached/unborn description of `HEAD`.
    branch: String,
    affected: GitAffectedPaths,
    /// Identity of the stash a stash operation names, when it could be read.
    stash: Option<GitStashIdentity>,
    risk: String,
    action: GitDestructiveAction,
}

/// Paths an operation would touch. Failing to read them is reported instead of
/// being flattened into an empty list, which would read as "nothing at risk".
#[derive(Clone, Debug)]
enum GitAffectedPaths {
    Known(Vec<PathBuf>),
    Unavailable(String),
}

impl From<Vec<PathBuf>> for GitAffectedPaths {
    fn from(paths: Vec<PathBuf>) -> Self {
        Self::Known(paths)
    }
}

/// A stash named by its reflog index alone is ambiguous: the index shifts when
/// any stash is pushed or dropped. The object id and message pin it down.
#[derive(Clone, Debug)]
struct GitStashIdentity {
    index: usize,
    name: String,
    object_id: String,
    base_commit: String,
}

#[derive(Clone, Debug)]
enum GitDestructiveAction {
    DiscardPath(PathBuf),
    DiscardHunk {
        target: GitTarget,
        line: usize,
    },
    RevertFileHunk {
        buffer_id: usize,
        revision: u64,
        path: PathBuf,
        line: usize,
    },
    DeleteBranch(String),
    CheckoutBranch(String),
    CheckoutPrevious,
    CreateBranchAndCheckout(String),
    StashPush {
        message: String,
    },
    ApplyStash(usize),
    PopStash(usize),
    DropStash(usize),
    BranchFromStash {
        index: usize,
        name: String,
    },
    Amend {
        message: String,
    },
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
struct PendingGitCommit {
    repo_root: PathBuf,
    amend: bool,
}

#[derive(Clone, Debug)]
struct PendingGitStash {
    repo_root: PathBuf,
}

#[derive(Clone, Debug)]
struct PendingGitBranchCreate {
    repo_root: PathBuf,
}

#[derive(Clone, Debug)]
struct CompletionPopupState {
    items: Vec<CompletionItemData>,
    selected: usize,
}

/// A completion request that has been sent but not yet answered. Recorded so the
/// reply can be matched to the cursor position it was asked about and dropped if
/// the buffer moved on in the meantime.
#[derive(Clone, Debug)]
struct PendingCompletion {
    request_id: i64,
    buffer_id: usize,
    text_revision: u64,
    line: usize,
    col: usize,
    /// Whether the request came from an explicit `lsp-complete` invocation, which
    /// should report "no candidates" rather than silently doing nothing.
    explicit: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct InlineLspState {
    path: Option<PathBuf>,
    text_revision: u64,
    diagnostics: Vec<DiagnosticItem>,
    /// Snapshot of `LspManager::diagnostics_revision` that `diagnostics` reflects,
    /// so the list is only rebuilt when the server actually publishes something.
    diagnostics_revision: u64,
    inlay_hints: Vec<InlayHintItem>,
    /// Line range the current hints cover, and the buffer revision they describe.
    hint_range: Option<(usize, usize)>,
    hint_revision: u64,
    last_hint_request: Option<Instant>,
    pending_hint_request_id: Option<i64>,
    pending_hint_path: Option<PathBuf>,
    pending_hint_revision: u64,
    pending_hint_range: Option<(usize, usize)>,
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

trait ExternalLauncher {
    fn open(&self, program: &str, path: &Path) -> io::Result<()>;
}

#[derive(Default)]
struct ProcessExternalLauncher;

impl ExternalLauncher for ProcessExternalLauncher {
    fn open(&self, program: &str, path: &Path) -> io::Result<()> {
        ProcessCommand::new(program)
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
    }
}

trait SystemClipboard {
    fn write_text(&self, text: &str) -> io::Result<()>;
    fn read_text(&self) -> io::Result<String>;
    fn shutdown(&self) {}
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
    shutdown_complete: bool,
    clipboard: ClipboardState,
    pub root_dir: PathBuf,
    dired_show_dotfiles: bool,
    dired_show_details: bool,
    dired_sort_mode: DiredSortMode,
    dired_history: Vec<DiredCrumb>,
    git_branch: Option<String>,
    pub lsp: LspManager,
    viewport_rows: usize,
    pending_cursor_center: bool,
    pending_input: PendingInput,
    split_orientation: Option<SplitOrientation>,
    primary_pane: PaneState,
    secondary_pane: Option<PaneState>,
    active_pane: usize,
    macro_recording: bool,
    macro_replaying: bool,
    recorded_macro: Vec<crate::keys::KeyPress>,
    preview_origin: Option<(usize, usize)>,
    theme_preview_origin: Option<&'static str>,
    find_preview_buffer_id: Option<usize>,
    previews: previews::PreviewState,
    consult_line: consult_line::LineState,
    regex_preview: regex_preview::PreviewState,
    region: region::RegionState,
    pending_confirm: Option<PendingConfirm>,
    pending_dired: Option<PendingDiredAction>,
    pending_agenda: Option<PendingAgendaState>,
    pending_new_note: Option<PendingNewNote>,
    pending_query_replace: Option<PendingQueryReplace>,
    pending_git_commit: Option<PendingGitCommit>,
    pending_git_stash: Option<PendingGitStash>,
    pending_git_branch_create: Option<PendingGitBranchCreate>,
    pending_git_stash_branch: Option<PendingGitStashBranch>,
    pending_git_http_auth: Option<PendingGitHttpAuth>,
    pub(crate) calendar_popup: Option<CalendarPopupState>,
    dired_filter_query: Option<String>,
    dired_filter_preview_origin: Option<Option<String>>,
    previous_buffer_id: Option<usize>,
    quit_unsaved_queue: VecDeque<usize>,
    kill_buffer_queue: VecDeque<usize>,
    kill_closed_count: usize,
    buffer_close_tagged: HashSet<usize>,
    project_files_cache: Option<Vec<PathBuf>>,
    project_find_generation: u64,
    project_find_inflight: Option<PathBuf>,
    project_find_cache: Option<(PathBuf, Vec<PathBuf>)>,
    repository_root_cache: HashMap<PathBuf, Option<PathBuf>>,
    dired_load_generation: u64,
    dired_operation_generation: u64,
    frontend_async_file_loading: bool,
    file_open_generation: u64,
    pending_file_open_paths: HashMap<PathBuf, u64>,
    ripgrep_cache_query: Option<String>,
    ripgrep_cache_results: Vec<Candidate>,
    project_search_generation: u64,
    project_search_inflight: Option<String>,
    project_search_pending: Option<String>,
    pending_lsp_change: Option<PendingLspChange>,
    completion_popup: Option<CompletionPopupState>,
    pending_completion: Option<PendingCompletion>,
    pending_lsp_navigation: Option<lsp_requests::PendingNavigation>,
    pending_definition_target: Option<lsp_requests::DefinitionTarget>,
    lsp_input_epoch: u64,
    inline_lsp: InlineLspState,
    terminal_sessions: HashMap<usize, TerminalSession>,
    terminal_poll_cursor: usize,
    last_terminal_activity: Option<Instant>,
    terminal_scrollback: Option<TerminalScrollbackState>,
    git_status_generation: u64,
    git_status_loading: bool,
    git_status_request: Option<GitStatusRefreshRequest>,
    queued_git_status_request: Option<GitStatusRefreshRequest>,
    git_preview_generation: u64,
    git_section_generation: u64,
    git_log_generation: u64,
    git_hunk_generation: u64,
    git_file_workflow_generation: u64,
    git_blame_generation: u64,
    git_remote_generation: u64,
    git_operation_generation: u64,
    git_branches_generation: u64,
    git_branch_candidates_cache: Vec<Candidate>,
    git_gutter_enabled: bool,
    git_gutter_generation: u64,
    git_gutter_entries: HashMap<usize, GitGutterEntry>,
    git_gutter_inflight: HashMap<usize, u64>,
    git_gutter_last_request: Option<Instant>,
    app_event_tx: AppEventSender,
    app_event_rx: Receiver<AppEvent>,
    frontend_wake_rx: Arc<Mutex<Receiver<()>>>,
    pending_resize: Option<(u16, u16)>,
    fs: Box<dyn FileSystem>,
    external_launcher: Box<dyn ExternalLauncher>,
    system_clipboard: Box<dyn SystemClipboard>,
    frontend_clipboard: Option<std::cell::RefCell<frontend_clipboard::ClipboardState>>,
    frontend_manages_file_previews: bool,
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
        let (event_tx, app_event_rx) = mpsc::channel();
        let (wake_tx, wake_rx) = mpsc::sync_channel(1);
        let app_event_tx = AppEventSender::with_wake(event_tx, wake_tx);
        let mut lsp = LspManager::default();
        let lsp_events = app_event_tx.clone();
        lsp.set_wake(move || {
            let _ = lsp_events.send(AppEvent::LspWake);
        });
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
            shutdown_complete: false,
            clipboard: ClipboardState::default(),
            root_dir,
            dired_show_dotfiles: false,
            dired_show_details: false,
            dired_sort_mode: DiredSortMode::ModifiedDesc,
            dired_history: Vec::new(),
            git_branch,
            lsp,
            viewport_rows: 1,
            pending_cursor_center: false,
            pending_input: PendingInput::None,
            split_orientation: None,
            primary_pane: PaneState {
                buffer_id: initial_buffer_id,
                viewport_top: 0,
                viewport_left: 0,
                // Zero means "no frame has measured this pane yet"; readers
                // clamp to a usable minimum and terminals fall back to the
                // default pty geometry instead of a placeholder size.
                viewport_rows: 0,
                viewport_cols: 0,
            },
            secondary_pane: None,
            active_pane: 0,
            macro_recording: false,
            macro_replaying: false,
            recorded_macro: Vec::new(),
            preview_origin: None,
            theme_preview_origin: None,
            find_preview_buffer_id: None,
            previews: previews::PreviewState::default(),
            consult_line: consult_line::LineState::default(),
            pending_confirm: None,
            pending_dired: None,
            pending_agenda: None,
            pending_new_note: None,
            pending_query_replace: None,
            regex_preview: regex_preview::PreviewState::default(),
            region: region::RegionState::default(),
            pending_git_commit: None,
            pending_git_stash: None,
            pending_git_branch_create: None,
            pending_git_stash_branch: None,
            pending_git_http_auth: None,
            calendar_popup: None,
            dired_filter_query: None,
            dired_filter_preview_origin: None,
            previous_buffer_id: None,
            quit_unsaved_queue: VecDeque::new(),
            kill_buffer_queue: VecDeque::new(),
            kill_closed_count: 0,
            buffer_close_tagged: HashSet::new(),
            project_files_cache: None,
            project_find_generation: 0,
            project_find_inflight: None,
            project_find_cache: None,
            repository_root_cache: HashMap::new(),
            dired_load_generation: 0,
            dired_operation_generation: 0,
            frontend_async_file_loading: false,
            file_open_generation: 0,
            pending_file_open_paths: HashMap::new(),
            ripgrep_cache_query: None,
            ripgrep_cache_results: Vec::new(),
            project_search_generation: 0,
            project_search_inflight: None,
            project_search_pending: None,
            pending_lsp_change: None,
            completion_popup: None,
            pending_completion: None,
            pending_lsp_navigation: None,
            pending_definition_target: None,
            lsp_input_epoch: 0,
            inline_lsp: InlineLspState::default(),
            terminal_sessions: HashMap::new(),
            terminal_poll_cursor: 0,
            last_terminal_activity: None,
            terminal_scrollback: None,
            git_status_generation: 0,
            git_status_loading: false,
            git_status_request: None,
            queued_git_status_request: None,
            git_preview_generation: 0,
            git_section_generation: 0,
            git_log_generation: 0,
            git_hunk_generation: 0,
            git_file_workflow_generation: 0,
            git_blame_generation: 0,
            git_remote_generation: 0,
            git_operation_generation: 0,
            git_branches_generation: 0,
            git_branch_candidates_cache: Vec::new(),
            git_gutter_enabled: true,
            git_gutter_generation: 0,
            git_gutter_entries: HashMap::new(),
            git_gutter_inflight: HashMap::new(),
            git_gutter_last_request: None,
            app_event_tx,
            app_event_rx,
            frontend_wake_rx: Arc::new(Mutex::new(wake_rx)),
            pending_resize: None,
            fs: Box::new(RealFileSystem),
            external_launcher: Box::new(ProcessExternalLauncher),
            system_clipboard: Box::new(system_clipboard::DesktopSystemClipboard::default()),
            frontend_clipboard: None,
            frontend_manages_file_previews: false,
        };
        if let Some(path) = initial_path {
            app.open_path(path)?;
        }
        Ok(app)
    }

    #[cfg(feature = "terminal-frontend")]
    pub fn run(&mut self) -> Result<()> {
        let mut terminal = setup_terminal()?;
        spawn_input_reader(self.app_event_tx.clone());
        let result = self.run_loop(&mut terminal.terminal);
        let restore = restore_terminal(terminal);
        result.and(restore)
    }

    #[cfg(feature = "terminal-frontend")]
    fn run_loop(&mut self, terminal: &mut Terminal<CrosstermBackend<Stdout>>) -> Result<()> {
        let mut needs_redraw = true;
        let mut pending_event = None;
        while self.running {
            needs_redraw |= self
                .service_step_with_event(pending_event.take())
                .needs_redraw;
            if let Some((width, height)) = self.pending_resize.take() {
                force_terminal_resize(terminal, width, height)?;
                needs_redraw = true;
            }
            if needs_redraw {
                // Painting uses the hardware cursor to reach changed cells. Keep
                // those transient positions invisible until draw restores it.
                terminal.hide_cursor()?;
                terminal.draw(|frame| crate::ui::draw(frame, self))?;
                needs_redraw = false;
            }
            match self
                .app_event_rx
                .recv_timeout(Duration::from_millis(self.event_poll_ms()))
            {
                Ok(event) => pending_event = Some(event),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {}
            }
        }
        Ok(())
    }

    /// Advance shared services without terminal setup, drawing, or waiting.
    /// Call again by `poll_after`, or earlier when frontend input arrives.
    pub fn service_step(&mut self) -> crate::frontend::ServiceUpdate {
        self.service_step_with_event(None)
    }

    /// A stable receiver for GUI subscriptions. Worker event delivery signals
    /// this channel after queueing the corresponding application event.
    pub fn frontend_wake_receiver(&self) -> Arc<Mutex<Receiver<()>>> {
        Arc::clone(&self.frontend_wake_rx)
    }

    fn service_step_with_event(
        &mut self,
        first: Option<AppEvent>,
    ) -> crate::frontend::ServiceUpdate {
        if self.shutdown_complete {
            return crate::frontend::ServiceUpdate {
                needs_redraw: false,
                poll_after: Duration::from_millis(self.event_poll_ms()),
                running: false,
            };
        }
        let consumed = usize::from(first.is_some());
        let mut needs_redraw = first
            .map(|event| self.apply_app_event(event))
            .unwrap_or(false);
        for _ in consumed..MAX_EVENTS_PER_FRAME {
            if !self.running {
                break;
            }
            match self.app_event_rx.try_recv() {
                Ok(event) => needs_redraw |= self.apply_app_event(event),
                Err(_) => break,
            }
        }
        if !self.running {
            self.finalize_shutdown();
            return crate::frontend::ServiceUpdate {
                needs_redraw,
                poll_after: Duration::from_millis(self.event_poll_ms()),
                running: false,
            };
        }
        let terminal_changed = self.poll_terminal_sessions();
        let previews_changed = self.service_previews(Instant::now());
        let consult_line_changed = self.service_consult_line();
        let regex_changed = self.service_regex_preview();
        self.flush_pending_lsp_changes(false);
        let lsp_changed = self.lsp.poll();
        if let Some(status) = self.lsp.take_status_update() {
            self.status = status;
        }
        let navigation_changed = self.poll_lsp_navigation();
        let inline_changed = if self.editor.current().is_text_mode()
            || self.inline_lsp.pending_hint_request_id.is_some()
            || !self.inline_lsp.diagnostics.is_empty()
            || !self.inline_lsp.inlay_hints.is_empty()
        {
            self.refresh_inline_lsp_state(false)
        } else {
            false
        };
        let completion_changed = self.poll_pending_completion();
        let highlight_changed = self.syntax.poll_results();
        self.refresh_git_gutter();
        needs_redraw |= terminal_changed
            || previews_changed
            || consult_line_changed
            || regex_changed
            || lsp_changed
            || inline_changed
            || completion_changed
            || navigation_changed
            || highlight_changed;
        crate::frontend::ServiceUpdate {
            needs_redraw,
            poll_after: Duration::from_millis(self.event_poll_ms()),
            running: self.running,
        }
    }

    /// Release frontend-independent process/thread resources after quit has been
    /// confirmed. `Drop` calls this as a fallback for abnormal frontend exits.
    fn finalize_shutdown(&mut self) {
        if self.shutdown_complete {
            return;
        }
        self.shutdown_complete = true;
        self.running = false;
        self.shutdown_frontend_clipboard();
        self.system_clipboard.shutdown();
        self.cancel_preview_loads();
        self.consult_line.shutdown();
        self.regex_preview.shutdown();
        self.region.shutdown();
        self.pending_lsp_change = None;
        self.pending_completion = None;
        self.pending_lsp_navigation = None;
        self.pending_definition_target = None;
        self.project_search_inflight = None;
        self.project_search_pending = None;
        self.git_status_loading = false;
        self.git_status_request = None;
        self.queued_git_status_request = None;
        self.git_gutter_inflight.clear();
        for session in self.terminal_sessions.values_mut() {
            session.shutdown();
        }
        self.terminal_sessions.clear();
        self.terminal_scrollback = None;
        self.lsp.shutdown();
        self.syntax.shutdown();
        while self.app_event_rx.try_recv().is_ok() {}
    }

    /// Returns whether the event changed anything the user can see.
    fn apply_app_event(&mut self, event: AppEvent) -> bool {
        match event {
            AppEvent::Input(key) => {
                self.handle_key(key);
                true
            }
            AppEvent::PasteText(text) => {
                self.insert_pasted_text(text);
                true
            }
            AppEvent::Resize(width, height) => {
                if width == 0 || height == 0 {
                    return false;
                }
                // Only the final dimensions in a queued resize burst survive.
                self.pending_resize = Some((width, height));
                self.invalidate_pane_geometry();
                true
            }
            AppEvent::GitStatusReady { generation, result } => {
                self.apply_git_status_result(generation, result);
                true
            }
            AppEvent::GitRemoteReady {
                generation,
                operation,
                result,
            } => {
                self.apply_git_remote_result(generation, operation, result);
                true
            }
            AppEvent::GitRemoteProbeReady {
                generation,
                repo_root,
                operation,
                result,
            } => self.apply_git_remote_probe_result(generation, repo_root, operation, result),
            AppEvent::GitPreviewReady {
                generation,
                origin_buffer_id,
                repo_root,
                target,
                result,
            } => self.apply_git_preview_result(
                generation,
                origin_buffer_id,
                repo_root,
                target,
                result,
            ),
            AppEvent::GitSectionReady {
                generation,
                buffer_id,
                title,
                result,
            } => self.apply_git_section_result(generation, buffer_id, title, result),
            AppEvent::GitLogReady {
                generation,
                buffer_id,
                query,
                result,
            } => self.apply_git_log_result(generation, buffer_id, query, result),
            AppEvent::GitHunkReady {
                generation,
                buffer_id,
                success_status,
                result,
            } => self.apply_git_hunk_result(generation, buffer_id, success_status, result),
            AppEvent::GitFileWorkflowReady {
                generation,
                buffer_id,
                revision,
                repo_root,
                replacement,
                result,
            } => self.apply_git_file_workflow_result(
                generation,
                buffer_id,
                revision,
                repo_root,
                replacement,
                result,
            ),
            AppEvent::GitBlameReady {
                generation,
                origin_buffer_id,
                repo_root,
                source_path,
                result,
            } => self.apply_git_blame_result(
                generation,
                origin_buffer_id,
                repo_root,
                source_path,
                result,
            ),
            AppEvent::GitOperationReady {
                generation,
                repo_root,
                result,
            } => self.apply_git_operation_result(generation, repo_root, result),
            AppEvent::GitBranchesReady {
                generation,
                repo_root,
                result,
            } => self.apply_git_branches_result(generation, repo_root, result),
            AppEvent::ProjectSearchReady {
                generation,
                query,
                root,
                outcome,
            } => {
                self.apply_project_search_result(generation, query, root, outcome);
                true
            }
            AppEvent::ProjectFilesReady {
                generation,
                requested_root,
                root,
                files,
            } => self.apply_project_files_result(generation, requested_root, root, files),
            AppEvent::DiredDirectoryReady {
                generation,
                buffer_id,
                cwd,
                selected,
                marked_paths,
                result,
            } => self.apply_dired_directory_result(
                generation,
                buffer_id,
                cwd,
                selected,
                marked_paths,
                result,
            ),
            AppEvent::DiredOperationReady {
                generation,
                cwd,
                selected,
                result,
            } => self.apply_dired_operation_result(generation, cwd, selected, result),
            AppEvent::DiredPreviewReady {
                generation,
                key,
                text,
            } => self.apply_dired_preview_result(generation, key, text),
            AppEvent::FindPreviewReady { request, result } => {
                self.apply_find_preview_result(request, result)
            }
            AppEvent::ConsultLineReady {
                request,
                candidates,
            } => self.apply_consult_line_result(request, candidates),
            AppEvent::FileOpenReady {
                generation,
                buffer_id,
                origin_buffer_id,
                path,
                result,
            } => self.apply_file_open_result(generation, buffer_id, origin_buffer_id, path, result),
            AppEvent::GitGutterReady {
                generation,
                buffer_id,
                revision,
                repo_root,
                marks,
            } => self.apply_git_gutter_result(generation, buffer_id, revision, repo_root, marks),
            AppEvent::TerminalWake | AppEvent::LspWake | AppEvent::RegexPreviewWake => false,
            AppEvent::RegionExpanded(reply) => self.apply_region_expansion(*reply),
        }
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
                | PendingInput::GitCommitPopup
                | PendingInput::GitBranchPopup
                | PendingInput::GitRemotePopup
        )
    }

    pub fn leader_popup_title(&self) -> &'static str {
        match self.pending_input {
            PendingInput::LeaderExpand => "Leader x",
            PendingInput::LeaderHelp | PendingInput::ShowKeybinds => {
                match &self.editor.current().major_mode {
                    MajorMode::Text => "Text Keybinds",
                    MajorMode::Dired(_) => "Dired Keybinds",
                    MajorMode::Agenda(_) => "Agenda Keybinds",
                    MajorMode::Terminal(_) => "Terminal Keybinds",
                    MajorMode::GitStatus(_) => "Git Status Keybinds",
                    MajorMode::GitDiff(_) => "Git Diff Keybinds",
                    MajorMode::GitBlame(_) => "Git Blame Keybinds",
                    MajorMode::Keybindings(_) => "Keybindings Manual",
                }
            }
            PendingInput::GitCommitPopup => "Git Commit",
            PendingInput::GitBranchPopup => "Git Branch",
            PendingInput::GitRemotePopup => "Git Remote",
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
        if matches!(self.pending_input, PendingInput::GitCommitPopup) {
            return vec![
                "c            commit staged changes",
                "a            amend HEAD from current commit row",
                "z            stash tracked changes",
                "Esc          cancel",
            ];
        }
        if matches!(self.pending_input, PendingInput::GitBranchPopup) {
            return vec![
                "b            checkout branch from minibuffer",
                "n            create branch from HEAD and checkout",
                "m            merge selected branch into current",
                "p            checkout previous branch",
                "k            delete selected branch",
                "Esc          cancel",
            ];
        }
        if matches!(self.pending_input, PendingInput::GitRemotePopup) {
            return vec![
                "p            push current branch to upstream",
                "l            pull current branch from upstream",
                "Esc          cancel",
            ];
        }
        if matches!(self.pending_input, PendingInput::Leader) {
            return vec![
                "?            leader help",
                "%            select whole buffer",
                "a / k        agenda / capture",
                "n / N        new-note / lines",
                "C-A-n        file at point",
                "c / C-c      find-file / buffers",
                "r            ripgrep",
                "C-v          query-replace",
                "l            goto-line",
                "x            expand-region submenu",
                "h / v        split h / v",
                "arrows       move split focus",
                "q / Esc      quit / cancel",
            ];
        }
        let mut entries = vec![
            "C-q          quit",
            "M-x / F4     commands",
            "F5 / F8      close split / buffers",
            "F6 / F7      git status / terminal",
            "F1           keybinding manual",
            "C-A-c        leader",
            "?            mode help",
        ];
        if self.editor.current().is_text_mode() {
            entries.extend([
                "s / S        regex-cursor / line-cursors",
                "C-z          definition",
                "C-A-Left     prev word end",
                "C-A-Right    next word end",
                "C-S-d/C-S-k  duplicate / delete line",
                "A-S-Up/Down  move line up / down",
                "Tab / S-Tab  indent / dedent region",
                "C-A-z        comment / uncomment region",
                "Home         text-start",
                "PgUp/PgDn    top / end",
            ]);
        } else if self.editor.current().is_dired_mode() {
            entries.extend([
                "Enter/←/→    open / parent",
                "Backspace    back through history",
                "↑/↓/Pg/Home  navigate entries",
                "c / C        copy name / path",
                "C-c/x/v      copy / cut / paste files",
                "a / r / D    add / rename / delete",
                "f / s        filter / sort",
                "z / Z        zip / tar.gz",
                "g            dired goto",
                ". / t        dotfiles / details",
                "Space        mark entry",
                "Preview      right-side preview",
            ]);
        } else if self.editor.current().is_agenda_mode() {
            entries.extend([
                "Enter        open source task",
                "t            toggle done",
                "d/c/e/l      due/category/edit/link",
                "a            capture task",
                "g            refresh agenda",
                "v            weekly / global view",
                "[ / ] / .    previous / next / this week",
            ]);
        } else if self.editor.current().is_git_status_mode() {
            entries.extend([
                "Enter        open file / diff / checkout branch",
                "?            mode help",
                "Tab / S-Tab  toggle section / cycle visibility",
                "g / n / p    refresh / next section / prev section",
                "s / u / k    stage|stage all / unstage|apply / discard",
                "c / A / z    commit / amend HEAD / stash|pop",
                "x / B / /    drop stash / stash branch / search log",
                "C / b / P    commit / branch / remote popup",
                "branch popup  checkout list / create / merge / previous / delete",
                "d            preview diff",
            ]);
        } else if self.editor.current().is_git_diff_mode() {
            entries.extend([
                "?            mode help",
                "n / p        next / previous hunk",
                "s / u / k    stage / unstage / discard hunk",
                "g            refresh diff",
                "q            return to status",
            ]);
        } else if self.editor.current().is_git_blame_mode() {
            entries.extend([
                "n / p        next / previous commit",
                "Enter        show commit",
                "q            return to source",
            ]);
        } else if self.editor.current().is_keybindings_mode() {
            entries.extend([
                "↑/↓/Pg/Home  scroll the manual",
                "n / p        next / previous section",
                "q            close the manual",
                "F1           reopen from any buffer",
            ]);
        } else if self.editor.current().is_terminal_mode() {
            entries.extend([
                "F7           new terminal",
                "C-S-v        paste clipboard",
                "C-S-Up       enter scrollback",
                "C-S-c        copy selection / screen",
                "scrollback   arrows/PgUp/PgDn/Home/End, v select, c copy, Esc/q live",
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
        matches!(self.focus, Focus::Minibuffer(mode) if Self::mode_has_completions(mode))
    }

    pub fn is_macro_recording(&self) -> bool {
        self.macro_recording
    }

    pub fn line_number_mode(&self) -> LineNumberMode {
        self.line_number_mode
    }

    pub fn completion_popup(&self) -> Option<&[CompletionItemData]> {
        self.completion_popup
            .as_ref()
            .map(|popup| popup.items.as_slice())
    }

    pub fn completion_popup_selected(&self) -> usize {
        self.completion_popup
            .as_ref()
            .map(|popup| popup.selected)
            .unwrap_or(0)
    }

    pub fn completion_popup_is_visible(&self) -> bool {
        self.completion_popup.is_some()
    }

    pub fn current_inline_diagnostics(&self) -> &[DiagnosticItem] {
        &self.inline_lsp.diagnostics
    }

    pub fn current_inline_inlay_hints(&self) -> &[InlayHintItem] {
        &self.inline_lsp.inlay_hints
    }

    fn mode_has_completions(mode: MinibufferMode) -> bool {
        matches!(
            mode,
            MinibufferMode::Command
                | MinibufferMode::BufferPicker
                | MinibufferMode::BufferClosePicker
                | MinibufferMode::GotoLine
                | MinibufferMode::MarkPicker
                | MinibufferMode::ThemePicker
                | MinibufferMode::FindFile
                | MinibufferMode::Ripgrep
                | MinibufferMode::GitBranchCheckout
                | MinibufferMode::DiredFilter
                | MinibufferMode::AgendaCaptureCategory
                | MinibufferMode::AgendaCapturePriority
                | MinibufferMode::AgendaEditCategory
        )
    }

    fn mode_uses_preview(mode: MinibufferMode) -> bool {
        matches!(
            mode,
            MinibufferMode::BufferPicker
                | MinibufferMode::BufferClosePicker
                | MinibufferMode::GotoLine
                | MinibufferMode::MarkPicker
                | MinibufferMode::ThemePicker
                | MinibufferMode::FindFile
        )
    }

    fn mode_uses_virtual_selection(mode: MinibufferMode) -> bool {
        matches!(mode, MinibufferMode::FindFile)
    }

    fn refresh_minibuffer_state(&mut self, mode: MinibufferMode) {
        self.refresh_candidates(mode);
        if Self::mode_uses_preview(mode) {
            self.apply_minibuffer_preview(mode);
        }
    }

    fn clamp_minibuffer_selection(&mut self, mode: MinibufferMode) {
        if Self::mode_uses_virtual_selection(mode) {
            let max_idx = self.minibuffer.candidates.len();
            self.minibuffer.selected = self.minibuffer.selected.min(max_idx);
        } else {
            self.minibuffer.selected = self
                .minibuffer
                .selected
                .min(self.minibuffer.candidates.len().saturating_sub(1));
        }
    }

    fn selected_minibuffer_candidate_action(
        &self,
        mode: MinibufferMode,
    ) -> Option<CandidateAction> {
        if Self::mode_uses_virtual_selection(mode) {
            self.find_file_selected_candidate_action()
        } else {
            self.minibuffer
                .candidates
                .get(self.minibuffer.selected)
                .map(|candidate| candidate.action.clone())
        }
    }

    fn selected_minibuffer_completion_text(&self, mode: MinibufferMode) -> Option<String> {
        if Self::mode_uses_virtual_selection(mode) {
            self.minibuffer
                .selected
                .checked_sub(1)
                .and_then(|idx| self.minibuffer.candidates.get(idx))
                .map(|candidate| candidate.label.clone())
        } else {
            self.minibuffer
                .candidates
                .get(self.minibuffer.selected)
                .map(|candidate| candidate.label.clone())
        }
    }

    fn move_minibuffer_selection_down(&mut self, mode: MinibufferMode) {
        let upper_bound = if Self::mode_uses_virtual_selection(mode) {
            self.find_file_virtual_count()
        } else {
            self.minibuffer.candidates.len()
        };
        if upper_bound == 0 {
            return;
        }
        self.minibuffer.selected = if self.minibuffer.selected + 1 < upper_bound {
            self.minibuffer.selected + 1
        } else {
            // Wrap past the last entry back to the top of the list.
            0
        };
    }

    fn move_minibuffer_selection_up(&mut self, mode: MinibufferMode) {
        let upper_bound = if Self::mode_uses_virtual_selection(mode) {
            self.find_file_virtual_count()
        } else {
            self.minibuffer.candidates.len()
        };
        if upper_bound == 0 {
            return;
        }
        self.minibuffer.selected = if self.minibuffer.selected == 0 {
            // Wrap above the first entry back to the bottom of the list.
            upper_bound - 1
        } else {
            self.minibuffer.selected - 1
        };
    }

    /// Typing re-ranks the candidate list, so the selection returns to the
    /// first entry. Virtual-selection modes reserve index 0 for the typed
    /// input line, so the first candidate lives at index 1.
    fn reset_minibuffer_selection_to_top(&mut self, mode: MinibufferMode) {
        self.minibuffer.selected =
            if Self::mode_uses_virtual_selection(mode) && !self.minibuffer.candidates.is_empty() {
                1
            } else {
                0
            };
    }

    fn refresh_minibuffer_state_after_input(&mut self, mode: MinibufferMode) {
        self.refresh_candidates(mode);
        self.reset_minibuffer_selection_to_top(mode);
        if Self::mode_uses_preview(mode) {
            self.apply_minibuffer_preview(mode);
        }
    }

    #[cfg(test)]
    pub fn update_viewport_rows(&mut self, rows: usize) {
        self.viewport_rows = rows.max(1);
        self.ensure_cursor_visible();
    }

    fn ensure_cursor_visible(&mut self) {
        if self.terminal_scrollback_is_active() {
            // Scrollback owns the viewport; live output must not scroll it back.
            self.ensure_terminal_scrollback_visible();
            return;
        }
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
            char_col_to_screen_col(self.editor.current(), cursor_line, cursor_col)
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
        // The picker may close (or change height) before the next frame. Repeat
        // centering once the active pane has measured its actual drawable size.
        self.pending_cursor_center = true;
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
        self.consult_line.cancel();
        self.cancel_find_preview_request();
        self.clear_find_preview_cache();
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
        MinibufferController::apply_preview(self, mode);
    }

    fn open_command_prompt(&mut self, prompt: String) {
        self.focus = Focus::Minibuffer(MinibufferMode::Command);
        self.minibuffer.prompt = prompt;
        self.minibuffer.input.clear();
        self.refresh_minibuffer_state(MinibufferMode::Command);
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
        self.refresh_minibuffer_state(MinibufferMode::BufferClosePicker);
    }

    fn open_mark_picker(&mut self) {
        self.start_minibuffer_preview();
        self.focus = Focus::Minibuffer(MinibufferMode::MarkPicker);
        self.minibuffer.prompt = "consult-mark ".to_string();
        self.minibuffer.input.clear();
        self.refresh_minibuffer_state(MinibufferMode::MarkPicker);
    }

    fn open_goto_line_prompt(&mut self) {
        self.consult_line.begin_picker();
        self.start_minibuffer_preview();
        self.focus = Focus::Minibuffer(MinibufferMode::GotoLine);
        self.minibuffer.prompt = "consult-line ".to_string();
        self.minibuffer.input.clear();
        self.refresh_minibuffer_state(MinibufferMode::GotoLine);
    }

    fn open_find_file_picker(&mut self) {
        self.drop_find_preview_buffer();
        self.clear_find_preview_cache();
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
        self.refresh_minibuffer_state(MinibufferMode::ThemePicker);
    }

    fn open_ripgrep_picker(&mut self) {
        self.focus = Focus::Minibuffer(MinibufferMode::Ripgrep);
        self.minibuffer.prompt = "consult-ripgrep ".to_string();
        self.minibuffer.input.clear();
        self.refresh_minibuffer_state(MinibufferMode::Ripgrep);
    }

    fn open_open_file_prompt(&mut self) {
        self.focus = Focus::Minibuffer(MinibufferMode::OpenFile);
        self.minibuffer.prompt = "find-file ".to_string();
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.minibuffer.cursor = 0;
    }

    fn open_file_at_point(&mut self) {
        let Some(path) = self.file_path_at_point() else {
            self.status = "No file path at point".to_string();
            self.focus = Focus::Editor;
            return;
        };
        if let Err(err) = self.open_path(path) {
            self.status = format!("Failed to open file at point: {err}");
        }
    }

    fn open_lsp_start_prompt(&mut self) {
        self.focus = Focus::Minibuffer(MinibufferMode::LspStart);
        self.minibuffer.prompt = "lsp-start ".to_string();
        self.minibuffer.set_input(
            self.editor
                .current()
                .path
                .as_deref()
                .and_then(Self::preferred_lsp_command_for_path)
                .unwrap_or_default()
                .to_string(),
        );
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
    }

    fn open_regex_multi_cursor_prompt(&mut self) {
        self.focus = Focus::Minibuffer(MinibufferMode::RegexMultiCursor);
        self.minibuffer.prompt = "multi-cursor-regex ".to_string();
        self.minibuffer.set_input(String::new());
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status = if self.editor.current().primary_selection_range().is_some() {
            "Type regex and press Enter".to_string()
        } else {
            "Select a region first".to_string()
        };
        self.service_regex_preview();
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

    fn open_git_commit_prompt(&mut self, repo_root: PathBuf, amend: bool, initial_message: String) {
        self.pending_git_commit = Some(PendingGitCommit { repo_root, amend });
        self.focus = Focus::Minibuffer(MinibufferMode::GitCommitMessage);
        self.minibuffer.prompt = if amend {
            "git-commit --amend ".to_string()
        } else {
            "git-commit ".to_string()
        };
        self.minibuffer.set_input(initial_message);
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status = if amend {
            "Edit commit message and press Enter to amend HEAD".to_string()
        } else {
            "Type commit message and press Enter".to_string()
        };
    }

    fn open_git_stash_prompt(&mut self, repo_root: PathBuf) {
        self.pending_git_stash = Some(PendingGitStash { repo_root });
        self.focus = Focus::Minibuffer(MinibufferMode::GitStashMessage);
        self.minibuffer.prompt = "git-stash ".to_string();
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status = "Type an optional stash message and press Enter".to_string();
    }

    fn open_git_log_search_prompt(&mut self) {
        if self.current_git_status_repo_root().is_none() {
            self.status = "Not in a git status buffer".to_string();
            return;
        }
        self.focus = Focus::Minibuffer(MinibufferMode::GitLogSearch);
        self.minibuffer.prompt = "git-log search ".to_string();
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status =
            "Search commit messages across all refs; empty shows recent history".to_string();
    }

    fn open_git_branch_prompt(&mut self, repo_root: PathBuf) {
        self.pending_git_branch_create = Some(PendingGitBranchCreate { repo_root });
        self.focus = Focus::Minibuffer(MinibufferMode::GitBranchName);
        self.minibuffer.prompt = "git-branch ".to_string();
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status = "Type branch name and press Enter to create and checkout".to_string();
    }

    fn open_git_branch_checkout_picker(&mut self) {
        let Some(repo_root) = self.current_git_status_repo_root() else {
            self.status = "No active repository".to_string();
            return;
        };
        self.focus = Focus::Minibuffer(MinibufferMode::GitBranchCheckout);
        self.minibuffer.prompt = "git-checkout ".to_string();
        self.minibuffer.input.clear();
        self.minibuffer.selected = 0;
        self.git_branch_candidates_cache.clear();
        self.minibuffer.candidates.clear();
        self.git_branches_generation = self.git_branches_generation.wrapping_add(1);
        let generation = self.git_branches_generation;
        self.status = "Loading local branches…".to_string();
        #[cfg(test)]
        {
            let result = self::git_status::list_local_branch_candidates(&repo_root)
                .map_err(|err| err.to_string());
            self.apply_git_branches_result(generation, repo_root, result);
        }
        #[cfg(not(test))]
        {
            let tx = self.app_event_tx.clone();
            std::thread::spawn(move || {
                let result = self::git_status::list_local_branch_candidates(&repo_root)
                    .map_err(|err| err.to_string());
                let _ = tx.send(AppEvent::GitBranchesReady {
                    generation,
                    repo_root,
                    result,
                });
            });
        }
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
        self.pending_git_commit = None;
        self.pending_git_stash = None;
        self.pending_git_branch_create = None;
        self.pending_git_stash_branch = None;
        self.pending_git_http_auth = None;
        self.dired_filter_preview_origin = None;
        self.quit_unsaved_queue.clear();
        self.kill_buffer_queue.clear();
        self.kill_closed_count = 0;
        self.buffer_close_tagged.clear();
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
    }

    fn confirmation_prompt(mode: MinibufferMode) -> Option<&'static str> {
        match mode {
            MinibufferMode::ConfirmCreateFile
            | MinibufferMode::ConfirmCreateAgenda
            | MinibufferMode::ConfirmCreateNote
            | MinibufferMode::ConfirmDiredDelete
            | MinibufferMode::ConfirmDiredArchive
            | MinibufferMode::ConfirmDiredExtract
            | MinibufferMode::QueryReplaceConfirm
            | MinibufferMode::ConfirmGitStageAll
            | MinibufferMode::ConfirmForceCloseBuffers => Some("Type y or n"),
            MinibufferMode::ConfirmGitOperation => Some("Type y to proceed or n to cancel"),
            MinibufferMode::ConfirmQuitSave => Some("Type y, n, a, or c"),
            MinibufferMode::ConfirmQuitTerminal => Some("Type y or c"),
            MinibufferMode::ConfirmKillBufferSave | MinibufferMode::ConfirmKillTerminal => {
                Some("Type y, n, or c")
            }
            _ => None,
        }
    }

    fn handle_confirmation_input(&mut self, mode: MinibufferMode, ch: char) -> bool {
        match mode {
            MinibufferMode::ConfirmCreateFile => match ch.to_ascii_lowercase() {
                'y' => self.resolve_create_file_confirmation(true),
                'n' => self.resolve_create_file_confirmation(false),
                _ => self.status = "Type y or n".to_string(),
            },
            MinibufferMode::ConfirmCreateAgenda => match ch.to_ascii_lowercase() {
                'y' => self.resolve_create_agenda_confirmation(true),
                'n' => self.resolve_create_agenda_confirmation(false),
                _ => self.status = "Type y or n".to_string(),
            },
            MinibufferMode::ConfirmCreateNote => match ch.to_ascii_lowercase() {
                'y' => self.resolve_create_note_confirmation(true),
                'n' => self.resolve_create_note_confirmation(false),
                _ => self.status = "Type y or n".to_string(),
            },
            MinibufferMode::ConfirmGitOperation => match ch.to_ascii_lowercase() {
                'y' => self.resolve_git_destructive_confirmation(true),
                'n' => self.resolve_git_destructive_confirmation(false),
                _ => self.status = "Type y to proceed or n to cancel".to_string(),
            },
            MinibufferMode::ConfirmGitStageAll => match ch.to_ascii_lowercase() {
                'y' => self.resolve_git_stage_all_confirmation(true),
                'n' => self.resolve_git_stage_all_confirmation(false),
                _ => self.status = "Type y or n".to_string(),
            },
            MinibufferMode::ConfirmQuitSave => match ch.to_ascii_lowercase() {
                'y' => self.resolve_quit_save_confirmation('y'),
                'n' => self.resolve_quit_save_confirmation('n'),
                'a' => self.resolve_quit_save_confirmation('a'),
                'c' => self.resolve_quit_save_confirmation('c'),
                _ => self.status = "Type y, n, a, or c".to_string(),
            },
            MinibufferMode::ConfirmQuitTerminal => match ch.to_ascii_lowercase() {
                'y' => self.resolve_quit_terminal_confirmation(true),
                'c' => self.resolve_quit_terminal_confirmation(false),
                _ => self.status = "Type y or c".to_string(),
            },
            MinibufferMode::ConfirmKillBufferSave => match ch.to_ascii_lowercase() {
                'y' => self.resolve_kill_buffer_confirmation('y'),
                'n' => self.resolve_kill_buffer_confirmation('n'),
                'c' => self.resolve_kill_buffer_confirmation('c'),
                _ => self.status = "Type y, n, or c".to_string(),
            },
            MinibufferMode::ConfirmKillTerminal => match ch.to_ascii_lowercase() {
                'y' => self.resolve_kill_terminal_confirmation('y'),
                'n' => self.resolve_kill_terminal_confirmation('n'),
                'c' => self.resolve_kill_terminal_confirmation('c'),
                _ => self.status = "Type y, n, or c".to_string(),
            },
            MinibufferMode::ConfirmForceCloseBuffers => match ch.to_ascii_lowercase() {
                'y' => self.resolve_force_close_confirmation(true),
                'n' => self.resolve_force_close_confirmation(false),
                _ => self.status = "Type y or n".to_string(),
            },
            MinibufferMode::ConfirmDiredArchive => match ch.to_ascii_lowercase() {
                'y' => self.resolve_dired_archive_confirmation(true),
                'n' => self.resolve_dired_archive_confirmation(false),
                _ => self.status = "Type y or n".to_string(),
            },
            MinibufferMode::ConfirmDiredExtract => match ch.to_ascii_lowercase() {
                'y' => self.resolve_dired_extract_confirmation(true),
                'n' => self.resolve_dired_extract_confirmation(false),
                _ => self.status = "Type y or n".to_string(),
            },
            MinibufferMode::ConfirmDiredDelete => match ch.to_ascii_lowercase() {
                'y' => self.resolve_dired_delete_confirmation(true),
                'n' => self.resolve_dired_delete_confirmation(false),
                _ => self.status = "Type y or n".to_string(),
            },
            MinibufferMode::QueryReplaceConfirm => match ch.to_ascii_lowercase() {
                'y' => self.resolve_query_replace_confirm(true),
                'n' => self.resolve_query_replace_confirm(false),
                _ => self.status = "Type y or n".to_string(),
            },
            _ => return false,
        }
        true
    }

    /// Prompts for a stash operation. The stash identity and the paths it
    /// carries are read here, from the stash itself, so the prompt names the
    /// exact stash the operation will run against.
    fn request_git_destructive_stash_action(
        &mut self,
        repo_root: PathBuf,
        index: usize,
        risk: impl Into<String>,
        action: GitDestructiveAction,
    ) {
        let (stash, affected) = match self::git_status::stash_summary(&repo_root, index) {
            Ok(summary) => (
                Some(GitStashIdentity {
                    index: summary.index,
                    name: summary.name,
                    object_id: summary.object_id,
                    base_commit: summary.base_commit,
                }),
                GitAffectedPaths::Known(summary.affected_paths),
            ),
            Err(err) => (None, GitAffectedPaths::Unavailable(err.to_string())),
        };
        self.request_git_destructive_confirmation(repo_root, affected, stash, risk, action);
    }

    fn request_git_destructive_action(
        &mut self,
        repo_root: PathBuf,
        affected_files: Vec<PathBuf>,
        risk: impl Into<String>,
        action: GitDestructiveAction,
    ) {
        self.request_git_destructive_confirmation(
            repo_root,
            affected_files.into(),
            None,
            risk,
            action,
        );
    }

    fn request_git_destructive_confirmation(
        &mut self,
        repo_root: PathBuf,
        affected: GitAffectedPaths,
        stash: Option<GitStashIdentity>,
        risk: impl Into<String>,
        action: GitDestructiveAction,
    ) {
        let branch = self::helpers::describe_git_head(&repo_root);
        self.pending_confirm = Some(PendingConfirm::GitDestructive(GitDestructiveConfirmation {
            repo_root,
            branch,
            affected,
            stash,
            risk: risk.into(),
            action,
        }));
        self.focus = Focus::Minibuffer(MinibufferMode::ConfirmGitOperation);
        self.minibuffer.prompt = "Destructive Git operation (y/n) ".to_string();
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status = "Review repository, branch, files, and risk before confirming".to_string();
    }

    fn current_git_changed_paths(&self) -> Vec<PathBuf> {
        let MajorMode::GitStatus(state) = &self.editor.current().major_mode else {
            return Vec::new();
        };
        let mut paths = state
            .rows
            .iter()
            .filter_map(|row| match row {
                crate::editor::GitStatusRow::File { path, .. } => Some(path.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        paths.sort();
        paths.dedup();
        paths
    }

    pub fn git_destructive_confirmation_lines(&self) -> Option<Vec<String>> {
        let Some(PendingConfirm::GitDestructive(pending)) = &self.pending_confirm else {
            return None;
        };
        let stash_index = match &pending.action {
            GitDestructiveAction::ApplyStash(index)
            | GitDestructiveAction::PopStash(index)
            | GitDestructiveAction::DropStash(index)
            | GitDestructiveAction::BranchFromStash { index, .. } => Some(*index),
            _ => None,
        };
        let operation = match &pending.action {
            GitDestructiveAction::DiscardPath(_) => "Discard file changes".to_string(),
            GitDestructiveAction::DiscardHunk { .. } => "Discard diff hunk".to_string(),
            GitDestructiveAction::RevertFileHunk { .. } => "Revert file hunk".to_string(),
            GitDestructiveAction::DeleteBranch(name) => format!("Delete branch {name}"),
            GitDestructiveAction::CheckoutBranch(name) => format!("Checkout branch {name}"),
            GitDestructiveAction::CheckoutPrevious => "Checkout previous branch".to_string(),
            GitDestructiveAction::CreateBranchAndCheckout(name) => {
                format!("Create and checkout branch {name}")
            }
            GitDestructiveAction::StashPush { .. } => "Stash tracked changes".to_string(),
            GitDestructiveAction::ApplyStash(index) => format!("Apply stash@{{{index}}}"),
            GitDestructiveAction::PopStash(index) => format!("Pop stash@{{{index}}}"),
            GitDestructiveAction::DropStash(index) => format!("Drop stash@{{{index}}}"),
            GitDestructiveAction::BranchFromStash { index, name } => {
                format!("Create branch {name} from stash@{{{index}}}")
            }
            GitDestructiveAction::Amend { .. } => "Amend HEAD commit".to_string(),
        };
        let mut lines = vec![
            format!("Operation: {operation}"),
            format!("Repository: {}", pending.repo_root.display()),
            format!("Branch: {}", pending.branch),
        ];
        if let Some(index) = stash_index {
            lines.push(match &pending.stash {
                Some(stash) => format!(
                    "Stash: stash@{{{}}} {} \"{}\" (base {})",
                    stash.index,
                    self::helpers::short_git_id(&stash.object_id),
                    stash.name,
                    self::helpers::short_git_id(&stash.base_commit)
                ),
                None => format!("Stash: stash@{{{index}}} (could not be read)"),
            });
        }
        // Dropping a stash never writes to the worktree; the paths listed are the
        // content that disappears with it.
        let heading = if matches!(pending.action, GitDestructiveAction::DropStash(_)) {
            "Stash contents that will be lost:"
        } else {
            "Affected files:"
        };
        lines.push(heading.to_string());
        match &pending.affected {
            GitAffectedPaths::Unavailable(err) => {
                lines.push(format!("  (could not be determined: {err})"));
            }
            GitAffectedPaths::Known(paths) if paths.is_empty() => {
                let empty = if stash_index.is_some() {
                    "  (this stash records no file changes)"
                } else {
                    "  (none; operation requires a clean worktree)"
                };
                lines.push(empty.to_string());
            }
            GitAffectedPaths::Known(paths) => {
                for path in paths.iter().take(8) {
                    lines.push(format!("  {}", path.display()));
                }
                if paths.len() > 8 {
                    lines.push(format!("  … and {} more file(s)", paths.len() - 8));
                }
            }
        }
        lines.push(format!("Risk: {}", pending.risk));
        lines.push("Press y to proceed, n or Esc to cancel".to_string());
        Some(lines)
    }

    fn accept_minibuffer(&mut self, mode: MinibufferMode) {
        MinibufferController::accept(self, mode);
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
            CandidateAction::GitBranchCheckout { repo_root, name } => {
                self.request_git_destructive_action(
                    repo_root,
                    Vec::new(),
                    "checkout replaces the index and worktree with the selected branch",
                    GitDestructiveAction::CheckoutBranch(name),
                );
            }
            CandidateAction::Theme(name) => {
                self.apply_theme(&name, true);
                self.focus = Focus::Editor;
            }
        }
    }

    pub(crate) fn run_command(&mut self, id: CommandId) {
        run_command(self, id);
    }

    fn refresh_candidates(&mut self, mode: MinibufferMode) {
        MinibufferController::refresh_candidates(self, mode);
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

    pub(crate) fn open_path(&mut self, path: impl AsRef<Path>) -> Result<()> {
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
        // An unmeasured pane reports zero, which `spawn` turns into the default
        // 80x24. Clamping it to 1x1 here instead would bake a one-column pty
        // into the session, wrapping every character onto its own row.
        let (rows, cols) = self.active_viewport_size();
        let session = TerminalSession::spawn(
            command,
            &cwd,
            rows as u16,
            cols as u16,
            self.app_event_tx.clone(),
        )?;

        let idx = self.editor.add_buffer(buffer);
        self.terminal_sessions.insert(id, session);
        self.switch_current_buffer(idx, true);
        self.set_active_viewport_top(0);
        self.set_active_viewport_left(0);
        self.ensure_cursor_visible();
        self.status = format!("Opened terminal in {}", cwd.display());
        Ok(())
    }

    fn git_status_command_path(&self) -> PathBuf {
        if self.editor.current().is_dired_mode() {
            self.dired_command_dir()
        } else {
            self.editor
                .current()
                .path
                .clone()
                .unwrap_or_else(|| self.root_dir.clone())
        }
    }

    fn open_git_status_command(&mut self) {
        let path = self.git_status_command_path();
        self.start_git_status_refresh(path, true);
    }

    fn refresh_git_status(&mut self) {
        let Some(repo_root) = self.current_git_status_repo_root() else {
            self.status = "Not in git status mode".to_string();
            return;
        };
        self.start_git_status_refresh(repo_root, false);
    }

    fn start_git_status_refresh(&mut self, path: PathBuf, opening: bool) {
        self.start_git_status_refresh_with_status(path, opening, None);
    }

    fn start_git_status_refresh_with_status(
        &mut self,
        path: PathBuf,
        opening: bool,
        success_status: Option<String>,
    ) {
        let request = GitStatusRefreshRequest {
            path: path.clone(),
            opening,
            origin_buffer_id: self.editor.current().id,
            origin_focus: self.focus,
            success_status,
            expanded_sections: self
                .editor
                .buffers
                .iter()
                .find_map(|buffer| match &buffer.major_mode {
                    MajorMode::GitStatus(state) if state.repo_root == path => Some(
                        state
                            .rows
                            .iter()
                            .filter_map(|row| match row {
                                crate::editor::GitStatusRow::Section { title, .. }
                                    if !state.collapsed_sections.contains(title) =>
                                {
                                    Some(title.clone())
                                }
                                _ => None,
                            })
                            .collect(),
                    ),
                    _ => None,
                })
                .unwrap_or_default(),
        };
        if self.git_status_loading {
            self.queued_git_status_request = Some(request);
            return;
        }
        self.launch_git_status_refresh(request);
    }

    fn launch_git_status_refresh(&mut self, request: GitStatusRefreshRequest) {
        self.git_status_generation = self.git_status_generation.wrapping_add(1);
        let generation = self.git_status_generation;
        self.git_status_loading = true;
        self.status = if request.opening {
            format!("Loading git status for {}…", request.path.display())
        } else {
            format!("Refreshing git status for {}…", request.path.display())
        };
        let path = request.path.clone();
        let expanded_sections = request.expanded_sections.clone();
        self.git_status_request = Some(request);
        #[cfg(test)]
        {
            let result = status_snapshot_with_sections(&path, &expanded_sections)
                .map_err(|err| err.to_string());
            self.apply_git_status_result(generation, result);
            return;
        }
        #[cfg(not(test))]
        {
            let tx = self.app_event_tx.clone();
            std::thread::spawn(move || {
                let result = status_snapshot_with_sections(&path, &expanded_sections)
                    .map_err(|err| err.to_string());
                let _ = tx.send(AppEvent::GitStatusReady { generation, result });
            });
        }
    }

    fn apply_git_status_result(
        &mut self,
        generation: u64,
        result: std::result::Result<git_status::GitStatusSnapshot, String>,
    ) -> bool {
        if generation != self.git_status_generation {
            return false;
        }
        if let Some(queued) = self.queued_git_status_request.take() {
            self.git_status_loading = false;
            self.git_status_request = None;
            self.launch_git_status_refresh(queued);
            return false;
        }
        self.git_status_loading = false;
        // Repository state may have moved under us; recompute gutter markers.
        self.invalidate_git_gutter_cache();
        let request = self.git_status_request.take();
        match result {
            Ok(snapshot) => {
                let repo_root = snapshot.repo_root.clone();
                let existed = self.editor.buffers.iter().any(|buffer| {
                    matches!(
                        &buffer.major_mode,
                        MajorMode::GitStatus(state) if state.repo_root == repo_root
                    )
                });
                let context_intact = request.as_ref().is_some_and(|request| {
                    self.editor.current().id == request.origin_buffer_id
                        && self.focus == request.origin_focus
                });
                let opening = request.as_ref().is_some_and(|request| request.opening);
                let status_buffer_exists = existed;
                if status_buffer_exists || (opening && context_intact) {
                    open_status_buffer(self, snapshot, opening && context_intact);
                    if opening && context_intact {
                        self.focus = Focus::Editor;
                        self.ensure_cursor_visible();
                    }
                    self.status = request
                        .and_then(|request| request.success_status)
                        .unwrap_or_else(|| {
                            format!(
                                "{} git status for {}",
                                if existed { "Refreshed" } else { "Opened" },
                                repo_root.display()
                            )
                        });
                }
            }
            Err(err) => {
                let prefix = request
                    .and_then(|request| request.success_status)
                    .map(|status| format!("{status}; "))
                    .unwrap_or_default();
                self.status = format!("{prefix}git status refresh failed: {err}");
            }
        }
        true
    }

    /// Schedules a background gutter refresh for the current buffer when the
    /// cached markers no longer match its revision. Never runs git on the UI
    /// thread and never blocks a frame.
    fn refresh_git_gutter(&mut self) {
        let editor = &self.editor;
        self.git_gutter_entries
            .retain(|id, _| editor.find_buffer_index_by_id(*id).is_some());
        if !self.git_gutter_enabled {
            return;
        }
        if !self.editor.current().is_text_mode() {
            return;
        }
        let Some(path) = self.editor.current().path.clone() else {
            return;
        };
        let buffer_id = self.editor.current().id;
        let revision = self.editor.current().text_revision;
        if let Some(entry) = self.git_gutter_entries.get(&buffer_id)
            && entry.path == path
            && entry.revision == revision
        {
            return;
        }
        if self.git_gutter_inflight.contains_key(&buffer_id) {
            return;
        }
        if let Some(last) = self.git_gutter_last_request
            && last.elapsed() < Duration::from_millis(GIT_GUTTER_DEBOUNCE_MS)
        {
            return;
        }
        // Rope clones are structural-sharing O(1); conversion to contiguous
        // text belongs to the worker with the git object reads and diff.
        let text = self.editor.current().text.clone();
        let repo_root = self
            .git_gutter_entries
            .get(&buffer_id)
            .filter(|entry| entry.path == path)
            .and_then(|entry| entry.repo_root.clone());
        self.launch_git_gutter_refresh(buffer_id, revision, path, text, repo_root);
    }

    fn launch_git_gutter_refresh(
        &mut self,
        buffer_id: usize,
        revision: u64,
        path: PathBuf,
        text: ropey::Rope,
        repo_root: Option<PathBuf>,
    ) {
        self.git_gutter_generation = self.git_gutter_generation.wrapping_add(1);
        let generation = self.git_gutter_generation;
        self.git_gutter_inflight.insert(buffer_id, generation);
        self.git_gutter_last_request = Some(Instant::now());
        #[cfg(test)]
        {
            let (repo_root, marks) =
                git_gutter::compute_marks_in_repo(&path, &text, repo_root.as_deref());
            self.apply_git_gutter_result(generation, buffer_id, revision, repo_root, marks);
        }
        #[cfg(not(test))]
        {
            let tx = self.app_event_tx.clone();
            std::thread::spawn(move || {
                let (repo_root, marks) =
                    git_gutter::compute_marks_in_repo(&path, &text, repo_root.as_deref());
                let _ = tx.send(AppEvent::GitGutterReady {
                    generation,
                    buffer_id,
                    revision,
                    repo_root,
                    marks,
                });
            });
        }
    }

    fn apply_git_gutter_result(
        &mut self,
        generation: u64,
        buffer_id: usize,
        revision: u64,
        repo_root: Option<PathBuf>,
        marks: Option<git_gutter::GutterMarks>,
    ) -> bool {
        if self.git_gutter_inflight.get(&buffer_id) != Some(&generation) {
            return false;
        }
        self.git_gutter_inflight.remove(&buffer_id);
        let Some(idx) = self.editor.find_buffer_index_by_id(buffer_id) else {
            self.git_gutter_entries.remove(&buffer_id);
            return false;
        };
        let Some(path) = self.editor.buffers[idx].path.clone() else {
            self.git_gutter_entries.remove(&buffer_id);
            return false;
        };
        self.git_gutter_entries.insert(
            buffer_id,
            GitGutterEntry {
                path,
                revision,
                repo_root,
                marks,
            },
        );
        true
    }

    /// Drops cached markers so the next frame recomputes them. Used after git
    /// operations that can change the baseline (commit, stage, discard, ...).
    fn invalidate_git_gutter_cache(&mut self) {
        self.git_gutter_entries.clear();
        self.git_gutter_inflight.clear();
        self.git_gutter_last_request = None;
        self.git_gutter_generation = self.git_gutter_generation.wrapping_add(1);
    }

    fn toggle_git_gutter(&mut self) {
        self.git_gutter_enabled = !self.git_gutter_enabled;
        if self.git_gutter_enabled {
            self.invalidate_git_gutter_cache();
            self.status = "Git gutter enabled".to_string();
        } else {
            self.status = "Git gutter disabled".to_string();
        }
    }

    fn current_file_git_context(&self) -> Option<(usize, u64, PathBuf, PathBuf, usize)> {
        let buffer = self.editor.current();
        if !buffer.is_text_mode() || buffer.dirty {
            return None;
        }
        let path = buffer.path.clone()?;
        let repo_root = git_gutter::discover_repo_root(&path)?;
        Some((
            buffer.id,
            buffer.text_revision,
            repo_root,
            path,
            buffer.line_col().0,
        ))
    }

    pub(crate) fn git_gutter_next_hunk(&mut self) {
        self.jump_git_gutter_hunk(true);
    }

    pub(crate) fn git_gutter_previous_hunk(&mut self) {
        self.jump_git_gutter_hunk(false);
    }

    fn jump_git_gutter_hunk(&mut self, forward: bool) {
        let Some(marks) = self.git_gutter_marks(self.editor.current().id) else {
            self.status = "Git gutter is not ready for this buffer".to_string();
            return;
        };
        let current = self.editor.current().line_col().0;
        let mut lines = marks.keys().copied().collect::<Vec<_>>();
        lines.sort_unstable();
        // Unified diffs use three context lines. Changes separated by at most
        // six unchanged rows therefore belong to the same displayed hunk.
        lines.dedup_by(|next, previous| *next <= *previous + 7);
        let target = if forward {
            lines
                .iter()
                .copied()
                .find(|line| *line > current)
                .or_else(|| lines.first().copied())
        } else {
            lines
                .iter()
                .rev()
                .copied()
                .find(|line| *line < current)
                .or_else(|| lines.last().copied())
        };
        if let Some(line) = target {
            self.editor.current_mut().set_cursor_line_col(line, 0);
            self.ensure_cursor_visible();
            self.status = format!("Git hunk at line {}", line + 1);
        } else {
            self.status = "No changed Git hunks".to_string();
        }
    }

    pub(crate) fn git_gutter_stage_hunk(&mut self) {
        self.launch_git_file_hunk(false, false);
    }

    pub(crate) fn git_gutter_unstage_hunk(&mut self) {
        self.launch_git_file_hunk(true, false);
    }

    pub(crate) fn git_gutter_revert_hunk(&mut self) {
        let Some((buffer_id, revision, repo_root, path, line)) = self.current_file_git_context()
        else {
            self.status = "Git hunk actions require a saved file inside a repository".to_string();
            return;
        };
        let affected = path
            .strip_prefix(&repo_root)
            .map(Path::to_path_buf)
            .unwrap_or_else(|_| path.clone());
        self.request_git_destructive_action(
            repo_root,
            vec![affected],
            "revert permanently overwrites the selected worktree hunk",
            GitDestructiveAction::RevertFileHunk {
                buffer_id,
                revision,
                path,
                line,
            },
        );
    }

    fn launch_git_file_hunk(&mut self, unstage: bool, revert: bool) {
        let Some((buffer_id, revision, repo_root, path, line)) = self.current_file_git_context()
        else {
            self.status = "Git hunk actions require a saved file inside a repository".to_string();
            return;
        };
        self.launch_git_file_hunk_at(buffer_id, revision, repo_root, path, line, unstage, revert);
    }

    fn launch_git_file_hunk_at(
        &mut self,
        buffer_id: usize,
        revision: u64,
        repo_root: PathBuf,
        path: PathBuf,
        line: usize,
        unstage: bool,
        revert: bool,
    ) {
        self.git_file_workflow_generation = self.git_file_workflow_generation.wrapping_add(1);
        let generation = self.git_file_workflow_generation;
        let worker_root = repo_root.clone();
        let worker_path = path.clone();
        let run = move || -> (Option<String>, std::result::Result<String, String>) {
            let result = if revert {
                git_status::revert_worktree_hunk(&worker_root, &worker_path, line)
            } else if unstage {
                git_status::unstage_index_hunk(&worker_root, &worker_path, line)
            } else {
                git_status::stage_worktree_hunk(&worker_root, &worker_path, line)
            };
            match result {
                Ok(()) => {
                    let replacement = revert.then(|| fs::read_to_string(&worker_path)).transpose();
                    match replacement {
                        Ok(text) => (
                            text,
                            Ok(if revert {
                                "Reverted Git hunk"
                            } else if unstage {
                                "Unstaged Git hunk"
                            } else {
                                "Staged Git hunk"
                            }
                            .to_string()),
                        ),
                        Err(err) => (None, Err(err.to_string())),
                    }
                }
                Err(err) => (None, Err(err.to_string())),
            }
        };
        self.status = "Applying Git hunk operation…".to_string();
        #[cfg(test)]
        {
            let (replacement, result) = run();
            self.apply_git_file_workflow_result(
                generation,
                buffer_id,
                revision,
                repo_root,
                replacement,
                result,
            );
        }
        #[cfg(not(test))]
        {
            let tx = self.app_event_tx.clone();
            std::thread::spawn(move || {
                let (replacement, result) = run();
                let _ = tx.send(AppEvent::GitFileWorkflowReady {
                    generation,
                    buffer_id,
                    revision,
                    repo_root,
                    replacement,
                    result,
                });
            });
        }
    }

    fn apply_git_file_workflow_result(
        &mut self,
        generation: u64,
        buffer_id: usize,
        revision: u64,
        repo_root: PathBuf,
        replacement: Option<String>,
        result: std::result::Result<String, String>,
    ) -> bool {
        if generation != self.git_file_workflow_generation {
            return false;
        }
        match result {
            Ok(status) => {
                if let Some(text) = replacement
                    && let Some(idx) = self.editor.find_buffer_index_by_id(buffer_id)
                    && self.editor.buffers[idx].text_revision == revision
                {
                    self.editor.buffers[idx].replace_text(&text, false);
                }
                self.invalidate_git_gutter_cache();
                self.start_git_status_refresh_with_status(repo_root, false, Some(status));
            }
            Err(err) => self.status = format!("Git hunk operation failed: {err}"),
        }
        true
    }

    pub(crate) fn git_conflict_next(&mut self) {
        if !self.editor.current().is_text_mode() {
            self.status = "Conflict navigation requires a text buffer".to_string();
            return;
        }
        match git_workflow::conflict_regions(&self.editor.current().text.to_string()) {
            Ok(regions) => {
                let line = self.editor.current().line_col().0;
                let target = regions
                    .iter()
                    .find(|region| region.start_line > line)
                    .or_else(|| regions.first());
                if let Some(region) = target {
                    self.editor
                        .current_mut()
                        .set_cursor_line_col(region.start_line, 0);
                    self.ensure_cursor_visible();
                    self.status = format!("Conflict at line {}", region.start_line + 1);
                } else {
                    self.status = "No conflict markers found".to_string();
                }
            }
            Err(err) => self.status = format!("Malformed conflict: {err}"),
        }
    }

    pub(crate) fn git_conflict_accept_ours(&mut self) {
        self.resolve_git_conflict(git_workflow::ConflictChoice::Ours);
    }
    pub(crate) fn git_conflict_accept_theirs(&mut self) {
        self.resolve_git_conflict(git_workflow::ConflictChoice::Theirs);
    }
    pub(crate) fn git_conflict_accept_current(&mut self) {
        self.resolve_git_conflict(git_workflow::ConflictChoice::Current);
    }

    fn resolve_git_conflict(&mut self, choice: git_workflow::ConflictChoice) {
        if !self.editor.current().is_text_mode() {
            self.status = "Conflict resolution requires a text buffer".to_string();
            return;
        }
        let text = self.editor.current().text.to_string();
        let line = self.editor.current().line_col().0;
        match git_workflow::resolve_conflict_at_line(&text, line, choice) {
            Ok((resolved, target_line)) => {
                self.editor.current_mut().replace_text_as_edit(&resolved);
                self.editor
                    .current_mut()
                    .set_cursor_line_col(target_line, 0);
                self.ensure_cursor_visible();
                self.status =
                    "Resolved conflict region; save or mark resolved when ready".to_string();
            }
            Err(err) => self.status = format!("Conflict resolution failed: {err}"),
        }
    }

    pub(crate) fn git_conflict_mark_resolved(&mut self) {
        if !self.editor.current().is_text_mode() {
            self.status = "Mark resolved requires a file buffer".to_string();
            return;
        }
        let text = self.editor.current().text.to_string();
        match git_workflow::conflict_regions(&text) {
            Ok(regions) if !regions.is_empty() || git_workflow::has_conflict_markers(&text) => {
                self.status = "Conflict markers remain; resolve every region first".to_string();
                return;
            }
            Err(err) => {
                self.status = format!("Malformed conflict: {err}");
                return;
            }
            Ok(_) => {}
        }
        if let Err(err) = self.save_current_buffer() {
            self.status = format!("Failed to save resolved file: {err}");
            return;
        }
        let Some(path) = self.editor.current().path.clone() else {
            return;
        };
        let Some(repo_root) = git_gutter::discover_repo_root(&path) else {
            self.status = "File is not inside a Git repository".to_string();
            return;
        };
        let rel = match path.strip_prefix(&repo_root) {
            Ok(path) => path.to_path_buf(),
            Err(_) => {
                self.status = "File is outside repository".to_string();
                return;
            }
        };
        let worker_root = repo_root.clone();
        self.launch_git_operation(repo_root, "Marking conflict resolved", move || {
            git_status::stage_path(&worker_root, &rel)
                .map(|_| "Marked conflict resolved".to_string())
                .map_err(|err| format!("Mark resolved failed: {err}"))
        });
    }

    pub(crate) fn open_git_blame(&mut self) {
        let buffer = self.editor.current();
        if !buffer.is_text_mode() || buffer.dirty {
            self.status = "Git blame requires a saved, unmodified file buffer".to_string();
            return;
        }
        let Some(source_path) = buffer.path.clone() else {
            self.status = "Current buffer has no file path".to_string();
            return;
        };
        let Some(repo_root) = git_gutter::discover_repo_root(&source_path) else {
            self.status = "File is not inside a Git repository".to_string();
            return;
        };
        let origin_buffer_id = buffer.id;
        self.git_blame_generation = self.git_blame_generation.wrapping_add(1);
        let generation = self.git_blame_generation;
        self.status = "Loading Git blame…".to_string();
        #[cfg(test)]
        {
            let result =
                git_workflow::blame_file(&repo_root, &source_path).map_err(|err| err.to_string());
            self.apply_git_blame_result(
                generation,
                origin_buffer_id,
                repo_root,
                source_path,
                result,
            );
        }
        #[cfg(not(test))]
        {
            let tx = self.app_event_tx.clone();
            let worker_root = repo_root.clone();
            let worker_path = source_path.clone();
            std::thread::spawn(move || {
                let result = git_workflow::blame_file(&worker_root, &worker_path)
                    .map_err(|err| err.to_string());
                let _ = tx.send(AppEvent::GitBlameReady {
                    generation,
                    origin_buffer_id,
                    repo_root,
                    source_path,
                    result,
                });
            });
        }
    }

    fn apply_git_blame_result(
        &mut self,
        generation: u64,
        origin_buffer_id: usize,
        repo_root: PathBuf,
        source_path: PathBuf,
        result: std::result::Result<Vec<git_workflow::BlameLine>, String>,
    ) -> bool {
        if generation != self.git_blame_generation || self.editor.current().id != origin_buffer_id {
            return false;
        }
        match result {
            Ok(rows) => {
                let id = self.editor.alloc_id();
                let idx = self.editor.add_buffer(Buffer::git_blame(
                    id,
                    repo_root,
                    source_path,
                    rows,
                    Some(origin_buffer_id),
                ));
                self.switch_current_buffer(idx, false);
                self.set_active_viewport_top(0);
                self.status = "Git blame loaded".to_string();
            }
            Err(err) => self.status = format!("Git blame failed: {err}"),
        }
        true
    }

    pub(crate) fn git_blame_next_commit(&mut self) {
        self.jump_git_blame_commit(true);
    }
    pub(crate) fn git_blame_previous_commit(&mut self) {
        self.jump_git_blame_commit(false);
    }

    fn jump_git_blame_commit(&mut self, forward: bool) {
        let target = {
            let MajorMode::GitBlame(state) = &self.editor.current().major_mode else {
                self.status = "Not in a Git blame buffer".to_string();
                return;
            };
            let current = self
                .editor
                .current()
                .line_col()
                .0
                .min(state.rows.len().saturating_sub(1));
            let commit = state.rows.get(current).map(|row| row.commit.as_str());
            let line = if forward {
                (current + 1..state.rows.len())
                    .find(|idx| Some(state.rows[*idx].commit.as_str()) != commit)
            } else {
                (0..current)
                    .rev()
                    .find(|idx| Some(state.rows[*idx].commit.as_str()) != commit)
            };
            line.map(|line| {
                let hash = &state.rows[line].commit;
                (line, hash[..8.min(hash.len())].to_string())
            })
        };
        if let Some((line, short_id)) = target {
            self.editor.current_mut().set_cursor_line_col(line, 0);
            self.ensure_cursor_visible();
            self.status = format!("Blame commit {short_id}");
        } else {
            self.status = "No further blame commit".to_string();
        }
    }

    pub(crate) fn git_blame_visit_commit(&mut self) {
        let (repo_root, commit) = match &self.editor.current().major_mode {
            MajorMode::GitBlame(state) => {
                let line = self.editor.current().line_col().0;
                let Some(row) = state.rows.get(line) else {
                    self.status = "No blame row at cursor".to_string();
                    return;
                };
                if row.commit.chars().all(|ch| ch == '0') {
                    self.status =
                        "This line has uncommitted contents and no commit to visit".to_string();
                    return;
                }
                (state.repo_root.clone(), row.commit.clone())
            }
            _ => {
                self.status = "Not in a Git blame buffer".to_string();
                return;
            }
        };
        let target = GitTarget::Commit {
            id: commit[..8.min(commit.len())].to_string(),
            object_id: commit,
        };
        let origin_buffer_id = self.editor.current().id;
        self.git_preview_generation = self.git_preview_generation.wrapping_add(1);
        let generation = self.git_preview_generation;
        self.status = "Loading blamed commit…".to_string();
        #[cfg(test)]
        {
            let result = git_diff_for_target(&repo_root, &target).map_err(|err| err.to_string());
            self.apply_git_preview_result(generation, origin_buffer_id, repo_root, target, result);
        }
        #[cfg(not(test))]
        {
            let tx = self.app_event_tx.clone();
            let worker_root = repo_root.clone();
            let worker_target = target.clone();
            std::thread::spawn(move || {
                let result = git_diff_for_target(&worker_root, &worker_target)
                    .map_err(|err| err.to_string());
                let _ = tx.send(AppEvent::GitPreviewReady {
                    generation,
                    origin_buffer_id,
                    repo_root,
                    target,
                    result,
                });
            });
        }
    }

    pub(crate) fn close_git_blame(&mut self) {
        let state = match &self.editor.current().major_mode {
            MajorMode::GitBlame(state) => state.clone(),
            _ => {
                self.status = "Not in a Git blame buffer".to_string();
                return;
            }
        };
        let id = self.editor.current().id;
        if let Some(origin) = state
            .origin_buffer_id
            .and_then(|id| self.editor.find_buffer_index_by_id(id))
        {
            self.switch_current_buffer(origin, false);
        }
        if self.remove_buffer_with_cleanup(id).is_some() {
            self.normalize_panes_after_buffer_change();
        }
        self.status = "Closed Git blame".to_string();
    }

    pub(crate) fn has_git_gutter(&self, buffer_id: usize) -> bool {
        self.git_gutter_marks(buffer_id).is_some()
    }

    /// Cached, frontend-neutral markers. Reading never performs filesystem or Git work.
    pub fn git_gutter_marks(&self, buffer_id: usize) -> Option<&GutterMarks> {
        if !self.git_gutter_enabled {
            return None;
        }
        self.git_gutter_entries.get(&buffer_id)?.marks.as_ref()
    }

    /// Markers for the visible rows starting at `top`, one entry per row.
    pub(crate) fn git_gutter_row_marks(
        &self,
        buffer_id: usize,
        top: usize,
        rows: usize,
    ) -> Vec<Option<git_gutter::GutterMark>> {
        let Some(marks) = self.git_gutter_marks(buffer_id) else {
            return Vec::new();
        };
        (0..rows)
            .map(|offset| marks.get(&(top + offset)).copied())
            .collect()
    }

    fn cycle_git_status_visibility(&mut self) {
        let current_line = self.editor.current().line_col().0;
        let (text, action) = {
            let MajorMode::GitStatus(state) = &mut self.editor.current_mut().major_mode else {
                self.status = "Not in a git status buffer".to_string();
                return;
            };
            let section_titles = state
                .rows
                .iter()
                .filter_map(|row| match row {
                    crate::editor::GitStatusRow::Section { title, .. } => Some(title.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            if state.collapsed_sections.len() == section_titles.len() {
                state.collapsed_sections.clear();
                state.visible_row_indices =
                    self::git_status::visible_row_indices(&state.rows, &state.collapsed_sections);
                (
                    render_git_status_rows(&state.rows, &state.collapsed_sections),
                    "Expanded all sections",
                )
            } else {
                state.collapsed_sections = section_titles.into_iter().collect();
                state.visible_row_indices =
                    self::git_status::visible_row_indices(&state.rows, &state.collapsed_sections);
                (
                    render_git_status_rows(&state.rows, &state.collapsed_sections),
                    "Collapsed all sections",
                )
            }
        };
        self.editor.current_mut().replace_text(&text, false);
        let last_line = self.editor.current().line_count().saturating_sub(1);
        self.editor
            .current_mut()
            .set_cursor_line_col(current_line.min(last_line), 0);
        self.ensure_cursor_visible();
        self.status = action.to_string();
        if action == "Expanded all sections" {
            self.refresh_git_status();
        }
    }

    fn jump_git_status_section(&mut self, forward: bool) {
        let MajorMode::GitStatus(state) = &self.editor.current().major_mode else {
            self.status = "Not in a git status buffer".to_string();
            return;
        };
        let visible = self::git_status::visible_rows(&state.rows, &state.collapsed_sections);
        let sections = visible
            .iter()
            .enumerate()
            .filter_map(|(idx, row)| match row {
                crate::editor::GitStatusRow::Section { .. } => Some(idx),
                _ => None,
            })
            .collect::<Vec<_>>();
        if sections.is_empty() {
            self.status = "No sections in this buffer".to_string();
            return;
        }
        let current_line = self.editor.current().line_col().0;
        let target = if forward {
            sections.iter().copied().find(|line| *line > current_line)
        } else {
            sections
                .iter()
                .copied()
                .rev()
                .find(|line| *line < current_line)
        }
        .unwrap_or_else(|| {
            if forward {
                sections[0]
            } else {
                *sections.last().unwrap_or(&0)
            }
        });
        self.editor.current_mut().set_cursor_line_col(target, 0);
        self.ensure_cursor_visible();
        self.status = format!("Moved to section {}", target + 1);
    }

    fn open_git_commit_popup(&mut self) {
        self.pending_input = PendingInput::GitCommitPopup;
        self.status = "Git commit actions".to_string();
    }

    fn open_git_branch_popup(&mut self) {
        self.pending_input = PendingInput::GitBranchPopup;
        self.status = "Git branch actions".to_string();
    }

    fn open_git_remote_popup(&mut self) {
        self.pending_input = PendingInput::GitRemotePopup;
        self.status = "Git remote actions".to_string();
    }

    fn checkout_previous_branch_from_git_status(&mut self) {
        let Some(repo_root) = self.current_git_status_repo_root() else {
            self.status = "No active repository".to_string();
            return;
        };
        self.request_git_destructive_action(
            repo_root,
            Vec::new(),
            "checkout replaces the index and worktree with the previous branch",
            GitDestructiveAction::CheckoutPrevious,
        );
    }

    fn delete_branch_from_git_status(&mut self) {
        let Some(repo_root) = self.current_git_status_repo_root() else {
            self.status = "No active repository".to_string();
            return;
        };
        let Some(GitTarget::Branch { name, current }) = self.current_git_status_target() else {
            self.status = "Select a branch row to delete".to_string();
            return;
        };
        if current {
            self.status = "Cannot delete the currently checked out branch".to_string();
            return;
        }
        self.request_git_destructive_action(
            repo_root,
            Vec::new(),
            "deleting a branch can make unmerged commits difficult to recover",
            GitDestructiveAction::DeleteBranch(name),
        );
    }

    fn merge_selected_branch_from_git_status(&mut self) {
        let Some(repo_root) = self.current_git_status_repo_root() else {
            self.status = "No active repository".to_string();
            return;
        };
        let Some(GitTarget::Branch { name, current }) = self.current_git_status_target() else {
            self.status = "Select a branch row to merge".to_string();
            return;
        };
        if current {
            self.status = "Cannot merge the current branch into itself".to_string();
            return;
        }
        let worker_root = repo_root.clone();
        self.launch_git_operation(repo_root, "Merging branch", move || {
            git_merge_branch_repo(&worker_root, &name).map_err(|err| format!("Merge failed: {err}"))
        });
    }

    fn launch_git_operation<F>(&mut self, repo_root: PathBuf, loading: &str, operation: F)
    where
        F: FnOnce() -> std::result::Result<String, String> + Send + 'static,
    {
        self.git_operation_generation = self.git_operation_generation.wrapping_add(1);
        let generation = self.git_operation_generation;
        self.status = format!("{loading}…");
        #[cfg(test)]
        {
            let result = operation();
            self.apply_git_operation_result(generation, repo_root, result);
        }
        #[cfg(not(test))]
        {
            let tx = self.app_event_tx.clone();
            std::thread::spawn(move || {
                let result = operation();
                let _ = tx.send(AppEvent::GitOperationReady {
                    generation,
                    repo_root,
                    result,
                });
            });
        }
    }

    fn apply_git_operation_result(
        &mut self,
        generation: u64,
        repo_root: PathBuf,
        result: std::result::Result<String, String>,
    ) -> bool {
        if generation != self.git_operation_generation {
            return false;
        }
        match result {
            Ok(status) => self.start_git_status_refresh_with_status(repo_root, false, Some(status)),
            Err(err) => self.status = err,
        }
        true
    }

    fn push_current_branch_from_git_status(&mut self) {
        let Some(repo_root) = self.current_git_status_repo_root() else {
            self.status = "No active repository".to_string();
            return;
        };
        self.start_git_remote_operation(repo_root, GitRemoteOperation::Push);
    }

    fn pull_current_branch_from_git_status(&mut self) {
        let Some(repo_root) = self.current_git_status_repo_root() else {
            self.status = "No active repository".to_string();
            return;
        };
        self.start_git_remote_operation(repo_root, GitRemoteOperation::Pull);
    }

    fn start_git_remote_operation(&mut self, repo_root: PathBuf, operation: GitRemoteOperation) {
        self.git_remote_generation = self.git_remote_generation.wrapping_add(1);
        let generation = self.git_remote_generation;
        self.status = format!("Preparing {}…", operation.label());
        #[cfg(test)]
        {
            let result = git_has_http_remote(&repo_root).map_err(|err| err.to_string());
            self.apply_git_remote_probe_result(generation, repo_root, operation, result);
        }
        #[cfg(not(test))]
        {
            let tx = self.app_event_tx.clone();
            std::thread::spawn(move || {
                let result = git_has_http_remote(&repo_root).map_err(|err| err.to_string());
                let _ = tx.send(AppEvent::GitRemoteProbeReady {
                    generation,
                    repo_root,
                    operation,
                    result,
                });
            });
        }
    }

    fn apply_git_remote_probe_result(
        &mut self,
        generation: u64,
        repo_root: PathBuf,
        operation: GitRemoteOperation,
        result: std::result::Result<bool, String>,
    ) -> bool {
        if generation != self.git_remote_generation {
            return false;
        }
        match result {
            Ok(true) => self.open_git_http_username_prompt(repo_root, operation),
            Ok(false) => self.launch_git_remote_operation(repo_root, operation, None),
            Err(err) => self.status = format!("{} setup failed: {err}", operation.label()),
        }
        true
    }

    fn open_git_http_username_prompt(&mut self, repo_root: PathBuf, operation: GitRemoteOperation) {
        self.pending_git_http_auth = Some(PendingGitHttpAuth {
            repo_root,
            operation,
            username: String::new(),
        });
        self.focus = Focus::Minibuffer(MinibufferMode::GitHttpUsername);
        self.minibuffer.prompt = format!("{} HTTP username: ", operation.label());
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status = "Enter Git HTTP username and press Enter (Esc cancels)".to_string();
    }

    fn resolve_git_http_username_submit(&mut self) {
        let username = self.minibuffer.input.trim().to_string();
        if username.is_empty() {
            self.status = "Git HTTP username is required".to_string();
            return;
        }
        let Some(pending) = &mut self.pending_git_http_auth else {
            self.status = "No pending Git HTTP operation".to_string();
            self.focus = Focus::Editor;
            return;
        };
        pending.username = username;
        self.focus = Focus::Minibuffer(MinibufferMode::GitHttpPassword);
        self.minibuffer.prompt = format!("{} HTTP password: ", pending.operation.label());
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status = "Enter Git HTTP password and press Enter (Esc cancels)".to_string();
    }

    fn resolve_git_http_password_submit(&mut self) {
        let password = std::mem::take(&mut self.minibuffer.input);
        let Some(pending) = self.pending_git_http_auth.take() else {
            self.status = "No pending Git HTTP operation".to_string();
            self.focus = Focus::Editor;
            return;
        };
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.focus = Focus::Editor;
        self.launch_git_remote_operation(
            pending.repo_root,
            pending.operation,
            Some((pending.username, password)),
        );
    }

    fn launch_git_remote_operation(
        &mut self,
        repo_root: PathBuf,
        operation: GitRemoteOperation,
        credentials: Option<(String, String)>,
    ) {
        self.git_remote_generation = self.git_remote_generation.wrapping_add(1);
        let generation = self.git_remote_generation;
        self.status = format!("{} in progress…", operation.label());
        #[cfg(test)]
        let result = run_git_remote_operation(&repo_root, operation, credentials)
            .map_err(|err| err.to_string());
        #[cfg(test)]
        {
            self.apply_git_remote_result(generation, operation, result);
            return;
        }
        #[cfg(not(test))]
        {
            let tx = self.app_event_tx.clone();
            std::thread::spawn(move || {
                let result = run_git_remote_operation(&repo_root, operation, credentials)
                    .map_err(|err| err.to_string());
                let _ = tx.send(AppEvent::GitRemoteReady {
                    generation,
                    operation,
                    result,
                });
            });
        }
    }

    fn apply_git_remote_result(
        &mut self,
        generation: u64,
        operation: GitRemoteOperation,
        result: std::result::Result<String, String>,
    ) {
        if generation != self.git_remote_generation {
            return;
        }
        match result {
            Ok(summary) => {
                self.refresh_git_status();
                self.status = summary;
            }
            Err(err) => self.status = format!("{} failed: {err}", operation.label()),
        }
    }

    pub(crate) fn minibuffer_input_is_sensitive(&self) -> bool {
        matches!(
            self.focus,
            Focus::Minibuffer(MinibufferMode::GitHttpPassword)
        )
    }

    fn current_git_status_repo_root(&self) -> Option<PathBuf> {
        match &self.editor.current().major_mode {
            MajorMode::GitStatus(state) => Some(state.repo_root.clone()),
            _ => None,
        }
    }

    fn current_git_status_target(&self) -> Option<GitTarget> {
        current_git_status_row(self).and_then(git_target_for_row)
    }

    fn current_git_diff_state(&self) -> Option<crate::editor::GitDiffState> {
        match &self.editor.current().major_mode {
            MajorMode::GitDiff(state) => Some(state.clone()),
            _ => None,
        }
    }

    fn current_git_action_context(&self) -> Option<(PathBuf, GitTarget)> {
        match &self.editor.current().major_mode {
            MajorMode::GitStatus(state) => self
                .current_git_status_target()
                .map(|target| (state.repo_root.clone(), target)),
            MajorMode::GitDiff(state) => {
                Some((state.repo_root.clone(), state.source_target.clone()))
            }
            _ => None,
        }
    }

    fn open_git_status_current_item(&mut self) {
        let Some(target) = self.current_git_status_target() else {
            self.status = "No git status item at cursor".to_string();
            return;
        };
        match target {
            GitTarget::File { path, .. } => {
                let Some(repo_root) = self.current_git_status_repo_root() else {
                    self.status = "No active repository".to_string();
                    return;
                };
                let full_path = repo_root.join(path);
                match self.open_path(full_path) {
                    Ok(()) => {
                        self.focus = Focus::Editor;
                    }
                    Err(err) => {
                        self.status = format!("Failed to open file: {err}");
                        self.focus = Focus::Editor;
                    }
                }
            }
            GitTarget::Stash { .. } | GitTarget::Commit { .. } => {
                self.preview_git_status_current_item();
            }
            GitTarget::Branch { name, current } => {
                if current {
                    self.status = format!("Already on {name}");
                    return;
                }
                let Some(repo_root) = self.current_git_status_repo_root() else {
                    self.status = "No active repository".to_string();
                    return;
                };
                self.request_git_destructive_action(
                    repo_root,
                    Vec::new(),
                    "checkout replaces the index and worktree with the selected branch",
                    GitDestructiveAction::CheckoutBranch(name),
                );
            }
            GitTarget::Section { .. } => {
                self.status = "No actionable item on this row".to_string();
            }
        }
    }

    fn toggle_git_status_section(&mut self) {
        let current_line = self.editor.current().line_col().0;
        let Some(crate::editor::GitStatusRow::Section { title, .. }) =
            current_git_status_row(self).cloned()
        else {
            self.status = "No section on this row".to_string();
            return;
        };
        let should_load = match &self.editor.current().major_mode {
            MajorMode::GitStatus(state) => {
                state.collapsed_sections.contains(&title)
                    && self::git_status::is_deferred_placeholder(&state.rows, &title)
            }
            _ => false,
        };
        if should_load {
            let repo_root = self
                .current_git_status_repo_root()
                .expect("git status repository");
            let buffer_id = self.editor.current().id;
            self.git_section_generation = self.git_section_generation.wrapping_add(1);
            let generation = self.git_section_generation;
            self.status = format!("Loading {title}…");
            #[cfg(test)]
            {
                let result = self::git_status::deferred_section_rows(&repo_root, &title)
                    .map_err(|err| err.to_string());
                self.apply_git_section_result(generation, buffer_id, title, result);
                return;
            }
            #[cfg(not(test))]
            {
                let tx = self.app_event_tx.clone();
                std::thread::spawn(move || {
                    let result = self::git_status::deferred_section_rows(&repo_root, &title)
                        .map_err(|err| err.to_string());
                    let _ = tx.send(AppEvent::GitSectionReady {
                        generation,
                        buffer_id,
                        title,
                        result,
                    });
                });
                return;
            }
        }
        let (text, collapsed) = {
            let MajorMode::GitStatus(state) = &mut self.editor.current_mut().major_mode else {
                self.status = "Not in a git status buffer".to_string();
                return;
            };
            if state.collapsed_sections.contains(&title) {
                state.collapsed_sections.remove(&title);
                state.visible_row_indices =
                    self::git_status::visible_row_indices(&state.rows, &state.collapsed_sections);
                (
                    render_git_status_rows(&state.rows, &state.collapsed_sections),
                    false,
                )
            } else {
                state.collapsed_sections.insert(title.clone());
                state.visible_row_indices =
                    self::git_status::visible_row_indices(&state.rows, &state.collapsed_sections);
                (
                    render_git_status_rows(&state.rows, &state.collapsed_sections),
                    true,
                )
            }
        };
        self.editor.current_mut().replace_text(&text, false);
        let last_line = self.editor.current().line_count().saturating_sub(1);
        self.editor
            .current_mut()
            .set_cursor_line_col(current_line.min(last_line), 0);
        self.ensure_cursor_visible();
        let action = if collapsed { "Collapsed" } else { "Expanded" };
        self.status = format!("{action} {title}");
    }

    fn preview_git_status_current_item(&mut self) {
        let Some((repo_root, target)) = self.current_git_action_context() else {
            self.status = "No git status item at cursor".to_string();
            return;
        };
        self.git_preview_generation = self.git_preview_generation.wrapping_add(1);
        let generation = self.git_preview_generation;
        let origin_buffer_id = self.editor.current().id;
        self.status = "Loading diff preview…".to_string();
        #[cfg(test)]
        {
            let result = git_diff_for_target(&repo_root, &target).map_err(|err| err.to_string());
            self.apply_git_preview_result(generation, origin_buffer_id, repo_root, target, result);
            return;
        }
        #[cfg(not(test))]
        {
            let tx = self.app_event_tx.clone();
            std::thread::spawn(move || {
                let result =
                    git_diff_for_target(&repo_root, &target).map_err(|err| err.to_string());
                let _ = tx.send(AppEvent::GitPreviewReady {
                    generation,
                    origin_buffer_id,
                    repo_root,
                    target,
                    result,
                });
            });
        }
    }

    fn apply_git_preview_result(
        &mut self,
        generation: u64,
        origin_buffer_id: usize,
        repo_root: PathBuf,
        target: GitTarget,
        result: std::result::Result<(String, String), String>,
    ) -> bool {
        if generation != self.git_preview_generation || self.editor.current().id != origin_buffer_id
        {
            return false;
        }
        match result {
            Ok((name, text)) => self.open_git_diff_buffer(repo_root, target, name, text),
            Err(err) => self.status = format!("Diff preview failed: {err}"),
        }
        true
    }

    fn apply_git_section_result(
        &mut self,
        generation: u64,
        buffer_id: usize,
        title: String,
        result: std::result::Result<Vec<crate::editor::GitStatusRow>, String>,
    ) -> bool {
        if generation != self.git_section_generation || self.editor.current().id != buffer_id {
            return false;
        }
        let current_line = self.editor.current().line_col().0;
        let failed = result.as_ref().err().cloned();
        let rows = result.unwrap_or_else(|err| vec![crate::editor::GitStatusRow::Error(err)]);
        let MajorMode::GitStatus(state) = &mut self.editor.current_mut().major_mode else {
            return false;
        };
        self::git_status::replace_section_rows(&mut state.rows, &title, rows);
        state.collapsed_sections.remove(&title);
        state.visible_row_indices =
            self::git_status::visible_row_indices(&state.rows, &state.collapsed_sections);
        let text = render_git_status_rows(&state.rows, &state.collapsed_sections);
        self.editor.current_mut().replace_text(&text, false);
        let last = self.editor.current().line_count().saturating_sub(1);
        self.editor
            .current_mut()
            .set_cursor_line_col(current_line.min(last), 0);
        self.ensure_cursor_visible();
        self.status = failed
            .map(|err| format!("Failed to load {title}: {err}"))
            .unwrap_or_else(|| format!("Expanded {title}"));
        true
    }

    fn apply_git_log_result(
        &mut self,
        generation: u64,
        buffer_id: usize,
        query: String,
        result: std::result::Result<Vec<crate::editor::GitStatusRow>, String>,
    ) -> bool {
        if generation != self.git_log_generation || self.editor.current().id != buffer_id {
            return false;
        }
        let failed = result.as_ref().err().cloned();
        let rows = result.unwrap_or_else(|err| vec![crate::editor::GitStatusRow::Error(err)]);
        let MajorMode::GitStatus(state) = &mut self.editor.current_mut().major_mode else {
            return false;
        };
        self::git_status::upsert_log_search_rows(&mut state.rows, rows);
        state.collapsed_sections.remove("Log Search");
        state.visible_row_indices =
            self::git_status::visible_row_indices(&state.rows, &state.collapsed_sections);
        let text = render_git_status_rows(&state.rows, &state.collapsed_sections);
        self.editor.current_mut().replace_text(&text, false);
        if let Some(line) = text.lines().position(|line| line.contains("Log Search")) {
            self.editor.current_mut().set_cursor_line_col(line, 0);
        }
        self.ensure_cursor_visible();
        self.status = failed
            .map(|err| format!("Git log search failed: {err}"))
            .unwrap_or_else(|| {
                if query.is_empty() {
                    "Loaded Git log".to_string()
                } else {
                    format!("Git log results for {query}")
                }
            });
        true
    }

    fn open_git_diff_buffer(
        &mut self,
        repo_root: PathBuf,
        source_target: GitTarget,
        name: String,
        text: String,
    ) {
        let id = self.editor.alloc_id();
        let origin_buffer_id = Some(self.editor.current().id);
        let buffer = Buffer::git_diff(
            id,
            name.clone(),
            text,
            repo_root,
            source_target,
            origin_buffer_id,
        );
        self.editor.buffers.push(buffer);
        let idx = self.editor.buffers.len().saturating_sub(1);
        self.switch_current_buffer(idx, true);
        self.focus = Focus::Editor;
        self.center_cursor_in_view();
        self.status = format!("Opened {name}");
    }

    fn jump_git_diff_hunk(&mut self, forward: bool) {
        let Some(state) = self.current_git_diff_state() else {
            self.status = "Not in a git diff buffer".to_string();
            return;
        };
        if state.hunk_lines.is_empty() {
            self.status = "No diff hunks in this buffer".to_string();
            return;
        }
        let current_line = self.editor.current().line_col().0;
        let target = if forward {
            state
                .hunk_lines
                .iter()
                .copied()
                .find(|line| *line > current_line)
        } else {
            state
                .hunk_lines
                .iter()
                .copied()
                .rev()
                .find(|line| *line < current_line)
        }
        .unwrap_or_else(|| {
            if forward {
                state.hunk_lines[0]
            } else {
                *state.hunk_lines.last().unwrap_or(&0)
            }
        });
        self.editor.current_mut().set_cursor_line_col(target, 0);
        self.ensure_cursor_visible();
        self.status = format!("Moved to diff hunk {}", target + 1);
    }

    fn stage_git_diff_current_hunk(&mut self) {
        let Some(state) = self.current_git_diff_state() else {
            self.status = "Not in a git diff buffer".to_string();
            return;
        };
        let line = self.editor.current().line_col().0;
        self.launch_git_hunk_operation(state, line, GitHunkOperation::Stage);
    }

    fn refresh_git_diff_current_item(&mut self) {
        let Some(state) = self.current_git_diff_state() else {
            self.status = "Not in a git diff buffer".to_string();
            return;
        };
        self.git_hunk_generation = self.git_hunk_generation.wrapping_add(1);
        let generation = self.git_hunk_generation;
        let buffer_id = self.editor.current().id;
        self.status = "Refreshing diff…".to_string();
        let run = move || {
            git_diff_for_target(&state.repo_root, &state.source_target)
                .map_err(|err| err.to_string())
        };
        #[cfg(test)]
        {
            let result = run();
            self.apply_git_hunk_result(generation, buffer_id, "Refreshed diff".to_string(), result);
        }
        #[cfg(not(test))]
        {
            let tx = self.app_event_tx.clone();
            std::thread::spawn(move || {
                let result = run();
                let _ = tx.send(AppEvent::GitHunkReady {
                    generation,
                    buffer_id,
                    success_status: "Refreshed diff".to_string(),
                    result,
                });
            });
        }
    }

    fn unstage_git_diff_current_hunk(&mut self) {
        let Some(state) = self.current_git_diff_state() else {
            self.status = "Not in a git diff buffer".to_string();
            return;
        };
        let line = self.editor.current().line_col().0;
        self.launch_git_hunk_operation(state, line, GitHunkOperation::Unstage);
    }

    fn launch_git_hunk_operation(
        &mut self,
        state: crate::editor::GitDiffState,
        line: usize,
        operation: GitHunkOperation,
    ) {
        self.git_hunk_generation = self.git_hunk_generation.wrapping_add(1);
        let generation = self.git_hunk_generation;
        let buffer_id = self.editor.current().id;
        let success_status = match operation {
            GitHunkOperation::Stage => "Staged current hunk",
            GitHunkOperation::Unstage => "Unstaged current hunk",
            GitHunkOperation::Discard => "Discarded current hunk",
        }
        .to_string();
        self.status = format!("{}…", success_status.replace("ed current", "ing current"));
        let run = move || -> std::result::Result<(String, String), String> {
            let mutation = match operation {
                GitHunkOperation::Stage => {
                    git_stage_hunk(&state.repo_root, &state.source_target, line)
                }
                GitHunkOperation::Unstage => {
                    git_unstage_hunk(&state.repo_root, &state.source_target, line)
                }
                GitHunkOperation::Discard => {
                    git_discard_hunk(&state.repo_root, &state.source_target, line)
                }
            };
            mutation.map_err(|err| err.to_string())?;
            git_diff_for_target(&state.repo_root, &state.source_target)
                .map_err(|err| err.to_string())
        };
        #[cfg(test)]
        {
            let result = run();
            self.apply_git_hunk_result(generation, buffer_id, success_status, result);
        }
        #[cfg(not(test))]
        {
            let tx = self.app_event_tx.clone();
            std::thread::spawn(move || {
                let result = run();
                let _ = tx.send(AppEvent::GitHunkReady {
                    generation,
                    buffer_id,
                    success_status,
                    result,
                });
            });
        }
    }

    fn apply_git_hunk_result(
        &mut self,
        generation: u64,
        buffer_id: usize,
        success_status: String,
        result: std::result::Result<(String, String), String>,
    ) -> bool {
        if generation != self.git_hunk_generation || self.editor.current().id != buffer_id {
            return false;
        }
        match result {
            Ok((name, text)) => {
                self.editor.current_mut().name = name;
                if let MajorMode::GitDiff(state) = &mut self.editor.current_mut().major_mode {
                    state.hunk_lines = self::find_git_diff_hunk_lines(&text);
                }
                self.editor.current_mut().replace_text(&text, false);
                self.start_git_status_refresh_with_status(
                    self.current_git_diff_state().expect("diff state").repo_root,
                    false,
                    Some(success_status.clone()),
                );
                self.status = success_status;
            }
            Err(err) => self.status = format!("Git hunk operation failed: {err}"),
        }
        true
    }

    fn discard_git_diff_current_hunk(&mut self) {
        let Some(state) = self.current_git_diff_state() else {
            self.status = "Not in a git diff buffer".to_string();
            return;
        };
        let affected = match &state.source_target {
            GitTarget::File { path, .. } => vec![path.clone()],
            _ => Vec::new(),
        };
        self.request_git_destructive_action(
            state.repo_root.clone(),
            affected,
            "discard permanently overwrites the selected unstaged hunk",
            GitDestructiveAction::DiscardHunk {
                target: state.source_target.clone(),
                line: self.editor.current().line_col().0,
            },
        );
    }

    fn close_git_diff_buffer(&mut self) {
        let Some(state) = self.current_git_diff_state() else {
            self.status = "Not in a git diff buffer".to_string();
            return;
        };
        let diff_buffer_id = self.editor.current().id;
        let diff_name = self.editor.current().name.clone();
        if let Some(origin_id) = state.origin_buffer_id
            && let Some(origin_idx) = self.editor.find_buffer_index_by_id(origin_id)
        {
            self.switch_current_buffer(origin_idx, false);
            if self.remove_buffer_with_cleanup(diff_buffer_id).is_some() {
                self.normalize_panes_after_buffer_change();
            }
            self.focus = Focus::Editor;
            self.status = format!("Closed {diff_name}");
            return;
        }
        if self.remove_buffer_with_cleanup(diff_buffer_id).is_some() {
            self.normalize_panes_after_buffer_change();
            self.focus = Focus::Editor;
            self.status = format!("Closed {diff_name}");
        } else {
            self.status = "Cannot close the only remaining buffer".to_string();
        }
    }

    fn stage_git_status_current_item(&mut self) {
        let Some(target) = self.current_git_status_target() else {
            self.status = "No git status item at cursor".to_string();
            return;
        };
        let Some(repo_root) = self.current_git_status_repo_root() else {
            self.status = "No active repository".to_string();
            return;
        };
        match target {
            GitTarget::Section { title } if title == "Unstaged" => {
                self.pending_confirm = Some(PendingConfirm::GitStageAll {
                    repo_root: repo_root.clone(),
                });
                self.focus = Focus::Minibuffer(MinibufferMode::ConfirmGitStageAll);
                self.minibuffer.prompt = "Stage all unstaged changes? (y/n) ".to_string();
                self.minibuffer.input.clear();
                self.minibuffer.candidates.clear();
                self.minibuffer.selected = 0;
                self.status = "Stage all unstaged changes? Type y or n".to_string();
            }
            GitTarget::File { path, staged, .. } => {
                if staged {
                    self.status = "Row is already staged".to_string();
                    return;
                }
                let worker_root = repo_root.clone();
                self.launch_git_operation(repo_root, "Staging file", move || {
                    git_stage_path(&worker_root, &path)
                        .map(|()| "Staged file".to_string())
                        .map_err(|err| format!("Stage failed: {err}"))
                });
            }
            _ => {
                self.status = "No file on this row".to_string();
            }
        }
    }

    fn unstage_git_status_current_item(&mut self) {
        let Some(target) = self.current_git_status_target() else {
            self.status = "No git status item at cursor".to_string();
            return;
        };
        let Some(repo_root) = self.current_git_status_repo_root() else {
            self.status = "No active repository".to_string();
            return;
        };
        if let GitTarget::Stash { index, .. } = target.clone() {
            self.request_git_destructive_stash_action(
                repo_root,
                index,
                "stash apply resets the index and overwrites the listed worktree paths with stashed content",
                GitDestructiveAction::ApplyStash(index),
            );
            return;
        }
        let GitTarget::File { path, staged, .. } = target else {
            self.status = "No file on this row".to_string();
            return;
        };
        if !staged {
            self.status = "Row is not staged".to_string();
            return;
        }
        let worker_root = repo_root.clone();
        self.launch_git_operation(repo_root, "Unstaging file", move || {
            git_unstage_path(&worker_root, &path)
                .map(|()| "Unstaged file".to_string())
                .map_err(|err| format!("Unstage failed: {err}"))
        });
    }

    fn discard_git_status_current_item(&mut self) {
        let Some(target) = self.current_git_status_target() else {
            self.status = "No git status item at cursor".to_string();
            return;
        };
        let Some(repo_root) = self.current_git_status_repo_root() else {
            self.status = "No active repository".to_string();
            return;
        };
        let GitTarget::File { path, staged, .. } = target else {
            self.status = "No file on this row".to_string();
            return;
        };
        if staged {
            self.status =
                "Discard only applies to unstaged or untracked rows right now".to_string();
            return;
        }
        self.request_git_destructive_action(
            repo_root,
            vec![path.clone()],
            "discard permanently removes unstaged changes or the untracked file",
            GitDestructiveAction::DiscardPath(path),
        );
    }

    fn commit_from_git_status(&mut self) {
        let Some(repo_root) = self.current_git_status_repo_root() else {
            self.status = "No active repository".to_string();
            return;
        };
        self.open_git_commit_prompt(repo_root, false, String::new());
    }

    fn amend_from_git_status(&mut self) {
        let Some(repo_root) = self.current_git_status_repo_root() else {
            self.status = "No active repository".to_string();
            return;
        };
        let Some(GitTarget::Commit { id, .. }) = self.current_git_status_target() else {
            self.status = "Select the latest commit to amend".to_string();
            return;
        };
        match self::git_status::head_commit_message(&repo_root) {
            Ok(message) => {
                let latest = match self::git_status::head_commit_short_id(&repo_root) {
                    Ok(latest) => latest,
                    Err(err) => {
                        self.status = format!("Amend unavailable: {err}");
                        return;
                    }
                };
                if id != latest {
                    self.status = "Only the latest commit can be amended".to_string();
                    return;
                }
                self.open_git_commit_prompt(repo_root, true, message);
            }
            Err(err) => self.status = format!("Amend unavailable: {err}"),
        }
    }

    fn stash_from_git_status(&mut self) {
        let Some(repo_root) = self.current_git_status_repo_root() else {
            self.status = "No active repository".to_string();
            return;
        };
        if let Some(GitTarget::Stash { index, .. }) = self.current_git_status_target() {
            self.request_git_destructive_stash_action(
                repo_root,
                index,
                "stash pop overwrites the listed files and permanently removes the stash if apply succeeds",
                GitDestructiveAction::PopStash(index),
            );
            return;
        }
        self.open_git_stash_prompt(repo_root);
    }

    fn drop_git_status_stash(&mut self) {
        let Some(repo_root) = self.current_git_status_repo_root() else {
            self.status = "No active repository".to_string();
            return;
        };
        let Some(GitTarget::Stash { index, .. }) = self.current_git_status_target() else {
            self.status = "Select a stash to drop".to_string();
            return;
        };
        self.request_git_destructive_stash_action(
            repo_root,
            index,
            "drop permanently removes the selected stash without applying it",
            GitDestructiveAction::DropStash(index),
        );
    }

    fn branch_from_git_status_stash(&mut self) {
        let Some(repo_root) = self.current_git_status_repo_root() else {
            self.status = "No active repository".to_string();
            return;
        };
        let Some(GitTarget::Stash { index, .. }) = self.current_git_status_target() else {
            self.status = "Select a stash to create a branch".to_string();
            return;
        };
        self.pending_git_stash_branch = Some(PendingGitStashBranch { repo_root, index });
        self.focus = Focus::Minibuffer(MinibufferMode::GitStashBranchName);
        self.minibuffer.prompt = format!("branch from stash@{{{index}}} ");
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status = "Type the new branch name".to_string();
    }

    fn resolve_git_commit_submit(&mut self) {
        let message = self.minibuffer.input.trim().to_string();
        if message.is_empty() {
            self.status = "Expected commit message".to_string();
            return;
        }
        let Some(pending) = self.pending_git_commit.take() else {
            self.status = "No pending git commit".to_string();
            self.focus = Focus::Editor;
            return;
        };
        self.focus = Focus::Editor;
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;

        if pending.amend {
            let files = self.current_git_changed_paths();
            self.request_git_destructive_action(
                pending.repo_root,
                files,
                "amend replaces the current HEAD commit and rewrites its commit identity",
                GitDestructiveAction::Amend { message },
            );
            return;
        }
        let repo_root = pending.repo_root;
        let worker_root = repo_root.clone();
        self.launch_git_operation(repo_root, "Committing changes", move || {
            git_commit_repo(&worker_root, &message)
                .map(|commit_id| format!("Committed {commit_id}"))
                .map_err(|err| format!("Commit failed: {err}"))
        });
    }

    fn resolve_git_stash_submit(&mut self) {
        let message = self.minibuffer.input.trim().to_string();
        let Some(pending) = self.pending_git_stash.take() else {
            self.status = "No pending git stash".to_string();
            self.focus = Focus::Editor;
            return;
        };
        let files = self.current_git_changed_paths();
        self.request_git_destructive_action(
            pending.repo_root,
            files,
            "stash saves tracked changes then resets those files to HEAD",
            GitDestructiveAction::StashPush { message },
        );
    }

    fn resolve_git_log_search_submit(&mut self) {
        let query = self.minibuffer.input.trim().to_string();
        self.focus = Focus::Editor;
        self.minibuffer.input.clear();
        let Some(repo_root) = self.current_git_status_repo_root() else {
            self.status = "Git status buffer was closed".to_string();
            return;
        };
        let buffer_id = self.editor.current().id;
        self.git_log_generation = self.git_log_generation.wrapping_add(1);
        let generation = self.git_log_generation;
        self.status = if query.is_empty() {
            "Loading Git log…".to_string()
        } else {
            format!("Searching Git log for {query}…")
        };
        #[cfg(test)]
        {
            let result =
                self::git_status::search_log(&repo_root, &query).map_err(|err| err.to_string());
            self.apply_git_log_result(generation, buffer_id, query, result);
            return;
        }
        #[cfg(not(test))]
        {
            let tx = self.app_event_tx.clone();
            std::thread::spawn(move || {
                let result =
                    self::git_status::search_log(&repo_root, &query).map_err(|err| err.to_string());
                let _ = tx.send(AppEvent::GitLogReady {
                    generation,
                    buffer_id,
                    query,
                    result,
                });
            });
        }
    }

    fn resolve_git_stash_branch_submit(&mut self) {
        let name = self.minibuffer.input.trim().to_string();
        if name.is_empty() {
            self.status = "Expected branch name".to_string();
            return;
        }
        let Some(pending) = self.pending_git_stash_branch.take() else {
            self.status = "No pending stash branch".to_string();
            self.focus = Focus::Editor;
            return;
        };
        self.request_git_destructive_stash_action(
            pending.repo_root,
            pending.index,
            "branch-from-stash checks out the stash base, applies it, and drops the stash on success",
            GitDestructiveAction::BranchFromStash {
                index: pending.index,
                name,
            },
        );
    }

    fn resolve_git_branch_submit(&mut self) {
        let name = self.minibuffer.input.trim().to_string();
        if name.is_empty() {
            self.status = "Expected branch name".to_string();
            return;
        }
        let Some(pending) = self.pending_git_branch_create.take() else {
            self.status = "No pending git branch".to_string();
            self.focus = Focus::Editor;
            return;
        };
        self.request_git_destructive_action(
            pending.repo_root,
            Vec::new(),
            "checkout changes HEAD and replaces the index and worktree",
            GitDestructiveAction::CreateBranchAndCheckout(name),
        );
    }

    fn resolve_git_stage_all_confirmation(&mut self, confirm: bool) {
        let Some(PendingConfirm::GitStageAll { repo_root }) = self.pending_confirm.take() else {
            self.status = "No pending stage-all operation".to_string();
            self.focus = Focus::Editor;
            return;
        };
        self.focus = Focus::Editor;
        if !confirm {
            self.status = "Stage all cancelled".to_string();
            return;
        }
        let worker_root = repo_root.clone();
        self.launch_git_operation(repo_root, "Staging all unstaged changes", move || {
            self::git_status::stage_all_unstaged_paths(&worker_root)
                .map(|count| format!("Staged {count} unstaged path(s)"))
                .map_err(|err| format!("Stage all failed: {err}"))
        });
    }

    fn resolve_git_destructive_confirmation(&mut self, confirm: bool) {
        let Some(PendingConfirm::GitDestructive(pending)) = self.pending_confirm.take() else {
            self.status = "No pending destructive Git operation".to_string();
            self.focus = Focus::Editor;
            return;
        };
        self.focus = Focus::Editor;
        if !confirm {
            self.status = "Git operation cancelled".to_string();
            return;
        }
        let repo_root = pending.repo_root;
        match pending.action {
            GitDestructiveAction::DiscardPath(path) => {
                let worker_root = repo_root.clone();
                self.launch_git_operation(repo_root, "Discarding file changes", move || {
                    git_discard_path(&worker_root, &path)
                        .map(|()| format!("Discarded {}", path.display()))
                        .map_err(|err| format!("Discard failed: {err}"))
                });
            }
            GitDestructiveAction::DiscardHunk { target, line } => {
                let Some(mut state) = self.current_git_diff_state() else {
                    self.status = "Diff buffer was closed".to_string();
                    return;
                };
                state.repo_root = repo_root;
                state.source_target = target;
                self.launch_git_hunk_operation(state, line, GitHunkOperation::Discard);
            }
            GitDestructiveAction::RevertFileHunk {
                buffer_id,
                revision,
                path,
                line,
            } => {
                let still_current = self.editor.current().id == buffer_id
                    && self.editor.current().text_revision == revision
                    && !self.editor.current().dirty;
                if !still_current {
                    self.status = "File changed while confirmation was open; hunk revert cancelled"
                        .to_string();
                    return;
                }
                self.launch_git_file_hunk_at(
                    buffer_id, revision, repo_root, path, line, false, true,
                );
            }
            GitDestructiveAction::DeleteBranch(name) => {
                let worker_root = repo_root.clone();
                self.launch_git_operation(repo_root, "Deleting branch", move || {
                    git_delete_branch_repo(&worker_root, &name)
                        .map(|()| format!("Deleted branch {name}"))
                        .map_err(|err| format!("Delete branch failed: {err}"))
                });
            }
            GitDestructiveAction::CheckoutBranch(name) => {
                let worker_root = repo_root.clone();
                self.launch_git_operation(repo_root, "Checking out branch", move || {
                    git_checkout_branch_repo(&worker_root, &name)
                        .map(|()| format!("Checked out {name}"))
                        .map_err(|err| format!("Checkout failed: {err}"))
                });
            }
            GitDestructiveAction::CheckoutPrevious => {
                let worker_root = repo_root.clone();
                self.launch_git_operation(repo_root, "Checking out previous branch", move || {
                    git_checkout_previous_branch_repo(&worker_root)
                        .map(|name| format!("Checked out previous branch {name}"))
                        .map_err(|err| format!("Checkout previous branch failed: {err}"))
                });
            }
            GitDestructiveAction::CreateBranchAndCheckout(name) => {
                let worker_root = repo_root.clone();
                self.launch_git_operation(repo_root, "Creating branch", move || {
                    git_create_branch_and_checkout_repo(&worker_root, &name)
                        .map(|()| format!("Created and checked out {name}"))
                        .map_err(|err| format!("Branch create failed: {err}"))
                });
            }
            GitDestructiveAction::StashPush { message } => {
                let worker_root = repo_root.clone();
                self.launch_git_operation(repo_root, "Saving stash", move || {
                    self::git_status::stash_push_repo(&worker_root, Some(&message))
                        .map(|id| format!("Saved stash {id}"))
                        .map_err(|err| format!("Stash failed: {err}"))
                });
            }
            GitDestructiveAction::ApplyStash(index) => {
                let worker_root = repo_root.clone();
                self.launch_git_operation(repo_root, "Applying stash", move || {
                    self::git_status::apply_stash(&worker_root, index)
                        .map(|()| format!("Applied stash@{{{index}}}"))
                        .map_err(|err| format!("Apply stash failed: {err}"))
                });
            }
            GitDestructiveAction::PopStash(index) => {
                let worker_root = repo_root.clone();
                self.launch_git_operation(repo_root, "Popping stash", move || {
                    self::git_status::pop_stash(&worker_root, index)
                        .map(|()| format!("Popped stash@{{{index}}}"))
                        .map_err(|err| format!("Pop stash failed: {err}"))
                });
            }
            GitDestructiveAction::DropStash(index) => {
                let worker_root = repo_root.clone();
                self.launch_git_operation(repo_root, "Dropping stash", move || {
                    self::git_status::drop_stash(&worker_root, index)
                        .map(|()| format!("Dropped stash@{{{index}}}"))
                        .map_err(|err| format!("Drop stash failed: {err}"))
                });
            }
            GitDestructiveAction::BranchFromStash { index, name } => {
                let worker_root = repo_root.clone();
                self.launch_git_operation(repo_root, "Creating branch from stash", move || {
                    self::git_status::branch_from_stash(&worker_root, index, &name)
                        .map(|()| format!("Created {name} from stash@{{{index}}}"))
                        .map_err(|err| format!("Branch from stash failed: {err}"))
                });
            }
            GitDestructiveAction::Amend { message } => {
                let worker_root = repo_root.clone();
                self.launch_git_operation(repo_root, "Amending HEAD", move || {
                    self::git_status::amend_head_commit_repo(&worker_root, &message)
                        .map(|commit_id| format!("Amended {commit_id}"))
                        .map_err(|err| format!("Amend failed: {err}"))
                });
            }
        }
    }

    fn apply_git_branches_result(
        &mut self,
        generation: u64,
        repo_root: PathBuf,
        result: std::result::Result<Vec<git_status::BranchEntry>, String>,
    ) -> bool {
        if generation != self.git_branches_generation
            || !matches!(
                self.focus,
                Focus::Minibuffer(MinibufferMode::GitBranchCheckout)
            )
            || self.current_git_status_repo_root().as_ref() != Some(&repo_root)
        {
            return false;
        }
        match result {
            Ok(branches) => {
                self.git_branch_candidates_cache = branches
                    .into_iter()
                    .filter(|branch| !branch.current)
                    .map(|branch| Candidate {
                        label: branch.name.clone(),
                        annotation: "local branch".to_string(),
                        action: CandidateAction::GitBranchCheckout {
                            repo_root: repo_root.clone(),
                            name: branch.name,
                        },
                    })
                    .collect();
                self.refresh_minibuffer_state(MinibufferMode::GitBranchCheckout);
                self.status = "Select a branch to checkout".to_string();
            }
            Err(err) => self.status = format!("Branch list failed: {err}"),
        }
        true
    }

    fn git_branch_checkout_candidates(&self, _repo_root: &Path) -> Vec<Candidate> {
        self.git_branch_candidates_cache.iter().cloned().collect()
    }

    fn poll_terminal_sessions(&mut self) -> bool {
        let mut buffer_ids = self.terminal_sessions.keys().copied().collect::<Vec<_>>();
        buffer_ids.sort_unstable();
        if !buffer_ids.is_empty() {
            let start = self.terminal_poll_cursor % buffer_ids.len();
            buffer_ids.rotate_left(start);
            self.terminal_poll_cursor = (start + 1) % buffer_ids.len();
        }
        let pending = buffer_ids
            .iter()
            .map(|id| {
                self.terminal_sessions
                    .get(id)
                    .map(TerminalSession::pending_output_len)
                    .unwrap_or(0)
            })
            .collect::<Vec<_>>();
        let allowances = fair_terminal_allowances(
            &pending,
            TERMINAL_GLOBAL_BYTE_BUDGET,
            TERMINAL_SESSION_QUANTUM,
        );
        let mut changed = false;
        let mut active_updated = false;
        let mut terminal_outcomes = Vec::new();
        for (buffer_id, allowance) in buffer_ids.into_iter().zip(allowances) {
            let Some(session) = self.terminal_sessions.get_mut(&buffer_id) else {
                continue;
            };
            if !session.poll(allowance) {
                continue;
            }
            changed = true;
            let Some(idx) = self.editor.find_buffer_index_by_id(buffer_id) else {
                continue;
            };
            terminal_exited_state(&mut self.editor.buffers[idx], session.exited());
            if self.editor.current().id == buffer_id {
                active_updated = true;
            }
            if let Some(failure) = session.failure() {
                terminal_outcomes.push(format!(
                    "Terminal failure ({}): {failure}",
                    self.editor.buffers[idx].name
                ));
            } else if session.exited() {
                terminal_outcomes.push(format!(
                    "Terminal exited: {}",
                    self.editor.buffers[idx].name
                ));
            }
        }
        if active_updated {
            self.ensure_cursor_visible();
        }
        if changed {
            self.last_terminal_activity = Some(Instant::now());
        }
        if let Some(outcome) = terminal_outcomes.into_iter().last() {
            self.status = outcome;
        }
        changed
    }

    fn event_poll_ms(&self) -> u64 {
        if self
            .terminal_sessions
            .values()
            .any(|session| !session.exited())
            && self
                .last_terminal_activity
                .map(|last| last.elapsed() >= Duration::from_millis(RECENT_TERMINAL_ACTIVITY_MS))
                .unwrap_or(true)
        {
            IDLE_TERMINAL_POLL_MS
        } else {
            POLL_MS
        }
    }

    fn terminal_session_for_current_buffer(&mut self) -> Option<&mut TerminalSession> {
        let buffer_id = self.editor.current().id;
        self.terminal_sessions.get_mut(&buffer_id)
    }

    pub(crate) fn terminal_view_for_buffer(&self, buffer_id: usize) -> Option<&TerminalView> {
        self.terminal_sessions
            .get(&buffer_id)
            .map(TerminalSession::view)
    }

    pub(crate) fn terminal_visible_cells(
        &self,
        buffer_id: usize,
        width: usize,
        height: usize,
        start: usize,
        left: usize,
    ) -> Vec<Vec<Option<terminal::VisibleCell>>> {
        self.terminal_sessions
            .get(&buffer_id)
            .map(|session| session.visible_cells(width, height, start, left))
            .unwrap_or_default()
    }

    /// Return a bounded terminal cell grid for native frontend rendering.
    pub fn terminal_cells_for_frontend(
        &self,
        buffer_id: usize,
        width: usize,
        height: usize,
        start: usize,
        left: usize,
    ) -> Vec<Vec<Option<VisibleCell>>> {
        self.terminal_visible_cells(buffer_id, width.min(512), height.min(256), start, left)
    }

    /// The live terminal's cell dimensions, independent of the pane's editor
    /// viewport dimensions.
    pub fn terminal_grid_for_frontend(&self, buffer_id: usize) -> Option<(usize, usize)> {
        self.terminal_sessions
            .get(&buffer_id)
            .map(TerminalSession::grid_size)
    }

    /// Bounded, frontend-neutral text projection of the current terminal
    /// viewport. GUI frontends use their measured cell grid for production
    /// rendering; this convenience API is intended for bounded previews.
    pub fn terminal_preview_lines(
        &self,
        buffer_id: usize,
        width: usize,
        height: usize,
    ) -> Vec<String> {
        self.terminal_visible_cells(buffer_id, width.min(512), height.min(256), 0, 0)
            .into_iter()
            .map(|row| {
                row.into_iter()
                    .map(|cell| cell.map_or(' ', |cell| cell.ch))
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect()
    }

    pub(crate) fn terminal_cursor_for_buffer(&self, buffer_id: usize) -> Option<(usize, usize)> {
        self.terminal_view_for_buffer(buffer_id)
            .map(|view| (view.cursor_row, view.cursor_col))
    }

    pub fn terminal_cursor_for_frontend(&self, buffer_id: usize) -> Option<(usize, usize)> {
        self.terminal_cursor_for_buffer(buffer_id)
    }

    pub fn terminal_mouse_tracking_for_frontend(
        &self,
        buffer_id: usize,
    ) -> Option<TerminalMouseTracking> {
        self.terminal_view_for_buffer(buffer_id)
            .map(|view| view.mouse_tracking)
    }

    pub fn forward_terminal_mouse_event(
        &mut self,
        buffer_id: usize,
        revision: u64,
        event: TerminalMouseEvent,
    ) -> bool {
        let buffer = self.editor.current();
        if !matches!(self.focus, Focus::Editor)
            || !buffer.is_terminal_mode()
            || buffer.id != buffer_id
            || buffer.text_revision != revision
        {
            return false;
        }
        let Some(session) = self.terminal_sessions.get_mut(&buffer_id) else {
            return false;
        };
        if let Err(error) = session.send_mouse_event(event) {
            self.status = format!("Terminal mouse input failed: {error}");
        }
        true
    }

    pub(crate) fn terminal_line_count_for_buffer(&self, buffer_id: usize) -> Option<usize> {
        self.terminal_view_for_buffer(buffer_id)
            .map(|view| view.line_count)
    }

    /// Scrollback state, but only while it belongs to the focused buffer.
    fn terminal_scrollback_state(&self) -> Option<TerminalScrollbackState> {
        let state = self.terminal_scrollback?;
        (state.buffer_id == self.editor.current().id).then_some(state)
    }

    pub(crate) fn terminal_scrollback_is_active(&self) -> bool {
        self.terminal_scrollback_state().is_some()
    }

    /// Inclusive highlighted line range for `buffer_id`, for rendering.
    pub(crate) fn terminal_scrollback_selection(&self, buffer_id: usize) -> Option<(usize, usize)> {
        let state = self.terminal_scrollback?;
        (state.buffer_id == buffer_id).then(|| state.selection())
    }

    pub fn terminal_scrollback_selection_for_frontend(
        &self,
        buffer_id: usize,
    ) -> Option<(usize, usize)> {
        self.terminal_scrollback_selection(buffer_id)
    }

    pub fn terminal_scrollback_active_for_frontend(&self) -> bool {
        self.terminal_scrollback_is_active()
    }

    pub fn place_terminal_scrollback_cursor(
        &mut self,
        buffer_id: usize,
        revision: u64,
        row: usize,
        selecting: bool,
    ) -> bool {
        let buffer = self.editor.current();
        if !matches!(self.focus, Focus::Editor)
            || !buffer.is_terminal_mode()
            || buffer.id != buffer_id
            || buffer.text_revision != revision
            || !self.terminal_scrollback_is_active()
        {
            return false;
        }
        let last = self.terminal_scrollback_last_line();
        let Some(state) = self.terminal_scrollback.as_mut() else {
            return false;
        };
        if selecting {
            state.anchor_line.get_or_insert(state.cursor_line);
        } else {
            state.anchor_line = None;
        }
        state.cursor_line = row.min(last);
        self.ensure_terminal_scrollback_visible();
        true
    }

    /// Absolute row at the top of the GUI terminal viewport. Follow live output
    /// by default; center an active scrollback selection when one is present.
    pub fn terminal_viewport_start_for_frontend(&self, buffer_id: usize, height: usize) -> usize {
        let height = height.max(1);
        let last_start = self
            .terminal_line_count_for_buffer(buffer_id)
            .unwrap_or(height)
            .saturating_sub(height);
        self.terminal_scrollback_selection(buffer_id)
            .map(|(start, _)| start.saturating_sub(height / 2).min(last_start))
            .unwrap_or(last_start)
    }

    fn enter_terminal_scrollback(&mut self) {
        if !self.editor.current().is_terminal_mode() {
            self.status = "Current buffer is not a terminal buffer".to_string();
            return;
        }
        let buffer_id = self.editor.current().id;
        if self.terminal_scrollback_is_active() {
            return;
        }
        let cursor_line = self
            .terminal_cursor_for_buffer(buffer_id)
            .map(|(line, _)| line)
            .unwrap_or(0);
        self.terminal_scrollback = Some(TerminalScrollbackState {
            buffer_id,
            cursor_line,
            anchor_line: None,
        });
        self.ensure_terminal_scrollback_visible();
        self.status = TERMINAL_SCROLLBACK_HINT.to_string();
    }

    fn exit_terminal_scrollback(&mut self) {
        if self.terminal_scrollback.take().is_none() {
            return;
        }
        self.ensure_cursor_visible();
        self.status = "Terminal live input".to_string();
    }

    fn terminal_scrollback_last_line(&self) -> usize {
        let Some(state) = self.terminal_scrollback else {
            return 0;
        };
        self.terminal_line_count_for_buffer(state.buffer_id)
            .unwrap_or(1)
            .saturating_sub(1)
    }

    fn move_terminal_scrollback(&mut self, delta: isize) {
        let last = self.terminal_scrollback_last_line();
        let Some(state) = self.terminal_scrollback.as_mut() else {
            return;
        };
        let current = state.cursor_line as isize;
        let target = current.saturating_add(delta).clamp(0, last as isize);
        state.cursor_line = target as usize;
        self.ensure_terminal_scrollback_visible();
    }

    fn goto_terminal_scrollback_edge(&mut self, end: bool) {
        let last = self.terminal_scrollback_last_line();
        let Some(state) = self.terminal_scrollback.as_mut() else {
            return;
        };
        state.cursor_line = if end { last } else { 0 };
        self.ensure_terminal_scrollback_visible();
    }

    fn toggle_terminal_scrollback_selection(&mut self) {
        let Some(state) = self.terminal_scrollback.as_mut() else {
            return;
        };
        if state.anchor_line.is_some() {
            state.anchor_line = None;
            self.status = "Terminal selection cleared".to_string();
        } else {
            state.anchor_line = Some(state.cursor_line);
            self.status = "Terminal selection started".to_string();
        }
    }

    fn ensure_terminal_scrollback_visible(&mut self) {
        let Some(state) = self.terminal_scrollback else {
            return;
        };
        if state.buffer_id != self.editor.current().id {
            return;
        }
        let rows = self.viewport_rows.max(1);
        let top = self.active_viewport_top();
        if state.cursor_line < top {
            self.set_active_viewport_top(state.cursor_line);
        } else if state.cursor_line >= top + rows {
            self.set_active_viewport_top(state.cursor_line + 1 - rows);
        }
    }

    /// Copies the scrollback selection, or the visible screen when nothing is
    /// selected, into both the editor clipboard and the OS clipboard.
    fn copy_terminal_selection(&mut self) {
        if !self.editor.current().is_terminal_mode() {
            self.status = "Current buffer is not a terminal buffer".to_string();
            return;
        }
        let buffer_id = self.editor.current().id;
        // Only an anchored scrollback selection counts; the bare scrollback
        // cursor row is navigation feedback, not a selection.
        let selected = self
            .terminal_scrollback_state()
            .filter(|state| state.anchor_line.is_some())
            .map(|state| state.selection());
        let (start, end) = match selected {
            Some(range) => range,
            None => {
                let top = self.active_viewport_top();
                (top, top + self.viewport_rows.max(1) - 1)
            }
        };
        let count = end.saturating_sub(start) + 1;
        let mut lines = {
            let Some(session) = self.terminal_sessions.get(&buffer_id) else {
                self.status = "Terminal session is not available".to_string();
                return;
            };
            session.text_lines(start, count)
        };
        while lines.last().is_some_and(|line| line.trim().is_empty()) {
            lines.pop();
        }
        if lines.is_empty() {
            self.status = "Nothing to copy from the terminal".to_string();
            return;
        }
        let copied = lines.len();
        let text = lines.join("\n");
        self.clipboard.text.set_plain(text.clone());
        match self.write_system_clipboard(&text) {
            Ok(()) => self.status = format!("Copied {copied} terminal line(s)"),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                self.status =
                    format!("Copied {copied} terminal line(s); system clipboard tool not found");
            }
            Err(err) => self.status = format!("Terminal copy failed: {err}"),
        }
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

        if self.frontend_async_file_loading && path.exists() {
            #[cfg(not(test))]
            {
                self.request_file_open(path, focus_editor);
                return Ok(());
            }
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

    fn request_file_open(&mut self, path: PathBuf, focus_editor: bool) {
        self.file_open_generation = self.file_open_generation.wrapping_add(1);
        let generation = self.file_open_generation;
        let buffer_id = self.editor.alloc_id();
        let origin_buffer_id = self.editor.current().id;
        self.pending_file_open_paths
            .insert(path.clone(), generation);
        self.status = format!("Loading {}…", path.display());

        let tx = self.app_event_tx.clone();
        std::thread::spawn(move || {
            let result =
                Buffer::from_path(buffer_id, path.clone()).map_err(|error| error.to_string());
            let _ = tx.send(AppEvent::FileOpenReady {
                generation,
                buffer_id,
                origin_buffer_id,
                path,
                result,
            });
        });
        if focus_editor {
            self.focus = Focus::Editor;
        }
    }

    fn apply_file_open_result(
        &mut self,
        generation: u64,
        buffer_id: usize,
        origin_buffer_id: usize,
        path: PathBuf,
        result: std::result::Result<Buffer, String>,
    ) -> bool {
        if self.pending_file_open_paths.get(&path) != Some(&generation) {
            return false;
        }
        self.pending_file_open_paths.remove(&path);
        let definition_target = if self
            .pending_definition_target
            .as_ref()
            .is_some_and(|target| target.generation == generation)
        {
            self.pending_definition_target.take()
        } else {
            None
        };
        let activate = generation == self.file_open_generation
            && definition_target
                .as_ref()
                .is_none_or(|target| target.origin.matches(self))
            && self.editor.current().id == origin_buffer_id;
        let buffer = match result {
            Ok(buffer) => buffer,
            Err(error) => {
                if activate {
                    self.status = format!("Open {} failed: {error}", path.display());
                }
                return activate;
            }
        };
        if buffer.id != buffer_id || buffer.path.as_deref() != Some(path.as_path()) {
            return false;
        }

        let index = if let Some(existing) = self.editor.find_buffer_by_path(&path) {
            existing
        } else {
            self.editor.add_buffer(buffer)
        };
        if activate {
            self.switch_current_buffer(index, true);
            self.clear_selection();
            self.ensure_lsp_for_current_path();
            self.sync_current_lsp_open();
            self.set_active_viewport_top(0);
            self.set_active_viewport_left(0);
            self.ensure_cursor_visible();
            self.focus = Focus::Editor;
            self.status = format!("Opened {}", path.display());
            if let Some(target) = definition_target {
                self.finish_definition_jump(target.location);
            }
        }
        true
    }

    fn preview_find_path(&mut self, path: impl AsRef<Path>) -> Result<()> {
        self.request_find_preview(normalize_path(path.as_ref(), &self.root_dir));
        Ok(())
    }

    fn drop_find_preview_buffer(&mut self) {
        self.cancel_find_preview_request();
        let Some(id) = self.find_preview_buffer_id.take() else {
            return;
        };
        if self
            .editor
            .find_buffer_index_by_id(id)
            .is_some_and(|index| self.editor.buffers[index].dirty)
        {
            return;
        }
        if self.remove_buffer_with_cleanup(id).is_some() {
            self.normalize_panes_after_buffer_change();
            self.ensure_cursor_visible();
        }
    }

    pub(crate) fn save_current_buffer(&mut self) -> Result<()> {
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
        let paths = if search_root == self.root_dir {
            self.project_files_cache.as_ref()
        } else {
            None
        }
        .or_else(|| {
            self.project_find_cache
                .as_ref()
                .filter(|(root, _)| root == &search_root)
                .map(|(_, files)| files)
        });
        let Some(paths) = paths else {
            self.request_project_file_walk(search_root);
            return Vec::new();
        };
        let query = self.minibuffer.input.to_lowercase();
        paths
            .iter()
            .filter(|path| {
                let relative = path.strip_prefix(&search_root).unwrap_or(path);
                query.is_empty() || relative.to_string_lossy().to_lowercase().contains(&query)
            })
            // Cap the display *after* filtering, so files later in the walk
            // order stay reachable in repositories larger than the cap.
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

    fn request_project_file_walk(&mut self, root: PathBuf) {
        if self.project_find_inflight.as_ref() == Some(&root) {
            return;
        }
        let cached_root = self
            .repository_root_cache
            .get(&root)
            .cloned()
            .flatten()
            .unwrap_or_else(|| root.clone());
        if self
            .project_find_cache
            .as_ref()
            .is_some_and(|(cached, _)| cached == &cached_root)
            || (cached_root == self.root_dir && self.project_files_cache.is_some())
        {
            return;
        }
        self.project_find_generation = self.project_find_generation.wrapping_add(1);
        let generation = self.project_find_generation;
        let requested_root = root.clone();
        self.project_find_inflight = Some(requested_root.clone());

        #[cfg(test)]
        {
            let project_root =
                git_repository_root(&requested_root).unwrap_or(requested_root.clone());
            let files = walk_project_files(&project_root);
            let _ =
                self.apply_project_files_result(generation, requested_root, project_root, files);
        }

        #[cfg(not(test))]
        {
            let tx = self.app_event_tx.clone();
            std::thread::spawn(move || {
                let root =
                    git_repository_root(&requested_root).unwrap_or_else(|| requested_root.clone());
                let files = walk_project_files(&root);
                let _ = tx.send(AppEvent::ProjectFilesReady {
                    generation,
                    requested_root,
                    root,
                    files,
                });
            });
        }
    }

    fn apply_project_files_result(
        &mut self,
        generation: u64,
        requested_root: PathBuf,
        root: PathBuf,
        files: Vec<PathBuf>,
    ) -> bool {
        if generation != self.project_find_generation
            || self.project_find_inflight.as_ref() != Some(&requested_root)
        {
            return false;
        }
        self.project_find_inflight = None;
        self.repository_root_cache.insert(
            requested_root.clone(),
            (root != requested_root).then(|| root.clone()),
        );
        if root == self.root_dir {
            self.project_files_cache = Some(files.clone());
        }
        self.project_find_cache = Some((root.clone(), files));
        if root != requested_root {
            self.project_search_generation = self.project_search_generation.wrapping_add(1);
            self.project_search_inflight = None;
            self.project_search_pending = None;
            self.ripgrep_cache_query = None;
            self.ripgrep_cache_results.clear();
        }
        if matches!(self.focus, Focus::Minibuffer(MinibufferMode::FindFile))
            && self.working_context().search_root == root
        {
            self.refresh_candidates(MinibufferMode::FindFile);
            self.apply_minibuffer_preview(MinibufferMode::FindFile);
            true
        } else if root != requested_root
            && matches!(self.focus, Focus::Minibuffer(MinibufferMode::Ripgrep))
        {
            let query = self.minibuffer.input.trim().to_string();
            self.request_project_search(query);
            true
        } else {
            false
        }
    }

    /// Non-blocking entry point for `consult-ripgrep`. Returns whatever results
    /// are already cached and schedules a background search when the query has
    /// changed. Fresh results arrive through `AppEvent::ProjectSearchReady`.
    fn ripgrep_candidates(&mut self) -> Vec<Candidate> {
        let pattern = self.minibuffer.input.trim().to_string();
        if pattern.len() < 2 {
            self.ripgrep_cache_query = None;
            self.ripgrep_cache_results.clear();
            self.project_search_pending = None;
            return Vec::new();
        }
        if self.ripgrep_cache_query.as_deref() == Some(pattern.as_str()) {
            return self.ripgrep_cache_results.clone();
        }
        let root = self.working_context().search_root;
        self.request_project_file_walk(root);
        self.request_project_search(pattern);
        self.ripgrep_cache_results.clone()
    }

    fn request_project_search(&mut self, pattern: String) {
        if self.project_search_inflight.as_deref() == Some(pattern.as_str()) {
            return;
        }
        if self.project_search_inflight.is_some() {
            // Only the newest query is worth running once the current one lands.
            self.project_search_pending = Some(pattern);
            return;
        }
        self.launch_project_search(pattern);
    }

    fn launch_project_search(&mut self, pattern: String) {
        self.project_search_generation = self.project_search_generation.wrapping_add(1);
        let generation = self.project_search_generation;
        self.project_search_inflight = Some(pattern.clone());
        let root = self.working_context().search_root;
        let cached_files = if root == self.root_dir {
            self.project_files_cache.clone()
        } else {
            None
        };
        #[cfg(test)]
        {
            let outcome = run_project_search(&root, &pattern, cached_files);
            self.apply_project_search_result(generation, pattern, root, outcome);
        }
        #[cfg(not(test))]
        {
            let tx = self.app_event_tx.clone();
            std::thread::spawn(move || {
                let outcome = run_project_search(&root, &pattern, cached_files);
                let _ = tx.send(AppEvent::ProjectSearchReady {
                    generation,
                    query: pattern,
                    root,
                    outcome,
                });
            });
        }
    }

    /// Applies a completed background search. Stale generations are dropped so
    /// slow searches can never overwrite newer results.
    fn apply_project_search_result(
        &mut self,
        generation: u64,
        query: String,
        root: PathBuf,
        outcome: ProjectSearchOutcome,
    ) -> bool {
        if generation != self.project_search_generation {
            return false;
        }
        self.project_search_inflight = None;
        if root == self.root_dir {
            self.project_files_cache = Some(outcome.files);
        }
        self.ripgrep_cache_query = Some(query.clone());
        self.ripgrep_cache_results = outcome.results;

        let mut applied = false;
        if matches!(self.focus, Focus::Minibuffer(MinibufferMode::Ripgrep))
            && self.minibuffer.input.trim() == query
        {
            self.minibuffer.candidates = self.ripgrep_cache_results.clone();
            self.minibuffer.candidates.truncate(MAX_CANDIDATES);
            self.clamp_minibuffer_selection(MinibufferMode::Ripgrep);
            applied = true;
        }

        if let Some(pending) = self.project_search_pending.take()
            && pending != query
        {
            self.launch_project_search(pending);
        }
        applied
    }

    #[cfg(test)]
    fn project_file_paths(&mut self) -> Vec<PathBuf> {
        let search_root = self.working_context().search_root;
        if search_root == self.root_dir
            && let Some(cached) = &self.project_files_cache
        {
            return cached.clone();
        }
        let out = walk_project_files(&search_root);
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
        self.project_search_pending = None;
        self.project_search_inflight = None;
        // Bumping the generation makes any in-flight search result stale.
        self.project_search_generation = self.project_search_generation.wrapping_add(1);
    }

    fn invalidate_project_search_cache(&mut self) {
        self.invalidate_preview_caches();
        self.project_files_cache = None;
        self.project_find_cache = None;
        self.project_find_generation = self.project_find_generation.wrapping_add(1);
        self.project_find_inflight = None;
        self.invalidate_ripgrep_cache();
    }

    fn require_text_buffer(&mut self) -> bool {
        if self.editor.current().is_text_mode() {
            return true;
        }
        self.status = "Current buffer is not a text buffer".to_string();
        false
    }

    fn structural_indent_unit(&self) -> String {
        let path = self.editor.current().path.as_deref();
        let preferred = current_path_preferred_indent_unit(path);
        self.editor.current().indent_unit(preferred)
    }

    fn finish_structural_edit(&mut self, status: String) {
        self.on_current_buffer_changed();
        self.ensure_cursor_visible();
        self.status = status;
    }

    fn duplicate_current_lines(&mut self) {
        if !self.require_text_buffer() {
            return;
        }
        let count = self.editor.current_mut().duplicate_lines();
        if count == 0 {
            self.status = "Nothing to duplicate".to_string();
            return;
        }
        self.finish_structural_edit(format!("Duplicated {count} line(s)"));
    }

    fn delete_current_lines(&mut self) {
        if !self.require_text_buffer() {
            return;
        }
        let count = self.editor.current_mut().delete_lines();
        if count == 0 {
            self.status = "Nothing to delete".to_string();
            return;
        }
        self.finish_structural_edit(format!("Deleted {count} line(s)"));
    }

    fn move_current_lines(&mut self, direction: isize) {
        if !self.require_text_buffer() {
            return;
        }
        if !self.editor.current_mut().move_lines(direction) {
            self.status = if direction < 0 {
                "Already at the first line".to_string()
            } else {
                "Already at the last line".to_string()
            };
            return;
        }
        let label = if direction < 0 { "up" } else { "down" };
        self.finish_structural_edit(format!("Moved line(s) {label}"));
    }

    fn indent_current_region(&mut self) {
        if !self.require_text_buffer() {
            return;
        }
        let unit = self.structural_indent_unit();
        let count = self.editor.current_mut().indent_lines(&unit);
        if count == 0 {
            self.status = "Nothing to indent".to_string();
            return;
        }
        self.finish_structural_edit(format!("Indented {count} line(s)"));
    }

    fn dedent_current_region(&mut self) {
        if !self.require_text_buffer() {
            return;
        }
        let unit = self.structural_indent_unit();
        let count = self.editor.current_mut().dedent_lines(&unit);
        if count == 0 {
            self.status = "Nothing to dedent".to_string();
            return;
        }
        self.finish_structural_edit(format!("Dedented {count} line(s)"));
    }

    fn toggle_comment_region(&mut self) {
        if !self.require_text_buffer() {
            return;
        }
        let path = self.editor.current().path.as_deref();
        let (prefix, suffix) = comment_tokens_for_path(path);
        let buffer = self.editor.current_mut();
        let (count, uncommented) = buffer.toggle_comment_lines(prefix, suffix);
        if count == 0 {
            self.status = "Nothing to comment".to_string();
            return;
        }
        let verb = if uncommented {
            "Uncommented"
        } else {
            "Commented"
        };
        self.finish_structural_edit(format!("{verb} {count} line(s)"));
    }

    fn comment_current_line(&mut self) {
        self.toggle_comment_region();
    }

    fn working_context(&self) -> WorkingContext {
        if self.editor.current().is_dired_mode() {
            return WorkingContext {
                search_root: self.active_working_dir(),
            };
        }
        if let Some(path) = self.editor.current().path.as_deref()
            && let Some(directory) = path.parent()
        {
            #[cfg(test)]
            let search_root =
                git_repository_root(directory).unwrap_or_else(|| directory.to_path_buf());
            #[cfg(not(test))]
            let search_root = self
                .repository_root_cache
                .get(directory)
                .cloned()
                .flatten()
                .unwrap_or_else(|| directory.to_path_buf());
            return WorkingContext { search_root };
        }
        WorkingContext {
            search_root: self.root_dir.clone(),
        }
    }

    fn on_current_buffer_changed(&mut self) {
        self.invalidate_ripgrep_cache();
        self.invalidate_inline_lsp_state();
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

    fn invalidate_inline_lsp_state(&mut self) {
        self.inline_lsp.path = self.editor.current().path.clone();
        self.inline_lsp.text_revision = 0;
        self.inline_lsp.last_hint_request = None;
        self.inline_lsp.inlay_hints.clear();
        self.inline_lsp.diagnostics.clear();
        self.inline_lsp.pending_hint_request_id = None;
        self.inline_lsp.pending_hint_path = None;
        self.inline_lsp.pending_hint_revision = 0;
    }

    fn sync_current_lsp_open(&mut self) {
        if !self.editor.current().is_text_mode() {
            return;
        }
        let Some(path) = self.editor.current().path.clone() else {
            return;
        };
        self.ensure_lsp_for_current_path();
        let text = self.editor.current().text.clone();
        self.lsp.did_open(&path, language_id_for_path(&path), &text);
        self.inline_lsp.path = Some(path);
    }

    fn refresh_inline_lsp_state(&mut self, force_hints: bool) -> bool {
        if !self.editor.current().is_text_mode() {
            return self.reset_inline_lsp_state();
        }
        let Some(path) = self.editor.current().path.clone() else {
            return self.reset_inline_lsp_state();
        };
        let buffer = self.editor.current();
        let path_changed = self.inline_lsp.path.as_deref() != Some(path.as_path());
        let text_revision = buffer.text_revision;
        let mut changed = path_changed || self.inline_lsp.text_revision != text_revision;

        self.inline_lsp.path = Some(path.clone());
        self.inline_lsp.text_revision = text_revision;

        // Re-deriving the diagnostic list means cloning it out of the manager and
        // remapping every column, so only do it when the server has published
        // something new or the buffer we are mapping onto has moved.
        let diagnostics_revision = self.lsp.diagnostics_revision();
        if path_changed || self.inline_lsp.diagnostics_revision != diagnostics_revision || changed {
            self.inline_lsp.diagnostics_revision = diagnostics_revision;
            let mut diagnostics = self.lsp.diagnostics_for_path(&path);
            for diag in &mut diagnostics {
                diag.col = utf16_col_to_char_col(&buffer.text, diag.line, diag.col);
            }
            if diagnostics != self.inline_lsp.diagnostics {
                self.inline_lsp.diagnostics = diagnostics;
                changed = true;
            }
        }

        if self.lsp.current_command().is_none() {
            changed |= !self.inline_lsp.inlay_hints.is_empty();
            self.inline_lsp.inlay_hints.clear();
            self.inline_lsp.hint_range = None;
            self.inline_lsp.hint_revision = 0;
            self.inline_lsp.last_hint_request = None;
            self.inline_lsp.pending_hint_request_id = None;
            self.inline_lsp.pending_hint_path = None;
            self.inline_lsp.pending_hint_revision = 0;
            self.inline_lsp.pending_hint_range = None;
            return changed;
        }

        if let Some(request_id) = self.inline_lsp.pending_hint_request_id
            && let Some(result) = self.lsp.poll_inlay_hint_request(request_id)
        {
            self.inline_lsp.pending_hint_request_id = None;
            let request_matches = self.inline_lsp.pending_hint_path.as_deref()
                == Some(path.as_path())
                && self.inline_lsp.pending_hint_revision == text_revision;
            let requested_range = self.inline_lsp.pending_hint_range.take();
            self.inline_lsp.pending_hint_path = None;
            self.inline_lsp.pending_hint_revision = 0;
            if request_matches {
                let hints = match result {
                    Ok(mut hints) => {
                        for hint in &mut hints {
                            hint.col = utf16_col_to_char_col(&buffer.text, hint.line, hint.col);
                        }
                        hints
                    }
                    Err(_) => Vec::new(),
                };
                changed |= hints != self.inline_lsp.inlay_hints;
                self.inline_lsp.inlay_hints = hints;
                self.inline_lsp.hint_range = requested_range;
                self.inline_lsp.hint_revision = text_revision;
                self.inline_lsp.last_hint_request = Some(Instant::now());
            }
        }

        let visible = self.visible_line_range();
        let hints_cover_view = self
            .inline_lsp
            .hint_range
            .map(|(start, end)| {
                self.inline_lsp.hint_revision == text_revision
                    && start <= visible.0
                    && end >= visible.1
            })
            .unwrap_or(false);
        // Only skip the debounce for an explicit refresh. Keying it off "we have
        // no hints" made a file with none re-request on every single loop
        // iteration, hammering the server forever.
        let debounce_elapsed = self
            .inline_lsp
            .last_hint_request
            .map(|instant| instant.elapsed() >= Duration::from_millis(INLINE_HINT_DEBOUNCE_MS))
            .unwrap_or(true);
        if hints_cover_view && !force_hints {
            return changed;
        }
        if !force_hints && !debounce_elapsed {
            return changed;
        }
        if self.inline_lsp.pending_hint_request_id.is_some() {
            return changed;
        }
        if !force_hints && self.pending_lsp_change.is_some() {
            return changed;
        }

        let last_line = buffer.line_count().saturating_sub(1);
        let (start_line, end_line) = self.hint_request_range(visible, last_line);
        let end_col = self.editor.current().text.line(end_line).len_chars();
        match self
            .lsp
            .request_inlay_hints(&path, start_line, end_line, end_col)
        {
            Ok(request_id) => {
                self.inline_lsp.pending_hint_request_id = Some(request_id);
                self.inline_lsp.pending_hint_path = Some(path);
                self.inline_lsp.pending_hint_revision = text_revision;
                self.inline_lsp.pending_hint_range = Some((start_line, end_line));
            }
            Err(_) => {
                self.inline_lsp.last_hint_request = Some(Instant::now());
                changed |= !self.inline_lsp.inlay_hints.is_empty();
                self.inline_lsp.inlay_hints.clear();
                self.inline_lsp.hint_range = None;
            }
        }
        changed
    }

    fn reset_inline_lsp_state(&mut self) -> bool {
        if self.inline_lsp == InlineLspState::default() {
            return false;
        }
        self.inline_lsp = InlineLspState::default();
        true
    }

    /// Lines currently on screen in the active pane.
    fn visible_line_range(&self) -> (usize, usize) {
        let top = self.active_viewport_top();
        let last_line = self.editor.current().line_count().saturating_sub(1);
        (
            top.min(last_line),
            (top + self.viewport_rows).min(last_line),
        )
    }

    /// Widens the visible range so ordinary scrolling does not trigger a new
    /// request on every frame.
    fn hint_request_range(&self, visible: (usize, usize), last_line: usize) -> (usize, usize) {
        let start = visible.0.saturating_sub(INLINE_HINT_RANGE_MARGIN);
        let end = visible
            .1
            .saturating_add(INLINE_HINT_RANGE_MARGIN)
            .min(last_line);
        (start, end.max(start))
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
        // Rope clone is O(1); the manager diffs it against the server's copy.
        let text = self.editor.buffers[buffer_idx].text.clone();
        self.lsp.did_change(&path, pending.version, &text);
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
                .did_open(path, language_id_for_path(path), &buffer.text);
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
        match self.lsp.request_hover(&path, line, utf16_col) {
            Ok(request_id) => {
                self.pending_lsp_navigation = Some(lsp_requests::PendingNavigation::new(
                    self, request_id, false,
                ));
                self.status = "Requesting hover…".into();
            }
            Err(error) => self.status = error,
        }
        self.focus = Focus::Editor;
    }

    fn apply_lsp_hover(&mut self, result: std::result::Result<Option<String>, String>) {
        match result {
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
        self.request_completion(true);
    }

    /// Fires a completion request without waiting for the answer. Blocking here
    /// would stall every keypress on a server round trip.
    fn request_completion(&mut self, explicit: bool) {
        self.flush_pending_lsp_changes(true);
        let Some(path) = self.editor.current().path.clone() else {
            if explicit {
                self.status = "Current buffer has no file path".to_string();
            }
            return;
        };
        let buffer = self.editor.current();
        let (line, col) = buffer.line_col();
        let utf16_col = char_col_to_utf16_col(&buffer.text, line, col);
        let buffer_id = buffer.id;
        let text_revision = buffer.text_revision;
        match self.lsp.request_completion(&path, line, utf16_col) {
            Ok(request_id) => {
                self.pending_completion = Some(PendingCompletion {
                    request_id,
                    buffer_id,
                    text_revision,
                    line,
                    col: utf16_col,
                    explicit,
                });
                if explicit {
                    self.status = "Requesting completions...".to_string();
                }
            }
            Err(err) => {
                self.pending_completion = None;
                self.completion_popup = None;
                if explicit {
                    self.status = err;
                    self.focus = Focus::Editor;
                }
            }
        }
    }

    /// Applies a completion reply if one has arrived. Returns whether anything
    /// visible changed.
    fn poll_pending_completion(&mut self) -> bool {
        let Some(pending) = self.pending_completion.clone() else {
            return false;
        };
        let Some(result) =
            self.lsp
                .poll_completion_request(pending.request_id, pending.line, pending.col)
        else {
            return false;
        };
        self.pending_completion = None;

        // The reply describes a buffer state the user has already typed past.
        let buffer = self.editor.current();
        if buffer.id != pending.buffer_id || buffer.text_revision != pending.text_revision {
            return false;
        }

        match result {
            Ok(items) if items.is_empty() => {
                self.completion_popup = None;
                if pending.explicit {
                    self.status = "No completion candidates".to_string();
                    self.focus = Focus::Editor;
                }
                true
            }
            Ok(items) => {
                self.completion_popup = Some(CompletionPopupState { items, selected: 0 });
                self.status = "LSP completion".to_string();
                self.focus = Focus::Editor;
                true
            }
            Err(err) => {
                self.completion_popup = None;
                if pending.explicit {
                    self.status = err;
                    self.focus = Focus::Editor;
                }
                true
            }
        }
    }

    fn apply_completion(&mut self, item: CompletionItemData) {
        self.completion_popup = None;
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
        self.refresh_inline_lsp_state(true);
    }

    fn completion_popup_select_prev(&mut self) {
        let Some(popup) = &mut self.completion_popup else {
            return;
        };
        popup.selected = popup.selected.saturating_sub(1);
    }

    fn completion_popup_select_next(&mut self) {
        let Some(popup) = &mut self.completion_popup else {
            return;
        };
        if popup.selected + 1 < popup.items.len() {
            popup.selected += 1;
        }
    }

    fn accept_completion_popup(&mut self) {
        self.pending_completion = None;
        let Some(item) = self
            .completion_popup
            .as_ref()
            .and_then(|popup| popup.items.get(popup.selected))
            .cloned()
        else {
            self.completion_popup = None;
            return;
        };
        self.apply_completion(item);
    }

    fn close_completion_popup(&mut self) {
        // Drop any in-flight request too, so a late reply cannot reopen the popup
        // the user just dismissed.
        self.pending_completion = None;
        if self.completion_popup.take().is_some() {
            self.status = "Completion cancelled".to_string();
        }
    }

    fn refresh_completion_popup_if_visible(&mut self) {
        if self.completion_popup.is_some() && self.lsp.current_command().is_some() {
            self.request_completion(false);
        }
    }

    fn maybe_trigger_completion_popup(&mut self, ch: Option<char>) {
        let Some(ch) = ch else {
            return;
        };
        if !self.editor.current().is_text_mode() || self.editor.current().path.is_none() {
            return;
        }
        if self.lsp.current_command().is_none() {
            self.completion_popup = None;
            return;
        }
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' {
            self.request_completion(false);
        } else {
            self.pending_completion = None;
            self.completion_popup = None;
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
        match self.lsp.request_definition(&path, line, utf16_col) {
            Ok(request_id) => {
                self.pending_lsp_navigation =
                    Some(lsp_requests::PendingNavigation::new(self, request_id, true));
                self.status = "Requesting definition…".into();
            }
            Err(error) => self.status = error,
        }
        self.focus = Focus::Editor;
        // Deterministic test hooks may already contain a reply.
        #[cfg(test)]
        self.poll_lsp_navigation();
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
        self.refresh_minibuffer_state(MinibufferMode::BufferClosePicker);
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
            format!("Close {} selected buffers? (y/n) ", to_close.len())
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
            self.refresh_minibuffer_state(MinibufferMode::BufferClosePicker);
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
        self.forget_consult_line_buffer(id);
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
        self.completion_popup = None;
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
        self.request_region_expansion(None);
    }

    fn expand_region_semantic(&mut self, target: SemanticExpandTarget) {
        self.request_region_expansion(Some(target));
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
            pending.path = notes_dir.join(crate::app::agenda::note_filename_with_title(
                pending.title.as_deref(),
            ));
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
            let template = crate::app::agenda::new_note_template(
                pending.title.as_deref(),
                &pending.created_at,
            );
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
        let copied = ranges
            .into_iter()
            .map(|(start, end)| self.editor.current().text_range(start, end))
            .collect::<Vec<_>>();
        self.clipboard.text.set_segments(copied);
        let _ = self.write_system_clipboard(&self.clipboard.text.text);
        self.status = format!("Copied {} chars", self.clipboard.text.text.chars().count());
    }

    fn cut_selection(&mut self) {
        let ranges = self.selection_ranges();
        if ranges.is_empty() {
            self.status = "No selection to cut".to_string();
            return;
        }
        let copied = ranges
            .into_iter()
            .map(|(start, end)| self.editor.current().text_range(start, end))
            .collect::<Vec<_>>();
        self.clipboard.text.set_segments(copied);
        let _ = self.write_system_clipboard(&self.clipboard.text.text);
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
        let cursor_count = 1 + self.editor.current().secondary_cursors().len();
        if let Some(segments) = self.clipboard.text.segments.as_ref()
            && segments.len() == cursor_count
        {
            self.editor.current_mut().insert_strs(segments);
        } else {
            self.editor.current_mut().insert_str(&clip);
        }
        self.on_current_buffer_changed();
        self.ensure_cursor_visible();
        self.status = format!("Pasted {} chars", clip.chars().count());
    }

    /// Inserts terminal bracketed-paste text verbatim, never reinterpreted as
    /// keystrokes: no auto-paired delimiters, no completion triggers. Routing
    /// follows focus — text buffers get the text, live terminal buffers get it
    /// forwarded to the PTY, and the minibuffer treats it as prompt input.
    fn insert_pasted_text(&mut self, text: String) {
        if text.is_empty() {
            return;
        }
        match self.focus {
            Focus::Minibuffer(mode) => {
                self.minibuffer.insert_str_at_cursor(&text);
                if mode == MinibufferMode::RegexMultiCursor {
                    self.service_regex_preview();
                }
                if Self::mode_has_completions(mode) {
                    self.refresh_minibuffer_state_after_input(mode);
                }
            }
            Focus::Editor => {
                if self.editor.current().is_terminal_mode() {
                    if !self.terminal_scrollback_is_active()
                        && let Some(session) = self.terminal_session_for_current_buffer()
                    {
                        let _ = session.send_paste(&text);
                        self.status =
                            format!("Pasted {} chars into terminal", text.chars().count());
                    }
                    return;
                }
                if !self.editor.current().is_text_mode() {
                    return;
                }
                self.delete_selection_if_any();
                self.editor.current_mut().insert_str(&text);
                self.on_current_buffer_changed();
                self.ensure_cursor_visible();
            }
            Focus::Calendar(_) => {}
        }
    }

    fn copy_to_system_clipboard(&mut self) {
        let ranges = self.selection_ranges();
        let text = if ranges.is_empty() {
            self.editor.current().text.to_string()
        } else {
            ranges
                .into_iter()
                .map(|(start, end)| self.editor.current().text_range(start, end))
                .collect::<Vec<_>>()
                .join("\n")
        };
        match self.write_system_clipboard(&text) {
            Ok(()) => {
                self.clipboard.text.set_plain(text);
                self.status = format!(
                    "Copied {} chars to system clipboard",
                    self.clipboard.text.text.chars().count()
                );
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                self.status = "System clipboard tool not found".to_string();
            }
            Err(err) => {
                self.status = format!("System clipboard copy failed: {err}");
            }
        }
    }

    fn paste_from_system_clipboard(&mut self) {
        if !self.require_text_buffer() {
            return;
        }
        if self.request_frontend_clipboard_paste() {
            return;
        }
        match self.system_clipboard.read_text() {
            Ok(text) => self.insert_system_clipboard_text(text),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                self.status = "System clipboard tool not found".to_string();
            }
            Err(err) => {
                self.status = format!("System clipboard paste failed: {err}");
            }
        }
    }

    fn insert_system_clipboard_text(&mut self, text: String) {
        if text.is_empty() {
            self.status = "System clipboard is empty".to_string();
            return;
        }
        self.clipboard.text.set_plain(text.clone());
        self.delete_selection_if_any();
        self.editor.current_mut().insert_str(&text);
        self.on_current_buffer_changed();
        self.ensure_cursor_visible();
        self.refresh_completion_popup_if_visible();
        self.status = format!(
            "Pasted {} chars from system clipboard",
            text.chars().count()
        );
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

    fn file_path_at_point(&self) -> Option<PathBuf> {
        let buffer = self.editor.current();
        let (line_idx, col) = buffer.line_col();
        let mut line = buffer.text.line(line_idx).to_string();
        while matches!(line.chars().last(), Some('\n' | '\r')) {
            line.pop();
        }
        if line.is_empty() {
            return None;
        }

        let chars: Vec<char> = line.chars().collect();
        let mut idx = col.min(chars.len().saturating_sub(1));
        if !is_file_path_char(chars[idx]) {
            if idx > 0 && is_file_path_char(chars[idx - 1]) {
                idx -= 1;
            } else {
                return None;
            }
        }

        let mut start = idx;
        while start > 0 && is_file_path_char(chars[start - 1]) {
            start -= 1;
        }
        let mut end = idx + 1;
        while end < chars.len() && is_file_path_char(chars[end]) {
            end += 1;
        }
        let token: String = chars[start..end].iter().collect();
        self.resolve_file_token_at_point(token.trim_matches('.'))
    }

    fn resolve_file_token_at_point(&self, token: &str) -> Option<PathBuf> {
        let token = token.trim();
        if token.is_empty() {
            return None;
        }

        let mut raw_candidates = vec![token.to_string()];
        if let Some((prefix, suffix)) = token.rsplit_once(':')
            && !prefix.is_empty()
            && !suffix.is_empty()
            && suffix.chars().all(|ch| ch.is_ascii_digit())
        {
            raw_candidates.push(prefix.to_string());
        }

        let mut bases = Vec::new();
        if let Some(parent) = self.editor.current().path.as_deref().and_then(Path::parent) {
            bases.push(parent.to_path_buf());
        }
        if !bases.iter().any(|base| base == &self.root_dir) {
            bases.push(self.root_dir.clone());
        }

        for raw in raw_candidates {
            let expanded = expand_home_path(&raw);
            if expanded.is_absolute() {
                if expanded.exists() {
                    return Some(expanded);
                }
                continue;
            }
            for base in &bases {
                let candidate = base.join(&expanded);
                if candidate.exists() {
                    return Some(candidate);
                }
            }
            if let Some(found) = self.absolute_suffix_search(&expanded) {
                return Some(found);
            }
        }
        None
    }

    fn absolute_suffix_search(&self, token: &Path) -> Option<PathBuf> {
        let mut roots = vec![self.root_dir.clone()];
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from)
            && !roots.iter().any(|root| root == &home)
        {
            roots.push(home);
        }
        let temp = std::env::temp_dir();
        if !roots.iter().any(|root| root == &temp) {
            roots.push(temp);
        }

        for root in roots {
            for result in WalkBuilder::new(&root)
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
                if is_in_git_dir(path) {
                    continue;
                }
                if path.ends_with(token) {
                    return Some(path.to_path_buf());
                }
            }
        }
        None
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

fn is_file_path_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '/' | '\\' | '.' | '_' | '-' | '~' | ':')
}

fn expand_home_path(input: &str) -> PathBuf {
    if input == "~" {
        return std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(input));
    }
    if let Some(rest) = input.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(input)
}

#[derive(Debug, Default, PartialEq, Eq)]
struct TerminalSetupState {
    raw_mode_enabled: bool,
    alternate_screen_entered: bool,
    line_wrap_disabled: bool,
    keyboard_enhancement_pushed: bool,
    bracketed_paste_enabled: bool,
}

#[cfg(feature = "terminal-frontend")]
struct UiTerminalSession {
    terminal: Terminal<CrosstermBackend<Stdout>>,
    state: TerminalSetupState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TerminalCleanupAction {
    PopKeyboardEnhancement,
    DisableBracketedPaste,
    EnableLineWrap,
    LeaveAlternateScreen,
    DisableRawMode,
}

fn terminal_cleanup_actions(state: &TerminalSetupState) -> Vec<TerminalCleanupAction> {
    let mut actions = Vec::new();
    if state.keyboard_enhancement_pushed {
        actions.push(TerminalCleanupAction::PopKeyboardEnhancement);
    }
    if state.bracketed_paste_enabled {
        actions.push(TerminalCleanupAction::DisableBracketedPaste);
    }
    if state.line_wrap_disabled {
        actions.push(TerminalCleanupAction::EnableLineWrap);
    }
    if state.alternate_screen_entered {
        actions.push(TerminalCleanupAction::LeaveAlternateScreen);
    }
    if state.raw_mode_enabled {
        actions.push(TerminalCleanupAction::DisableRawMode);
    }
    actions
}

fn should_push_keyboard_enhancement(supported: bool) -> bool {
    supported
}

#[cfg(feature = "terminal-frontend")]
fn unwind_terminal_setup(stdout: &mut Stdout, state: &TerminalSetupState) {
    for action in terminal_cleanup_actions(state) {
        match action {
            TerminalCleanupAction::PopKeyboardEnhancement => {
                let _ = execute!(stdout, PopKeyboardEnhancementFlags);
            }
            TerminalCleanupAction::DisableBracketedPaste => {
                let _ = execute!(stdout, DisableBracketedPaste);
            }
            TerminalCleanupAction::EnableLineWrap => {
                let _ = execute!(stdout, EnableLineWrap);
            }
            TerminalCleanupAction::LeaveAlternateScreen => {
                let _ = execute!(stdout, LeaveAlternateScreen);
            }
            TerminalCleanupAction::DisableRawMode => {
                let _ = disable_raw_mode();
            }
        }
    }
}

#[cfg(feature = "terminal-frontend")]
fn setup_terminal() -> Result<UiTerminalSession> {
    let mut state = TerminalSetupState::default();
    enable_raw_mode()?;
    state.raw_mode_enabled = true;

    let mut stdout = io::stdout();
    // Mark transactional terminal states before emitting their command. A
    // failed write can be partial, so cleanup must conservatively undo it.
    state.alternate_screen_entered = true;
    if let Err(error) = execute!(stdout, EnterAlternateScreen) {
        unwind_terminal_setup(&mut stdout, &state);
        return Err(error.into());
    }

    state.line_wrap_disabled = true;
    if let Err(error) = execute!(stdout, DisableLineWrap) {
        unwind_terminal_setup(&mut stdout, &state);
        return Err(error.into());
    }

    let keyboard_enhancement_supported = match supports_keyboard_enhancement() {
        Ok(supported) => supported,
        Err(error) => {
            unwind_terminal_setup(&mut stdout, &state);
            return Err(error.into());
        }
    };
    if should_push_keyboard_enhancement(keyboard_enhancement_supported) {
        state.keyboard_enhancement_pushed = true;
        if let Err(error) = execute!(
            stdout,
            PushKeyboardEnhancementFlags(
                KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                    | KeyboardEnhancementFlags::REPORT_EVENT_TYPES
            )
        ) {
            unwind_terminal_setup(&mut stdout, &state);
            return Err(error.into());
        }
    }

    state.bracketed_paste_enabled = true;
    if let Err(error) = execute!(stdout, EnableBracketedPaste) {
        unwind_terminal_setup(&mut stdout, &state);
        return Err(error.into());
    }

    let backend = CrosstermBackend::new(stdout);
    match Terminal::new(backend) {
        Ok(terminal) => Ok(UiTerminalSession { terminal, state }),
        Err(error) => {
            let mut stdout = io::stdout();
            unwind_terminal_setup(&mut stdout, &state);
            Err(error.into())
        }
    }
}

/// The one place a `crossterm` key event becomes the neutral [`crate::keys::KeyPress`]
/// that the rest of the app (mode dispatch, macros) is built on.
#[cfg(feature = "terminal-frontend")]
fn map_key_event(key: KeyEvent) -> crate::keys::KeyPress {
    use crate::keys::{Key, KeyEventKind as NeutralKind, KeyModifiers as NeutralMods};

    let code = match key.code {
        crossterm::event::KeyCode::Char(ch) => Key::Char(ch),
        crossterm::event::KeyCode::Enter => Key::Enter,
        crossterm::event::KeyCode::Esc => Key::Esc,
        crossterm::event::KeyCode::Backspace => Key::Backspace,
        crossterm::event::KeyCode::Tab => Key::Tab,
        crossterm::event::KeyCode::BackTab => Key::BackTab,
        crossterm::event::KeyCode::Delete => Key::Delete,
        crossterm::event::KeyCode::Insert => Key::Insert,
        crossterm::event::KeyCode::Left => Key::Left,
        crossterm::event::KeyCode::Right => Key::Right,
        crossterm::event::KeyCode::Up => Key::Up,
        crossterm::event::KeyCode::Down => Key::Down,
        crossterm::event::KeyCode::Home => Key::Home,
        crossterm::event::KeyCode::End => Key::End,
        crossterm::event::KeyCode::PageUp => Key::PageUp,
        crossterm::event::KeyCode::PageDown => Key::PageDown,
        crossterm::event::KeyCode::F(n) => Key::F(n),
        _ => Key::Other,
    };
    let modifiers = NeutralMods {
        shift: key.modifiers.contains(KeyModifiers::SHIFT),
        ctrl: key.modifiers.contains(KeyModifiers::CONTROL),
        alt: key.modifiers.contains(KeyModifiers::ALT),
        super_: key.modifiers.contains(KeyModifiers::SUPER),
    };
    let kind = match key.kind {
        KeyEventKind::Press => NeutralKind::Press,
        KeyEventKind::Repeat => NeutralKind::Repeat,
        KeyEventKind::Release => NeutralKind::Release,
    };
    crate::keys::KeyPress {
        code,
        modifiers,
        kind,
    }
}

#[cfg(feature = "terminal-frontend")]
fn map_terminal_event(event: Event) -> Option<AppEvent> {
    match event {
        Event::Key(key) if matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) => {
            Some(AppEvent::Input(map_key_event(key)))
        }
        Event::Resize(width, height) if width > 0 && height > 0 => {
            Some(AppEvent::Resize(width, height))
        }
        Event::Paste(text) if !text.is_empty() => Some(AppEvent::PasteText(text)),
        Event::Key(_)
        | Event::Resize(_, _)
        | Event::Mouse(_)
        | Event::FocusGained
        | Event::FocusLost
        | Event::Paste(_) => None,
    }
}

#[cfg(feature = "terminal-frontend")]
fn spawn_input_reader(tx: AppEventSender) {
    std::thread::spawn(move || {
        loop {
            match event::read() {
                Ok(event) => {
                    if let Some(event) = map_terminal_event(event)
                        && tx.send(event).is_err()
                    {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
}

#[cfg(feature = "terminal-frontend")]
fn force_terminal_resize<B: Backend>(
    terminal: &mut Terminal<B>,
    width: u16,
    height: u16,
) -> io::Result<()> {
    terminal.resize(Rect::new(0, 0, width, height))?;
    // `resize` invalidates Ratatui's buffers; the explicit clear also removes
    // stale cells from terminals whose resize handling preserves old content.
    terminal.clear()
}

fn is_in_git_dir(path: &Path) -> bool {
    path.components()
        .any(|component| component.as_os_str() == ".git")
}

fn run_git_remote_operation(
    repo_root: &Path,
    operation: GitRemoteOperation,
    credentials: Option<(String, String)>,
) -> Result<String> {
    match (operation, credentials) {
        (GitRemoteOperation::Push, Some((username, password))) => {
            git_push_current_branch_with_http_auth(repo_root, &username, &password)
        }
        (GitRemoteOperation::Pull, Some((username, password))) => {
            git_pull_current_branch_with_http_auth(repo_root, &username, &password)
        }
        (GitRemoteOperation::Push, None) => git_push_current_branch_repo(repo_root),
        (GitRemoteOperation::Pull, None) => git_pull_current_branch_repo(repo_root),
    }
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

fn find_git_diff_hunk_lines(text: &str) -> Vec<usize> {
    text.lines()
        .enumerate()
        .filter_map(|(idx, line)| {
            if line.starts_with("@@") || line.starts_with("diff --git ") {
                Some(idx)
            } else {
                None
            }
        })
        .collect()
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

fn git_repository_root(directory: &Path) -> Option<PathBuf> {
    let output = ProcessCommand::new("git")
        .arg("-C")
        .arg(directory)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let root = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!root.is_empty()).then(|| PathBuf::from(root))
}

/// Walks the project tree honouring ignore files. Runs on a worker thread for
/// project search, so it must not touch `App` state.
fn walk_project_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for result in WalkBuilder::new(root)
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
    out
}

/// Scans `root` for `pattern`, reusing an already walked file list when one is
/// available. Pure so it can be driven from a worker thread and from tests.
fn run_project_search(
    root: &Path,
    pattern: &str,
    cached_files: Option<Vec<PathBuf>>,
) -> ProjectSearchOutcome {
    let files = cached_files.unwrap_or_else(|| walk_project_files(root));
    let Ok(regex) = RegexBuilder::new(pattern).case_insensitive(true).build() else {
        return ProjectSearchOutcome {
            files,
            results: Vec::new(),
        };
    };

    let mut results = Vec::new();
    'files: for path in &files {
        let Ok(content) = fs::read_to_string(path) else {
            continue;
        };
        for (line_idx, line) in content.lines().enumerate() {
            let Some(mat) = regex.find(line) else {
                continue;
            };
            let rel = path.strip_prefix(root).unwrap_or(path.as_path());
            results.push(Candidate {
                label: format!("{}:{}", rel.display(), line_idx + 1),
                annotation: line.trim().to_string(),
                action: CandidateAction::Ripgrep {
                    path: path.clone(),
                    line: line_idx + 1,
                    col: mat.start() + 1,
                },
            });
            if results.len() >= MAX_CANDIDATES {
                break 'files;
            }
        }
    }

    ProjectSearchOutcome { files, results }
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

#[cfg(feature = "terminal-frontend")]
fn restore_terminal(mut session: UiTerminalSession) -> Result<()> {
    let mut first_error = None;

    if session.state.keyboard_enhancement_pushed
        && let Err(error) = execute!(session.terminal.backend_mut(), PopKeyboardEnhancementFlags)
        && first_error.is_none()
    {
        first_error = Some(error);
    }
    if session.state.line_wrap_disabled
        && let Err(error) = execute!(session.terminal.backend_mut(), EnableLineWrap)
        && first_error.is_none()
    {
        first_error = Some(error);
    }
    if session.state.alternate_screen_entered
        && let Err(error) = execute!(session.terminal.backend_mut(), LeaveAlternateScreen)
        && first_error.is_none()
    {
        first_error = Some(error);
    }
    if let Err(error) = session.terminal.show_cursor()
        && first_error.is_none()
    {
        first_error = Some(error);
    }
    if session.state.raw_mode_enabled
        && let Err(error) = disable_raw_mode()
        && first_error.is_none()
    {
        first_error = Some(error);
    }

    first_error.map_or(Ok(()), |error| Err(error.into()))
}

impl Drop for App {
    fn drop(&mut self) {
        self.finalize_shutdown();
    }
}

#[cfg(test)]
mod tests;
