use crate::keys::{Key, KeyModifiers, KeyPress};

use super::EditorAction;

pub(super) fn classify(
    key: KeyPress,
    selecting: bool,
    viewport_rows: usize,
    has_selection: bool,
) -> Option<EditorAction> {
    let action = match (key.code, key.modifiers) {
        (Key::Char(ch), m)
            if ch.eq_ignore_ascii_case(&'d')
                && m.contains(KeyModifiers::CONTROL)
                && m.contains(KeyModifiers::SHIFT)
                && !m.contains(KeyModifiers::ALT) =>
        {
            EditorAction::DuplicateLines
        }
        (Key::Char(ch), m)
            if ch.eq_ignore_ascii_case(&'k')
                && m.contains(KeyModifiers::CONTROL)
                && m.contains(KeyModifiers::SHIFT)
                && !m.contains(KeyModifiers::ALT) =>
        {
            EditorAction::DeleteLines
        }
        (Key::Up, m)
            if m.contains(KeyModifiers::ALT)
                && m.contains(KeyModifiers::SHIFT)
                && !m.contains(KeyModifiers::CONTROL) =>
        {
            EditorAction::MoveLinesUp
        }
        (Key::Down, m)
            if m.contains(KeyModifiers::ALT)
                && m.contains(KeyModifiers::SHIFT)
                && !m.contains(KeyModifiers::CONTROL) =>
        {
            EditorAction::MoveLinesDown
        }
        (Key::BackTab, _) => EditorAction::DedentRegion,
        (Key::Char('s'), KeyModifiers::CONTROL) => EditorAction::SaveBuffer,
        (Key::Char('x'), KeyModifiers::CONTROL) => EditorAction::Cut,
        (Key::Char('c'), KeyModifiers::CONTROL) => EditorAction::Copy,
        (Key::Char('v'), KeyModifiers::CONTROL) => EditorAction::Paste,
        (Key::Char(ch), m)
            if m.contains(KeyModifiers::CONTROL)
                && m.contains(KeyModifiers::SHIFT)
                && ch.eq_ignore_ascii_case(&'z') =>
        {
            EditorAction::Redo
        }
        (Key::Char('z'), KeyModifiers::CONTROL) => EditorAction::Undo,
        (Key::Char('.'), m) if m.contains(KeyModifiers::ALT) => EditorAction::LspGotoDefinition,
        (Key::Char('/'), m) if m.contains(KeyModifiers::ALT) => EditorAction::LspComplete,
        (Key::Char('k'), m) if m.contains(KeyModifiers::ALT) => EditorAction::LspHover,
        (Key::Char('n'), m)
            if m.contains(KeyModifiers::CONTROL) && m.contains(KeyModifiers::ALT) =>
        {
            EditorAction::ExpandRegion
        }
        (Key::Char('n'), m) if m.contains(KeyModifiers::ALT) => EditorAction::LspDiagNext,
        (Key::Char('p'), m) if m.contains(KeyModifiers::ALT) => EditorAction::LspDiagPrev,
        (Key::Char(';'), m) if m.contains(KeyModifiers::ALT) => {
            EditorAction::OpenJumpCharPrompt
        }
        (Key::Left, m)
            if m.contains(KeyModifiers::ALT) && !m.contains(KeyModifiers::CONTROL) =>
        {
            EditorAction::OpenMoveToCharBackwardPrompt
        }
        (Key::Right, m)
            if m.contains(KeyModifiers::ALT) && !m.contains(KeyModifiers::CONTROL) =>
        {
            EditorAction::OpenMoveToCharForwardPrompt
        }
        (Key::Char(' '), KeyModifiers::CONTROL) => EditorAction::PushMark,
        (Key::Char('l'), m)
            if m.contains(KeyModifiers::CONTROL) && m.contains(KeyModifiers::ALT) =>
        {
            EditorAction::ClearSecondaryCursors
        }
        (Key::Up, m) if m.contains(KeyModifiers::ALT) && !m.contains(KeyModifiers::CONTROL) => {
            EditorAction::AddCursorAbove
        }
        (Key::Down, m)
            if m.contains(KeyModifiers::ALT) && !m.contains(KeyModifiers::CONTROL) =>
        {
            EditorAction::AddCursorBelow
        }
        (Key::Left, m)
            if m.contains(KeyModifiers::CONTROL) && m.contains(KeyModifiers::ALT) =>
        {
            EditorAction::MoveWordEndLeft { selecting }
        }
        (Key::Right, m)
            if m.contains(KeyModifiers::CONTROL) && m.contains(KeyModifiers::ALT) =>
        {
            EditorAction::MoveWordEndRight { selecting }
        }
        (Key::Left, m) if m.contains(KeyModifiers::CONTROL) => {
            EditorAction::MoveWordLeft { selecting }
        }
        (Key::Right, m) if m.contains(KeyModifiers::CONTROL) => {
            EditorAction::MoveWordRight { selecting }
        }
        (Key::Left, _) => EditorAction::MoveLeft { selecting },
        (Key::Right, _) => EditorAction::MoveRight { selecting },
        (Key::Up, _) => EditorAction::MoveVertical {
            direction: -1,
            selecting,
        },
        (Key::Down, _) => EditorAction::MoveVertical {
            direction: 1,
            selecting,
        },
        (Key::PageUp, _) => EditorAction::MoveVertical {
            direction: -((viewport_rows / 2).max(1) as isize),
            selecting,
        },
        (Key::PageDown, _) => EditorAction::MoveVertical {
            direction: (viewport_rows / 2).max(1) as isize,
            selecting,
        },
        (Key::Char('z'), m)
            if m.contains(KeyModifiers::CONTROL) && m.contains(KeyModifiers::ALT) =>
        {
            EditorAction::ToggleCommentRegion
        }
        (Key::Home, _) => EditorAction::MoveLineStart { selecting },
        (Key::End, _) => EditorAction::MoveLineEnd { selecting },
        (Key::Backspace, _) => EditorAction::Backspace,
        (Key::Delete, _) => EditorAction::DeleteForward,
        (Key::Enter, _) => EditorAction::InsertNewline,
        (Key::Tab, _) if has_selection => EditorAction::IndentRegion,
        (Key::Tab, _) => EditorAction::InsertChar('\t'),
        (Key::Char(ch), KeyModifiers::NONE | KeyModifiers::SHIFT) => {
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
