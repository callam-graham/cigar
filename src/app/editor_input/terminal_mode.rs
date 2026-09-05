use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::EditorAction;

pub(super) fn classify_universal(key: KeyEvent) -> Option<EditorAction> {
    let action = match (key.code, key.modifiers) {
        (KeyCode::Char('q'), KeyModifiers::CONTROL) => EditorAction::RequestQuit,
        (KeyCode::Char('x'), m)
            if m.contains(KeyModifiers::ALT) && !m.contains(KeyModifiers::CONTROL) =>
        {
            EditorAction::OpenCommandPromptAltX
        }
        (KeyCode::F(4), _) => EditorAction::OpenCommandPromptF4,
        (KeyCode::F(6), _) => EditorAction::OpenGitStatus,
        (KeyCode::F(7), _) => EditorAction::OpenTerminal,
        (KeyCode::F(5), _) => EditorAction::CloseSplit,
        (KeyCode::F(8), _) => EditorAction::OpenBufferClosePicker,
        _ => return None,
    };
    Some(action)
}

pub(super) fn classify_passthrough(key: KeyEvent) -> Option<EditorAction> {
    match (key.code, key.modifiers) {
        (KeyCode::Char(ch), m)
            if ch.eq_ignore_ascii_case(&'v')
                && m.contains(KeyModifiers::CONTROL)
                && m.contains(KeyModifiers::SHIFT) =>
        {
            Some(EditorAction::TerminalPasteClipboard)
        }
        (KeyCode::Char(ch), m)
            if ch.eq_ignore_ascii_case(&'c')
                && m.contains(KeyModifiers::CONTROL)
                && m.contains(KeyModifiers::SHIFT) =>
        {
            Some(EditorAction::TerminalCopySelection)
        }
        (KeyCode::Up, m)
            if m.contains(KeyModifiers::CONTROL) && m.contains(KeyModifiers::SHIFT) =>
        {
            Some(EditorAction::TerminalScrollbackEnter)
        }
        _ => None,
    }
}
