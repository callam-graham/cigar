use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::EditorAction;

pub(super) fn classify(key: KeyEvent, viewport_rows: usize) -> Option<EditorAction> {
    let action = match (key.code, key.modifiers) {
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
        (KeyCode::Char('?'), _) => EditorAction::OpenModeHelp,
        (KeyCode::Char('n'), KeyModifiers::NONE) => EditorAction::GitDiffNextHunk,
        (KeyCode::Char('p'), KeyModifiers::NONE) => EditorAction::GitDiffPrevHunk,
        (KeyCode::Char('g'), KeyModifiers::NONE) => EditorAction::GitDiffRefresh,
        (KeyCode::Char('q'), KeyModifiers::NONE) => EditorAction::GitDiffQuit,
        (KeyCode::Char('s'), KeyModifiers::NONE) => EditorAction::GitDiffStageHunk,
        (KeyCode::Char('u'), KeyModifiers::NONE) => EditorAction::GitDiffUnstageHunk,
        (KeyCode::Char('k'), KeyModifiers::NONE) => EditorAction::GitDiffDiscardHunk,
        _ => return None,
    };
    Some(action)
}
