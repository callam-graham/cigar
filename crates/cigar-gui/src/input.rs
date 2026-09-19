use cigar_core::{
    frontend::FrontendCommand,
    keys::{Key, KeyModifiers, KeyPress},
};

pub fn commands(event: iced::Event) -> Vec<FrontendCommand> {
    let iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
        key,
        modifiers,
        text,
        ..
    }) = event
    else {
        return vec![];
    };
    let modifiers = KeyModifiers {
        shift: modifiers.shift(),
        ctrl: modifiers.control(),
        alt: modifiers.alt(),
        super_: modifiers.logo(),
    };
    use iced::keyboard::{Key as IcedKey, key::Named};
    let key = match key {
        IcedKey::Named(named) => match named {
            Named::Enter => Key::Enter,
            Named::Escape => Key::Esc,
            Named::Backspace => Key::Backspace,
            Named::Delete => Key::Delete,
            Named::Tab => {
                if modifiers.shift {
                    Key::BackTab
                } else {
                    Key::Tab
                }
            }
            Named::ArrowLeft => Key::Left,
            Named::ArrowRight => Key::Right,
            Named::ArrowUp => Key::Up,
            Named::ArrowDown => Key::Down,
            Named::Home => Key::Home,
            Named::End => Key::End,
            Named::PageUp => Key::PageUp,
            Named::PageDown => Key::PageDown,
            Named::Space => Key::Char(' '),
            Named::F4 => Key::F(4),
            _ => return vec![],
        },
        IcedKey::Character(value) => {
            if !modifiers.ctrl && !modifiers.alt && !modifiers.super_ {
                return text
                    .as_deref()
                    .unwrap_or(&value)
                    .chars()
                    .filter(|ch| !ch.is_control())
                    .map(|ch| FrontendCommand::Key(KeyPress::new(Key::Char(ch), modifiers)))
                    .collect();
            }
            let Some(ch) = value.chars().next() else {
                return vec![];
            };
            Key::Char(ch)
        }
        _ => return vec![],
    };
    vec![FrontendCommand::Key(KeyPress::new(key, modifiers))]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(
        key: iced::keyboard::Key,
        text: &str,
        modifiers: iced::keyboard::Modifiers,
    ) -> iced::Event {
        iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
            modified_key: key.clone(),
            key,
            physical_key: iced::keyboard::key::Physical::Unidentified(
                iced::keyboard::key::NativeCode::Unidentified,
            ),
            location: iced::keyboard::Location::Standard,
            modifiers,
            text: Some(text.into()),
            repeat: false,
        })
    }

    #[test]
    fn shortcut_text_is_not_inserted_a_second_time() {
        let commands = commands(press(
            iced::keyboard::Key::Character("s".into()),
            "s",
            iced::keyboard::Modifiers::CTRL,
        ));
        assert_eq!(
            commands,
            vec![FrontendCommand::Key(KeyPress::new(
                Key::Char('s'),
                KeyModifiers::CONTROL
            ))]
        );
    }

    #[test]
    fn committed_character_text_is_used_once() {
        let commands = commands(press(
            iced::keyboard::Key::Character("e".into()),
            "é",
            iced::keyboard::Modifiers::empty(),
        ));
        assert_eq!(
            commands,
            vec![FrontendCommand::Key(KeyPress::new(
                Key::Char('é'),
                KeyModifiers::NONE
            ))]
        );
    }
}
