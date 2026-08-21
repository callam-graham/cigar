//! Opt-in rendering benchmarks. These are `#[ignore]`d because they build
//! multi-megabyte buffers and take tens of seconds. Run with:
//!   cargo test --release perf_ -- --ignored --nocapture --test-threads=1
use super::*;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use std::time::Instant;

fn big_rust_file(lines: usize) -> PathBuf {
    let dir = unique_tmp_dir();
    let path = dir.join("big.rs");
    let mut out = String::new();
    for i in 0..lines {
        out.push_str(&format!(
            "pub fn function_number_{i}(argument: &str, count: usize) -> String {{\n    let value = format!(\"{{}}-{{}}\", argument, count + {i});\n    value\n}}\n"
        ));
    }
    fs::write(&path, out).expect("write big file");
    path
}

#[test]
#[ignore = "benchmark"]
fn perf_scroll_large_file() {
    let path = big_rust_file(20_000);
    let mut app = App::new_with_initial_path(Some(path)).expect("app");
    eprintln!("buffer lines: {}", app.editor.current().line_count());

    let mut terminal = Terminal::new(TestBackend::new(120, 50)).expect("terminal");

    let start = Instant::now();
    terminal
        .draw(|frame| crate::ui::draw(frame, &mut app))
        .expect("draw");
    eprintln!("first draw (cold highlight): {:?}", start.elapsed());

    let iterations = 200;
    let start = Instant::now();
    for _ in 0..iterations {
        terminal
            .draw(|frame| crate::ui::draw(frame, &mut app))
            .expect("draw");
    }
    let elapsed = start.elapsed();
    eprintln!(
        "warm draw x{iterations}: {elapsed:?}, {:?}/draw",
        elapsed / iterations
    );

    let moves = 200;
    let start = Instant::now();
    for _ in 0..moves {
        app.handle_key(key(KeyCode::Down, KeyModifiers::NONE));
        terminal
            .draw(|frame| crate::ui::draw(frame, &mut app))
            .expect("draw");
    }
    let elapsed = start.elapsed();
    eprintln!(
        "scroll down x{moves}: {elapsed:?}, {:?}/keypress",
        elapsed / moves
    );
}

#[test]
#[ignore = "benchmark"]
fn perf_typing_large_file() {
    let path = big_rust_file(20_000);
    let mut app = App::new_with_initial_path(Some(path)).expect("app");
    let mut terminal = Terminal::new(TestBackend::new(120, 50)).expect("terminal");
    terminal
        .draw(|frame| crate::ui::draw(frame, &mut app))
        .expect("draw");

    let typed = 50;
    let mut key_time = std::time::Duration::ZERO;
    let mut draw_time = std::time::Duration::ZERO;
    let start = Instant::now();
    for _ in 0..typed {
        let t = Instant::now();
        app.handle_key(key(KeyCode::Char('x'), KeyModifiers::NONE));
        key_time += t.elapsed();
        let t = Instant::now();
        terminal
            .draw(|frame| crate::ui::draw(frame, &mut app))
            .expect("draw");
        draw_time += t.elapsed();
    }
    eprintln!("  handle_key total: {key_time:?}, draw total: {draw_time:?}");
    let elapsed = start.elapsed();
    eprintln!(
        "typing x{typed}: {elapsed:?}, {:?}/keypress",
        elapsed / typed
    );
}

#[test]
#[ignore = "benchmark"]
fn perf_split_two_large_files() {
    let a = big_rust_file(5_000);
    let b = big_rust_file(5_000);
    let mut app = App::new_with_initial_path(Some(a)).expect("app");
    app.open_path(b).expect("open second");
    let mut terminal = Terminal::new(TestBackend::new(160, 50)).expect("terminal");
    terminal
        .draw(|frame| crate::ui::draw(frame, &mut app))
        .expect("draw");

    let start = Instant::now();
    for _ in 0..20 {
        terminal
            .draw(|frame| crate::ui::draw(frame, &mut app))
            .expect("draw");
    }
    eprintln!("single pane, warm x20: {:?}", start.elapsed());

    app.open_split(crate::app::panes::SplitOrientation::Vertical);
    terminal
        .draw(|frame| crate::ui::draw(frame, &mut app))
        .expect("draw");
    eprintln!("pane count after split: {}", app.pane_count());

    let start = Instant::now();
    for _ in 0..20 {
        terminal
            .draw(|frame| crate::ui::draw(frame, &mut app))
            .expect("draw");
    }
    eprintln!("split panes, warm x20: {:?}", start.elapsed());
}

#[test]
#[ignore = "benchmark"]
fn perf_edit_path_breakdown() {
    let path = big_rust_file(20_000);
    let mut app = App::new_with_initial_path(Some(path)).expect("app");

    let n = 20;
    let start = Instant::now();
    for _ in 0..n {
        app.editor.current_mut().insert_char('x');
    }
    eprintln!("Buffer::insert_char x{n}: {:?}", start.elapsed());

    let start = Instant::now();
    for _ in 0..n {
        app.editor.current_mut().record_undo_snapshot();
    }
    eprintln!("record_undo_snapshot x{n}: {:?}", start.elapsed());

    let start = Instant::now();
    for _ in 0..n {
        app.on_current_buffer_changed();
    }
    eprintln!("on_current_buffer_changed x{n}: {:?}", start.elapsed());

    let start = Instant::now();
    for _ in 0..n {
        app.ensure_cursor_visible();
    }
    eprintln!("ensure_cursor_visible x{n}: {:?}", start.elapsed());

    let start = Instant::now();
    for _ in 0..n {
        app.maybe_trigger_completion_popup(Some('x'));
    }
    eprintln!("maybe_trigger_completion_popup x{n}: {:?}", start.elapsed());
}

#[test]
#[ignore = "benchmark"]
fn perf_lsp_change_flush() {
    let path = big_rust_file(20_000);
    let mut app = App::new_with_initial_path(Some(path)).expect("app");
    let bytes = app.editor.current().text.len_bytes();
    eprintln!(
        "buffer bytes: {bytes}, lsp: {:?}",
        app.lsp.current_command()
    );

    let n = 50;
    let start = Instant::now();
    for _ in 0..n {
        std::hint::black_box(app.editor.current().text.to_string());
    }
    eprintln!("rope.to_string() x{n}: {:?}", start.elapsed());

    // Full typing step, with the pieces separated.
    let mut edit = std::time::Duration::ZERO;
    let mut flush = std::time::Duration::ZERO;
    let mut complete = std::time::Duration::ZERO;
    let mut stringify = std::time::Duration::ZERO;
    let mut notify = std::time::Duration::ZERO;
    for _ in 0..n {
        let t = Instant::now();
        app.editor.current_mut().insert_char('x');
        app.on_current_buffer_changed();
        app.ensure_cursor_visible();
        edit += t.elapsed();

        let t = Instant::now();
        app.flush_pending_lsp_changes(true);
        flush += t.elapsed();

        let path = app.editor.current().path.clone().expect("path");
        let t = Instant::now();
        let text = app.editor.current().text.clone();
        stringify += t.elapsed();
        let t = Instant::now();
        app.lsp.did_change(&path, 1, &text);
        notify += t.elapsed();

        let t = Instant::now();
        app.maybe_trigger_completion_popup(Some('x'));
        complete += t.elapsed();
    }
    eprintln!("edit x{n}: {edit:?}");
    eprintln!("flush_pending_lsp_changes(true) x{n}: {flush:?}");
    eprintln!("maybe_trigger_completion_popup x{n}: {complete:?}");
    eprintln!("  of which -> rope.to_string() x{n}: {stringify:?}");
    eprintln!("  of which -> lsp.did_change() x{n}: {notify:?}");
}
