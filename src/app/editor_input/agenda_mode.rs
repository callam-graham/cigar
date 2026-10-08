use crate::keys::{Key, KeyModifiers, KeyPress};

use super::EditorAction;

pub(super) fn classify(key: KeyPress, viewport_rows: usize) -> Option<EditorAction> {
    let action = match (key.code, key.modifiers) {
        (Key::Char('?'), _) => EditorAction::OpenModeHelp,
        (Key::Enter, KeyModifiers::NONE) => EditorAction::AgendaOpenSource,
        (Key::Char('t'), KeyModifiers::NONE) => EditorAction::AgendaToggleDone,
        (Key::Char('d'), KeyModifiers::NONE) => EditorAction::AgendaEditDueDate,
        (Key::Char('c'), KeyModifiers::NONE) => EditorAction::AgendaEditCategory,
        (Key::Char('e'), KeyModifiers::NONE) => EditorAction::AgendaEditDescription,
        (Key::Char('l'), KeyModifiers::NONE) => EditorAction::AgendaFollowLink,
        (Key::Char('g'), KeyModifiers::NONE) => EditorAction::AgendaRefresh,
        (Key::Char('v'), KeyModifiers::NONE) => EditorAction::AgendaToggleView,
        (Key::Char('['), KeyModifiers::NONE) => EditorAction::AgendaMoveWeek(-1),
        (Key::Char(']'), KeyModifiers::NONE) => EditorAction::AgendaMoveWeek(1),
        (Key::Char('.'), KeyModifiers::NONE) => EditorAction::AgendaThisWeek,
        (Key::Char('a'), KeyModifiers::NONE) => EditorAction::AgendaCapture,
        (Key::Up, _) => EditorAction::MoveVertical {
            direction: -1,
            selecting: false,
        },
        (Key::Down, _) => EditorAction::MoveVertical {
            direction: 1,
            selecting: false,
        },
        (Key::PageUp, _) => EditorAction::MovePage {
            direction: -((viewport_rows / 2).max(1) as isize),
            selecting: false,
        },
        (Key::PageDown, _) => EditorAction::MovePage {
            direction: (viewport_rows / 2).max(1) as isize,
            selecting: false,
        },
        (Key::Home, _) => EditorAction::MoveLineStart { selecting: false },
        (Key::End, _) => EditorAction::MoveLineEnd { selecting: false },
        _ => return None,
    };
    Some(action)
}
