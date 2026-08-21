use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::EditorAction;

pub(super) fn classify(key: KeyEvent, viewport_rows: usize) -> Option<EditorAction> {
    let action = match (key.code, key.modifiers) {
        (KeyCode::Char('?'), _) => EditorAction::OpenModeHelp,
        (KeyCode::Left, KeyModifiers::NONE) => EditorAction::DiredMoveParent,
        (KeyCode::Right, KeyModifiers::NONE) | (KeyCode::Enter, KeyModifiers::NONE) => {
            EditorAction::DiredOpenEntry
        }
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
        (KeyCode::Backspace, _) => EditorAction::DiredHistoryBack,
        (KeyCode::Char(' '), KeyModifiers::NONE) => EditorAction::DiredToggleMark,
        (KeyCode::Char('.'), KeyModifiers::NONE) => EditorAction::DiredToggleDotfiles,
        (KeyCode::Char('t'), KeyModifiers::NONE) => EditorAction::DiredToggleDetails,
        (KeyCode::Char('g'), KeyModifiers::NONE) => EditorAction::DiredGotoLeader,
        (KeyCode::Char('c'), KeyModifiers::NONE) => EditorAction::DiredCopyNames,
        (KeyCode::Char(ch), m)
            if m.contains(KeyModifiers::SHIFT) && ch.eq_ignore_ascii_case(&'c') =>
        {
            EditorAction::DiredCopyPaths
        }
        (KeyCode::Char('c'), KeyModifiers::CONTROL) => EditorAction::DiredCopyEntries,
        (KeyCode::Char('x'), KeyModifiers::CONTROL) => EditorAction::DiredCutEntries,
        (KeyCode::Char('v'), KeyModifiers::CONTROL) => EditorAction::DiredPasteEntries,
        (KeyCode::Char('r'), KeyModifiers::NONE) => EditorAction::DiredRenameEntry,
        (KeyCode::Char('a'), KeyModifiers::NONE) => EditorAction::DiredAddEntry,
        (KeyCode::Char('f'), KeyModifiers::NONE) => EditorAction::DiredFilter,
        (KeyCode::Char('s'), KeyModifiers::NONE) => EditorAction::DiredToggleSort,
        (KeyCode::Char('z'), KeyModifiers::NONE) => EditorAction::DiredArchiveZip,
        (KeyCode::Char(ch), m)
            if m.contains(KeyModifiers::SHIFT) && ch.eq_ignore_ascii_case(&'z') =>
        {
            EditorAction::DiredArchiveTarGz
        }
        (KeyCode::Char(ch), m)
            if m.contains(KeyModifiers::SHIFT) && ch.eq_ignore_ascii_case(&'d') =>
        {
            EditorAction::DiredDeleteEntries
        }
        _ => return None,
    };
    Some(action)
}
