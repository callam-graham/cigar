use crate::keys::{Key, KeyModifiers, KeyPress};

use super::EditorAction;

pub(super) fn classify(key: KeyPress, viewport_rows: usize) -> Option<EditorAction> {
    let action = match (key.code, key.modifiers) {
        (Key::Char('?'), _) => EditorAction::OpenModeHelp,
        (Key::Left, KeyModifiers::NONE) => EditorAction::DiredMoveParent,
        (Key::Right, KeyModifiers::NONE) | (Key::Enter, KeyModifiers::NONE) => {
            EditorAction::DiredOpenEntry
        }
        (Key::Up, _) => EditorAction::MoveVertical {
            direction: -1,
            selecting: false,
        },
        (Key::Down, _) => EditorAction::MoveVertical {
            direction: 1,
            selecting: false,
        },
        (Key::PageUp, _) => EditorAction::MoveVertical {
            direction: -((viewport_rows / 2).max(1) as isize),
            selecting: false,
        },
        (Key::PageDown, _) => EditorAction::MoveVertical {
            direction: (viewport_rows / 2).max(1) as isize,
            selecting: false,
        },
        (Key::Home, _) => EditorAction::MoveLineStart { selecting: false },
        (Key::End, _) => EditorAction::MoveLineEnd { selecting: false },
        (Key::Backspace, _) => EditorAction::DiredHistoryBack,
        (Key::Char(' '), KeyModifiers::NONE) => EditorAction::DiredToggleMark,
        (Key::Char('.'), KeyModifiers::NONE) => EditorAction::DiredToggleDotfiles,
        (Key::Char('t'), KeyModifiers::NONE) => EditorAction::DiredToggleDetails,
        (Key::Char('g'), KeyModifiers::NONE) => EditorAction::DiredGotoLeader,
        (Key::Char('c'), KeyModifiers::NONE) => EditorAction::DiredCopyNames,
        (Key::Char(ch), m)
            if m.contains(KeyModifiers::SHIFT) && ch.eq_ignore_ascii_case(&'c') =>
        {
            EditorAction::DiredCopyPaths
        }
        (Key::Char('c'), KeyModifiers::CONTROL) => EditorAction::DiredCopyEntries,
        (Key::Char('x'), KeyModifiers::CONTROL) => EditorAction::DiredCutEntries,
        (Key::Char('v'), KeyModifiers::CONTROL) => EditorAction::DiredPasteEntries,
        (Key::Char('r'), KeyModifiers::NONE) => EditorAction::DiredRenameEntry,
        (Key::Char('a'), KeyModifiers::NONE) => EditorAction::DiredAddEntry,
        (Key::Char('f'), KeyModifiers::NONE) => EditorAction::DiredFilter,
        (Key::Char('s'), KeyModifiers::NONE) => EditorAction::DiredToggleSort,
        (Key::Char('z'), KeyModifiers::NONE) => EditorAction::DiredArchiveZip,
        (Key::Char(ch), m)
            if m.contains(KeyModifiers::SHIFT) && ch.eq_ignore_ascii_case(&'z') =>
        {
            EditorAction::DiredArchiveTarGz
        }
        (Key::Char(ch), m)
            if m.contains(KeyModifiers::SHIFT) && ch.eq_ignore_ascii_case(&'d') =>
        {
            EditorAction::DiredDeleteEntries
        }
        _ => return None,
    };
    Some(action)
}
