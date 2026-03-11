use super::*;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

impl App {
    pub(super) fn handle_key(&mut self, key: KeyEvent) {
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
                "Leader active: Ctrl+Alt+C buffer, c find, r ripgrep, s multi-cursor-regex, l goto-line, Ctrl+Z definition"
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
        match (key.code, key.modifiers) {
            (KeyCode::Char('q'), KeyModifiers::CONTROL) => self.request_quit(),
            (KeyCode::F(1), _) => {
                self.clear_selection();
                self.open_jump_line_prompt();
            }
            (KeyCode::F(2), _) => {
                self.clear_selection();
                self.open_jump_char_prompt();
            }
            (KeyCode::F(3), _) => {
                self.center_cursor_in_view();
                self.status = "Centered screen on cursor".to_string();
            }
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
            (KeyCode::Char('n'), m)
                if m.contains(KeyModifiers::CONTROL) && m.contains(KeyModifiers::ALT) =>
            {
                self.expand_region();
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
            (KeyCode::Char('\\'), m)
                if m.contains(KeyModifiers::ALT) && !m.contains(KeyModifiers::CONTROL) =>
            {
                self.clear_selection();
                self.open_jump_line_prompt();
            }
            (KeyCode::Char('f'), KeyModifiers::CONTROL) => {
                self.clear_selection();
                self.open_goto_line_prompt();
            }
            (KeyCode::Left, m)
                if m.contains(KeyModifiers::ALT) && !m.contains(KeyModifiers::CONTROL) =>
            {
                self.clear_selection();
                self.open_move_to_char_backward_prompt();
            }
            (KeyCode::Right, m)
                if m.contains(KeyModifiers::ALT) && !m.contains(KeyModifiers::CONTROL) =>
            {
                self.clear_selection();
                self.open_move_to_char_forward_prompt();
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
            (KeyCode::Char('l'), m)
                if m.contains(KeyModifiers::CONTROL) && m.contains(KeyModifiers::ALT) =>
            {
                self.editor.current_mut().clear_secondary_cursors();
                self.status = "Cleared secondary cursors".to_string();
            }
            (KeyCode::Up, m)
                if m.contains(KeyModifiers::ALT) && !m.contains(KeyModifiers::CONTROL) =>
            {
                if self.editor.current_mut().add_cursor_above() {
                    self.status = "Added cursor above".to_string();
                } else {
                    self.status = "No line above for extra cursor".to_string();
                }
            }
            (KeyCode::Down, m)
                if m.contains(KeyModifiers::ALT) && !m.contains(KeyModifiers::CONTROL) =>
            {
                if self.editor.current_mut().add_cursor_below() {
                    self.status = "Added cursor below".to_string();
                } else {
                    self.status = "No line below for extra cursor".to_string();
                }
            }
            (KeyCode::Left, m) if m.contains(KeyModifiers::CONTROL) => {
                self.editor.current_mut().move_word_left(selecting);
                self.ensure_cursor_visible();
            }
            (KeyCode::Right, m) if m.contains(KeyModifiers::CONTROL) => {
                self.editor.current_mut().move_word_right(selecting);
                self.ensure_cursor_visible();
            }
            (KeyCode::Left, _) => {
                self.editor.current_mut().move_left(selecting);
                self.ensure_cursor_visible();
            }
            (KeyCode::Right, _) => {
                self.editor.current_mut().move_right(selecting);
                self.ensure_cursor_visible();
            }
            (KeyCode::Up, _) => self.move_vertical(-1, selecting),
            (KeyCode::Down, _) => self.move_vertical(1, selecting),
            (KeyCode::PageUp, _) => {
                let half_page = (self.viewport_rows / 2).max(1) as isize;
                self.move_vertical(-half_page, selecting);
            }
            (KeyCode::PageDown, _) => {
                let half_page = (self.viewport_rows / 2).max(1) as isize;
                self.move_vertical(half_page, selecting);
            }
            (KeyCode::Home, _) => {
                self.editor.current_mut().move_line_start(selecting);
                self.ensure_cursor_visible();
            }
            (KeyCode::End, _) => {
                self.editor.current_mut().move_line_end(selecting);
                self.ensure_cursor_visible();
            }
            (KeyCode::Backspace, _) => {
                if !self.delete_selection_if_any() {
                    self.editor.current_mut().backspace();
                }
                self.on_current_buffer_changed();
                self.ensure_cursor_visible();
            }
            (KeyCode::Delete, _) => {
                if !self.delete_selection_if_any() {
                    self.editor.current_mut().delete_forward();
                }
                self.on_current_buffer_changed();
                self.ensure_cursor_visible();
            }
            (KeyCode::Enter, _) => {
                self.insert_newline();
            }
            (KeyCode::Char(ch), KeyModifiers::NONE | KeyModifiers::SHIFT) => {
                if let Some(closing) = paired_closing_delimiter(ch) {
                    self.editor
                        .current_mut()
                        .insert_paired_delimiter(ch, closing);
                } else {
                    self.delete_selection_if_any();
                    self.editor.current_mut().insert_char(ch);
                }
                self.on_current_buffer_changed();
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
            (KeyCode::Char(ch), _) if ch.eq_ignore_ascii_case(&'c') => {
                self.clear_selection();
                self.open_find_file_picker();
            }
            (KeyCode::Char(ch), _) if ch.eq_ignore_ascii_case(&'r') => {
                self.clear_selection();
                self.open_ripgrep_picker();
            }
            (KeyCode::Char(ch), _) if ch.eq_ignore_ascii_case(&'s') => {
                self.clear_selection();
                self.open_regex_multi_cursor_prompt();
            }
            (KeyCode::Char(ch), _) if ch.eq_ignore_ascii_case(&'l') => {
                self.clear_selection();
                self.open_goto_line_number_prompt();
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
        match key.code {
            KeyCode::Esc if matches!(mode, MinibufferMode::ConfirmQuitSave) => {
                self.resolve_quit_save_confirmation('c')
            }
            KeyCode::Esc if matches!(mode, MinibufferMode::ConfirmForceCloseBuffers) => {
                self.resolve_force_close_confirmation(false)
            }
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
            KeyCode::Tab if self.minibuffer_has_completions() => {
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
            KeyCode::Char(' ') if matches!(mode, MinibufferMode::BufferClosePicker) => {
                self.toggle_tag_current_buffer_close_candidate();
            }
            KeyCode::Char('!') if matches!(mode, MinibufferMode::BufferClosePicker) => {
                self.request_force_close_tagged_buffers();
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
                    if matches.len() == 1 && matches[0].hint == self.minibuffer.input.to_lowercase()
                    {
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

    fn move_vertical(&mut self, direction: isize, selecting: bool) {
        self.editor
            .current_mut()
            .move_vertical(direction, selecting);
        self.ensure_cursor_visible();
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
