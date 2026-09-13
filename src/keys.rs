//! Frontend-neutral keyboard input.
//!
//! Mirrors the shape of `crossterm::event::KeyEvent` (matching field/variant
//! names where practical) so mode-dispatch code in `app` can classify
//! keystrokes without depending on a terminal-input crate. A frontend
//! converts its own key events into a [`KeyPress`] once, at the boundary.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Enter,
    Esc,
    Backspace,
    Tab,
    BackTab,
    Delete,
    Insert,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    F(u8),
    /// Any key this type does not model individually (media keys, caps
    /// lock, and other rarely-handled codes).
    Other,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyModifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub super_: bool,
}

impl KeyModifiers {
    pub const NONE: Self = Self {
        shift: false,
        ctrl: false,
        alt: false,
        super_: false,
    };
    pub const SHIFT: Self = Self {
        shift: true,
        ctrl: false,
        alt: false,
        super_: false,
    };
    pub const CONTROL: Self = Self {
        shift: false,
        ctrl: true,
        alt: false,
        super_: false,
    };
    pub const ALT: Self = Self {
        shift: false,
        ctrl: false,
        alt: true,
        super_: false,
    };
    pub const SUPER: Self = Self {
        shift: false,
        ctrl: false,
        alt: false,
        super_: true,
    };

    /// Whether every flag set in `other` is also set here, mirroring
    /// `crossterm::event::KeyModifiers::contains`.
    pub fn contains(&self, other: Self) -> bool {
        (!other.shift || self.shift)
            && (!other.ctrl || self.ctrl)
            && (!other.alt || self.alt)
            && (!other.super_ || self.super_)
    }
}

impl std::ops::BitOr for KeyModifiers {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self {
        Self {
            shift: self.shift || rhs.shift,
            ctrl: self.ctrl || rhs.ctrl,
            alt: self.alt || rhs.alt,
            super_: self.super_ || rhs.super_,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyEventKind {
    Press,
    Repeat,
    Release,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyPress {
    pub code: Key,
    pub modifiers: KeyModifiers,
    pub kind: KeyEventKind,
}

impl KeyPress {
    #[cfg(test)]
    pub fn new(code: Key, modifiers: KeyModifiers) -> Self {
        Self {
            code,
            modifiers,
            kind: KeyEventKind::Press,
        }
    }

    #[cfg(test)]
    pub fn new_with_kind(code: Key, modifiers: KeyModifiers, kind: KeyEventKind) -> Self {
        Self {
            code,
            modifiers,
            kind,
        }
    }
}
