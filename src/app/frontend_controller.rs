use super::App;
use crate::editor::EditorState;
use crate::frontend::{FrontendCommand, FrontendController, FrontendEvent};

impl FrontendController for App {
    fn editor(&self) -> &EditorState {
        &self.editor
    }

    fn dispatch(&mut self, command: FrontendCommand) -> Vec<FrontendEvent> {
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
            FrontendCommand::Execute(command) => {
                self.run_command(command);
                Ok(())
            }
            FrontendCommand::InsertText(text) => {
                if self.require_text_buffer() && !text.is_empty() {
                    self.editor.current_mut().replace_selections_with(&text);
                    self.on_current_buffer_changed();
                    self.ensure_cursor_visible();
                    self.refresh_completion_popup_if_visible();
                }
                Ok(())
            }
            FrontendCommand::OpenPath(path) => self.open_path(path),
            FrontendCommand::RequestQuit => {
                self.request_quit();
                Ok(())
            }
            FrontendCommand::Save => self.save_current_buffer(),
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
