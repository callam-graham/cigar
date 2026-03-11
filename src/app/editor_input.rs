use super::*;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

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
    PushMark,
    ClearSecondaryCursors,
    AddCursorAbove,
    AddCursorBelow,
    MoveWordLeft { selecting: bool },
    MoveWordRight { selecting: bool },
    MoveLeft { selecting: bool },
    MoveRight { selecting: bool },
    MoveVertical { direction: isize, selecting: bool },
    MoveLineStart { selecting: bool },
    MoveLineEnd { selecting: bool },
    Backspace,
    DeleteForward,
    InsertNewline,
    InsertChar(char),
    InsertPairedDelimiter { opening: char, closing: char },
}

#[derive(Clone, Copy, Debug)]
enum MinibufferAction {
    EscQuitCancel,
    EscKillCancel,
    EscForceCloseCancel,
    Cancel,
    Accept,
    Backspace,
    MoveUp,
    MoveDown,
    TabComplete,
    ToggleBufferCloseTag,
    RequestForceClose,
    Char(char),
}

impl App {
    pub(super) fn handle_key(&mut self, key: KeyEvent) {
        if self.handle_macro_control_key(key) {
            return;
        }
        if self.macro_recording && !self.macro_replaying {
            self.recorded_macro.push(key);
        }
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
            self.status =
                "Leader active: Ctrl+Alt+C buffer, c find, r ripgrep, s regex-cursors, S line-cursors, l goto-line, h split-h, v split-v"
                    .to_string();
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
            if !self.editor.current().secondary_cursors().is_empty() {
                self.editor.current_mut().clear_secondary_cursors();
                self.status = "Cleared secondary cursors".to_string();
                return;
            }
        }
        let selecting = key.modifiers.contains(KeyModifiers::SHIFT);
        if let Some(action) = self.classify_editor_action(key, selecting) {
            self.execute_editor_action(action);
        }
    }

    fn classify_editor_action(&self, key: KeyEvent, selecting: bool) -> Option<EditorAction> {
        let action = match (key.code, key.modifiers) {
            (KeyCode::Char('q'), KeyModifiers::CONTROL) => EditorAction::RequestQuit,
            (KeyCode::F(1), _) => EditorAction::OpenJumpLinePrompt,
            (KeyCode::F(2), _) => EditorAction::OpenJumpCharPrompt,
            (KeyCode::F(3), _) => EditorAction::CenterCursor,
            (KeyCode::Char('x'), m)
                if m.contains(KeyModifiers::ALT) && !m.contains(KeyModifiers::CONTROL) =>
            {
                EditorAction::OpenCommandPromptAltX
            }
            (KeyCode::Char('s'), KeyModifiers::CONTROL) => EditorAction::SaveBuffer,
            (KeyCode::Char('x'), KeyModifiers::CONTROL) => EditorAction::Cut,
            (KeyCode::Char('c'), KeyModifiers::CONTROL) => EditorAction::Copy,
            (KeyCode::Char('v'), KeyModifiers::CONTROL) => EditorAction::Paste,
            (KeyCode::Char(ch), m)
                if m.contains(KeyModifiers::CONTROL)
                    && m.contains(KeyModifiers::SHIFT)
                    && ch.eq_ignore_ascii_case(&'z') =>
            {
                EditorAction::Redo
            }
            (KeyCode::Char('z'), KeyModifiers::CONTROL) => EditorAction::Undo,
            (KeyCode::F(4), _) => EditorAction::OpenCommandPromptF4,
            (KeyCode::F(5), _) => EditorAction::CloseSplit,
            (KeyCode::F(8), _) => EditorAction::OpenBufferClosePicker,
            (KeyCode::Char('.'), m) if m.contains(KeyModifiers::ALT) => {
                EditorAction::LspGotoDefinition
            }
            (KeyCode::Char('/'), m) if m.contains(KeyModifiers::ALT) => EditorAction::LspComplete,
            (KeyCode::Char('k'), m) if m.contains(KeyModifiers::ALT) => EditorAction::LspHover,
            (KeyCode::Char('n'), m)
                if m.contains(KeyModifiers::CONTROL) && m.contains(KeyModifiers::ALT) =>
            {
                EditorAction::ExpandRegion
            }
            (KeyCode::Char('n'), m) if m.contains(KeyModifiers::ALT) => EditorAction::LspDiagNext,
            (KeyCode::Char('p'), m) if m.contains(KeyModifiers::ALT) => EditorAction::LspDiagPrev,
            (KeyCode::Char(';'), m) if m.contains(KeyModifiers::ALT) => {
                EditorAction::OpenJumpCharPrompt
            }
            (KeyCode::Char('\\'), m)
                if m.contains(KeyModifiers::ALT) && !m.contains(KeyModifiers::CONTROL) =>
            {
                EditorAction::OpenJumpLinePrompt
            }
            (KeyCode::Char('f'), KeyModifiers::CONTROL) => EditorAction::OpenGotoLinePrompt,
            (KeyCode::Left, m)
                if m.contains(KeyModifiers::ALT) && !m.contains(KeyModifiers::CONTROL) =>
            {
                EditorAction::OpenMoveToCharBackwardPrompt
            }
            (KeyCode::Right, m)
                if m.contains(KeyModifiers::ALT) && !m.contains(KeyModifiers::CONTROL) =>
            {
                EditorAction::OpenMoveToCharForwardPrompt
            }
            (KeyCode::Char('d'), m)
                if m.contains(KeyModifiers::CONTROL) && m.contains(KeyModifiers::ALT) =>
            {
                EditorAction::OpenMarkPicker
            }
            (KeyCode::Char(' '), KeyModifiers::CONTROL) => EditorAction::PushMark,
            (KeyCode::Char('l'), m)
                if m.contains(KeyModifiers::CONTROL) && m.contains(KeyModifiers::ALT) =>
            {
                EditorAction::ClearSecondaryCursors
            }
            (KeyCode::Up, m)
                if m.contains(KeyModifiers::ALT) && !m.contains(KeyModifiers::CONTROL) =>
            {
                EditorAction::AddCursorAbove
            }
            (KeyCode::Down, m)
                if m.contains(KeyModifiers::ALT) && !m.contains(KeyModifiers::CONTROL) =>
            {
                EditorAction::AddCursorBelow
            }
            (KeyCode::Left, m) if m.contains(KeyModifiers::CONTROL) => {
                EditorAction::MoveWordLeft { selecting }
            }
            (KeyCode::Right, m) if m.contains(KeyModifiers::CONTROL) => {
                EditorAction::MoveWordRight { selecting }
            }
            (KeyCode::Left, _) => EditorAction::MoveLeft { selecting },
            (KeyCode::Right, _) => EditorAction::MoveRight { selecting },
            (KeyCode::Up, _) => EditorAction::MoveVertical {
                direction: -1,
                selecting,
            },
            (KeyCode::Down, _) => EditorAction::MoveVertical {
                direction: 1,
                selecting,
            },
            (KeyCode::PageUp, _) => EditorAction::MoveVertical {
                direction: -((self.viewport_rows / 2).max(1) as isize),
                selecting,
            },
            (KeyCode::PageDown, _) => EditorAction::MoveVertical {
                direction: (self.viewport_rows / 2).max(1) as isize,
                selecting,
            },
            (KeyCode::Home, _) => EditorAction::MoveLineStart { selecting },
            (KeyCode::End, _) => EditorAction::MoveLineEnd { selecting },
            (KeyCode::Backspace, _) => EditorAction::Backspace,
            (KeyCode::Delete, _) => EditorAction::DeleteForward,
            (KeyCode::Enter, _) => EditorAction::InsertNewline,
            (KeyCode::Char(ch), KeyModifiers::NONE | KeyModifiers::SHIFT) => {
                if let Some(closing) = paired_closing_delimiter(ch) {
                    EditorAction::InsertPairedDelimiter {
                        opening: ch,
                        closing,
                    }
                } else {
                    EditorAction::InsertChar(ch)
                }
            }
            _ => return None,
        };
        Some(action)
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
            EditorAction::MoveLeft { selecting } => {
                self.editor.current_mut().move_left(selecting);
                self.ensure_cursor_visible();
            }
            EditorAction::MoveRight { selecting } => {
                self.editor.current_mut().move_right(selecting);
                self.ensure_cursor_visible();
            }
            EditorAction::MoveVertical {
                direction,
                selecting,
            } => self.move_vertical(direction, selecting),
            EditorAction::MoveLineStart { selecting } => {
                self.editor.current_mut().move_line_start(selecting);
                self.ensure_cursor_visible();
            }
            EditorAction::MoveLineEnd { selecting } => {
                self.editor.current_mut().move_line_end(selecting);
                self.ensure_cursor_visible();
            }
            EditorAction::Backspace => {
                if !self.delete_selection_if_any() {
                    self.editor.current_mut().backspace();
                }
                self.on_current_buffer_changed();
                self.ensure_cursor_visible();
            }
            EditorAction::DeleteForward => {
                if !self.delete_selection_if_any() {
                    self.editor.current_mut().delete_forward();
                }
                self.on_current_buffer_changed();
                self.ensure_cursor_visible();
            }
            EditorAction::InsertNewline => self.insert_newline(),
            EditorAction::InsertChar(ch) => {
                self.delete_selection_if_any();
                self.editor.current_mut().insert_char(ch);
                self.on_current_buffer_changed();
                self.ensure_cursor_visible();
            }
            EditorAction::InsertPairedDelimiter { opening, closing } => {
                self.editor
                    .current_mut()
                    .insert_paired_delimiter(opening, closing);
                self.on_current_buffer_changed();
                self.ensure_cursor_visible();
            }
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
            (KeyCode::Char(ch), _) if ch.eq_ignore_ascii_case(&'c') => {
                self.clear_selection();
                self.open_find_file_picker();
            }
            (KeyCode::Char(ch), _) if ch.eq_ignore_ascii_case(&'r') => {
                self.clear_selection();
                self.open_ripgrep_picker();
            }
            (KeyCode::Char(ch), m)
                if m.contains(KeyModifiers::SHIFT) && ch.eq_ignore_ascii_case(&'s') =>
            {
                self.apply_line_multi_cursor();
            }
            (KeyCode::Char(ch), _) if ch.eq_ignore_ascii_case(&'s') => {
                self.open_regex_multi_cursor_prompt();
            }
            (KeyCode::Char(ch), _) if ch.eq_ignore_ascii_case(&'l') => {
                self.clear_selection();
                self.open_goto_line_number_prompt();
            }
            (KeyCode::Char(ch), _) if ch.eq_ignore_ascii_case(&'h') => {
                self.open_split(SplitOrientation::Horizontal);
            }
            (KeyCode::Char(ch), _) if ch.eq_ignore_ascii_case(&'v') => {
                self.open_split(SplitOrientation::Vertical);
            }
            (KeyCode::Left, _) | (KeyCode::Right, _) => {
                self.move_focus_between_vertical_split();
            }
            (KeyCode::Up, _) | (KeyCode::Down, _) => {
                self.move_focus_between_horizontal_split();
            }
            (KeyCode::Char('z'), m) if m.contains(KeyModifiers::CONTROL) => {
                self.clear_selection();
                self.lsp_goto_definition();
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
                self.editor
                    .current_mut()
                    .set_cursor_line_col(last, usize::MAX);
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
        if let Some(action) = self.classify_minibuffer_action(key, mode) {
            self.execute_minibuffer_action(action, mode);
        }
    }

    fn classify_minibuffer_action(
        &self,
        key: KeyEvent,
        mode: MinibufferMode,
    ) -> Option<MinibufferAction> {
        let action = match key.code {
            KeyCode::Esc if matches!(mode, MinibufferMode::ConfirmQuitSave) => {
                MinibufferAction::EscQuitCancel
            }
            KeyCode::Esc if matches!(mode, MinibufferMode::ConfirmKillBufferSave) => {
                MinibufferAction::EscKillCancel
            }
            KeyCode::Esc if matches!(mode, MinibufferMode::ConfirmForceCloseBuffers) => {
                MinibufferAction::EscForceCloseCancel
            }
            KeyCode::Esc => MinibufferAction::Cancel,
            KeyCode::Enter => MinibufferAction::Accept,
            KeyCode::Backspace => MinibufferAction::Backspace,
            KeyCode::Up if self.minibuffer_has_completions() => MinibufferAction::MoveUp,
            KeyCode::Down if self.minibuffer_has_completions() => MinibufferAction::MoveDown,
            KeyCode::Tab if self.minibuffer_has_completions() => MinibufferAction::TabComplete,
            KeyCode::Char(' ') if matches!(mode, MinibufferMode::BufferClosePicker) => {
                MinibufferAction::ToggleBufferCloseTag
            }
            KeyCode::Char('!') if matches!(mode, MinibufferMode::BufferClosePicker) => {
                MinibufferAction::RequestForceClose
            }
            KeyCode::Char(ch) => MinibufferAction::Char(ch),
            _ => return None,
        };
        Some(action)
    }

    fn execute_minibuffer_action(&mut self, action: MinibufferAction, mode: MinibufferMode) {
        match action {
            MinibufferAction::EscQuitCancel => self.resolve_quit_save_confirmation('c'),
            MinibufferAction::EscKillCancel => self.resolve_kill_buffer_confirmation('c'),
            MinibufferAction::EscForceCloseCancel => self.resolve_force_close_confirmation(false),
            MinibufferAction::Cancel => self.cancel_minibuffer("Cancelled"),
            MinibufferAction::Accept => self.accept_minibuffer(mode),
            MinibufferAction::Backspace => {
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
            MinibufferAction::MoveUp => {
                self.minibuffer.selected = self.minibuffer.selected.saturating_sub(1);
                self.apply_minibuffer_preview(mode);
            }
            MinibufferAction::MoveDown => {
                if matches!(mode, MinibufferMode::FindFile) {
                    let total = self.find_file_virtual_count();
                    if self.minibuffer.selected + 1 < total {
                        self.minibuffer.selected += 1;
                    }
                } else if self.minibuffer.selected + 1 < self.minibuffer.candidates.len() {
                    self.minibuffer.selected += 1;
                }
                self.apply_minibuffer_preview(mode);
            }
            MinibufferAction::TabComplete => {
                let next = if matches!(mode, MinibufferMode::FindFile) {
                    self.minibuffer
                        .selected
                        .checked_sub(1)
                        .and_then(|idx| self.minibuffer.candidates.get(idx))
                        .map(|c| c.label.clone())
                } else {
                    self.minibuffer
                        .candidates
                        .get(self.minibuffer.selected)
                        .map(|c| c.label.clone())
                };
                if let Some(next) = next {
                    self.minibuffer.input = next;
                    self.refresh_candidates(mode);
                    if matches!(mode, MinibufferMode::FindFile) {
                        self.minibuffer.selected = if self.minibuffer.candidates.is_empty() {
                            0
                        } else {
                            1
                        };
                    }
                    self.apply_minibuffer_preview(mode);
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
        if matches!(mode, MinibufferMode::ConfirmCreateFile) {
            match ch.to_ascii_lowercase() {
                'y' => self.resolve_create_file_confirmation(true),
                'n' => self.resolve_create_file_confirmation(false),
                _ => self.status = "Type y or n".to_string(),
            }
            return;
        }
        if matches!(mode, MinibufferMode::ConfirmQuitSave) {
            match ch.to_ascii_lowercase() {
                'y' => self.resolve_quit_save_confirmation('y'),
                'n' => self.resolve_quit_save_confirmation('n'),
                'a' => self.resolve_quit_save_confirmation('a'),
                'c' => self.resolve_quit_save_confirmation('c'),
                _ => self.status = "Type y, n, a, or c".to_string(),
            }
            return;
        }
        if matches!(mode, MinibufferMode::ConfirmKillBufferSave) {
            match ch.to_ascii_lowercase() {
                'y' => self.resolve_kill_buffer_confirmation('y'),
                'n' => self.resolve_kill_buffer_confirmation('n'),
                'c' => self.resolve_kill_buffer_confirmation('c'),
                _ => self.status = "Type y, n, or c".to_string(),
            }
            return;
        }
        if matches!(mode, MinibufferMode::ConfirmForceCloseBuffers) {
            match ch.to_ascii_lowercase() {
                'y' => self.resolve_force_close_confirmation(true),
                'n' => self.resolve_force_close_confirmation(false),
                _ => self.status = "Type y or n".to_string(),
            }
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

    fn move_vertical(&mut self, direction: isize, selecting: bool) {
        self.editor
            .current_mut()
            .move_vertical(direction, selecting);
        self.ensure_cursor_visible();
    }

    fn handle_macro_control_key(&mut self, key: KeyEvent) -> bool {
        if key.code == KeyCode::Char('v')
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
        if key.code == KeyCode::Char('g')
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
                if (event.code == KeyCode::Char('v') || event.code == KeyCode::Char('g'))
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
