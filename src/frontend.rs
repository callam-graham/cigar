//! Frontend-neutral boundary for driving and observing editor state.
//!
//! This is deliberately a small in-process contract. It gives a future GUI a
//! stable place to integrate without introducing a daemon, serialization, or
//! pretending that the terminal application's key-event loop is portable UI.

use std::path::PathBuf;

use crate::app::{CommandId, MinibufferMode};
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogicalMovement {
    Left,
    Right,
    Up,
    Down,
    LineStart,
    LineEnd,
    WordLeft,
    WordRight,
    WordEndLeft,
    WordEndRight,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrontendFocus {
    Editor,
    Minibuffer(MinibufferMode),
    Calendar(MinibufferMode),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CandidateSnapshot {
    pub label: String,
    pub annotation: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MinibufferSnapshot {
    pub mode: MinibufferMode,
    pub prompt: String,
    pub input: String,
    pub cursor: usize,
    pub selected: usize,
    pub candidates: Vec<CandidateSnapshot>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MajorModeKind {
    Text,
    Dired,
    Agenda,
    GitStatus,
    GitDiff,
    GitBlame,
    Terminal,
    Keybindings,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VisibleModeSnapshot {
    pub kind: MajorModeKind,
    pub selected_row: usize,
    pub row_count: usize,
    pub location: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OverlaySnapshot {
    pub leader_help: bool,
    pub completion: bool,
    pub hover: bool,
    pub diagnostics: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrontendSnapshot {
    pub current_buffer_id: usize,
    pub text_revision: u64,
    pub status: String,
    pub focus: FrontendFocus,
    pub panes: Vec<PaneSnapshot>,
    pub minibuffer: Option<MinibufferSnapshot>,
    pub overlays: OverlaySnapshot,
    pub mode: VisibleModeSnapshot,
}

/// Inputs a frontend can deliver to shared application/domain code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrontendCommand {
    Execute(CommandId),
    /// A neutral key routed through the shared mode-aware input dispatcher.
    Key(crate::keys::KeyPress),
    /// Select a visible minibuffer row without synthesizing a run of key events.
    SelectMinibufferCandidate(usize),
    /// Logical editor movement, independent of frontend key encoding.
    MoveCursor {
        movement: LogicalMovement,
        selecting: bool,
    },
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
    fn snapshot(&self) -> FrontendSnapshot;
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
    fn logical_movement_updates_selection_without_reporting_text_mutation() {
        let mut app = App::new().expect("app");
        let buffer_id = app.editor.current().id;
        app.editor.current_mut().replace_text("abc", false);
        app.editor.current_mut().place_cursor(3, false);
        let revision = app.editor.current().text_revision;

        let events = FrontendController::dispatch(
            &mut app,
            FrontendCommand::MoveCursor {
                movement: LogicalMovement::Left,
                selecting: true,
            },
        );

        assert_eq!(app.editor.current().cursor, 2);
        assert_eq!(app.editor.current().primary_selection_range(), Some((2, 3)));
        assert_eq!(app.editor.current().text_revision, revision);
        assert!(events.contains(&FrontendEvent::RequestRedraw));
        assert!(!events.iter().any(|event| matches!(event, FrontendEvent::BufferChanged { .. })));
        let snapshot = FrontendController::snapshot(&app);
        assert_eq!(snapshot.current_buffer_id, buffer_id);
        assert_eq!(snapshot.mode.kind, MajorModeKind::Text);
        assert_eq!(snapshot.mode.row_count, 1);
    }

    #[test]
    fn frontend_snapshot_exposes_minibuffer_focus_and_overlay_state() {
        let mut app = App::new().expect("app");
        app.focus = crate::app::Focus::Minibuffer(MinibufferMode::Command);
        app.minibuffer.prompt = "M-x ".into();
        app.minibuffer.input = "save".into();
        app.minibuffer.cursor = 4;
        app.hover_overlay = Some(vec!["hover".into()]);

        let snapshot = FrontendController::snapshot(&app);

        assert_eq!(snapshot.focus, FrontendFocus::Minibuffer(MinibufferMode::Command));
        let minibuffer = snapshot.minibuffer.expect("minibuffer snapshot");
        assert_eq!(minibuffer.prompt, "M-x ");
        assert_eq!(minibuffer.input, "save");
        assert_eq!(minibuffer.cursor, 4);
        assert!(snapshot.overlays.hover);
    }

    #[test]
    fn direct_candidate_selection_switches_buffers_and_clamps_to_the_list() {
        let mut app = App::new().expect("app");
        let second_index = app
            .editor
            .add_buffer(crate::editor::Buffer::scratch(900));
        app.focus = crate::app::Focus::Minibuffer(MinibufferMode::BufferPicker);
        app.minibuffer.candidates = vec![
            crate::app::Candidate {
                label: "first".into(),
                annotation: String::new(),
                action: crate::app::CandidateAction::Buffer(0),
            },
            crate::app::Candidate {
                label: "second".into(),
                annotation: String::new(),
                action: crate::app::CandidateAction::Buffer(second_index),
            },
        ];

        FrontendController::dispatch(
            &mut app,
            FrontendCommand::SelectMinibufferCandidate(usize::MAX),
        );

        assert_eq!(app.minibuffer.selected, 1);
        assert_eq!(app.editor.current_buffer, second_index);
        assert!(FrontendController::snapshot(&app).minibuffer.is_some());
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
