use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::Result;
use ropey::Rope;

use crate::file_io::DiskSnapshot;

/// Name of the single shared keybinding-manual buffer.
pub const KEYBINDINGS_BUFFER_NAME: &str = "*keybindings*";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiredEntry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub marked: bool,
    pub extension: Option<String>,
    pub size_bytes: u64,
    pub modified_unix_secs: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiredState {
    pub cwd: PathBuf,
    /// Use `replace_entries` when changing names or replacing the entry list so
    /// the cached details-column width stays current. Mark-only edits are safe.
    pub entries: Vec<DiredEntry>,
    /// Global name-column width, refreshed with entries rather than during draw.
    details_name_width: usize,
}

impl DiredState {
    pub fn new(cwd: PathBuf, entries: Vec<DiredEntry>) -> Self {
        let details_name_width = Self::entry_name_width(&entries);
        Self {
            cwd,
            entries,
            details_name_width,
        }
    }

    pub(crate) fn entry_name_width(entries: &[DiredEntry]) -> usize {
        entries
            .iter()
            .map(|entry| entry.name.chars().count() + usize::from(entry.is_dir))
            .max()
            .unwrap_or(0)
    }

    pub fn details_name_width(&self) -> usize {
        self.details_name_width
    }

    pub fn replace_entries(&mut self, entries: Vec<DiredEntry>) {
        self.details_name_width = Self::entry_name_width(&entries);
        self.entries = entries;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgendaPriority {
    Low,
    Neutral,
    High,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgendaLink {
    pub path: PathBuf,
    pub line_start: Option<usize>,
    pub line_end: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgendaTask {
    pub source_line: usize,
    pub description: String,
    pub created_at: String,
    pub due_date: Option<String>,
    pub category: String,
    pub priority: AgendaPriority,
    pub link: Option<AgendaLink>,
    pub done: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgendaRow {
    Header(String),
    Task(AgendaTask),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgendaView {
    Weekly { week_start: time::Date },
    Global,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgendaState {
    pub agenda_path: PathBuf,
    pub rows: Vec<AgendaRow>,
    pub view: AgendaView,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalState {
    pub exited: bool,
    pub last_update: Option<Instant>,
    pub shell_name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitChangeKind {
    Modified,
    Added,
    Deleted,
    Renamed,
    Copied,
    Rewritten,
    Conflicted,
    Untracked,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitTarget {
    Section {
        title: String,
    },
    File {
        path: PathBuf,
        source_path: Option<PathBuf>,
        kind: GitChangeKind,
        staged: bool,
    },
    Stash {
        index: usize,
        object_id: String,
    },
    Commit {
        id: String,
        object_id: String,
    },
    Branch {
        name: String,
        current: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitStatusRow {
    Header(String),
    Section {
        title: String,
        count: usize,
    },
    File {
        path: PathBuf,
        source_path: Option<PathBuf>,
        kind: GitChangeKind,
        staged: bool,
    },
    Stash {
        index: usize,
        object_id: String,
        name: String,
    },
    Commit {
        id: String,
        object_id: String,
        summary: String,
    },
    Branch {
        name: String,
        current: bool,
    },
    Message(String),
    Error(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitStatusState {
    pub repo_root: PathBuf,
    pub branch: Option<String>,
    pub rows: Vec<GitStatusRow>,
    pub collapsed_sections: HashSet<String>,
    /// Indices into `rows` for the current collapsed-section view. Rendering
    /// can slice this directly instead of filtering the entire status model.
    pub visible_row_indices: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitDiffState {
    pub repo_root: PathBuf,
    pub source_target: GitTarget,
    pub origin_buffer_id: Option<usize>,
    pub hunk_lines: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitBlameState {
    pub repo_root: PathBuf,
    pub source_path: PathBuf,
    pub rows: Vec<crate::app::git_workflow::BlameLine>,
    pub origin_buffer_id: Option<usize>,
}

/// One rendered line of the keybinding manual. Rows map 1:1 to buffer lines, so
/// the cursor line indexes straight into `KeybindingsState::rows`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeybindingsRow {
    Title(String),
    Section(String),
    Entry {
        keys: String,
        description: String,
        /// Width of the key column for this row's section, so descriptions line
        /// up within a section without one long key pushing every other section
        /// out.
        key_width: usize,
    },
    Note(String),
    Blank,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeybindingsState {
    pub rows: Vec<KeybindingsRow>,
    /// Buffer lines holding a section heading, ascending. Used by `n`/`p`.
    pub section_lines: Vec<usize>,
    pub origin_buffer_id: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MajorMode {
    Text,
    Dired(DiredState),
    Agenda(AgendaState),
    GitStatus(GitStatusState),
    GitDiff(GitDiffState),
    GitBlame(GitBlameState),
    Terminal(TerminalState),
    Keybindings(KeybindingsState),
}

impl MajorMode {
    pub fn is_text(&self) -> bool {
        matches!(self, Self::Text)
    }

    pub fn is_dired(&self) -> bool {
        matches!(self, Self::Dired(_))
    }

    pub fn is_agenda(&self) -> bool {
        matches!(self, Self::Agenda(_))
    }

    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Terminal(_))
    }

    pub fn is_git_status(&self) -> bool {
        matches!(self, Self::GitStatus(_))
    }

    pub fn is_git_diff(&self) -> bool {
        matches!(self, Self::GitDiff(_))
    }

    pub fn is_git_blame(&self) -> bool {
        matches!(self, Self::GitBlame(_))
    }

    pub fn is_keybindings(&self) -> bool {
        matches!(self, Self::Keybindings(_))
    }

    pub fn shows_editor_cursor(&self) -> bool {
        self.is_text() || self.is_git_diff() || self.is_git_blame()
    }

    pub fn shows_line_numbers(&self) -> bool {
        self.is_text()
    }
}

#[derive(Clone, Debug)]
struct BufferSnapshot {
    /// A `Rope` rather than a `String`: cloning one shares structure with the
    /// live buffer, so a snapshot costs the size of the edit instead of a full
    /// copy of the file on every keystroke.
    text: Rope,
    cursor: usize,
    secondary_cursors: Vec<usize>,
    selection_anchor: Option<usize>,
    secondary_selection_anchors: Vec<Option<usize>>,
}

#[derive(Clone, Debug)]
pub struct Buffer {
    pub id: usize,
    pub name: String,
    pub path: Option<PathBuf>,
    pub major_mode: MajorMode,
    pub text: Rope,
    pub cursor: usize,
    secondary_cursors: Vec<usize>,
    selection_anchor: Option<usize>,
    secondary_selection_anchors: Vec<Option<usize>>,
    pub mark_ring: Vec<usize>,
    pub dirty: bool,
    pub lsp_version: i32,
    pub text_revision: u64,
    undo_stack: Vec<BufferSnapshot>,
    redo_stack: Vec<BufferSnapshot>,
    /// Column vertical movement tries to return to, paired with the cursor
    /// position it was recorded at. Storing the position means any other movement
    /// or edit invalidates the goal automatically, instead of every call site
    /// having to remember to clear it.
    goal_col: Option<(usize, usize)>,
    /// What this buffer last read from or wrote to its file.
    pub(crate) disk: Option<DiskSnapshot>,
}

impl Buffer {
    /// Create a presentation-only buffer snapshot. Rope storage is structurally
    /// shared, while undo history is intentionally omitted so frontends can
    /// render multiple panes without duplicating editing history.
    pub fn frontend_view_snapshot(&self) -> Self {
        Self {
            id: self.id,
            name: self.name.clone(),
            path: self.path.clone(),
            major_mode: self.major_mode.clone(),
            text: self.text.clone(),
            cursor: self.cursor,
            secondary_cursors: self.secondary_cursors.clone(),
            selection_anchor: self.selection_anchor,
            secondary_selection_anchors: self.secondary_selection_anchors.clone(),
            mark_ring: self.mark_ring.clone(),
            dirty: self.dirty,
            lsp_version: self.lsp_version,
            text_revision: self.text_revision,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            goal_col: self.goal_col,
            disk: None,
        }
    }

    pub fn scratch(id: usize) -> Self {
        Self {
            id,
            name: "*scratch*".to_string(),
            path: None,
            major_mode: MajorMode::Text,
            text: Rope::from_str(
                "Welcome to Cigar.\n\nAlt+X or F4 opens the command minibuffer.\n",
            ),
            cursor: 0,
            secondary_cursors: Vec::new(),
            selection_anchor: None,
            secondary_selection_anchors: Vec::new(),
            mark_ring: Vec::new(),
            dirty: false,
            lsp_version: 1,
            text_revision: 0,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            goal_col: None,
            disk: None,
        }
    }

    pub fn from_path(id: usize, path: PathBuf) -> Result<Self> {
        let (disk, text) = DiskSnapshot::read(&path)?;
        let name = path
            .file_name()
            .and_then(|v| v.to_str())
            .unwrap_or("*buffer*")
            .to_string();
        Ok(Self {
            id,
            name,
            path: Some(path),
            major_mode: MajorMode::Text,
            text,
            cursor: 0,
            secondary_cursors: Vec::new(),
            selection_anchor: None,
            secondary_selection_anchors: Vec::new(),
            mark_ring: Vec::new(),
            dirty: false,
            lsp_version: 1,
            text_revision: 0,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            goal_col: None,
            disk: Some(disk),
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
            major_mode: MajorMode::Text,
            text: Rope::new(),
            cursor: 0,
            secondary_cursors: Vec::new(),
            selection_anchor: None,
            secondary_selection_anchors: Vec::new(),
            mark_ring: Vec::new(),
            dirty: false,
            lsp_version: 1,
            text_revision: 0,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            goal_col: None,
            disk: None,
        }
    }

    pub fn dired(id: usize, cwd: PathBuf, entries: Vec<DiredEntry>, text: String) -> Self {
        let name = format!("*dired:{}*", cwd.display());
        let rope = Rope::from_str(&text);
        let row = if entries.is_empty() { 1 } else { 2 };
        let cursor = rope.line_to_char(row.min(rope.len_lines().saturating_sub(1)));
        Self {
            id,
            name,
            path: Some(cwd.clone()),
            major_mode: MajorMode::Dired(DiredState::new(cwd, entries)),
            text: rope,
            cursor,
            secondary_cursors: Vec::new(),
            selection_anchor: None,
            secondary_selection_anchors: Vec::new(),
            mark_ring: Vec::new(),
            dirty: false,
            lsp_version: 1,
            text_revision: 0,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            goal_col: None,
            disk: None,
        }
    }

    pub fn agenda(id: usize, agenda_path: PathBuf, rows: Vec<AgendaRow>, text: String) -> Self {
        let rope = Rope::from_str(&text);
        Self {
            id,
            name: "*agenda*".to_string(),
            path: None,
            major_mode: MajorMode::Agenda(AgendaState {
                agenda_path,
                rows,
                view: AgendaView::Global,
            }),
            text: rope,
            cursor: 0,
            secondary_cursors: Vec::new(),
            selection_anchor: None,
            secondary_selection_anchors: Vec::new(),
            mark_ring: Vec::new(),
            dirty: false,
            lsp_version: 1,
            text_revision: 0,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            goal_col: None,
            disk: None,
        }
    }

    pub fn terminal(id: usize, name: String) -> Self {
        Self {
            id,
            name,
            path: None,
            major_mode: MajorMode::Terminal(TerminalState {
                exited: false,
                last_update: None,
                shell_name: "shell".to_string(),
            }),
            text: Rope::new(),
            cursor: 0,
            secondary_cursors: Vec::new(),
            selection_anchor: None,
            secondary_selection_anchors: Vec::new(),
            mark_ring: Vec::new(),
            dirty: false,
            lsp_version: 1,
            text_revision: 0,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            goal_col: None,
            disk: None,
        }
    }

    pub fn git_diff(
        id: usize,
        name: String,
        text: String,
        repo_root: PathBuf,
        source_target: GitTarget,
        origin_buffer_id: Option<usize>,
    ) -> Self {
        Self {
            id,
            name,
            path: None,
            major_mode: MajorMode::GitDiff(GitDiffState {
                repo_root,
                source_target,
                origin_buffer_id,
                hunk_lines: git_diff_hunk_lines(&text),
            }),
            text: Rope::from_str(&text),
            cursor: 0,
            secondary_cursors: Vec::new(),
            selection_anchor: None,
            secondary_selection_anchors: Vec::new(),
            mark_ring: Vec::new(),
            dirty: false,
            lsp_version: 1,
            text_revision: 0,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            goal_col: None,
            disk: None,
        }
    }

    pub fn git_status(
        id: usize,
        repo_root: PathBuf,
        branch: Option<String>,
        rows: Vec<GitStatusRow>,
        collapsed_sections: HashSet<String>,
        text: String,
    ) -> Self {
        let rope = Rope::from_str(&text);
        let visible_row_indices =
            crate::app::git_status::visible_row_indices(&rows, &collapsed_sections);
        Self {
            id,
            name: format!("*git-status:{}*", repo_root.display()),
            path: Some(repo_root.clone()),
            major_mode: MajorMode::GitStatus(GitStatusState {
                repo_root,
                branch,
                rows,
                collapsed_sections,
                visible_row_indices,
            }),
            text: rope,
            cursor: 0,
            secondary_cursors: Vec::new(),
            selection_anchor: None,
            secondary_selection_anchors: Vec::new(),
            mark_ring: Vec::new(),
            dirty: false,
            lsp_version: 1,
            text_revision: 0,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            goal_col: None,
            disk: None,
        }
    }

    pub fn git_blame(
        id: usize,
        repo_root: PathBuf,
        source_path: PathBuf,
        rows: Vec<crate::app::git_workflow::BlameLine>,
        origin_buffer_id: Option<usize>,
    ) -> Self {
        // Rendered through the same column formatter the blame renderer uses, so
        // buffer text and screen spans cannot drift and metadata columns line up
        // by terminal display width.
        let text = rows
            .iter()
            .map(crate::app::git_workflow::blame_row_line)
            .collect::<Vec<_>>()
            .join("\n");
        Self {
            id,
            name: format!("*git-blame:{}*", source_path.display()),
            path: None,
            major_mode: MajorMode::GitBlame(GitBlameState {
                repo_root,
                source_path,
                rows,
                origin_buffer_id,
            }),
            text: Rope::from_str(&text),
            cursor: 0,
            secondary_cursors: Vec::new(),
            selection_anchor: None,
            secondary_selection_anchors: Vec::new(),
            mark_ring: Vec::new(),
            dirty: false,
            lsp_version: 1,
            text_revision: 0,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            goal_col: None,
            disk: None,
        }
    }

    pub fn keybindings(
        id: usize,
        text: String,
        rows: Vec<KeybindingsRow>,
        origin_buffer_id: Option<usize>,
    ) -> Self {
        let section_lines = rows
            .iter()
            .enumerate()
            .filter(|(_, row)| matches!(row, KeybindingsRow::Section(_)))
            .map(|(idx, _)| idx)
            .collect();
        Self {
            id,
            name: KEYBINDINGS_BUFFER_NAME.to_string(),
            path: None,
            major_mode: MajorMode::Keybindings(KeybindingsState {
                rows,
                section_lines,
                origin_buffer_id,
            }),
            text: Rope::from_str(&text),
            cursor: 0,
            secondary_cursors: Vec::new(),
            selection_anchor: None,
            secondary_selection_anchors: Vec::new(),
            mark_ring: Vec::new(),
            dirty: false,
            lsp_version: 1,
            text_revision: 0,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            goal_col: None,
            disk: None,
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

    pub fn is_text_mode(&self) -> bool {
        self.major_mode.is_text()
    }

    pub fn is_dired_mode(&self) -> bool {
        self.major_mode.is_dired()
    }

    pub fn is_agenda_mode(&self) -> bool {
        self.major_mode.is_agenda()
    }

    pub fn is_terminal_mode(&self) -> bool {
        self.major_mode.is_terminal()
    }

    pub fn is_git_status_mode(&self) -> bool {
        self.major_mode.is_git_status()
    }

    pub fn is_keybindings_mode(&self) -> bool {
        self.major_mode.is_keybindings()
    }

    pub fn is_git_diff_mode(&self) -> bool {
        self.major_mode.is_git_diff()
    }

    pub fn is_git_blame_mode(&self) -> bool {
        self.major_mode.is_git_blame()
    }

    pub fn shows_editor_cursor(&self) -> bool {
        self.major_mode.shows_editor_cursor()
    }

    pub fn shows_line_numbers(&self) -> bool {
        self.major_mode.shows_line_numbers()
    }

    pub fn line_count(&self) -> usize {
        self.text.len_lines().max(1)
    }

    pub fn replace_text(&mut self, text: &str, dirty: bool) {
        self.text = Rope::from_str(text);
        self.cursor = self.cursor.min(self.text.len_chars());
        self.clear_selection();
        self.clear_secondary_cursors();
        self.dirty = dirty;
        self.text_revision = self.text_revision.saturating_add(1);
        self.undo_stack.clear();
        self.redo_stack.clear();
    }

    pub(crate) fn replace_text_as_edit(&mut self, text: Rope) {
        self.record_undo_snapshot();
        self.text = text;
        self.cursor = self.cursor.min(self.text.len_chars());
        self.clear_selection();
        self.clear_secondary_cursors();
        self.dirty = true;
        self.text_revision = self.text_revision.saturating_add(1);
        self.redo_stack.clear();
    }

    pub fn secondary_cursors(&self) -> &[usize] {
        &self.secondary_cursors
    }

    pub fn clear_secondary_cursors(&mut self) {
        self.secondary_cursors.clear();
        self.secondary_selection_anchors.clear();
    }

    pub fn clear_selection(&mut self) {
        self.selection_anchor = None;
        self.secondary_selection_anchors.fill(None);
    }

    pub fn primary_selection_range(&self) -> Option<(usize, usize)> {
        let anchor = self.selection_anchor?;
        if anchor == self.cursor {
            None
        } else {
            Some((anchor.min(self.cursor), anchor.max(self.cursor)))
        }
    }

    pub fn set_primary_selection(&mut self, start: usize, end: usize) {
        let len = self.len_chars();
        let start = start.min(len);
        let end = end.min(len);
        self.secondary_cursors.clear();
        self.secondary_selection_anchors.clear();
        if start >= end {
            self.selection_anchor = None;
            self.cursor = start;
            return;
        }
        self.selection_anchor = Some(start);
        self.cursor = end;
    }

    pub fn selection_ranges(&self) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        if let Some(anchor) = self.selection_anchor
            && anchor != self.cursor
        {
            out.push((anchor.min(self.cursor), anchor.max(self.cursor)));
        }
        for (idx, &cursor) in self.secondary_cursors.iter().enumerate() {
            if let Some(Some(anchor)) = self.secondary_selection_anchors.get(idx)
                && *anchor != cursor
            {
                out.push(((*anchor).min(cursor), (*anchor).max(cursor)));
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    pub fn delete_selections(&mut self) -> bool {
        if self.selection_ranges().is_empty() {
            return false;
        }
        self.record_undo_snapshot();
        self.delete_selections_inner()
    }

    fn delete_selections_inner(&mut self) -> bool {
        let ranges = self.selection_ranges();
        if ranges.is_empty() {
            return false;
        }

        let merged = merge_ranges(ranges);
        let (old_primary, old_secondary) = self.cursor_snapshot();

        for &(start, end) in merged.iter().rev() {
            self.text.remove(start..end);
        }

        self.finish_edit_after_deletions(old_primary, old_secondary, &merged);
        true
    }

    pub fn add_cursor_above(&mut self) -> bool {
        self.add_cursor_vertical(-1)
    }

    pub fn add_cursor_below(&mut self) -> bool {
        self.add_cursor_vertical(1)
    }

    pub fn move_left(&mut self, selecting: bool) {
        self.update_selection_for_motion(selecting);
        self.cursor = previous_cursor_position(&self.text, self.cursor);
        for cursor in &mut self.secondary_cursors {
            *cursor = previous_cursor_position(&self.text, *cursor);
        }
        self.collapse_empty_selection();
    }

    pub fn move_right(&mut self, selecting: bool) {
        self.update_selection_for_motion(selecting);
        self.cursor = next_cursor_position(&self.text, self.cursor);
        for cursor in &mut self.secondary_cursors {
            *cursor = next_cursor_position(&self.text, *cursor);
        }
        self.collapse_empty_selection();
    }

    pub fn move_line_start(&mut self, selecting: bool) {
        self.update_selection_for_motion(selecting);
        let (line, _) = self.line_col();
        self.cursor = self.text.line_to_char(line);
        let lines = self
            .secondary_cursors
            .iter()
            .map(|&cursor| self.line_col_for_cursor(cursor).0)
            .collect::<Vec<_>>();
        for (idx, line) in lines.into_iter().enumerate() {
            self.secondary_cursors[idx] = self.text.line_to_char(line);
        }
        self.collapse_empty_selection();
    }

    pub fn move_line_text_start(&mut self, selecting: bool) {
        self.update_selection_for_motion(selecting);
        let (line, _) = self.line_col();
        self.cursor = self.first_text_col_char_index(line);
        let lines = self
            .secondary_cursors
            .iter()
            .map(|&cursor| self.line_col_for_cursor(cursor).0)
            .collect::<Vec<_>>();
        for (idx, line) in lines.into_iter().enumerate() {
            self.secondary_cursors[idx] = self.first_text_col_char_index(line);
        }
        self.collapse_empty_selection();
    }

    pub fn move_line_end(&mut self, selecting: bool) {
        self.update_selection_for_motion(selecting);
        let (line, _) = self.line_col();
        self.cursor = self.char_index_for_line_col(line, usize::MAX);
        let lines = self
            .secondary_cursors
            .iter()
            .map(|&cursor| self.line_col_for_cursor(cursor).0)
            .collect::<Vec<_>>();
        for (idx, line) in lines.into_iter().enumerate() {
            self.secondary_cursors[idx] = self.char_index_for_line_col(line, usize::MAX);
        }
        self.collapse_empty_selection();
    }

    pub fn move_word_left(&mut self, selecting: bool) {
        self.update_selection_for_motion(selecting);
        self.cursor = self.move_word_left_single(self.cursor);
        let old = self.secondary_cursors.clone();
        self.secondary_cursors = old
            .into_iter()
            .map(|cursor| self.move_word_left_single(cursor))
            .collect();
        self.collapse_empty_selection();
    }

    pub fn move_word_right(&mut self, selecting: bool) {
        self.update_selection_for_motion(selecting);
        self.cursor = self.move_word_right_single(self.cursor);
        let old = self.secondary_cursors.clone();
        self.secondary_cursors = old
            .into_iter()
            .map(|cursor| self.move_word_right_single(cursor))
            .collect();
        self.collapse_empty_selection();
    }

    pub fn move_word_end_left(&mut self, selecting: bool) {
        self.update_selection_for_motion(selecting);
        self.cursor = self.move_word_end_left_single(self.cursor);
        let old = self.secondary_cursors.clone();
        self.secondary_cursors = old
            .into_iter()
            .map(|cursor| self.move_word_end_left_single(cursor))
            .collect();
        self.collapse_empty_selection();
    }

    pub fn move_word_end_right(&mut self, selecting: bool) {
        self.update_selection_for_motion(selecting);
        self.cursor = self.move_word_end_right_single(self.cursor);
        let old = self.secondary_cursors.clone();
        self.secondary_cursors = old
            .into_iter()
            .map(|cursor| self.move_word_end_right_single(cursor))
            .collect();
        self.collapse_empty_selection();
    }

    pub fn move_vertical(&mut self, direction: isize, selecting: bool) {
        self.update_selection_for_motion(selecting);
        let (line, col) = self.line_col();
        // Passing through a short line must not permanently narrow the column,
        // so remember where the cursor was aiming for and keep aiming there.
        let goal = match self.goal_col {
            Some((recorded_at, goal)) if recorded_at == self.cursor => goal,
            _ => col,
        };
        let target_line = if direction < 0 {
            line.saturating_sub(direction.unsigned_abs())
        } else {
            line.saturating_add(direction as usize)
        };
        self.cursor = self.char_index_for_line_col(target_line, goal);
        self.goal_col = Some((self.cursor, goal));

        let secondary_line_cols = self
            .secondary_cursors
            .iter()
            .map(|&cursor| self.line_col_for_cursor(cursor))
            .collect::<Vec<_>>();
        for (idx, (line, col)) in secondary_line_cols.into_iter().enumerate() {
            let target_line = if direction < 0 {
                line.saturating_sub(direction.unsigned_abs())
            } else {
                line.saturating_add(direction as usize)
            };
            self.secondary_cursors[idx] = self.char_index_for_line_col(target_line, col);
        }
        self.collapse_empty_selection();
    }

    pub fn insert_char(&mut self, ch: char) {
        self.record_undo_snapshot();
        let positions = self.sorted_unique_cursors();
        let old_primary = self.cursor;
        let mut delta = 0usize;
        let mut new_primary = old_primary;
        let mut new_secondary = Vec::new();

        for pos in positions {
            let idx = pos + delta;
            self.text.insert_char(idx, ch);
            let new_pos = idx + 1;
            if pos == old_primary {
                new_primary = new_pos;
            } else {
                new_secondary.push(new_pos);
            }
            delta += 1;
        }

        self.finish_multi_cursor_edit(new_primary, new_secondary);
    }

    pub fn insert_paired_delimiter(&mut self, opening: char, closing: char) {
        if self.wrap_selections_with_delimiters(opening, closing) {
            return;
        }
        self.record_undo_snapshot();
        let positions = self.sorted_unique_cursors();
        let old_primary = self.cursor;
        let mut delta = 0usize;
        let mut new_primary = old_primary;
        let mut new_secondary = Vec::new();

        for pos in positions {
            let idx = pos + delta;
            self.text.insert_char(idx, opening);
            self.text.insert_char(idx + 1, closing);
            let new_pos = idx + 1;
            if pos == old_primary {
                new_primary = new_pos;
            } else {
                new_secondary.push(new_pos);
            }
            delta += 2;
        }

        self.finish_multi_cursor_edit(new_primary, new_secondary);
    }

    fn wrap_selections_with_delimiters(&mut self, opening: char, closing: char) -> bool {
        let ranges = self.selection_ranges();
        if ranges.is_empty() {
            return false;
        }

        self.record_undo_snapshot();
        let merged = merge_ranges(ranges);
        let (old_primary, old_secondary) = self.cursor_snapshot();
        let mut insertion_points = Vec::with_capacity(merged.len() * 2);
        let mut delta = 0usize;

        for (start, end) in merged {
            let adj_start = start + delta;
            self.text.insert_char(adj_start, opening);
            delta += 1;

            let adj_end = end + delta;
            self.text.insert_char(adj_end, closing);
            delta += 1;

            insertion_points.push(start);
            insertion_points.push(end);
        }

        self.finish_edit_after_insertions(old_primary, old_secondary, &insertion_points);
        true
    }

    pub fn insert_newline_with_smart_indent(
        &mut self,
        smart_indent: bool,
        preferred_indent_unit: Option<&str>,
        markdown_lists: bool,
    ) {
        self.record_undo_snapshot();
        let source = self.text.clone();
        let mut indentation = IndentationInference::new(&source, preferred_indent_unit);
        let positions = self.sorted_unique_cursors();
        let old_primary = self.cursor;
        let mut delta = 0isize;
        let mut replaced_to = 0usize;
        let mut new_primary = old_primary;
        let mut new_secondary = Vec::new();

        for pos in positions {
            let context = if smart_indent {
                Some(indentation.context(source.char_to_line(pos)))
            } else {
                None
            };
            let edit = newline_insert(&source, pos, context, markdown_lists);
            if edit.start < replaced_to {
                // A previous cursor already replaced this whole line.
                if pos == old_primary {
                    new_primary = new_secondary.pop().unwrap_or(new_primary);
                }
                continue;
            }
            replaced_to = edit.end;
            let start = edit.start.saturating_add_signed(delta);
            let end = edit.end.saturating_add_signed(delta);
            self.text.remove(start..end);
            self.text.insert(start, &edit.insert);
            let new_pos = start + edit.cursor_offset;
            if pos == old_primary {
                new_primary = new_pos;
            } else {
                new_secondary.push(new_pos);
            }
            // Ending a bullet list removes more than it inserts.
            delta += edit.insert.chars().count() as isize - (edit.end - edit.start) as isize;
        }

        self.finish_multi_cursor_edit(new_primary, new_secondary);
    }

    pub fn insert_str(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.record_undo_snapshot();
        self.insert_str_inner(text);
    }

    /// Commit text at all cursors, replacing selections in one undo transaction.
    pub fn replace_selections_with(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.record_undo_snapshot();
        self.delete_selections_inner();
        self.insert_str_inner(text);
    }

    fn insert_str_inner(&mut self, text: &str) {
        let insert_len = text.chars().count();
        let positions = self.sorted_unique_cursors();
        let old_primary = self.cursor;
        let mut delta = 0usize;
        let mut new_primary = old_primary;
        let mut new_secondary = Vec::new();

        for pos in positions {
            let idx = pos + delta;
            self.text.insert(idx, text);
            let new_pos = idx + insert_len;
            if pos == old_primary {
                new_primary = new_pos;
            } else {
                new_secondary.push(new_pos);
            }
            delta += insert_len;
        }

        self.finish_multi_cursor_edit(new_primary, new_secondary);
    }

    pub fn insert_strs<S>(&mut self, texts: &[S])
    where
        S: AsRef<str>,
    {
        if texts.is_empty() || texts.iter().all(|text| text.as_ref().is_empty()) {
            return;
        }

        let positions = self.sorted_unique_cursors();
        if texts.len() != positions.len() {
            return;
        }

        self.record_undo_snapshot();
        let old_primary = self.cursor;
        let mut delta = 0usize;
        let mut new_primary = old_primary;
        let mut new_secondary = Vec::new();

        for (pos, text) in positions.into_iter().zip(texts.iter()) {
            let text = text.as_ref();
            let idx = pos + delta;
            self.text.insert(idx, text);
            let insert_len = text.chars().count();
            let new_pos = idx + insert_len;
            if pos == old_primary {
                new_primary = new_pos;
            } else {
                new_secondary.push(new_pos);
            }
            delta += insert_len;
        }

        self.finish_multi_cursor_edit(new_primary, new_secondary);
    }

    pub fn backspace(&mut self) {
        let positions = self.sorted_unique_cursors();
        let len = self.len_chars();
        let mut ranges = Vec::new();

        for pos in positions.iter().copied() {
            if pos == 0 {
                continue;
            }

            let start = previous_cursor_position(&self.text, pos);
            let mut end = pos;
            if pos < len && is_matching_pair(self.text.char(start), self.text.char(pos)) {
                end = pos + 1;
            }
            ranges.push((start, end));
        }

        if ranges.is_empty() {
            return;
        }

        self.record_undo_snapshot();
        let merged = merge_ranges(ranges);
        let (old_primary, old_secondary) = self.cursor_snapshot();

        for &(start, end) in merged.iter().rev() {
            self.text.remove(start..end);
        }

        self.finish_edit_after_deletions(old_primary, old_secondary, &merged);
    }

    pub fn delete_forward(&mut self) {
        let len = self.len_chars();
        let positions = self.sorted_unique_cursors();
        let mut ranges = Vec::new();

        for pos in positions.iter().copied() {
            if pos >= len {
                continue;
            }
            let mut end = next_cursor_position(&self.text, pos);
            if end < len && is_matching_pair(self.text.char(pos), self.text.char(end)) {
                end += 1;
            }
            ranges.push((pos, end));
        }

        if ranges.is_empty() {
            return;
        }

        self.record_undo_snapshot();
        let merged = merge_ranges(ranges);
        let (old_primary, old_secondary) = self.cursor_snapshot();

        for &(start, end) in merged.iter().rev() {
            self.text.remove(start..end);
        }

        self.finish_edit_after_deletions(old_primary, old_secondary, &merged);
    }

    pub fn replace_range(&mut self, start: usize, end: usize, insert: &str) {
        if start > end || end > self.len_chars() {
            return;
        }
        self.record_undo_snapshot();
        self.text.remove(start..end);
        self.text.insert(start, insert);
        self.cursor = start + insert.chars().count();
        self.secondary_cursors.clear();
        self.selection_anchor = None;
        self.secondary_selection_anchors.clear();
        self.mark_text_mutated();
    }

    pub fn text_range(&self, start: usize, end: usize) -> String {
        if start >= end || end > self.len_chars() {
            return String::new();
        }
        self.text.slice(start..end).to_string()
    }

    /// Inclusive line span covered by the primary selection, or the cursor line
    /// when nothing is selected. Structural line commands operate on this span.
    pub fn selected_line_span(&self) -> (usize, usize) {
        match self.primary_selection_range() {
            Some((start, end)) => {
                let first = self.text.char_to_line(start);
                let last = self.text.char_to_line(end.saturating_sub(1).max(start));
                (first, last.max(first))
            }
            None => {
                let line = self.line_col().0;
                (line, line)
            }
        }
    }

    /// Indent unit inferred from the text around the structural line span,
    /// falling back to the file-type preference and then four spaces.
    pub fn indent_unit(&self, preferred_indent_unit: Option<&str>) -> String {
        let from_line = self
            .selected_line_span()
            .0
            .min(self.text.len_lines().saturating_sub(1));
        IndentationInference::new(&self.text, preferred_indent_unit)
            .context(from_line)
            .unit
            .clone()
    }

    /// Duplicates the lines covered by the selection (or the cursor line) and
    /// leaves the cursor/selection on the new copy. Returns the line count.
    pub fn duplicate_lines(&mut self) -> usize {
        let (first, last) = self.selected_line_span();
        let block_start = self.text.line_to_char(first);
        let block_end = self.text.line_to_char(last + 1);
        if block_end <= block_start {
            return 0;
        }
        let block = self.text.slice(block_start..block_end).to_string();
        let copy = if block.chars().last().is_some_and(is_line_break) {
            block
        } else {
            format!("{block}{}", newline_at(&self.text, block_start))
        };

        self.record_undo_snapshot();
        let shift = copy.chars().count();
        self.text.insert(block_start, &copy);
        self.cursor += shift;
        self.selection_anchor = self.selection_anchor.map(|anchor| anchor + shift);
        self.clear_secondary_cursors();
        self.mark_text_mutated();
        last - first + 1
    }

    /// Deletes the lines covered by the selection (or the cursor line).
    /// Returns the number of removed lines.
    pub fn delete_lines(&mut self) -> usize {
        let (first, last) = self.selected_line_span();
        let mut start = self.text.line_to_char(first);
        let end = self.text.line_to_char(last + 1);
        let terminated = end > start && is_line_break(self.text.char(end - 1));
        if !terminated && first > 0 {
            // Final line of a file without a trailing newline: also drop the
            // newline that terminates the previous line.
            start = self.line_content_end(first - 1);
        }
        if end <= start {
            return 0;
        }

        self.record_undo_snapshot();
        self.text.remove(start..end);
        self.cursor = start.min(self.len_chars());
        self.selection_anchor = None;
        self.clear_secondary_cursors();
        self.mark_text_mutated();
        last - first + 1
    }

    /// Moves the lines covered by the selection (or the cursor line) one line
    /// up (`direction < 0`) or down (`direction > 0`).
    pub fn move_lines(&mut self, direction: isize) -> bool {
        if direction == 0 {
            return false;
        }
        let direction = if direction < 0 { -1isize } else { 1isize };
        let (first, last) = self.selected_line_span();
        let last_line = last_content_line(&self.text);
        if direction < 0 && first == 0 {
            return false;
        }
        if direction > 0 && last >= last_line {
            return false;
        }

        let (region_first, region_last) = if direction < 0 {
            (first - 1, last)
        } else {
            (first, last + 1)
        };
        let region_start = self.text.line_to_char(region_first);
        let region_end = self.text.line_to_char(region_last + 1);
        let region = self.text.slice(region_start..region_end).to_string();

        let mut contents = Vec::new();
        let mut terminators = Vec::new();
        for line_idx in region_first..=region_last {
            let line = self.text.line(line_idx).to_string();
            let (content, terminator) = split_line_terminator(&line);
            contents.push(content.to_string());
            terminators.push(terminator.to_string());
        }
        if contents.len() < 2 {
            return false;
        }
        if direction < 0 {
            let head = contents.remove(0);
            contents.push(head);
        } else {
            let tail = contents.pop().expect("region has at least two lines");
            contents.insert(0, tail);
        }
        let mut rebuilt = String::with_capacity(region.len());
        for (content, terminator) in contents.iter().zip(terminators.iter()) {
            rebuilt.push_str(content);
            rebuilt.push_str(terminator);
        }

        let (cursor_line, cursor_col) = self.line_col();
        let anchor_line_col = self
            .selection_anchor
            .map(|anchor| self.line_col_for_cursor(anchor));

        self.record_undo_snapshot();
        self.text.remove(region_start..region_end);
        self.text.insert(region_start, &rebuilt);

        let shift_line = |line: usize| -> usize {
            if direction < 0 {
                line.saturating_sub(1)
            } else {
                line + 1
            }
        };
        let new_cursor = self.char_index_for_line_col(shift_line(cursor_line), cursor_col);
        let new_anchor = match anchor_line_col {
            Some((line, col)) => Some(self.char_index_for_line_col(shift_line(line), col)),
            None => None,
        };
        self.cursor = new_cursor;
        self.selection_anchor = new_anchor;
        self.clear_secondary_cursors();
        self.mark_text_mutated();
        true
    }

    /// Inserts `unit` at the start of every non-blank line in the span.
    /// Returns the number of indented lines.
    pub fn indent_lines(&mut self, unit: &str) -> usize {
        if unit.is_empty() {
            return 0;
        }
        let (first, last) = self.selected_line_span();
        let len_lines = self.text.len_lines();
        let targets = (first..=last)
            .filter(|&line| line < len_lines && !line_is_blank(&self.text, line))
            .collect::<Vec<_>>();
        if targets.is_empty() {
            return 0;
        }

        let (cursor_line, cursor_col) = self.line_col();
        let anchor_line_col = self
            .selection_anchor
            .map(|anchor| self.line_col_for_cursor(anchor));
        let unit_len = unit.chars().count();

        self.record_undo_snapshot();
        for &line in targets.iter().rev() {
            let line_start = self.text.line_to_char(line);
            self.text.insert(line_start, unit);
        }

        let shift = |line: usize, col: usize| -> usize {
            if col > 0 && targets.contains(&line) {
                col + unit_len
            } else {
                col
            }
        };
        let new_cursor = self.char_index_for_line_col(cursor_line, shift(cursor_line, cursor_col));
        let new_anchor = match anchor_line_col {
            Some((line, col)) => Some(self.char_index_for_line_col(line, shift(line, col))),
            None => None,
        };
        self.cursor = new_cursor;
        self.selection_anchor = new_anchor;
        self.clear_secondary_cursors();
        self.mark_text_mutated();
        targets.len()
    }

    /// Removes up to one indent `unit` of leading whitespace from every line in
    /// the span. Returns the number of dedented lines.
    pub fn dedent_lines(&mut self, unit: &str) -> usize {
        let unit_len = unit.chars().count().max(1);
        let (first, last) = self.selected_line_span();
        let len_lines = self.text.len_lines();

        let mut removals = Vec::new();
        for line in first..=last {
            if line >= len_lines {
                continue;
            }
            let line_start = self.text.line_to_char(line);
            let line_end = self.text.line_to_char(line + 1);
            let mut removed = 0usize;
            let mut idx = line_start;
            while removed < unit_len && idx < line_end {
                match self.text.char(idx) {
                    '\t' => {
                        idx += 1;
                        break;
                    }
                    ' ' => {
                        removed += 1;
                        idx += 1;
                    }
                    _ => break,
                }
            }
            let count = idx - line_start;
            if count > 0 {
                removals.push((line, count));
            }
        }
        if removals.is_empty() {
            return 0;
        }

        let (cursor_line, cursor_col) = self.line_col();
        let anchor_line_col = self
            .selection_anchor
            .map(|anchor| self.line_col_for_cursor(anchor));

        self.record_undo_snapshot();
        for &(line, count) in removals.iter().rev() {
            let line_start = self.text.line_to_char(line);
            self.text.remove(line_start..line_start + count);
        }

        let shift = |line: usize, col: usize| -> usize {
            match removals.iter().find(|(target, _)| *target == line) {
                Some((_, count)) => col.saturating_sub(*count),
                None => col,
            }
        };
        let new_cursor = self.char_index_for_line_col(cursor_line, shift(cursor_line, cursor_col));
        let new_anchor = match anchor_line_col {
            Some((line, col)) => Some(self.char_index_for_line_col(line, shift(line, col))),
            None => None,
        };
        self.cursor = new_cursor;
        self.selection_anchor = new_anchor;
        self.clear_secondary_cursors();
        self.mark_text_mutated();
        removals.len()
    }

    /// Comments or uncomments every line in the span using the supplied tokens.
    /// The region is uncommented when every actionable line already starts with
    /// the comment token. Returns `(line_count, uncommented)`.
    pub fn toggle_comment_lines(&mut self, prefix: &str, suffix: &str) -> (usize, bool) {
        let token = prefix.trim_end();
        if token.is_empty() {
            return (0, false);
        }
        let suffix_token = suffix.trim();
        let had_selection = self.primary_selection_range().is_some();
        let (first, last) = self.selected_line_span();
        let len_lines = self.text.len_lines();

        let mut targets = (first..=last)
            .filter(|&line| line < len_lines && !line_is_blank(&self.text, line))
            .collect::<Vec<_>>();
        if targets.is_empty() {
            targets = (first..=last).filter(|&line| line < len_lines).collect();
        }
        if targets.is_empty() {
            return (0, false);
        }

        let uncomment = targets
            .iter()
            .all(|&line| self.matches_at(self.first_text_col_char_index(line), token));

        self.record_undo_snapshot();
        let mut cursor = self.cursor;
        let mut anchor = self.selection_anchor;

        for &line in targets.iter().rev() {
            if uncomment {
                if !suffix_token.is_empty() {
                    let content_end = self.line_content_end(line);
                    let suffix_len = suffix_token.chars().count();
                    if content_end >= suffix_len
                        && self.matches_at(content_end - suffix_len, suffix_token)
                    {
                        let mut remove_start = content_end - suffix_len;
                        if remove_start > 0 && self.matches_at(remove_start - 1, " ") {
                            remove_start -= 1;
                        }
                        self.text.remove(remove_start..content_end);
                        cursor = shift_after_removal(cursor, remove_start, content_end);
                        anchor =
                            anchor.map(|pos| shift_after_removal(pos, remove_start, content_end));
                    }
                }
                let start = self.first_text_col_char_index(line);
                let mut remove_len = token.chars().count();
                if prefix.ends_with(' ') && self.matches_at(start + remove_len, " ") {
                    remove_len += 1;
                }
                self.text.remove(start..start + remove_len);
                cursor = shift_after_removal(cursor, start, start + remove_len);
                anchor = anchor.map(|pos| shift_after_removal(pos, start, start + remove_len));
            } else {
                if !suffix_token.is_empty() {
                    let content_end = self.line_content_end(line);
                    let suffix_len = suffix.chars().count();
                    self.text.insert(content_end, suffix);
                    if cursor > content_end {
                        cursor += suffix_len;
                    }
                    anchor = anchor.map(|pos| {
                        if pos > content_end {
                            pos + suffix_len
                        } else {
                            pos
                        }
                    });
                }
                let insert_at = self.first_text_col_char_index(line);
                let prefix_len = prefix.chars().count();
                self.text.insert(insert_at, prefix);
                if cursor >= insert_at {
                    cursor += prefix_len;
                }
                anchor = anchor.map(|pos| {
                    if pos >= insert_at {
                        pos + prefix_len
                    } else {
                        pos
                    }
                });
            }
        }

        let len = self.len_chars();
        self.cursor = cursor.min(len);
        self.selection_anchor = anchor.map(|pos| pos.min(len));
        if had_selection {
            // Keep the region covering the same whole lines so repeated toggles
            // stay stable instead of drifting past the inserted comment token.
            let last_line = self.text.len_lines().saturating_sub(1);
            let span_start = self.text.line_to_char(first.min(last_line));
            let span_end = self.line_content_end(last.min(last_line));
            self.set_primary_selection(span_start, span_end);
        }
        self.clear_secondary_cursors();
        self.mark_text_mutated();
        (targets.len(), uncomment)
    }

    fn line_content_end(&self, line: usize) -> usize {
        line_content_end(&self.text, line)
    }

    fn matches_at(&self, idx: usize, needle: &str) -> bool {
        let len = needle.chars().count();
        if len == 0 || idx + len > self.len_chars() {
            return false;
        }
        self.text.slice(idx..idx + len) == needle
    }

    pub fn undo(&mut self) -> bool {
        let Some(snapshot) = self.undo_stack.pop() else {
            return false;
        };
        self.redo_stack.push(BufferSnapshot {
            text: self.text.clone(),
            cursor: self.cursor,
            secondary_cursors: self.secondary_cursors.clone(),
            selection_anchor: self.selection_anchor,
            secondary_selection_anchors: self.secondary_selection_anchors.clone(),
        });
        self.text = snapshot.text;
        self.cursor = snapshot.cursor.min(self.text.len_chars());
        self.secondary_cursors = snapshot
            .secondary_cursors
            .into_iter()
            .map(|pos| pos.min(self.text.len_chars()))
            .collect();
        self.selection_anchor = snapshot.selection_anchor;
        self.secondary_selection_anchors = snapshot.secondary_selection_anchors;
        self.normalize_secondary_pairs();
        self.mark_text_mutated();
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(snapshot) = self.redo_stack.pop() else {
            return false;
        };
        self.undo_stack.push(BufferSnapshot {
            text: self.text.clone(),
            cursor: self.cursor,
            secondary_cursors: self.secondary_cursors.clone(),
            selection_anchor: self.selection_anchor,
            secondary_selection_anchors: self.secondary_selection_anchors.clone(),
        });
        self.text = snapshot.text;
        self.cursor = snapshot.cursor.min(self.text.len_chars());
        self.secondary_cursors = snapshot
            .secondary_cursors
            .into_iter()
            .map(|pos| pos.min(self.text.len_chars()))
            .collect();
        self.selection_anchor = snapshot.selection_anchor;
        self.secondary_selection_anchors = snapshot.secondary_selection_anchors;
        self.normalize_secondary_pairs();
        self.mark_text_mutated();
        true
    }

    pub(crate) fn record_undo_snapshot(&mut self) {
        self.undo_stack.push(BufferSnapshot {
            text: self.text.clone(),
            cursor: self.cursor,
            secondary_cursors: self.secondary_cursors.clone(),
            selection_anchor: self.selection_anchor,
            secondary_selection_anchors: self.secondary_selection_anchors.clone(),
        });
        self.redo_stack.clear();
    }

    fn cursor_snapshot(&self) -> (usize, Vec<usize>) {
        (self.cursor, self.secondary_cursors.clone())
    }

    fn finish_multi_cursor_edit(&mut self, primary: usize, secondary: Vec<usize>) {
        self.cursor = primary;
        self.secondary_cursors = secondary;
        self.selection_anchor = None;
        self.secondary_selection_anchors = vec![None; self.secondary_cursors.len()];
        self.normalize_secondary_pairs();
        self.mark_text_mutated();
    }

    fn finish_edit_after_deletions(
        &mut self,
        old_primary: usize,
        old_secondary: Vec<usize>,
        deletions: &[(usize, usize)],
    ) {
        let primary = map_cursor_after_deletions(old_primary, deletions);
        let secondary = old_secondary
            .into_iter()
            .map(|pos| map_cursor_after_deletions(pos, deletions))
            .collect();
        self.finish_multi_cursor_edit(primary, secondary);
    }

    fn finish_edit_after_insertions(
        &mut self,
        old_primary: usize,
        old_secondary: Vec<usize>,
        insertion_points: &[usize],
    ) {
        let primary = map_cursor_after_insertions(old_primary, insertion_points);
        let secondary = old_secondary
            .into_iter()
            .map(|pos| map_cursor_after_insertions(pos, insertion_points))
            .collect();
        self.finish_multi_cursor_edit(primary, secondary);
    }

    fn mark_text_mutated(&mut self) {
        self.dirty = true;
        self.text_revision = self.text_revision.saturating_add(1);
    }

    pub fn line_col(&self) -> (usize, usize) {
        self.line_col_for_cursor(self.cursor)
    }

    pub fn line_col_for_cursor(&self, cursor: usize) -> (usize, usize) {
        if self.len_chars() == 0 {
            return (0, 0);
        }
        let len = self.len_chars();
        let cursor = cursor.min(len);
        if cursor == len {
            let line = self.text.len_lines().saturating_sub(1);
            let start = self.text.line_to_char(line);
            let max_col = self.line_content_end(line).saturating_sub(start);
            return (line, max_col);
        }

        let line = self.text.char_to_line(cursor);
        let col = cursor.saturating_sub(self.text.line_to_char(line));
        (line, col)
    }

    /// Place the primary cursor at a logical character offset. Pointer placement
    /// clears secondary cursors; extending preserves the original anchor in
    /// either direction. Cursor-only changes never create an undo snapshot.
    pub fn place_cursor(&mut self, position: usize, selecting: bool) {
        let anchor = self.selection_anchor.unwrap_or(self.cursor);
        self.secondary_cursors.clear();
        self.secondary_selection_anchors.clear();
        self.cursor = position.min(self.len_chars());
        self.selection_anchor = selecting.then_some(anchor);
        self.goal_col = None;
    }

    pub fn set_cursor_line_col(&mut self, line: usize, col: usize) {
        self.cursor = self.char_index_for_line_col(line, col);
        self.clear_selection();
    }

    pub fn set_cursors(&mut self, primary: usize, secondary: Vec<usize>) {
        let len = self.len_chars();
        self.cursor = primary.min(len);
        self.secondary_cursors = secondary.into_iter().map(|pos| pos.min(len)).collect();
        self.selection_anchor = None;
        self.secondary_selection_anchors = vec![None; self.secondary_cursors.len()];
        self.normalize_secondary_pairs();
    }

    pub fn set_cursors_for_selected_lines(&mut self) -> Option<usize> {
        let (start, end) = self.primary_selection_range()?;
        let len = self.len_chars();
        if len == 0 {
            return None;
        }

        let (_, col) = self.line_col();
        let start_ref = start.min(len.saturating_sub(1));
        let end_ref = end.saturating_sub(1).min(len.saturating_sub(1));
        let start_line = self.text.char_to_line(start_ref);
        let end_line = self.text.char_to_line(end_ref);

        let mut cursors = Vec::new();
        for line in start_line..=end_line {
            cursors.push(self.char_index_for_line_col(line, col));
        }
        let primary = cursors[0];
        let secondary = cursors.into_iter().skip(1).collect();
        self.set_cursors(primary, secondary);
        Some(1 + self.secondary_cursors.len())
    }

    pub fn move_to_char_forward(&mut self, target: char) -> bool {
        let mut moved = false;
        if let Some(next) = self.move_to_char_forward_single(self.cursor, target) {
            self.cursor = next;
            moved = true;
        }
        let old = self.secondary_cursors.clone();
        self.secondary_cursors = old
            .into_iter()
            .map(|cursor| {
                if let Some(next) = self.move_to_char_forward_single(cursor, target) {
                    moved = true;
                    next
                } else {
                    cursor
                }
            })
            .collect();
        self.clear_selection();
        moved
    }

    pub fn move_to_char_backward(&mut self, target: char) -> bool {
        let mut moved = false;
        if let Some(next) = self.move_to_char_backward_single(self.cursor, target) {
            self.cursor = next;
            moved = true;
        }
        let old = self.secondary_cursors.clone();
        self.secondary_cursors = old
            .into_iter()
            .map(|cursor| {
                if let Some(next) = self.move_to_char_backward_single(cursor, target) {
                    moved = true;
                    next
                } else {
                    cursor
                }
            })
            .collect();
        self.clear_selection();
        moved
    }

    pub fn expand_region_next(&self) -> Option<(usize, usize)> {
        let chars: Vec<char> = self.text.chars().collect();
        self.expand_region_at(self.cursor, self.selection_anchor, &chars)
    }

    /// Ordered cursor/anchor pairs, primary first; selection identity is preserved.
    pub fn cursor_selections(&self) -> Vec<(usize, Option<usize>)> {
        std::iter::once((self.cursor, self.selection_anchor))
            .chain(
                self.secondary_cursors
                    .iter()
                    .copied()
                    .zip(self.secondary_selection_anchors.iter().copied()),
            )
            .collect()
    }

    /// Compute expansions against one immutable snapshot. Called on the app worker.
    pub fn expanded_regions(&self) -> Vec<Option<(usize, usize)>> {
        let chars: Vec<char> = self.text.chars().collect();
        self.cursor_selections()
            .into_iter()
            .map(|(cursor, anchor)| self.expand_region_at(cursor, anchor, &chars))
            .collect()
    }

    pub fn apply_expanded_regions(&mut self, regions: &[Option<(usize, usize)>]) -> usize {
        let mut pairs = self.cursor_selections();
        let mut count = 0;
        for (pair, region) in pairs.iter_mut().zip(regions) {
            if let Some((start, end)) = region {
                *pair = (
                    (*end).min(self.len_chars()),
                    Some((*start).min(self.len_chars())),
                );
                count += 1;
            }
        }
        self.cursor = pairs[0].0;
        self.selection_anchor = pairs[0].1;
        self.secondary_cursors = pairs.iter().skip(1).map(|pair| pair.0).collect();
        self.secondary_selection_anchors = pairs.iter().skip(1).map(|pair| pair.1).collect();
        self.normalize_secondary_pairs();
        self.collapse_empty_selection();
        count
    }

    fn expand_region_at(
        &self,
        cursor: usize,
        anchor: Option<usize>,
        chars: &[char],
    ) -> Option<(usize, usize)> {
        let len = self.len_chars();
        if len == 0 {
            return None;
        }
        let cursor = cursor.min(len);
        let current = anchor
            .map(|anchor| (anchor.min(cursor), anchor.max(cursor)))
            .unwrap_or((cursor, cursor));
        let mut candidates = Vec::new();

        let pivot = if current.0 < current.1 {
            current.0
        } else {
            cursor.min(len.saturating_sub(1))
        };

        let mut has_word_candidate = false;
        if let Some(word) = word_range_at(chars, pivot)
            && range_contains(word, current)
        {
            has_word_candidate = true;
            candidates.push(word);
        }
        if current.0 == current.1
            && !has_word_candidate
            && let Some(ch) = char_range_at(cursor, len)
        {
            candidates.push(ch);
        }

        for quote in ['"', '\'', '`'] {
            if let Some((left, right)) = enclosing_quote_range(chars, current.0, current.1, quote)
            {
                if left + 1 <= right {
                    candidates.push((left + 1, right));
                }
                candidates.push((left, right + 1));
            }
        }

        for (open, close) in [('(', ')'), ('[', ']'), ('{', '}')] {
            if let Some((left, right)) =
                enclosing_pair_range(chars, current.0, current.1, open, close)
            {
                if left + 1 <= right {
                    candidates.push((left + 1, right));
                }
                candidates.push((left, right + 1));
            }
        }

        if let Some(line_range) = line_range_for_selection(self, current.0, current.1) {
            candidates.push(line_range);
            if let Some(paragraph_range) =
                paragraph_range_for_selection(self, line_range.0, line_range.1)
            {
                candidates.push(paragraph_range);
            }
        }
        candidates.push((0, len));

        candidates.retain(|(start, end)| start < end && *start <= current.0 && *end >= current.1);
        candidates.sort_by_key(|(start, end)| (end - start, *start, *end));
        candidates.dedup();
        candidates
            .into_iter()
            .find(|candidate| is_strict_superset(*candidate, current))
    }

    fn move_word_left_single(&self, cursor: usize) -> usize {
        if cursor == 0 {
            return 0;
        }

        let mut idx = cursor.saturating_sub(1);
        while idx > 0 && !is_word_char(self.text.char(idx)) {
            idx = idx.saturating_sub(1);
        }
        while idx > 0 && is_word_char(self.text.char(idx.saturating_sub(1))) {
            idx = idx.saturating_sub(1);
        }
        idx
    }

    fn move_word_right_single(&self, cursor: usize) -> usize {
        let len = self.len_chars();
        if cursor >= len {
            return len;
        }

        let mut idx = cursor;
        if idx < len && is_word_char(self.text.char(idx)) {
            while idx < len && is_word_char(self.text.char(idx)) {
                idx += 1;
            }
        }
        while idx < len && !is_word_char(self.text.char(idx)) {
            idx += 1;
        }
        idx.min(len)
    }

    fn move_word_end_left_single(&self, cursor: usize) -> usize {
        let len = self.len_chars();
        if len == 0 || cursor == 0 {
            return 0;
        }
        let mut idx = cursor.saturating_sub(1).min(len.saturating_sub(1));
        while idx > 0 && !is_word_char(self.text.char(idx)) {
            idx = idx.saturating_sub(1);
        }
        while idx > 0 && is_word_char(self.text.char(idx)) {
            idx = idx.saturating_sub(1);
        }
        if !is_word_char(self.text.char(idx)) && idx < len.saturating_sub(1) {
            idx += 1;
        }
        if idx > 0 {
            idx = idx.saturating_sub(1);
            while idx > 0 && !is_word_char(self.text.char(idx)) {
                idx = idx.saturating_sub(1);
            }
            while idx > 0 && is_word_char(self.text.char(idx.saturating_sub(1))) {
                idx = idx.saturating_sub(1);
            }
        }
        let mut end = idx;
        while end < len && is_word_char(self.text.char(end)) {
            end += 1;
        }
        end
    }

    fn move_word_end_right_single(&self, cursor: usize) -> usize {
        let len = self.len_chars();
        let mut idx = cursor.min(len);
        while idx < len && !is_word_char(self.text.char(idx)) {
            idx += 1;
        }
        while idx < len && is_word_char(self.text.char(idx)) {
            idx += 1;
        }
        idx
    }

    fn move_to_char_forward_single(&self, cursor: usize, target: char) -> Option<usize> {
        let len = self.len_chars();
        if len == 0 || cursor >= len {
            return None;
        }
        let line = self.text.char_to_line(cursor);
        let line_end = self.text.line_to_char(line + 1);
        let search_start = (cursor + 1).min(line_end);
        for idx in search_start..line_end {
            let ch = self.text.char(idx);
            if is_line_break(ch) {
                break;
            }
            if ch == target {
                return Some(idx);
            }
        }
        None
    }

    fn move_to_char_backward_single(&self, cursor: usize, target: char) -> Option<usize> {
        let len = self.len_chars();
        if len == 0 || cursor == 0 {
            return None;
        }
        let clamped = cursor.min(len);
        let line = self.text.char_to_line(clamped.saturating_sub(1));
        let line_start = self.text.line_to_char(line);
        let search_end = clamped.saturating_sub(1);
        for idx in (line_start..=search_end).rev() {
            if self.text.char(idx) == target {
                return Some(idx);
            }
            if idx == 0 {
                break;
            }
        }
        None
    }

    fn sorted_unique_cursors(&self) -> Vec<usize> {
        let mut out = Vec::with_capacity(1 + self.secondary_cursors.len());
        out.push(self.cursor.min(self.len_chars()));
        out.extend(
            self.secondary_cursors
                .iter()
                .copied()
                .map(|pos| pos.min(self.len_chars())),
        );
        out.sort_unstable();
        out.dedup();
        out
    }

    fn add_cursor_vertical(&mut self, direction: isize) -> bool {
        let step = direction.signum();
        if step == 0 {
            return false;
        }
        let all = self.sorted_unique_cursors();
        if all.is_empty() {
            return false;
        }
        let (mut anchor_line, anchor_col) = if step < 0 {
            self.line_col_for_cursor(all[0])
        } else {
            self.line_col_for_cursor(*all.last().unwrap_or(&self.cursor))
        };
        let max_line = self.line_count().saturating_sub(1);

        loop {
            if step < 0 {
                if anchor_line == 0 {
                    return false;
                }
                anchor_line = anchor_line.saturating_sub(1);
            } else if anchor_line >= max_line {
                return false;
            } else {
                anchor_line = anchor_line.saturating_add(1);
            }

            let pos = self.char_index_for_line_col(anchor_line, anchor_col);
            if pos == self.cursor || self.secondary_cursors.contains(&pos) {
                continue;
            }
            self.secondary_cursors.push(pos);
            self.secondary_selection_anchors.push(None);
            self.normalize_secondary_pairs();
            return true;
        }
    }

    fn update_selection_for_motion(&mut self, selecting: bool) {
        if selecting {
            if self.selection_anchor.is_none() {
                self.selection_anchor = Some(self.cursor);
            }
            if self.secondary_selection_anchors.len() < self.secondary_cursors.len() {
                self.secondary_selection_anchors
                    .resize(self.secondary_cursors.len(), None);
            }
            for (idx, cursor) in self.secondary_cursors.iter().enumerate() {
                if self.secondary_selection_anchors[idx].is_none() {
                    self.secondary_selection_anchors[idx] = Some(*cursor);
                }
            }
        } else {
            self.clear_selection();
        }
    }

    fn collapse_empty_selection(&mut self) {
        if self.selection_anchor == Some(self.cursor) {
            self.selection_anchor = None;
        }
        for (idx, cursor) in self.secondary_cursors.iter().enumerate() {
            if let Some(anchor) = self.secondary_selection_anchors[idx]
                && anchor == *cursor
            {
                self.secondary_selection_anchors[idx] = None;
            }
        }
    }

    fn normalize_secondary_pairs(&mut self) {
        let mut pairs = self
            .secondary_cursors
            .iter()
            .copied()
            .zip(self.secondary_selection_anchors.iter().copied())
            .filter(|(cursor, _)| *cursor != self.cursor)
            .collect::<Vec<_>>();
        pairs.sort_by_key(|(cursor, _)| *cursor);
        pairs.dedup_by(|a, b| a.0 == b.0);
        self.secondary_cursors = pairs.iter().map(|(cursor, _)| *cursor).collect();
        self.secondary_selection_anchors = pairs.into_iter().map(|(_, anchor)| anchor).collect();
    }

    fn char_index_for_line_col(&self, line: usize, col: usize) -> usize {
        let line = line.min(self.text.len_lines().saturating_sub(1));
        let start = self.text.line_to_char(line);
        let max_col = self.line_content_end(line).saturating_sub(start);
        start + col.min(max_col)
    }

    fn first_text_col_char_index(&self, line: usize) -> usize {
        let line = line.min(self.text.len_lines().saturating_sub(1));
        let start = self.text.line_to_char(line);
        let end = self.text.line_to_char(line + 1);
        for idx in start..end {
            let ch = self.text.char(idx);
            if is_line_break(ch) {
                break;
            }
            if ch != ' ' && ch != '\t' {
                return idx;
            }
        }
        start
    }
}

fn map_cursor_after_deletions(pos: usize, ranges: &[(usize, usize)]) -> usize {
    let mut deleted_before = 0usize;
    for &(start, end) in ranges {
        if pos >= end {
            deleted_before += end - start;
            continue;
        }
        if pos >= start {
            return start.saturating_sub(deleted_before);
        }
        break;
    }
    pos.saturating_sub(deleted_before)
}

fn map_cursor_after_insertions(pos: usize, insertion_points: &[usize]) -> usize {
    let mut inserted_before_or_at = 0usize;
    for &point in insertion_points {
        if point <= pos {
            inserted_before_or_at += 1;
        } else {
            break;
        }
    }
    pos + inserted_before_or_at
}

fn merge_ranges(mut ranges: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    if ranges.is_empty() {
        return ranges;
    }
    ranges.sort_unstable();
    let mut merged = vec![ranges[0]];
    for (start, end) in ranges.into_iter().skip(1) {
        if let Some((_, last_end)) = merged.last_mut()
            && start <= *last_end
        {
            *last_end = (*last_end).max(end);
        } else {
            merged.push((start, end));
        }
    }
    merged
}

fn is_matching_pair(opening: char, closing: char) -> bool {
    matches!(
        (opening, closing),
        ('(', ')') | ('[', ']') | ('<', '>') | ('"', '"') | ('\'', '\'')
    )
}

#[derive(Debug)]
pub struct EditorState {
    pub buffers: Vec<Buffer>,
    pub current_buffer: usize,
    next_id: usize,
}

impl EditorState {
    /// Build a one-buffer presentation snapshot for drawing a non-active pane.
    /// Editing must always be dispatched to the owning `App`, never to this view.
    pub fn frontend_view_for_buffer(&self, buffer_id: usize) -> Option<Self> {
        let buffer = self.buffers.iter().find(|buffer| buffer.id == buffer_id)?;
        Some(Self {
            buffers: vec![buffer.frontend_view_snapshot()],
            current_buffer: 0,
            next_id: self.next_id,
        })
    }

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

    pub fn find_buffer_index_by_id(&self, id: usize) -> Option<usize> {
        self.buffers
            .iter()
            .enumerate()
            .find(|(_, buffer)| buffer.id == id)
            .map(|(idx, _)| idx)
    }

    pub fn remove_buffer_by_id(&mut self, id: usize) -> Option<Buffer> {
        let idx = self.find_buffer_index_by_id(id)?;
        self.remove_buffer_by_index(idx)
    }

    pub fn remove_buffer_by_index(&mut self, idx: usize) -> Option<Buffer> {
        if self.buffers.len() <= 1 || idx >= self.buffers.len() {
            return None;
        }
        let removed = self.buffers.remove(idx);
        if self.current_buffer > idx {
            self.current_buffer = self.current_buffer.saturating_sub(1);
        } else if self.current_buffer == idx {
            self.current_buffer = idx.min(self.buffers.len().saturating_sub(1));
        }
        Some(removed)
    }
}

fn git_diff_hunk_lines(text: &str) -> Vec<usize> {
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

fn is_word_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

fn char_range_at(cursor: usize, len: usize) -> Option<(usize, usize)> {
    if len == 0 {
        return None;
    }
    if cursor < len {
        Some((cursor, cursor + 1))
    } else {
        Some((len.saturating_sub(1), len))
    }
}

fn word_range_at(chars: &[char], index: usize) -> Option<(usize, usize)> {
    if chars.is_empty() {
        return None;
    }
    let mut idx = index.min(chars.len().saturating_sub(1));
    if !is_word_char(chars[idx]) {
        if idx > 0 && is_word_char(chars[idx - 1]) {
            idx -= 1;
        } else {
            return None;
        }
    }
    let mut start = idx;
    while start > 0 && is_word_char(chars[start - 1]) {
        start -= 1;
    }
    let mut end = idx + 1;
    while end < chars.len() && is_word_char(chars[end]) {
        end += 1;
    }
    Some((start, end))
}

fn range_contains(container: (usize, usize), inner: (usize, usize)) -> bool {
    container.0 <= inner.0 && container.1 >= inner.1
}

fn is_strict_superset(container: (usize, usize), inner: (usize, usize)) -> bool {
    range_contains(container, inner) && (container.0 < inner.0 || container.1 > inner.1)
}

fn enclosing_quote_range(
    chars: &[char],
    start: usize,
    end: usize,
    quote: char,
) -> Option<(usize, usize)> {
    if chars.is_empty() {
        return None;
    }
    let bounded_start = start.min(chars.len().saturating_sub(1));
    let bounded_end = end.min(chars.len());
    let mut best: Option<(usize, usize)> = None;

    for left in (0..=bounded_start).rev() {
        if chars[left] != quote || is_escaped(chars, left) {
            continue;
        }
        let mut right = left + 1;
        while right < chars.len() {
            if chars[right] == quote && !is_escaped(chars, right) {
                if left <= start && right + 1 >= bounded_end {
                    let candidate = (left, right);
                    if best
                        .map(|old| (old.1 - old.0) > (candidate.1 - candidate.0))
                        .unwrap_or(true)
                    {
                        best = Some(candidate);
                    }
                }
                break;
            }
            right += 1;
        }
    }
    best
}

fn is_escaped(chars: &[char], idx: usize) -> bool {
    if idx == 0 {
        return false;
    }
    let mut backslashes = 0usize;
    let mut cur = idx;
    while cur > 0 {
        let prev = cur - 1;
        if chars[prev] == '\\' {
            backslashes += 1;
            cur -= 1;
        } else {
            break;
        }
    }
    backslashes % 2 == 1
}

fn enclosing_pair_range(
    chars: &[char],
    start: usize,
    end: usize,
    open: char,
    close: char,
) -> Option<(usize, usize)> {
    if chars.is_empty() {
        return None;
    }
    let bounded_end = end.min(chars.len());
    let mut best: Option<(usize, usize)> = None;
    let mut stack = Vec::new();
    for (right, ch) in chars.iter().enumerate() {
        if *ch == open {
            stack.push(right);
        } else if *ch == close
            && let Some(left) = stack.pop()
        {
            if left <= start && right + 1 >= bounded_end {
                let candidate = (left, right);
                if best.map(|old| old.1 - old.0 > right - left).unwrap_or(true) {
                    best = Some(candidate);
                }
            }
        }
    }
    best
}

fn line_range_for_selection(buffer: &Buffer, start: usize, end: usize) -> Option<(usize, usize)> {
    let len = buffer.len_chars();
    if len == 0 {
        return None;
    }
    let start_ref = start.min(len.saturating_sub(1));
    let end_ref = if end > start {
        end.saturating_sub(1).min(len.saturating_sub(1))
    } else {
        start_ref
    };
    let start_line = buffer.text.char_to_line(start_ref);
    let end_line = buffer.text.char_to_line(end_ref);
    let line_start = buffer.text.line_to_char(start_line);
    let line_end = buffer.text.line_to_char(end_line + 1);
    Some((line_start, line_end))
}

fn paragraph_range_for_selection(
    buffer: &Buffer,
    line_start_char: usize,
    line_end_char: usize,
) -> Option<(usize, usize)> {
    let total_lines = buffer.line_count();
    if total_lines == 0 {
        return None;
    }
    let start_line = buffer
        .text
        .char_to_line(line_start_char.min(buffer.len_chars()));
    let end_ref = line_end_char.saturating_sub(1).min(buffer.len_chars());
    let end_line = if buffer.len_chars() == 0 {
        0
    } else {
        buffer
            .text
            .char_to_line(end_ref.min(buffer.len_chars().saturating_sub(1)))
    };
    let mut top = start_line;
    while top > 0 && !line_is_blank(&buffer.text, top - 1) {
        top -= 1;
    }
    let mut bottom = end_line;
    while bottom + 1 < total_lines && !line_is_blank(&buffer.text, bottom + 1) {
        bottom += 1;
    }
    let para_start = buffer.text.line_to_char(top);
    let para_end = buffer.text.line_to_char(bottom + 1);
    Some((para_start, para_end))
}

fn line_is_blank(text: &Rope, line: usize) -> bool {
    text.line(line).to_string().trim().is_empty()
}

/// Index of the last line that actually holds content. A trailing newline makes
/// ropey report one extra empty line, which structural line moves must ignore.
fn last_content_line(text: &Rope) -> usize {
    let lines = text.len_lines();
    if lines > 1 && text.len_chars() > 0 && is_line_break(text.char(text.len_chars() - 1)) {
        lines - 2
    } else {
        lines.saturating_sub(1)
    }
}

/// Splits one Rope line into its content and terminator.
fn split_line_terminator(line: &str) -> (&str, &str) {
    if let Some(rest) = line.strip_suffix('\n') {
        match rest.strip_suffix('\r') {
            Some(content) => (content, &line[content.len()..]),
            None => (rest, &line[rest.len()..]),
        }
    } else {
        match line.chars().last().filter(|ch| is_line_break(*ch)) {
            Some(ch) => line.split_at(line.len() - ch.len_utf8()),
            None => (line, ""),
        }
    }
}

fn shift_after_removal(pos: usize, start: usize, end: usize) -> usize {
    if pos <= start {
        pos
    } else if pos >= end {
        pos - (end - start)
    } else {
        start
    }
}

struct NewlineEdit {
    start: usize,
    end: usize,
    insert: String,
    cursor_offset: usize,
}

fn newline_insert(
    text: &Rope,
    pos: usize,
    indentation: Option<&IndentationContext>,
    markdown_lists: bool,
) -> NewlineEdit {
    if markdown_lists && let Some(edit) = markdown_bullet_newline(text, pos) {
        return edit;
    }
    let insert = smart_indent_insert(text, pos, indentation);
    let cursor_offset = insert.chars().count();
    NewlineEdit {
        start: pos,
        end: pos,
        insert,
        cursor_offset,
    }
}

fn previous_cursor_position(text: &Rope, pos: usize) -> usize {
    let previous = pos.saturating_sub(1);
    if previous > 0 && text.char(previous) == '\n' && text.char(previous - 1) == '\r' {
        previous - 1
    } else {
        previous
    }
}

fn next_cursor_position(text: &Rope, pos: usize) -> usize {
    let next = (pos + 1).min(text.len_chars());
    if next < text.len_chars() && text.char(pos) == '\r' && text.char(next) == '\n' {
        next + 1
    } else {
        next
    }
}

/// Line break characters recognized by Rope's default Unicode-line support.
pub(crate) fn is_line_break(ch: char) -> bool {
    matches!(
        ch,
        '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}'
    )
}

/// End of display content, excluding the Rope line's terminator.
pub(crate) fn line_content_end(text: &Rope, line: usize) -> usize {
    let start = text.line_to_char(line);
    let mut end = text.line_to_char(line + 1);
    if end > start && is_line_break(text.char(end - 1)) {
        let last = text.char(end - 1);
        end -= 1;
        if last == '\n' && end > start && text.char(end - 1) == '\r' {
            end -= 1;
        }
    }
    end
}

/// Use the current line's ending, or the previous line's at an unterminated EOF.
/// This is bounded to two Rope lines rather than scanning the document.
fn newline_at(text: &Rope, pos: usize) -> &'static str {
    let line = text.char_to_line(pos.min(text.len_chars()));
    for idx in [line, line.saturating_sub(1)] {
        let end = text.line_to_char(idx + 1);
        let content_end = line_content_end(text, idx);
        if end - content_end == 2 {
            return "\r\n";
        }
        if end > content_end {
            return match text.char(content_end) {
                '\r' => "\r",
                '\u{b}' => "\u{b}",
                '\u{c}' => "\u{c}",
                '\u{85}' => "\u{85}",
                '\u{2028}' => "\u{2028}",
                '\u{2029}' => "\u{2029}",
                _ => "\n",
            };
        }
    }
    "\n"
}

fn markdown_bullet_newline(text: &Rope, pos: usize) -> Option<NewlineEdit> {
    let len = text.len_chars();
    let pos = pos.min(len);
    let line = text.char_to_line(pos);
    let line_start = text.line_to_char(line);
    let line_end = text.line_to_char(line + 1);
    let line_content_end = line_content_end(text, line);
    let newline = newline_at(text, pos);
    let line_content = text.slice(line_start..line_content_end).to_string();
    let trimmed = line_content.trim();
    let Some(rest) = trimmed.strip_prefix('-') else {
        return None;
    };
    let todo_marker = if let Some(todo_rest) = rest.trim_start().strip_prefix("[ ]") {
        Some(("[ ]", todo_rest))
    } else if let Some(todo_rest) = rest.trim_start().strip_prefix("[x]") {
        Some(("[ ]", todo_rest))
    } else if let Some(todo_rest) = rest.trim_start().strip_prefix("[X]") {
        Some(("[ ]", todo_rest))
    } else {
        None
    };
    let rest_for_validation = todo_marker.map(|(_, rest)| rest).unwrap_or(rest);
    if !rest_for_validation.is_empty()
        && !rest_for_validation.starts_with(char::is_whitespace)
        && !rest_for_validation.chars().all(|ch| ch.is_whitespace())
    {
        return None;
    }

    if rest.chars().all(|ch| ch.is_whitespace()) {
        if line_content_end < line_end {
            return Some(NewlineEdit {
                start: line_start,
                end: line_content_end,
                insert: String::new(),
                cursor_offset: line_end - line_content_end,
            });
        }
        return Some(NewlineEdit {
            start: line_start,
            end: line_content_end,
            insert: newline.to_string(),
            cursor_offset: newline.chars().count(),
        });
    }

    let indent = leading_whitespace(&line_content);
    let insert = if let Some((marker, _)) = todo_marker {
        format!("{newline}{indent}- {marker} ")
    } else {
        format!("{newline}{indent}- ")
    };
    let cursor_offset = insert.chars().count();
    Some(NewlineEdit {
        start: pos,
        end: pos,
        insert,
        cursor_offset,
    })
}

fn smart_indent_insert(
    text: &Rope,
    pos: usize,
    indentation: Option<&IndentationContext>,
) -> String {
    let Some(indentation) = indentation else {
        return newline_at(text, pos).to_string();
    };
    let len = text.len_chars();
    let pos = pos.min(len);
    let line = text.char_to_line(pos);
    let line_start = text.line_to_char(line);
    let line_end = text.line_to_char(line + 1);
    let before = text.slice(line_start..pos);
    let after = text.slice(pos..line_end);
    // Copy only indentation that will be inserted, never the line's contents.
    let mut indent: String = before.chars().take_while(|ch| ch.is_whitespace()).collect();

    if indent.chars().count() == before.len_chars()
        && let Some(prev_indent) = &indentation.previous_indent
    {
        indent.clone_from(prev_indent);
    }

    let previous_non_ws = before
        .chars_at(before.len_chars())
        .reversed()
        .take(INDENT_SCAN_CHARS)
        .find(|ch| !ch.is_whitespace());
    let next_non_ws = after
        .chars()
        .take(INDENT_SCAN_CHARS)
        .find(|ch| !ch.is_whitespace());
    let opens_block = matches!(
        previous_non_ws,
        Some('{') | Some('(') | Some('[') | Some(':')
    );
    let closes_block = matches!(next_non_ws, Some('}') | Some(')') | Some(']'));

    if opens_block {
        indent.push_str(&indentation.unit);
    } else if closes_block {
        indent = dedent_once(&indent, &indentation.unit);
    }
    format!("{}{indent}", newline_at(text, pos))
}

fn leading_whitespace(input: &str) -> String {
    input.chars().take_while(|ch| ch.is_whitespace()).collect()
}

// Interactive inference inspects the current line and a fixed local lookback,
// not the whole prefix. Long whitespace prefixes are inconclusive samples.
const INDENT_LOOKBACK_LINES: usize = 128;
const INDENT_SCAN_CHARS: usize = 256;

struct IndentationContext {
    unit: String,
    previous_indent: Option<String>,
}

struct LineIndentSample {
    indent: String,
    nonblank: bool,
}

/// Transaction-local caches share samples across overlapping multi-cursor
/// windows and inference across cursors on the same source line. They borrow the
/// immutable pre-edit Rope, so edits/undo cannot leave stale cached inference.
struct IndentationInference<'a> {
    text: &'a Rope,
    preferred_unit: &'a str,
    samples: HashMap<usize, LineIndentSample>,
    contexts: HashMap<usize, IndentationContext>,
}

impl<'a> IndentationInference<'a> {
    fn new(text: &'a Rope, preferred_unit: Option<&'a str>) -> Self {
        Self {
            text,
            preferred_unit: preferred_unit.unwrap_or("    "),
            samples: HashMap::new(),
            contexts: HashMap::new(),
        }
    }

    fn context(&mut self, from_line: usize) -> &IndentationContext {
        if !self.contexts.contains_key(&from_line) {
            let mut smallest_spaces: Option<usize> = None;
            let mut tabs = false;
            let mut previous_indent = None;
            let text = self.text;
            for line in (from_line.saturating_sub(INDENT_LOOKBACK_LINES)..=from_line).rev() {
                let sample = self.samples.entry(line).or_insert_with(|| {
                    let mut indent = String::new();
                    let mut nonblank = false;
                    for ch in text.line(line).chars().take(INDENT_SCAN_CHARS) {
                        if !ch.is_whitespace() {
                            nonblank = true;
                            break;
                        }
                        indent.push(ch);
                    }
                    LineIndentSample { indent, nonblank }
                });
                if !sample.nonblank {
                    continue;
                }
                if line < from_line && previous_indent.is_none() {
                    previous_indent = Some(sample.indent.clone());
                }
                tabs |= sample.indent.contains('\t');
                let spaces = sample.indent.chars().take_while(|ch| *ch == ' ').count();
                if spaces > 0 {
                    smallest_spaces = Some(smallest_spaces.map_or(spaces, |n| n.min(spaces)));
                }
            }
            let unit = if tabs {
                "\t".to_string()
            } else {
                match smallest_spaces {
                    Some(spaces) if spaces <= 2 => " ".repeat(spaces),
                    Some(_) => "    ".to_string(),
                    None => self.preferred_unit.to_string(),
                }
            };
            self.contexts.insert(
                from_line,
                IndentationContext {
                    unit,
                    previous_indent,
                },
            );
        }
        self.contexts.get(&from_line).expect("inferred context")
    }
}

fn dedent_once(indent: &str, unit: &str) -> String {
    if let Some(dedented) = indent.strip_suffix(unit) {
        return dedented.to_string();
    }
    indent
        .chars()
        .take(indent.chars().count().saturating_sub(1))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Buffer, INDENT_LOOKBACK_LINES, INDENT_SCAN_CHARS, IndentationInference};

    #[test]
    fn move_right_stops_at_eof() {
        let mut b = Buffer::scratch(0);
        b.text = ropey::Rope::from_str("abc");
        b.cursor = 3;
        b.move_right(false);
        assert_eq!(b.cursor, 3);
    }

    #[test]
    fn line_end_is_insertion_point() {
        let mut b = Buffer::scratch(0);
        b.text = ropey::Rope::from_str("abc\n");
        b.set_cursor_line_col(0, usize::MAX);
        assert_eq!(b.cursor, 3);
        b.insert_char('x');
        assert_eq!(b.text.to_string(), "abcx\n");
    }

    #[test]
    fn multi_cursor_insert_and_backspace() {
        let mut b = Buffer::scratch(0);
        b.text = ropey::Rope::from_str("ab\ncd");
        b.set_cursor_line_col(0, 1);
        assert!(b.add_cursor_below());
        b.insert_char('X');
        assert_eq!(b.text.to_string(), "aXb\ncXd");
        b.backspace();
        assert_eq!(b.text.to_string(), "ab\ncd");
    }

    #[test]
    fn insert_paired_delimiter_places_cursor_between() {
        let mut b = Buffer::scratch(0);
        b.text = ropey::Rope::from_str("abc");
        b.set_cursor_line_col(0, 1);
        b.insert_paired_delimiter('(', ')');
        assert_eq!(b.text.to_string(), "a()bc");
        assert_eq!(b.cursor, 2);
    }

    #[test]
    fn insert_paired_delimiter_wraps_selection() {
        let mut b = Buffer::scratch(0);
        b.text = ropey::Rope::from_str("word");
        b.set_primary_selection(0, 4);
        b.insert_paired_delimiter('(', ')');
        assert_eq!(b.text.to_string(), "(word)");
        assert_eq!(b.cursor, 6);
        assert!(b.selection_ranges().is_empty());
    }

    #[test]
    fn backspace_deletes_empty_delimiter_pair() {
        let mut b = Buffer::scratch(0);
        b.text = ropey::Rope::from_str("()");
        b.set_cursor_line_col(0, 1);
        b.backspace();
        assert_eq!(b.text.to_string(), "");
        assert_eq!(b.cursor, 0);
    }

    #[test]
    fn delete_forward_deletes_empty_delimiter_pair() {
        let mut b = Buffer::scratch(0);
        b.text = ropey::Rope::from_str("()");
        b.set_cursor_line_col(0, 0);
        b.delete_forward();
        assert_eq!(b.text.to_string(), "");
        assert_eq!(b.cursor, 0);
    }

    #[test]
    fn mirrored_selection_delete() {
        let mut b = Buffer::scratch(0);
        b.text = ropey::Rope::from_str("abc\ndef");
        b.set_cursor_line_col(0, 0);
        assert!(b.add_cursor_below());
        b.move_right(true);
        b.move_right(true);
        assert_eq!(b.selection_ranges(), vec![(0, 2), (4, 6)]);
        assert!(b.delete_selections());
        assert_eq!(b.text.to_string(), "c\nf");
    }

    #[test]
    fn add_cursor_above_repeats_upward() {
        let mut b = Buffer::scratch(0);
        b.text = ropey::Rope::from_str("a\nb\nc\nd");
        b.set_cursor_line_col(2, 0);

        assert!(b.add_cursor_above());
        assert!(b.add_cursor_above());
        assert!(!b.add_cursor_above());

        let lines = b
            .secondary_cursors()
            .iter()
            .map(|&cursor| b.line_col_for_cursor(cursor).0)
            .collect::<Vec<_>>();
        assert_eq!(lines, vec![0, 1]);
    }

    #[test]
    fn add_cursor_below_repeats_downward() {
        let mut b = Buffer::scratch(0);
        b.text = ropey::Rope::from_str("a\nb\nc\nd");
        b.set_cursor_line_col(1, 0);

        assert!(b.add_cursor_below());
        assert!(b.add_cursor_below());
        assert!(!b.add_cursor_below());

        let lines = b
            .secondary_cursors()
            .iter()
            .map(|&cursor| b.line_col_for_cursor(cursor).0)
            .collect::<Vec<_>>();
        assert_eq!(lines, vec![2, 3]);
    }

    #[test]
    fn smart_newline_indents_after_brace() {
        let mut b = Buffer::scratch(0);
        b.text = ropey::Rope::from_str("fn main() {\n}");
        b.set_cursor_line_col(0, usize::MAX);
        b.insert_newline_with_smart_indent(true, None, false);
        assert_eq!(b.text.to_string(), "fn main() {\n    \n}");
    }

    #[test]
    fn indentation_inference_preserves_local_style_and_fallback() {
        for (text, preferred, expected) in [
            ("root\n block", None, " "),
            ("root\n  block", None, "  "),
            ("root\n    block", None, "    "),
            ("  block\n    nested", None, "  "),
            ("  block\n\tnested", None, "\t"),
            ("\t  \n  block", None, "  "),
            ("root", Some("\t"), "\t"),
            ("root", None, "    "),
        ] {
            let mut buffer = Buffer::scratch(0);
            buffer.replace_text(text, false);
            buffer.cursor = buffer.len_chars();
            assert_eq!(buffer.indent_unit(preferred), expected, "{text:?}");
        }
    }

    #[test]
    fn indentation_inference_caps_lookback_and_shares_overlapping_samples() {
        let text = ropey::Rope::from_str(&format!("\told\n{}last", "  local\n".repeat(20_000)));
        let last = text.len_lines() - 1;
        let mut inference = IndentationInference::new(&text, Some("\t"));
        assert_eq!(inference.context(last).unit, "  ");
        assert_eq!(inference.samples.len(), INDENT_LOOKBACK_LINES + 1);
        assert!(!inference.samples.contains_key(&0));
        inference.context(last);
        assert_eq!(inference.contexts.len(), 1);
        inference.context(last - 1);
        assert_eq!(inference.contexts.len(), 2);
        assert_eq!(inference.samples.len(), INDENT_LOOKBACK_LINES + 2);
    }

    #[test]
    fn smart_newline_blank_line_inheritance_is_local() {
        for (blank_lines, expected) in [(2, "\n  "), (INDENT_LOOKBACK_LINES + 1, "\n")] {
            let mut buffer = Buffer::scratch(0);
            buffer.replace_text(&format!("  code\n{}", "\n".repeat(blank_lines)), false);
            buffer.cursor = buffer.len_chars();
            let start = buffer.cursor;
            buffer.insert_newline_with_smart_indent(true, None, false);
            assert_eq!(buffer.text.slice(start..).to_string(), expected);
        }
    }

    #[test]
    fn smart_newline_keeps_per_cursor_local_styles_and_one_undo_transaction() {
        let mut buffer = Buffer::scratch(0);
        let original = format!(
            "\tcode\nfirst {{\n{}  second {{",
            "\n".repeat(INDENT_LOOKBACK_LINES + 1)
        );
        buffer.replace_text(&original, false);
        let first = buffer.char_index_for_line_col(1, usize::MAX);
        let second = buffer.len_chars();
        buffer.set_cursors(first, vec![second]);
        buffer.insert_newline_with_smart_indent(true, None, false);
        assert_eq!(buffer.text.slice(first..first + 2).to_string(), "\n\t");
        assert_eq!(buffer.text.slice(second + 2..).to_string(), "\n    ");
        let edited = buffer.text.clone();
        buffer.undo();
        assert_eq!(buffer.text.to_string(), original);
        assert_eq!(buffer.cursor, first);
        assert_eq!(buffer.secondary_cursors(), &[second]);
        buffer.redo();
        assert_eq!(buffer.text, edited);

        buffer.replace_text("{a{", false);
        buffer.set_cursors(1, vec![3]);
        buffer.insert_newline_with_smart_indent(true, Some("  "), false);
        assert_eq!(buffer.text.to_string(), "{\n  a{\n  ");
        assert_eq!(buffer.cursor, 4);
        assert_eq!(buffer.secondary_cursors(), &[9]);
    }

    #[test]
    fn smart_newline_reads_long_line_delimiters_without_copying_line_content() {
        let mut buffer = Buffer::scratch(0);
        let original = format!("    {} {{}}", "界".repeat(100_000));
        buffer.replace_text(&original, false);
        buffer.cursor = buffer.len_chars() - 1;
        let start = buffer.cursor;
        buffer.insert_newline_with_smart_indent(true, None, false);
        assert_eq!(buffer.text.slice(start..).to_string(), "\n        }");
        buffer.undo();
        buffer.set_cursor_line_col(0, 4);
        buffer.insert_newline_with_smart_indent(true, None, false);
        assert_eq!(buffer.text.slice(0..10).to_string(), "    \n    界");

        buffer.replace_text("    }", false);
        buffer.cursor = 4;
        buffer.insert_newline_with_smart_indent(true, None, false);
        assert_eq!(buffer.text.to_string(), "    \n}");
        buffer.replace_text("    {", false);
        buffer.cursor = buffer.len_chars();
        buffer.insert_newline_with_smart_indent(false, None, false);
        assert_eq!(buffer.text.to_string(), "    {\n");
    }

    #[test]
    fn indentation_sampling_and_delimiter_lookaround_have_character_budgets() {
        let mut buffer = Buffer::scratch(0);
        buffer.replace_text(&format!("{}code", " ".repeat(INDENT_SCAN_CHARS)), false);
        buffer.cursor = buffer.len_chars();
        assert_eq!(buffer.indent_unit(Some("\t")), "\t");
        buffer.insert_newline_with_smart_indent(true, Some("\t"), false);
        // Current indentation is preserved even when too long to infer a unit.
        assert_eq!(buffer.text.line(1).len_chars(), INDENT_SCAN_CHARS);

        buffer.replace_text(&format!("{{{}", " ".repeat(INDENT_SCAN_CHARS)), false);
        buffer.cursor = buffer.len_chars();
        let start = buffer.cursor;
        buffer.insert_newline_with_smart_indent(true, None, false);
        assert_eq!(buffer.text.slice(start..).to_string(), "\n");
    }

    #[test]
    fn markdown_newline_continues_dash_bullet() {
        let mut b = Buffer::scratch(0);
        b.text = ropey::Rope::from_str("- item");
        b.set_cursor_line_col(0, usize::MAX);
        b.insert_newline_with_smart_indent(false, None, true);
        assert_eq!(b.text.to_string(), "- item\n- ");
        assert_eq!(b.cursor, b.text.len_chars());
    }

    #[test]
    fn markdown_newline_exits_empty_dash_bullet() {
        let mut b = Buffer::scratch(0);
        b.text = ropey::Rope::from_str("- ");
        b.set_cursor_line_col(0, usize::MAX);
        b.insert_newline_with_smart_indent(false, None, true);
        assert_eq!(b.text.to_string(), "\n");
        assert_eq!(b.cursor, 1);
    }

    /// Ending a list removes text, so later cursors move backwards.
    #[test]
    fn multi_cursor_markdown_newline_ends_several_lists() {
        for (source, cursors, expected) in [
            ("- \n- ", vec![2, 5], "\n\n"),
            ("- \n- \nimportant\n", vec![2, 5], "\n\nimportant\n"),
            // Two cursors in one empty bullet end it once.
            ("- \nimportant\n", vec![1, 2], "\nimportant\n"),
            ("- \n- item\n", vec![2, 9], "\n- item\n- \n"),
        ] {
            for primary in 0..cursors.len() {
                let mut buffer = Buffer::empty_for_path(1, "list.md".into());
                buffer.replace_text(source, false);
                let mut secondary = cursors.clone();
                buffer.cursor = secondary.remove(primary);
                buffer.secondary_cursors = secondary;
                buffer.secondary_selection_anchors = vec![None];
                buffer.insert_newline_with_smart_indent(true, None, true);
                assert_eq!(buffer.text, expected, "{source:?}");
                assert!(buffer.cursor <= buffer.text.len_chars());
                buffer.undo();
                assert_eq!(buffer.text, source);
            }
        }
    }

    #[test]
    fn markdown_newline_continues_todo_bullet() {
        let mut b = Buffer::scratch(0);
        b.text = ropey::Rope::from_str("- [x] done");
        b.set_cursor_line_col(0, usize::MAX);
        b.insert_newline_with_smart_indent(false, None, true);
        assert_eq!(b.text.to_string(), "- [x] done\n- [ ] ");
    }

    #[test]
    fn expand_region_progresses_word_line_buffer() {
        let mut b = Buffer::scratch(0);
        b.text = ropey::Rope::from_str("let answer = value;\nlet other = 1;\n");
        b.set_cursor_line_col(0, 13);

        let word = b.expand_region_next().expect("word");
        b.set_primary_selection(word.0, word.1);
        assert_eq!(b.text_range(word.0, word.1), "value");

        let line = b.expand_region_next().expect("line");
        b.set_primary_selection(line.0, line.1);
        assert_eq!(b.text_range(line.0, line.1), "let answer = value;\n");

        let whole = b.expand_region_next().expect("whole");
        assert_eq!(whole, (0, b.len_chars()));
    }

    #[test]
    fn move_word_end_right_stops_at_end_of_next_word() {
        let mut b = Buffer::scratch(0);
        b.text = ropey::Rope::from_str("alpha beta");
        b.cursor = 0;

        b.move_word_end_right(false);
        assert_eq!(b.cursor, 5);

        b.move_word_end_right(false);
        assert_eq!(b.cursor, 10);
    }

    #[test]
    fn move_word_end_left_stops_at_end_of_previous_word() {
        let mut b = Buffer::scratch(0);
        b.text = ropey::Rope::from_str("alpha beta");
        b.cursor = b.len_chars();

        b.move_word_end_left(false);
        assert_eq!(b.cursor, 5);

        b.move_word_end_left(false);
        assert_eq!(b.cursor, 5);
    }

    #[test]
    fn vertical_movement_keeps_goal_column_past_short_lines() {
        let mut b = Buffer::scratch(0);
        b.text = ropey::Rope::from_str("aaaaaaaaaa\nbb\ncccccccccc\n");
        b.set_cursor_line_col(0, 8);

        b.move_vertical(1, false);
        assert_eq!(b.line_col(), (1, 2), "clamped to the short line");

        b.move_vertical(1, false);
        assert_eq!(b.line_col(), (2, 8), "column restored on the long line");
    }

    #[test]
    fn horizontal_movement_resets_the_goal_column() {
        let mut b = Buffer::scratch(0);
        b.text = ropey::Rope::from_str("aaaaaaaaaa\nbb\ncccccccccc\n");
        b.set_cursor_line_col(0, 8);

        b.move_vertical(1, false);
        assert_eq!(b.line_col(), (1, 2));

        b.move_line_start(false);
        b.move_vertical(1, false);
        assert_eq!(b.line_col(), (2, 0), "goal column dropped after a home key");
    }

    #[test]
    fn editing_resets_the_goal_column() {
        let mut b = Buffer::scratch(0);
        b.text = ropey::Rope::from_str("aaaaaaaaaa\nbb\ncccccccccc\n");
        b.set_cursor_line_col(0, 8);

        b.move_vertical(1, false);
        assert_eq!(b.line_col(), (1, 2));

        b.insert_char('x');
        b.move_vertical(1, false);
        assert_eq!(b.line_col(), (2, 3), "goal column dropped after typing");
    }

    #[test]
    fn undo_restores_text_after_multiple_edits() {
        let mut b = Buffer::scratch(0);
        b.text = ropey::Rope::from_str("start\n");
        b.set_cursor_line_col(0, 5);

        b.insert_char('!');
        b.insert_char('?');
        assert_eq!(b.text.to_string(), "start!?\n");

        assert!(b.undo());
        assert_eq!(b.text.to_string(), "start!\n");
        assert!(b.undo());
        assert_eq!(b.text.to_string(), "start\n");
        assert!(b.redo());
        assert_eq!(b.text.to_string(), "start!\n");
    }

    fn buffer_with(text: &str) -> Buffer {
        let mut b = Buffer::scratch(0);
        b.text = ropey::Rope::from_str(text);
        b.cursor = 0;
        b
    }

    #[test]
    fn selected_line_span_excludes_line_after_selection_end() {
        let mut b = buffer_with("one\ntwo\nthree\n");
        b.set_primary_selection(0, 8);
        assert_eq!(b.selected_line_span(), (0, 1));
    }

    #[test]
    fn duplicate_lines_copies_current_line_and_follows_cursor() {
        let mut b = buffer_with("alpha\nbeta\n");
        b.set_cursor_line_col(0, 2);

        assert_eq!(b.duplicate_lines(), 1);
        assert_eq!(b.text.to_string(), "alpha\nalpha\nbeta\n");
        assert_eq!(b.line_col(), (1, 2));
    }

    #[test]
    fn duplicate_lines_terminates_unterminated_final_line() {
        let mut b = buffer_with("alpha");
        b.set_cursor_line_col(0, 5);

        assert_eq!(b.duplicate_lines(), 1);
        assert_eq!(b.text.to_string(), "alpha\nalpha");
        assert_eq!(b.line_col(), (1, 5));
    }

    #[test]
    fn duplicate_lines_copies_whole_selection_block() {
        let mut b = buffer_with("a\nb\nc\n");
        b.set_primary_selection(0, 4);

        assert_eq!(b.duplicate_lines(), 2);
        assert_eq!(b.text.to_string(), "a\nb\na\nb\nc\n");
    }

    #[test]
    fn delete_lines_removes_selected_block() {
        let mut b = buffer_with("a\nb\nc\n");
        b.set_primary_selection(0, 3);

        assert_eq!(b.delete_lines(), 2);
        assert_eq!(b.text.to_string(), "c\n");
        assert_eq!(b.cursor, 0);
    }

    #[test]
    fn delete_lines_drops_leading_newline_for_unterminated_last_line() {
        let mut b = buffer_with("a\nb");
        b.set_cursor_line_col(1, 0);

        assert_eq!(b.delete_lines(), 1);
        assert_eq!(b.text.to_string(), "a");
    }

    #[test]
    fn delete_lines_is_undoable() {
        let mut b = buffer_with("a\nb\n");
        b.set_cursor_line_col(0, 0);
        b.delete_lines();
        assert_eq!(b.text.to_string(), "b\n");

        assert!(b.undo());
        assert_eq!(b.text.to_string(), "a\nb\n");
    }

    #[test]
    fn move_lines_swaps_with_neighbour_and_keeps_cursor() {
        let mut b = buffer_with("one\ntwo\nthree\n");
        b.set_cursor_line_col(0, 1);

        assert!(b.move_lines(1));
        assert_eq!(b.text.to_string(), "two\none\nthree\n");
        assert_eq!(b.line_col(), (1, 1));

        assert!(b.move_lines(-1));
        assert_eq!(b.text.to_string(), "one\ntwo\nthree\n");
        assert_eq!(b.line_col(), (0, 1));
    }

    #[test]
    fn move_lines_preserves_missing_trailing_newline() {
        let mut b = buffer_with("a\nb");
        b.set_cursor_line_col(0, 0);

        assert!(b.move_lines(1));
        assert_eq!(b.text.to_string(), "b\na");
    }

    #[test]
    fn move_lines_refuses_past_buffer_edges() {
        let mut b = buffer_with("a\nb\n");
        b.set_cursor_line_col(0, 0);
        assert!(!b.move_lines(-1));

        b.set_cursor_line_col(1, 0);
        assert!(!b.move_lines(1));
        assert_eq!(b.text.to_string(), "a\nb\n");
    }

    #[test]
    fn move_lines_moves_whole_selection_block() {
        let mut b = buffer_with("a\nb\nc\n");
        b.set_primary_selection(0, 4);

        assert!(b.move_lines(1));
        assert_eq!(b.text.to_string(), "c\na\nb\n");
        assert_eq!(b.selected_line_span(), (1, 2));
    }

    #[test]
    fn indent_lines_skips_blank_lines_and_shifts_cursor() {
        let mut b = buffer_with("a\n\nb\n");
        b.set_primary_selection(0, 5);

        assert_eq!(b.indent_lines("  "), 2);
        assert_eq!(b.text.to_string(), "  a\n\n  b\n");
    }

    #[test]
    fn dedent_lines_removes_one_indent_unit() {
        let mut b = buffer_with("    a\n  b\nc\n");
        b.set_primary_selection(0, 11);

        assert_eq!(b.dedent_lines("    "), 2);
        assert_eq!(b.text.to_string(), "a\nb\nc\n");
    }

    #[test]
    fn dedent_lines_treats_a_tab_as_one_unit() {
        let mut b = buffer_with("\ta\n");
        b.set_cursor_line_col(0, 2);

        assert_eq!(b.dedent_lines("    "), 1);
        assert_eq!(b.text.to_string(), "a\n");
        assert_eq!(b.line_col(), (0, 1));
    }

    #[test]
    fn indent_then_dedent_round_trips() {
        let mut b = buffer_with("fn main() {\n    body();\n}\n");
        b.set_primary_selection(0, b.len_chars());
        let original = b.text.to_string();

        assert_eq!(b.indent_lines("    "), 3);
        assert_eq!(b.dedent_lines("    "), 3);
        assert_eq!(b.text.to_string(), original);
    }

    #[test]
    fn toggle_comment_lines_comments_then_uncomments_region() {
        let mut b = buffer_with("a\nb\n");
        b.set_primary_selection(0, 4);

        let (count, uncommented) = b.toggle_comment_lines("// ", "");
        assert_eq!((count, uncommented), (2, false));
        assert_eq!(b.text.to_string(), "// a\n// b\n");

        let (count, uncommented) = b.toggle_comment_lines("// ", "");
        assert_eq!((count, uncommented), (2, true));
        assert_eq!(b.text.to_string(), "a\nb\n");
    }

    #[test]
    fn toggle_comment_lines_preserves_indentation() {
        let mut b = buffer_with("    print('x')\n");
        b.set_cursor_line_col(0, 4);

        let (count, uncommented) = b.toggle_comment_lines("# ", "");
        assert_eq!((count, uncommented), (1, false));
        assert_eq!(b.text.to_string(), "    # print('x')\n");
        assert_eq!(b.line_col(), (0, 6));
    }

    #[test]
    fn toggle_comment_lines_handles_wrapping_tokens() {
        let mut b = buffer_with("<p>hi</p>\n");
        b.set_cursor_line_col(0, 0);

        b.toggle_comment_lines("<!-- ", " -->");
        assert_eq!(b.text.to_string(), "<!-- <p>hi</p> -->\n");

        let (_, uncommented) = b.toggle_comment_lines("<!-- ", " -->");
        assert!(uncommented);
        assert_eq!(b.text.to_string(), "<p>hi</p>\n");
    }

    #[test]
    fn toggle_comment_lines_keeps_the_region_on_the_same_lines() {
        let mut b = buffer_with("a\nb\nc\n");
        b.set_primary_selection(0, 4);

        b.toggle_comment_lines("// ", "");
        assert_eq!(b.text.to_string(), "// a\n// b\nc\n");
        // The region still covers exactly the two commented lines, including
        // the freshly inserted tokens.
        assert_eq!(b.primary_selection_range(), Some((0, 9)));
        assert_eq!(b.selected_line_span(), (0, 1));
    }

    #[test]
    fn toggle_comment_lines_recomments_when_only_some_lines_are_commented() {
        let mut b = buffer_with("// a\nb\n");
        b.set_primary_selection(0, 7);

        let (count, uncommented) = b.toggle_comment_lines("// ", "");
        assert_eq!((count, uncommented), (2, false));
        assert_eq!(b.text.to_string(), "// // a\n// b\n");
    }

    #[test]
    fn crlf_motion_and_deletion_treat_the_ending_as_one_unit() {
        let mut b = buffer_with("one\r\ntwo\r\n");
        b.set_cursor_line_col(0, usize::MAX);
        assert_eq!(b.cursor, 3, "End must stop before CRLF");
        b.move_right(false);
        assert_eq!(b.line_col(), (1, 0));
        b.move_left(false);
        assert_eq!(b.cursor, 3);
        b.set_cursor_line_col(1, 0);
        b.backspace();
        assert_eq!(b.text.to_string(), "onetwo\r\n");
        assert_eq!(b.cursor, 3);
        b.undo();
        b.set_cursor_line_col(0, usize::MAX);
        b.delete_forward();
        assert_eq!(b.text.to_string(), "onetwo\r\n");
        assert_eq!(b.cursor, 3);
    }

    #[test]
    fn crlf_vertical_and_secondary_motion_clamps_before_terminators() {
        let mut b = buffer_with("long line\r\nx\r\nlast\r\n");
        b.set_cursor_line_col(0, 8);
        b.move_vertical(1, false);
        assert_eq!(b.line_col(), (1, 1));
        b.add_cursor_below();
        b.move_line_end(false);
        assert_eq!(b.line_col(), (1, 1));
        assert_eq!(b.line_col_for_cursor(b.secondary_cursors()[0]), (2, 4));
        b.move_right(true);
        assert_eq!(b.line_col(), (2, 0));
        assert_eq!(b.line_col_for_cursor(b.secondary_cursors()[0]), (3, 0));
        assert_eq!(
            b.text_range(b.selection_ranges()[0].0, b.selection_ranges()[0].1),
            "\r\n"
        );
    }

    #[test]
    fn crlf_enter_and_structural_edits_preserve_line_endings() {
        let mut b = buffer_with("if ready:\r\n    work()\r\nlast");
        b.set_cursor_line_col(0, usize::MAX);
        b.insert_newline_with_smart_indent(true, Some("    "), false);
        assert_eq!(
            b.text.to_string(),
            "if ready:\r\n    \r\n    work()\r\nlast"
        );
        assert_eq!(b.line_col(), (1, 4));
        b.undo();
        b.set_cursor_line_col(1, 4);
        assert!(b.move_lines(-1));
        assert_eq!(b.text.to_string(), "    work()\r\nif ready:\r\nlast");
        assert_eq!(b.line_col(), (0, 4));
        assert!(b.move_lines(1));
        assert_eq!(b.text.to_string(), "if ready:\r\n    work()\r\nlast");
        b.set_cursor_line_col(2, 0);
        b.duplicate_lines();
        assert_eq!(
            b.text.to_string(),
            "if ready:\r\n    work()\r\nlast\r\nlast"
        );
        b.delete_lines();
        assert_eq!(b.text.to_string(), "if ready:\r\n    work()\r\nlast");
        b.delete_lines();
        assert_eq!(b.text.to_string(), "if ready:\r\n    work()");
    }

    #[test]
    fn crlf_markdown_enter_continues_and_exits_bullets() {
        let mut b = buffer_with("- task\r\n- \r\nnext\r\n");
        b.set_cursor_line_col(0, usize::MAX);
        b.insert_newline_with_smart_indent(true, None, true);
        assert_eq!(b.text.to_string(), "- task\r\n- \r\n- \r\nnext\r\n");
        assert_eq!(b.line_col(), (1, 2));
        b.insert_newline_with_smart_indent(true, None, true);
        assert_eq!(b.text.to_string(), "- task\r\n\r\n- \r\nnext\r\n");
        assert_eq!(b.line_col(), (2, 0));
    }
}
