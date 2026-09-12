//! Frontend-neutral boundary for driving and observing editor state.
//!
//! This is deliberately a small in-process contract. It gives a future GUI a
//! stable place to integrate without introducing a daemon, serialization, or
//! pretending that the terminal application's key-event loop is portable UI.

use std::path::PathBuf;

use crate::app::App;
use crate::app::CommandId;
use crate::editor::EditorState;

/// Inputs a frontend can deliver to shared application/domain code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrontendCommand {
    Execute(CommandId),
    InsertText(String),
    OpenPath(PathBuf),
    Save,
    Undo,
    Redo,
}

/// State changes a frontend may need to redraw or present to a user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrontendEvent {
    BufferChanged { buffer_id: usize, revision: u64 },
    CurrentBufferChanged { buffer_id: usize },
    StatusChanged(String),
    RequestRedraw,
}

/// In-process command boundary implemented by an application controller.
///
/// Commands and events contain domain values only. Windowing, keyboard event
/// decoding, clipboard dialogs, and terminal setup belong to each frontend.
pub trait FrontendController {
    fn editor(&self) -> &EditorState;
    fn dispatch(&mut self, command: FrontendCommand) -> Vec<FrontendEvent>;
}

impl FrontendController for App {
    fn editor(&self) -> &EditorState {
        &self.editor
    }

    fn dispatch(&mut self, command: FrontendCommand) -> Vec<FrontendEvent> {
        let result = match command {
            FrontendCommand::Execute(command) => {
                self.run_command(command);
                Ok(())
            }
            FrontendCommand::InsertText(text) => {
                self.editor.current_mut().insert_str(&text);
                Ok(())
            }
            FrontendCommand::OpenPath(path) => self.open_path(path),
            FrontendCommand::Save => self.save_current_buffer(),
            FrontendCommand::Undo => {
                self.editor.current_mut().undo();
                Ok(())
            }
            FrontendCommand::Redo => {
                self.editor.current_mut().redo();
                Ok(())
            }
        };

        if let Err(error) = result {
            return vec![FrontendEvent::StatusChanged(error.to_string())];
        }
        let buffer = self.editor.current();
        vec![
            FrontendEvent::BufferChanged {
                buffer_id: buffer.id,
                revision: buffer.text_revision,
            },
            FrontendEvent::RequestRedraw,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::App;

    #[test]
    fn frontend_commands_are_domain_values() {
        assert_eq!(FrontendCommand::Undo, FrontendCommand::Undo);
        assert_eq!(FrontendEvent::RequestRedraw, FrontendEvent::RequestRedraw);
    }

    #[test]
    fn app_dispatches_frontend_edits_and_undo() {
        let mut app = App::new().expect("app");
        let initial = app.editor.current().text.to_string();

        let events = FrontendController::dispatch(
            &mut app,
            FrontendCommand::InsertText("frontend".to_string()),
        );
        assert!(matches!(events.last(), Some(FrontendEvent::RequestRedraw)));
        assert_eq!(
            app.editor.current().text.to_string(),
            format!("frontend{initial}")
        );

        FrontendController::dispatch(&mut app, FrontendCommand::Undo);
        assert_eq!(app.editor.current().text.to_string(), initial);
    }
}
