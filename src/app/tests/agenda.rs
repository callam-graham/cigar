use super::*;
use crate::app::agenda::agenda_file_path;
use crate::editor::MajorMode;

static HOME_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn lock_agenda_env() -> std::sync::MutexGuard<'static, ()> {
    HOME_LOCK.lock().unwrap_or_else(|err| err.into_inner())
}

struct EnvGuard {
    key: &'static str,
    previous: Option<std::ffi::OsString>,
}

impl EnvGuard {
    fn set(key: &'static str, value: &Path) -> Self {
        let previous = std::env::var_os(key);
        unsafe {
            std::env::set_var(key, value);
        }
        Self { key, previous }
    }

    fn remove(key: &'static str) -> Self {
        let previous = std::env::var_os(key);
        unsafe {
            std::env::remove_var(key);
        }
        Self { key, previous }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        unsafe {
            if let Some(value) = &self.previous {
                std::env::set_var(self.key, value);
            } else {
                std::env::remove_var(self.key);
            }
        }
    }
}

fn set_agenda_path(path: &Path) -> EnvGuard {
    EnvGuard::set("CIGAR_AGENDA_PATH", path)
}

fn set_notes_dir(path: &Path) -> EnvGuard {
    EnvGuard::set("CIGAR_NOTES_DIR", path)
}

fn agenda_path_for(home: &Path) -> PathBuf {
    home.join("Notes").join("agenda.md")
}

fn configure_categories(app: &mut App, dir: &Path, categories: &str) {
    let config = dir.join("keybindings");
    fs::write(&config, format!("agenda-categories = {categories}\n")).unwrap();
    app.keybindings_config_path = Some(config);
    app.reload_user_config();
}

// Existing task-action tests use the global view so fixed due dates remain visible.
fn open_global_agenda(app: &mut App) {
    app.open_agenda_command();
    if matches!(
        app.current_agenda_state().unwrap().view,
        crate::editor::AgendaView::Weekly { .. }
    ) {
        app.handle_key(key(Key::Char('v'), KeyModifiers::NONE));
    }
}

fn selected_agenda_task(app: &App) -> &crate::editor::AgendaTask {
    let row = app.editor.current().line_col().0;
    let crate::editor::AgendaRow::Task(task) = &app.current_agenda_state().unwrap().rows[row] else {
        panic!("expected selected task");
    };
    task
}

#[test]
fn leader_a_can_create_and_open_agenda_buffer() {
    let _lock = lock_agenda_env();
    let home = unique_tmp_dir();
    let _guard = set_agenda_path(&agenda_path_for(&home));

    let mut app = App::new().expect("app");
    app.handle_key(key(
        Key::Char('c'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    app.handle_key(key(Key::Char('a'), KeyModifiers::NONE));

    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmCreateAgenda)
    );

    app.handle_key(key(Key::Char('y'), KeyModifiers::NONE));

    let agenda_path = agenda_path_for(&home);
    assert!(agenda_path.exists());
    assert!(matches!(
        app.editor.current().major_mode,
        MajorMode::Agenda(_)
    ));
    assert_eq!(app.current_agenda_state().unwrap().rows.len(), 7);

    let _ = fs::remove_dir_all(home);
}

#[test]
fn agenda_capture_writes_markdown_task_with_selection_link() {
    let _lock = lock_agenda_env();
    let home = unique_tmp_dir();
    let _guard = set_agenda_path(&agenda_path_for(&home));
    let agenda_path = agenda_path_for(&home);
    fs::create_dir_all(agenda_path.parent().expect("agenda parent")).expect("mkdir notes");
    fs::write(&agenda_path, "").expect("write agenda");

    let source = home.join("project.md");
    fs::write(&source, "alpha\nbeta\n").expect("write source");

    let mut app = App::new().expect("app");
    configure_categories(&mut app, &home, "General, Home");
    app.editor.current_mut().path = Some(source.clone());
    app.editor.current_mut().text = Rope::from_str("alpha\nbeta\n");
    app.editor.current_mut().set_primary_selection(0, 5);

    app.capture_agenda_command();
    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::AgendaCaptureDescription)
    );

    app.minibuffer.input = "Buy milk".to_string();
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    assert_eq!(
        app.focus,
        Focus::Calendar(MinibufferMode::AgendaCaptureDueDate)
    );
    app.handle_key(key(Key::Right, KeyModifiers::NONE));
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    app.minibuffer.input = "Home".to_string();
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    app.minibuffer.input = "high".to_string();
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));

    let agenda = fs::read_to_string(&agenda_path).expect("read agenda");
    assert!(agenda.contains("- [ ] Buy milk"));
    let expected_due = crate::app::agenda::format_agenda_date(
        crate::app::agenda::current_local_date() + time::Duration::days(1),
    );
    assert!(agenda.contains(&format!("due:{expected_due}")));
    assert!(agenda.contains("category:Home"));
    assert!(agenda.contains("priority:high"));
    assert!(agenda.contains(&format!("link:{}#L1", source.display())));
    assert_eq!(app.focus, Focus::Editor);

    let _ = fs::remove_dir_all(home);
}

#[test]
fn agenda_capture_category_can_be_left_blank() {
    let _lock = lock_agenda_env();
    let home = unique_tmp_dir();
    let _guard = set_agenda_path(&agenda_path_for(&home));
    let agenda_path = agenda_path_for(&home);
    fs::create_dir_all(agenda_path.parent().expect("agenda parent")).expect("mkdir notes");
    fs::write(&agenda_path, "").expect("write agenda");

    let mut app = App::new().expect("app");
    app.capture_agenda_command();

    app.minibuffer.input = "Review draft".to_string();
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    app.minibuffer.input.clear();
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    app.minibuffer.input = "neutral".to_string();
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));

    let agenda = fs::read_to_string(&agenda_path).expect("read agenda");
    assert!(agenda.contains("category:-"));

    let _ = fs::remove_dir_all(home);
}

#[test]
fn agenda_a_adds_standalone_task_and_saves_navigated_category_and_priority() {
    let _lock = lock_agenda_env();
    let home = unique_tmp_dir();
    let path = agenda_path_for(&home);
    let _guard = set_agenda_path(&path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "").unwrap();
    let mut app = App::new().unwrap();
    open_global_agenda(&mut app);
    app.handle_key(key(Key::Char('a'), KeyModifiers::NONE));
    for ch in "Standalone task".chars() {
        app.handle_key(key(Key::Char(ch), KeyModifiers::NONE));
    }
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    app.handle_key(key(Key::Backspace, KeyModifiers::NONE)); // no due date
    app.handle_key(key(Key::Down, KeyModifiers::NONE));
    let expected_category = app.minibuffer.candidates[app.minibuffer.selected]
        .label
        .clone();
    assert!(app.minibuffer.input.is_empty());
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    for _ in 0.."neutral".len() {
        app.handle_key(key(Key::Backspace, KeyModifiers::NONE));
    }
    app.handle_key(key(Key::Down, KeyModifiers::NONE));
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    let saved = fs::read_to_string(&path).unwrap();
    let tasks = crate::app::agenda::parse_agenda_tasks(&saved);
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].description, "Standalone task");
    assert_eq!(tasks[0].category, expected_category);
    assert_eq!(tasks[0].priority, crate::editor::AgendaPriority::High);
    assert!(tasks[0].due_date.is_none());
    assert!(tasks[0].link.is_none());
    assert!(
        app.editor
            .current()
            .text
            .to_string()
            .contains(&expected_category)
    );
    app.handle_key(key(Key::Char('c'), KeyModifiers::NONE));
    while !app.minibuffer.input.is_empty() {
        app.handle_key(key(Key::Backspace, KeyModifiers::NONE));
    }
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    let tasks = crate::app::agenda::parse_agenda_tasks(&fs::read_to_string(&path).unwrap());
    assert!(tasks[0].category.is_empty());
    let _ = fs::remove_dir_all(home);
}

#[test]
fn leader_k_starts_agenda_capture() {
    let _lock = lock_agenda_env();
    let home = unique_tmp_dir();
    let agenda_path = agenda_path_for(&home);
    let _guard = set_agenda_path(&agenda_path);
    fs::create_dir_all(agenda_path.parent().expect("agenda parent")).expect("mkdir notes");
    fs::write(&agenda_path, "").expect("write agenda");

    let mut app = App::new().expect("app");
    app.handle_key(key(
        Key::Char('c'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    app.handle_key(key(Key::Char('k'), KeyModifiers::NONE));

    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::AgendaCaptureDescription)
    );

    let _ = fs::remove_dir_all(home);
}

#[test]
fn agenda_category_accepts_typed_tab_and_pointer_choices() {
    use crate::frontend::{FrontendCommand, FrontendController};
    let dir = unique_tmp_dir();
    for choice in ["typed", "tab", "pointer"] {
        let mut app = App::new().unwrap();
        app.pending_agenda = Some(PendingAgendaState::Capture(PendingAgendaCapture {
            description: "Task".into(),
            due_date: None,
            category: String::new(),
            priority: crate::editor::AgendaPriority::Neutral,
            link: None,
        }));
        app.focus = Focus::Minibuffer(MinibufferMode::AgendaCaptureCategory);
        configure_categories(&mut app, &dir, "General, Errands");
        let expected = "Errands".to_string();
        if choice == "typed" {
            app.minibuffer.set_input(expected.to_lowercase());
            app.refresh_candidates(MinibufferMode::AgendaCaptureCategory);
        } else if choice == "tab" {
            app.minibuffer.set_input(expected[..1].to_lowercase());
            app.refresh_candidates(MinibufferMode::AgendaCaptureCategory);
            app.minibuffer.selected = app.minibuffer.candidates.iter()
                .position(|candidate| candidate.label == expected).unwrap();
            app.handle_key(key(Key::Tab, KeyModifiers::NONE));
        } else {
            app.minibuffer.set_input(String::new());
            app.refresh_candidates(MinibufferMode::AgendaCaptureCategory);
            app.dispatch(FrontendCommand::SelectMinibufferCandidate(1));
        }
        app.handle_key(key(Key::Enter, KeyModifiers::NONE));
        let Some(PendingAgendaState::Capture(capture)) = &app.pending_agenda else {
            panic!("capture");
        };
        assert_eq!(capture.category, expected, "{choice}");
        assert_eq!(
            app.focus,
            Focus::Minibuffer(MinibufferMode::AgendaCapturePriority)
        );
    }
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn leader_n_creates_timestamped_note_in_notes_directory() {
    let _lock = lock_agenda_env();
    let home = unique_tmp_dir();
    let notes_dir = home.join("Notes");
    let _guard = set_notes_dir(&notes_dir);

    let mut app = App::new().expect("app");
    app.handle_key(key(
        Key::Char('c'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    app.handle_key(key(Key::Char('n'), KeyModifiers::NONE));

    assert_eq!(app.focus, Focus::Minibuffer(MinibufferMode::NewNoteTitle));

    for ch in "Meeting Notes".chars() {
        app.handle_key(key(Key::Char(ch), KeyModifiers::NONE));
    }
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));

    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmCreateNote)
    );
    assert!(app.minibuffer.prompt.contains("meeting-notes.md"));

    app.handle_key(key(Key::Char('y'), KeyModifiers::NONE));

    let current_path = app
        .editor
        .current()
        .path
        .clone()
        .expect("current note path");
    assert!(current_path.starts_with(&notes_dir));
    assert_eq!(
        current_path.extension().and_then(|ext| ext.to_str()),
        Some("md")
    );
    assert!(current_path.exists());
    assert!(
        current_path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .contains("meeting-notes")
    );
    let note_text = fs::read_to_string(&current_path).expect("read note");
    assert!(note_text.contains("title: Meeting Notes"));
    assert!(note_text.contains("created: "));

    let _ = fs::remove_dir_all(home);
}

#[test]
fn agenda_question_opens_mode_help_popup() {
    let _lock = lock_agenda_env();
    let home = unique_tmp_dir();
    let _guard = set_agenda_path(&agenda_path_for(&home));
    let agenda_path = agenda_path_for(&home);
    fs::create_dir_all(agenda_path.parent().expect("agenda parent")).expect("mkdir notes");
    fs::write(&agenda_path, "- [ ] Review draft | category:Work\n").expect("write agenda");

    let mut app = App::new().expect("app");
    open_global_agenda(&mut app);
    app.handle_key(key(Key::Char('?'), KeyModifiers::NONE));

    assert!(app.is_leader_popup_visible());
    assert!(
        app.leader_popup_entries()
            .iter()
            .any(|entry| entry.contains("toggle done"))
    );

    let _ = fs::remove_dir_all(home);
}

#[test]
#[cfg(not(windows))]
fn agenda_path_defaults_to_documents_on_linux() {
    let _lock = lock_agenda_env();
    let home = unique_tmp_dir();
    let _home_guard = EnvGuard::set("HOME", &home);
    let _agenda_guard = EnvGuard::remove("CIGAR_AGENDA_PATH");

    let path = crate::app::agenda::agenda_file_path().expect("agenda path");
    assert_eq!(path, home.join("Documents").join("agenda.md"));

    let _ = fs::remove_dir_all(home);
}

#[test]
#[cfg(not(windows))]
fn notes_directory_defaults_to_documents_notes_on_linux() {
    let _lock = lock_agenda_env();
    let home = unique_tmp_dir();
    let _home_guard = EnvGuard::set("HOME", &home);
    let _notes_guard = EnvGuard::remove("CIGAR_NOTES_DIR");

    let path = crate::app::agenda::notes_directory().expect("notes dir");
    assert_eq!(path, home.join("Documents").join("Notes"));

    let _ = fs::remove_dir_all(home);
}

#[test]
fn agenda_mode_filters_done_tasks_and_toggle_hides_completed_item() {
    let _lock = lock_agenda_env();
    let home = unique_tmp_dir();
    let _guard = set_agenda_path(&agenda_path_for(&home));
    let agenda_path = agenda_path_for(&home);
    fs::create_dir_all(agenda_path.parent().expect("agenda parent")).expect("mkdir notes");
    fs::write(
        &agenda_path,
        "- [ ] Pay bill | created:2026-03-18 | due:2026-03-19 | category:Home | priority:high | link:-\n- [x] Archive receipt | created:2026-03-17 | due:- | category:General | priority:neutral | link:-\n",
    )
    .expect("write agenda");

    let mut app = App::new().expect("app");
    open_global_agenda(&mut app);

    assert!(matches!(
        app.editor.current().major_mode,
        MajorMode::Agenda(_)
    ));
    assert!(app.editor.current().text.to_string().contains("Home:"));
    assert!(app.editor.current().text.to_string().contains("Pay bill"));
    assert!(
        !app.editor
            .current()
            .text
            .to_string()
            .contains("Archive receipt")
    );

    app.handle_key(key(Key::Char('t'), KeyModifiers::NONE));

    assert!(app.editor.current().text.to_string().contains("[x]"));
    assert!(app.editor.current().text.to_string().contains("Pay bill"));
    let agenda = fs::read_to_string(&agenda_path).expect("read agenda");
    assert!(agenda.contains("- [x] Pay bill"));

    app.handle_key(key(Key::Char('g'), KeyModifiers::NONE));
    assert_eq!(app.editor.current().text.to_string(), "(no pending tasks)");

    let _ = fs::remove_dir_all(home);
}

#[test]
fn agenda_enter_opens_source_line_and_l_follows_link() {
    let _lock = lock_agenda_env();
    let home = unique_tmp_dir();
    let _guard = set_agenda_path(&agenda_path_for(&home));
    let agenda_path = agenda_path_for(&home);
    let linked = home.join("linked.md");
    fs::create_dir_all(agenda_path.parent().expect("agenda parent")).expect("mkdir notes");
    fs::write(&linked, "one\ntwo\nthree\n").expect("write linked");
    fs::write(
        &agenda_path,
        format!(
            "- [ ] Review notes | created:2026-03-18 | due:2026-03-20 | category:Work | priority:neutral | link:{}#L2\n",
            linked.display()
        ),
    )
    .expect("write agenda");

    let mut app = App::new().expect("app");
    open_global_agenda(&mut app);
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));

    assert_eq!(
        app.editor.current().path.as_deref(),
        Some(agenda_path.as_path())
    );
    assert_eq!(app.editor.current().line_col().0, 0);

    open_global_agenda(&mut app);
    app.handle_key(key(Key::Char('l'), KeyModifiers::NONE));

    assert_eq!(app.editor.current().path.as_deref(), Some(linked.as_path()));
    assert_eq!(app.editor.current().line_col().0, 1);

    let _ = fs::remove_dir_all(home);
}

#[test]
fn agenda_edit_prompts_update_underlying_markdown() {
    let _lock = lock_agenda_env();
    let home = unique_tmp_dir();
    let _guard = set_agenda_path(&agenda_path_for(&home));
    let agenda_path = agenda_path_for(&home);
    fs::create_dir_all(agenda_path.parent().expect("agenda parent")).expect("mkdir notes");
    fs::write(
        &agenda_path,
        "- [ ] Review draft | created:2026-03-18 | due:2026-03-21 | category:General | priority:neutral | link:-\n",
    )
    .expect("write agenda");

    let mut app = App::new().expect("app");
    configure_categories(&mut app, &home, "General, Work");
    open_global_agenda(&mut app);

    app.handle_key(key(Key::Char('e'), KeyModifiers::NONE));
    app.minibuffer.input = "Review final draft".to_string();
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));

    app.handle_key(key(Key::Char('d'), KeyModifiers::NONE));
    assert_eq!(
        app.focus,
        Focus::Calendar(MinibufferMode::AgendaEditDueDate)
    );
    app.handle_key(key(Key::Right, KeyModifiers::NONE));
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));

    app.handle_key(key(Key::Char('c'), KeyModifiers::NONE));
    app.minibuffer.input = "Work".to_string();
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));

    let agenda = fs::read_to_string(agenda_file_path().expect("agenda path")).expect("read agenda");
    assert!(agenda.contains("Review final draft"));
    assert!(agenda.contains("due:2026-03-22"));
    assert!(agenda.contains("category:Work"));

    let _ = fs::remove_dir_all(home);
}

#[test]
fn agenda_mutations_preserve_open_dirty_agenda_buffer() {
    let _lock = lock_agenda_env();
    let home = unique_tmp_dir();
    let _guard = set_agenda_path(&agenda_path_for(&home));
    let agenda_path = agenda_path_for(&home);
    fs::create_dir_all(agenda_path.parent().expect("agenda parent")).expect("mkdir notes");
    fs::write(
        &agenda_path,
        "- [ ] Review draft | created:2026-03-18 | due:2026-03-21 | category:General | priority:neutral | link:-\n",
    )
    .expect("write agenda");

    let mut app = App::new().expect("app");
    app.open_path(&agenda_path)
        .expect("open agenda text buffer");
    app.editor.current_mut().replace_text(
        "- [ ] Review draft | created:2026-03-18 | due:2026-03-21 | category:General | priority:neutral | link:-\nScratch note\n",
        true,
    );
    assert!(app.editor.current().dirty);

    open_global_agenda(&mut app);
    app.handle_key(key(Key::Char('t'), KeyModifiers::NONE));

    let agenda = fs::read_to_string(&agenda_path).expect("read agenda");
    assert!(agenda.contains("- [x] Review draft"));
    assert!(agenda.contains("Scratch note"));

    let text_idx = app
        .editor
        .find_buffer_by_path(&agenda_path)
        .expect("agenda text buffer index");
    let text_buffer = &app.editor.buffers[text_idx];
    assert!(text_buffer.text.to_string().contains("- [x] Review draft"));
    assert!(text_buffer.text.to_string().contains("Scratch note"));
    assert!(!text_buffer.dirty);

    let _ = fs::remove_dir_all(home);
}

#[test]
fn agenda_round_trips_escaped_description_text() {
    let task = crate::editor::AgendaTask {
        source_line: 0,
        description: "Review | finalize \\\\ notes".to_string(),
        created_at: "2026-03-19".to_string(),
        due_date: Some("2026-03-20".to_string()),
        category: "Work".to_string(),
        priority: crate::editor::AgendaPriority::High,
        link: None,
        done: false,
    };

    let serialized = crate::app::agenda::serialize_agenda_task(&task);
    let parsed = crate::app::agenda::parse_agenda_tasks(&serialized);

    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].description, task.description);
    assert_eq!(parsed[0].due_date, task.due_date);
}

#[test]
fn agenda_summary_keeps_each_category_in_one_section() {
    let _lock = lock_agenda_env();
    let home = unique_tmp_dir();
    let _guard = set_agenda_path(&agenda_path_for(&home));
    let agenda_path = agenda_path_for(&home);
    fs::create_dir_all(agenda_path.parent().expect("agenda parent")).expect("mkdir notes");
    fs::write(
        &agenda_path,
        "- [ ] Home soon | created:2026-03-18 | due:2026-03-19 | category:Home | priority:neutral | link:-\n- [ ] Work item | created:2026-03-18 | due:2026-03-20 | category:Work | priority:neutral | link:-\n- [ ] Home later | created:2026-03-18 | due:2026-03-21 | category:Home | priority:neutral | link:-\n",
    )
    .expect("write agenda");

    let mut app = App::new().expect("app");
    open_global_agenda(&mut app);

    let text = app.editor.current().text.to_string();
    assert_eq!(text.matches("Home:").count(), 1);
    assert_eq!(text.matches("Work:").count(), 1);

    let _ = fs::remove_dir_all(home);
}

#[test]
fn cancelling_agenda_capture_calendar_clears_pending_state() {
    let _lock = lock_agenda_env();
    let home = unique_tmp_dir();
    let _guard = set_agenda_path(&agenda_path_for(&home));
    let agenda_path = agenda_path_for(&home);
    fs::create_dir_all(agenda_path.parent().expect("agenda parent")).expect("mkdir notes");
    fs::write(&agenda_path, "").expect("write agenda");

    let mut app = App::new().expect("app");
    app.capture_agenda_command();
    app.minibuffer.input = "Buy milk".to_string();
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));

    assert_eq!(
        app.focus,
        Focus::Calendar(MinibufferMode::AgendaCaptureDueDate)
    );
    assert!(app.calendar_popup.is_some());
    assert!(matches!(
        app.pending_agenda,
        Some(PendingAgendaState::Capture(_))
    ));

    app.handle_key(key(Key::Esc, KeyModifiers::NONE));

    assert_eq!(app.focus, Focus::Editor);
    assert!(app.calendar_popup.is_none());
    assert!(app.pending_agenda.is_none());
    assert_eq!(app.status, "Cancelled");
    assert_eq!(fs::read_to_string(&agenda_path).expect("read agenda"), "");

    let _ = fs::remove_dir_all(home);
}

#[test]
fn cancelling_agenda_edit_calendar_clears_pending_state() {
    let _lock = lock_agenda_env();
    let home = unique_tmp_dir();
    let _guard = set_agenda_path(&agenda_path_for(&home));
    let agenda_path = agenda_path_for(&home);
    fs::create_dir_all(agenda_path.parent().expect("agenda parent")).expect("mkdir notes");
    fs::write(
        &agenda_path,
        "- [ ] Review draft | created:2026-03-18 | due:2026-03-21 | category:General | priority:neutral | link:-\n",
    )
    .expect("write agenda");

    let mut app = App::new().expect("app");
    open_global_agenda(&mut app);
    app.handle_key(key(Key::Char('d'), KeyModifiers::NONE));

    assert_eq!(
        app.focus,
        Focus::Calendar(MinibufferMode::AgendaEditDueDate)
    );
    assert!(app.calendar_popup.is_some());
    assert!(matches!(
        app.pending_agenda,
        Some(PendingAgendaState::Edit(_))
    ));

    app.handle_key(key(Key::Esc, KeyModifiers::NONE));

    assert_eq!(app.focus, Focus::Editor);
    assert!(app.calendar_popup.is_none());
    assert!(app.pending_agenda.is_none());
    assert_eq!(app.status, "Cancelled");
    assert!(matches!(
        app.editor.current().major_mode,
        MajorMode::Agenda(_)
    ));

    let _ = fs::remove_dir_all(home);
}

#[test]
fn agenda_summary_reads_from_open_clean_text_buffer() {
    let _lock = lock_agenda_env();
    let home = unique_tmp_dir();
    let _guard = set_agenda_path(&agenda_path_for(&home));
    let agenda_path = agenda_path_for(&home);
    fs::create_dir_all(agenda_path.parent().expect("agenda parent")).expect("mkdir notes");
    fs::write(&agenda_path, "").expect("write agenda");

    let mut app = App::new().expect("app");
    app.open_path(&agenda_path)
        .expect("open agenda text buffer");
    app.editor.current_mut().replace_text(
        "- [ ] From buffer | created:2026-03-18 | due:2026-03-19 | category:Work | priority:high | link:-\n",
        false,
    );

    open_global_agenda(&mut app);

    let text = app.editor.current().text.to_string();
    assert!(matches!(
        app.editor.current().major_mode,
        MajorMode::Agenda(_)
    ));
    assert!(text.contains("From buffer"));
    assert!(text.contains("Work:"));

    let _ = fs::remove_dir_all(home);
}

#[test]
fn agenda_following_broken_link_keeps_current_buffer() {
    let _lock = lock_agenda_env();
    let home = unique_tmp_dir();
    let _guard = set_agenda_path(&agenda_path_for(&home));
    let agenda_path = agenda_path_for(&home);
    let missing = home.join("missing.md");
    fs::create_dir_all(agenda_path.parent().expect("agenda parent")).expect("mkdir notes");
    fs::write(
        &agenda_path,
        format!(
            "- [ ] Broken link | created:2026-03-18 | due:2026-03-20 | category:Work | priority:neutral | link:{}#L2\n",
            missing.display()
        ),
    )
    .expect("write agenda");

    let mut app = App::new().expect("app");
    open_global_agenda(&mut app);
    let current_id = app.editor.current().id;
    app.handle_key(key(Key::Char('l'), KeyModifiers::NONE));

    assert_eq!(app.editor.current().id, current_id);
    assert!(matches!(
        app.editor.current().major_mode,
        MajorMode::Agenda(_)
    ));
    assert_eq!(app.status, format!("Failed to open {}", missing.display()));

    let _ = fs::remove_dir_all(home);
}

#[test]
fn agenda_header_row_rejects_edit_actions() {
    let _lock = lock_agenda_env();
    let home = unique_tmp_dir();
    let _guard = set_agenda_path(&agenda_path_for(&home));
    let agenda_path = agenda_path_for(&home);
    fs::create_dir_all(agenda_path.parent().expect("agenda parent")).expect("mkdir notes");
    fs::write(
        &agenda_path,
        "- [ ] Review draft | created:2026-03-18 | due:2026-03-21 | category:General | priority:neutral | link:-\n",
    )
    .expect("write agenda");

    let mut app = App::new().expect("app");
    open_global_agenda(&mut app);
    app.editor.current_mut().set_cursor_line_col(0, 0);

    app.handle_key(key(Key::Char('d'), KeyModifiers::NONE));
    assert_eq!(app.status, "No agenda task selected");
    assert_eq!(app.focus, Focus::Editor);

    app.handle_key(key(Key::Char('c'), KeyModifiers::NONE));
    assert_eq!(app.status, "No agenda task selected");
    assert_eq!(app.focus, Focus::Editor);

    let _ = fs::remove_dir_all(home);
}

#[test]
fn agenda_weekly_toggle_navigation_and_edits_preserve_task_origins() {
    use crate::app::agenda::{current_local_date, format_agenda_date};
    use crate::editor::{AgendaRow, AgendaView};
    use time::Duration;

    let _lock = lock_agenda_env();
    let home = unique_tmp_dir();
    let path = agenda_path_for(&home);
    let _guard = set_agenda_path(&path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let today = current_local_date();
    let monday = today - Duration::days(i64::from(today.weekday().number_days_from_monday()));
    let next_week = monday + Duration::weeks(1);
    fs::write(&path, format!(
        "- [ ] This week | due:{} | category:Work\n- [ ] Undated | due:- | category:Home\n- [ ] Next week | due:{} | category:Work\n- [ ] Overdue | due:{} | category:Home\n- [x] Completed | due:{} | category:Work\n",
        format_agenda_date(today), format_agenda_date(next_week),
        format_agenda_date(monday - Duration::days(1)), format_agenda_date(today),
    )).unwrap();
    let mut app = App::new().unwrap();
    app.open_agenda_command();
    let id = app.editor.current().id;
    assert_eq!(
        app.current_agenda_state().unwrap().view,
        AgendaView::Weekly { week_start: monday }
    );
    let text = app.editor.current().text.to_string();
    assert!(text.contains("This week"));
    assert!(text.contains("(today)"));
    for hidden in ["Undated", "Next week", "Overdue", "Completed"] {
        assert!(!text.contains(hidden));
    }

    app.handle_key(key(Key::Char('v'), KeyModifiers::NONE));
    assert_eq!(app.editor.current().id, id);
    assert_eq!(app.current_agenda_state().unwrap().view, AgendaView::Global);
    assert_eq!(selected_agenda_task(&app).source_line, 0);
    let text = app.editor.current().text.to_string();
    for visible in ["This week", "Undated", "Next week", "Overdue"] {
        assert!(text.contains(visible));
    }
    assert!(!text.contains("Completed"));
    app.handle_key(key(Key::Char('g'), KeyModifiers::NONE));
    app.open_agenda_command();
    assert_eq!(app.current_agenda_state().unwrap().view, AgendaView::Global);

    app.handle_key(key(Key::Char('v'), KeyModifiers::NONE));
    app.handle_key(key(Key::Char(']'), KeyModifiers::NONE));
    assert_eq!(
        app.current_agenda_state().unwrap().view,
        AgendaView::Weekly {
            week_start: next_week
        }
    );
    assert_eq!(selected_agenda_task(&app).source_line, 2);
    assert!(app.editor.current().text.to_string().contains("Next week"));
    assert!(!app.editor.current().text.to_string().contains("This week"));

    // Edit the selected task after headings have changed its displayed row.
    app.handle_key(key(Key::Char('e'), KeyModifiers::NONE));
    app.minibuffer.input = "Edited next week".into();
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    assert_eq!(
        app.current_agenda_state().unwrap().view,
        AgendaView::Weekly {
            week_start: next_week
        }
    );
    assert_eq!(selected_agenda_task(&app).source_line, 2);
    app.handle_key(key(Key::Char('g'), KeyModifiers::NONE));
    app.open_agenda_command();
    assert_eq!(
        app.current_agenda_state().unwrap().view,
        AgendaView::Weekly {
            week_start: next_week
        }
    );
    assert!(
        fs::read_to_string(&path)
            .unwrap()
            .contains("- [ ] Edited next week")
    );

    app.handle_key(key(Key::Char('t'), KeyModifiers::NONE));
    assert!(selected_agenda_task(&app).done);
    app.handle_key(key(Key::Char('g'), KeyModifiers::NONE));
    assert_eq!(app.current_agenda_state().unwrap().rows.len(), 7);
    assert!(
        app.current_agenda_state()
            .unwrap()
            .rows
            .iter()
            .all(|row| matches!(row, AgendaRow::Header(_)))
    );
    // Empty-day headings cannot trigger task edits.
    app.handle_key(key(Key::Char('e'), KeyModifiers::NONE));
    assert_eq!(app.status, "No agenda task selected");
    app.handle_key(key(Key::Char('['), KeyModifiers::NONE));
    assert_eq!(
        app.current_agenda_state().unwrap().view,
        AgendaView::Weekly { week_start: monday }
    );
    app.handle_key(key(Key::Char(']'), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('.'), KeyModifiers::NONE));
    assert_eq!(
        app.current_agenda_state().unwrap().view,
        AgendaView::Weekly { week_start: monday }
    );
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    assert_eq!(app.editor.current().path.as_deref(), Some(path.as_path()));
    assert_eq!(app.editor.current().line_col().0, 0);
    let _ = fs::remove_dir_all(home);
}

#[test]
fn agenda_changes_follow_a_task_that_moved_and_keep_everything_else() {
    let _lock = lock_agenda_env();
    let home = unique_tmp_dir();
    let path = home.join("agenda.md");
    let _guard = set_agenda_path(&path);
    let task = "- [ ] Pay bill | due:2026-03-19 | note:keep me | category:Home\r\n";
    fs::write(&path, task).unwrap();

    let mut app = App::new().unwrap();
    configure_categories(&mut app, &home, "Home, Work");
    open_global_agenda(&mut app);

    // Something else adds a task above the displayed one.
    fs::write(&path, format!("# Tasks\r\n- [ ] Other\r\n{task}")).unwrap();
    app.handle_key(key(Key::Char('t'), KeyModifiers::NONE));
    let done = task.replace("[ ]", "[x]");
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        format!("# Tasks\r\n- [ ] Other\r\n{done}")
    );
    app.handle_key(key(Key::Char('t'), KeyModifiers::NONE));

    app.handle_key(key(Key::Char('c'), KeyModifiers::NONE));
    app.minibuffer.input = "Work".to_string();
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        format!(
            "# Tasks\r\n- [ ] Other\r\n{}",
            task.replace("Home", "Work")
        )
    );
    let _ = fs::remove_dir_all(home);
}

#[test]
fn agenda_refuses_to_change_a_task_that_is_gone() {
    let _lock = lock_agenda_env();
    let home = unique_tmp_dir();
    let path = home.join("agenda.md");
    let _guard = set_agenda_path(&path);
    fs::write(&path, "- [ ] Displayed\n").unwrap();
    let mut app = App::new().unwrap();
    open_global_agenda(&mut app);

    fs::write(&path, "- [ ] Different task\n").unwrap();
    app.handle_key(key(Key::Char('t'), KeyModifiers::NONE));
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "- [ ] Different task\n"
    );
    assert!(app.status.contains("refresh"), "{}", app.status);

    app.handle_key(key(Key::Char('e'), KeyModifiers::NONE));
    app.minibuffer.input = "Renamed".to_string();
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "- [ ] Different task\n"
    );
    assert_eq!(app.focus, Focus::Editor);
    let _ = fs::remove_dir_all(home);
}

#[test]
fn agenda_never_overwrites_external_changes_with_unsaved_edits() {
    let _lock = lock_agenda_env();
    let home = unique_tmp_dir();
    let path = home.join("agenda.md");
    let _guard = set_agenda_path(&path);
    fs::write(&path, "- [ ] Task\n").unwrap();
    let mut app = App::new().unwrap();
    app.open_path(&path).unwrap();
    open_global_agenda(&mut app);

    let index = app.editor.find_buffer_by_path(&path).unwrap();
    app.editor.buffers[index].replace_text("- [ ] Task\nunsaved\n", true);
    fs::write(&path, "- [ ] Task\nfrom elsewhere\n").unwrap();
    app.handle_key(key(Key::Char('t'), KeyModifiers::NONE));
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "- [ ] Task\nfrom elsewhere\n"
    );
    assert!(app.status.contains("changed on disk"), "{}", app.status);
    assert!(app.editor.buffers[index].dirty);
    let _ = fs::remove_dir_all(home);
}
