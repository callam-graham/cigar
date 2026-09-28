//! Frontend-neutral boundary for driving and observing editor state.
//!
//! This is deliberately a small in-process contract. It gives a future GUI a
//! stable place to integrate without introducing a daemon, serialization, or
//! pretending that the terminal application's key-event loop is portable UI.

use std::path::PathBuf;

use crate::app::CommandId;
use crate::editor::EditorState;

/// Result of a bounded, nonblocking application service step.
#[derive(Clone, Copy, Debug)]
pub struct ServiceUpdate {
    pub needs_redraw: bool,
    /// Maximum delay before polling services again; no busy loop is required.
    pub poll_after: std::time::Duration,
    pub running: bool,
}

/// Frontend-neutral logical description of one visible pane. Pixel geometry is
/// deliberately left to the frontend; `rows` and `columns` are the last
/// reported logical viewport and may be zero before the first measurement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaneSnapshot {
    pub index: usize,
    pub buffer_id: usize,
    pub active: bool,
    pub horizontal_split: Option<bool>,
    pub top: usize,
    pub left: usize,
    pub rows: usize,
    pub columns: usize,
}

/// Inputs a frontend can deliver to shared application/domain code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrontendCommand {
    Execute(CommandId),
    /// A neutral key routed through the shared mode-aware input dispatcher.
    Key(crate::keys::KeyPress),
    InsertText(String),
    /// Pointer hit in the displayed revision, expressed as a Rope character offset.
    PlaceCursor {
        buffer_id: usize,
        revision: u64,
        position: usize,
        selecting: bool,
    },
    /// Place a cursor in a rendered pane, atomically focusing that pane first.
    PlaceCursorInPane {
        pane: usize,
        buffer_id: usize,
        revision: u64,
        position: usize,
        selecting: bool,
    },
    /// Focus a core-owned pane before rendering its active buffer.
    FocusPane(usize),
    TerminalScrollbackMove {
        buffer_id: usize,
        revision: u64,
        row: usize,
        selecting: bool,
    },
    TerminalMouse {
        buffer_id: usize,
        revision: u64,
        event: crate::app::TerminalMouseEvent,
    },
    OpenPath(PathBuf),
    Save,
    RequestQuit,
    /// Reply to a frontend clipboard read. Late or cancelled replies are ignored.
    ClipboardRead {
        request_id: u64,
        text: Option<String>,
    },
    Undo,
    Redo,
}

/// Platform work for a frontend that opts into native clipboard handling.
/// Drain in order after dispatching commands and advancing shared services.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipboardRequest {
    WriteText(String),
    ReadText { request_id: u64 },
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

    #[test]
    fn pane_snapshots_expose_split_identity_and_active_selection() {
        let mut app = App::new().expect("app");
        FrontendController::dispatch(
            &mut app,
            FrontendCommand::Key(crate::keys::KeyPress::new(
                crate::keys::Key::Char('c'),
                crate::keys::KeyModifiers::CONTROL | crate::keys::KeyModifiers::ALT,
            )),
        );
        FrontendController::dispatch(
            &mut app,
            FrontendCommand::Key(crate::keys::KeyPress::new(
                crate::keys::Key::Char('v'),
                crate::keys::KeyModifiers::NONE,
            )),
        );
        let panes = app.frontend_panes();
        assert_eq!(panes.len(), 2);
        assert!(panes.iter().any(|pane| pane.active));
        assert!(panes.iter().all(|pane| pane.horizontal_split == Some(false)));
        FrontendController::dispatch(&mut app, FrontendCommand::FocusPane(0));
        assert!(app.frontend_panes()[0].active);
        let buffer = app.editor.current();
        let buffer_id = buffer.id;
        let revision = buffer.text_revision;
        assert!(app.report_frontend_viewport(0, buffer_id, revision, 0, 2, 4, 40));
        assert_eq!(app.frontend_panes()[0].columns, 40);
        assert!(!app.report_frontend_viewport(0, buffer_id, revision.wrapping_add(1), 0, 0, 4, 40));
    }
}
