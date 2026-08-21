use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::EditorAction;

pub(super) fn classify(key: KeyEvent) -> Option<EditorAction> {
    let action = match (key.code, key.modifiers) {
        (KeyCode::Char('q'), KeyModifiers::CONTROL) => EditorAction::RequestQuit,
        (KeyCode::Char('\''), m)
            if m.contains(KeyModifiers::CONTROL) && m.contains(KeyModifiers::ALT) =>
        {
            EditorAction::OpenJumpLinePrompt
        }
        (KeyCode::F(1), _) => EditorAction::OpenKeybindings,
        (KeyCode::F(2), _) => EditorAction::OpenJumpCharPrompt,
        (KeyCode::F(3), _) => EditorAction::CenterCursor,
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
        (KeyCode::Char('f'), KeyModifiers::CONTROL) => EditorAction::OpenGotoLinePrompt,
        (KeyCode::Char('d'), m)
            if m.contains(KeyModifiers::CONTROL)
                && m.contains(KeyModifiers::ALT)
                && !m.contains(KeyModifiers::SHIFT) =>
        {
            EditorAction::OpenMarkPicker
        }
        (KeyCode::Char(ch), m)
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
