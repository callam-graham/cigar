use super::*;
use crate::app::keybindings::manual_rows;
use crate::editor::{KEYBINDINGS_BUFFER_NAME, KeybindingsRow};

fn open_manual() -> App {
    let mut app = App::new().expect("app");
    app.handle_key(key(KeyCode::F(1), KeyModifiers::NONE));
    app
}

fn section_lines(app: &App) -> Vec<usize> {
    app.current_keybindings_state()
        .expect("keybindings state")
        .section_lines
}

#[test]
fn f1_opens_the_keybindings_manual() {
    let app = open_manual();

    assert_eq!(app.editor.current().name, KEYBINDINGS_BUFFER_NAME);
    assert!(app.editor.current().is_keybindings_mode());
    assert!(!app.editor.current().dirty);
    assert!(app.editor.current().path.is_none());
}

#[test]
fn manual_command_opens_the_same_buffer_as_f1() {
    let mut app = App::new().expect("app");
    app.open_keybindings_command();

    assert!(app.editor.current().is_keybindings_mode());
}

#[test]
fn manual_lists_bindings_for_every_major_mode() {
    let app = open_manual();
    let text = app.editor.current().text.to_string();

    for needle in [
        "Universal (every major mode)",
        "Dired Mode",
        "Agenda Mode",
        "Git Status Mode",
        "Git Diff Mode",
        "Terminal Mode",
        "Minibuffer",
        "Ctrl+Alt+C",
        "M-x keybindings",
    ] {
        assert!(text.contains(needle), "manual is missing {needle:?}");
    }
}

#[test]
fn manual_rows_line_up_with_buffer_lines() {
    let app = open_manual();
    let rows = manual_rows();

    assert_eq!(app.editor.current().line_count(), rows.len());
}

#[test]
fn reopening_reuses_the_single_manual_buffer() {
    let mut app = open_manual();
    let first_id = app.editor.current().id;
    let buffer_count = app.editor.buffers.len();

    app.handle_key(key(KeyCode::Char('q'), KeyModifiers::NONE));
    app.handle_key(key(KeyCode::F(1), KeyModifiers::NONE));
    // A second open while the manual is already showing must not stack buffers.
    app.handle_key(key(KeyCode::F(1), KeyModifiers::NONE));

    assert!(app.editor.current().is_keybindings_mode());
    assert_eq!(app.editor.buffers.len(), buffer_count);
    assert_ne!(app.editor.current().id, first_id);
    assert_eq!(
        app.editor
            .buffers
            .iter()
            .filter(|buffer| buffer.is_keybindings_mode())
            .count(),
        1
    );
}

#[test]
fn manual_is_read_only() {
    let mut app = open_manual();
    let before = app.editor.current().text.to_string();

    app.handle_key(key(KeyCode::Char('x'), KeyModifiers::NONE));
    app.handle_key(key(KeyCode::Enter, KeyModifiers::NONE));
    app.handle_key(key(KeyCode::Backspace, KeyModifiers::NONE));
    app.handle_key(key(KeyCode::Delete, KeyModifiers::NONE));
    app.handle_key(key(KeyCode::Tab, KeyModifiers::NONE));

    assert_eq!(app.editor.current().text.to_string(), before);
    assert!(!app.editor.current().dirty);
}

#[test]
fn n_and_p_jump_between_sections() {
    let mut app = open_manual();
    let sections = section_lines(&app);
    assert!(sections.len() > 2);

    app.handle_key(key(KeyCode::Char('n'), KeyModifiers::NONE));
    assert_eq!(app.editor.current().line_col().0, sections[0]);

    app.handle_key(key(KeyCode::Char('n'), KeyModifiers::NONE));
    assert_eq!(app.editor.current().line_col().0, sections[1]);

    app.handle_key(key(KeyCode::Char('p'), KeyModifiers::NONE));
    assert_eq!(app.editor.current().line_col().0, sections[0]);
}

#[test]
fn section_jump_wraps_at_both_ends() {
    let mut app = open_manual();
    let sections = section_lines(&app);

    app.handle_key(key(KeyCode::Char('p'), KeyModifiers::NONE));
    assert_eq!(
        app.editor.current().line_col().0,
        *sections.last().expect("a section")
    );

    app.handle_key(key(KeyCode::Char('n'), KeyModifiers::NONE));
    assert_eq!(app.editor.current().line_col().0, sections[0]);
}

#[test]
fn arrow_keys_move_through_the_manual() {
    let mut app = open_manual();

    app.handle_key(key(KeyCode::Down, KeyModifiers::NONE));
    app.handle_key(key(KeyCode::Down, KeyModifiers::NONE));
    assert_eq!(app.editor.current().line_col().0, 2);

    app.handle_key(key(KeyCode::Up, KeyModifiers::NONE));
    assert_eq!(app.editor.current().line_col().0, 1);
}

#[test]
fn q_closes_the_manual_and_returns_to_the_previous_buffer() {
    let mut app = App::new().expect("app");
    let origin_id = app.editor.current().id;
    app.handle_key(key(KeyCode::F(1), KeyModifiers::NONE));

    app.handle_key(key(KeyCode::Char('q'), KeyModifiers::NONE));

    assert_eq!(app.editor.current().id, origin_id);
    assert!(
        !app.editor
            .buffers
            .iter()
            .any(|buffer| buffer.is_keybindings_mode())
    );
}

#[test]
fn question_mark_opens_the_mode_help_popup() {
    let mut app = open_manual();

    app.handle_key(key(KeyCode::Char('?'), KeyModifiers::NONE));

    assert!(app.is_leader_popup_visible());
    assert_eq!(app.leader_popup_title(), "Keybindings Manual");
    assert!(
        app.leader_popup_entries()
            .iter()
            .any(|entry| entry.contains("next / previous section"))
    );
}

#[test]
fn universal_bindings_still_work_inside_the_manual() {
    let mut app = open_manual();

    app.handle_key(key(KeyCode::F(4), KeyModifiers::NONE));

    assert!(matches!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::Command)
    ));
}

#[test]
fn every_section_heading_has_at_least_one_entry() {
    let rows = manual_rows();
    let mut current: Option<String> = None;
    let mut entries = 0usize;
    for row in &rows {
        match row {
            KeybindingsRow::Section(title) => {
                if let Some(previous) = current.replace(title.clone()) {
                    assert!(entries > 0, "section {previous:?} has no entries");
                }
                entries = 0;
            }
            KeybindingsRow::Entry { .. } => entries += 1,
            _ => {}
        }
    }
    assert!(
        entries > 0,
        "section {:?} has no entries",
        current.expect("at least one section")
    );
}
