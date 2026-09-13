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
        (Key::Enter, KeyModifiers::NONE) => EditorAction::GitStatusOpenItem,
        (Key::Char('?'), _) => EditorAction::OpenModeHelp,
        (Key::Tab, KeyModifiers::NONE) => EditorAction::GitStatusToggleSection,
        (Key::BackTab, _) => EditorAction::GitStatusCycleVisibility,
        (Key::Char('g'), KeyModifiers::NONE) => EditorAction::GitStatusRefresh,
        (Key::Char('n'), KeyModifiers::NONE) => EditorAction::GitStatusNextSection,
        (Key::Char('p'), KeyModifiers::NONE) => EditorAction::GitStatusPrevSection,
        (Key::Char('s'), KeyModifiers::NONE) => EditorAction::GitStatusStage,
        (Key::Char('u'), KeyModifiers::NONE) => EditorAction::GitStatusUnstage,
        (Key::Char('k'), KeyModifiers::NONE) => EditorAction::GitStatusDiscard,
        (Key::Char('c'), KeyModifiers::NONE) => EditorAction::GitStatusCommit,
        (Key::Char('C'), KeyModifiers::SHIFT) => EditorAction::OpenGitCommitPopup,
        (Key::Char('A'), KeyModifiers::SHIFT) => EditorAction::GitStatusAmend,
        (Key::Char('b'), KeyModifiers::NONE) => EditorAction::OpenGitBranchPopup,
        (Key::Char('P'), KeyModifiers::SHIFT) => EditorAction::OpenGitRemotePopup,
        (Key::Char('z'), KeyModifiers::NONE) => EditorAction::GitStatusStash,
        (Key::Char('d'), KeyModifiers::NONE) => EditorAction::GitStatusDiff,
        (Key::Char('/'), KeyModifiers::NONE) => EditorAction::GitStatusSearchLog,
        (Key::Char('x'), KeyModifiers::NONE) => EditorAction::GitStatusDropStash,
        (Key::Char('B'), KeyModifiers::SHIFT) => EditorAction::GitStatusBranchFromStash,
        _ => return None,
    };
    Some(action)
}
