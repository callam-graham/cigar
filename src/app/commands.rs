use super::*;

pub(super) struct CommandEntry {
    pub spec: CommandSpec,
    pub handler: fn(&mut App),
}

pub(super) const COMMANDS: &[CommandEntry] = &[
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::ExecuteExtendedCommand,
            name: "execute-extended-command",
            annotation: "F4 dispatcher",
        },
        handler: execute_extended_command,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::Dired,
            name: "dired",
            annotation: "Open directory browser in current directory",
        },
        handler: open_dired_command,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::Agenda,
            name: "agenda",
            annotation: "Open markdown agenda summary",
        },
        handler: App::open_agenda_command,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::AgendaCapture,
            name: "agenda-capture",
            annotation: "Add an agenda task; a source selection is optional",
        },
        handler: App::capture_agenda_command,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::GitStatus,
            name: "git-status",
            annotation: "Open a Magit-style git status buffer for the current repository",
        },
        handler: App::open_git_status_command,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::NewNote,
            name: "new-note",
            annotation: "Create and open a timestamped markdown note in ~/Notes",
        },
        handler: App::new_note_command,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::ConsultBuffer,
            name: "consult-buffer",
            annotation: "Switch buffers",
        },
        handler: App::open_buffer_picker,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::ConsultBufferClose,
            name: "consult-buffer-close",
            annotation: "Tag and close open buffers",
        },
        handler: App::open_buffer_close_picker,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::ConsultGotoLine,
            name: "consult-goto-line",
            annotation: "Jump to line",
        },
        handler: App::open_goto_line_prompt,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::ConsultMark,
            name: "consult-mark",
            annotation: "Jump to mark ring",
        },
        handler: App::open_mark_picker,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::ConsultFind,
            name: "consult-find",
            annotation: "Project file picker",
        },
        handler: App::open_find_file_picker,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::ConsultRipgrep,
            name: "consult-ripgrep",
            annotation: "Project text search",
        },
        handler: App::open_ripgrep_picker,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::SetTheme,
            name: "set-theme",
            annotation: "Switch UI/syntax theme",
        },
        handler: App::open_theme_picker,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::JumpWord,
            name: "jump-word",
            annotation: "Avy-style visible word jump",
        },
        handler: App::open_jump_char_prompt,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::JumpLine,
            name: "jump-line",
            annotation: "Avy-style visible line jump",
        },
        handler: App::open_jump_line_prompt,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::MultiCursorRegex,
            name: "multi-cursor-regex",
            annotation: "Add cursors on regex matches in selection",
        },
        handler: App::open_regex_multi_cursor_prompt,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::MultiCursorLines,
            name: "multi-cursor-lines",
            annotation: "Add cursors on each selected line",
        },
        handler: multi_cursor_lines,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::MoveToCharForward,
            name: "move-to-char-forward",
            annotation: "Prompt for character and jump forward",
        },
        handler: App::open_move_to_char_forward_prompt,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::MoveToCharBackward,
            name: "move-to-char-backward",
            annotation: "Prompt for character and jump backward",
        },
        handler: App::open_move_to_char_backward_prompt,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::GotoLine,
            name: "goto-line",
            annotation: "Prompt for line number and jump",
        },
        handler: App::open_goto_line_number_prompt,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::FindFile,
            name: "find-file",
            annotation: "Open file path",
        },
        handler: App::open_open_file_prompt,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::OpenFile,
            name: "open-file",
            annotation: "Alias for find-file",
        },
        handler: App::open_open_file_prompt,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::FindFileAtPoint,
            name: "find-file-at-point",
            annotation: "Open the file path under the cursor",
        },
        handler: App::open_file_at_point,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::SaveBuffer,
            name: "save-buffer",
            annotation: "Write current buffer",
        },
        handler: save_buffer,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::CommentCurrentLine,
            name: "comment-current-line",
            annotation: "Toggle a file-type-aware comment on the current line",
        },
        handler: App::comment_current_line,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::Terminal,
            name: "terminal",
            annotation: "Open an interactive shell in a terminal buffer",
        },
        handler: App::open_terminal_command,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::LspHealth,
            name: "lsp-health",
            annotation: "Check Rust/Python LSP server availability",
        },
        handler: lsp_health,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::LspStart,
            name: "lsp-start",
            annotation: "Start LSP server",
        },
        handler: App::open_lsp_start_prompt,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::LspStop,
            name: "lsp-stop",
            annotation: "Stop LSP server",
        },
        handler: lsp_stop,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::LspStatus,
            name: "lsp-status",
            annotation: "Show LSP state",
        },
        handler: lsp_status,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::LspDefinition,
            name: "lsp-definition",
            annotation: "Go to symbol definition",
        },
        handler: App::lsp_goto_definition,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::LspHover,
            name: "lsp-hover",
            annotation: "Show hover docs at cursor",
        },
        handler: App::lsp_hover,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::LspComplete,
            name: "lsp-complete",
            annotation: "Show LSP completion candidates",
        },
        handler: App::lsp_complete,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::LspDiagnostics,
            name: "lsp-diagnostics",
            annotation: "Toggle diagnostics panel",
        },
        handler: toggle_lsp_diagnostics,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::LspDiagnosticNext,
            name: "lsp-diagnostic-next",
            annotation: "Jump to next diagnostic",
        },
        handler: lsp_diagnostic_next,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::LspDiagnosticPrev,
            name: "lsp-diagnostic-prev",
            annotation: "Jump to previous diagnostic",
        },
        handler: lsp_diagnostic_prev,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::ExpandRegion,
            name: "expand-region",
            annotation: "Expand selection semantically",
        },
        handler: App::expand_region,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::ExpandRegionFunction,
            name: "expand-region-function",
            annotation: "Expand selection to the current function",
        },
        handler: expand_region_function,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::ExpandRegionArgument,
            name: "expand-region-argument",
            annotation: "Expand selection to the current argument",
        },
        handler: expand_region_argument,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::ExpandRegionClass,
            name: "expand-region-class",
            annotation: "Expand selection to the current class",
        },
        handler: expand_region_class,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::QueryReplace,
            name: "query-replace",
            annotation: "Preview and confirm text replacements in the current buffer",
        },
        handler: App::open_query_replace_search_prompt,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::DuplicateLine,
            name: "duplicate-line",
            annotation: "Duplicate the current line or selected lines",
        },
        handler: duplicate_line,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::DeleteLine,
            name: "delete-line",
            annotation: "Delete the current line or selected lines",
        },
        handler: delete_line,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::MoveLineUp,
            name: "move-line-up",
            annotation: "Move the current line or selected lines up",
        },
        handler: move_line_up,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::MoveLineDown,
            name: "move-line-down",
            annotation: "Move the current line or selected lines down",
        },
        handler: move_line_down,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::IndentRegion,
            name: "indent-region",
            annotation: "Indent the current line or selected lines by one indent unit",
        },
        handler: indent_region,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::DedentRegion,
            name: "dedent-region",
            annotation: "Dedent the current line or selected lines by one indent unit",
        },
        handler: dedent_region,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::CommentRegion,
            name: "comment-region",
            annotation: "Comment or uncomment the current line or selected lines",
        },
        handler: comment_region,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::GitGutter,
            name: "git-gutter",
            annotation: "Toggle the git change gutter for text buffers",
        },
        handler: git_gutter,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::GitGutterNextHunk,
            name: "git-gutter-next-hunk",
            annotation: "Jump to the next changed hunk",
        },
        handler: App::git_gutter_next_hunk,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::GitGutterPrevHunk,
            name: "git-gutter-previous-hunk",
            annotation: "Jump to the previous changed hunk",
        },
        handler: App::git_gutter_previous_hunk,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::GitGutterStageHunk,
            name: "git-gutter-stage-hunk",
            annotation: "Stage the worktree hunk at point",
        },
        handler: App::git_gutter_stage_hunk,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::GitGutterUnstageHunk,
            name: "git-gutter-unstage-hunk",
            annotation: "Unstage the index hunk at point",
        },
        handler: App::git_gutter_unstage_hunk,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::GitGutterRevertHunk,
            name: "git-gutter-revert-hunk",
            annotation: "Revert the worktree hunk at point",
        },
        handler: App::git_gutter_revert_hunk,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::GitConflictNext,
            name: "git-conflict-next",
            annotation: "Jump to the next conflict region",
        },
        handler: App::git_conflict_next,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::GitConflictAcceptOurs,
            name: "git-conflict-accept-ours",
            annotation: "Accept ours in the conflict at point",
        },
        handler: App::git_conflict_accept_ours,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::GitConflictAcceptTheirs,
            name: "git-conflict-accept-theirs",
            annotation: "Accept theirs in the conflict at point",
        },
        handler: App::git_conflict_accept_theirs,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::GitConflictAcceptCurrent,
            name: "git-conflict-accept-current",
            annotation: "Keep current conflict contents and remove markers",
        },
        handler: App::git_conflict_accept_current,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::GitConflictMarkResolved,
            name: "git-conflict-mark-resolved",
            annotation: "Save and stage a conflict-free file",
        },
        handler: App::git_conflict_mark_resolved,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::GitBlame,
            name: "git-blame",
            annotation: "Open line blame for the current file",
        },
        handler: App::open_git_blame,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::GitBlameNextCommit,
            name: "git-blame-next-commit",
            annotation: "Jump to the next blamed commit",
        },
        handler: App::git_blame_next_commit,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::GitBlamePrevCommit,
            name: "git-blame-previous-commit",
            annotation: "Jump to the previous blamed commit",
        },
        handler: App::git_blame_previous_commit,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::GitBlameVisitCommit,
            name: "git-blame-visit-commit",
            annotation: "Show the commit at point",
        },
        handler: App::git_blame_visit_commit,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::GitBlameQuit,
            name: "git-blame-quit",
            annotation: "Close blame and return to its source",
        },
        handler: App::close_git_blame,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::TerminalScrollback,
            name: "terminal-scrollback",
            annotation: "Enter terminal scrollback navigation mode",
        },
        handler: terminal_scrollback,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::TerminalCopyScreen,
            name: "terminal-copy",
            annotation: "Copy the terminal selection or visible screen to the clipboard",
        },
        handler: terminal_copy,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::ShowKeybinds,
            name: "show-keybinds",
            annotation: "Show current-buffer keybindings popup",
        },
        handler: show_keybinds,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::Keybindings,
            name: "keybindings",
            annotation: "Open the full keybinding manual in a read-only buffer",
        },
        handler: App::open_keybindings_command,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::CopyToSystemClipboard,
            name: "copy-to-system-clipboard",
            annotation: "Copy selection (or whole buffer) to the OS clipboard",
        },
        handler: copy_to_system_clipboard,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::PasteFromSystemClipboard,
            name: "paste-from-system-clipboard",
            annotation: "Paste text from the OS clipboard",
        },
        handler: paste_from_system_clipboard,
    },
    CommandEntry {
        spec: CommandSpec {
            id: CommandId::Quit,
            name: "quit",
            annotation: "Exit editor",
        },
        handler: App::request_quit,
    },
];

pub(super) fn run(app: &mut App, id: CommandId) {
    if let Some(entry) = COMMANDS.iter().find(|entry| entry.spec.id == id) {
        (entry.handler)(app);
    }
}

fn execute_extended_command(app: &mut App) {
    app.open_command_prompt("F4 ".to_string());
}

fn open_dired_command(app: &mut App) {
    let dir = app.dired_command_dir();
    let _ = app.open_dired(dir, true);
}

fn multi_cursor_lines(app: &mut App) {
    app.apply_line_multi_cursor();
    app.focus = Focus::Editor;
}

fn save_buffer(app: &mut App) {
    let _ = app.save_current_buffer();
    app.focus = Focus::Editor;
}

fn lsp_health(app: &mut App) {
    app.status = app.lsp.request_health_check().unwrap_or_else(|error| error);
    app.focus = Focus::Editor;
}

fn lsp_stop(app: &mut App) {
    app.status = app.lsp.stop();
    app.focus = Focus::Editor;
}

fn lsp_status(app: &mut App) {
    app.status = app.lsp.status();
    app.focus = Focus::Editor;
}

fn toggle_lsp_diagnostics(app: &mut App) {
    app.diagnostics_panel = !app.diagnostics_panel;
    app.status = if app.diagnostics_panel {
        "Diagnostics panel open".to_string()
    } else {
        "Diagnostics panel closed".to_string()
    };
    app.focus = Focus::Editor;
}

fn lsp_diagnostic_next(app: &mut App) {
    app.lsp_diag_jump(true);
}

fn lsp_diagnostic_prev(app: &mut App) {
    app.lsp_diag_jump(false);
}

fn expand_region_function(app: &mut App) {
    app.expand_region_semantic(SemanticExpandTarget::Function);
}

fn expand_region_argument(app: &mut App) {
    app.expand_region_semantic(SemanticExpandTarget::Argument);
}

fn expand_region_class(app: &mut App) {
    app.expand_region_semantic(SemanticExpandTarget::Class);
}

fn duplicate_line(app: &mut App) {
    app.duplicate_current_lines();
    app.focus = Focus::Editor;
}

fn delete_line(app: &mut App) {
    app.delete_current_lines();
    app.focus = Focus::Editor;
}

fn move_line_up(app: &mut App) {
    app.move_current_lines(-1);
    app.focus = Focus::Editor;
}

fn move_line_down(app: &mut App) {
    app.move_current_lines(1);
    app.focus = Focus::Editor;
}

fn indent_region(app: &mut App) {
    app.indent_current_region();
    app.focus = Focus::Editor;
}

fn dedent_region(app: &mut App) {
    app.dedent_current_region();
    app.focus = Focus::Editor;
}

fn comment_region(app: &mut App) {
    app.toggle_comment_region();
    app.focus = Focus::Editor;
}

fn git_gutter(app: &mut App) {
    app.toggle_git_gutter();
    app.focus = Focus::Editor;
}

fn terminal_scrollback(app: &mut App) {
    app.enter_terminal_scrollback();
    app.focus = Focus::Editor;
}

fn terminal_copy(app: &mut App) {
    app.copy_terminal_selection();
    app.focus = Focus::Editor;
}

fn show_keybinds(app: &mut App) {
    app.pending_input = PendingInput::ShowKeybinds;
    app.status = "Keybindings".to_string();
}

fn copy_to_system_clipboard(app: &mut App) {
    app.focus = super::Focus::Editor;
    app.copy_to_system_clipboard();
}

fn paste_from_system_clipboard(app: &mut App) {
    app.focus = super::Focus::Editor;
    app.paste_from_system_clipboard();
}
