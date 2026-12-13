//! The built-in keybinding manual.
//!
//! `SECTIONS` is the source-of-truth catalog rendered into the read-only
//! `*keybindings*` buffer. The `M-x` section is generated from the command
//! table so every registered command shows up without a second edit; every
//! other section mirrors the classifiers in `src/app/editor_input/`.

use super::*;
use crate::editor::{Buffer, KeybindingsRow, KeybindingsState, MajorMode};

/// Narrowest key column a section may use; wider keys widen their own section
/// only, so a long `M-x` name cannot indent the whole manual.
const MIN_KEY_COLUMN_WIDTH: usize = 16;
const ENTRY_INDENT: &str = "  ";

pub(super) struct KeybindingSection {
    pub title: &'static str,
    pub entries: &'static [(&'static str, &'static str)],
    pub notes: &'static [&'static str],
}

const fn section(
    title: &'static str,
    entries: &'static [(&'static str, &'static str)],
    notes: &'static [&'static str],
) -> KeybindingSection {
    KeybindingSection {
        title,
        entries,
        notes,
    }
}

pub(super) const SECTIONS: &[KeybindingSection] = &[
    section(
        "This Buffer",
        &[
            ("Up / Down", "Move one line"),
            ("PageUp / PageDown", "Move half a page and center on cursor"),
            ("Home / End", "Move to start / end of line"),
            ("n / p", "Jump to next / previous section"),
            ("?", "Mode help popup"),
            ("q", "Close the manual and return to the previous buffer"),
        ],
        &[
            "This buffer is read-only: editing keys are not bound in this mode.",
            "F1 or M-x keybindings reopens it from any buffer.",
        ],
    ),
    section(
        "Universal (every major mode)",
        &[
            ("Ctrl+Q", "Quit, prompting for unsaved buffers"),
            ("Alt+X / F4", "Command minibuffer"),
            ("F1", "Keybinding manual (this buffer)"),
            ("F2", "Jump to visible word (avy-style)"),
            ("F3", "Center the view on the cursor line"),
            ("F5", "Close the split and keep the focused pane"),
            ("F6", "Git status buffer for the current repository"),
            ("F7", "Terminal buffer"),
            ("F8", "Kill-buffer picker"),
            ("Ctrl+F", "consult-line: jump to line picker"),
            ("Ctrl+Alt+'", "Jump to visible line (avy-style)"),
            ("Ctrl+Alt+D", "Mark picker"),
            ("Ctrl+Alt+Shift+D", "Dired in the current directory"),
            ("Ctrl+Alt+C", "Leader chord (see Leader Chord below)"),
            ("Ctrl+Alt+V", "Toggle macro recording"),
            ("Ctrl+Alt+G", "Replay the recorded macro"),
            ("?", "Mode help popup (non-text major modes)"),
            (
                "Esc",
                "Close hover / diagnostics panel / secondary cursors / selection",
            ),
        ],
        &["Terminal buffers reserve only Ctrl+Q, Alt+X, F4, F5, F6, F7 and F8."],
    ),
    section(
        "Text Mode - Editing",
        &[
            ("Ctrl+S", "Save the current buffer"),
            ("Ctrl+X / Ctrl+C / Ctrl+V", "Cut / copy / paste"),
            ("Ctrl+Z", "Undo"),
            ("Ctrl+Shift+Z", "Redo"),
            ("Ctrl+Alt+Z", "Toggle a comment on the current line"),
            ("Enter", "Insert a newline"),
            ("Tab", "Insert a tab"),
            ("Backspace / Delete", "Delete before / after the cursor"),
        ],
        &[
            "Typing an opening bracket or quote inserts its pair; markdown files skip single quotes.",
            "In markdown, Enter continues `-` lists and `- [ ]` / `- [x]` todo items, and exits on an empty item.",
            "M-x copy-to-system-clipboard copies the selection, or the whole buffer if none. Native desktop clipboard access does not require helper programs; errors appear in the status line.",
        ],
    ),
    section(
        "Text Mode - Movement and Selection",
        &[
            ("Left / Right / Up / Down", "Move the cursor"),
            ("Shift + movement", "Extend the selection"),
            ("Ctrl+Left / Ctrl+Right", "Move by word"),
            (
                "Ctrl+Alt+Left / Right",
                "Move to the previous / next word end",
            ),
            (
                "Alt+Left / Alt+Right",
                "Prompt for a char and jump back / forward to it",
            ),
            ("Home / End", "Move to line start / end"),
            (
                "PageUp / PageDown",
                "Move by half a page and center on cursor",
            ),
            ("Ctrl+Alt+C then %", "Select the whole buffer"),
            ("Ctrl+Alt+N", "Expand the selection semantically"),
        ],
        &[],
    ),
    section(
        "Marks and Multi-cursor",
        &[
            ("Ctrl+Space", "Push a mark at point"),
            ("Ctrl+Alt+D", "Mark picker"),
            ("Alt+Up / Alt+Down", "Add a cursor above / below"),
            ("Ctrl+Alt+L", "Clear secondary cursors"),
            (
                "Ctrl+Alt+C then s",
                "Preview regex matches live; Enter adds cursors in the selection",
            ),
            (
                "Ctrl+Alt+C then Shift+S",
                "Add a cursor on each selected line",
            ),
        ],
        &[],
    ),
    section(
        "LSP and Diagnostics",
        &[
            ("Alt+.", "Go to definition"),
            ("Alt+/", "Cursor-anchored completion popup"),
            ("Alt+K", "Hover documentation"),
            ("Alt+N / Alt+P", "Next / previous diagnostic"),
            ("M-x lsp-diagnostics", "Toggle the diagnostics panel"),
        ],
        &[
            "Diagnostics also render inline, with an end-of-line message for the first issue on a line.",
            "Inlay hints appear as dim virtual text when the server supports them.",
        ],
    ),
    section(
        "Leader Chord (Ctrl+Alt+C, then)",
        &[
            ("?", "Leader help popup for the current buffer"),
            ("%", "Select the whole buffer"),
            ("a / k", "Open agenda / capture an agenda task"),
            ("n", "New timestamped markdown note"),
            ("Ctrl+Alt+N", "Open the file path under the cursor"),
            ("Ctrl+Alt+C", "Buffer picker (consult-buffer)"),
            ("c / r", "Find file / ripgrep the project"),
            ("Ctrl+V", "Query replace"),
            (
                "s / Shift+S",
                "Regex multi-cursor / cursor per selected line",
            ),
            ("l", "Goto-line prompt"),
            ("x", "Expand-region submenu"),
            ("Shift+N", "Cycle line numbers: off, relative, absolute"),
            ("Home", "Move to the first non-whitespace column"),
            ("h / v", "Horizontal / vertical split"),
            ("Left / Right", "Move focus between vertical split panes"),
            ("Up / Down", "Move focus between horizontal split panes"),
            ("Ctrl+Z", "LSP go-to-definition"),
            ("PageUp / PageDown", "Jump to top / end of file"),
            ("q / Esc", "Quit / cancel the leader"),
        ],
        &[],
    ),
    section(
        "Expand Region (Ctrl+Alt+C then x, then)",
        &[
            ("f", "Expand to the current function"),
            ("a", "Expand to the current argument"),
            ("c", "Expand to the current class or struct"),
            ("Esc", "Cancel"),
        ],
        &["Requires a tree-sitter grammar for the buffer's language."],
    ),
    section(
        "Jump (avy-style)",
        &[
            ("F2 / Alt+;", "Jump to a visible word"),
            ("Ctrl+Alt+'", "Jump to a visible line"),
        ],
        &["Jump overlays use numeric hints generated from 1-9."],
    ),
    section(
        "Macros",
        &[
            ("Ctrl+Alt+V", "Start or stop macro recording"),
            ("Ctrl+Alt+G", "Replay the recorded macro"),
        ],
        &[],
    ),
    section(
        "Dired Mode",
        &[
            ("Enter / Right", "Open the file, or enter the directory"),
            ("Left", "Move to the parent directory"),
            ("Backspace", "Step back through visited directories"),
            ("Up/Down/PgUp/PgDn", "Move between rows"),
            ("Home / End", "Move to row start / end"),
            ("Space", "Toggle the mark on the current entry"),
            (
                "c / Shift+C",
                "Copy selected filename(s) / full path(s) as text",
            ),
            ("Ctrl+C / Ctrl+X", "Stage entries for copy / move"),
            ("Ctrl+V", "Paste staged entries into this directory"),
            (
                "a / r",
                "Add an entry (trailing / makes a directory) / rename",
            ),
            (
                "Shift+D",
                "Delete marked entries recursively, with confirmation",
            ),
            (
                "f",
                "Filter entries by regex; Esc restores the previous filter",
            ),
            ("s", "Toggle sort between modified-date and alphabetical"),
            (". / t", "Toggle dotfiles / details columns"),
            (
                "z / Shift+Z",
                "Archive entries as .zip / .tar.gz, with confirmation",
            ),
            ("g", "Dired goto popup (see below)"),
            ("?", "Dired mode help popup"),
        ],
        &[
            "Only one dired buffer is kept open; opening another directory reuses it.",
            "The right-hand pane previews the highlighted file or directory; large and binary files are skipped.",
            "consult-find and consult-ripgrep run relative to the current dired directory.",
            "Backspace restores the entry that was selected in the directory it returns to, and skips directories that were deleted.",
        ],
    ),
    section(
        "Dired Goto (g, then)",
        &[
            ("configured key", "Open the directory bound to that key"),
            ("Esc", "Cancel"),
        ],
        &[
            "Directories come from ~/.config/cigar/keybindings, one `key = directory` per line.",
            "The popup lists them. Edits apply the next time it opens; without the file, h opens home.",
        ],
    ),
    section(
        "Agenda Mode",
        &[
            ("Up/Down/PgUp/PgDn", "Move between agenda rows"),
            ("Enter", "Open agenda.md at the selected task"),
            ("t", "Toggle the task between done and pending"),
            ("d", "Edit the due date in the calendar popup"),
            ("c / e", "Edit the category / description"),
            ("l", "Follow the task link, if present"),
            ("g", "Refresh the agenda summary"),
            ("v", "Toggle weekly / global agenda view"),
            ("[ / ]", "Show the previous / next week (weekly view)"),
            (".", "Show the current week"),
            ("a", "Add a new task (no source buffer required)"),
            ("?", "Agenda mode help popup"),
        ],
        &[
            "Tasks come from ~/Documents/agenda.md on Linux and ~/Notes/agenda.md on Windows.",
            "Categories come from `agenda-categories = First, Second` in ~/.config/cigar/keybindings.",
            "Weekly view groups due tasks under Monday–Sunday headings, including empty days and a today marker.",
            "Global view lists all pending tasks by category, including undated tasks. Switching back shows the current week.",
            "Toggling a task done keeps it visible until the next refresh or view change.",
            "New tasks prompt for description, due date, category and priority. Arrow keys choose a category; blank leaves it unset.",
        ],
    ),
    section(
        "Git Status Mode",
        &[
            ("Up/Down/PgUp/PgDn", "Move between rows"),
            ("Enter", "Open/preview an item, or confirm branch checkout"),
            (
                "Tab / Shift+Tab",
                "Collapse or expand the section / all sections",
            ),
            ("g", "Refresh repository status"),
            ("n / p", "Jump to the next / previous visible section"),
            (
                "s",
                "Stage the item, or all unstaged paths from the section header",
            ),
            ("u", "Unstage the file, or confirm stash apply"),
            ("k", "Discard the file, with confirmation"),
            ("c / Shift+C", "Start a commit / open the commit popup"),
            ("Shift+A", "Amend HEAD from the selected latest commit row"),
            ("z", "Confirm stash, or confirm popping the top stash"),
            ("x", "Drop the selected stash, with confirmation"),
            ("Shift+B", "Create a branch from the selected stash"),
            ("/", "Search commit messages across all refs"),
            ("b / Shift+P", "Branch popup / remote popup"),
            ("d", "Preview a diff for the row under the cursor"),
            ("?", "Git status mode help popup"),
        ],
        &[
            "The header shows the current branch plus upstream tracking when configured.",
            "Destructive Git confirmation shows repository, branch or detached HEAD, affected files, and risk; stash prompts also name the stash id, message, and base commit. Stash apply/pop needs a clean matching repository; log searches return at most 100 commits.",
        ],
    ),
    section(
        "Git Commit Popup (Shift+C, then)",
        &[
            ("c", "Commit staged changes"),
            ("a", "Amend HEAD from the current commit row"),
            ("z", "Stash tracked changes"),
            ("Esc", "Cancel"),
        ],
        &[],
    ),
    section(
        "Git Branch Popup (b, then)",
        &[
            ("b", "Checkout a branch from a fuzzy minibuffer list"),
            ("n", "Create a branch from HEAD and check it out"),
            ("m", "Merge the selected branch into the current one"),
            ("p", "Checkout the previous branch from HEAD reflog"),
            ("k", "Delete the selected branch, with confirmation"),
            ("Esc", "Cancel"),
        ],
        &[],
    ),
    section(
        "Git Remote Popup (Shift+P, then)",
        &[
            ("p", "Push the current branch to its upstream"),
            ("l", "Pull the current branch (git pull --ff-only)"),
            ("Esc", "Cancel"),
        ],
        &["HTTP(S) remotes prompt for a username and a masked password."],
    ),
    section(
        "Git Diff Mode",
        &[
            ("Up/Down/PgUp/PgDn", "Move through the diff"),
            ("n / p", "Jump to the next / previous hunk header"),
            ("s / u", "Stage / unstage the current hunk"),
            ("k", "Discard the current hunk, with confirmation"),
            ("g", "Refresh the diff"),
            ("q", "Close the diff and return to git status"),
            ("?", "Git diff mode help popup"),
        ],
        &["Opened from git status with d, or Enter on a stash or commit row."],
    ),
    section(
        "Git Blame Mode",
        &[
            ("Up/Down/PgUp/PgDn", "Move through blamed lines"),
            ("n / p", "Jump to the next / previous distinct commit"),
            ("Enter", "Open the commit diff at point"),
            ("q", "Close blame and return to the source buffer"),
            ("?", "Git blame mode help popup"),
        ],
        &[
            "Opened from a saved, unmodified file with M-x git-blame.",
            "Commit, author, and summary are fixed-width columns measured in terminal cells, so non-ASCII author names stay aligned.",
        ],
    ),
    section(
        "Terminal Mode",
        &[
            (
                "Ctrl+Shift+V",
                "Paste the editor clipboard into the terminal",
            ),
            ("Ctrl+Q", "Quit the editor"),
            ("Alt+X / F4", "Command minibuffer"),
            (
                "F5 / F6 / F7 / F8",
                "Close split / git status / new terminal / buffers",
            ),
        ],
        &[
            "Every other key is forwarded to the shell instead of editing the buffer.",
            "Terminal buffers are not file-backed and cannot be saved.",
        ],
    ),
    section(
        "Minibuffer",
        &[
            ("Enter", "Accept the current input or selection"),
            ("Esc", "Cancel the prompt or confirmation"),
            ("Backspace", "Delete one character"),
            ("Left / Right", "Move within editable input"),
            ("Up / Down", "Move through candidates"),
            ("Tab", "Complete with the selected candidate"),
            ("Space", "Buffer-close picker: toggle the close tag"),
            ("!", "Buffer-close picker: start the force-close flow"),
        ],
        &[
            "Confirm prompts take typed answers: y/n, y/n/c, or y/n/a/c depending on the prompt.",
            "Save prompt when the file changed on disk: y overwrites, r reloads (undoable), n cancels.",
            "Buffer-close save prompt: y saves and closes, n closes without saving, c cancels the rest.",
        ],
    ),
    section(
        "Calendar Popup",
        &[
            ("Left / Right", "Move one day"),
            ("Up / Down", "Move one week"),
            ("PageUp / PageDown", "Move one month"),
            ("Home", "Jump to today"),
            ("Enter", "Accept the selected date"),
            ("Backspace / Delete", "Clear the due date"),
            ("Esc", "Cancel"),
        ],
        &["Used by the agenda due-date capture and edit flows."],
    ),
];

/// Builds every row of the manual, static sections first and the generated
/// command list last.
pub(crate) fn manual_rows() -> Vec<KeybindingsRow> {
    let mut rows = vec![
        KeybindingsRow::Title("Cigar Keybindings".to_string()),
        KeybindingsRow::Note(
            "Read-only manual - q closes, n/p jump sections, ? shows the mode popup".to_string(),
        ),
    ];
    for section in SECTIONS {
        push_section(&mut rows, section.title, section.notes, |rows| {
            push_entries(
                rows,
                section
                    .entries
                    .iter()
                    .map(|(keys, description)| ((*keys).to_string(), (*description).to_string())),
            );
        });
    }
    push_section(
        &mut rows,
        "Commands (Alt+X or F4)",
        &["Every command registered in the command table, with its minibuffer annotation."],
        |rows| {
            let mut commands: Vec<_> = commands::COMMANDS
                .iter()
                .map(|entry| (entry.spec.name, entry.spec.annotation))
                .collect();
            commands.sort_by_key(|(name, _)| *name);
            push_entries(
                rows,
                commands
                    .into_iter()
                    .map(|(name, annotation)| (format!("M-x {name}"), annotation.to_string())),
            );
        },
    );
    rows
}

/// Pushes entry rows sharing one key-column width, so a section aligns itself.
fn push_entries(
    rows: &mut Vec<KeybindingsRow>,
    entries: impl IntoIterator<Item = (String, String)>,
) {
    let entries: Vec<(String, String)> = entries.into_iter().collect();
    let key_width = entries
        .iter()
        .map(|(keys, _)| keys.chars().count())
        .max()
        .unwrap_or(0)
        .max(MIN_KEY_COLUMN_WIDTH);
    for (keys, description) in entries {
        rows.push(KeybindingsRow::Entry {
            keys,
            description,
            key_width,
        });
    }
}

fn push_section(
    rows: &mut Vec<KeybindingsRow>,
    title: &str,
    notes: &[&str],
    entries: impl FnOnce(&mut Vec<KeybindingsRow>),
) {
    rows.push(KeybindingsRow::Blank);
    rows.push(KeybindingsRow::Section(title.to_string()));
    entries(rows);
    for note in notes {
        rows.push(KeybindingsRow::Note((*note).to_string()));
    }
}

/// Renders rows to buffer text. One row is exactly one line, so the cursor line
/// and `KeybindingsState::rows` stay in step.
pub(crate) fn rows_to_text(rows: &[KeybindingsRow]) -> String {
    rows.iter().map(row_text).collect::<Vec<_>>().join("\n")
}

pub(crate) fn row_text(row: &KeybindingsRow) -> String {
    match row {
        KeybindingsRow::Title(title) => title.clone(),
        KeybindingsRow::Section(title) => title.clone(),
        KeybindingsRow::Entry {
            keys,
            description,
            key_width,
        } => {
            let (keys, description) = entry_columns(keys, description, *key_width);
            format!("{keys}{description}")
        }
        KeybindingsRow::Note(note) => format!("{ENTRY_INDENT}{note}"),
        KeybindingsRow::Blank => String::new(),
    }
}

/// Splits an entry line into its key column and its (padded) description
/// column, so the renderer can style the two halves without re-deriving the
/// layout the buffer text already uses.
pub(crate) fn entry_columns(keys: &str, description: &str, key_width: usize) -> (String, String) {
    let padding = key_width.saturating_sub(keys.chars().count());
    (
        format!("{ENTRY_INDENT}{keys}"),
        format!("{}  {description}", " ".repeat(padding)),
    )
}

impl App {
    pub(super) fn open_keybindings_command(&mut self) {
        if let Some(idx) = self
            .editor
            .buffers
            .iter()
            .position(|buffer| buffer.is_keybindings_mode())
        {
            self.switch_current_buffer(idx, true);
            self.focus = Focus::Editor;
            self.ensure_cursor_visible();
            self.status_info("Keybindings manual");
            return;
        }
        let rows = manual_rows();
        let text = rows_to_text(&rows);
        let id = self.editor.alloc_id();
        let origin_buffer_id = Some(self.editor.current().id);
        let buffer = Buffer::keybindings(id, text, rows, origin_buffer_id);
        self.editor.buffers.push(buffer);
        let idx = self.editor.buffers.len().saturating_sub(1);
        self.switch_current_buffer(idx, true);
        self.focus = Focus::Editor;
        self.ensure_cursor_visible();
        self.status_info("Keybindings manual - q closes, n/p jump sections");
    }

    pub(super) fn close_keybindings_buffer(&mut self) {
        let Some(state) = self.current_keybindings_state() else {
            self.status_warn("Not in the keybindings buffer");
            return;
        };
        let buffer_id = self.editor.current().id;
        if let Some(origin_id) = state.origin_buffer_id
            && let Some(origin_idx) = self.editor.find_buffer_index_by_id(origin_id)
        {
            self.switch_current_buffer(origin_idx, false);
            if self.remove_buffer_with_cleanup(buffer_id).is_some() {
                self.normalize_panes_after_buffer_change();
            }
            self.focus = Focus::Editor;
            self.status_info("Closed keybindings manual");
            return;
        }
        if self.remove_buffer_with_cleanup(buffer_id).is_some() {
            self.normalize_panes_after_buffer_change();
            self.focus = Focus::Editor;
            self.status_info("Closed keybindings manual");
        } else {
            self.status_warn("Cannot close the only remaining buffer");
        }
    }

    pub(super) fn jump_keybindings_section(&mut self, forward: bool) {
        let Some(state) = self.current_keybindings_state() else {
            self.status_warn("Not in the keybindings buffer");
            return;
        };
        if state.section_lines.is_empty() {
            self.status_warn("No sections in the keybindings buffer");
            return;
        }
        let current_line = self.editor.current().line_col().0;
        let target = if forward {
            state
                .section_lines
                .iter()
                .copied()
                .find(|line| *line > current_line)
                .unwrap_or_else(|| state.section_lines[0])
        } else {
            state
                .section_lines
                .iter()
                .copied()
                .rev()
                .find(|line| *line < current_line)
                .unwrap_or_else(|| *state.section_lines.last().unwrap_or(&0))
        };
        self.editor.current_mut().set_cursor_line_col(target, 0);
        self.ensure_cursor_visible();
        let title = match state.rows.get(target) {
            Some(KeybindingsRow::Section(title)) => title.clone(),
            _ => format!("line {}", target + 1),
        };
        self.status_info(title);
    }

    pub(super) fn current_keybindings_state(&self) -> Option<KeybindingsState> {
        match &self.editor.current().major_mode {
            MajorMode::Keybindings(state) => Some(state.clone()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_render_one_line_per_row() {
        let rows = manual_rows();
        let text = rows_to_text(&rows);
        assert_eq!(text.lines().count(), rows.len());
        assert!(!text.ends_with('\n'));
    }

    #[test]
    fn manual_covers_every_registered_command() {
        let rows = manual_rows();
        let text = rows_to_text(&rows);
        for entry in commands::COMMANDS {
            let expected = format!("M-x {}", entry.spec.name);
            assert!(
                text.contains(&expected),
                "keybinding manual is missing {expected}"
            );
        }
    }

    #[test]
    fn manual_has_sections_for_each_major_mode() {
        let titles: Vec<String> = manual_rows()
            .into_iter()
            .filter_map(|row| match row {
                KeybindingsRow::Section(title) => Some(title),
                _ => None,
            })
            .collect();
        for expected in [
            "This Buffer",
            "Universal (every major mode)",
            "Dired Mode",
            "Agenda Mode",
            "Git Status Mode",
            "Git Diff Mode",
            "Git Blame Mode",
            "Terminal Mode",
            "Minibuffer",
            "Commands (Alt+X or F4)",
        ] {
            assert!(
                titles.iter().any(|title| title == expected),
                "missing section {expected}"
            );
        }
    }

    #[test]
    fn every_key_fits_its_section_column() {
        for row in manual_rows() {
            if let KeybindingsRow::Entry {
                keys, key_width, ..
            } = row
            {
                assert!(
                    keys.chars().count() <= key_width,
                    "{keys:?} is wider than its key column and would break alignment"
                );
            }
        }
    }

    #[test]
    fn descriptions_align_within_a_section() {
        let rows = manual_rows();
        let mut section = None;
        let mut offsets: Vec<(String, usize)> = Vec::new();
        for row in &rows {
            match row {
                KeybindingsRow::Section(title) => {
                    assert_aligned(&offsets, section.as_deref());
                    offsets.clear();
                    section = Some(title.clone());
                }
                KeybindingsRow::Entry { description, .. } => {
                    let text = row_text(row);
                    let offset = text.rfind(description.as_str()).expect("description");
                    offsets.push((description.clone(), offset));
                }
                _ => {}
            }
        }
        assert_aligned(&offsets, section.as_deref());
    }

    fn assert_aligned(offsets: &[(String, usize)], section: Option<&str>) {
        let Some((_, first)) = offsets.first() else {
            return;
        };
        for (description, offset) in offsets {
            assert_eq!(
                offset, first,
                "{description:?} is misaligned in section {section:?}"
            );
        }
    }

    #[test]
    fn entry_rows_align_descriptions() {
        let row = KeybindingsRow::Entry {
            keys: "q".to_string(),
            description: "Close the manual".to_string(),
            key_width: 10,
        };
        let text = row_text(&row);
        assert!(text.starts_with("  q"));
        assert!(text.ends_with("Close the manual"));
        assert_eq!(
            text.find("Close").expect("description present"),
            ENTRY_INDENT.len() + 10 + 2
        );
    }
}
