use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::EditorAction;

pub(super) fn classify(
    key: KeyEvent,
    selecting: bool,
    viewport_rows: usize,
    has_selection: bool,
) -> Option<EditorAction> {
    let action = match (key.code, key.modifiers) {
        (KeyCode::Char(ch), m)
            if ch.eq_ignore_ascii_case(&'d')
                && m.contains(KeyModifiers::CONTROL)
                && m.contains(KeyModifiers::SHIFT)
                && !m.contains(KeyModifiers::ALT) =>
        {
            EditorAction::DuplicateLines
        }
        (KeyCode::Char(ch), m)
            if ch.eq_ignore_ascii_case(&'k')
                && m.contains(KeyModifiers::CONTROL)
                && m.contains(KeyModifiers::SHIFT)
                && !m.contains(KeyModifiers::ALT) =>
        {
            EditorAction::DeleteLines
        }
        (KeyCode::Up, m)
            if m.contains(KeyModifiers::ALT)
                && m.contains(KeyModifiers::SHIFT)
                && !m.contains(KeyModifiers::CONTROL) =>
        {
            EditorAction::MoveLinesUp
        }
        (KeyCode::Down, m)
            if m.contains(KeyModifiers::ALT)
                && m.contains(KeyModifiers::SHIFT)
                && !m.contains(KeyModifiers::CONTROL) =>
        {
            EditorAction::MoveLinesDown
        }
        (KeyCode::BackTab, _) => EditorAction::DedentRegion,
        (KeyCode::Char('s'), KeyModifiers::CONTROL) => EditorAction::SaveBuffer,
        (KeyCode::Char('x'), KeyModifiers::CONTROL) => EditorAction::Cut,
        (KeyCode::Char('c'), KeyModifiers::CONTROL) => EditorAction::Copy,
        (KeyCode::Char('v'), KeyModifiers::CONTROL) => EditorAction::Paste,
        (KeyCode::Char(ch), m)
            if m.contains(KeyModifiers::CONTROL)
                && m.contains(KeyModifiers::SHIFT)
                && ch.eq_ignore_ascii_case(&'z') =>
        {
            EditorAction::Redo
        }
        (KeyCode::Char('z'), KeyModifiers::CONTROL) => EditorAction::Undo,
        (KeyCode::Char('.'), m) if m.contains(KeyModifiers::ALT) => EditorAction::LspGotoDefinition,
        (KeyCode::Char('/'), m) if m.contains(KeyModifiers::ALT) => EditorAction::LspComplete,
        (KeyCode::Char('k'), m) if m.contains(KeyModifiers::ALT) => EditorAction::LspHover,
        (KeyCode::Char('n'), m)
            if m.contains(KeyModifiers::CONTROL) && m.contains(KeyModifiers::ALT) =>
        {
            EditorAction::ExpandRegion
        }
        (KeyCode::Char('n'), m) if m.contains(KeyModifiers::ALT) => EditorAction::LspDiagNext,
        (KeyCode::Char('p'), m) if m.contains(KeyModifiers::ALT) => EditorAction::LspDiagPrev,
        (KeyCode::Char(';'), m) if m.contains(KeyModifiers::ALT) => {
            EditorAction::OpenJumpCharPrompt
        }
        (KeyCode::Left, m)
            if m.contains(KeyModifiers::ALT) && !m.contains(KeyModifiers::CONTROL) =>
        {
            EditorAction::OpenMoveToCharBackwardPrompt
        }
        (KeyCode::Right, m)
            if m.contains(KeyModifiers::ALT) && !m.contains(KeyModifiers::CONTROL) =>
        {
            EditorAction::OpenMoveToCharForwardPrompt
        }
        (KeyCode::Char(' '), KeyModifiers::CONTROL) => EditorAction::PushMark,
        (KeyCode::Char('l'), m)
            if m.contains(KeyModifiers::CONTROL) && m.contains(KeyModifiers::ALT) =>
        {
            EditorAction::ClearSecondaryCursors
        }
        (KeyCode::Up, m) if m.contains(KeyModifiers::ALT) && !m.contains(KeyModifiers::CONTROL) => {
            EditorAction::AddCursorAbove
        }
        (KeyCode::Down, m)
            if m.contains(KeyModifiers::ALT) && !m.contains(KeyModifiers::CONTROL) =>
        {
            EditorAction::AddCursorBelow
        }
        (KeyCode::Left, m)
            if m.contains(KeyModifiers::CONTROL) && m.contains(KeyModifiers::ALT) =>
        {
            EditorAction::MoveWordEndLeft { selecting }
        }
        (KeyCode::Right, m)
            if m.contains(KeyModifiers::CONTROL) && m.contains(KeyModifiers::ALT) =>
        {
            EditorAction::MoveWordEndRight { selecting }
        }
        (KeyCode::Left, m) if m.contains(KeyModifiers::CONTROL) => {
            EditorAction::MoveWordLeft { selecting }
        }
        (KeyCode::Right, m) if m.contains(KeyModifiers::CONTROL) => {
            EditorAction::MoveWordRight { selecting }
        }
        (KeyCode::Left, _) => EditorAction::MoveLeft { selecting },
        (KeyCode::Right, _) => EditorAction::MoveRight { selecting },
        (KeyCode::Up, _) => EditorAction::MoveVertical {
            direction: -1,
            selecting,
        },
        (KeyCode::Down, _) => EditorAction::MoveVertical {
            direction: 1,
            selecting,
        },
        (KeyCode::PageUp, _) => EditorAction::MoveVertical {
            direction: -((viewport_rows / 2).max(1) as isize),
            selecting,
        },
        (KeyCode::PageDown, _) => EditorAction::MoveVertical {
            direction: (viewport_rows / 2).max(1) as isize,
            selecting,
        },
        (KeyCode::Char('z'), m)
            if m.contains(KeyModifiers::CONTROL) && m.contains(KeyModifiers::ALT) =>
        {
            EditorAction::ToggleCommentRegion
        }
        (KeyCode::Home, _) => EditorAction::MoveLineStart { selecting },
        (KeyCode::End, _) => EditorAction::MoveLineEnd { selecting },
        (KeyCode::Backspace, _) => EditorAction::Backspace,
        (KeyCode::Delete, _) => EditorAction::DeleteForward,
        (KeyCode::Enter, _) => EditorAction::InsertNewline,
        (KeyCode::Tab, _) if has_selection => EditorAction::IndentRegion,
        (KeyCode::Tab, _) => EditorAction::InsertChar('\t'),
        (KeyCode::Char(ch), KeyModifiers::NONE | KeyModifiers::SHIFT) => {
            if let Some(closing) = super::paired_closing_delimiter(ch) {
                EditorAction::InsertPairedDelimiter {
                    opening: ch,
                    closing,
                }
            } else {
                EditorAction::InsertChar(ch)
            }
        }
        _ => return None,
    };
    Some(action)
}
