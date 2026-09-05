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
        (KeyCode::Enter, KeyModifiers::NONE) => EditorAction::GitStatusOpenItem,
        (KeyCode::Char('?'), _) => EditorAction::OpenModeHelp,
        (KeyCode::Tab, KeyModifiers::NONE) => EditorAction::GitStatusToggleSection,
        (KeyCode::BackTab, _) => EditorAction::GitStatusCycleVisibility,
        (KeyCode::Char('g'), KeyModifiers::NONE) => EditorAction::GitStatusRefresh,
        (KeyCode::Char('n'), KeyModifiers::NONE) => EditorAction::GitStatusNextSection,
        (KeyCode::Char('p'), KeyModifiers::NONE) => EditorAction::GitStatusPrevSection,
        (KeyCode::Char('s'), KeyModifiers::NONE) => EditorAction::GitStatusStage,
        (KeyCode::Char('u'), KeyModifiers::NONE) => EditorAction::GitStatusUnstage,
        (KeyCode::Char('k'), KeyModifiers::NONE) => EditorAction::GitStatusDiscard,
        (KeyCode::Char('c'), KeyModifiers::NONE) => EditorAction::GitStatusCommit,
        (KeyCode::Char('C'), KeyModifiers::SHIFT) => EditorAction::OpenGitCommitPopup,
        (KeyCode::Char('A'), KeyModifiers::SHIFT) => EditorAction::GitStatusAmend,
        (KeyCode::Char('b'), KeyModifiers::NONE) => EditorAction::OpenGitBranchPopup,
        (KeyCode::Char('P'), KeyModifiers::SHIFT) => EditorAction::OpenGitRemotePopup,
        (KeyCode::Char('z'), KeyModifiers::NONE) => EditorAction::GitStatusStash,
        (KeyCode::Char('d'), KeyModifiers::NONE) => EditorAction::GitStatusDiff,
        (KeyCode::Char('/'), KeyModifiers::NONE) => EditorAction::GitStatusSearchLog,
        (KeyCode::Char('x'), KeyModifiers::NONE) => EditorAction::GitStatusDropStash,
        (KeyCode::Char('B'), KeyModifiers::SHIFT) => EditorAction::GitStatusBranchFromStash,
        _ => return None,
    };
    Some(action)
}
