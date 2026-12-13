use super::*;
use crate::editor::DiredEntry;
use crate::keys::{Key, KeyModifiers, KeyPress};
use crate::lsp::{CompletionEdit, CompletionItemData, DiagnosticItem, GotoLocation};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn unique_tmp_dir() -> PathBuf {
    let mut dir = std::env::temp_dir();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock before unix epoch")
        .as_nanos();
    let counter = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    dir.push(format!("cigar-test-{nanos}-{counter}"));
    fs::create_dir_all(&dir).expect("failed to create temp dir");
    dir
}

fn key(code: Key, modifiers: KeyModifiers) -> KeyPress {
    KeyPress::new(code, modifiers)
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
    app.handle_key(key(Key::Char(' '), KeyModifiers::NONE));
}

fn move_cursor_to_buffer_line_containing(app: &mut App, needle: &str) {
    let text = app.editor.current().text.to_string();
    let Some((line_idx, _)) = text
        .lines()
        .enumerate()
        .find(|(_, line)| line.contains(needle))
    else {
        panic!("expected line containing {needle:?} in buffer:\n{text}");
    };
    app.editor.current_mut().set_cursor_line_col(line_idx, 0);
}

fn expand_git_section(app: &mut App, title: &str) {
    let marker = format!("] {title} (");
    move_cursor_to_buffer_line_containing(app, &marker);
    app.handle_key(key(Key::Tab, KeyModifiers::NONE));
}

#[test]
fn keyboard_enhancement_push_follows_terminal_capability() {
    assert!(should_push_keyboard_enhancement(true));
    assert!(!should_push_keyboard_enhancement(false));
}

#[test]
fn terminal_cleanup_tracks_partial_setup_and_restores_in_reverse_order() {
    let alternate_only = TerminalSetupState {
        raw_mode_enabled: true,
        alternate_screen_entered: true,
        ..TerminalSetupState::default()
    };
    assert_eq!(
        terminal_cleanup_actions(&alternate_only),
        vec![
            TerminalCleanupAction::LeaveAlternateScreen,
            TerminalCleanupAction::DisableRawMode,
        ]
    );

    let fully_configured = TerminalSetupState {
        raw_mode_enabled: true,
        alternate_screen_entered: true,
        line_wrap_disabled: true,
        keyboard_enhancement_pushed: true,
        bracketed_paste_enabled: true,
    };
    assert_eq!(
        terminal_cleanup_actions(&fully_configured),
        vec![
            TerminalCleanupAction::PopKeyboardEnhancement,
            TerminalCleanupAction::DisableBracketedPaste,
            TerminalCleanupAction::EnableLineWrap,
            TerminalCleanupAction::LeaveAlternateScreen,
            TerminalCleanupAction::DisableRawMode,
        ]
    );
}

#[test]
fn lockfile_resolves_one_crossterm_version() {
    let lockfile = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.lock"))
        .expect("read Cargo.lock");
    assert_eq!(
        lockfile
            .lines()
            .filter(|line| *line == "name = \"crossterm\"")
            .count(),
        1
    );
}

mod agenda;
mod core;
mod data_safety;
mod dired;
mod keybindings;
mod perf;
