use super::*;
use crate::keys::{Key, KeyModifiers, KeyPress};

mod agenda_mode;
mod dired_mode;
mod git_diff_mode;
mod git_status_mode;
mod keybindings_mode;
mod minibuffer_mode;
mod terminal_mode;
mod text_mode;
mod universal_mode;

#[derive(Clone, Copy, Debug)]
enum EditorAction {
    RequestQuit,
    OpenJumpLinePrompt,
    OpenJumpCharPrompt,
    CenterCursor,
    OpenCommandPromptAltX,
    SaveBuffer,
    Cut,
    Copy,
    Paste,
    Redo,
    Undo,
    OpenCommandPromptF4,
    OpenGitStatus,
    OpenTerminal,
    CloseSplit,
    OpenBufferClosePicker,
    LspGotoDefinition,
    LspComplete,
    LspHover,
    ExpandRegion,
    LspDiagNext,
    LspDiagPrev,
    OpenGotoLinePrompt,
    OpenMoveToCharBackwardPrompt,
    OpenMoveToCharForwardPrompt,
    OpenMarkPicker,
    OpenDired,
    PushMark,
    ClearSecondaryCursors,
    AddCursorAbove,
    AddCursorBelow,
    MoveWordLeft { selecting: bool },
    MoveWordRight { selecting: bool },
    MoveWordEndLeft { selecting: bool },
    MoveWordEndRight { selecting: bool },
    MoveLeft { selecting: bool },
    MoveRight { selecting: bool },
    MoveVertical { direction: isize, selecting: bool },
    MovePage { direction: isize, selecting: bool },
    MoveLineStart { selecting: bool },
    MoveLineEnd { selecting: bool },
    ToggleCommentRegion,
    DuplicateLines,
    DeleteLines,
    MoveLinesUp,
    MoveLinesDown,
    IndentRegion,
    DedentRegion,
    Backspace,
    DeleteForward,
    InsertNewline,
    InsertChar(char),
    InsertPairedDelimiter { opening: char, closing: char },
    DiredMoveParent,
    DiredHistoryBack,
    DiredOpenEntry,
    DiredToggleMark,
    DiredToggleDotfiles,
    DiredToggleDetails,
    DiredCopyNames,
    DiredCopyPaths,
    DiredGotoLeader,
    DiredCopyEntries,
    DiredCutEntries,
    DiredPasteEntries,
    DiredDeleteEntries,
    DiredRenameEntry,
    DiredAddEntry,
    DiredFilter,
    DiredToggleSort,
    DiredArchiveZip,
    DiredArchiveTarGz,
    AgendaOpenSource,
    AgendaToggleDone,
    AgendaEditDueDate,
    AgendaEditCategory,
    AgendaEditDescription,
    AgendaFollowLink,
    AgendaRefresh,
    AgendaToggleView,
    AgendaMoveWeek(i64),
    AgendaThisWeek,
    AgendaCapture,
    GitStatusOpenItem,
    GitStatusRefresh,
    GitStatusStage,
    GitStatusUnstage,
    GitStatusDiscard,
    GitStatusCommit,
    GitStatusAmend,
    GitStatusStash,
    GitStatusDiff,
    GitStatusToggleSection,
    GitStatusCycleVisibility,
    GitStatusNextSection,
    GitStatusPrevSection,
    GitStatusSearchLog,
    GitStatusDropStash,
    GitStatusBranchFromStash,
    OpenModeHelp,
    OpenFileAtPoint,
    OpenGitCommitPopup,
    OpenGitBranchPopup,
    OpenGitRemotePopup,
    GitDiffNextHunk,
    GitDiffPrevHunk,
    GitDiffRefresh,
    GitDiffQuit,
    GitDiffStageHunk,
    GitDiffUnstageHunk,
    GitDiffDiscardHunk,
    GitBlameNextCommit,
    GitBlamePrevCommit,
    GitBlameVisitCommit,
    GitBlameQuit,
    OpenKeybindings,
    KeybindingsNextSection,
    KeybindingsPrevSection,
    KeybindingsQuit,
    TerminalPasteClipboard,
    TerminalCopySelection,
    TerminalScrollbackEnter,
    SelectAll,
}

#[derive(Clone, Copy, Debug)]
enum MinibufferAction {
    EscQuitCancel,
    EscKillCancel,
    EscForceCloseCancel,
    Cancel,
    Accept,
    Backspace,
    MoveLeft,
    MoveRight,
    MoveWordLeft,
    MoveWordRight,
    MoveHome,
    MoveEnd,
    MoveUp,
    MoveDown,
    TabComplete,
    ToggleBufferCloseTag,
    RequestForceClose,
    Char(char),
}

impl App {
    pub(super) fn handle_key(&mut self, key: KeyPress) {
        self.cancel_lsp_navigation();
        self.cancel_frontend_clipboard_paste();
        if self.handle_macro_control_key(key) {
            return;
        }
        if self.macro_recording && !self.macro_replaying {
            self.recorded_macro.push(key);
        }
        match self.focus {
            Focus::Editor => self.handle_editor_key(key),
            Focus::Minibuffer(mode) => self.handle_minibuffer_key(key, mode),
            Focus::Calendar(mode) => self.handle_calendar_key(key, mode),
        }
    }

    fn handle_editor_key(&mut self, key: KeyPress) {
        if self.handle_completion_popup_key(key) {
            return;
        }
        if matches!(self.pending_input, PendingInput::DiredGoto) {
            self.pending_input = PendingInput::None;
            self.dired_goto_from_leader_key(key);
            return;
        }
        if matches!(self.pending_input, PendingInput::LeaderExpand) {
            self.pending_input = PendingInput::None;
            self.handle_leader_expand_key(key);
            return;
        }
        if matches!(self.pending_input, PendingInput::LeaderHelp) {
            self.pending_input = PendingInput::None;
            if key.code == Key::Esc {
                self.status = "Leader help closed".to_string();
                return;
            }
        }
        if matches!(self.pending_input, PendingInput::GitCommitPopup) {
            self.pending_input = PendingInput::None;
            self.handle_git_commit_popup_key(key);
            return;
        }
        if matches!(self.pending_input, PendingInput::GitBranchPopup) {
            self.pending_input = PendingInput::None;
            self.handle_git_branch_popup_key(key);
            return;
        }
        if matches!(self.pending_input, PendingInput::GitRemotePopup) {
            self.pending_input = PendingInput::None;
            self.handle_git_remote_popup_key(key);
            return;
        }
        if matches!(self.pending_input, PendingInput::ShowKeybinds) {
            self.pending_input = PendingInput::None;
            if key.code == Key::Esc {
                self.status = "Keybindings closed".to_string();
                return;
            }
        }
        if matches!(self.pending_input, PendingInput::Leader) {
            self.pending_input = PendingInput::None;
            self.handle_leader_key(key);
            return;
        }

        if key.code == Key::Char('c')
            && key.modifiers.contains(KeyModifiers::CONTROL)
            && key.modifiers.contains(KeyModifiers::ALT)
        {
            self.pending_input = PendingInput::Leader;
            self.status =
                "Leader active: a agenda, k capture-task, n new-note, C-A-n file-at-point, N line-numbers, C-A-c buffer, c find, r ripgrep, s regex-cursors, S line-cursors, l goto-line, Home text-start, h split-h, v split-v"
                    .to_string();
            return;
        }

        if key.code == Key::Esc {
            if self.hover_overlay.take().is_some() {
                self.status = "Hover closed".to_string();
                return;
            }
            if self.diagnostics_panel {
                self.diagnostics_panel = false;
                self.status = "Diagnostics panel closed".to_string();
                return;
            }
            if !self.editor.current().secondary_cursors().is_empty() {
                self.editor.current_mut().clear_secondary_cursors();
                self.status = "Cleared secondary cursors".to_string();
                return;
            }
            if !self.editor.current().selection_ranges().is_empty() {
                self.clear_selection();
                self.status = "Selection cleared".to_string();
                return;
            }
        }
        let is_terminal = self.editor.current().is_terminal_mode();
        if !is_terminal && let Some(action) = self.classify_universal_editor_action(key) {
            self.execute_editor_action(action);
            return;
        }
        if is_terminal {
            self.handle_terminal_key(key);
            return;
        }
        let selecting = key.modifiers.contains(KeyModifiers::SHIFT);
        let action = if self.editor.current().is_text_mode() {
            self.classify_editor_action(key, selecting)
        } else if self.editor.current().is_agenda_mode() {
            self.classify_agenda_action(key, self.viewport_rows)
        } else if self.editor.current().is_git_diff_mode() {
            self.classify_git_diff_action(key, self.viewport_rows)
        } else if self.editor.current().is_git_blame_mode() {
            self.classify_git_blame_action(key, self.viewport_rows)
        } else if self.editor.current().is_keybindings_mode() {
            self.classify_keybindings_action(key, self.viewport_rows)
        } else if self.editor.current().is_git_status_mode() {
            self.classify_git_status_action(key, self.viewport_rows)
        } else {
            self.classify_dired_action(key)
        };
        if let Some(action) = action {
            self.execute_editor_action(action);
        }
    }

    fn handle_completion_popup_key(&mut self, key: KeyPress) -> bool {
        if !self.completion_popup_is_visible() {
            return false;
        }
        match key.code {
            Key::Esc => {
                self.close_completion_popup();
                true
            }
            Key::Up => {
                self.completion_popup_select_prev();
                true
            }
            Key::Down => {
                self.completion_popup_select_next();
                true
            }
            Key::Tab | Key::Enter => {
                self.accept_completion_popup();
                true
            }
            _ => false,
        }
    }

    fn classify_universal_editor_action(&self, key: KeyPress) -> Option<EditorAction> {
        universal_mode::classify(key)
    }

    fn classify_editor_action(&self, key: KeyPress, selecting: bool) -> Option<EditorAction> {
        let has_selection = self.editor.current().primary_selection_range().is_some();
        text_mode::classify(key, selecting, self.viewport_rows, has_selection)
    }

    fn classify_dired_action(&self, key: KeyPress) -> Option<EditorAction> {
        dired_mode::classify(key, self.viewport_rows)
    }

    fn classify_agenda_action(&self, key: KeyPress, viewport_rows: usize) -> Option<EditorAction> {
        agenda_mode::classify(key, viewport_rows)
    }

    fn classify_git_status_action(
        &self,
        key: KeyPress,
        viewport_rows: usize,
    ) -> Option<EditorAction> {
        git_status_mode::classify(key, viewport_rows)
    }

    fn classify_git_diff_action(
        &self,
        key: KeyPress,
        viewport_rows: usize,
    ) -> Option<EditorAction> {
        git_diff_mode::classify(key, viewport_rows)
    }

    fn classify_git_blame_action(
        &self,
        key: KeyPress,
        viewport_rows: usize,
    ) -> Option<EditorAction> {
        match (key.code, key.modifiers) {
            (Key::Up, _) => Some(EditorAction::MoveVertical {
                direction: -1,
                selecting: false,
            }),
            (Key::Down, _) => Some(EditorAction::MoveVertical {
                direction: 1,
                selecting: false,
            }),
            (Key::PageUp, _) => Some(EditorAction::MovePage {
                direction: -((viewport_rows / 2).max(1) as isize),
                selecting: false,
            }),
            (Key::PageDown, _) => Some(EditorAction::MovePage {
                direction: (viewport_rows / 2).max(1) as isize,
                selecting: false,
            }),
            (Key::Char('n'), KeyModifiers::NONE) => Some(EditorAction::GitBlameNextCommit),
            (Key::Char('p'), KeyModifiers::NONE) => Some(EditorAction::GitBlamePrevCommit),
            (Key::Enter, KeyModifiers::NONE) => Some(EditorAction::GitBlameVisitCommit),
            (Key::Char('q'), KeyModifiers::NONE) => Some(EditorAction::GitBlameQuit),
            (Key::Char('?'), _) => Some(EditorAction::OpenModeHelp),
            _ => None,
        }
    }

    fn classify_keybindings_action(
        &self,
        key: KeyPress,
        viewport_rows: usize,
    ) -> Option<EditorAction> {
        keybindings_mode::classify(key, viewport_rows)
    }

    fn execute_editor_action(&mut self, action: EditorAction) {
        match action {
            EditorAction::RequestQuit => self.request_quit(),
            EditorAction::OpenJumpLinePrompt => {
                self.clear_selection();
                self.open_jump_line_prompt();
            }
            EditorAction::OpenJumpCharPrompt => {
                self.clear_selection();
                self.open_jump_char_prompt();
            }
            EditorAction::CenterCursor => {
                self.center_cursor_in_view();
                self.status = "Centered screen on cursor".to_string();
            }
            EditorAction::OpenCommandPromptAltX => {
                self.open_command_prompt("M-x ".to_string());
            }
            EditorAction::SaveBuffer => {
                let _ = self.save_current_buffer();
            }
            EditorAction::Cut => self.cut_selection(),
            EditorAction::Copy => self.copy_selection(),
            EditorAction::Paste => self.paste_clipboard(),
            EditorAction::Redo => self.redo_edit(),
            EditorAction::Undo => self.undo_edit(),
            EditorAction::OpenCommandPromptF4 => {
                self.open_command_prompt("F4 ".to_string());
            }
            EditorAction::OpenGitStatus => self.run_command(CommandId::GitStatus),
            EditorAction::OpenTerminal => self.run_command(CommandId::Terminal),
            EditorAction::CloseSplit => self.close_split_keep_focused_buffer(),
            EditorAction::OpenBufferClosePicker => {
                self.clear_selection();
                self.open_buffer_close_picker();
            }
            EditorAction::LspGotoDefinition => {
                self.clear_selection();
                self.lsp_goto_definition();
            }
            EditorAction::LspComplete => {
                self.clear_selection();
                self.lsp_complete();
            }
            EditorAction::LspHover => {
                self.clear_selection();
                self.lsp_hover();
            }
            EditorAction::ExpandRegion => self.expand_region(),
            EditorAction::LspDiagNext => {
                self.clear_selection();
                self.lsp_diag_jump(true);
            }
            EditorAction::LspDiagPrev => {
                self.clear_selection();
                self.lsp_diag_jump(false);
            }
            EditorAction::OpenGotoLinePrompt => {
                self.clear_selection();
                self.open_goto_line_prompt();
            }
            EditorAction::OpenMoveToCharBackwardPrompt => {
                self.clear_selection();
                self.open_move_to_char_backward_prompt();
            }
            EditorAction::OpenMoveToCharForwardPrompt => {
                self.clear_selection();
                self.open_move_to_char_forward_prompt();
            }
            EditorAction::OpenMarkPicker => {
                self.clear_selection();
                self.open_mark_picker();
            }
            EditorAction::OpenDired => {
                self.run_command(CommandId::Dired);
            }
            EditorAction::PushMark => {
                self.push_mark_current();
                self.status = "Mark pushed".to_string();
            }
            EditorAction::ClearSecondaryCursors => {
                self.editor.current_mut().clear_secondary_cursors();
                self.status = "Cleared secondary cursors".to_string();
            }
            EditorAction::AddCursorAbove => {
                if self.editor.current_mut().add_cursor_above() {
                    self.status = "Added cursor above".to_string();
                } else {
                    self.status = "No line above for extra cursor".to_string();
                }
            }
            EditorAction::AddCursorBelow => {
                if self.editor.current_mut().add_cursor_below() {
                    self.status = "Added cursor below".to_string();
                } else {
                    self.status = "No line below for extra cursor".to_string();
                }
            }
            EditorAction::MoveWordLeft { selecting } => {
                self.editor.current_mut().move_word_left(selecting);
                self.ensure_cursor_visible();
            }
            EditorAction::MoveWordRight { selecting } => {
                self.editor.current_mut().move_word_right(selecting);
                self.ensure_cursor_visible();
            }
            EditorAction::MoveWordEndLeft { selecting } => {
                self.editor.current_mut().move_word_end_left(selecting);
                self.ensure_cursor_visible();
            }
            EditorAction::MoveWordEndRight { selecting } => {
                self.editor.current_mut().move_word_end_right(selecting);
                self.ensure_cursor_visible();
            }
            EditorAction::MoveLeft { selecting } => {
                self.editor.current_mut().move_left(selecting);
                self.ensure_cursor_visible();
                self.refresh_completion_popup_if_visible();
            }
            EditorAction::MoveRight { selecting } => {
                self.editor.current_mut().move_right(selecting);
                self.ensure_cursor_visible();
                self.refresh_completion_popup_if_visible();
            }
            EditorAction::MoveVertical {
                direction,
                selecting,
            } => self.move_vertical(direction, selecting),
            EditorAction::MovePage {
                direction,
                selecting,
            } => {
                self.move_vertical(direction, selecting);
                self.center_cursor_in_view();
            }
            EditorAction::MoveLineStart { selecting } => {
                self.editor.current_mut().move_line_start(selecting);
                self.ensure_cursor_visible();
            }
            EditorAction::MoveLineEnd { selecting } => {
                self.editor.current_mut().move_line_end(selecting);
                self.ensure_cursor_visible();
            }
            EditorAction::ToggleCommentRegion => self.toggle_comment_region(),
            EditorAction::DuplicateLines => self.duplicate_current_lines(),
            EditorAction::DeleteLines => self.delete_current_lines(),
            EditorAction::MoveLinesUp => self.move_current_lines(-1),
            EditorAction::MoveLinesDown => self.move_current_lines(1),
            EditorAction::IndentRegion => self.indent_current_region(),
            EditorAction::DedentRegion => self.dedent_current_region(),
            EditorAction::Backspace => {
                if !self.delete_selection_if_any() {
                    self.editor.current_mut().backspace();
                }
                self.on_current_buffer_changed();
                self.ensure_cursor_visible();
                self.refresh_completion_popup_if_visible();
            }
            EditorAction::DeleteForward => {
                if !self.delete_selection_if_any() {
                    self.editor.current_mut().delete_forward();
                }
                self.on_current_buffer_changed();
                self.ensure_cursor_visible();
                self.refresh_completion_popup_if_visible();
            }
            EditorAction::InsertNewline => self.insert_newline(),
            EditorAction::InsertChar(ch) => {
                self.delete_selection_if_any();
                self.editor.current_mut().insert_char(ch);
                self.on_current_buffer_changed();
                self.ensure_cursor_visible();
                self.maybe_trigger_completion_popup(Some(ch));
            }
            EditorAction::InsertPairedDelimiter { opening, closing } => {
                if opening == '\''
                    && closing == '\''
                    && super::current_path_is_markdown(self.editor.current().path.as_deref())
                {
                    self.editor.current_mut().insert_char(opening);
                } else {
                    self.editor
                        .current_mut()
                        .insert_paired_delimiter(opening, closing);
                }
                self.on_current_buffer_changed();
                self.ensure_cursor_visible();
                self.maybe_trigger_completion_popup(Some(opening));
            }
            EditorAction::DiredMoveParent => self.dired_move_to_parent(),
            EditorAction::DiredHistoryBack => self.dired_history_back(),
            EditorAction::DiredOpenEntry => self.dired_open_current_entry(),
            EditorAction::DiredToggleMark => self.dired_toggle_mark(),
            EditorAction::DiredToggleDotfiles => self.dired_toggle_dotfiles(),
            EditorAction::DiredToggleDetails => self.dired_toggle_details(),
            EditorAction::DiredCopyNames => self.dired_copy_names_to_clipboard(false),
            EditorAction::DiredCopyPaths => self.dired_copy_names_to_clipboard(true),
            EditorAction::DiredGotoLeader => self.start_dired_goto_leader(),
            EditorAction::DiredCopyEntries => self.dired_copy_entries(),
            EditorAction::DiredCutEntries => self.dired_cut_entries(),
            EditorAction::DiredPasteEntries => self.dired_paste_entries(),
            EditorAction::DiredDeleteEntries => self.dired_delete_entries(),
            EditorAction::DiredRenameEntry => self.dired_prompt_rename(),
            EditorAction::DiredAddEntry => self.dired_prompt_add(),
            EditorAction::DiredFilter => self.open_dired_filter_prompt(),
            EditorAction::DiredToggleSort => self.dired_toggle_sort(),
            EditorAction::DiredArchiveZip => {
                self.dired_prompt_archive_confirmation(DiredArchiveFormat::Zip)
            }
            EditorAction::DiredArchiveTarGz => {
                self.dired_prompt_archive_confirmation(DiredArchiveFormat::TarGz)
            }
            EditorAction::AgendaOpenSource => self.agenda_open_selected_source(),
            EditorAction::AgendaToggleDone => self.agenda_toggle_done(),
            EditorAction::AgendaEditDueDate => self.prompt_agenda_edit_due_date(),
            EditorAction::AgendaEditCategory => self.prompt_agenda_edit_category(),
            EditorAction::AgendaEditDescription => self.prompt_agenda_edit_description(),
            EditorAction::AgendaFollowLink => self.agenda_follow_link(),
            EditorAction::AgendaRefresh => self.refresh_agenda_buffer(),
            EditorAction::AgendaToggleView => self.agenda_toggle_view(),
            EditorAction::AgendaMoveWeek(direction) => self.agenda_move_week(direction),
            EditorAction::AgendaThisWeek => self.agenda_this_week(),
            EditorAction::AgendaCapture => self.capture_agenda_command(),
            EditorAction::GitStatusOpenItem => self.open_git_status_current_item(),
            EditorAction::GitStatusRefresh => self.refresh_git_status(),
            EditorAction::GitStatusStage => self.stage_git_status_current_item(),
            EditorAction::GitStatusUnstage => self.unstage_git_status_current_item(),
            EditorAction::GitStatusDiscard => self.discard_git_status_current_item(),
            EditorAction::GitStatusCommit => self.commit_from_git_status(),
            EditorAction::GitStatusAmend => self.amend_from_git_status(),
            EditorAction::GitStatusStash => self.stash_from_git_status(),
            EditorAction::GitStatusDiff => self.preview_git_status_current_item(),
            EditorAction::GitStatusToggleSection => self.toggle_git_status_section(),
            EditorAction::GitStatusCycleVisibility => self.cycle_git_status_visibility(),
            EditorAction::GitStatusNextSection => self.jump_git_status_section(true),
            EditorAction::GitStatusPrevSection => self.jump_git_status_section(false),
            EditorAction::GitStatusSearchLog => self.open_git_log_search_prompt(),
            EditorAction::GitStatusDropStash => self.drop_git_status_stash(),
            EditorAction::GitStatusBranchFromStash => self.branch_from_git_status_stash(),
            EditorAction::OpenModeHelp => {
                self.pending_input = PendingInput::LeaderHelp;
                self.status = "Leader help".to_string();
            }
            EditorAction::OpenFileAtPoint => self.open_file_at_point(),
            EditorAction::OpenGitCommitPopup => self.open_git_commit_popup(),
            EditorAction::OpenGitBranchPopup => self.open_git_branch_popup(),
            EditorAction::OpenGitRemotePopup => self.open_git_remote_popup(),
            EditorAction::GitDiffNextHunk => self.jump_git_diff_hunk(true),
            EditorAction::GitDiffPrevHunk => self.jump_git_diff_hunk(false),
            EditorAction::GitDiffRefresh => self.refresh_git_diff_current_item(),
            EditorAction::GitDiffQuit => self.close_git_diff_buffer(),
            EditorAction::GitDiffStageHunk => self.stage_git_diff_current_hunk(),
            EditorAction::GitDiffUnstageHunk => self.unstage_git_diff_current_hunk(),
            EditorAction::GitDiffDiscardHunk => self.discard_git_diff_current_hunk(),
            EditorAction::GitBlameNextCommit => self.git_blame_next_commit(),
            EditorAction::GitBlamePrevCommit => self.git_blame_previous_commit(),
            EditorAction::GitBlameVisitCommit => self.git_blame_visit_commit(),
            EditorAction::GitBlameQuit => self.close_git_blame(),
            EditorAction::OpenKeybindings => self.open_keybindings_command(),
            EditorAction::KeybindingsNextSection => self.jump_keybindings_section(true),
            EditorAction::KeybindingsPrevSection => self.jump_keybindings_section(false),
            EditorAction::KeybindingsQuit => self.close_keybindings_buffer(),
            EditorAction::TerminalPasteClipboard => self.paste_terminal_clipboard(),
            EditorAction::TerminalCopySelection => self.copy_terminal_selection(),
            EditorAction::TerminalScrollbackEnter => self.enter_terminal_scrollback(),
            EditorAction::SelectAll => {
                let len = self.editor.current().len_chars();
                self.editor.current_mut().set_primary_selection(0, len);
                self.ensure_cursor_visible();
                self.status = "Selected whole buffer".to_string();
            }
        }
    }

    fn handle_terminal_key(&mut self, key: KeyPress) {
        if let Some(action) = terminal_mode::classify_universal(key) {
            self.execute_editor_action(action);
            return;
        }
        if self.terminal_scrollback_is_active() {
            self.handle_terminal_scrollback_key(key);
            return;
        }
        if let Some(action) = terminal_mode::classify_passthrough(key) {
            self.execute_editor_action(action);
            return;
        }
        let Some(session) = self.terminal_session_for_current_buffer() else {
            self.status = "Terminal session is not available".to_string();
            return;
        };
        match session.send_key(key) {
            Ok(()) => self.status.clear(),
            Err(err) => self.status = format!("Terminal input failed: {err}"),
        }
    }

    /// Scrollback navigation consumes keys instead of forwarding them to the
    /// PTY, so paging through output cannot disturb the running program.
    fn handle_terminal_scrollback_key(&mut self, key: KeyPress) {
        let page = self.viewport_rows.max(1) as isize;
        match (key.code, key.modifiers) {
            (Key::Esc, _) => self.exit_terminal_scrollback(),
            (Key::Char(ch), m)
                if ch.eq_ignore_ascii_case(&'q') && !m.contains(KeyModifiers::CONTROL) =>
            {
                self.exit_terminal_scrollback()
            }
            (Key::Up, _) => self.move_terminal_scrollback(-1),
            (Key::Down, _) => self.move_terminal_scrollback(1),
            (Key::PageUp, _) => self.move_terminal_scrollback(-page),
            (Key::PageDown, _) => self.move_terminal_scrollback(page),
            (Key::Home, _) => self.goto_terminal_scrollback_edge(false),
            (Key::End, _) => self.goto_terminal_scrollback_edge(true),
            (Key::Char(ch), m)
                if ch.eq_ignore_ascii_case(&'v') && !m.contains(KeyModifiers::CONTROL) =>
            {
                self.toggle_terminal_scrollback_selection()
            }
            // Ctrl+Shift+C keeps its live-terminal meaning inside scrollback.
            (Key::Char(ch), m)
                if ch.eq_ignore_ascii_case(&'c') && m.contains(KeyModifiers::SHIFT) =>
            {
                self.copy_terminal_selection()
            }
            (Key::Char(ch), m)
                if ch.eq_ignore_ascii_case(&'c') && !m.contains(KeyModifiers::CONTROL) =>
            {
                self.copy_terminal_selection()
            }
            _ => self.status = TERMINAL_SCROLLBACK_HINT.to_string(),
        }
    }

    fn paste_terminal_clipboard(&mut self) {
        if self.clipboard.text.text.is_empty() {
            self.status = "Clipboard is empty".to_string();
            return;
        }
        let clip = self.clipboard.text.text.clone();
        let Some(session) = self.terminal_session_for_current_buffer() else {
            self.status = "Terminal session is not available".to_string();
            return;
        };
        match session.send_paste(&clip) {
            Ok(()) => self.status = format!("Pasted {} chars into terminal", clip.chars().count()),
            Err(err) => self.status = format!("Terminal paste failed: {err}"),
        }
    }

    fn handle_leader_key(&mut self, key: KeyPress) {
        match (key.code, key.modifiers) {
            (Key::Char('c'), m)
                if m.contains(KeyModifiers::CONTROL) && m.contains(KeyModifiers::ALT) =>
            {
                self.clear_selection();
                self.open_buffer_picker();
            }
            (Key::Char(ch), _) if ch.eq_ignore_ascii_case(&'c') => {
                self.clear_selection();
                self.open_find_file_picker();
            }
            (Key::Char(ch), _) if ch.eq_ignore_ascii_case(&'k') => {
                self.capture_agenda_command();
            }
            (Key::Char(ch), _) if ch.eq_ignore_ascii_case(&'a') => {
                self.clear_selection();
                self.open_agenda_command();
            }
            (Key::Char(ch), m)
                if m.contains(KeyModifiers::SHIFT) && ch.eq_ignore_ascii_case(&'n') =>
            {
                self.toggle_line_number_mode();
            }
            (Key::Char('n'), m)
                if m.contains(KeyModifiers::CONTROL) && m.contains(KeyModifiers::ALT) =>
            {
                self.clear_selection();
                self.execute_editor_action(EditorAction::OpenFileAtPoint);
            }
            (Key::Char(ch), _) if ch.eq_ignore_ascii_case(&'n') => {
                self.new_note_command();
            }
            (Key::Char(ch), _) if ch.eq_ignore_ascii_case(&'r') => {
                self.clear_selection();
                self.open_ripgrep_picker();
            }
            (Key::Char(ch), _) if ch.eq_ignore_ascii_case(&'q') => {
                self.request_quit();
            }
            (Key::Char('v'), m) if m.contains(KeyModifiers::CONTROL) => {
                self.open_query_replace_search_prompt();
            }
            (Key::Char(ch), m)
                if m.contains(KeyModifiers::SHIFT) && ch.eq_ignore_ascii_case(&'s') =>
            {
                self.apply_line_multi_cursor();
            }
            (Key::Char(ch), _) if ch.eq_ignore_ascii_case(&'s') => {
                self.open_regex_multi_cursor_prompt();
            }
            (Key::Char(ch), _) if ch.eq_ignore_ascii_case(&'l') => {
                self.clear_selection();
                self.open_goto_line_number_prompt();
            }
            (Key::Char('x'), _) => {
                self.pending_input = PendingInput::LeaderExpand;
                self.status = "Leader x".to_string();
            }
            (Key::Char('%'), _) => {
                self.execute_editor_action(EditorAction::SelectAll);
            }
            (Key::Home, _) => {
                self.clear_selection();
                self.editor.current_mut().move_line_text_start(false);
                self.ensure_cursor_visible();
                self.status = "Moved to first non-whitespace column".to_string();
            }
            (Key::Char(ch), _) if ch.eq_ignore_ascii_case(&'h') => {
                self.open_split(SplitOrientation::Horizontal);
            }
            (Key::Char(ch), _) if ch.eq_ignore_ascii_case(&'v') => {
                self.open_split(SplitOrientation::Vertical);
            }
            (Key::Left, _) | (Key::Right, _) => {
                self.move_focus_between_vertical_split();
            }
            (Key::Up, _) | (Key::Down, _) => {
                self.move_focus_between_horizontal_split();
            }
            (Key::Char('z'), m) if m.contains(KeyModifiers::CONTROL) => {
                self.clear_selection();
                self.lsp_goto_definition();
            }
            (Key::Char('?'), _) => {
                self.pending_input = PendingInput::LeaderHelp;
                self.status = "Leader help".to_string();
            }
            (Key::PageUp, _) => {
                self.clear_selection();
                self.editor.current_mut().set_cursor_line_col(0, 0);
                self.center_cursor_in_view();
                self.status = "Moved to top of file".to_string();
            }
            (Key::PageDown, _) => {
                self.clear_selection();
                let last = self.editor.current().line_count().saturating_sub(1);
                self.editor
                    .current_mut()
                    .set_cursor_line_col(last, usize::MAX);
                self.center_cursor_in_view();
                self.status = "Moved to end of file".to_string();
            }
            (Key::Esc, _) => {
                self.status = "Leader cancelled".to_string();
            }
            _ => {
                self.status = "Unknown leader key".to_string();
            }
        }
    }

    fn handle_leader_expand_key(&mut self, key: KeyPress) {
        match (key.code, key.modifiers) {
            (Key::Char(ch), _) if ch.eq_ignore_ascii_case(&'f') => {
                self.expand_region_semantic(SemanticExpandTarget::Function);
            }
            (Key::Char(ch), _) if ch.eq_ignore_ascii_case(&'a') => {
                self.expand_region_semantic(SemanticExpandTarget::Argument);
            }
            (Key::Char(ch), _) if ch.eq_ignore_ascii_case(&'c') => {
                self.expand_region_semantic(SemanticExpandTarget::Class);
            }
            (Key::Esc, _) => {
                self.status = "Leader x cancelled".to_string();
            }
            _ => {
                self.status = "Unknown leader x key".to_string();
            }
        }
    }

    fn handle_git_commit_popup_key(&mut self, key: KeyPress) {
        match key.code {
            Key::Char('c') => self.commit_from_git_status(),
            Key::Char('a') => self.amend_from_git_status(),
            Key::Char('z') => self.stash_from_git_status(),
            Key::Esc => self.status = "Git commit popup closed".to_string(),
            _ => self.status = "Unknown git commit action".to_string(),
        }
    }

    fn handle_git_branch_popup_key(&mut self, key: KeyPress) {
        match key.code {
            Key::Char('b') => self.open_git_branch_checkout_picker(),
            Key::Char('n') => {
                if let Some(repo_root) = self.current_git_status_repo_root() {
                    self.open_git_branch_prompt(repo_root);
                } else {
                    self.status = "No active repository".to_string();
                }
            }
            Key::Char('p') => self.checkout_previous_branch_from_git_status(),
            Key::Char('k') => self.delete_branch_from_git_status(),
            Key::Char('m') => self.merge_selected_branch_from_git_status(),
            Key::Esc => self.status = "Git branch popup closed".to_string(),
            _ => self.status = "Unknown git branch action".to_string(),
        }
    }

    fn handle_git_remote_popup_key(&mut self, key: KeyPress) {
        match key.code {
            Key::Char('p') => self.push_current_branch_from_git_status(),
            Key::Char('l') => self.pull_current_branch_from_git_status(),
            Key::Esc => self.status = "Git remote popup closed".to_string(),
            _ => self.status = "Unknown git remote action".to_string(),
        }
    }

    fn handle_minibuffer_key(&mut self, key: KeyPress, mode: MinibufferMode) {
        if let Some(action) = self.classify_minibuffer_action(key, mode) {
            self.execute_minibuffer_action(action, mode);
        }
    }

    fn handle_calendar_key(&mut self, key: KeyPress, mode: MinibufferMode) {
        match key.code {
            Key::Esc => self.cancel_calendar(),
            Key::Enter => self.accept_calendar(mode),
            Key::Left => self.move_calendar_selection(-1),
            Key::Right => self.move_calendar_selection(1),
            Key::Up => self.move_calendar_selection(-7),
            Key::Down => self.move_calendar_selection(7),
            Key::PageUp => self.move_calendar_by_month(-1),
            Key::PageDown => self.move_calendar_by_month(1),
            Key::Home => self.reset_calendar_to_today(),
            Key::Backspace | Key::Delete => self.clear_calendar_selection(mode),
            _ => {}
        }
    }

    fn classify_minibuffer_action(
        &self,
        key: KeyPress,
        mode: MinibufferMode,
    ) -> Option<MinibufferAction> {
        minibuffer_mode::classify(key, mode, self.minibuffer_has_completions())
    }

    fn execute_minibuffer_action(&mut self, action: MinibufferAction, mode: MinibufferMode) {
        match action {
            MinibufferAction::EscQuitCancel => self.resolve_quit_save_confirmation('c'),
            MinibufferAction::EscKillCancel => self.resolve_kill_buffer_confirmation('c'),
            MinibufferAction::EscForceCloseCancel => self.resolve_force_close_confirmation(false),
            MinibufferAction::Cancel => self.cancel_minibuffer("Cancelled"),
            MinibufferAction::Accept => self.accept_minibuffer(mode),
            MinibufferAction::Backspace => {
                self.minibuffer.candidate_chosen = false;
                self.minibuffer.backspace();
                if mode == MinibufferMode::RegexMultiCursor {
                    self.service_regex_preview();
                }
                if matches!(mode, MinibufferMode::JumpCharHint) {
                    if let Some(state) = &mut self.jump {
                        state.input = self.minibuffer.input.clone();
                    }
                } else if matches!(mode, MinibufferMode::DiredFilter) {
                    self.update_dired_filter_preview();
                } else if Self::mode_has_completions(mode) {
                    self.refresh_minibuffer_state_after_input(mode);
                }
            }
            MinibufferAction::MoveLeft => self.minibuffer.move_cursor_left(),
            MinibufferAction::MoveRight => self.minibuffer.move_cursor_right(),
            MinibufferAction::MoveWordLeft => self.minibuffer.move_cursor_word_left(),
            MinibufferAction::MoveWordRight => self.minibuffer.move_cursor_word_right(),
            MinibufferAction::MoveHome => self.minibuffer.cursor = 0,
            MinibufferAction::MoveEnd => self.minibuffer.set_cursor_to_end(),
            MinibufferAction::MoveUp => {
                self.minibuffer.candidate_chosen = true;
                self.move_minibuffer_selection_up(mode);
                if Self::mode_uses_preview(mode) {
                    self.apply_minibuffer_preview(mode);
                }
            }
            MinibufferAction::MoveDown => {
                self.minibuffer.candidate_chosen = true;
                self.move_minibuffer_selection_down(mode);
                if Self::mode_uses_preview(mode) {
                    self.apply_minibuffer_preview(mode);
                }
            }
            MinibufferAction::TabComplete => {
                let next = self.selected_minibuffer_completion_text(mode);
                if let Some(next) = next {
                    self.minibuffer.set_input(next);
                    self.refresh_candidates(mode);
                    if Self::mode_uses_virtual_selection(mode) {
                        self.minibuffer.selected = if self.minibuffer.candidates.is_empty() {
                            0
                        } else {
                            1
                        };
                    }
                    if Self::mode_uses_preview(mode) {
                        self.apply_minibuffer_preview(mode);
                    }
                }
            }
            MinibufferAction::ToggleBufferCloseTag => {
                self.toggle_tag_current_buffer_close_candidate();
            }
            MinibufferAction::RequestForceClose => {
                self.request_force_close_tagged_buffers();
            }
            MinibufferAction::Char(ch) => {
                self.handle_minibuffer_char(mode, ch);
            }
        }
    }

    fn handle_minibuffer_char(&mut self, mode: MinibufferMode, ch: char) {
        if self.handle_confirmation_input(mode, ch) {
            return;
        }
        if matches!(mode, MinibufferMode::MoveToCharForward) {
            self.move_to_char_forward(ch);
            self.focus = Focus::Editor;
            return;
        }
        if matches!(mode, MinibufferMode::MoveToCharBackward) {
            self.move_to_char_backward(ch);
            self.focus = Focus::Editor;
            return;
        }
        if matches!(mode, MinibufferMode::JumpCharTarget) {
            self.open_jump_hint_prompt(ch);
            return;
        }
        self.minibuffer.insert_char(ch);
        if mode == MinibufferMode::RegexMultiCursor {
            self.service_regex_preview();
        }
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
        } else if matches!(mode, MinibufferMode::DiredFilter) {
            self.update_dired_filter_preview();
        } else if Self::mode_has_completions(mode) {
            self.refresh_minibuffer_state_after_input(mode);
        }
    }

    fn move_vertical(&mut self, direction: isize, selecting: bool) {
        if self.editor.current().is_dired_mode()
            && !selecting
            && (direction == -1 || direction == 1)
        {
            let total_lines = self.editor.current().line_count();
            if total_lines > 0 {
                let (line, _) = self.editor.current().line_col();
                let target = if direction < 0 {
                    if line == 0 { total_lines - 1 } else { line - 1 }
                } else if line + 1 >= total_lines {
                    0
                } else {
                    line + 1
                };
                self.editor.current_mut().set_cursor_line_col(target, 0);
                self.ensure_cursor_visible();
                return;
            }
        }
        self.editor
            .current_mut()
            .move_vertical(direction, selecting);
        self.ensure_cursor_visible();
    }

    fn handle_macro_control_key(&mut self, key: KeyPress) -> bool {
        if key.code == Key::Char('v')
            && key.modifiers.contains(KeyModifiers::CONTROL)
            && key.modifiers.contains(KeyModifiers::ALT)
        {
            if self.macro_recording {
                self.macro_recording = false;
                self.status = format!("Macro recorded ({} keys)", self.recorded_macro.len());
            } else {
                self.recorded_macro.clear();
                self.macro_recording = true;
                self.status = "Recording macro".to_string();
            }
            return true;
        }
        if key.code == Key::Char('g')
            && key.modifiers.contains(KeyModifiers::CONTROL)
            && key.modifiers.contains(KeyModifiers::ALT)
        {
            if self.recorded_macro.is_empty() {
                self.status = "No recorded macro".to_string();
                return true;
            }
            if self.macro_replaying {
                return true;
            }
            let events = self.recorded_macro.clone();
            self.macro_replaying = true;
            for event in events {
                if (event.code == Key::Char('v') || event.code == Key::Char('g'))
                    && event.modifiers.contains(KeyModifiers::CONTROL)
                    && event.modifiers.contains(KeyModifiers::ALT)
                {
                    continue;
                }
                self.handle_key(event);
            }
            self.macro_replaying = false;
            self.status = format!("Ran macro ({} keys)", self.recorded_macro.len());
            return true;
        }
        false
    }
}

fn paired_closing_delimiter(ch: char) -> Option<char> {
    match ch {
        '(' => Some(')'),
        '[' => Some(']'),
        '<' => Some('>'),
        '"' => Some('"'),
        '\'' => Some('\''),
        _ => None,
    }
}
