use super::*;
use crate::editor::MajorMode;
use crossterm::event::{Event, KeyEventKind};
use ratatui::{Terminal, backend::TestBackend, widgets::Paragraph};
use std::cell::RefCell;
use std::io;
use std::path::Path;
use std::process::Command;
use std::rc::Rc;
use std::time::Duration;

#[test]
fn consult_buffer_centers_after_picker_closes_and_pane_expands() {
    let mut app = App::new().expect("app");
    let origin = app.editor.current_buffer;
    let id = app.editor.alloc_id();
    let mut buffer = Buffer::empty_for_path(id, PathBuf::from("center.txt"));
    buffer.replace_text(&"line\n".repeat(100), false);
    buffer.set_cursor_line_col(50, 2);
    let target = app.editor.add_buffer(buffer);
    app.switch_current_buffer(origin, false);
    let mut terminal = Terminal::new(TestBackend::new(80, 30)).expect("terminal");
    terminal
        .draw(|frame| crate::ui::draw(frame, &mut app))
        .unwrap();

    app.open_buffer_picker();
    app.minibuffer.selected = app
        .minibuffer
        .candidates
        .iter()
        .position(
            |candidate| matches!(candidate.action, CandidateAction::Buffer(idx) if idx == target),
        )
        .unwrap();
    app.apply_minibuffer_preview(MinibufferMode::BufferPicker);
    terminal
        .draw(|frame| crate::ui::draw(frame, &mut app))
        .unwrap();
    let picker_rows = app.viewport_rows;
    assert_eq!(app.active_viewport_top(), 50 - picker_rows / 2);

    app.accept_minibuffer(MinibufferMode::BufferPicker);
    terminal
        .draw(|frame| crate::ui::draw(frame, &mut app))
        .unwrap();
    assert!(app.viewport_rows > picker_rows);
    assert_eq!(app.editor.current().line_col(), (50, 2));
    assert_eq!(app.active_viewport_top(), 50 - app.viewport_rows / 2);
}

#[test]
fn page_keys_center_preserve_selection_and_clamp_at_document_edges() {
    let mut app = App::new().expect("app");
    app.editor
        .current_mut()
        .replace_text(&"line\n".repeat(100), false);
    app.update_pane_viewport_size(0, 20, 80);
    app.editor.current_mut().set_cursor_line_col(50, 2);
    app.set_active_viewport_top(45);
    let anchor = app.editor.current().cursor;
    app.handle_key(key(Key::PageDown, KeyModifiers::SHIFT));
    assert_eq!(app.editor.current().line_col(), (60, 2));
    assert_eq!(
        app.editor.current().selection_ranges(),
        vec![(anchor, app.editor.current().cursor)]
    );
    assert_eq!(app.active_viewport_top(), 50);
    app.handle_key(key(Key::PageUp, KeyModifiers::NONE));
    assert_eq!(app.editor.current().line_col().0, 50);
    assert_eq!(app.active_viewport_top(), 40);

    app.editor.current_mut().set_cursor_line_col(2, 0);
    app.handle_key(key(Key::PageUp, KeyModifiers::NONE));
    assert_eq!(app.editor.current().line_col().0, 0);
    assert_eq!(app.active_viewport_top(), 0);
    app.editor.current_mut().set_cursor_line_col(99, 0);
    app.handle_key(key(Key::PageDown, KeyModifiers::NONE));
    assert_eq!(app.editor.current().line_col().0, 100);
    assert_eq!(app.active_viewport_top(), 81);
}

#[test]
fn consult_line_highlights_only_selected_preview_and_clears_on_exit() {
    let mut app = App::new().expect("app");
    app.editor
        .current_mut()
        .replace_text("first match\nother\nsecond match\n", false);
    app.editor.current_mut().set_cursor_line_col(1, 0);
    let origin = app.editor.current().cursor;
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
    app.open_goto_line_prompt();
    app.minibuffer.input = "match".into();
    app.refresh_minibuffer_state(MinibufferMode::GotoLine);
    let bg: ratatui::style::Color = app.theme.ui.selection_bg.into();
    for selected in 0..2 {
        app.minibuffer.selected = selected;
        app.apply_minibuffer_preview(MinibufferMode::GotoLine);
        terminal
            .draw(|frame| crate::ui::draw(frame, &mut app))
            .unwrap();
        let row = app.editor.current().line_col().0 - app.active_viewport_top();
        let screen = terminal.backend().buffer();
        assert_eq!(
            screen[(40, row as u16)].bg,
            bg,
            "highlight spans empty cells too"
        );
        assert_ne!(screen[(40, 1)].bg, bg);
    }
    app.handle_key(key(Key::Esc, KeyModifiers::NONE));
    assert_eq!(app.editor.current().cursor, origin);
    terminal
        .draw(|frame| crate::ui::draw(frame, &mut app))
        .unwrap();
    assert_ne!(terminal.backend().buffer()[(40, 2)].bg, bg);

    app.open_goto_line_prompt();
    app.accept_minibuffer(MinibufferMode::GotoLine);
    terminal
        .draw(|frame| crate::ui::draw(frame, &mut app))
        .unwrap();
    assert_eq!(app.focus, Focus::Editor);
    assert_ne!(terminal.backend().buffer()[(40, 0)].bg, bg);
}

#[test]
fn worker_events_wake_frontend_subscribers_without_unbounded_notifications() {
    let (event_tx, _event_rx) = std::sync::mpsc::channel();
    let (wake_tx, wake_rx) = std::sync::mpsc::sync_channel(1);
    let tx = AppEventSender {
        events: event_tx,
        wake: wake_tx,
    };

    tx.send(AppEvent::TerminalWake).unwrap();
    tx.send(AppEvent::TerminalWake).unwrap();

    assert_eq!(wake_rx.try_recv(), Ok(()));
    assert!(wake_rx.try_recv().is_err());
}

#[test]
fn consult_line_searches_beyond_the_display_limit_and_accepts_only_current_revision() {
    let mut app = App::new().expect("app");
    let source = format!(
        "{}needle target\r\n",
        (0..600)
            .map(|line| format!("unrelated row {line}\r\n"))
            .collect::<String>()
    );
    app.editor.current_mut().replace_text(&source, false);
    app.handle_key(key(Key::Char('f'), KeyModifiers::CONTROL));
    assert_eq!(app.focus, Focus::Minibuffer(MinibufferMode::GotoLine));
    assert_eq!(app.minibuffer.candidates.len(), MAX_CANDIDATES);
    assert!(matches!(
        app.minibuffer.candidates[0].action,
        CandidateAction::GotoLine(0)
    ));
    app.minibuffer.selected = MAX_CANDIDATES - 1;
    app.minibuffer.input = "needle".into();
    app.refresh_minibuffer_state(MinibufferMode::GotoLine);
    assert_eq!(app.minibuffer.candidates.len(), 1);
    assert!(matches!(
        app.minibuffer.candidates[0].action,
        CandidateAction::GotoLine(600)
    ));
    assert_eq!(app.minibuffer.selected, 0);
    assert_eq!(app.editor.current().line_col().0, 600);

    app.editor
        .current_mut()
        .replace_text("first\nneedle moved\n", false);
    app.accept_minibuffer(MinibufferMode::GotoLine);
    assert_eq!(app.focus, Focus::Editor);
    assert_eq!(app.editor.current().line_col().0, 1);
    assert!(app.status.contains("line 2"));
}

#[test]
fn consult_line_opened_from_command_picker_keeps_its_origin_and_search_session() {
    let mut app = App::new().expect("app");
    app.editor
        .current_mut()
        .replace_text("first\nmiddle\nlast", false);
    app.editor.current_mut().set_cursor_line_col(1, 0);
    let origin = app.editor.current().cursor;
    app.open_command_prompt("M-x ".into());
    app.minibuffer.selected = app
        .minibuffer
        .candidates
        .iter()
        .position(|row| {
            matches!(
                row.action,
                CandidateAction::Command(CommandId::ConsultGotoLine)
            )
        })
        .expect("consult-line command");
    app.accept_minibuffer(MinibufferMode::Command);
    assert_eq!(app.focus, Focus::Minibuffer(MinibufferMode::GotoLine));
    assert_eq!(
        app.preview_origin,
        Some((app.editor.current_buffer, origin))
    );
    assert!(!app.consult_line_is_loading());
    app.minibuffer.input = "first".into();
    app.refresh_minibuffer_state(MinibufferMode::GotoLine);
    assert_eq!(app.editor.current().line_col().0, 0);
    app.handle_key(key(Key::Esc, KeyModifiers::NONE));
    assert_eq!(app.editor.current().cursor, origin);
}

#[derive(Clone)]
struct StubSystemClipboard {
    copied: Rc<RefCell<Vec<String>>>,
    pasted: Rc<RefCell<Result<String, io::ErrorKind>>>,
}

#[test]
fn frontend_edits_invalidate_shared_syntax_ranges() {
    use crate::frontend::{FrontendCommand, FrontendController};
    let mut app = App::new().expect("app");
    app.editor
        .current_mut()
        .replace_text("fn main() {}\n", false);
    app.editor.current_mut().place_cursor(0, false);
    app.syntax.request_buffer(app.editor.current(), Some("rs"));
    app.syntax.wait_for_idle();
    assert!(
        !app.syntax
            .styles_for_range(app.editor.current(), Some("rs"), 0, 2)
            .is_empty()
    );
    app.dispatch(FrontendCommand::InsertText("// ".into()));
    assert!(
        app.syntax
            .styles_for_range(app.editor.current(), Some("rs"), 0, 2)
            .is_empty()
    );
    app.syntax.request_buffer(app.editor.current(), Some("rs"));
    app.syntax.wait_for_idle();
    let spans = app
        .syntax
        .styles_for_range(app.editor.current(), Some("rs"), 0, 2);
    assert_eq!(spans[0].style.fg, Some(app.theme.syntax.comment));
}

#[test]
fn frontend_text_commit_replaces_multicursor_selections_atomically() {
    use crate::frontend::{FrontendCommand, FrontendController};
    let mut app = App::new().expect("app");
    let buffer = app.editor.current_mut();
    buffer.replace_text("ab\ncd\n", false);
    buffer.place_cursor(0, false);
    assert!(buffer.add_cursor_below());
    buffer.move_right(true);
    let selections = buffer.selection_ranges();
    app.dispatch(FrontendCommand::InsertText("漢字".into()));
    assert_eq!(app.editor.current().text.to_string(), "漢字b\n漢字d\n");
    app.dispatch(FrontendCommand::Undo);
    assert_eq!(app.editor.current().text.to_string(), "ab\ncd\n");
    assert_eq!(app.editor.current().selection_ranges(), selections);
    app.dispatch(FrontendCommand::Redo);
    assert_eq!(app.editor.current().text.to_string(), "漢字b\n漢字d\n");
}

impl SystemClipboard for StubSystemClipboard {
    fn write_text(&self, text: &str) -> io::Result<()> {
        self.copied.borrow_mut().push(text.to_string());
        Ok(())
    }

    fn read_text(&self) -> io::Result<String> {
        match &*self.pasted.borrow() {
            Ok(text) => Ok(text.clone()),
            Err(kind) => Err(io::Error::new(*kind, "stub clipboard error")),
        }
    }
}

#[test]
fn initial_path_opens_existing_file() {
    let tmp = unique_tmp_dir();
    let path = tmp.join("startup.txt");
    fs::write(&path, "startup\n").expect("write startup file");

    let app = App::new_with_initial_path(Some(path.clone())).expect("app");

    assert_eq!(app.editor.current().path.as_deref(), Some(path.as_path()));
    assert_eq!(app.editor.current().text.to_string(), "startup\n");
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn asynchronous_file_open_results_do_not_override_newer_requests() {
    let root = unique_tmp_dir();
    let path = root.join("notes.txt");
    fs::write(&path, "loaded text\n").expect("write input");
    let mut app = App::new().expect("app");
    let origin_buffer_id = app.editor.current().id;
    let stale_buffer_id = app.editor.alloc_id();
    app.file_open_generation = 2;
    app.pending_file_open_paths.insert(path.clone(), 2);

    let stale_buffer = Buffer::from_path(stale_buffer_id, path.clone()).expect("read stale buffer");
    assert!(!app.apply_file_open_result(
        1,
        stale_buffer_id,
        origin_buffer_id,
        path.clone(),
        Ok(stale_buffer),
    ));
    assert_eq!(app.editor.current().id, origin_buffer_id);

    let current_buffer_id = app.editor.alloc_id();
    app.file_open_generation = 3;
    app.pending_file_open_paths.insert(path.clone(), 3);
    let current_buffer =
        Buffer::from_path(current_buffer_id, path.clone()).expect("read current buffer");
    assert!(app.apply_file_open_result(
        3,
        current_buffer_id,
        origin_buffer_id,
        path.clone(),
        Ok(current_buffer),
    ));
    assert_eq!(app.editor.current().text.to_string(), "loaded text\n");
    assert_eq!(app.editor.current().id, current_buffer_id);
    fs::remove_dir_all(root).expect("remove temporary directory");
}

#[test]
fn file_open_loads_off_thread_then_switches_through_a_service_event() {
    let root = unique_tmp_dir();
    let path = root.join("large-enough.txt");
    fs::write(&path, "background contents\n").expect("write input");
    let mut app = App::new().expect("app");
    app.frontend_async_file_loading = true;
    let origin_id = app.editor.current().id;

    app.request_file_open(path.clone(), true);

    assert_eq!(app.editor.current().id, origin_id);
    assert!(app.status.starts_with("Loading "));
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while app.editor.current().path.as_deref() != Some(path.as_path()) {
        app.service_step();
        assert!(std::time::Instant::now() < deadline, "file load timed out");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(
        app.editor.current().text.to_string(),
        "background contents\n"
    );

    fs::remove_dir_all(root).expect("remove temporary directory");
}

#[test]
fn initial_path_opens_empty_buffer_when_file_missing() {
    let tmp = unique_tmp_dir();
    let path = tmp.join("missing.txt");

    let app = App::new_with_initial_path(Some(path.clone())).expect("app");

    assert_eq!(app.editor.current().path.as_deref(), Some(path.as_path()));
    assert_eq!(app.editor.current().name, "missing.txt");
    assert_eq!(app.editor.current().text.to_string(), "");
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn completion_edit_uses_utf16_columns_for_unicode_lines() {
    let mut app = App::new().expect("app");
    app.editor.current_mut().text = Rope::from_str("a😀b\n");
    let path = PathBuf::from("unicode.rs");
    app.editor.current_mut().path = Some(path.clone());
    let item = CompletionItemData {
        label: "replace".to_string(),
        detail: "test".to_string(),
        edit: CompletionEdit {
            insert_text: "X".to_string(),
            start_line: 0,
            start_col: 1,
            end_line: 0,
            end_col: 3,
        },
    };

    app.apply_completion(item);
    app.flush_pending_lsp_changes(true);
    assert_eq!(app.editor.current().text.to_string(), "aXb\n");
    let Some((changed_path, _, changed_text)) = app.lsp.last_did_change() else {
        panic!("expected completion to notify LSP");
    };
    assert_eq!(changed_path, path);
    assert_eq!(changed_text, "aXb\n");
}

#[test]
fn completion_popup_accepts_selected_item() {
    let mut app = App::new().expect("app");
    app.editor.current_mut().text = Rope::from_str("pri\n");
    app.editor.current_mut().path = Some(PathBuf::from("main.rs"));
    app.editor.current_mut().set_cursor_line_col(0, 3);
    app.completion_popup = Some(CompletionPopupState {
        items: vec![
            CompletionItemData {
                label: "print".to_string(),
                detail: "fn".to_string(),
                edit: CompletionEdit {
                    insert_text: "println!".to_string(),
                    start_line: 0,
                    start_col: 0,
                    end_line: 0,
                    end_col: 3,
                },
            },
            CompletionItemData {
                label: "private".to_string(),
                detail: "kw".to_string(),
                edit: CompletionEdit {
                    insert_text: "private".to_string(),
                    start_line: 0,
                    start_col: 0,
                    end_line: 0,
                    end_col: 3,
                },
            },
        ],
        selected: 0,
    });

    app.handle_key(key(Key::Down, KeyModifiers::NONE));
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));

    assert_eq!(app.editor.current().text.to_string(), "private\n");
    assert!(!app.completion_popup_is_visible());
}

#[test]
fn dismissing_the_completion_popup_drops_the_in_flight_request() {
    let mut app = App::new().expect("app");
    app.editor.current_mut().path = Some(PathBuf::from("main.rs"));
    app.completion_popup = Some(CompletionPopupState {
        items: vec![CompletionItemData {
            label: "print".to_string(),
            detail: "fn".to_string(),
            edit: CompletionEdit {
                insert_text: "println!".to_string(),
                start_line: 0,
                start_col: 0,
                end_line: 0,
                end_col: 0,
            },
        }],
        selected: 0,
    });
    app.pending_completion = Some(PendingCompletion {
        request_id: 7,
        buffer_id: app.editor.current().id,
        text_revision: app.editor.current().text_revision,
        line: 0,
        col: 0,
        explicit: false,
    });

    app.handle_key(key(Key::Esc, KeyModifiers::NONE));

    assert!(!app.completion_popup_is_visible());
    assert!(
        app.pending_completion.is_none(),
        "a late reply must not reopen a dismissed popup"
    );
}

#[test]
fn stale_completion_replies_are_discarded() {
    let mut app = App::new().expect("app");
    app.editor.current_mut().path = Some(PathBuf::from("main.rs"));
    let buffer_id = app.editor.current().id;
    app.pending_completion = Some(PendingCompletion {
        request_id: 11,
        buffer_id,
        // A revision the buffer has already moved past.
        text_revision: app.editor.current().text_revision.wrapping_sub(1),
        line: 0,
        col: 0,
        explicit: false,
    });

    // No LSP is running, so nothing can answer and the request simply stays put.
    assert!(!app.poll_pending_completion());
    assert!(!app.completion_popup_is_visible());
}

#[test]
fn queued_events_are_applied_before_the_next_draw() {
    let mut app = App::new().expect("app");
    app.editor.current_mut().text = Rope::from_str("one\ntwo\nthree\nfour\n");
    app.editor.current_mut().set_cursor_line_col(0, 0);

    // Stand in for a backlog of auto-repeat key events arriving between frames.
    for _ in 0..3 {
        assert!(app.apply_app_event(AppEvent::Input(key(Key::Down, KeyModifiers::NONE))));
    }

    assert_eq!(
        app.editor.current().line_col().0,
        3,
        "every queued keypress must land, not just the first"
    );
}

#[test]
fn terminal_wake_alone_does_not_force_a_redraw() {
    let mut app = App::new().expect("app");
    assert!(!app.apply_app_event(AppEvent::TerminalWake));
}

#[test]
fn terminal_events_map_resize_and_preserve_key_event_kinds() {
    use crossterm::event::{KeyCode as CtKeyCode, KeyModifiers as CtKeyModifiers};

    let press = KeyEvent::new_with_kind(
        CtKeyCode::Char('a'),
        CtKeyModifiers::NONE,
        KeyEventKind::Press,
    );
    let repeat = KeyEvent::new_with_kind(
        CtKeyCode::Char('a'),
        CtKeyModifiers::NONE,
        KeyEventKind::Repeat,
    );
    let release = KeyEvent::new_with_kind(
        CtKeyCode::Char('a'),
        CtKeyModifiers::NONE,
        KeyEventKind::Release,
    );

    assert!(
        matches!(map_terminal_event(Event::Key(press)), Some(AppEvent::Input(key)) if key.kind == crate::keys::KeyEventKind::Press)
    );
    assert!(
        matches!(map_terminal_event(Event::Key(repeat)), Some(AppEvent::Input(key)) if key.kind == crate::keys::KeyEventKind::Repeat)
    );
    assert!(map_terminal_event(Event::Key(release)).is_none());
    assert!(matches!(
        map_terminal_event(Event::Resize(120, 40)),
        Some(AppEvent::Resize(120, 40))
    ));
    assert!(map_terminal_event(Event::Resize(0, 40)).is_none());
    assert!(map_terminal_event(Event::Resize(120, 0)).is_none());
}

#[test]
fn resize_bursts_coalesce_to_the_final_usable_size() {
    let mut app = App::new().expect("app");
    app.update_pane_viewport_size(0, 20, 80);

    assert!(app.apply_app_event(AppEvent::Resize(90, 25)));
    assert!(app.apply_app_event(AppEvent::Resize(100, 30)));
    assert!(!app.apply_app_event(AppEvent::Resize(0, 30)));
    assert_eq!(app.pending_resize, Some((100, 30)));
    assert_eq!(app.active_viewport_size(), (0, 0));
}

#[test]
fn forced_resize_clears_stale_backend_cells() {
    let backend = TestBackend::new(12, 2);
    let mut terminal = Terminal::new(backend).expect("terminal");
    terminal
        .draw(|frame| frame.render_widget(Paragraph::new("STALE-CELLS"), frame.area()))
        .expect("initial draw");
    assert!(
        terminal
            .backend()
            .buffer()
            .content
            .iter()
            .any(|cell| cell.symbol() != " ")
    );

    terminal.backend_mut().resize(8, 2);
    force_terminal_resize(&mut terminal, 8, 2).expect("forced resize");

    assert_eq!(terminal.size().expect("size").width, 8);
    assert!(
        terminal
            .backend()
            .buffer()
            .content
            .iter()
            .all(|cell| cell.symbol() == " ")
    );
}

#[test]
fn inlay_hints_are_requested_around_the_viewport_not_the_whole_file() {
    let mut app = App::new().expect("app");
    let mut text = String::new();
    for i in 0..5_000 {
        text.push_str(&format!("let value_{i} = {i};\n"));
    }
    app.editor.current_mut().text = Rope::from_str(&text);
    app.editor.current_mut().set_cursor_line_col(2_000, 0);
    app.viewport_rows = 50;
    app.set_active_viewport_top(2_000);

    let last_line = app.editor.current().line_count().saturating_sub(1);
    let visible = app.visible_line_range();
    assert_eq!(visible, (2_000, 2_050));

    let (start, end) = app.hint_request_range(visible, last_line);
    assert_eq!((start, end), (1_800, 2_250));
    assert!(
        end < last_line,
        "the request must not span the entire buffer"
    );
}

#[test]
fn hint_request_range_clamps_at_the_buffer_edges() {
    let app = App::new().expect("app");
    assert_eq!(app.hint_request_range((0, 10), 20), (0, 20));
    assert_eq!(app.hint_request_range((5, 8), 3), (0, 3));
}

pub(super) fn run_git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "tag.gpgSign=false",
            "-c",
            "advice.defaultBranchName=false",
        ])
        .args(args)
        .current_dir(dir)
        .status()
        .expect("git to start");
    assert!(status.success(), "git {:?} failed", args);
}

pub(super) fn init_committed_repo() -> PathBuf {
    let dir = unique_tmp_dir();
    run_git(&dir, &["init", "-q"]);
    run_git(&dir, &["config", "user.name", "Cigar Test"]);
    run_git(&dir, &["config", "user.email", "cigar@example.com"]);
    fs::write(dir.join("tracked.txt"), "one\n").expect("write tracked");
    run_git(&dir, &["add", "tracked.txt"]);
    run_git(&dir, &["commit", "-m", "initial"]);
    dir
}

#[test]
fn git_status_labels_unborn_and_detached_head_distinctly() {
    let unborn = unique_tmp_dir();
    run_git(&unborn, &["init", "-q"]);
    let snapshot = crate::app::git_status::status_snapshot(&unborn).expect("unborn snapshot");
    assert!(snapshot.rows.iter().any(|row| matches!(
        row,
        crate::editor::GitStatusRow::Header(text) if text.contains("(unborn:")
    )));

    let detached = init_committed_repo();
    run_git(&detached, &["checkout", "--detach", "--quiet"]);
    let snapshot = crate::app::git_status::status_snapshot(&detached).expect("detached snapshot");
    assert!(snapshot.rows.iter().any(|row| matches!(
        row,
        crate::editor::GitStatusRow::Header(text) if text.contains("(detached at ")
    )));
    let _ = fs::remove_dir_all(unborn);
    let _ = fs::remove_dir_all(detached);
}

#[test]
fn checkout_preserves_unrelated_changes_and_only_blocks_overwritten_untracked_paths() {
    let dir = init_committed_repo();
    run_git(&dir, &["checkout", "-b", "topic"]);
    fs::write(dir.join("topic.txt"), "topic\n").expect("topic file");
    run_git(&dir, &["add", "topic.txt"]);
    run_git(&dir, &["commit", "-m", "topic file"]);
    run_git(&dir, &["checkout", "master"]);

    fs::write(dir.join("tracked.txt"), "local edit\n").expect("unrelated edit");
    fs::write(dir.join("safe.txt"), "safe\n").expect("safe untracked");
    crate::app::git_status::checkout_branch_repo(&dir, "topic").expect("safe checkout");
    assert_eq!(
        fs::read_to_string(dir.join("tracked.txt")).unwrap(),
        "local edit\n"
    );
    assert_eq!(fs::read_to_string(dir.join("safe.txt")).unwrap(), "safe\n");

    run_git(&dir, &["checkout", "master"]);
    fs::write(dir.join("topic.txt"), "untracked collision\n").expect("collision");
    let err = crate::app::git_status::checkout_branch_repo(&dir, "topic")
        .expect_err("overwritten untracked path must block");
    assert!(err.to_string().contains("would be overwritten by checkout"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_branch_checkout_rejects_a_deleted_branch_matching_a_file() {
    let dir = init_committed_repo();
    run_git(&dir, &["branch", "tracked.txt"]);
    run_git(&dir, &["branch", "-d", "tracked.txt"]);
    fs::write(dir.join("tracked.txt"), "local edit\n").unwrap();
    let result = crate::app::git_status::checkout_branch_repo(&dir, "tracked.txt");
    assert!(
        result.is_err(),
        "a path checkout must not count as a branch checkout"
    );
    assert_eq!(
        fs::read_to_string(dir.join("tracked.txt")).unwrap(),
        "local edit\n"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_branch_creation_rejects_option_names_without_leaving_a_branch() {
    let dir = init_committed_repo();
    assert!(crate::app::git_status::create_branch_and_checkout_repo(&dir, "-topic").is_err());
    let repo = gix::discover(&dir).unwrap();
    assert!(repo.find_reference("refs/heads/-topic").is_err());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_normalizes_staged_rename_and_preserves_its_source() {
    let dir = init_committed_repo();
    run_git(&dir, &["mv", "tracked.txt", "renamed.txt"]);

    let snapshot = crate::app::git_status::status_snapshot(&dir).expect("status snapshot");
    assert!(snapshot.rows.iter().any(|row| matches!(
        row,
        crate::editor::GitStatusRow::File {
            path,
            source_path: Some(source),
            kind: crate::editor::GitChangeKind::Renamed,
            staged: true,
        } if path == Path::new("renamed.txt") && source == Path::new("tracked.txt")
    )));
    assert!(
        crate::app::git_status::render_rows(&snapshot.rows, &Default::default())
            .contains("S R tracked.txt -> renamed.txt")
    );
    let _ = fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn git_status_distinguishes_rewritten_and_untracked_changes() {
    use std::os::unix::fs::PermissionsExt;

    let dir = init_committed_repo();
    let tracked = dir.join("tracked.txt");
    let mut permissions = fs::metadata(&tracked).expect("metadata").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&tracked, permissions).expect("make executable");
    run_git(&dir, &["add", "tracked.txt"]);
    fs::write(dir.join("new.txt"), "new\n").expect("write untracked");

    let snapshot = crate::app::git_status::status_snapshot(&dir).expect("status snapshot");
    assert!(snapshot.rows.iter().any(|row| matches!(
        row,
        crate::editor::GitStatusRow::File {
            path,
            kind: crate::editor::GitChangeKind::Rewritten,
            staged: true,
            ..
        } if path == Path::new("tracked.txt")
    )));
    assert!(snapshot.rows.iter().any(|row| matches!(
        row,
        crate::editor::GitStatusRow::File {
            path,
            kind: crate::editor::GitChangeKind::Untracked,
            staged: false,
            ..
        } if path == Path::new("new.txt")
    )));
    let _ = fs::remove_dir_all(dir);
}

fn init_two_commit_repo() -> PathBuf {
    let dir = init_committed_repo();
    fs::write(dir.join("tracked.txt"), "two\n").expect("rewrite tracked");
    run_git(&dir, &["commit", "-am", "second"]);
    std::thread::sleep(Duration::from_millis(1100));
    dir
}

fn init_committed_multihunk_repo() -> PathBuf {
    let dir = unique_tmp_dir();
    run_git(&dir, &["init", "-q"]);
    run_git(&dir, &["config", "user.name", "Cigar Test"]);
    run_git(&dir, &["config", "user.email", "cigar@example.com"]);
    fs::write(
        dir.join("tracked.txt"),
        "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\nl11\nl12\nl13\nl14\nl15\nl16\nl17\nl18\nl19\nl20\nl21\nl22\nl23\nl24\nl25\nl26\nl27\nl28\nl29\nl30\nl31\nl32\nl33\nl34\nl35\nl36\nl37\nl38\nl39\nl40\n",
    )
    .expect("write tracked");
    run_git(&dir, &["add", "tracked.txt"]);
    run_git(&dir, &["commit", "-m", "initial"]);
    std::thread::sleep(Duration::from_millis(1100));
    dir
}

fn init_tracking_repo_with_local_ahead_commit() -> PathBuf {
    let dir = unique_tmp_dir();
    let remote = unique_tmp_dir();
    run_git(&remote, &["init", "--bare", "-q"]);
    run_git(&dir, &["init", "-q"]);
    run_git(&dir, &["config", "user.name", "Cigar Test"]);
    run_git(&dir, &["config", "user.email", "cigar@example.com"]);
    fs::write(dir.join("tracked.txt"), "one\n").expect("write tracked");
    run_git(&dir, &["add", "tracked.txt"]);
    run_git(&dir, &["commit", "-m", "initial"]);
    run_git(
        &dir,
        &[
            "remote",
            "add",
            "origin",
            remote.to_str().expect("remote path"),
        ],
    );
    run_git(&dir, &["push", "-u", "origin", "master"]);
    fs::write(dir.join("tracked.txt"), "two\n").expect("rewrite tracked");
    run_git(&dir, &["commit", "-am", "ahead"]);
    std::thread::sleep(Duration::from_millis(1100));
    dir
}

pub(super) fn init_tracking_repo_pair() -> (PathBuf, PathBuf) {
    let dir = unique_tmp_dir();
    let remote = unique_tmp_dir();
    run_git(&remote, &["init", "--bare", "-q"]);
    run_git(&dir, &["init", "-q"]);
    run_git(&dir, &["config", "user.name", "Cigar Test"]);
    run_git(&dir, &["config", "user.email", "cigar@example.com"]);
    fs::write(dir.join("tracked.txt"), "one\n").expect("write tracked");
    run_git(&dir, &["add", "tracked.txt"]);
    run_git(&dir, &["commit", "-m", "initial"]);
    run_git(
        &dir,
        &[
            "remote",
            "add",
            "origin",
            remote.to_str().expect("remote path"),
        ],
    );
    run_git(&dir, &["push", "-u", "origin", "master"]);
    (dir, remote)
}

#[test]
fn f6_opens_git_status_buffer_in_repo() {
    let mut app = App::new().expect("app");

    app.handle_key(key(Key::F(6), KeyModifiers::NONE));

    assert!(matches!(
        app.editor.current().major_mode,
        MajorMode::GitStatus(_)
    ));
    assert!(
        app.editor
            .current()
            .text
            .to_string()
            .contains("Repository:")
    );
}

#[test]
fn git_status_s_stages_untracked_file() {
    let dir = unique_tmp_dir();
    run_git(&dir, &["init", "-q"]);
    fs::write(dir.join("new.txt"), "hello\n").expect("write");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('s'), KeyModifiers::NONE));

    let status = Command::new("git")
        .args(["status", "--short"])
        .current_dir(&dir)
        .output()
        .expect("git status");
    let stdout = String::from_utf8_lossy(&status.stdout);
    assert!(stdout.contains("A  new.txt"), "actual status: {stdout}");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_s_on_unstaged_header_confirms_and_stages_all_unstaged_paths() {
    let dir = init_committed_repo();
    fs::write(dir.join("tracked.txt"), "two\n").expect("rewrite tracked");
    fs::write(dir.join("new.txt"), "hello\n").expect("write untracked");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    move_cursor_to_buffer_line_containing(&mut app, "Unstaged (1)");
    app.handle_key(key(Key::Char('s'), KeyModifiers::NONE));

    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmGitStageAll)
    );
    app.handle_key(key(Key::Char('y'), KeyModifiers::NONE));

    let status = Command::new("git")
        .args(["status", "--short"])
        .current_dir(&dir)
        .output()
        .expect("git status");
    let stdout = String::from_utf8_lossy(&status.stdout);
    assert!(stdout.contains("A  new.txt"), "actual status: {stdout}");
    assert!(stdout.contains("M  tracked.txt"), "actual status: {stdout}");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn stage_all_batches_tracked_untracked_and_deleted_paths() {
    let dir = init_committed_repo();
    fs::write(dir.join("tracked.txt"), "two\n").expect("rewrite tracked");
    fs::write(dir.join("new-a.txt"), "new a\n").expect("write untracked a");
    fs::write(dir.join("new-b.txt"), "new b\n").expect("write untracked b");
    fs::write(dir.join("deleted.txt"), "deleted\n").expect("write deleted");
    run_git(&dir, &["add", "deleted.txt"]);
    run_git(&dir, &["commit", "-m", "add deleted file"]);
    fs::remove_file(dir.join("deleted.txt")).expect("delete tracked file");

    let count = crate::app::git_status::stage_all_unstaged_paths(&dir).expect("stage all");
    assert_eq!(count, 4);
    let status = Command::new("git")
        .args(["status", "--short"])
        .current_dir(&dir)
        .output()
        .expect("git status");
    let stdout = String::from_utf8_lossy(&status.stdout);
    assert!(stdout.contains("M  tracked.txt"), "{stdout}");
    assert!(stdout.contains("A  new-a.txt"), "{stdout}");
    assert!(stdout.contains("A  new-b.txt"), "{stdout}");
    assert!(stdout.contains("D  deleted.txt"), "{stdout}");
    assert!(stdout.lines().all(|line| {
        line.starts_with("M ") || line.starts_with("A ") || line.starts_with("D ")
    }));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_k_discards_unstaged_tracked_change() {
    let dir = init_committed_repo();
    fs::write(dir.join("tracked.txt"), "two\n").expect("rewrite tracked");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('k'), KeyModifiers::NONE));
    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmGitOperation)
    );
    app.handle_key(key(Key::Char('y'), KeyModifiers::NONE));

    assert_eq!(
        fs::read_to_string(dir.join("tracked.txt")).expect("tracked after discard"),
        "one\n"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn destructive_git_confirmation_can_cancel_without_mutating_files() {
    let dir = init_committed_repo();
    fs::write(dir.join("tracked.txt"), "two\n").expect("rewrite tracked");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('k'), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('n'), KeyModifiers::NONE));

    assert_eq!(app.focus, Focus::Editor);
    assert_eq!(
        fs::read_to_string(dir.join("tracked.txt")).expect("tracked after cancel"),
        "two\n"
    );
    assert_eq!(app.status, "Git operation cancelled");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_c_commits_staged_file() {
    let dir = init_committed_repo();
    fs::write(dir.join("tracked.txt"), "two\n").expect("rewrite tracked");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('s'), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('c'), KeyModifiers::NONE));

    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::GitCommitMessage)
    );

    app.minibuffer.input = "update tracked".to_string();
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));

    let status = Command::new("git")
        .args(["status", "--short"])
        .current_dir(&dir)
        .output()
        .expect("git status");
    assert!(
        String::from_utf8_lossy(&status.stdout).trim().is_empty(),
        "expected clean status, got {}",
        String::from_utf8_lossy(&status.stdout)
    );

    let log = Command::new("git")
        .args(["log", "-1", "--pretty=%s"])
        .current_dir(&dir)
        .output()
        .expect("git log");
    assert_eq!(
        String::from_utf8_lossy(&log.stdout).trim(),
        "update tracked"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_shift_a_amends_head_commit() {
    let dir = init_committed_repo();
    fs::write(dir.join("tracked.txt"), "two\n").expect("rewrite tracked");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('s'), KeyModifiers::NONE));
    expand_git_section(&mut app, "Recent Commits");
    move_cursor_to_buffer_line_containing(&mut app, " initial");
    app.handle_key(key(Key::Char('A'), KeyModifiers::SHIFT));

    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::GitCommitMessage)
    );
    assert_eq!(app.minibuffer.input, "initial");

    app.minibuffer.input = "amended initial".to_string();
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmGitOperation)
    );
    app.handle_key(key(Key::Char('y'), KeyModifiers::NONE));

    let log = Command::new("git")
        .args(["log", "-1", "--pretty=%s"])
        .current_dir(&dir)
        .output()
        .expect("git log");
    assert_eq!(
        String::from_utf8_lossy(&log.stdout).trim(),
        "amended initial"
    );

    let show = Command::new("git")
        .args(["show", "--stat", "--oneline", "-1"])
        .current_dir(&dir)
        .output()
        .expect("git show");
    let show = String::from_utf8_lossy(&show.stdout);
    assert!(show.contains("tracked.txt"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_amend_prompt_preserves_the_full_commit_message_body() {
    let dir = init_committed_repo();
    run_git(
        &dir,
        &[
            "commit",
            "--amend",
            "-m",
            "subject",
            "-m",
            "body line\n\nfooter",
        ],
    );

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    expand_git_section(&mut app, "Recent Commits");
    move_cursor_to_buffer_line_containing(&mut app, " subject");
    app.handle_key(key(Key::Char('A'), KeyModifiers::SHIFT));

    assert_eq!(app.minibuffer.input, "subject\n\nbody line\n\nfooter");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_shows_upstream_ahead_summary() {
    let dir = init_tracking_repo_with_local_ahead_commit();

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));

    let text = app.editor.current().text.to_string();
    assert!(text.contains("Upstream: origin/master"));
    assert!(text.contains("ahead 1"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_z_stashes_tracked_change() {
    let dir = init_committed_repo();
    fs::write(dir.join("tracked.txt"), "two\n").expect("rewrite tracked");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('z'), KeyModifiers::NONE));

    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::GitStashMessage)
    );

    app.minibuffer.input = "shelve tracked".to_string();
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmGitOperation)
    );
    let confirmation = app
        .git_destructive_confirmation_lines()
        .expect("confirmation");
    assert!(
        confirmation
            .iter()
            .any(|line| line.contains(&dir.display().to_string()))
    );
    assert!(
        confirmation
            .iter()
            .any(|line| line.contains("Branch: master"))
    );
    assert!(confirmation.iter().any(|line| line.contains("tracked.txt")));
    assert!(confirmation.iter().any(|line| line.starts_with("Risk:")));
    app.handle_key(key(Key::Char('y'), KeyModifiers::NONE));
    expand_git_section(&mut app, "Stashes");

    assert_eq!(
        fs::read_to_string(dir.join("tracked.txt")).expect("tracked after stash"),
        "one\n"
    );

    let status = Command::new("git")
        .args(["status", "--short"])
        .current_dir(&dir)
        .output()
        .expect("git status");
    assert!(
        String::from_utf8_lossy(&status.stdout).trim().is_empty(),
        "expected clean status, got {}",
        String::from_utf8_lossy(&status.stdout)
    );

    let stash = Command::new("git")
        .args(["log", "-1", "--pretty=%s", "refs/stash"])
        .current_dir(&dir)
        .output()
        .expect("git stash log");
    assert_eq!(
        String::from_utf8_lossy(&stash.stdout).trim(),
        "On master: shelve tracked"
    );
    assert!(
        app.editor
            .current()
            .text
            .to_string()
            .contains("Stashes (1)")
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_u_applies_selected_stash() {
    let dir = init_committed_repo();
    fs::write(dir.join("tracked.txt"), "two\n").expect("rewrite tracked");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('z'), KeyModifiers::NONE));
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    app.handle_key(key(Key::Char('y'), KeyModifiers::NONE));
    expand_git_section(&mut app, "Stashes");
    app.handle_key(key(Key::Down, KeyModifiers::NONE));
    app.handle_key(key(Key::Char('u'), KeyModifiers::NONE));
    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmGitOperation)
    );
    app.handle_key(key(Key::Char('y'), KeyModifiers::NONE));

    assert_eq!(
        fs::read_to_string(dir.join("tracked.txt")).expect("tracked after apply stash"),
        "two\n"
    );
    let status = Command::new("git")
        .args(["status", "--short"])
        .current_dir(&dir)
        .output()
        .expect("git status");
    assert!(
        String::from_utf8_lossy(&status.stdout).contains(" M tracked.txt"),
        "expected unstaged tracked change, got {}",
        String::from_utf8_lossy(&status.stdout)
    );
    let refreshed = app.editor.current().text.to_string();
    assert_eq!(refreshed.matches("stash@{0}").count(), 1);
    assert!(refreshed.contains("[-] Stashes (1)"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_z_on_stash_row_pops_top_stash() {
    let dir = init_committed_repo();
    fs::write(dir.join("tracked.txt"), "two\n").expect("rewrite tracked");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('z'), KeyModifiers::NONE));
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    app.handle_key(key(Key::Char('y'), KeyModifiers::NONE));
    expand_git_section(&mut app, "Stashes");
    app.handle_key(key(Key::Down, KeyModifiers::NONE));
    app.handle_key(key(Key::Char('z'), KeyModifiers::NONE));
    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmGitOperation)
    );
    app.handle_key(key(Key::Char('y'), KeyModifiers::NONE));

    assert_eq!(
        fs::read_to_string(dir.join("tracked.txt")).expect("tracked after pop stash"),
        "two\n"
    );
    let stash_ref = Command::new("git")
        .args(["rev-parse", "--verify", "refs/stash"])
        .current_dir(&dir)
        .output()
        .expect("git rev-parse");
    assert!(
        !stash_ref.status.success(),
        "expected refs/stash to be removed, got {}",
        String::from_utf8_lossy(&stash_ref.stdout)
    );
    let refreshed = app.editor.current().text.to_string();
    assert!(refreshed.contains("[-] Stashes (0)"));
    assert!(!refreshed.contains("stash@{0}"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_slash_searches_log_across_refs_and_opens_results() {
    let dir = init_committed_repo();
    fs::write(dir.join("tracked.txt"), "two\n").expect("rewrite tracked");
    run_git(&dir, &["add", "tracked.txt"]);
    run_git(&dir, &["commit", "-m", "needle feature"]);

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('/'), KeyModifiers::NONE));
    assert_eq!(app.focus, Focus::Minibuffer(MinibufferMode::GitLogSearch));
    app.minibuffer.input = "needle".to_string();
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));

    let text = app.editor.current().text.to_string();
    assert!(text.contains("[-] Log Search (1)"));
    assert!(text.contains("needle feature"));
    assert!(!text.contains("  initial"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_x_drops_selected_stash_after_confirmation() {
    let dir = init_committed_repo();
    fs::write(dir.join("tracked.txt"), "two\n").expect("rewrite tracked");
    run_git(&dir, &["stash", "push", "-m", "drop me"]);

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    expand_git_section(&mut app, "Stashes");
    move_cursor_to_buffer_line_containing(&mut app, "stash@{0}");
    app.handle_key(key(Key::Char('x'), KeyModifiers::NONE));
    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmGitOperation)
    );
    assert!(
        app.git_destructive_confirmation_lines()
            .expect("confirmation")
            .iter()
            .any(|line| line.contains("Drop stash@{0}"))
    );
    app.handle_key(key(Key::Char('y'), KeyModifiers::NONE));

    assert!(!app.editor.current().text.to_string().contains("stash@{0}"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_shift_b_creates_branch_from_stash_after_confirmation() {
    let dir = init_committed_repo();
    fs::write(dir.join("tracked.txt"), "two\n").expect("rewrite tracked");
    run_git(&dir, &["stash", "push", "-m", "branch me"]);

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    expand_git_section(&mut app, "Stashes");
    move_cursor_to_buffer_line_containing(&mut app, "stash@{0}");
    app.handle_key(key(Key::Char('B'), KeyModifiers::SHIFT));
    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::GitStashBranchName)
    );
    app.minibuffer.input = "from-stash".to_string();
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmGitOperation)
    );
    app.handle_key(key(Key::Char('y'), KeyModifiers::NONE));

    assert_eq!(
        fs::read_to_string(dir.join("tracked.txt")).expect("stash content"),
        "two\n"
    );
    let branch = Command::new("git")
        .args(["branch", "--show-current"])
        .current_dir(&dir)
        .output()
        .expect("git branch");
    assert_eq!(String::from_utf8_lossy(&branch.stdout).trim(), "from-stash");
    assert!(!app.editor.current().text.to_string().contains("stash@{0}"));
    let _ = fs::remove_dir_all(dir);
}

/// Opens git status on a repo holding one stash, with the cursor on the stash
/// row, so stash confirmation metadata can be inspected key by key.
fn repo_with_stash_and_untouched_file() -> PathBuf {
    let dir = init_committed_repo();
    fs::write(dir.join("untouched.txt"), "keep\n").expect("write untouched");
    run_git(&dir, &["add", "untouched.txt"]);
    run_git(&dir, &["commit", "-m", "second file"]);
    fs::write(dir.join("tracked.txt"), "two\n").expect("rewrite tracked");
    run_git(&dir, &["stash", "push", "-m", "shelve tracked"]);
    dir
}

fn stash_confirmation_lines(
    app: &mut App,
    dir: &Path,
    key_press: crate::keys::KeyPress,
) -> Vec<String> {
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    expand_git_section(app, "Stashes");
    move_cursor_to_buffer_line_containing(app, "stash@{0}");
    app.handle_key(key_press);
    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmGitOperation),
        "expected a destructive confirmation in {}",
        dir.display()
    );
    app.git_destructive_confirmation_lines()
        .expect("confirmation")
}

fn assert_line(lines: &[String], expected: &str) {
    let found = lines.iter().any(|line| line == expected);
    assert!(found, "missing {expected:?} in {lines:?}");
}

fn assert_contains(lines: &[String], needle: &str) {
    let found = lines.iter().any(|line| line.contains(needle));
    assert!(found, "missing {needle:?} in {lines:?}");
}

fn assert_lacks(lines: &[String], needle: &str) {
    let found = lines.iter().any(|line| line.contains(needle));
    assert!(!found, "unexpected {needle:?} in {lines:?}");
}

fn stash_object_id(dir: &Path) -> String {
    let output = Command::new("git")
        .args(["rev-parse", "refs/stash"])
        .current_dir(dir)
        .output()
        .expect("git rev-parse");
    let bytes = output.stdout;
    String::from_utf8_lossy(&bytes).trim().to_string()
}

#[test]
fn stash_confirmation_names_repository_branch_stash_identity_and_paths() {
    let dir = repo_with_stash_and_untouched_file();
    let stash_id = stash_object_id(&dir);
    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");

    // `u` on a stash row applies it.
    let press = key(Key::Char('u'), KeyModifiers::NONE);
    let lines = stash_confirmation_lines(&mut app, &dir, press);

    assert_line(&lines, "Operation: Apply stash@{0}");
    assert_line(&lines, &format!("Repository: {}", dir.display()));
    assert_line(&lines, "Branch: master");
    assert_line(&lines, "Affected files:");
    assert_contains(&lines, "Risk:");

    let stash_line = lines
        .iter()
        .find(|line| line.starts_with("Stash: "))
        .unwrap_or_else(|| panic!("missing stash identity in {lines:?}"));
    assert!(stash_line.contains("stash@{0}"), "{stash_line}");
    assert!(stash_line.contains(&stash_id[..8]), "{stash_line}");
    assert!(stash_line.contains("shelve tracked"), "{stash_line}");

    // The stash records exactly the file it shelved: not every tracked path,
    // and not an empty list.
    assert_line(&lines, "  tracked.txt");
    assert_lacks(&lines, "untouched.txt");
    assert_lacks(&lines, "requires a clean worktree");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn stash_pop_and_drop_confirmations_carry_stash_metadata() {
    let cases = [
        ("Pop stash@{0}", 'z', "Affected files:"),
        ("Drop stash@{0}", 'x', "Stash contents that will be lost:"),
    ];
    for (label, shortcut, heading) in cases {
        let dir = repo_with_stash_and_untouched_file();
        let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
        let press = key(Key::Char(shortcut), KeyModifiers::NONE);
        let lines = stash_confirmation_lines(&mut app, &dir, press);

        assert_line(&lines, &format!("Operation: {label}"));
        assert_contains(&lines, "shelve tracked");
        assert_line(&lines, "  tracked.txt");
        // Dropping a stash writes nothing to the worktree, so its paths are
        // described as content that disappears instead of files being written.
        assert_line(&lines, heading);
        let _ = fs::remove_dir_all(dir);
    }
}

#[test]
fn branch_from_stash_confirmation_carries_stash_metadata() {
    let dir = repo_with_stash_and_untouched_file();
    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    expand_git_section(&mut app, "Stashes");
    move_cursor_to_buffer_line_containing(&mut app, "stash@{0}");
    app.handle_key(key(Key::Char('B'), KeyModifiers::SHIFT));
    app.minibuffer.input = "from-stash".to_string();
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));

    let lines = app
        .git_destructive_confirmation_lines()
        .expect("confirmation");
    let operation = "Operation: Create branch from-stash from stash@{0}";
    assert_line(&lines, operation);
    assert_contains(&lines, "shelve tracked");
    assert_line(&lines, "  tracked.txt");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn stash_confirmation_describes_detached_head() {
    let dir = repo_with_stash_and_untouched_file();
    run_git(&dir, &["checkout", "--detach", "--quiet"]);

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    let press = key(Key::Char('x'), KeyModifiers::NONE);
    let lines = stash_confirmation_lines(&mut app, &dir, press);

    assert_contains(&lines, "Branch: (detached HEAD at ");
    assert_lacks(&lines, "Branch: HEAD");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn unreadable_stash_confirmation_reports_missing_metadata() {
    // A stash that cannot be read must say so instead of claiming that no
    // files are at risk.
    let dir = init_committed_repo();
    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    let risk = "drop permanently removes the selected stash without applying it";
    let action = GitDestructiveAction::DropStash(7);
    app.request_git_destructive_stash_action(dir.clone(), 7, risk, action);

    let lines = app
        .git_destructive_confirmation_lines()
        .expect("confirmation");
    assert_line(&lines, "Stash: stash@{7} (could not be read)");
    assert_contains(&lines, "could not be determined");
    assert_lacks(&lines, "requires a clean worktree");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn stash_summary_reports_identity_and_only_changed_paths() {
    let dir = repo_with_stash_and_untouched_file();
    let summary = crate::app::git_status::stash_summary(&dir, 0).expect("summary");

    assert_eq!(summary.index, 0);
    // Git's own reflog message for `git stash push -m` is "On <branch>: <message>".
    assert!(
        summary.name.contains("shelve tracked"),
        "unexpected stash name {:?}",
        summary.name
    );
    assert_eq!(summary.affected_paths, vec![PathBuf::from("tracked.txt")]);
    assert_eq!(summary.object_id.len(), 40);
    assert_eq!(summary.base_commit.len(), 40);
    assert!(crate::app::git_status::stash_summary(&dir, 9).is_err());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn stash_summary_includes_untracked_content() {
    let dir = init_committed_repo();
    fs::write(dir.join("untracked.txt"), "shelved\n").expect("write untracked");
    run_git(
        &dir,
        &[
            "stash",
            "push",
            "--include-untracked",
            "-m",
            "with untracked",
        ],
    );

    let summary = crate::app::git_status::stash_summary(&dir, 0).expect("summary");
    assert_eq!(
        summary.affected_paths,
        vec![PathBuf::from("untracked.txt")],
        "the stash's third parent carries included untracked paths"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_tab_collapses_section_and_refresh_preserves_it() {
    let dir = init_committed_repo();
    fs::write(dir.join("tracked.txt"), "two\n").expect("rewrite tracked");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    app.editor.current_mut().set_cursor_line_col(4, 0);

    app.handle_key(key(Key::Tab, KeyModifiers::NONE));

    let collapsed = app.editor.current().text.to_string();
    assert!(collapsed.contains("[+] Unstaged (1)"));
    assert!(!collapsed.contains("tracked.txt"));

    app.handle_key(key(Key::Char('g'), KeyModifiers::NONE));

    let refreshed = app.editor.current().text.to_string();
    assert!(refreshed.contains("[+] Unstaged (1)"));
    assert!(!refreshed.contains("tracked.txt"));

    app.handle_key(key(Key::Tab, KeyModifiers::NONE));

    let expanded = app.editor.current().text.to_string();
    assert!(expanded.contains("[-] Unstaged (1)"));
    assert!(expanded.contains("tracked.txt"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_refresh_preserves_expansion_and_semantic_file_selection() {
    let dir = init_committed_repo();
    fs::write(dir.join("z.txt"), "z\n").expect("z file");
    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    move_cursor_to_buffer_line_containing(&mut app, "z.txt");

    fs::write(dir.join("a.txt"), "a\n").expect("a file");
    app.handle_key(key(Key::Char('g'), KeyModifiers::NONE));

    assert!(matches!(
        app.current_git_status_target(),
        Some(crate::editor::GitTarget::File { path, .. }) if path == Path::new("z.txt")
    ));
    assert!(
        app.editor
            .current()
            .text
            .to_string()
            .contains("[-] Untracked (2)")
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_d_opens_diff_buffer_for_file_row() {
    let dir = init_committed_repo();
    fs::write(dir.join("tracked.txt"), "two\n").expect("rewrite tracked");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('d'), KeyModifiers::NONE));

    assert!(app.editor.current().name.contains("*git-diff:tracked.txt*"));
    let diff = app.editor.current().text.to_string();
    assert!(diff.contains("--- a/tracked.txt"));
    assert!(diff.contains("+++ b/tracked.txt"));
    assert!(diff.contains("-one"));
    assert!(diff.contains("+two"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_enter_on_stash_row_opens_stash_diff_buffer() {
    let dir = init_committed_repo();
    fs::write(dir.join("tracked.txt"), "two\n").expect("rewrite tracked");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('z'), KeyModifiers::NONE));
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmGitOperation)
    );
    app.handle_key(key(Key::Char('y'), KeyModifiers::NONE));
    expand_git_section(&mut app, "Stashes");
    app.handle_key(key(Key::Down, KeyModifiers::NONE));
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));

    assert!(app.editor.current().name.contains("*git-diff:stash@{0}*"));
    let diff = app.editor.current().text.to_string();
    assert!(diff.contains("stash@{0}"));
    assert!(diff.contains("--- a/tracked.txt"));
    assert!(diff.contains("+++ b/tracked.txt"));
    assert!(diff.contains("-one"));
    assert!(diff.contains("+two"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_enter_on_recent_commit_row_opens_commit_diff_buffer() {
    let dir = init_committed_repo();

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    expand_git_section(&mut app, "Recent Commits");
    move_cursor_to_buffer_line_containing(&mut app, " initial");

    app.handle_key(key(Key::Enter, KeyModifiers::NONE));

    assert!(app.editor.current().name.contains("*git-diff:commit:"));
    let diff = app.editor.current().text.to_string();
    assert!(diff.contains("commit "));
    assert!(diff.contains("initial"));
    assert!(diff.contains("+++ b/tracked.txt"));
    assert!(diff.contains("+one"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_enter_on_head_reflog_row_opens_commit_diff_buffer() {
    let dir = init_two_commit_repo();

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    move_cursor_to_buffer_line_containing(&mut app, "HEAD Reflog");
    app.handle_key(key(Key::Tab, KeyModifiers::NONE));
    app.handle_key(key(Key::Down, KeyModifiers::NONE));

    let selected_line_index = app.editor.current().line_col().0;
    let selected_line = app
        .editor
        .current()
        .text
        .line(selected_line_index)
        .to_string();
    assert!(selected_line.contains("second"));

    app.handle_key(key(Key::Enter, KeyModifiers::NONE));

    assert!(app.editor.current().name.contains("*git-diff:commit:"));
    let diff = app.editor.current().text.to_string();
    assert!(diff.contains("commit "));
    assert!(diff.contains("second"));
    assert!(diff.contains("-one"));
    assert!(diff.contains("+two"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_question_mark_opens_git_mode_help() {
    let mut app = App::new().expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));

    app.handle_key(key(Key::Char('?'), KeyModifiers::NONE));

    assert!(app.is_leader_popup_visible());
    assert!(
        app.leader_popup_entries()
            .iter()
            .any(|entry| entry.contains("commit / amend HEAD"))
    );
}

#[test]
fn git_status_b_opens_branch_popup() {
    let dir = init_committed_repo();

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('b'), KeyModifiers::NONE));

    assert!(app.is_leader_popup_visible());
    assert_eq!(app.leader_popup_title(), "Git Branch");
    assert!(
        app.leader_popup_entries()
            .iter()
            .any(|entry| entry.contains("create branch from HEAD"))
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_shift_c_opens_commit_popup() {
    let dir = init_committed_repo();

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('C'), KeyModifiers::SHIFT));

    assert!(app.is_leader_popup_visible());
    assert_eq!(app.leader_popup_title(), "Git Commit");
    assert!(
        app.leader_popup_entries()
            .iter()
            .any(|entry| entry.contains("amend HEAD"))
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_branch_popup_n_creates_and_checks_out_branch() {
    let dir = init_committed_repo();

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('b'), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('n'), KeyModifiers::NONE));

    assert_eq!(app.focus, Focus::Minibuffer(MinibufferMode::GitBranchName));
    app.minibuffer.input = "feature".to_string();
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmGitOperation)
    );
    app.handle_key(key(Key::Char('y'), KeyModifiers::NONE));

    let branch = Command::new("git")
        .args(["branch", "--show-current"])
        .current_dir(&dir)
        .output()
        .expect("git branch");
    assert_eq!(String::from_utf8_lossy(&branch.stdout).trim(), "feature");
    expand_git_section(&mut app, "Branches");
    assert!(app.editor.current().text.to_string().contains("* feature"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_branch_popup_b_opens_checkout_picker() {
    let dir = init_committed_repo();
    run_git(&dir, &["branch", "topic"]);

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('b'), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('b'), KeyModifiers::NONE));

    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::GitBranchCheckout)
    );
    assert!(app.minibuffer_has_completions());
    assert_eq!(app.minibuffer.prompt, "git-checkout ");
    assert!(
        app.minibuffer
            .candidates
            .iter()
            .any(|candidate| candidate.label == "topic")
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_branch_popup_b_checks_out_selected_minibuffer_branch() {
    let dir = init_committed_repo();
    run_git(&dir, &["branch", "topic"]);

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('b'), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('b'), KeyModifiers::NONE));
    app.minibuffer.input = "top".to_string();
    app.refresh_candidates(MinibufferMode::GitBranchCheckout);
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmGitOperation)
    );
    app.handle_key(key(Key::Char('y'), KeyModifiers::NONE));

    let branch = Command::new("git")
        .args(["branch", "--show-current"])
        .current_dir(&dir)
        .output()
        .expect("git branch");
    assert_eq!(String::from_utf8_lossy(&branch.stdout).trim(), "topic");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_branch_checkout_picker_filters_candidates_while_typing() {
    let dir = init_committed_repo();
    run_git(&dir, &["branch", "topic"]);
    run_git(&dir, &["branch", "feature"]);

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('b'), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('b'), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('t'), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('o'), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('p'), KeyModifiers::NONE));

    assert_eq!(app.minibuffer.input, "top");
    assert_eq!(app.minibuffer.candidates.len(), 1);
    assert_eq!(app.minibuffer.candidates[0].label, "topic");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_enter_on_branch_row_checks_it_out() {
    let dir = init_committed_repo();
    run_git(&dir, &["branch", "topic"]);

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    expand_git_section(&mut app, "Branches");
    move_cursor_to_buffer_line_containing(&mut app, "topic");
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmGitOperation)
    );
    app.handle_key(key(Key::Char('y'), KeyModifiers::NONE));

    let branch = Command::new("git")
        .args(["branch", "--show-current"])
        .current_dir(&dir)
        .output()
        .expect("git branch");
    assert_eq!(String::from_utf8_lossy(&branch.stdout).trim(), "topic");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_branch_popup_p_checks_out_previous_branch() {
    let dir = init_committed_repo();
    run_git(&dir, &["branch", "topic"]);
    run_git(&dir, &["checkout", "topic"]);
    run_git(&dir, &["checkout", "master"]);

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('b'), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('p'), KeyModifiers::NONE));
    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmGitOperation)
    );
    app.handle_key(key(Key::Char('y'), KeyModifiers::NONE));

    let branch = Command::new("git")
        .args(["branch", "--show-current"])
        .current_dir(&dir)
        .output()
        .expect("git branch");
    assert_eq!(String::from_utf8_lossy(&branch.stdout).trim(), "topic");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_shows_recent_branches_section() {
    let dir = init_committed_repo();
    run_git(&dir, &["branch", "topic"]);
    run_git(&dir, &["checkout", "topic"]);
    run_git(&dir, &["checkout", "master"]);

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));

    let initial = app.editor.current().text.to_string();
    assert!(initial.contains("[+] Recent Branches (0)"));
    assert!(!initial.contains("topic"));
    move_cursor_to_buffer_line_containing(&mut app, "Recent Branches");
    app.handle_key(key(Key::Tab, KeyModifiers::NONE));

    let text = app.editor.current().text.to_string();
    assert!(text.contains("Recent Branches (2)"));
    assert!(text.contains("topic"));
    assert!(text.contains("* master"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_initial_snapshot_defers_history_sections() {
    let dir = init_committed_repo();
    run_git(&dir, &["branch", "topic"]);

    let snapshot = crate::app::git_status::status_snapshot(&dir).expect("snapshot");
    for title in [
        "Stashes",
        "Recent Commits",
        "HEAD Reflog",
        "Recent Branches",
        "Branches",
    ] {
        assert!(crate::app::git_status::is_deferred_placeholder(
            &snapshot.rows,
            title
        ));
    }
    assert!(!snapshot.rows.iter().any(|row| matches!(
        row,
        crate::editor::GitStatusRow::Commit { .. }
            | crate::editor::GitStatusRow::Branch { .. }
            | crate::editor::GitStatusRow::Stash { .. }
    )));

    let branches =
        crate::app::git_status::deferred_section_rows(&dir, "Branches").expect("deferred branches");
    assert!(branches.iter().any(|row| matches!(
        row,
        crate::editor::GitStatusRow::Branch { name, .. } if name == "topic"
    )));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_branch_popup_k_deletes_selected_branch_after_confirmation() {
    let dir = init_committed_repo();
    run_git(&dir, &["branch", "topic"]);

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    expand_git_section(&mut app, "Branches");
    move_cursor_to_buffer_line_containing(&mut app, "topic");
    app.handle_key(key(Key::Char('b'), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('k'), KeyModifiers::NONE));

    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmGitOperation)
    );
    app.handle_key(key(Key::Char('y'), KeyModifiers::NONE));

    let branches = Command::new("git")
        .args(["branch", "--list", "topic"])
        .current_dir(&dir)
        .output()
        .expect("git branch list");
    assert!(String::from_utf8_lossy(&branches.stdout).trim().is_empty());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_branch_popup_m_merges_selected_branch() {
    let dir = init_committed_repo();
    run_git(&dir, &["checkout", "-b", "topic"]);
    fs::write(dir.join("tracked.txt"), "topic\n").expect("rewrite tracked");
    run_git(&dir, &["commit", "-am", "topic work"]);
    run_git(&dir, &["checkout", "master"]);

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    expand_git_section(&mut app, "Branches");
    move_cursor_to_buffer_line_containing(&mut app, "  topic");
    app.handle_key(key(Key::Char('b'), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('m'), KeyModifiers::NONE));

    let branch = Command::new("git")
        .args(["branch", "--show-current"])
        .current_dir(&dir)
        .output()
        .expect("git branch");
    assert_eq!(String::from_utf8_lossy(&branch.stdout).trim(), "master");
    assert_eq!(
        fs::read_to_string(dir.join("tracked.txt")).expect("tracked after merge"),
        "topic\n"
    );

    let log = Command::new("git")
        .args(["log", "-1", "--pretty=%s"])
        .current_dir(&dir)
        .output()
        .expect("git log");
    assert_eq!(String::from_utf8_lossy(&log.stdout).trim(), "topic work");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_status_shift_p_opens_remote_popup() {
    let (dir, remote) = init_tracking_repo_pair();

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('P'), KeyModifiers::SHIFT));

    assert!(app.is_leader_popup_visible());
    assert_eq!(app.leader_popup_title(), "Git Remote");
    assert!(
        app.leader_popup_entries()
            .iter()
            .any(|entry| entry.contains("push current branch"))
    );
    let _ = fs::remove_dir_all(dir);
    let _ = fs::remove_dir_all(remote);
}

#[test]
fn git_status_http_push_prompts_for_masked_credentials_and_can_cancel() {
    let (dir, remote) = init_tracking_repo_pair();
    run_git(
        &dir,
        &[
            "remote",
            "set-url",
            "origin",
            "http://git.example.test/cigar.git",
        ],
    );

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('P'), KeyModifiers::SHIFT));
    app.handle_key(key(Key::Char('p'), KeyModifiers::NONE));

    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::GitHttpUsername)
    );
    assert!(app.minibuffer.prompt.contains("HTTP username"));

    for ch in "user".chars() {
        app.handle_key(key(Key::Char(ch), KeyModifiers::NONE));
    }
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));

    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::GitHttpPassword)
    );
    assert!(app.minibuffer_input_is_sensitive());
    app.handle_key(key(Key::Char('s'), KeyModifiers::NONE));
    app.handle_key(key(Key::Esc, KeyModifiers::NONE));
    assert_eq!(app.focus, Focus::Editor);
    assert!(!app.minibuffer_input_is_sensitive());

    let _ = fs::remove_dir_all(dir);
    let _ = fs::remove_dir_all(remote);
}

#[test]
fn git_status_remote_popup_p_pushes_current_branch() {
    let (dir, remote) = init_tracking_repo_pair();
    fs::write(dir.join("tracked.txt"), "two\n").expect("rewrite tracked");
    run_git(&dir, &["commit", "-am", "ahead"]);

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('P'), KeyModifiers::SHIFT));
    app.handle_key(key(Key::Char('p'), KeyModifiers::NONE));

    let remote_log = Command::new("git")
        .args([
            "--git-dir",
            remote.to_str().expect("remote path"),
            "log",
            "-1",
            "--pretty=%s",
        ])
        .output()
        .expect("git remote log");
    assert_eq!(String::from_utf8_lossy(&remote_log.stdout).trim(), "ahead");

    let text = app.editor.current().text.to_string();
    assert!(text.contains("Upstream: origin/master"));
    assert!(text.contains("up to date"));
    let _ = fs::remove_dir_all(dir);
    let _ = fs::remove_dir_all(remote);
}

#[test]
fn git_status_remote_popup_l_pulls_current_branch() {
    let (dir, remote) = init_tracking_repo_pair();
    let peer = unique_tmp_dir();
    run_git(
        Path::new("."),
        &[
            "clone",
            remote.to_str().expect("remote path"),
            peer.to_str().expect("peer path"),
        ],
    );
    run_git(&peer, &["config", "user.name", "Cigar Test"]);
    run_git(&peer, &["config", "user.email", "cigar@example.com"]);
    fs::write(peer.join("tracked.txt"), "remote\n").expect("rewrite peer tracked");
    run_git(&peer, &["commit", "-am", "remote update"]);
    run_git(&peer, &["push", "origin", "master"]);

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('P'), KeyModifiers::SHIFT));
    app.handle_key(key(Key::Char('l'), KeyModifiers::NONE));

    assert_eq!(
        fs::read_to_string(dir.join("tracked.txt")).expect("tracked after pull"),
        "remote\n"
    );

    let log = Command::new("git")
        .args(["log", "-1", "--pretty=%s"])
        .current_dir(&dir)
        .output()
        .expect("git log");
    assert_eq!(String::from_utf8_lossy(&log.stdout).trim(), "remote update");
    let _ = fs::remove_dir_all(dir);
    let _ = fs::remove_dir_all(remote);
    let _ = fs::remove_dir_all(peer);
}

#[test]
fn git_status_backtab_collapses_all_sections() {
    let dir = init_committed_repo();
    fs::write(dir.join("tracked.txt"), "two\n").expect("rewrite tracked");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    app.handle_key(key(Key::BackTab, KeyModifiers::SHIFT));

    let collapsed = app.editor.current().text.to_string();
    assert!(collapsed.contains("[+] Staged (0)"));
    assert!(collapsed.contains("[+] Unstaged (1)"));
    assert!(!collapsed.contains("tracked.txt"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_diff_q_returns_to_git_status_buffer() {
    let dir = init_committed_repo();
    fs::write(dir.join("tracked.txt"), "two\n").expect("rewrite tracked");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    let status_buffer_id = app.editor.current().id;
    app.handle_key(key(Key::Char('d'), KeyModifiers::NONE));

    assert!(app.editor.current().is_git_diff_mode());

    app.handle_key(key(Key::Char('q'), KeyModifiers::NONE));

    assert_eq!(app.editor.current().id, status_buffer_id);
    assert!(matches!(
        app.editor.current().major_mode,
        MajorMode::GitStatus(_)
    ));
    assert!(
        app.editor
            .buffers
            .iter()
            .all(|buffer| !buffer.name.contains("*git-diff:"))
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_diff_question_mark_opens_git_diff_help() {
    let dir = init_committed_repo();
    fs::write(dir.join("tracked.txt"), "two\n").expect("rewrite tracked");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('d'), KeyModifiers::NONE));

    app.handle_key(key(Key::Char('?'), KeyModifiers::NONE));

    assert!(app.is_leader_popup_visible());
    assert!(
        app.leader_popup_entries()
            .iter()
            .any(|entry| entry.contains("stage / unstage / discard hunk"))
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_diff_g_refreshes_preview_after_worktree_change() {
    let dir = init_committed_repo();
    fs::write(dir.join("tracked.txt"), "two\n").expect("rewrite tracked");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('d'), KeyModifiers::NONE));

    fs::write(dir.join("tracked.txt"), "three\n").expect("rewrite tracked again");
    app.handle_key(key(Key::Char('g'), KeyModifiers::NONE));

    let diff = app.editor.current().text.to_string();
    assert!(diff.contains("-one"));
    assert!(diff.contains("+three"));
    assert!(!diff.contains("+two"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_diff_n_jumps_to_first_hunk() {
    let dir = init_committed_repo();
    fs::write(dir.join("tracked.txt"), "two\n").expect("rewrite tracked");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('d'), KeyModifiers::NONE));

    assert_eq!(app.editor.current().line_col().0, 0);

    app.handle_key(key(Key::Char('n'), KeyModifiers::NONE));

    assert_eq!(app.editor.current().line_col().0, 2);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_diff_s_stages_only_selected_hunk() {
    let dir = init_committed_multihunk_repo();
    fs::write(
        dir.join("tracked.txt"),
        "l1\nL2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\nl11\nl12\nl13\nl14\nl15\nl16\nl17\nl18\nl19\nl20\nl21\nl22\nl23\nl24\nl25\nl26\nl27\nl28\nl29\nl30\nl31\nl32\nl33\nl34\nl35\nl36\nl37\nL38\nl39\nl40\n",
    )
    .expect("rewrite tracked");
    std::thread::sleep(Duration::from_millis(1100));

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    move_cursor_to_buffer_line_containing(&mut app, "tracked.txt");
    app.handle_key(key(Key::Char('d'), KeyModifiers::NONE));
    assert!(app.editor.current().is_git_diff_mode());
    move_cursor_to_buffer_line_containing(&mut app, "-l2");
    app.stage_git_diff_current_hunk();

    let cached = Command::new("git")
        .args(["diff", "--cached", "--", "tracked.txt"])
        .current_dir(&dir)
        .output()
        .expect("git cached diff");
    let cached = String::from_utf8_lossy(&cached.stdout);
    assert!(cached.contains("-l2"));
    assert!(cached.contains("+L2"));
    assert!(!cached.contains("-l38"));

    let unstaged = Command::new("git")
        .args(["diff", "--", "tracked.txt"])
        .current_dir(&dir)
        .output()
        .expect("git unstaged diff");
    let unstaged = String::from_utf8_lossy(&unstaged.stdout);
    assert!(!unstaged.contains("-l2"));
    assert!(unstaged.contains("-l38"));
    assert!(unstaged.contains("+L38"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_diff_u_unstages_only_selected_hunk() {
    let dir = init_committed_multihunk_repo();
    fs::write(
        dir.join("tracked.txt"),
        "l1\nL2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\nl11\nl12\nl13\nl14\nl15\nl16\nl17\nl18\nl19\nl20\nl21\nl22\nl23\nl24\nl25\nl26\nl27\nl28\nl29\nl30\nl31\nl32\nl33\nl34\nl35\nl36\nl37\nL38\nl39\nl40\n",
    )
    .expect("rewrite tracked");
    std::thread::sleep(Duration::from_millis(1100));

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    move_cursor_to_buffer_line_containing(&mut app, "tracked.txt");
    app.handle_key(key(Key::Char('s'), KeyModifiers::NONE));
    std::thread::sleep(Duration::from_millis(1100));
    app.handle_key(key(Key::Char('g'), KeyModifiers::NONE));
    move_cursor_to_buffer_line_containing(&mut app, "tracked.txt");
    app.preview_git_status_current_item();
    assert!(app.editor.current().is_git_diff_mode());
    move_cursor_to_buffer_line_containing(&mut app, "-l2");
    app.unstage_git_diff_current_hunk();
    assert_eq!(app.status, "Unstaged current hunk");

    let cached = Command::new("git")
        .args(["diff", "--cached", "--", "tracked.txt"])
        .current_dir(&dir)
        .output()
        .expect("git cached diff");
    let cached = String::from_utf8_lossy(&cached.stdout);
    assert!(!cached.contains("-l2"), "cached diff:\n{cached}");
    assert!(cached.contains("-l38"), "cached diff:\n{cached}");
    assert!(cached.contains("+L38"), "cached diff:\n{cached}");

    let unstaged = Command::new("git")
        .args(["diff", "--", "tracked.txt"])
        .current_dir(&dir)
        .output()
        .expect("git unstaged diff");
    let unstaged = String::from_utf8_lossy(&unstaged.stdout);
    assert!(unstaged.contains("-l2"), "unstaged diff:\n{unstaged}");
    assert!(unstaged.contains("+L2"), "unstaged diff:\n{unstaged}");
    assert!(!unstaged.contains("-l38"), "unstaged diff:\n{unstaged}");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_diff_k_discards_only_selected_hunk_after_confirmation() {
    let dir = init_committed_multihunk_repo();
    fs::write(
        dir.join("tracked.txt"),
        "l1\nL2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\nl11\nl12\nl13\nl14\nl15\nl16\nl17\nl18\nl19\nl20\nl21\nl22\nl23\nl24\nl25\nl26\nl27\nl28\nl29\nl30\nl31\nl32\nl33\nl34\nl35\nl36\nl37\nL38\nl39\nl40\n",
    )
    .expect("rewrite tracked");
    std::thread::sleep(Duration::from_millis(1100));

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::F(6), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('d'), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('n'), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('k'), KeyModifiers::NONE));

    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmGitOperation)
    );

    app.handle_key(key(Key::Char('y'), KeyModifiers::NONE));

    assert_eq!(
        fs::read_to_string(dir.join("tracked.txt")).expect("tracked after hunk discard"),
        "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\nl11\nl12\nl13\nl14\nl15\nl16\nl17\nl18\nl19\nl20\nl21\nl22\nl23\nl24\nl25\nl26\nl27\nl28\nl29\nl30\nl31\nl32\nl33\nl34\nl35\nl36\nl37\nL38\nl39\nl40\n"
    );

    let unstaged = Command::new("git")
        .args(["diff", "--", "tracked.txt"])
        .current_dir(&dir)
        .output()
        .expect("git unstaged diff");
    let unstaged = String::from_utf8_lossy(&unstaged.stdout);
    assert!(!unstaged.contains("-l2"));
    assert!(unstaged.contains("-l38"));
    assert!(unstaged.contains("+L38"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn copy_to_system_clipboard_command_uses_selection() {
    let copied = Rc::new(RefCell::new(Vec::new()));
    let pasted = Rc::new(RefCell::new(Ok(String::new())));
    let mut app = App::new().expect("app");
    app.system_clipboard = Box::new(StubSystemClipboard {
        copied: copied.clone(),
        pasted,
    });
    app.editor.current_mut().text = Rope::from_str("hello world");
    app.editor.current_mut().set_primary_selection(0, 5);

    app.run_command(CommandId::CopyToSystemClipboard);

    assert_eq!(copied.borrow().as_slice(), &[String::from("hello")]);
    assert_eq!(app.clipboard.text.text, "hello");
}

#[test]
fn command_picker_copies_unicode_selection_without_changing_editor_state() {
    let copied = Rc::new(RefCell::new(Vec::new()));
    let mut app = App::new().unwrap();
    app.system_clipboard = Box::new(StubSystemClipboard {
        copied: copied.clone(),
        pasted: Rc::new(RefCell::new(Ok(String::new()))),
    });
    app.editor.current_mut().text = Rope::from_str("prefix é🙂\nselected\nsuffix");
    app.editor.current_mut().set_primary_selection(7, 18);
    let before = app.editor.current().text.clone();
    let selections = app.editor.current().selection_ranges();
    app.handle_key(key(Key::F(4), KeyModifiers::NONE));
    for ch in "copy-to-system-clipboard".chars() {
        app.handle_key(key(Key::Char(ch), KeyModifiers::NONE));
    }
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    assert_eq!(copied.borrow().as_slice(), &["é🙂\nselected".to_string()]);
    assert_eq!(app.focus, Focus::Editor);
    assert!(
        app.status
            .starts_with("Copied 11 chars to system clipboard")
    );
    assert_eq!(app.editor.current().text, before);
    assert_eq!(app.editor.current().selection_ranges(), selections);
}

#[test]
fn system_clipboard_command_reports_failures_and_preserves_internal_clipboard() {
    struct Unavailable;
    impl SystemClipboard for Unavailable {
        fn write_text(&self, _: &str) -> io::Result<()> {
            Err(io::Error::other("cannot connect to desktop clipboard"))
        }
        fn read_text(&self) -> io::Result<String> {
            unreachable!()
        }
    }
    let mut app = App::new().unwrap();
    app.system_clipboard = Box::new(Unavailable);
    app.editor.current_mut().text = Rope::from_str("new text");
    app.clipboard.text.set_plain("previous clipboard".into());
    app.run_command(CommandId::CopyToSystemClipboard);
    assert_eq!(app.clipboard.text.text, "previous clipboard");
    assert_eq!(
        app.status,
        "System clipboard copy failed: cannot connect to desktop clipboard"
    );
}

#[test]
fn paste_from_system_clipboard_command_inserts_text() {
    let copied = Rc::new(RefCell::new(Vec::new()));
    let pasted = Rc::new(RefCell::new(Ok(String::from("from-system"))));
    let mut app = App::new().expect("app");
    app.system_clipboard = Box::new(StubSystemClipboard { copied, pasted });
    app.editor.current_mut().text = Rope::from_str("abc");
    app.editor.current_mut().set_cursor_line_col(0, 3);

    app.run_command(CommandId::PasteFromSystemClipboard);

    assert_eq!(app.editor.current().text.to_string(), "abcfrom-system");
    assert_eq!(app.clipboard.text.text, "from-system");
}

#[test]
fn multi_cursor_copy_paste_uses_per_cursor_segments() {
    let mut app = App::new().expect("app");
    app.editor.current_mut().text = Rope::from_str("abc\ndef");
    app.editor.current_mut().set_cursor_line_col(0, 0);
    assert!(app.editor.current_mut().add_cursor_below());
    app.editor.current_mut().move_right(true);
    app.editor.current_mut().move_right(true);

    app.copy_selection();

    assert_eq!(app.clipboard.text.text, "ab\nde");

    app.editor.current_mut().delete_selections();
    app.editor.current_mut().set_cursors(0, vec![2]);
    app.paste_clipboard();

    assert_eq!(app.editor.current().text.to_string(), "abc\ndef");
}

#[test]
fn multi_cursor_cut_paste_uses_per_cursor_segments() {
    let mut app = App::new().expect("app");
    app.editor.current_mut().text = Rope::from_str("abc\ndef");
    app.editor.current_mut().set_cursor_line_col(0, 0);
    assert!(app.editor.current_mut().add_cursor_below());
    app.editor.current_mut().move_right(true);
    app.editor.current_mut().move_right(true);

    app.cut_selection();

    assert_eq!(app.editor.current().text.to_string(), "c\nf");
    assert_eq!(app.clipboard.text.text, "ab\nde");

    app.editor.current_mut().set_cursors(0, vec![2]);
    app.paste_clipboard();

    assert_eq!(app.editor.current().text.to_string(), "abc\ndef");
}

#[test]
fn terminal_buffer_skips_inline_lsp_refresh_work() {
    let mut app = App::new().expect("app");
    app.inline_lsp.path = Some(PathBuf::from("main.rs"));
    app.inline_lsp.diagnostics = vec![DiagnosticItem {
        line: 0,
        col: 0,
        severity: 1,
        message: "stale".to_string(),
    }];
    app.editor.current_mut().major_mode = MajorMode::Terminal(crate::editor::TerminalState {
        shell_name: "sh".to_string(),
        exited: false,
        last_update: None,
    });

    let should_refresh = app.editor.current().is_text_mode()
        || app.inline_lsp.pending_hint_request_id.is_some()
        || !app.inline_lsp.diagnostics.is_empty()
        || !app.inline_lsp.inlay_hints.is_empty();

    assert!(should_refresh);
    app.refresh_inline_lsp_state(false);
    assert!(app.inline_lsp.diagnostics.is_empty());

    let should_refresh = app.editor.current().is_text_mode()
        || app.inline_lsp.pending_hint_request_id.is_some()
        || !app.inline_lsp.diagnostics.is_empty()
        || !app.inline_lsp.inlay_hints.is_empty();

    assert!(!should_refresh);
}

#[test]
fn updating_pane_viewport_size_avoids_redundant_state_changes() {
    let mut app = App::new().expect("app");
    app.update_pane_viewport_size(0, 12, 40);

    assert_eq!(app.viewport_rows, 12);
    assert_eq!(app.primary_pane.viewport_rows, 12);
    assert_eq!(app.primary_pane.viewport_cols, 40);

    app.update_pane_viewport_size(0, 12, 40);

    assert_eq!(app.primary_pane.viewport_rows, 12);
    assert_eq!(app.primary_pane.viewport_cols, 40);
}

#[test]
fn markdown_single_quote_does_not_autopair() {
    let mut app = App::new().expect("app");
    let buffer = app.editor.current_mut();
    buffer.path = Some(PathBuf::from("notes.md"));
    buffer.text = Rope::new();
    buffer.cursor = 0;

    app.handle_key(key(Key::Char('\''), KeyModifiers::NONE));

    assert_eq!(app.editor.current().text.to_string(), "'");
    assert_eq!(app.editor.current().cursor, 1);
}

#[test]
fn markdown_files_do_not_auto_start_lsp() {
    let path = PathBuf::from("notes.md");
    assert_eq!(App::preferred_lsp_command_for_path(&path), None);
}

#[test]
fn ctrl_alt_quote_opens_jump_line_prompt() {
    let mut app = App::new().expect("app");

    app.handle_key(key(
        Key::Char('\''),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));

    assert_eq!(app.focus, Focus::Minibuffer(MinibufferMode::JumpCharHint));
    assert!(app.jump_is_line_mode());
}

#[test]
fn leader_shift_n_cycles_line_number_modes() {
    let mut app = App::new().expect("app");
    assert_eq!(app.line_number_mode(), LineNumberMode::None);

    app.handle_key(key(
        Key::Char('c'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    app.handle_key(key(Key::Char('n'), KeyModifiers::SHIFT));
    assert_eq!(app.line_number_mode(), LineNumberMode::Relative);

    app.handle_key(key(
        Key::Char('c'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    app.handle_key(key(Key::Char('n'), KeyModifiers::SHIFT));
    assert_eq!(app.line_number_mode(), LineNumberMode::Absolute);

    app.handle_key(key(
        Key::Char('c'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    app.handle_key(key(Key::Char('n'), KeyModifiers::SHIFT));
    assert_eq!(app.line_number_mode(), LineNumberMode::None);
}

#[test]
fn leader_ctrl_alt_n_opens_file_at_point() {
    let tmp = unique_tmp_dir();
    let note_dir = tmp.join("notes");
    fs::create_dir_all(&note_dir).expect("mkdir notes");
    let current = note_dir.join("index.md");
    let target = note_dir.join("todo.md");
    fs::write(&current, "see todo.md next\n").expect("write current");
    fs::write(&target, "task\n").expect("write target");

    let mut app = App::new().expect("app");
    app.root_dir = tmp.clone();
    app.open_path(&current).expect("open current");
    app.editor.current_mut().set_cursor_line_col(0, 5);

    app.handle_key(key(
        Key::Char('c'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    app.handle_key(key(
        Key::Char('n'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));

    assert_eq!(app.editor.current().path.as_deref(), Some(target.as_path()));
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn leader_ctrl_alt_n_falls_back_to_absolute_suffix_search() {
    let tmp = unique_tmp_dir();
    let current_dir = tmp.join("current");
    let target_dir = tmp.join("archive").join("notes");
    fs::create_dir_all(&current_dir).expect("mkdir current");
    fs::create_dir_all(&target_dir).expect("mkdir target");
    let current = current_dir.join("index.md");
    let target = target_dir.join("todo.md");
    fs::write(&current, "see todo.md later\n").expect("write current");
    fs::write(&target, "task\n").expect("write target");

    let mut app = App::new().expect("app");
    app.root_dir = tmp.clone();
    app.open_path(&current).expect("open current");
    app.editor.current_mut().set_cursor_line_col(0, 5);

    app.handle_key(key(
        Key::Char('c'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    app.handle_key(key(
        Key::Char('n'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));

    assert_eq!(app.editor.current().path.as_deref(), Some(target.as_path()));
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn leader_home_moves_to_first_non_whitespace_column() {
    let mut app = App::new().expect("app");
    app.editor.current_mut().text = Rope::from_str("    hello\n");
    app.editor.current_mut().set_cursor_line_col(0, 0);

    app.handle_key(key(
        Key::Char('c'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    app.handle_key(key(Key::Home, KeyModifiers::NONE));

    assert_eq!(app.editor.current().line_col(), (0, 4));
}

#[test]
fn ctrl_alt_z_comments_current_python_line_with_hash() {
    let mut app = App::new().expect("app");
    app.editor.current_mut().path = Some(PathBuf::from("main.py"));
    app.editor.current_mut().text = Rope::from_str("    print('x')\n");
    app.editor.current_mut().set_cursor_line_col(0, 4);

    app.handle_key(key(
        Key::Char('z'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));

    assert_eq!(app.editor.current().text.to_string(), "    # print('x')\n");
    assert_eq!(app.editor.current().line_col(), (0, 6));

    app.handle_key(key(
        Key::Char('z'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    assert_eq!(app.editor.current().text.to_string(), "    print('x')\n");
    assert_eq!(app.editor.current().line_col(), (0, 4));
}

#[test]
fn crlf_comment_and_avy_keep_typing_on_the_target_line() {
    let mut app = App::new().expect("app");
    app.editor.current_mut().path = Some(PathBuf::from("windows.PY"));
    app.editor.current_mut().text = Rope::from_str("first\r\n    second\rthird\r\n");
    app.editor.current_mut().set_cursor_line_col(1, 4);
    app.update_pane_viewport_size(0, 10, 78);
    app.handle_key(key(
        Key::Char('z'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    assert_eq!(app.editor.current().line_col(), (1, 6));
    app.handle_key(key(Key::Char('X'), KeyModifiers::NONE));
    assert_eq!(
        app.editor.current().text.to_string(),
        "first\r\n    # Xsecond\rthird\r\n"
    );

    app.handle_key(key(Key::Char(';'), KeyModifiers::ALT));
    app.handle_key(key(Key::Char('t'), KeyModifiers::NONE));
    let target = app
        .filtered_jump_targets()
        .into_iter()
        .find(|target| target.line == 2)
        .expect("third line");
    for ch in target.hint.chars() {
        app.handle_key(key(Key::Char(ch), KeyModifiers::NONE));
    }
    assert_eq!(app.editor.current().line_col(), (2, 0));
    app.handle_key(key(Key::Char('Y'), KeyModifiers::NONE));
    assert_eq!(
        app.editor.current().text.to_string(),
        "first\r\n    # Xsecond\rYthird\r\n"
    );
    let buffer = app.editor.current();
    app.syntax.request_buffer(buffer, Some("PY"));
    app.syntax.wait_for_idle();
    let mut terminal = Terminal::new(TestBackend::new(80, 12)).expect("terminal");
    terminal
        .draw(|frame| crate::ui::draw(frame, &mut app))
        .expect("draw");
    let row = terminal.backend().buffer().content[160..240]
        .iter()
        .map(|cell| cell.symbol())
        .collect::<String>();
    assert!(
        row.contains("Ythird"),
        "the visible third row must match the typing target: {row:?}"
    );
}

#[test]
fn comment_current_line_is_available_from_the_command_picker() {
    let mut app = App::new().expect("app");
    app.handle_key(key(Key::F(4), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('c'), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('o'), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('m'), KeyModifiers::NONE));

    assert!(
        app.minibuffer
            .candidates
            .iter()
            .any(|candidate| candidate.label == "comment-current-line")
    );
}

#[test]
fn consult_find_uses_the_current_files_git_repository_root() {
    let tmp = unique_tmp_dir();
    let repo = tmp.join("repo");
    let nested = repo.join("nested");
    fs::create_dir_all(&nested).expect("mkdir");
    Command::new("git")
        .args(["init", "--quiet", repo.to_str().expect("repo path")])
        .status()
        .expect("git init");
    let current = nested.join("current.txt");
    let sibling = repo.join("sibling.txt");
    fs::write(&current, "current\n").expect("write current");
    fs::write(&sibling, "sibling\n").expect("write sibling");

    let mut app = App::new_with_initial_path(Some(current)).expect("app");
    app.root_dir = tmp.clone();
    app.request_project_file_walk(nested.clone());
    assert_eq!(
        app.repository_root_cache.get(&nested),
        Some(&Some(repo.clone()))
    );
    let paths = app.project_file_paths();

    assert!(paths.contains(&sibling));
    assert!(paths.iter().all(|path| path.starts_with(&repo)));
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn ctrl_alt_z_comments_unknown_file_type_with_hash_fallback() {
    let mut app = App::new().expect("app");
    app.editor.current_mut().path = Some(PathBuf::from("notes.unknown"));
    app.editor.current_mut().text = Rope::from_str("hello\n");
    app.editor.current_mut().set_cursor_line_col(0, 0);

    app.handle_key(key(
        Key::Char('z'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));

    assert_eq!(app.editor.current().text.to_string(), "# hello\n");
}

fn text_app(name: &str, text: &str) -> App {
    let mut app = App::new().expect("app");
    app.editor.current_mut().path = Some(PathBuf::from(name));
    app.editor.current_mut().text = Rope::from_str(text);
    app.editor.current_mut().set_cursor_line_col(0, 0);
    app
}

#[test]
fn ctrl_shift_d_duplicates_the_current_line_and_follows_the_cursor() {
    let mut app = text_app("main.rs", "alpha\nbeta\n");
    app.editor.current_mut().set_cursor_line_col(0, 2);

    app.handle_key(key(
        Key::Char('D'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    ));

    assert_eq!(
        app.editor.current().text.to_string(),
        "alpha\nalpha\nbeta\n"
    );
    assert_eq!(app.editor.current().line_col(), (1, 2));
    assert_eq!(app.status, "Duplicated 1 line(s)");
}

#[test]
fn ctrl_shift_k_deletes_the_selected_lines_as_one_undo_step() {
    let mut app = text_app("main.rs", "a\nb\nc\n");
    app.editor.current_mut().set_primary_selection(0, 3);

    app.handle_key(key(
        Key::Char('K'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    ));

    assert_eq!(app.editor.current().text.to_string(), "c\n");
    assert_eq!(app.status, "Deleted 2 line(s)");

    assert!(app.editor.current_mut().undo());
    assert_eq!(app.editor.current().text.to_string(), "a\nb\nc\n");
}

#[test]
fn alt_shift_arrows_move_lines_without_adding_cursors() {
    let mut app = text_app("main.rs", "one\ntwo\nthree\n");
    app.editor.current_mut().set_cursor_line_col(0, 1);

    app.handle_key(key(Key::Down, KeyModifiers::ALT | KeyModifiers::SHIFT));

    assert_eq!(app.editor.current().text.to_string(), "two\none\nthree\n");
    assert_eq!(app.editor.current().line_col(), (1, 1));
    assert!(app.editor.current().secondary_cursors().is_empty());

    app.handle_key(key(Key::Up, KeyModifiers::ALT | KeyModifiers::SHIFT));

    assert_eq!(app.editor.current().text.to_string(), "one\ntwo\nthree\n");
    assert_eq!(app.editor.current().line_col(), (0, 1));
}

#[test]
fn alt_arrows_without_shift_still_add_cursors() {
    let mut app = text_app("main.rs", "one\ntwo\n");

    app.handle_key(key(Key::Down, KeyModifiers::ALT));

    assert_eq!(app.editor.current().text.to_string(), "one\ntwo\n");
    assert_eq!(app.editor.current().secondary_cursors().len(), 1);
}

#[test]
fn move_line_refuses_to_leave_the_buffer_and_reports_it() {
    let mut app = text_app("main.rs", "one\ntwo\n");

    app.handle_key(key(Key::Up, KeyModifiers::ALT | KeyModifiers::SHIFT));

    assert_eq!(app.editor.current().text.to_string(), "one\ntwo\n");
    assert_eq!(app.status, "Already at the first line");
}

#[test]
fn tab_indents_and_shift_tab_dedents_the_selected_region() {
    let mut app = text_app("main.rs", "fn main() {\nbody();\n}\n");
    let len = app.editor.current().len_chars();
    app.editor.current_mut().set_primary_selection(0, len);

    app.handle_key(key(Key::Tab, KeyModifiers::NONE));

    assert_eq!(
        app.editor.current().text.to_string(),
        "    fn main() {\n    body();\n    }\n"
    );
    assert_eq!(app.status, "Indented 3 line(s)");

    app.handle_key(key(Key::BackTab, KeyModifiers::SHIFT));

    assert_eq!(
        app.editor.current().text.to_string(),
        "fn main() {\nbody();\n}\n"
    );
    assert_eq!(app.status, "Dedented 3 line(s)");
}

#[test]
fn tab_without_a_selection_still_inserts_a_tab_character() {
    let mut app = text_app("main.rs", "abc\n");
    app.editor.current_mut().set_cursor_line_col(0, 0);

    app.handle_key(key(Key::Tab, KeyModifiers::NONE));

    assert_eq!(app.editor.current().text.to_string(), "\tabc\n");
}

#[test]
fn enter_and_structural_indent_use_local_style_in_a_large_buffer() {
    let original = format!("\told_style\n{}target {{", "  local_style\n".repeat(10_000));
    let mut app = text_app("main.rs", &original);
    let start = app.editor.current().text.line_to_char(10_001);
    let end = app.editor.current().len_chars();
    app.editor.current_mut().set_primary_selection(start, end);

    app.handle_key(key(Key::Tab, KeyModifiers::NONE));
    assert_eq!(
        app.editor.current().text.slice(start..).to_string(),
        "  target {"
    );
    app.handle_key(key(Key::BackTab, KeyModifiers::SHIFT));
    assert_eq!(
        app.editor.current().text.slice(start..).to_string(),
        "target {"
    );

    app.editor.current_mut().clear_selection();
    app.editor
        .current_mut()
        .set_cursor_line_col(10_001, usize::MAX);
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    assert_eq!(
        app.editor.current().text.slice(start..).to_string(),
        "target {\n  "
    );
}

#[test]
fn consult_find_debounces_caches_and_cancels_previews_then_promotes_on_accept() {
    let dir = unique_tmp_dir();
    let first = dir.join("a.txt");
    let second = dir.join("b.txt");
    fs::write(&first, "first preview\n").expect("write first");
    fs::write(&second, "second preview\n").expect("write second");
    let mut app = App::new().expect("app");
    app.root_dir = dir.clone();
    app.project_files_cache = Some(vec![first.clone(), second.clone()]);
    let origin = app.editor.current().id;
    app.open_find_file_picker();
    assert_eq!(
        app.editor.current().id,
        origin,
        "input only schedules a preview"
    );
    assert!(app.find_preview_buffer_id.is_none());
    app.service_previews(Instant::now() + Duration::from_secs(1));
    assert_eq!(app.editor.current().text.to_string(), "first preview\n");

    app.minibuffer.selected = 2;
    app.apply_minibuffer_preview(MinibufferMode::FindFile);
    app.service_previews(Instant::now() + Duration::from_secs(1));
    assert_eq!(app.editor.current().text.to_string(), "second preview\n");
    fs::remove_file(&first).expect("remove first");
    app.minibuffer.selected = 1;
    app.apply_minibuffer_preview(MinibufferMode::FindFile);
    assert_eq!(
        app.editor.current().text.to_string(),
        "first preview\n",
        "returning uses the cached Rope without rereading"
    );
    app.handle_key(key(Key::Esc, KeyModifiers::NONE));
    assert_eq!(app.editor.current().id, origin);
    assert_eq!(app.editor.buffers.len(), 1);

    app.open_find_file_picker();
    app.minibuffer.selected = 2;
    app.apply_minibuffer_preview(MinibufferMode::FindFile);
    app.service_previews(Instant::now() + Duration::from_secs(1));
    let preview_id = app.editor.current().id;
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    assert_eq!(app.focus, Focus::Editor);
    assert_eq!(app.editor.current().id, preview_id);
    assert_eq!(app.editor.current().path.as_ref(), Some(&second));
    assert!(app.find_preview_buffer_id.is_none());
    assert_eq!(app.editor.current().text.to_string(), "second preview\n");
    fs::remove_dir_all(dir).expect("cleanup");
}

#[test]
fn cancelling_consult_find_preserves_a_preview_that_was_edited() {
    let dir = unique_tmp_dir();
    let path = dir.join("a.txt");
    fs::write(&path, "original").expect("write");
    let mut app = App::new().expect("app");
    app.root_dir = dir.clone();
    app.project_files_cache = Some(vec![path]);
    let origin = app.editor.current().id;
    app.open_find_file_picker();
    app.service_previews(Instant::now() + Duration::from_secs(1));
    let preview_id = app.editor.current().id;
    app.editor.current_mut().insert_str("edited ");
    app.handle_key(key(Key::Esc, KeyModifiers::NONE));
    assert_eq!(app.editor.current().id, origin);
    let index = app
        .editor
        .find_buffer_index_by_id(preview_id)
        .expect("edited preview kept");
    assert!(app.editor.buffers[index].dirty);
    assert_eq!(
        app.editor.buffers[index].text.to_string(),
        "edited original"
    );
    fs::remove_dir_all(dir).expect("cleanup");
}

#[test]
fn ctrl_alt_z_toggles_comments_for_a_selected_region() {
    let mut app = text_app("main.rs", "a\nb\nc\n");
    app.editor.current_mut().set_primary_selection(0, 4);

    app.handle_key(key(
        Key::Char('z'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));

    assert_eq!(app.editor.current().text.to_string(), "// a\n// b\nc\n");
    assert_eq!(app.status, "Commented 2 line(s)");

    app.handle_key(key(
        Key::Char('z'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));

    assert_eq!(app.editor.current().text.to_string(), "a\nb\nc\n");
    assert_eq!(app.status, "Uncommented 2 line(s)");
}

#[test]
fn structural_line_commands_are_available_from_the_command_list() {
    let mut app = text_app("main.rs", "alpha\n");

    app.run_command(CommandId::DuplicateLine);
    assert_eq!(app.editor.current().text.to_string(), "alpha\nalpha\n");
    assert_eq!(app.focus, Focus::Editor);

    app.run_command(CommandId::MoveLineDown);
    assert_eq!(app.editor.current().text.to_string(), "alpha\nalpha\n");

    app.run_command(CommandId::DeleteLine);
    assert_eq!(app.editor.current().text.to_string(), "alpha\n");
}

#[test]
fn structural_line_commands_refuse_non_text_buffers() {
    let mut app = App::new().expect("app");
    app.editor.current_mut().major_mode = MajorMode::Terminal(crate::editor::TerminalState {
        shell_name: "sh".to_string(),
        exited: false,
        last_update: None,
    });
    let before = app.editor.current().text.to_string();

    app.run_command(CommandId::DuplicateLine);

    assert_eq!(app.editor.current().text.to_string(), before);
    assert_eq!(app.status, "Current buffer is not a text buffer");
}

#[test]
fn debounced_lsp_change_sends_latest_buffer_state_once_flushed() {
    let mut app = App::new().expect("app");
    let path = PathBuf::from("notes.md");
    app.editor.current_mut().path = Some(path.clone());
    app.editor.current_mut().text = Rope::from_str("a");
    app.editor.current_mut().cursor = 1;

    app.editor.current_mut().insert_char('b');
    app.on_current_buffer_changed();
    app.editor.current_mut().insert_char('c');
    app.on_current_buffer_changed();

    assert!(app.lsp.last_did_change().is_none());

    app.flush_pending_lsp_changes(true);

    let Some((changed_path, version, changed_text)) = app.lsp.last_did_change() else {
        panic!("expected debounced change to flush");
    };
    assert_eq!(changed_path, path);
    assert_eq!(version, 3);
    assert_eq!(changed_text, "abc");
}

#[test]
fn project_file_cache_prevents_rewalk_until_invalidated() {
    let tmp = unique_tmp_dir();
    let first = tmp.join("first.txt");
    fs::write(&first, "one").expect("write first");

    let mut app = App::new().expect("app");
    app.root_dir = tmp.clone();
    app.project_files_cache = None;

    let initial = app.project_file_paths();
    assert_eq!(initial.len(), 1);

    let second = tmp.join("second.txt");
    fs::write(&second, "two").expect("write second");

    let cached = app.project_file_paths();
    assert_eq!(cached.len(), 1);

    app.project_files_cache = None;
    let refreshed = app.project_file_paths();
    assert_eq!(refreshed.len(), 2);

    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn terminal_command_opens_terminal_buffer() {
    let mut app = App::new().expect("app");
    let cwd = app.root_dir.clone();
    #[cfg(windows)]
    let command = crate::app::terminal::TerminalCommand::Program {
        program: "cmd".to_string(),
        args: vec!["/C".to_string(), "echo ready".to_string()],
    };
    #[cfg(not(windows))]
    let command = crate::app::terminal::TerminalCommand::Program {
        program: "sh".to_string(),
        args: vec!["-lc".to_string(), "printf 'ready\\r\\n'".to_string()],
    };

    app.open_terminal(command, cwd).expect("open terminal");

    assert!(matches!(
        app.editor.current().major_mode,
        MajorMode::Terminal(_)
    ));
    assert!(app.editor.current().name.starts_with("*terminal:"));
}

#[test]
fn terminal_cell_grid_is_independent_from_editor_pane_viewport() {
    let mut app = App::new().expect("app");
    app.open_terminal(
        crate::app::terminal::TerminalCommand::Program {
            program: if cfg!(windows) { "cmd" } else { "sh" }.to_string(),
            args: if cfg!(windows) {
                vec!["/C".to_string(), "echo ready".to_string()]
            } else {
                vec!["-lc".to_string(), "printf ready".to_string()]
            },
        },
        app.root_dir.clone(),
    )
    .expect("open terminal");

    let buffer = app.editor.current();
    let buffer_id = buffer.id;
    let revision = buffer.text_revision;
    let initial_grid = app
        .terminal_grid_for_frontend(buffer_id)
        .expect("terminal grid");

    assert!(app.report_frontend_viewport(0, buffer_id, revision, 0, 0, 8, 20));
    assert_eq!(app.frontend_panes()[0].rows, 8);
    assert_eq!(app.frontend_panes()[0].columns, 20);
    assert_eq!(
        app.terminal_grid_for_frontend(buffer_id),
        Some(initial_grid)
    );

    assert!(app.report_frontend_terminal_grid(0, buffer_id, revision, 7, 33));
    assert_eq!(app.frontend_panes()[0].rows, 8);
    assert_eq!(app.frontend_panes()[0].columns, 20);
    assert_eq!(app.terminal_grid_for_frontend(buffer_id), Some((7, 33)));
}

#[test]
fn terminal_command_uses_current_file_directory() {
    let tmp = unique_tmp_dir();
    let nested = tmp.join("nested");
    fs::create_dir_all(&nested).expect("create nested dir");
    let file_path = nested.join("note.md");
    fs::write(&file_path, "hello\n").expect("write file");

    let mut app = App::new().expect("app");
    app.editor.current_mut().path = Some(file_path);

    #[cfg(windows)]
    let command = crate::app::terminal::TerminalCommand::Program {
        program: "cmd".to_string(),
        args: vec!["/C".to_string(), "echo ready".to_string()],
    };
    #[cfg(not(windows))]
    let command = crate::app::terminal::TerminalCommand::Program {
        program: "sh".to_string(),
        args: vec!["-lc".to_string(), "printf 'ready\\r\\n'".to_string()],
    };

    app.open_terminal_from_command(command)
        .expect("open terminal from file buffer");

    assert_eq!(
        app.status,
        format!("Opened terminal in {}", nested.display())
    );
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn quit_prompts_before_closing_live_terminal() {
    let mut app = App::new().expect("app");
    app.open_terminal_from_command(crate::app::terminal::TerminalCommand::DefaultShell)
        .expect("open terminal");

    app.request_quit();

    assert!(app.running);
    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmQuitTerminal)
    );

    app.resolve_quit_terminal_confirmation(false);
    assert!(app.running);
    assert_eq!(app.focus, Focus::Editor);
}

#[test]
fn confirmed_quit_finalizes_shared_resources_once() {
    let mut app = App::new().expect("app");
    app.use_frontend_clipboard();
    assert!(app.request_frontend_clipboard_paste());
    assert!(!app.take_clipboard_requests().is_empty());
    assert!(app.request_frontend_clipboard_paste());
    app.syntax.request_buffer(app.editor.current(), Some("rs"));

    app.request_quit();
    assert!(!app.running);
    assert!(!app.shutdown_complete);
    let update = app.service_step();

    assert!(!update.running);
    assert!(app.shutdown_complete);
    assert!(app.syntax.is_shutdown());
    assert!(app.lsp.current_command().is_none());
    assert!(app.take_clipboard_requests().is_empty());
    assert!(app.project_search_inflight.is_none());
    assert!(app.project_search_pending.is_none());
    let second = app.service_step();
    assert!(!second.running);
    assert!(!second.needs_redraw);
}

#[test]
fn cancelled_quit_keeps_services_running() {
    let mut app = App::new().expect("app");
    app.editor.current_mut().dirty = true;
    app.request_quit();
    app.resolve_quit_save_confirmation('c');
    let update = app.service_step();
    assert!(update.running);
    assert!(!app.shutdown_complete);
    assert!(!app.syntax.is_shutdown());
}

#[test]
fn shutdown_stops_live_terminal_and_joins_reader() {
    let mut app = App::new().expect("app");
    app.open_terminal_from_command(crate::app::terminal::TerminalCommand::DefaultShell)
        .expect("open terminal");
    assert_eq!(app.terminal_sessions.len(), 1);
    app.finalize_shutdown();
    assert!(app.terminal_sessions.is_empty());
    assert!(app.shutdown_complete);
    app.finalize_shutdown();
}

#[test]
fn kill_buffer_flow_prompts_before_closing_live_terminal() {
    let mut app = App::new().expect("app");
    app.open_terminal_from_command(crate::app::terminal::TerminalCommand::DefaultShell)
        .expect("open terminal");
    let terminal_id = app.editor.current().id;

    app.begin_kill_buffer_flow(vec![terminal_id]);

    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmKillTerminal)
    );

    app.resolve_kill_terminal_confirmation('n');
    assert_eq!(app.focus, Focus::Editor);
    assert!(app.editor.find_buffer_index_by_id(terminal_id).is_some());
}

#[cfg(not(windows))]
fn pump_terminal_until_lines(app: &mut App, buffer_id: usize, wanted: usize) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        app.poll_terminal_sessions();
        if app
            .terminal_line_count_for_buffer(buffer_id)
            .unwrap_or_default()
            >= wanted
        {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

#[test]
fn terminal_scrollback_consumes_keys_instead_of_forwarding_them_to_the_pty() {
    let mut app = App::new().expect("app");
    app.open_terminal_from_command(crate::app::terminal::TerminalCommand::DefaultShell)
        .expect("open terminal");

    app.enter_terminal_scrollback();

    assert!(app.terminal_scrollback_is_active());
    assert_eq!(app.status, TERMINAL_SCROLLBACK_HINT);

    // Navigation and unmapped keys are handled by the editor, not sent to the
    // shell; the scrollback hint is re-shown for anything unmapped.
    for code in [
        Key::Up,
        Key::Down,
        Key::PageUp,
        Key::PageDown,
        Key::Home,
        Key::End,
        Key::Char('x'),
    ] {
        app.handle_key(key(code, KeyModifiers::NONE));
        assert!(
            app.terminal_scrollback_is_active(),
            "{code:?} left scrollback"
        );
    }
    assert_eq!(app.status, TERMINAL_SCROLLBACK_HINT);

    app.handle_key(key(Key::Esc, KeyModifiers::NONE));

    assert!(!app.terminal_scrollback_is_active());
    assert_eq!(app.status, "Terminal live input");

    // Back in live mode the same key is routed to the PTY instead.
    app.handle_key(key(Key::Char('x'), KeyModifiers::NONE));
    assert_ne!(app.status, TERMINAL_SCROLLBACK_HINT);
}

#[test]
fn terminal_scrollback_leaves_reserved_editor_keys_working() {
    let mut app = App::new().expect("app");
    app.open_terminal_from_command(crate::app::terminal::TerminalCommand::DefaultShell)
        .expect("open terminal");
    app.enter_terminal_scrollback();

    app.handle_key(key(Key::Char('q'), KeyModifiers::CONTROL));

    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmQuitTerminal)
    );
    app.resolve_quit_terminal_confirmation(false);
}

#[test]
fn terminal_scrollback_and_copy_require_a_terminal_buffer() {
    let mut app = App::new().expect("app");

    app.run_command(CommandId::TerminalScrollback);

    assert!(!app.terminal_scrollback_is_active());
    assert_eq!(app.status, "Current buffer is not a terminal buffer");

    app.run_command(CommandId::TerminalCopyScreen);

    assert_eq!(app.status, "Current buffer is not a terminal buffer");
}

#[test]
fn frontend_terminal_pointer_updates_scrollback_and_rejects_stale_state() {
    let mut app = App::new().expect("app");
    app.open_terminal_from_command(crate::app::terminal::TerminalCommand::DefaultShell)
        .expect("open terminal");
    let buffer_id = app.editor.current().id;
    let revision = app.editor.current().text_revision;
    assert!(app.report_frontend_viewport(0, buffer_id, revision, 0, 0, 12, 40));
    app.enter_terminal_scrollback();

    assert!(app.place_terminal_scrollback_cursor(buffer_id, revision, 0, false));
    assert_eq!(
        app.terminal_scrollback_selection_for_frontend(buffer_id),
        Some((0, 0))
    );
    assert!(app.place_terminal_scrollback_cursor(buffer_id, revision, 0, true));
    assert_eq!(
        app.terminal_scrollback_selection_for_frontend(buffer_id),
        Some((0, 0))
    );
    assert!(!app.place_terminal_scrollback_cursor(buffer_id, revision.wrapping_add(1), 0, false));
}

#[test]
fn cold_find_file_walk_populates_candidates_asynchronously_without_stale_roots() {
    let root = unique_tmp_dir();
    fs::write(root.join("alpha.rs"), "fn alpha() {}\n").expect("write alpha");
    fs::write(root.join("beta.txt"), "beta\n").expect("write beta");
    let mut app = App::new().expect("app");
    app.root_dir = root.clone();
    app.project_files_cache = None;
    app.project_find_cache = None;
    app.focus = Focus::Minibuffer(MinibufferMode::FindFile);
    app.minibuffer.prompt = "consult-find ".into();

    let first = app.find_file_candidates();

    // Test workers run inline, while production schedules a worker and fills the
    // same minibuffer candidate list when its generation-checked event arrives.
    assert!(first.is_empty());
    assert!(
        app.minibuffer
            .candidates
            .iter()
            .any(|candidate| candidate.label == "alpha.rs")
    );
    assert!(
        app.minibuffer
            .candidates
            .iter()
            .any(|candidate| candidate.label == "beta.txt")
    );

    let stale_generation = app.project_find_generation.wrapping_sub(1);
    assert!(!app.apply_project_files_result(
        stale_generation,
        root.clone(),
        root.clone(),
        Vec::new(),
    ));
    fs::remove_dir_all(root).expect("remove temp dir");
}

/// Opens a terminal that prints `l1`, `l2`, `l3` and waits for the output,
/// with a stub OS clipboard installed. Returns the terminal buffer id.
#[cfg(not(windows))]
fn open_three_line_terminal(app: &mut App, copied: Rc<RefCell<Vec<String>>>) -> usize {
    app.system_clipboard = Box::new(StubSystemClipboard {
        copied,
        pasted: Rc::new(RefCell::new(Ok(String::new()))),
    });
    // No frame is drawn in tests, so the viewport size has to be set by hand.
    app.viewport_rows = 5;
    let cwd = app.root_dir.clone();
    app.open_terminal(
        crate::app::terminal::TerminalCommand::Program {
            program: "sh".to_string(),
            args: vec![
                "-c".to_string(),
                "printf 'l1\\r\\nl2\\r\\nl3\\r\\n'".to_string(),
            ],
        },
        cwd,
    )
    .expect("open terminal");
    let buffer_id = app.editor.current().id;
    assert!(
        pump_terminal_until_lines(app, buffer_id, 4),
        "terminal never produced the expected output"
    );
    buffer_id
}

#[cfg(not(windows))]
#[test]
fn terminal_scrollback_selection_copies_rows_to_both_clipboards() {
    let copied = Rc::new(RefCell::new(Vec::new()));
    let mut app = App::new().expect("app");
    let buffer_id = open_three_line_terminal(&mut app, copied.clone());

    app.enter_terminal_scrollback();
    app.handle_key(key(Key::Home, KeyModifiers::NONE));
    app.handle_key(key(Key::Char('v'), KeyModifiers::NONE));
    app.handle_key(key(Key::Down, KeyModifiers::NONE));
    app.handle_key(key(Key::Down, KeyModifiers::NONE));

    assert_eq!(app.terminal_scrollback_selection(buffer_id), Some((0, 2)));

    app.handle_key(key(Key::Char('c'), KeyModifiers::NONE));

    assert_eq!(app.clipboard.text.text, "l1\nl2\nl3");
    assert_eq!(copied.borrow().as_slice(), &[String::from("l1\nl2\nl3")]);
    assert_eq!(app.status, "Copied 3 terminal line(s)");
}

#[cfg(not(windows))]
#[test]
fn ctrl_shift_c_without_a_selection_copies_the_visible_terminal_screen() {
    let copied = Rc::new(RefCell::new(Vec::new()));
    let mut app = App::new().expect("app");
    open_three_line_terminal(&mut app, copied.clone());

    app.handle_key(key(
        Key::Char('C'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    ));

    // Trailing blank rows of the visible screen are trimmed off.
    assert_eq!(app.clipboard.text.text, "l1\nl2\nl3");
    assert_eq!(copied.borrow().as_slice(), &[String::from("l1\nl2\nl3")]);
    assert_eq!(app.status, "Copied 3 terminal line(s)");
    assert!(!app.terminal_scrollback_is_active());
}

#[cfg(not(windows))]
#[test]
fn terminal_scrollback_cursor_row_alone_is_not_treated_as_a_selection() {
    let copied = Rc::new(RefCell::new(Vec::new()));
    let mut app = App::new().expect("app");
    let buffer_id = open_three_line_terminal(&mut app, copied.clone());

    app.enter_terminal_scrollback();
    app.handle_key(key(Key::Home, KeyModifiers::NONE));
    // The cursor row is highlighted, but nothing is anchored yet.
    assert_eq!(app.terminal_scrollback_selection(buffer_id), Some((0, 0)));

    app.handle_key(key(Key::Char('c'), KeyModifiers::NONE));

    assert_eq!(app.clipboard.text.text, "l1\nl2\nl3");
}

#[test]
fn git_gutter_marks_modified_and_added_lines_for_tracked_files() {
    let dir = init_committed_repo();
    let path = dir.join("tracked.txt");

    let mut app = App::new().expect("app");
    app.open_path(&path).expect("open tracked file");
    let buffer_id = app.editor.current().id;

    app.refresh_git_gutter();

    // Tracked and unchanged: the gutter column exists but stays blank.
    assert!(app.has_git_gutter(buffer_id));
    assert!(
        app.git_gutter_marks(buffer_id)
            .expect("neutral gutter cache")
            .is_empty()
    );
    let marks = app.git_gutter_row_marks(buffer_id, 0, 2);
    assert_eq!(marks, vec![None, None]);

    app.editor.current_mut().replace_text("ONE\ntwo\n", true);
    // The refresh is debounced; clear the throttle so the test does not sleep.
    app.git_gutter_last_request = None;
    app.refresh_git_gutter();

    let marks = app.git_gutter_row_marks(buffer_id, 0, 3);
    assert_eq!(marks[0], Some(GutterMark::Modified));
    assert_eq!(marks[1], Some(GutterMark::Added));
    assert_eq!(marks[2], None);
    let neutral = app.git_gutter_marks(buffer_id).expect("neutral markers");
    assert_eq!(neutral.get(&0), Some(&GutterMark::Modified));
    assert_eq!(neutral.get(&1), Some(&GutterMark::Added));

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_gutter_marks_the_seam_left_by_deleted_lines() {
    let dir = init_committed_repo();
    let path = dir.join("tracked.txt");
    fs::write(&path, "one\ntwo\nthree\n").expect("extend tracked");
    run_git(&dir, &["commit", "-am", "grow"]);

    let mut app = App::new().expect("app");
    app.open_path(&path).expect("open tracked file");
    let buffer_id = app.editor.current().id;
    app.editor.current_mut().replace_text("one\nthree\n", true);

    app.refresh_git_gutter();

    let marks = app.git_gutter_row_marks(buffer_id, 0, 2);
    assert_eq!(marks[0], Some(GutterMark::Deleted));
    assert_eq!(marks[1], None);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_gutter_cache_is_invalidated_and_recomputed() {
    let dir = init_committed_repo();
    let path = dir.join("tracked.txt");

    let mut app = App::new().expect("app");
    app.open_path(&path).expect("open tracked file");
    let buffer_id = app.editor.current().id;
    app.refresh_git_gutter();
    assert!(app.has_git_gutter(buffer_id));

    // Git operations move the baseline, so the cache is dropped wholesale.
    app.invalidate_git_gutter_cache();
    assert!(!app.has_git_gutter(buffer_id));

    app.refresh_git_gutter();
    assert!(app.has_git_gutter(buffer_id));

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_gutter_command_toggles_the_gutter_off_and_on() {
    let dir = init_committed_repo();
    let path = dir.join("tracked.txt");

    let mut app = App::new().expect("app");
    app.open_path(&path).expect("open tracked file");
    let buffer_id = app.editor.current().id;
    app.refresh_git_gutter();
    assert!(app.has_git_gutter(buffer_id));

    app.run_command(CommandId::GitGutter);

    assert_eq!(app.status, "Git gutter disabled");
    assert!(app.git_gutter_marks(buffer_id).is_none());
    assert!(!app.has_git_gutter(buffer_id));
    assert!(app.git_gutter_row_marks(buffer_id, 0, 4).is_empty());

    app.run_command(CommandId::GitGutter);
    app.refresh_git_gutter();

    assert_eq!(app.status, "Git gutter enabled");
    assert!(app.has_git_gutter(buffer_id));

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_gutter_is_absent_for_untracked_files() {
    let dir = init_committed_repo();
    let path = dir.join("untracked.txt");
    fs::write(&path, "hello\n").expect("write untracked file");

    let mut app = App::new().expect("app");
    app.open_path(&path).expect("open untracked file");
    let buffer_id = app.editor.current().id;

    app.refresh_git_gutter();

    assert!(!app.has_git_gutter(buffer_id));
    assert!(app.git_gutter_row_marks(buffer_id, 0, 4).is_empty());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_gutter_is_never_computed_for_non_text_buffers() {
    let mut app = App::new().expect("app");
    app.editor.current_mut().major_mode = MajorMode::Terminal(crate::editor::TerminalState {
        shell_name: "sh".to_string(),
        exited: false,
        last_update: None,
    });
    let buffer_id = app.editor.current().id;

    app.refresh_git_gutter();

    assert!(!app.has_git_gutter(buffer_id));
    assert!(app.git_gutter_row_marks(buffer_id, 0, 4).is_empty());
}

#[test]
fn project_search_returns_matches_and_caches_the_walked_file_list() {
    let tmp = unique_tmp_dir();
    fs::write(tmp.join("hay.txt"), "nothing\nneedle here\n").expect("write hay");
    fs::write(tmp.join("chaff.txt"), "nothing\n").expect("write chaff");

    let mut app = App::new().expect("app");
    app.root_dir = tmp.clone();
    app.minibuffer.input = "needle".to_string();

    let results = app.ripgrep_candidates();

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].label, "hay.txt:2");
    assert_eq!(results[0].annotation, "needle here");
    let CandidateAction::Ripgrep { path, line, col } = &results[0].action else {
        panic!("expected a ripgrep candidate");
    };
    assert!(path.ends_with("hay.txt"));
    assert_eq!((*line, *col), (2, 1));

    // The background walk feeds the shared project file cache.
    let cached = app.project_files_cache.clone().expect("file cache");
    assert!(cached.iter().any(|path| path.ends_with("chaff.txt")));
    // A repeated query is served straight from the result cache.
    assert_eq!(app.ripgrep_candidates().len(), 1);

    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn project_search_queues_only_the_newest_query_while_one_is_in_flight() {
    let mut app = App::new().expect("app");
    app.project_search_inflight = Some("ne".to_string());

    app.request_project_search("nee".to_string());
    app.request_project_search("need".to_string());
    app.request_project_search("needl".to_string());

    assert_eq!(app.project_search_inflight.as_deref(), Some("ne"));
    assert_eq!(app.project_search_pending.as_deref(), Some("needl"));
}

#[test]
fn stale_project_search_results_never_overwrite_newer_ones() {
    let mut app = App::new().expect("app");
    app.ripgrep_cache_query = Some("fresh".to_string());
    app.ripgrep_cache_results = vec![Candidate {
        label: "kept".to_string(),
        annotation: String::new(),
        action: CandidateAction::File(PathBuf::from("kept.txt")),
    }];
    let root = app.root_dir.clone();
    let stale_generation = app.project_search_generation.wrapping_sub(1);

    let applied = app.apply_project_search_result(
        stale_generation,
        "stale".to_string(),
        root,
        ProjectSearchOutcome {
            files: Vec::new(),
            results: Vec::new(),
        },
    );

    assert!(!applied);
    assert_eq!(app.ripgrep_cache_query.as_deref(), Some("fresh"));
    assert_eq!(app.ripgrep_cache_results.len(), 1);
}

#[test]
fn project_search_invalidation_cancels_in_flight_and_pending_queries() {
    let mut app = App::new().expect("app");
    app.project_search_inflight = Some("old".to_string());
    app.project_search_pending = Some("older".to_string());
    app.ripgrep_cache_query = Some("old".to_string());
    let generation = app.project_search_generation;

    app.invalidate_ripgrep_cache();

    assert!(app.project_search_inflight.is_none());
    assert!(app.project_search_pending.is_none());
    assert!(app.ripgrep_cache_query.is_none());
    assert!(app.ripgrep_cache_results.is_empty());
    assert_ne!(app.project_search_generation, generation);
}

#[test]
fn quit_prompts_for_each_unsaved_buffer() {
    let mut app = App::new().expect("app");
    let id = app.editor.alloc_id();
    let mut b = Buffer::empty_for_path(id, PathBuf::from("two.rs"));
    b.dirty = true;
    let idx = app.editor.add_buffer(b);
    app.editor.current_mut().dirty = true;
    app.switch_current_buffer(idx, true);

    app.request_quit();
    assert!(app.running);
    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmQuitSave)
    );

    app.resolve_quit_save_confirmation('n');
    assert!(app.running);
    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmQuitSave)
    );

    app.resolve_quit_save_confirmation('n');
    assert!(!app.running);
    assert_eq!(app.focus, Focus::Editor);
}

#[test]
fn quit_save_all_shortcut_saves_and_exits() {
    let tmp = unique_tmp_dir();
    let p1 = tmp.join("one.rs");
    let p2 = tmp.join("two.rs");
    fs::write(&p1, "").expect("write p1");
    fs::write(&p2, "").expect("write p2");

    let mut app = App::new().expect("app");
    {
        let b = app.editor.current_mut();
        b.path = Some(p1.clone());
        b.text = Rope::from_str("first\n");
        b.dirty = true;
    }
    let id2 = app.editor.alloc_id();
    let mut b2 = Buffer::empty_for_path(id2, p2.clone());
    b2.text = Rope::from_str("second\n");
    b2.dirty = true;
    app.editor.add_buffer(b2);

    app.request_quit();
    app.resolve_quit_save_confirmation('a');

    assert!(!app.running);
    assert!(!app.editor.buffers.iter().any(|b| b.dirty));
    assert_eq!(fs::read_to_string(&p1).expect("read p1"), "first\n");
    assert_eq!(fs::read_to_string(&p2).expect("read p2"), "second\n");
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn buffer_close_picker_closes_tagged_and_skips_dirty() {
    let mut app = App::new().expect("app");

    let id1 = app.editor.alloc_id();
    let mut b1 = Buffer::empty_for_path(id1, PathBuf::from("one.rs"));
    b1.dirty = false;
    app.editor.add_buffer(b1);

    let id2 = app.editor.alloc_id();
    let mut b2 = Buffer::empty_for_path(id2, PathBuf::from("two.rs"));
    b2.dirty = true;
    app.editor.add_buffer(b2);

    app.buffer_close_tagged.insert(id1);
    app.buffer_close_tagged.insert(id2);
    app.minibuffer.selected = 0;
    app.close_tagged_or_selected_buffers();

    assert!(app.editor.find_buffer_index_by_id(id1).is_none());
    assert!(app.editor.find_buffer_index_by_id(id2).is_some());
}

#[test]
fn force_close_confirmation_closes_dirty_tagged_buffers() {
    let mut app = App::new().expect("app");
    let id = app.editor.alloc_id();
    let mut b = Buffer::empty_for_path(id, PathBuf::from("dirty.rs"));
    b.dirty = true;
    app.editor.add_buffer(b);
    app.open_buffer_close_picker();
    app.buffer_close_tagged.insert(id);

    app.request_force_close_tagged_buffers();
    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmForceCloseBuffers)
    );
    app.resolve_force_close_confirmation(true);

    assert!(app.editor.find_buffer_index_by_id(id).is_none());
    assert_eq!(app.focus, Focus::Editor);
}

#[test]
fn closing_text_buffer_notifies_lsp_did_close() {
    let mut app = App::new().expect("app");
    let path = PathBuf::from("close-me.rs");
    let id = app.editor.alloc_id();
    app.editor
        .add_buffer(Buffer::empty_for_path(id, path.clone()));

    let (closed, skipped) = app.close_buffers_by_ids(&[id], true);

    assert_eq!(closed, 1);
    assert_eq!(skipped, 0);
    assert_eq!(app.lsp.last_did_close(), Some(path));
}

#[test]
fn buffer_close_picker_lists_current_buffer_first() {
    let mut app = App::new().expect("app");
    let id1 = app.editor.alloc_id();
    let idx1 = app
        .editor
        .add_buffer(Buffer::empty_for_path(id1, PathBuf::from("one.rs")));
    let id2 = app.editor.alloc_id();
    let idx2 = app
        .editor
        .add_buffer(Buffer::empty_for_path(id2, PathBuf::from("two.rs")));
    app.switch_current_buffer(idx2, true);

    app.open_buffer_close_picker();
    let Some(first) = app.minibuffer.candidates.first() else {
        panic!("expected at least one candidate");
    };
    assert!(matches!(first.action, CandidateAction::Buffer(idx) if idx == idx2));
    assert!(
        app.minibuffer.candidates.iter().any(
            |candidate| matches!(candidate.action, CandidateAction::Buffer(idx) if idx == idx1)
        )
    );
}

#[test]
fn split_focus_switches_current_buffer() {
    let mut app = App::new().expect("app");
    let id = app.editor.alloc_id();
    let b = Buffer::empty_for_path(id, PathBuf::from("second.rs"));
    let idx = app.editor.add_buffer(b);
    let second_id = app.editor.buffers[idx].id;
    app.previous_buffer_id = Some(second_id);

    app.open_split(SplitOrientation::Vertical);
    assert_eq!(app.pane_count(), 2);
    let original_id = app.editor.current().id;

    app.move_focus_between_vertical_split();
    assert_eq!(app.editor.current().id, second_id);
    assert_ne!(app.editor.current().id, original_id);
}

#[test]
fn split_lifecycle_keeps_focused_buffer_on_close() {
    let mut app = App::new().expect("app");
    let id = app.editor.alloc_id();
    let b = Buffer::empty_for_path(id, PathBuf::from("second.rs"));
    let idx = app.editor.add_buffer(b);
    let second_id = app.editor.buffers[idx].id;
    app.previous_buffer_id = Some(second_id);

    app.open_split(SplitOrientation::Vertical);
    app.move_focus_between_vertical_split();
    let focused_id = app.editor.current().id;
    app.handle_key(key(Key::F(5), KeyModifiers::NONE));

    assert_eq!(app.pane_count(), 1);
    assert_eq!(app.active_pane(), 0);
    assert_eq!(app.editor.current().id, focused_id);
    assert_eq!(app.editor.current().id, second_id);
    assert_eq!(app.split_orientation(), None);
}

#[test]
fn split_kill_buffer_remaps_panes_to_valid_buffers() {
    let mut app = App::new().expect("app");
    let id2 = app.editor.alloc_id();
    let idx2 = app
        .editor
        .add_buffer(Buffer::empty_for_path(id2, PathBuf::from("two.rs")));
    let two_id = app.editor.buffers[idx2].id;
    let id3 = app.editor.alloc_id();
    app.editor
        .add_buffer(Buffer::empty_for_path(id3, PathBuf::from("three.rs")));
    app.previous_buffer_id = Some(two_id);
    app.open_split(SplitOrientation::Vertical);

    app.move_focus_between_vertical_split();
    let killed_id = app.editor.current().id;
    app.close_buffers_by_ids(&[killed_id], true);

    assert_eq!(app.pane_count(), 2);
    let p0_idx = app.pane_buffer_index(0).expect("pane 0");
    let p1_idx = app.pane_buffer_index(1).expect("pane 1");
    assert_ne!(app.editor.buffers[p0_idx].id, killed_id);
    assert_ne!(app.editor.buffers[p1_idx].id, killed_id);
}

#[test]
fn saving_from_split_persists_current_buffer_and_reopen_sees_saved_text() {
    let tmp = unique_tmp_dir();
    let path = tmp.join("note.md");
    fs::write(&path, "one\n").expect("write");

    let mut app = App::new_with_initial_path(Some(path.clone())).expect("app");
    let other_id = app.editor.alloc_id();
    let other_idx = app
        .editor
        .add_buffer(Buffer::empty_for_path(other_id, PathBuf::from("other.rs")));
    let current_id = app.editor.current().id;
    app.previous_buffer_id = Some(app.editor.buffers[other_idx].id);

    app.open_split(SplitOrientation::Vertical);
    assert_eq!(app.pane_count(), 2);
    assert_eq!(app.editor.current().id, current_id);

    app.editor.current_mut().replace_text("one\ntwo\n", true);
    app.handle_key(key(Key::Char('s'), KeyModifiers::CONTROL));
    assert_eq!(fs::read_to_string(&path).expect("read"), "one\ntwo\n");
    assert!(!app.editor.current().dirty);

    let reopened = App::new_with_initial_path(Some(path.clone())).expect("reopen");
    assert_eq!(reopened.editor.current().text.to_string(), "one\ntwo\n");

    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn kill_buffer_picker_prompts_to_save_dirty_buffers() {
    let mut app = App::new().expect("app");
    let id = app.editor.alloc_id();
    let mut b = Buffer::empty_for_path(id, PathBuf::from("dirty.rs"));
    b.dirty = true;
    app.editor.add_buffer(b);
    app.open_buffer_close_picker();
    app.buffer_close_tagged.insert(id);

    app.close_tagged_or_selected_buffers();
    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmKillBufferSave)
    );
}

#[test]
fn kill_buffer_flow_can_cancel_after_clean_then_dirty() {
    let mut app = App::new().expect("app");
    let clean_id = app.editor.alloc_id();
    let clean = Buffer::empty_for_path(clean_id, PathBuf::from("clean.rs"));
    app.editor.add_buffer(clean);
    let dirty_id = app.editor.alloc_id();
    let mut dirty = Buffer::empty_for_path(dirty_id, PathBuf::from("dirty.rs"));
    dirty.dirty = true;
    app.editor.add_buffer(dirty);

    app.open_buffer_close_picker();
    app.buffer_close_tagged.insert(clean_id);
    app.buffer_close_tagged.insert(dirty_id);
    app.close_tagged_or_selected_buffers();

    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmKillBufferSave)
    );
    app.resolve_kill_buffer_confirmation('c');

    assert!(app.editor.find_buffer_index_by_id(clean_id).is_none());
    assert!(app.editor.find_buffer_index_by_id(dirty_id).is_some());
    assert_eq!(app.focus, Focus::Editor);
    assert!(app.status.contains("after closing 1"));
}

#[test]
fn macro_record_and_playback_replays_edits() {
    let mut app = App::new().expect("app");
    app.editor.current_mut().text = Rope::from_str("");
    app.editor.current_mut().cursor = 0;

    app.handle_key(key(
        Key::Char('v'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    app.handle_key(key(Key::Char('a'), KeyModifiers::NONE));
    app.handle_key(key(
        Key::Char('v'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    app.handle_key(key(
        Key::Char('g'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));

    assert_eq!(app.editor.current().text.to_string(), "aa");
}

#[test]
fn shared_search_macros_and_git_status_keep_multiple_panes_coherent() {
    let tmp = unique_tmp_dir();
    Command::new("git")
        .args(["init", "--quiet", tmp.to_str().expect("repo path")])
        .status()
        .expect("git init");
    let first = tmp.join("first.rs");
    let second = tmp.join("second.rs");
    fs::write(&first, "needle in first\n").expect("write first");
    fs::write(&second, "second\n").expect("write second");

    let mut app = App::new().expect("app");
    app.root_dir = tmp.clone();
    app.open_path(&first).expect("open first");
    let first_id = app.editor.current().id;
    app.open_path(&second).expect("open second");
    let second_id = app.editor.current().id;
    for key in [
        key(Key::Char('c'), KeyModifiers::CONTROL | KeyModifiers::ALT),
        key(Key::Char('v'), KeyModifiers::NONE),
    ] {
        app.handle_key(key);
    }
    assert_eq!(app.frontend_panes().len(), 2);
    assert!(
        app.frontend_panes()
            .iter()
            .any(|pane| pane.buffer_id == first_id)
    );
    assert!(
        app.frontend_panes()
            .iter()
            .any(|pane| pane.buffer_id == second_id)
    );

    app.focus = Focus::Minibuffer(MinibufferMode::Ripgrep);
    app.minibuffer.input = "needle".into();
    app.refresh_candidates(MinibufferMode::Ripgrep);
    assert!(
        app.minibuffer
            .candidates
            .iter()
            .any(|candidate| candidate.label.contains("first.rs"))
    );
    app.focus = Focus::Editor;
    app.handle_key(key(
        Key::Char('v'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    app.handle_key(key(Key::Char('x'), KeyModifiers::NONE));
    app.handle_key(key(
        Key::Char('v'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    app.handle_key(key(
        Key::Char('g'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    assert!(app.editor.buffers.iter().any(|buffer| {
        buffer.path.as_deref() == Some(second.as_path()) && buffer.text.to_string().contains('x')
    }));

    app.start_git_status_refresh(tmp.clone(), true);
    app.service_step();
    let panes = app.frontend_panes();
    assert_eq!(panes.len(), 2);
    assert!(
        panes
            .iter()
            .all(|pane| app.editor.find_buffer_index_by_id(pane.buffer_id).is_some())
    );
    assert!(panes.iter().any(|pane| {
        app.editor
            .find_buffer_index_by_id(pane.buffer_id)
            .is_some_and(|index| app.editor.buffers[index].is_git_status_mode())
    }));

    fs::remove_dir_all(tmp).expect("remove temporary repository");
}

#[test]
fn macro_replay_applies_with_secondary_cursors() {
    let mut app = App::new().expect("app");
    app.editor.current_mut().text = Rope::from_str("xy\nxy\n");
    app.editor.current_mut().set_cursors(0, vec![3]);

    app.handle_key(key(
        Key::Char('v'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    app.handle_key(key(Key::Char('A'), KeyModifiers::SHIFT));
    app.handle_key(key(
        Key::Char('v'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    app.handle_key(key(
        Key::Char('g'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));

    assert_eq!(app.editor.current().text.to_string(), "AAxy\nAAxy\n");
}

#[test]
fn macro_replay_with_minibuffer_events_is_safe() {
    let mut app = App::new().expect("app");
    let before = app.editor.current().text.to_string();

    app.handle_key(key(
        Key::Char('v'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    app.handle_key(key(Key::F(4), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('q'), KeyModifiers::NONE));
    app.handle_key(key(Key::Esc, KeyModifiers::NONE));
    app.handle_key(key(
        Key::Char('v'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    app.handle_key(key(
        Key::Char('g'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));

    assert_eq!(app.focus, Focus::Editor);
    assert_eq!(app.editor.current().text.to_string(), before);
}

#[test]
fn leader_split_bindings_dispatch_correctly() {
    let mut app = App::new().expect("app");
    let id = app.editor.alloc_id();
    let b = Buffer::empty_for_path(id, PathBuf::from("second.rs"));
    let idx = app.editor.add_buffer(b);
    let second_id = app.editor.buffers[idx].id;
    app.previous_buffer_id = Some(second_id);

    app.handle_key(key(
        Key::Char('c'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    app.handle_key(key(Key::Char('h'), KeyModifiers::NONE));
    assert_eq!(app.split_orientation(), Some(SplitOrientation::Horizontal));

    app.handle_key(key(
        Key::Char('c'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    app.handle_key(key(Key::Char('v'), KeyModifiers::NONE));
    assert_eq!(app.split_orientation(), Some(SplitOrientation::Vertical));

    let pane_before = app.active_pane();
    app.handle_key(key(
        Key::Char('c'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    app.handle_key(key(Key::Left, KeyModifiers::NONE));
    assert_ne!(app.active_pane(), pane_before);
}

#[test]
fn opening_command_prompt_preserves_selection() {
    let mut app = App::new().expect("app");
    app.editor.current_mut().text = Rope::from_str("alpha beta");
    app.editor.current_mut().set_primary_selection(0, 5);

    app.handle_key(key(Key::F(4), KeyModifiers::NONE));

    assert_eq!(app.focus, Focus::Minibuffer(MinibufferMode::Command));
    assert_eq!(app.editor.current().primary_selection_range(), Some((0, 5)));
}

#[test]
fn leader_regex_multi_cursor_uses_active_selection() {
    let mut app = App::new().expect("app");
    app.editor.current_mut().text = Rope::from_str("foo bar foo");
    app.editor.current_mut().set_primary_selection(0, 11);

    app.handle_key(key(
        Key::Char('c'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    app.handle_key(key(Key::Char('s'), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('f'), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('o'), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('o'), KeyModifiers::NONE));
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));

    assert_eq!(app.focus, Focus::Editor);
    assert_eq!(app.editor.current().cursor, 0);
    assert_eq!(app.editor.current().secondary_cursors(), &[8]);
    assert_eq!(app.status, "Added 2 cursors from regex");
}

#[test]
fn regex_preview_tracks_input_without_changing_selection_and_clears_on_cancel() {
    let mut app = App::new().unwrap();
    app.editor.current_mut().text = Rope::from_str("éfoo\nfoo\nfoo outside");
    app.editor.current_mut().set_primary_selection(0, 8);
    app.viewport_rows = 1;
    app.set_active_viewport_top(1);
    let id = app.editor.current().id;
    app.open_regex_multi_cursor_prompt();
    for ch in "foo".chars() {
        app.handle_key(key(Key::Char(ch), KeyModifiers::NONE));
    }
    assert_eq!(app.regex_preview_matches(id), &[(5, 8)]);
    assert_eq!(app.editor.current().primary_selection_range(), Some((0, 8)));
    assert!(app.editor.current().secondary_cursors().is_empty());
    app.handle_key(key(Key::Char('['), KeyModifiers::NONE));
    assert!(app.regex_preview_matches(id).is_empty());
    assert_eq!(app.status, "Invalid regex");
    app.handle_key(key(Key::Backspace, KeyModifiers::NONE));
    assert_eq!(app.regex_preview_matches(id), &[(5, 8)]);
    assert!(app.regex_preview_matches(id + 1).is_empty());
    app.handle_key(key(Key::Esc, KeyModifiers::NONE));
    assert!(app.regex_preview_matches(id).is_empty());
    assert_eq!(app.editor.current().primary_selection_range(), Some((0, 8)));
}

#[test]
fn regex_preview_multiline_matches_and_acceptance_use_unicode_positions() {
    let mut app = App::new().unwrap();
    app.editor.current_mut().text = Rope::from_str("éfoo\nbar éfoo\nbar");
    let len = app.editor.current().len_chars();
    app.editor.current_mut().set_primary_selection(0, len);
    let id = app.editor.current().id;
    app.viewport_rows = 10;
    app.open_regex_multi_cursor_prompt();
    for ch in "foo\\nbar".chars() {
        app.handle_key(key(Key::Char(ch), KeyModifiers::NONE));
    }
    assert_eq!(app.regex_preview_matches(id), &[(1, 8), (10, 17)]);
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    assert_eq!(app.editor.current().cursor, 1);
    assert_eq!(app.editor.current().secondary_cursors(), &[10]);
    assert!(app.regex_preview_matches(id).is_empty());
}

#[test]
fn expand_region_selects_each_cursor_then_replaces_as_one_undo_transaction() {
    use crate::frontend::{FrontendCommand, FrontendController};
    let mut app = App::new().unwrap();
    app.editor.current_mut().text = Rope::from_str("alpha one\nbeta two\n");
    app.editor.current_mut().set_cursors(1, vec![11]);
    app.handle_key(key(
        Key::Char('n'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    assert_eq!(
        app.editor.current().selection_ranges(),
        vec![(0, 5), (10, 14)]
    );
    assert_eq!(app.editor.current().secondary_cursors().len(), 1);
    app.dispatch(FrontendCommand::InsertText("X".into()));
    assert_eq!(app.editor.current().text.to_string(), "X one\nX two\n");
    app.editor.current_mut().undo();
    assert_eq!(
        app.editor.current().text.to_string(),
        "alpha one\nbeta two\n"
    );
}

#[test]
fn expand_region_repeatedly_grows_each_selection_and_merges_converging_cursors() {
    let mut app = App::new().unwrap();
    app.editor.current_mut().text = Rope::from_str("one two\n\nthree four\n");
    app.editor.current_mut().set_cursors(1, vec![10]);
    app.expand_region();
    assert_eq!(
        app.editor.current().selection_ranges(),
        vec![(0, 3), (9, 14)]
    );
    app.expand_region();
    assert_eq!(
        app.editor.current().selection_ranges(),
        vec![(0, 8), (9, 20)]
    );
    app.expand_region();
    assert_eq!(app.editor.current().selection_ranges(), vec![(0, 20)]);
    assert!(app.editor.current().secondary_cursors().is_empty());
}

#[test]
fn semantic_expansion_keeps_cursors_without_matching_regions() {
    let mut app = App::new().unwrap();
    app.editor.current_mut().path = Some(PathBuf::from("regions.rs"));
    app.editor.current_mut().text = Rope::from_str("// outside\nfn alpha() {}\nfn beta() {}\n");
    app.editor.current_mut().set_cursors(14, vec![1, 28]);
    app.expand_region_semantic(SemanticExpandTarget::Function);
    assert_eq!(
        app.editor.current().selection_ranges(),
        vec![(11, 24), (25, 37)]
    );
    assert_eq!(app.editor.current().secondary_cursors().len(), 2);
    assert!(app.editor.current().secondary_cursors().contains(&1));
}

#[test]
fn expansion_preserves_a_cursor_with_no_larger_region() {
    let mut app = App::new().unwrap();
    app.editor.current_mut().text = Rope::from_str("alpha beta");
    app.editor.current_mut().set_cursors(10, vec![1]);
    app.editor
        .current_mut()
        .apply_expanded_regions(&[Some((0, 10)), None]);
    app.expand_region();
    assert_eq!(
        app.editor.current().selection_ranges(),
        vec![(0, 5), (0, 10)]
    );
    assert_eq!(app.editor.current().cursor, 10);
    assert_eq!(app.editor.current().secondary_cursors(), &[5]);
}

#[test]
fn leader_shift_s_adds_cursor_for_each_selected_line() {
    let mut app = App::new().expect("app");
    app.editor.current_mut().text = Rope::from_str("aa\nbb\ncc");
    app.editor.current_mut().set_primary_selection(0, 8);

    app.handle_key(key(
        Key::Char('c'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    app.handle_key(key(Key::Char('S'), KeyModifiers::SHIFT));

    let mut lines = vec![
        app.editor
            .current()
            .line_col_for_cursor(app.editor.current().cursor)
            .0,
    ];
    lines.extend(
        app.editor
            .current()
            .secondary_cursors()
            .iter()
            .map(|&cursor| app.editor.current().line_col_for_cursor(cursor).0),
    );
    lines.sort_unstable();
    assert_eq!(lines, vec![0, 1, 2]);
    assert_eq!(app.status, "Added 3 cursors from selection lines");
}

#[test]
fn ctrl_alt_n_triggers_expand_region() {
    let mut app = App::new().expect("app");
    app.editor.current_mut().text = Rope::from_str("hello world");
    app.editor.current_mut().cursor = 1;

    app.handle_key(key(
        Key::Char('n'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));

    assert!(app.editor.current().primary_selection_range().is_some());
}

#[test]
fn ctrl_alt_d_opens_consult_mark() {
    let mut app = App::new().expect("app");

    app.handle_key(key(
        Key::Char('d'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));

    assert_eq!(app.focus, Focus::Minibuffer(MinibufferMode::MarkPicker));
    assert_eq!(app.minibuffer.prompt, "consult-mark ");
}

#[test]
fn consult_mark_pushes_current_position_before_jump() {
    let mut app = App::new().expect("app");
    app.editor.current_mut().text = Rope::from_str("one\ntwo\nthree\n");
    app.editor.current_mut().cursor = 8;
    app.editor.current_mut().mark_ring = vec![1];

    app.execute_candidate(CandidateAction::Mark(1));

    assert_eq!(app.editor.current().cursor, 1);
    assert_eq!(app.editor.current().mark_ring, vec![1, 8]);
}

#[test]
fn tab_inserts_literal_tab_character() {
    let mut app = App::new().expect("app");
    app.editor.current_mut().text = Rope::from_str("ab");
    app.editor.current_mut().cursor = 1;

    app.handle_key(key(Key::Tab, KeyModifiers::NONE));

    assert_eq!(app.editor.current().text.to_string(), "a\tb");
    assert_eq!(app.editor.current().cursor, 2);
}

#[test]
fn jump_line_pushes_current_position_before_jump() {
    let mut app = App::new().expect("app");
    app.editor.current_mut().text = Rope::from_str("one\ntwo\nthree\n");
    app.editor.current_mut().set_cursor_line_col(0, 1);
    app.update_viewport_rows(10);
    let origin = app.editor.current().cursor;

    app.open_jump_line_prompt();
    let current_line = app.editor.current().line_col().0;
    let target = app
        .filtered_jump_targets()
        .into_iter()
        .find(|target| target.line != current_line)
        .expect("non-current line jump target");
    let target_line = target.line;
    app.jump_to_target(&target);

    assert_eq!(app.editor.current().line_col().0, target_line);
    assert_eq!(app.editor.current().mark_ring, vec![origin]);
}

#[test]
fn jump_char_does_not_push_mark() {
    let mut app = App::new().expect("app");
    app.editor.current_mut().text = Rope::from_str("alpha beta gamma\n");
    app.editor.current_mut().cursor = 0;

    app.open_jump_hint_prompt('g');
    let target = app
        .filtered_jump_targets()
        .into_iter()
        .next()
        .expect("char jump target");
    app.jump_to_target(&target);

    assert!(app.editor.current().mark_ring.is_empty());
}

#[test]
fn consult_ripgrep_pushes_mark_on_origin_buffer() {
    let tmp = unique_tmp_dir();
    let origin = tmp.join("origin.rs");
    let dest = tmp.join("dest.rs");
    fs::write(&origin, "alpha\nbeta\n").expect("write origin");
    fs::write(&dest, "one\ntwo\n").expect("write dest");

    let mut app = App::new().expect("app");
    app.open_path(&origin).expect("open origin");
    let origin_idx = app.editor.current_buffer;
    app.editor.current_mut().cursor = 4;

    app.execute_candidate(CandidateAction::Ripgrep {
        path: dest.clone(),
        line: 2,
        col: 1,
    });

    assert_eq!(app.editor.buffers[origin_idx].mark_ring, vec![4]);
    assert_eq!(app.editor.current().path.as_deref(), Some(dest.as_path()));
    assert_eq!(app.editor.current().line_col(), (1, 0));
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn lsp_goto_definition_pushes_mark_on_origin_buffer() {
    let tmp = unique_tmp_dir();
    let origin = tmp.join("origin.rs");
    let dest = tmp.join("dest.rs");
    fs::write(&origin, "fn main() {\n    target();\n}\n").expect("write origin");
    fs::write(&dest, "fn target() {}\n").expect("write dest");

    let mut app = App::new().expect("app");
    app.open_path(&origin).expect("open origin");
    let origin_idx = app.editor.current_buffer;
    app.editor.current_mut().set_cursor_line_col(1, 4);
    let origin_cursor = app.editor.current().cursor;

    app.lsp.set_mock_goto_definition(Ok(Some(GotoLocation {
        path: dest.clone(),
        line: 0,
        col: 3,
    })));

    app.lsp_goto_definition();

    assert_eq!(
        app.editor.buffers[origin_idx].mark_ring,
        vec![origin_cursor]
    );
    assert_eq!(app.editor.current().path.as_deref(), Some(dest.as_path()));
    assert_eq!(app.editor.current().line_col(), (0, 3));
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn delayed_hover_is_discarded_after_typing_or_cursor_movement() {
    let mut app = App::new().unwrap();
    app.editor.current_mut().replace_text("abc\n", false);
    let pending = lsp_requests::PendingNavigation::new(&app, 100, false);
    app.pending_lsp_navigation = Some(pending);
    app.handle_key(key(Key::Char('x'), KeyModifiers::NONE));
    app.lsp
        .set_test_hover_reply(100, Ok(Some("obsolete".into())));
    assert!(!app.poll_lsp_navigation());
    assert!(app.hover_overlay.is_none());
    assert!(app.editor.current().text.to_string().contains('x'));

    app.pending_lsp_navigation = Some(lsp_requests::PendingNavigation::new(&app, 101, false));
    // Returning to the same cursor still invalidates the earlier request.
    app.handle_key(key(Key::Right, KeyModifiers::NONE));
    app.handle_key(key(Key::Left, KeyModifiers::NONE));
    app.lsp
        .set_test_hover_reply(101, Ok(Some("obsolete".into())));
    assert!(!app.poll_lsp_navigation());
    assert!(app.hover_overlay.is_none());
}

#[test]
fn delayed_definition_does_not_navigate_after_the_origin_buffer_changes() {
    let mut app = App::new().unwrap();
    let origin = app.editor.current().id;
    app.pending_lsp_navigation = Some(lsp_requests::PendingNavigation::new(&app, 100, true));
    let id = app.editor.alloc_id();
    let index = app.editor.add_buffer(Buffer::scratch(id));
    app.switch_current_buffer(index, true);
    app.lsp.set_test_definition_reply(
        100,
        Ok(Some(GotoLocation {
            path: PathBuf::from("should-not-open.txt"),
            line: 0,
            col: 0,
        })),
    );
    assert!(!app.poll_lsp_navigation());
    assert_eq!(app.editor.current().id, id);
    assert!(
        app.editor
            .buffers
            .iter()
            .all(|buffer| buffer.mark_ring.is_empty())
    );
    assert!(app.editor.buffers.iter().any(|buffer| buffer.id == origin));
}

#[test]
fn delayed_hover_applies_only_to_its_current_origin() {
    let mut app = App::new().unwrap();
    app.pending_lsp_navigation = Some(lsp_requests::PendingNavigation::new(&app, 100, false));
    app.lsp
        .set_test_hover_reply(100, Ok(Some("current hover".into())));
    assert!(app.poll_lsp_navigation());
    assert_eq!(
        app.hover_overlay.as_deref(),
        Some(&["current hover".to_string()][..])
    );
}

#[test]
fn asynchronous_definition_file_load_places_utf16_target_and_rejects_changed_origins() {
    for cancelled in [false, true] {
        let mut app = App::new().unwrap();
        app.editor
            .current_mut()
            .replace_text("origin text\n", false);
        let origin = app.editor.current().id;
        let path = PathBuf::from("definition-target.txt");
        let id = app.editor.alloc_id();
        let mut buffer = Buffer::empty_for_path(id, path.clone());
        buffer.replace_text("a😀target\n", false);
        app.file_open_generation = 1;
        app.pending_file_open_paths.insert(path.clone(), 1);
        app.pending_definition_target = Some(lsp_requests::DefinitionTarget {
            generation: 1,
            origin: lsp_requests::Origin::new(&app),
            location: GotoLocation {
                path: path.clone(),
                line: 0,
                col: 3,
            },
        });
        if cancelled {
            app.handle_key(key(Key::Right, KeyModifiers::NONE));
        }
        assert!(app.apply_file_open_result(1, id, origin, path, Ok(buffer)));
        if cancelled {
            assert_eq!(app.editor.current().id, origin);
            assert_eq!(app.editor.current().line_col(), (0, 1));
        } else {
            assert_eq!(app.editor.current().id, id);
            assert_eq!(app.editor.current().line_col(), (0, 2));
        }
    }
}

#[test]
fn lsp_diagnostic_jump_pushes_mark_before_move() {
    let tmp = unique_tmp_dir();
    let path = tmp.join("diag.rs");
    fs::write(&path, "first\nsecond\nthird\n").expect("write file");

    let mut app = App::new().expect("app");
    app.open_path(&path).expect("open file");
    app.editor.current_mut().set_cursor_line_col(0, 0);
    let origin_cursor = app.editor.current().cursor;
    app.lsp.set_test_diagnostics(
        &path,
        vec![DiagnosticItem {
            line: 2,
            col: 1,
            severity: 1,
            message: "problem".to_string(),
        }],
    );

    app.lsp_diag_jump(true);

    assert_eq!(app.editor.current().mark_ring, vec![origin_cursor]);
    assert_eq!(app.editor.current().line_col(), (2, 1));
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn move_line_end_scrolls_horizontally_to_keep_cursor_visible() {
    let mut app = App::new().expect("app");
    app.editor.current_mut().text =
        Rope::from_str("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789\n");
    app.update_pane_viewport_size(0, 10, 12);

    app.editor.current_mut().move_line_end(false);
    app.ensure_cursor_visible();

    let (_, cursor_col) = app.editor.current().line_col();
    let viewport_left = app.active_viewport_left();
    let viewport_cols = app.active_viewport_cols();
    assert!(viewport_left > 0);
    assert!(cursor_col >= viewport_left);
    assert!(cursor_col < viewport_left + viewport_cols);
}

#[test]
fn leader_question_opens_buffer_specific_help_popup() {
    let mut app = App::new().expect("app");

    app.handle_key(key(
        Key::Char('c'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    app.handle_key(key(Key::Char('?'), KeyModifiers::NONE));

    assert!(app.is_leader_popup_visible());
    assert!(
        app.leader_popup_entries()
            .iter()
            .any(|entry| entry.contains("?"))
    );
    assert!(
        app.leader_popup_entries()
            .iter()
            .any(|entry| entry.contains("regex-cursor"))
    );
}

#[test]
fn query_replace_collects_matches_and_replaces_after_confirmation() {
    let mut app = App::new().expect("app");
    app.editor.current_mut().text = Rope::from_str("alpha beta alpha\n");

    app.run_command(CommandId::QueryReplace);
    for ch in "alpha".chars() {
        app.handle_key(key(Key::Char(ch), KeyModifiers::NONE));
    }
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    for ch in "omega".chars() {
        app.handle_key(key(Key::Char(ch), KeyModifiers::NONE));
    }
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));

    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::QueryReplaceConfirm)
    );
    assert_eq!(app.query_replace_matches().len(), 2);
    assert!(app.status.contains("Found 2 matches"));

    app.handle_key(key(Key::Char('y'), KeyModifiers::NONE));

    assert_eq!(app.editor.current().text.to_string(), "omega beta omega\n");
    assert_eq!(app.query_replace_matches().len(), 0);
}

#[test]
fn leader_ctrl_v_opens_query_replace_prompt() {
    let mut app = App::new().expect("app");

    app.handle_key(key(
        Key::Char('c'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    app.handle_key(key(Key::Char('v'), KeyModifiers::CONTROL));

    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::QueryReplaceSearch)
    );
}

#[test]
fn leader_percent_selects_entire_buffer() {
    let mut app = App::new().expect("app");
    app.editor.current_mut().text = Rope::from_str("one\ntwo\n");

    app.handle_key(key(
        Key::Char('c'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    app.handle_key(key(Key::Char('%'), KeyModifiers::NONE));

    assert_eq!(
        app.editor.current().primary_selection_range(),
        Some((0, app.editor.current().len_chars()))
    );
}

#[test]
fn leader_x_opens_expand_region_submenu() {
    let mut app = App::new().expect("app");

    app.handle_key(key(
        Key::Char('c'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    app.handle_key(key(Key::Char('x'), KeyModifiers::NONE));

    assert!(app.is_leader_popup_visible());
    assert_eq!(app.leader_popup_title(), "Leader x");
    assert!(
        app.leader_popup_entries()
            .iter()
            .any(|entry| entry.contains("function"))
    );
}

#[test]
fn leader_popup_transitions_to_expand_submenu_entries() {
    let mut app = App::new().expect("app");
    app.handle_key(key(
        Key::Char('c'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    assert!(
        app.leader_popup_entries()
            .iter()
            .any(|entry| entry.contains("find-file"))
    );

    app.handle_key(key(Key::Char('x'), KeyModifiers::NONE));
    let entries = app.leader_popup_entries();
    assert_eq!(app.leader_popup_title(), "Leader x");
    assert!(
        entries
            .iter()
            .any(|entry| entry.contains("expand function"))
    );
    assert!(!entries.iter().any(|entry| entry.contains("find-file")));
}

#[test]
fn git_status_rejects_stale_async_results() {
    let mut app = App::new().expect("app");
    app.git_status_generation = 2;
    app.git_status_loading = true;
    let snapshot = crate::app::git_status::GitStatusSnapshot {
        repo_root: PathBuf::from("/stale"),
        branch: Some("old".to_string()),
        rows: vec![crate::editor::GitStatusRow::Header("stale".to_string())],
    };

    assert!(!app.apply_git_status_result(1, Ok(snapshot)));
    assert!(app.git_status_loading);
    assert!(
        !app.editor
            .buffers
            .iter()
            .any(|buffer| buffer.name.contains("stale"))
    );
}

#[test]
fn git_status_result_does_not_resurrect_closed_or_abandoned_open() {
    let mut app = App::new().expect("app");
    let origin_id = app.editor.current().id;
    app.git_status_generation = 1;
    app.git_status_loading = true;
    app.git_status_request = Some(GitStatusRefreshRequest {
        path: PathBuf::from("/repo"),
        opening: true,
        origin_buffer_id: origin_id,
        origin_focus: Focus::Editor,
        success_status: None,
        expanded_sections: Default::default(),
    });
    let other_id = app.editor.alloc_id();
    app.editor
        .buffers
        .push(crate::editor::Buffer::empty_for_path(
            other_id,
            PathBuf::from("other"),
        ));
    app.switch_current_buffer(1, false);

    let snapshot = crate::app::git_status::GitStatusSnapshot {
        repo_root: PathBuf::from("/repo"),
        branch: Some("main".to_string()),
        rows: vec![crate::editor::GitStatusRow::Header("fresh".to_string())],
    };
    assert!(app.apply_git_status_result(1, Ok(snapshot)));
    assert_eq!(app.editor.current().id, other_id);
    assert!(
        !app.editor
            .buffers
            .iter()
            .any(|buffer| buffer.is_git_status_mode())
    );
}

#[test]
fn git_status_refresh_requests_coalesce_to_latest_while_worker_is_busy() {
    let mut app = App::new().expect("app");
    app.git_status_loading = true;
    app.start_git_status_refresh(PathBuf::from("/first"), false);
    app.start_git_status_refresh(PathBuf::from("/latest"), false);

    assert_eq!(
        app.queued_git_status_request
            .as_ref()
            .map(|request| request.path.as_path()),
        Some(Path::new("/latest"))
    );
}

#[test]
fn git_preview_rejects_stale_worker_results() {
    let mut app = App::new().expect("app");
    app.git_preview_generation = 2;
    app.status = "newer request".to_string();

    assert!(!app.apply_git_preview_result(
        1,
        app.editor.current().id,
        PathBuf::from("/stale"),
        crate::editor::GitTarget::Commit {
            id: "deadbee".to_string(),
            object_id: "deadbeef".to_string(),
        },
        Err("stale failure".to_string()),
    ));
    assert_eq!(app.status, "newer request");
}

#[test]
fn git_section_rejects_stale_worker_results() {
    let mut app = App::new().expect("app");
    app.git_section_generation = 4;
    let buffer_id = app.editor.current().id;

    assert!(!app.apply_git_section_result(
        3,
        buffer_id,
        "Branches".to_string(),
        Ok(vec![crate::editor::GitStatusRow::Error(
            "stale".to_string(),
        )]),
    ));
}

#[test]
fn git_operation_rejects_stale_worker_results() {
    let mut app = App::new().expect("app");
    app.git_operation_generation = 8;
    app.status = "newer operation".to_string();

    assert!(!app.apply_git_operation_result(
        7,
        PathBuf::from("/stale"),
        Err("stale failure".to_string()),
    ));
    assert_eq!(app.status, "newer operation");
}

#[test]
fn git_conflict_accept_ours_is_an_undoable_edit() {
    let mut app = App::new().expect("app");
    let conflicted = "before\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> topic\nafter\n";
    app.editor.current_mut().replace_text(conflicted, false);
    app.editor.current_mut().set_cursor_line_col(2, 0);

    app.git_conflict_accept_ours();

    assert_eq!(
        app.editor.current().text.to_string(),
        "before\nours\nafter\n"
    );
    assert!(app.editor.current().dirty);
    assert!(app.editor.current_mut().undo());
    assert_eq!(app.editor.current().text.to_string(), conflicted);
}

fn blame_metadata_width(line: &str) -> usize {
    let separator = crate::app::git_workflow::BLAME_SEPARATOR;
    let (metadata, _) = line.split_once(separator).expect("separator");
    unicode_width::UnicodeWidthStr::width(metadata)
}

#[test]
fn git_blame_rows_align_by_display_width_and_keep_commit_navigation() {
    let dir = init_committed_repo();
    // A second commit from an author whose name is wider than its char count.
    fs::write(dir.join("tracked.txt"), "one\ntwo\n").expect("rewrite tracked");
    run_git(&dir, &["add", "tracked.txt"]);
    run_git(&dir, &["config", "user.name", "中文作者名"]);
    run_git(&dir, &["commit", "-m", "add second line"]);

    let path = dir.join("tracked.txt");
    let mut app = App::new_with_initial_path(Some(path)).expect("app");
    app.open_git_blame();
    assert!(app.editor.current().is_git_blame_mode());

    let text = app.editor.current().text.to_string();
    let lines = text.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 2, "one row per source line: {text}");
    let first = blame_metadata_width(lines[0]);
    let second = blame_metadata_width(lines[1]);
    assert_eq!(first, second, "columns must align by width: {text}");
    assert!(lines[0].ends_with("one"), "{text}");
    assert!(lines[1].ends_with("two"), "{text}");

    // Commit navigation still maps buffer lines to blame rows.
    app.editor.current_mut().set_cursor_line_col(0, 0);
    app.handle_key(key(Key::Char('n'), KeyModifiers::NONE));
    assert_eq!(app.editor.current().line_col().0, 1);
    app.handle_key(key(Key::Char('p'), KeyModifiers::NONE));
    assert_eq!(app.editor.current().line_col().0, 0);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_blame_opens_and_enter_visits_the_commit() {
    let dir = init_committed_repo();
    let path = dir.join("tracked.txt");
    let mut app = App::new_with_initial_path(Some(path.clone())).expect("app");

    app.open_git_blame();
    assert!(app.editor.current().is_git_blame_mode());
    assert!(app.editor.current().text.to_string().contains("Cigar Test"));

    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    assert!(app.editor.current().is_git_diff_mode());
    app.handle_key(key(Key::Char('q'), KeyModifiers::NONE));
    assert!(app.editor.current().is_git_blame_mode());
    app.handle_key(key(Key::Char('q'), KeyModifiers::NONE));
    assert_eq!(app.editor.current().path.as_deref(), Some(path.as_path()));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn terminal_budget_is_global_and_fair_per_poll() {
    let allowances = fair_terminal_allowances(&[usize::MAX; 5], 64 * 1024, 16 * 1024);
    assert_eq!(
        allowances,
        vec![16 * 1024, 16 * 1024, 16 * 1024, 16 * 1024, 0]
    );
    assert_eq!(allowances.iter().sum::<usize>(), 64 * 1024);

    let rotated = fair_terminal_allowances(&[usize::MAX, 7, usize::MAX], 20, 8);
    assert_eq!(rotated, vec![8, 7, 5]);
}

#[test]
fn frontend_edit_schedules_the_same_lsp_change_as_keyboard_input() {
    use crate::frontend::{FrontendCommand, FrontendController};
    let mut direct = App::new().unwrap();
    let mut keyboard = App::new().unwrap();
    for app in [&mut direct, &mut keyboard] {
        app.editor.current_mut().path = Some(std::path::PathBuf::from("/tmp/frontend-test.txt"));
    }
    direct.dispatch(FrontendCommand::InsertText("a".into()));
    keyboard.dispatch(FrontendCommand::Key(crate::keys::KeyPress::new(
        crate::keys::Key::Char('a'),
        crate::keys::KeyModifiers::NONE,
    )));
    assert_eq!(direct.editor.current().text, keyboard.editor.current().text);
    assert_eq!(
        direct.editor.current().lsp_version,
        keyboard.editor.current().lsp_version
    );
    assert!(direct.pending_lsp_change.is_some());
    direct.dispatch(FrontendCommand::Undo);
    keyboard.dispatch(FrontendCommand::Key(crate::keys::KeyPress::new(
        crate::keys::Key::Char('z'),
        crate::keys::KeyModifiers::CONTROL,
    )));
    assert_eq!(direct.editor.current().text, keyboard.editor.current().text);
    assert_eq!(
        direct.pending_lsp_change.as_ref().unwrap().version,
        direct.editor.current().lsp_version
    );
    direct.dispatch(FrontendCommand::Redo);
    keyboard.dispatch(FrontendCommand::Key(crate::keys::KeyPress::new(
        crate::keys::Key::Char('z'),
        crate::keys::KeyModifiers::CONTROL | crate::keys::KeyModifiers::SHIFT,
    )));
    assert_eq!(direct.editor.current().text, keyboard.editor.current().text);
    assert_eq!(
        direct.pending_lsp_change.as_ref().unwrap().version,
        direct.editor.current().lsp_version
    );
}

#[test]
fn frontend_committed_text_dismisses_completion_for_non_trigger_characters() {
    use crate::frontend::{FrontendCommand, FrontendController};

    let mut app = App::new().unwrap();
    app.editor.current_mut().replace_text("", false);
    app.editor.current_mut().path = Some(std::path::PathBuf::from("/tmp/frontend-completion.rs"));
    app.completion_popup = Some(CompletionPopupState {
        items: Vec::new(),
        selected: 0,
    });

    app.dispatch(FrontendCommand::InsertText("!".into()));

    assert_eq!(app.editor.current().text.line(0).to_string(), "!");
    assert!(app.completion_popup.is_none());
}

#[test]
fn frontend_service_drains_a_bounded_batch_without_terminal_setup() {
    let mut app = App::new().unwrap();
    let initial_len = app.editor.current().text.len_chars();
    for _ in 0..super::super::MAX_EVENTS_PER_FRAME + 1 {
        app.app_event_tx
            .send(super::super::AppEvent::Input(crate::keys::KeyPress::new(
                crate::keys::Key::Char('a'),
                crate::keys::KeyModifiers::NONE,
            )))
            .unwrap();
    }
    let update = app.service_step();
    assert!(update.needs_redraw);
    assert!(update.running);
    assert!(!update.poll_after.is_zero());
    assert_eq!(
        app.editor.current().text.len_chars(),
        initial_len + super::super::MAX_EVENTS_PER_FRAME
    );
    app.service_step();
    assert_eq!(
        app.editor.current().text.len_chars(),
        initial_len + super::super::MAX_EVENTS_PER_FRAME + 1
    );
}

#[test]
fn frontend_dispatch_reports_status_and_rejects_non_text_insertion() {
    use crate::frontend::{FrontendCommand, FrontendController, FrontendEvent};
    let mut app = App::new().unwrap();
    app.dispatch(FrontendCommand::OpenPath(std::env::current_dir().unwrap()));
    assert!(app.editor.current().is_dired_mode());
    let before = app.editor.current().text.clone();
    let events = app.dispatch(FrontendCommand::InsertText("do not insert".into()));
    assert_eq!(app.editor.current().text, before);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, FrontendEvent::BufferChanged { .. }))
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, FrontendEvent::StatusChanged(_)))
    );
}

#[test]
fn frontend_cursor_movement_does_not_report_a_text_change() {
    use crate::frontend::{FrontendCommand, FrontendController, FrontendEvent};
    let mut app = App::new().unwrap();
    let events = app.dispatch(FrontendCommand::Key(crate::keys::KeyPress::new(
        crate::keys::Key::Right,
        crate::keys::KeyModifiers::NONE,
    )));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, FrontendEvent::BufferChanged { .. }))
    );
    assert!(events.contains(&FrontendEvent::RequestRedraw));
}

#[test]
fn frontend_pointer_placement_dismisses_completion_overlays() {
    use crate::frontend::{FrontendCommand, FrontendController};

    let mut app = App::new().expect("app");
    let buffer_id = app.editor.current().id;
    let revision = app.editor.current().text_revision;
    app.completion_popup = Some(CompletionPopupState {
        items: Vec::new(),
        selected: 0,
    });
    app.pending_completion = Some(PendingCompletion {
        request_id: 42,
        buffer_id,
        text_revision: revision,
        line: 0,
        col: 0,
        explicit: false,
    });

    FrontendController::dispatch(
        &mut app,
        FrontendCommand::PlaceCursor {
            buffer_id,
            revision,
            position: 0,
            selecting: false,
        },
    );

    assert!(app.completion_popup.is_none());
    assert!(app.pending_completion.is_none());
}

#[test]
fn frontend_service_counts_the_event_that_woke_the_terminal() {
    let mut app = App::new().unwrap();
    let initial_len = app.editor.current().text.len_chars();
    let key =
        crate::keys::KeyPress::new(crate::keys::Key::Char('a'), crate::keys::KeyModifiers::NONE);
    for _ in 0..super::super::MAX_EVENTS_PER_FRAME {
        app.app_event_tx
            .send(super::super::AppEvent::Input(key))
            .unwrap();
    }
    app.service_step_with_event(Some(super::super::AppEvent::Input(key)));
    assert_eq!(
        app.editor.current().text.len_chars(),
        initial_len + super::super::MAX_EVENTS_PER_FRAME
    );
    assert!(app.app_event_rx.try_recv().is_ok());
}

fn native_clipboard_app() -> App {
    struct NoProcessClipboard;
    impl SystemClipboard for NoProcessClipboard {
        fn write_text(&self, _: &str) -> io::Result<()> {
            panic!("native copy invoked process clipboard")
        }
        fn read_text(&self) -> io::Result<String> {
            panic!("native paste invoked process clipboard")
        }
    }
    let mut app = App::new().unwrap();
    app.system_clipboard = Box::new(NoProcessClipboard);
    app.use_frontend_clipboard();
    app.editor.current_mut().text = Rope::from_str("abc\ndef");
    app
}

fn request_native_paste(app: &mut App) -> u64 {
    use crate::frontend::{ClipboardRequest, FrontendCommand, FrontendController};
    app.dispatch(FrontendCommand::Execute(
        CommandId::PasteFromSystemClipboard,
    ));
    let requests = app.take_clipboard_requests();
    let [ClipboardRequest::ReadText { request_id }] = requests.as_slice() else {
        panic!(
            "expected clipboard read, got {requests:?}; status: {}",
            app.status
        );
    };
    *request_id
}

fn reply_native_paste(app: &mut App, request_id: u64, text: Option<&str>) {
    use crate::frontend::{FrontendCommand, FrontendController};
    app.dispatch(FrontendCommand::ClipboardRead {
        request_id,
        text: text.map(str::to_owned),
    });
}

#[test]
fn native_clipboard_copy_cut_and_internal_multicursor_paste_preserve_segments() {
    use crate::frontend::ClipboardRequest;
    let mut app = native_clipboard_app();
    app.editor.current_mut().add_cursor_below();
    app.editor.current_mut().move_right(true);
    app.editor.current_mut().move_right(true);
    app.copy_selection();
    assert_eq!(
        app.take_clipboard_requests(),
        vec![ClipboardRequest::WriteText("ab\nde".into())]
    );
    assert_eq!(
        app.clipboard.text.segments.as_ref().unwrap(),
        &vec!["ab".to_string(), "de".to_string()]
    );
    app.cut_selection();
    assert_eq!(
        app.take_clipboard_requests(),
        vec![ClipboardRequest::WriteText("ab\nde".into())]
    );
    assert_eq!(app.editor.current().text.to_string(), "c\nf");
    app.paste_clipboard();
    assert_eq!(app.editor.current().text.to_string(), "abc\ndef");
    assert!(app.take_clipboard_requests().is_empty());
}

#[test]
fn native_clipboard_paste_uses_shared_edit_lsp_and_undo_hooks_once() {
    use crate::frontend::{FrontendCommand, FrontendController};
    let mut app = native_clipboard_app();
    app.editor.current_mut().path = Some(PathBuf::from("/tmp/cigar-clipboard-test.txt"));
    let before = app.editor.current().text.clone();
    let request = request_native_paste(&mut app);
    app.service_step();
    assert_eq!(app.editor.current().text, before);
    reply_native_paste(&mut app, request, Some("é🐟\n"));
    assert_eq!(app.editor.current().text.to_string(), "é🐟\nabc\ndef");
    assert!(app.editor.current().dirty);
    assert!(app.pending_lsp_change.is_some());
    assert_eq!(app.clipboard.text.text, "é🐟\n");
    let revision = app.editor.current().text_revision;
    reply_native_paste(&mut app, request, Some("duplicate"));
    assert_eq!(app.editor.current().text_revision, revision);
    app.dispatch(FrontendCommand::Undo);
    assert_eq!(app.editor.current().text, before);
}

#[test]
fn native_clipboard_paste_replaces_selected_text_at_each_cursor() {
    let mut app = native_clipboard_app();
    app.editor.current_mut().add_cursor_below();
    app.editor.current_mut().move_right(true);
    let request = request_native_paste(&mut app);
    reply_native_paste(&mut app, request, Some("Ω"));
    assert_eq!(app.editor.current().text.to_string(), "Ωbc\nΩef");
    assert_eq!(app.clipboard.text.text, "Ω");
    assert!(app.clipboard.text.segments.is_none());
}

#[test]
fn native_clipboard_new_request_supersedes_old_and_enable_is_idempotent() {
    let mut app = native_clipboard_app();
    let old = request_native_paste(&mut app);
    app.use_frontend_clipboard();
    let new = request_native_paste(&mut app);
    assert!(new > old);
    let before = app.editor.current().text.clone();
    reply_native_paste(&mut app, old, Some("old"));
    assert_eq!(app.editor.current().text, before);
    reply_native_paste(&mut app, new, Some("new"));
    assert_eq!(app.editor.current().text.to_string(), "newabc\ndef");
}

#[test]
fn native_clipboard_navigation_cancels_even_after_cursor_returns() {
    use crate::frontend::{FrontendCommand, FrontendController};
    let mut app = native_clipboard_app();
    let request = request_native_paste(&mut app);
    app.dispatch(FrontendCommand::Key(key(Key::Right, KeyModifiers::NONE)));
    app.dispatch(FrontendCommand::Key(key(Key::Left, KeyModifiers::NONE)));
    assert_eq!(app.editor.current().cursor, 0);
    app.status = "Newer status".into();
    let before = app.editor.current().text.clone();
    reply_native_paste(&mut app, request, Some("stale"));
    assert_eq!(app.editor.current().text, before);
    assert_eq!(app.status, "Newer status");
}

#[test]
fn native_clipboard_direct_state_changes_reject_delayed_replies() {
    for mutation in 0..5 {
        let mut app = native_clipboard_app();
        let request = request_native_paste(&mut app);
        match mutation {
            0 => app.editor.current_mut().insert_str("edit"),
            1 => app.editor.current_mut().set_primary_selection(2, 0),
            2 => {
                app.editor.current_mut().add_cursor_below();
            }
            3 => {
                let id = app.editor.alloc_id();
                let index = app.editor.add_buffer(Buffer::scratch(id));
                app.editor.current_buffer = index;
            }
            _ => app.focus = Focus::Minibuffer(MinibufferMode::Command),
        }
        let before = app.editor.current().text.clone();
        reply_native_paste(&mut app, request, Some("stale"));
        assert_eq!(app.editor.current().text, before, "mutation {mutation}");
    }
}

#[test]
fn native_clipboard_empty_and_unavailable_results_do_not_mutate_text_or_clipboard() {
    for value in [None, Some("")] {
        let mut app = native_clipboard_app();
        app.clipboard.text.set_plain("internal".into());
        let before = app.editor.current().text.clone();
        let request = request_native_paste(&mut app);
        reply_native_paste(&mut app, request, value);
        assert_eq!(app.editor.current().text, before);
        assert_eq!(app.clipboard.text.text, "internal");
        assert!(app.status.contains("empty") || app.status.contains("unavailable"));
    }
}

#[test]
fn native_clipboard_command_minibuffer_requests_paste_after_restoring_editor_focus() {
    let mut app = native_clipboard_app();
    app.handle_key(key(Key::F(4), KeyModifiers::NONE));
    for ch in "paste-from-system-clipboard".chars() {
        app.handle_key(key(Key::Char(ch), KeyModifiers::NONE));
    }
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    assert!(matches!(app.focus, Focus::Editor));
    assert!(matches!(
        app.take_clipboard_requests().as_slice(),
        [crate::frontend::ClipboardRequest::ReadText { .. }]
    ));
}

#[test]
fn system_clipboard_paste_rejects_read_only_major_modes_before_reading() {
    let mut app = native_clipboard_app();
    app.open_path(std::env::current_dir().unwrap()).unwrap();
    let before = app.editor.current().text.clone();
    app.run_command(CommandId::PasteFromSystemClipboard);
    assert!(app.take_clipboard_requests().is_empty());
    assert_eq!(app.editor.current().text, before);
    assert!(app.status.contains("not a text buffer"));
    // The terminal/process backend must apply the same guard.
    app.frontend_clipboard = None;
    app.run_command(CommandId::PasteFromSystemClipboard);
    assert_eq!(app.editor.current().text, before);
}

#[test]
fn consult_find_searches_files_beyond_the_first_walk_slice() {
    // Repositories larger than the display cap must still surface every file
    // that matches the query: the cap may only apply after filtering.
    let dir = unique_tmp_dir();
    let mut paths = Vec::new();
    for i in 0..250 {
        paths.push(dir.join(format!("pad_{:03}.txt", i)));
    }
    let needle = dir.join("needle_special_file.txt");
    paths.push(needle.clone());

    let mut app = App::new().expect("app");
    app.root_dir = dir.clone();
    app.project_files_cache = Some(paths);
    app.open_find_file_picker();
    app.minibuffer.input = "needle_special".into();
    app.refresh_candidates(MinibufferMode::FindFile);

    assert_eq!(app.minibuffer.candidates.len(), 1);
    assert_eq!(
        app.minibuffer.candidates[0].label,
        "needle_special_file.txt"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn minibuffer_selection_wraps_at_top_and_bottom() {
    let mut app = App::new().expect("app");
    app.focus = Focus::Minibuffer(MinibufferMode::Command);
    app.minibuffer.prompt = "M-x ".into();
    app.refresh_candidates(MinibufferMode::Command);
    let count = app.minibuffer.candidates.len();
    assert!(count > 1, "command picker needs several candidates");
    let last = count - 1;

    app.minibuffer.selected = last;
    app.handle_key(key(Key::Down, KeyModifiers::NONE));
    assert_eq!(
        app.minibuffer.selected, 0,
        "down past the last wraps to top"
    );
    app.handle_key(key(Key::Up, KeyModifiers::NONE));
    assert_eq!(
        app.minibuffer.selected, last,
        "up from the top wraps to last"
    );

    app.minibuffer.selected = 0;
    app.handle_key(key(Key::Up, KeyModifiers::NONE));
    assert_eq!(app.minibuffer.selected, last);
    app.handle_key(key(Key::Down, KeyModifiers::NONE));
    assert_eq!(app.minibuffer.selected, 0);
}

#[test]
fn consult_find_selection_wraps_across_the_virtual_list() {
    let dir = unique_tmp_dir();
    let first = dir.join("alpha.txt");
    let second = dir.join("beta.txt");
    let mut app = App::new().expect("app");
    app.root_dir = dir.clone();
    app.project_files_cache = Some(vec![first, second]);
    app.open_find_file_picker();
    assert_eq!(app.minibuffer.candidates.len(), 2);

    // Virtual selection: 0 is the typed input line, 1..=2 are candidates.
    app.minibuffer.selected = 2;
    app.handle_key(key(Key::Down, KeyModifiers::NONE));
    assert_eq!(
        app.minibuffer.selected, 0,
        "down past the last wraps to input"
    );
    app.handle_key(key(Key::Up, KeyModifiers::NONE));
    assert_eq!(app.minibuffer.selected, 2);
    app.handle_key(key(Key::Up, KeyModifiers::NONE));
    assert_eq!(app.minibuffer.selected, 1);
    app.handle_key(key(Key::Up, KeyModifiers::NONE));
    assert_eq!(
        app.minibuffer.selected, 0,
        "up past the input wraps to last"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn typing_in_the_minibuffer_moves_the_selection_to_the_top() {
    let mut app = App::new().expect("app");
    app.focus = Focus::Minibuffer(MinibufferMode::Command);
    app.minibuffer.prompt = "M-x ".into();
    app.refresh_candidates(MinibufferMode::Command);
    assert!(app.minibuffer.candidates.len() > 3);

    app.minibuffer.selected = 3;
    app.handle_key(key(Key::Char('c'), KeyModifiers::NONE));
    assert_eq!(
        app.minibuffer.selected, 0,
        "typing re-ranks the list, so the selection returns to the first entry"
    );
}

#[test]
fn typing_in_consult_find_selects_the_first_candidate() {
    let dir = unique_tmp_dir();
    let first = dir.join("alpha.txt");
    let second = dir.join("beta.txt");
    let mut app = App::new().expect("app");
    app.root_dir = dir.clone();
    app.project_files_cache = Some(vec![first, second]);
    app.open_find_file_picker();
    assert_eq!(app.minibuffer.selected, 1);

    app.minibuffer.selected = 2;
    app.handle_key(key(Key::Char('a'), KeyModifiers::NONE));
    assert_eq!(
        app.minibuffer.selected, 1,
        "typing returns the virtual selection to the first candidate"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn escape_clears_the_active_selection() {
    let mut app = App::new().expect("app");
    app.editor.current_mut().replace_text("hello world", false);
    app.editor.current_mut().set_primary_selection(0, 5);
    assert!(!app.editor.current().selection_ranges().is_empty());

    app.handle_key(key(Key::Esc, KeyModifiers::NONE));

    assert!(app.editor.current().selection_ranges().is_empty());
    assert_eq!(app.editor.current().cursor, 5, "Esc keeps the cursor");
}

#[test]
fn bracketed_paste_inserts_verbatim_without_auto_pairs() {
    let mut app = App::new().expect("app");
    app.editor.current_mut().replace_text("let x", false);
    let len = app.editor.current().text.len_chars();
    app.editor.current_mut().cursor = len;

    app.apply_app_event(AppEvent::PasteText(" (a[b]{c}) ".to_string()));

    assert_eq!(
        app.editor.current().text.to_string(),
        "let x (a[b]{c}) ",
        "paste must not trigger auto-paired delimiter insertion"
    );
}

#[test]
fn bracketed_paste_fills_the_minibuffer_input() {
    let mut app = App::new().expect("app");
    app.focus = Focus::Minibuffer(MinibufferMode::Command);
    app.minibuffer.prompt = "M-x ".into();
    app.refresh_candidates(MinibufferMode::Command);

    app.apply_app_event(AppEvent::PasteText("consult".to_string()));

    assert_eq!(app.minibuffer.input, "consult");
}

#[test]
fn terminal_paste_events_map_to_verbatim_paste_text() {
    let mapped = map_terminal_event(Event::Paste("(a)".to_string()));
    assert!(matches!(mapped, Some(AppEvent::PasteText(text)) if text == "(a)"));
    assert!(map_terminal_event(Event::Paste(String::new())).is_none());
}
