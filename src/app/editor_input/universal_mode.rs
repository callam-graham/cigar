use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::EditorAction;

pub(super) fn classify(key: KeyEvent) -> Option<EditorAction> {
    let action = match (key.code, key.modifiers) {
        (KeyCode::Char('q'), KeyModifiers::CONTROL) => EditorAction::RequestQuit,
        (KeyCode::F(1), _) => EditorAction::OpenJumpLinePrompt,
        (KeyCode::F(2), _) => EditorAction::OpenJumpCharPrompt,
        (KeyCode::F(3), _) => EditorAction::CenterCursor,
        (KeyCode::Char('x'), m)
            if m.contains(KeyModifiers::ALT) && !m.contains(KeyModifiers::CONTROL) =>
        {
            EditorAction::OpenCommandPromptAltX
        }
        (KeyCode::F(4), _) => EditorAction::OpenCommandPromptF4,
        (KeyCode::F(5), _) => EditorAction::CloseSplit,
        (KeyCode::F(8), _) => EditorAction::OpenBufferClosePicker,
        (KeyCode::Char('f'), KeyModifiers::CONTROL) => EditorAction::OpenGotoLinePrompt,
        (KeyCode::Char('d'), m)
            if m.contains(KeyModifiers::CONTROL) && m.contains(KeyModifiers::ALT) =>
        {
            EditorAction::OpenDired
        }
        (KeyCode::Char('m'), m)
            if m.contains(KeyModifiers::CONTROL) && m.contains(KeyModifiers::ALT) =>
        {
            EditorAction::OpenMarkPicker
        }
        _ => return None,
    };
    Some(action)
}
