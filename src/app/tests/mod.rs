use super::*;
use crate::editor::DiredEntry;
use crate::lsp::{CompletionEdit, CompletionItemData, DiagnosticItem, GotoLocation};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::time::{SystemTime, UNIX_EPOCH};

fn unique_tmp_dir() -> PathBuf {
    let mut dir = std::env::temp_dir();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock before unix epoch")
        .as_nanos();
    dir.push(format!("cigar-test-{nanos}"));
    fs::create_dir_all(&dir).expect("failed to create temp dir");
    dir
}

fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, modifiers)
}

fn dired_entry_path_at_cursor(app: &App) -> Option<PathBuf> {
    let row = app.editor.current().line_col().0;
    let state = app.current_dired_state()?;
    state.entries.get(row).map(|entry| entry.path.clone())
}

fn move_cursor_to_dired_path(app: &mut App, target: &Path) {
    let Some(state) = app.current_dired_state() else {
        return;
    };
    let Some(idx) = state.entries.iter().position(|entry| entry.path == target) else {
        return;
    };
    let line = idx.min(app.editor.current().text.len_lines().saturating_sub(1));
    app.editor.current_mut().cursor = app.editor.current().text.line_to_char(line);
}

fn mark_dired_path(app: &mut App, target: &Path) {
    move_cursor_to_dired_path(app, target);
    app.handle_key(key(KeyCode::Char(' '), KeyModifiers::NONE));
}

mod agenda;
mod core;
mod dired;
