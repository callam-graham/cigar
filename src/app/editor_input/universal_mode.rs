use crate::keys::{Key, KeyModifiers, KeyPress};

use super::EditorAction;

pub(super) fn classify(key: KeyPress) -> Option<EditorAction> {
    let action = match (key.code, key.modifiers) {
        (Key::Char('q'), KeyModifiers::CONTROL) => EditorAction::RequestQuit,
        (Key::Char('\''), m)
            if m.contains(KeyModifiers::CONTROL) && m.contains(KeyModifiers::ALT) =>
        {
            EditorAction::OpenJumpLinePrompt
        }
        (Key::F(1), _) => EditorAction::OpenKeybindings,
        (Key::F(2), _) => EditorAction::OpenJumpCharPrompt,
        (Key::F(3), _) => EditorAction::CenterCursor,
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
        (Key::Char('f'), KeyModifiers::CONTROL) => EditorAction::OpenGotoLinePrompt,
        (Key::Char('d'), m)
            if m.contains(KeyModifiers::CONTROL)
                && m.contains(KeyModifiers::ALT)
                && !m.contains(KeyModifiers::SHIFT) =>
        {
            EditorAction::OpenMarkPicker
        }
        (Key::Char(ch), m)
            if ch.eq_ignore_ascii_case(&'d')
                && m.contains(KeyModifiers::CONTROL)
                && m.contains(KeyModifiers::ALT)
                && m.contains(KeyModifiers::SHIFT) =>
        {
            EditorAction::OpenDired
        }
        _ => return None,
    };
    Some(action)
}
