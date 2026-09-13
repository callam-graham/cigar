use crate::keys::{Key, KeyModifiers, KeyPress};

use super::EditorAction;

pub(super) fn classify(key: KeyPress, viewport_rows: usize) -> Option<EditorAction> {
    let action = match (key.code, key.modifiers) {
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
        (Key::Char('?'), _) => EditorAction::OpenModeHelp,
        (Key::Char('n'), KeyModifiers::NONE) => EditorAction::GitDiffNextHunk,
        (Key::Char('p'), KeyModifiers::NONE) => EditorAction::GitDiffPrevHunk,
        (Key::Char('g'), KeyModifiers::NONE) => EditorAction::GitDiffRefresh,
        (Key::Char('q'), KeyModifiers::NONE) => EditorAction::GitDiffQuit,
        (Key::Char('s'), KeyModifiers::NONE) => EditorAction::GitDiffStageHunk,
        (Key::Char('u'), KeyModifiers::NONE) => EditorAction::GitDiffUnstageHunk,
        (Key::Char('k'), KeyModifiers::NONE) => EditorAction::GitDiffDiscardHunk,
        _ => return None,
    };
    Some(action)
}
