use crate::keys::{Key, KeyModifiers, KeyPress};

use super::EditorAction;

pub(super) fn classify_universal(key: KeyPress) -> Option<EditorAction> {
    let action = match (key.code, key.modifiers) {
        (Key::Char('q'), KeyModifiers::CONTROL) => EditorAction::RequestQuit,
        (Key::Char('x'), m)
            if m.contains(KeyModifiers::ALT) && !m.contains(KeyModifiers::CONTROL) =>
        {
            EditorAction::OpenCommandPromptAltX
        }
        (Key::F(4), _) => EditorAction::OpenCommandPromptF4,
        (Key::F(6), _) => EditorAction::OpenGitStatus,
        (Key::F(7), _) => EditorAction::OpenTerminal,
        (Key::F(5), _) => EditorAction::CloseSplit,
        (Key::F(8), _) => EditorAction::OpenBufferClosePicker,
        _ => return None,
    };
    Some(action)
}

pub(super) fn classify_passthrough(key: KeyPress) -> Option<EditorAction> {
    match (key.code, key.modifiers) {
        (Key::Char(ch), m)
            if ch.eq_ignore_ascii_case(&'v')
                && m.contains(KeyModifiers::CONTROL)
                && m.contains(KeyModifiers::SHIFT) =>
        {
            Some(EditorAction::TerminalPasteClipboard)
        }
        (Key::Char(ch), m)
            if ch.eq_ignore_ascii_case(&'c')
                && m.contains(KeyModifiers::CONTROL)
                && m.contains(KeyModifiers::SHIFT) =>
        {
            Some(EditorAction::TerminalCopySelection)
        }
        (Key::Up, m)
            if m.contains(KeyModifiers::CONTROL) && m.contains(KeyModifiers::SHIFT) =>
        {
            Some(EditorAction::TerminalScrollbackEnter)
        }
        _ => None,
    }
}
