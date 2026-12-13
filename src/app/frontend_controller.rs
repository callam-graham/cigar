use super::App;
use crate::editor::EditorState;
use crate::frontend::{
    CandidateSnapshot, FrontendCommand, FrontendController, FrontendEvent, FrontendFocus,
    FrontendSnapshot, LogicalMovement, MajorModeKind, MinibufferSnapshot, OverlaySnapshot,
    VisibleModeSnapshot,
};

impl FrontendController for App {
    fn editor(&self) -> &EditorState {
        &self.editor
    }

    fn snapshot(&self) -> FrontendSnapshot {
        use crate::editor::MajorMode;

        let buffer = self.editor.current();
        let (kind, row_count, location) = match &buffer.major_mode {
            MajorMode::Text => (MajorModeKind::Text, buffer.text.len_lines(), buffer.path.clone()),
            MajorMode::Dired(state) => (
                MajorModeKind::Dired,
                state.entries.len(),
                Some(state.cwd.clone()),
            ),
            MajorMode::Agenda(state) => (
                MajorModeKind::Agenda,
                state.rows.len(),
                Some(state.agenda_path.clone()),
            ),
            MajorMode::GitStatus(state) => (
                MajorModeKind::GitStatus,
                state.visible_row_indices.len(),
                Some(state.repo_root.clone()),
            ),
            MajorMode::GitDiff(state) => (
                MajorModeKind::GitDiff,
                buffer.text.len_lines(),
                Some(state.repo_root.clone()),
            ),
            MajorMode::GitBlame(state) => (
                MajorModeKind::GitBlame,
                state.rows.len(),
                Some(state.source_path.clone()),
            ),
            MajorMode::Terminal(_) => (
                MajorModeKind::Terminal,
                buffer.text.len_lines(),
                buffer.path.clone(),
            ),
            MajorMode::Keybindings(state) => (
                MajorModeKind::Keybindings,
                state.rows.len(),
                None,
            ),
        };
        let focus = match self.focus {
            super::Focus::Editor => FrontendFocus::Editor,
            super::Focus::Minibuffer(mode) => FrontendFocus::Minibuffer(mode),
            super::Focus::Calendar(mode) => FrontendFocus::Calendar(mode),
        };
        let minibuffer = match focus {
            FrontendFocus::Editor => None,
            FrontendFocus::Minibuffer(mode) | FrontendFocus::Calendar(mode) => {
                Some(MinibufferSnapshot {
                    mode,
                    prompt: self.minibuffer.prompt.clone(),
                    input: self.minibuffer.input.clone(),
                    cursor: self.minibuffer.cursor,
                    selected: self.minibuffer.selected,
                    candidates: self
                        .minibuffer
                        .candidates
                        .iter()
                        .map(|candidate| CandidateSnapshot {
                            label: candidate.label.clone(),
                            annotation: candidate.annotation.clone(),
                        })
                        .collect(),
                })
            }
        };
        FrontendSnapshot {
            current_buffer_id: buffer.id,
            text_revision: buffer.text_revision,
            status: self.status.clone(),
            focus,
            panes: self.frontend_panes(),
            minibuffer,
            overlays: OverlaySnapshot {
                leader_help: matches!(self.pending_input, super::PendingInput::LeaderHelp),
                completion: self.completion_popup.is_some(),
                hover: self.hover_overlay.is_some(),
                diagnostics: self.diagnostics_panel
                    || !self.current_inline_diagnostics().is_empty(),
            },
            mode: VisibleModeSnapshot {
                kind,
                selected_row: buffer.line_col().0,
                row_count,
                location,
            },
        }
    }

    fn dispatch(&mut self, command: FrontendCommand) -> Vec<FrontendEvent> {
        self.cancel_lsp_navigation();
        let before_id = self.editor.current().id;
        let before_revision = self.editor.current().text_revision;
        let before_status = self.status.clone();
        if !matches!(&command, FrontendCommand::ClipboardRead { .. }) {
            self.cancel_frontend_clipboard_paste();
        }
        let result = match command {
            FrontendCommand::ClipboardRead { request_id, text } => {
                self.complete_frontend_clipboard_paste(request_id, text);
                Ok(())
            }
            FrontendCommand::PlaceCursor {
                buffer_id,
                revision,
                position,
                selecting,
            } => {
                let buffer = self.editor.current();
                if matches!(self.focus, super::Focus::Editor)
                    && !buffer.is_terminal_mode()
                    && buffer.id == buffer_id
                    && buffer.text_revision == revision
                {
                    self.close_completion_popup();
                    self.editor.current_mut().place_cursor(position, selecting);
                    self.ensure_cursor_visible();
                }
                Ok(())
            }
            FrontendCommand::PlaceCursorInPane {
                pane,
                buffer_id,
                revision,
                position,
                selecting,
            } => {
                if self.focus_pane(pane) {
                    let buffer = self.editor.current();
                    if matches!(self.focus, super::Focus::Editor)
                        && !buffer.is_terminal_mode()
                        && buffer.id == buffer_id
                        && buffer.text_revision == revision
                    {
                        self.close_completion_popup();
                        self.editor.current_mut().place_cursor(position, selecting);
                        self.ensure_cursor_visible();
                    }
                }
                Ok(())
            }
            FrontendCommand::FocusPane(pane) => {
                if !self.focus_pane(pane) {
                    self.status = "Pane is not available".to_string();
                }
                Ok(())
            }
            FrontendCommand::TerminalScrollbackMove {
                buffer_id,
                revision,
                row,
                selecting,
            } => {
                self.place_terminal_scrollback_cursor(buffer_id, revision, row, selecting);
                Ok(())
            }
            FrontendCommand::TerminalMouse { buffer_id, revision, event } => {
                self.forward_terminal_mouse_event(buffer_id, revision, event);
                Ok(())
            }
            FrontendCommand::Key(key) => {
                self.handle_key(key);
                Ok(())
            }
            FrontendCommand::SelectMinibufferCandidate(target) => {
                if let super::Focus::Minibuffer(mode) | super::Focus::Calendar(mode) = self.focus
                    && !self.minibuffer.candidates.is_empty()
                {
                    self.minibuffer.candidate_chosen = true;
                    self.minibuffer.selected =
                        target.min(self.minibuffer.candidates.len().saturating_sub(1));
                    self.apply_minibuffer_preview(mode);
                }
                Ok(())
            }
            FrontendCommand::MoveCursor {
                movement,
                selecting,
            } => {
                if matches!(self.focus, super::Focus::Editor)
                    && !self.editor.current().is_terminal_mode()
                    && self.editor.current().is_text_mode()
                {
                    let buffer = self.editor.current_mut();
                    match movement {
                        LogicalMovement::Left => buffer.move_left(selecting),
                        LogicalMovement::Right => buffer.move_right(selecting),
                        LogicalMovement::Up => buffer.move_vertical(-1, selecting),
                        LogicalMovement::Down => buffer.move_vertical(1, selecting),
                        LogicalMovement::LineStart => buffer.move_line_start(selecting),
                        LogicalMovement::LineEnd => buffer.move_line_end(selecting),
                        LogicalMovement::WordLeft => buffer.move_word_left(selecting),
                        LogicalMovement::WordRight => buffer.move_word_right(selecting),
                        LogicalMovement::WordEndLeft => buffer.move_word_end_left(selecting),
                        LogicalMovement::WordEndRight => buffer.move_word_end_right(selecting),
                    }
                    self.ensure_cursor_visible();
                }
                Ok(())
            }
            FrontendCommand::Execute(command) => {
                self.run_command(command);
                Ok(())
            }
            FrontendCommand::InsertText(text) => {
                if self.require_text_buffer() && !text.is_empty() {
                    self.editor.current_mut().replace_selections_with(&text);
                    self.on_current_buffer_changed();
                    self.ensure_cursor_visible();
                    // Committed text (including IME commits) can contain more
                    // than one character, but completion state should follow
                    // the same trigger/dismiss rules as ordinary text input.
                    self.maybe_trigger_completion_popup(text.chars().last());
                }
                Ok(())
            }
            FrontendCommand::OpenPath(path) => self.open_path(path),
            FrontendCommand::RequestQuit => {
                self.request_quit();
                Ok(())
            }
            FrontendCommand::Save => {
                self.save_command();
                Ok(())
            }
            FrontendCommand::Undo => {
                self.undo_edit();
                Ok(())
            }
            FrontendCommand::Redo => {
                self.redo_edit();
                Ok(())
            }
        };

        if let Err(error) = result {
            self.status = error.to_string();
        }
        let buffer = self.editor.current();
        let mut events = Vec::new();
        if buffer.id != before_id {
            events.push(FrontendEvent::CurrentBufferChanged {
                buffer_id: buffer.id,
            });
        }
        if buffer.id != before_id || buffer.text_revision != before_revision {
            events.push(FrontendEvent::BufferChanged {
                buffer_id: buffer.id,
                revision: buffer.text_revision,
            });
        }
        if self.status != before_status {
            events.push(FrontendEvent::StatusChanged(self.status.clone()));
        }
        // Cursor, selection, focus, and overlays may change without a revision.
        events.push(FrontendEvent::RequestRedraw);
        events
    }
}
