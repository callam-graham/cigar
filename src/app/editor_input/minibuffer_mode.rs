use crate::keys::{Key, KeyPress};

use super::{MinibufferAction, MinibufferMode};

pub(super) fn classify(
    key: KeyPress,
    mode: MinibufferMode,
    minibuffer_has_completions: bool,
) -> Option<MinibufferAction> {
    let action = match key.code {
        Key::Esc
            if matches!(
                mode,
                MinibufferMode::ConfirmQuitSave | MinibufferMode::ConfirmQuitTerminal
            ) =>
        {
            MinibufferAction::EscQuitCancel
        }
        Key::Esc
            if matches!(
                mode,
                MinibufferMode::ConfirmKillBufferSave | MinibufferMode::ConfirmKillTerminal
            ) =>
        {
            MinibufferAction::EscKillCancel
        }
        Key::Esc if matches!(mode, MinibufferMode::ConfirmForceCloseBuffers) => {
            MinibufferAction::EscForceCloseCancel
        }
        Key::Esc => MinibufferAction::Cancel,
        Key::Enter => MinibufferAction::Accept,
        Key::Backspace => MinibufferAction::Backspace,
        Key::Left if key.modifiers.ctrl => MinibufferAction::MoveWordLeft,
        Key::Right if key.modifiers.ctrl => MinibufferAction::MoveWordRight,
        Key::Left => MinibufferAction::MoveLeft,
        Key::Right => MinibufferAction::MoveRight,
        Key::Home => MinibufferAction::MoveHome,
        Key::End => MinibufferAction::MoveEnd,
        Key::Up if minibuffer_has_completions => MinibufferAction::MoveUp,
        Key::Down if minibuffer_has_completions => MinibufferAction::MoveDown,
        Key::Tab if minibuffer_has_completions => MinibufferAction::TabComplete,
        Key::Char(' ') if matches!(mode, MinibufferMode::BufferClosePicker) => {
            MinibufferAction::ToggleBufferCloseTag
        }
        Key::Char('!') if matches!(mode, MinibufferMode::BufferClosePicker) => {
            MinibufferAction::RequestForceClose
        }
        Key::Char(ch) => MinibufferAction::Char(ch),
        _ => return None,
    };
    Some(action)
}
