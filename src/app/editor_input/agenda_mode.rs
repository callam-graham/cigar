use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::EditorAction;

pub(super) fn classify(key: KeyEvent, viewport_rows: usize) -> Option<EditorAction> {
    let action = match (key.code, key.modifiers) {
        (KeyCode::Char('?'), _) => EditorAction::OpenModeHelp,
        (KeyCode::Enter, KeyModifiers::NONE) => EditorAction::AgendaOpenSource,
        (KeyCode::Char('t'), KeyModifiers::NONE) => EditorAction::AgendaToggleDone,
        (KeyCode::Char('d'), KeyModifiers::NONE) => EditorAction::AgendaEditDueDate,
        (KeyCode::Char('c'), KeyModifiers::NONE) => EditorAction::AgendaEditCategory,
        (KeyCode::Char('e'), KeyModifiers::NONE) => EditorAction::AgendaEditDescription,
        (KeyCode::Char('l'), KeyModifiers::NONE) => EditorAction::AgendaFollowLink,
        (KeyCode::Char('g'), KeyModifiers::NONE) => EditorAction::AgendaRefresh,
        (KeyCode::Char('a'), KeyModifiers::NONE) => EditorAction::AgendaCapture,
        (KeyCode::Up, _) => EditorAction::MoveVertical {
            direction: -1,
            selecting: false,
        },
        (KeyCode::Down, _) => EditorAction::MoveVertical {
            direction: 1,
            selecting: false,
        },
        (KeyCode::PageUp, _) => EditorAction::MoveVertical {
            direction: -((viewport_rows / 2).max(1) as isize),
            selecting: false,
        },
        (KeyCode::PageDown, _) => EditorAction::MoveVertical {
            direction: (viewport_rows / 2).max(1) as isize,
            selecting: false,
        },
        (KeyCode::Home, _) => EditorAction::MoveLineStart { selecting: false },
        (KeyCode::End, _) => EditorAction::MoveLineEnd { selecting: false },
        _ => return None,
    };
    Some(action)
}
