//! Composition is frontend state; only a committed string reaches editor history.
use cigar_core::{App, app::Focus, frontend::FrontendCommand};
use iced::advanced::input_method::{Event, Preedit};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Origin {
    buffer: usize,
    revision: u64,
    cursor: usize,
    secondary: Vec<usize>,
    selections: Vec<(usize, usize)>,
}

impl Origin {
    fn current(app: &App) -> Option<Self> {
        let buffer = app.editor.current();
        (matches!(app.focus, Focus::Editor) && buffer.is_text_mode()).then(|| Self {
            buffer: buffer.id,
            revision: buffer.text_revision,
            cursor: buffer.cursor,
            secondary: buffer.secondary_cursors().to_vec(),
            selections: buffer.selection_ranges(),
        })
    }
}

#[derive(Default)]
pub struct Composition {
    pub preedit: Option<Preedit>,
    pub reset: u64,
    origin: Option<Origin>,
    opened: bool,
    armed: bool,
    blocked: bool,
}

impl Composition {
    pub fn composing(&self) -> bool {
        self.preedit
            .as_ref()
            .is_some_and(|preedit| !preedit.content.is_empty())
    }

    pub fn cancel(&mut self) {
        self.preedit = None;
        self.origin = None;
        self.armed = false;
        self.blocked = true;
        self.reset = self.reset.wrapping_add(1);
    }

    pub fn validate(&mut self, app: &App) {
        if self
            .origin
            .as_ref()
            .is_some_and(|origin| Some(origin) != Origin::current(app).as_ref())
        {
            self.cancel();
        }
    }

    pub fn event(&mut self, event: Event, app: &App, size: f32) -> Option<FrontendCommand> {
        self.validate(app);
        let current = Origin::current(app);
        match event {
            Event::Opened if current.is_some() => {
                self.opened = true;
                self.blocked = false;
                self.armed = true;
            }
            Event::Closed => {
                self.preedit = None;
                self.origin = None;
                self.opened = false;
                self.armed = false;
            }
            Event::Preedit(content, selection)
                if self.opened && !self.blocked && current.is_some() =>
            {
                // An empty preedit precedes commit; retain the origin until then.
                if self.origin.is_none() {
                    self.origin = current;
                }
                self.armed = true;
                let boundary = |offset: usize| {
                    let mut offset = offset.min(content.len());
                    while !content.is_char_boundary(offset) {
                        offset -= 1;
                    }
                    offset
                };
                let selection = selection.map(|range| {
                    let start = boundary(range.start);
                    start..boundary(range.end).max(start)
                });
                self.preedit = Some(Preedit {
                    content,
                    selection,
                    text_size: Some(size.into()),
                });
            }
            Event::Commit(text)
                if self.opened && !self.blocked && self.armed && current.is_some() =>
            {
                self.preedit = None;
                self.origin = None;
                self.armed = false;
                if !text.is_empty() {
                    return Some(FrontendCommand::InsertText(text));
                }
            }
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cigar_core::frontend::FrontendController;

    #[test]
    fn preedit_is_ephemeral_and_commit_replaces_selection_in_one_undo() {
        let mut app = App::new().unwrap();
        app.editor.current_mut().replace_text("old text", false);
        app.editor.current_mut().place_cursor(0, false);
        app.editor.current_mut().place_cursor(3, true);
        let revision = app.editor.current().text_revision;
        let mut ime = Composition::default();
        ime.event(Event::Opened, &app, 16.0);
        ime.event(Event::Preedit("にほ".into(), Some(0..6)), &app, 16.0);
        assert!(ime.composing());
        assert_eq!(app.editor.current().text_revision, revision);
        assert_eq!(app.editor.current().text.to_string(), "old text");
        ime.event(Event::Preedit(String::new(), None), &app, 16.0);
        let command = ime.event(Event::Commit("日本".into()), &app, 16.0).unwrap();
        app.dispatch(command);
        assert_eq!(app.editor.current().text.to_string(), "日本 text");
        assert!(
            ime.event(Event::Commit("日本".into()), &app, 16.0)
                .is_none()
        );
        app.dispatch(FrontendCommand::Undo);
        assert_eq!(app.editor.current().text.to_string(), "old text");
        assert_eq!(app.editor.current().primary_selection_range(), Some((0, 3)));
    }

    #[test]
    fn cancellation_stale_origins_and_invalid_byte_ranges_are_safe() {
        let mut app = App::new().unwrap();
        let mut ime = Composition::default();
        ime.event(Event::Opened, &app, 16.0);
        ime.event(Event::Preedit("é🦀".into(), Some(1..100)), &app, 16.0);
        assert_eq!(ime.preedit.as_ref().unwrap().selection, Some(0..6));
        app.editor.current_mut().move_right(false);
        assert!(ime.event(Event::Commit("x".into()), &app, 16.0).is_none());
        assert!(ime.preedit.is_none());
        ime.event(Event::Closed, &app, 16.0);
        ime.event(Event::Opened, &app, 16.0);
        ime.event(Event::Preedit("候補".into(), None), &app, 16.0);
        ime.cancel();
        assert!(
            ime.event(Event::Commit("候補".into()), &app, 16.0)
                .is_none()
        );
        assert!(
            ime.event(Event::Preedit("late".into(), None), &app, 16.0)
                .is_none()
        );
        assert!(ime.preedit.is_none());
        ime.event(Event::Closed, &app, 16.0);
        ime.event(Event::Opened, &app, 16.0);
        assert!(
            ime.event(Event::Commit("fresh".into()), &app, 16.0)
                .is_some()
        );
    }
}
