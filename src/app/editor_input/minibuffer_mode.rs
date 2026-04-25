use crossterm::event::{KeyCode, KeyEvent};

use super::{MinibufferAction, MinibufferMode};

pub(super) fn classify(
    key: KeyEvent,
    mode: MinibufferMode,
    minibuffer_has_completions: bool,
) -> Option<MinibufferAction> {
    let action = match key.code {
        KeyCode::Esc
            if matches!(
                mode,
                MinibufferMode::ConfirmQuitSave | MinibufferMode::ConfirmQuitTerminal
            ) =>
        {
            MinibufferAction::EscQuitCancel
        }
        KeyCode::Esc
            if matches!(
                mode,
                MinibufferMode::ConfirmKillBufferSave | MinibufferMode::ConfirmKillTerminal
            ) =>
        {
            MinibufferAction::EscKillCancel
        }
        KeyCode::Esc if matches!(mode, MinibufferMode::ConfirmForceCloseBuffers) => {
            MinibufferAction::EscForceCloseCancel
        }
        KeyCode::Esc => MinibufferAction::Cancel,
        KeyCode::Enter => MinibufferAction::Accept,
        KeyCode::Backspace => MinibufferAction::Backspace,
        KeyCode::Left => MinibufferAction::MoveLeft,
        KeyCode::Right => MinibufferAction::MoveRight,
        KeyCode::Up if minibuffer_has_completions => MinibufferAction::MoveUp,
        KeyCode::Down if minibuffer_has_completions => MinibufferAction::MoveDown,
        KeyCode::Tab if minibuffer_has_completions => MinibufferAction::TabComplete,
        KeyCode::Char(' ') if matches!(mode, MinibufferMode::BufferClosePicker) => {
            MinibufferAction::ToggleBufferCloseTag
        }
        KeyCode::Char('!') if matches!(mode, MinibufferMode::BufferClosePicker) => {
            MinibufferAction::RequestForceClose
        }
        KeyCode::Char(ch) => MinibufferAction::Char(ch),
        _ => return None,
    };
    Some(action)
}
