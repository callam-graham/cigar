use super::helpers::{FuzzyQuery, command_candidates};
use super::*;

pub(super) struct MinibufferController;

impl MinibufferController {
    pub(super) fn apply_preview(app: &mut App, mode: MinibufferMode) {
        match mode {
            MinibufferMode::BufferPicker | MinibufferMode::BufferClosePicker => {
                if let Some(Candidate {
                    action: CandidateAction::Buffer(idx),
                    ..
                }) = app.minibuffer.candidates.get(app.minibuffer.selected)
                    && *idx < app.editor.buffers.len()
                {
                    app.switch_current_buffer(*idx, false);
                    app.center_cursor_in_view();
                }
            }
            MinibufferMode::GotoLine => {
                if let Some(Candidate {
                    action: CandidateAction::GotoLine(line),
                    ..
                }) = app.minibuffer.candidates.get(app.minibuffer.selected)
                {
                    app.editor.current_mut().set_cursor_line_col(*line, 0);
                    app.center_cursor_in_view();
                }
            }
            MinibufferMode::MarkPicker => {
                if let Some(Candidate {
                    action: CandidateAction::Mark(pos),
                    ..
                }) = app.minibuffer.candidates.get(app.minibuffer.selected)
                {
                    app.editor.current_mut().cursor = *pos;
                    app.center_cursor_in_view();
                }
            }
            MinibufferMode::ThemePicker => {
                let theme_name = app
                    .minibuffer
                    .candidates
                    .get(app.minibuffer.selected)
                    .and_then(|candidate| match &candidate.action {
                        CandidateAction::Theme(name) => Some(name.clone()),
                        _ => None,
                    });
                if let Some(theme_name) = theme_name {
                    app.apply_theme(&theme_name, false);
                }
            }
            MinibufferMode::FindFile => {
                let path =
                    app.find_file_selected_candidate_action()
                        .and_then(|action| match action {
                            CandidateAction::File(path) => Some(path),
                            _ => None,
                        });
                if app.frontend_manages_file_previews {
                    if path.is_none() {
                        app.drop_find_preview_buffer();
                    }
                } else if let Some(path) = path {
                    let _ = app.preview_find_path(path);
                } else {
                    app.drop_find_preview_buffer();
                }
            }
            _ => {}
        }
    }

    pub(super) fn accept(app: &mut App, mode: MinibufferMode) {
        if mode == MinibufferMode::GotoLine && app.consult_line_is_loading() {
            app.refresh_candidates(mode);
            if app.consult_line_is_loading() {
                app.status = "Consult-line results are still loading".to_string();
                return;
            }
        }
        match mode {
            MinibufferMode::FindFile => {
                let input = app.minibuffer.input.trim().to_string();
                let action = app.find_file_selected_candidate_action();
                if let Some(action) = action {
                    app.execute_candidate(action);
                    app.finish_minibuffer_preview(true);
                } else if !input.is_empty() {
                    app.open_create_file_confirm(input);
                } else {
                    app.status = "Expected file path".to_string();
                }
            }
            MinibufferMode::Command
            | MinibufferMode::BufferPicker
            | MinibufferMode::GotoLine
            | MinibufferMode::MarkPicker
            | MinibufferMode::ThemePicker
            | MinibufferMode::Ripgrep => {
                let action = app.selected_minibuffer_candidate_action(mode);
                if let Some(action) = action {
                    if mode == MinibufferMode::Command {
                        // Finish the old picker before a command opens another
                        // one, preserving the new picker's origin and requests.
                        app.finish_minibuffer_preview(true);
                        app.execute_candidate(action);
                    } else {
                        app.execute_candidate(action);
                        app.finish_minibuffer_preview(true);
                    }
                } else {
                    app.finish_minibuffer_preview(false);
                    app.status = "No candidate selected".to_string();
                    app.focus = Focus::Editor;
                }
            }
            MinibufferMode::BufferClosePicker => {
                let has_selection = app
                    .minibuffer
                    .candidates
                    .get(app.minibuffer.selected)
                    .is_some()
                    || !app.buffer_close_tagged.is_empty();
                if has_selection {
                    app.close_tagged_or_selected_buffers();
                    app.finish_minibuffer_preview(true);
                } else {
                    app.finish_minibuffer_preview(false);
                    app.status = "No candidate selected".to_string();
                    app.focus = Focus::Editor;
                }
            }
            MinibufferMode::OpenFile => {
                let input = app.minibuffer.input.trim().to_string();
                if input.is_empty() {
                    app.status = "Expected file path".to_string();
                } else {
                    let _ = app.open_path(input);
                }
            }
            MinibufferMode::DiredRename => app.resolve_dired_rename_submit(),
            MinibufferMode::DiredAdd => app.resolve_dired_add_submit(),
            MinibufferMode::DiredFilter => app.resolve_dired_filter_submit(),
            MinibufferMode::LspStart => {
                let cmd = app.minibuffer.input.trim().to_string();
                match app.lsp.start(cmd, &app.root_dir) {
                    Ok(msg) => {
                        app.sync_all_lsp_documents();
                        app.status = msg;
                    }
                    Err(err) => app.status = err,
                }
                app.focus = Focus::Editor;
            }
            MinibufferMode::RegexMultiCursor => {
                let pattern = app.minibuffer.input.trim().to_string();
                if pattern.is_empty() {
                    app.status = "Expected regex pattern".to_string();
                } else {
                    app.apply_regex_multi_cursor(&pattern);
                }
                app.focus = Focus::Editor;
            }
            MinibufferMode::MoveToCharForward => {
                if let Some(ch) = app.minibuffer.input.chars().next() {
                    app.move_to_char_forward(ch);
                } else {
                    app.status = "Type a target character".to_string();
                }
                app.focus = Focus::Editor;
            }
            MinibufferMode::MoveToCharBackward => {
                if let Some(ch) = app.minibuffer.input.chars().next() {
                    app.move_to_char_backward(ch);
                } else {
                    app.status = "Type a target character".to_string();
                }
                app.focus = Focus::Editor;
            }
            MinibufferMode::GotoLineDirect => {
                let input = app.minibuffer.input.trim();
                match input.parse::<usize>() {
                    Ok(line) if line > 0 => {
                        let target = line.saturating_sub(1);
                        app.push_mark_current();
                        app.editor.current_mut().set_cursor_line_col(target, 0);
                        app.clear_selection();
                        app.center_cursor_in_view();
                        app.status = format!("Moved to line {}", line);
                    }
                    _ => app.status = "Expected positive line number".to_string(),
                }
                app.focus = Focus::Editor;
            }
            MinibufferMode::AgendaCaptureDescription => app.resolve_agenda_capture_description(),
            MinibufferMode::AgendaCaptureDueDate => app.resolve_agenda_capture_due_date(),
            MinibufferMode::AgendaCaptureCategory => app.resolve_agenda_capture_category(),
            MinibufferMode::AgendaCapturePriority => app.resolve_agenda_capture_priority(),
            MinibufferMode::AgendaEditDescription
            | MinibufferMode::AgendaEditDueDate
            | MinibufferMode::AgendaEditCategory => app.resolve_agenda_edit_submit(),
            MinibufferMode::NewNoteTitle => app.resolve_new_note_title_submit(),
            MinibufferMode::GitCommitMessage => app.resolve_git_commit_submit(),
            MinibufferMode::GitStashMessage => app.resolve_git_stash_submit(),
            MinibufferMode::GitBranchName => app.resolve_git_branch_submit(),
            MinibufferMode::GitLogSearch => app.resolve_git_log_search_submit(),
            MinibufferMode::GitStashBranchName => app.resolve_git_stash_branch_submit(),
            MinibufferMode::GitHttpUsername => app.resolve_git_http_username_submit(),
            MinibufferMode::GitHttpPassword => app.resolve_git_http_password_submit(),
            MinibufferMode::GitBranchCheckout => {
                let action = app.selected_minibuffer_candidate_action(mode);
                if let Some(action) = action {
                    app.execute_candidate(action);
                    app.finish_minibuffer_preview(true);
                } else {
                    app.finish_minibuffer_preview(false);
                    app.status = "No branch selected".to_string();
                    app.focus = Focus::Editor;
                }
            }
            MinibufferMode::QueryReplaceSearch => {
                let search = app.minibuffer.input.clone();
                if search.is_empty() {
                    app.status = "Expected search text".to_string();
                } else {
                    app.open_query_replace_replace_prompt(search);
                }
            }
            MinibufferMode::QueryReplaceReplace => {
                if let Some(pending) = &mut app.pending_query_replace {
                    pending.replace = app.minibuffer.input.clone();
                    app.open_query_replace_confirm_prompt();
                } else {
                    app.status = "No pending query replace".to_string();
                    app.focus = Focus::Editor;
                }
            }
            MinibufferMode::JumpCharTarget => {
                if let Some(ch) = app.minibuffer.input.chars().next() {
                    app.open_jump_hint_prompt(ch);
                } else {
                    app.status = "Type a target character".to_string();
                }
            }
            MinibufferMode::JumpCharHint => {
                if let Some(target) = app.filtered_jump_targets().first().cloned() {
                    app.jump_to_target(&target);
                } else {
                    app.status = "No jump matches".to_string();
                }
            }
            MinibufferMode::ConfirmCreateFile
            | MinibufferMode::ConfirmCreateAgenda
            | MinibufferMode::ConfirmCreateNote
            | MinibufferMode::ConfirmGitOperation
            | MinibufferMode::ConfirmGitStageAll
            | MinibufferMode::ConfirmSaveConflict
            | MinibufferMode::ConfirmQuitSave
            | MinibufferMode::ConfirmQuitTerminal
            | MinibufferMode::ConfirmKillBufferSave
            | MinibufferMode::ConfirmKillTerminal
            | MinibufferMode::ConfirmForceCloseBuffers
            | MinibufferMode::ConfirmDiredDelete
            | MinibufferMode::ConfirmDiredArchive
            | MinibufferMode::ConfirmDiredExtract
            | MinibufferMode::QueryReplaceConfirm => {
                app.status = App::confirmation_prompt(mode)
                    .unwrap_or_default()
                    .to_string();
            }
        }
    }

    pub(super) fn refresh_candidates(app: &mut App, mode: MinibufferMode) {
        if mode == MinibufferMode::GotoLine {
            app.minibuffer.candidates = app.goto_line_candidates();
            if !app.consult_line_is_loading() {
                app.clamp_minibuffer_selection(mode);
            }
            return;
        }
        let input = app.minibuffer.input.trim().to_string();
        let mut candidates = match mode {
            MinibufferMode::Command => command_candidates(),
            MinibufferMode::BufferPicker => app
                .editor
                .buffers
                .iter()
                .enumerate()
                .map(|(idx, buffer)| Candidate {
                    label: buffer.display_name(),
                    annotation: buffer
                        .path
                        .as_ref()
                        .map(|path| format!("#{} {}", buffer.id, path.display()))
                        .unwrap_or_else(|| format!("#{} scratch", buffer.id)),
                    action: CandidateAction::Buffer(idx),
                })
                .collect(),
            MinibufferMode::BufferClosePicker => {
                let current_idx = app.editor.current_buffer;
                let len = app.editor.buffers.len();
                (0..len)
                    .map(|offset| {
                        if offset == 0 {
                            current_idx
                        } else if offset <= current_idx {
                            offset - 1
                        } else {
                            offset
                        }
                    })
                    .map(|idx| {
                        let buffer = &app.editor.buffers[idx];
                        let marker = if app.buffer_close_tagged.contains(&buffer.id) {
                            "[x]"
                        } else {
                            "[ ]"
                        };
                        Candidate {
                            label: format!("{marker} {}", buffer.display_name()),
                            annotation: buffer
                                .path
                                .as_ref()
                                .map(|path| format!("#{} {}", buffer.id, path.display()))
                                .unwrap_or_else(|| format!("#{} scratch", buffer.id)),
                            action: CandidateAction::Buffer(idx),
                        }
                    })
                    .collect()
            }
            MinibufferMode::MarkPicker => app
                .editor
                .current()
                .mark_ring
                .iter()
                .rev()
                .copied()
                .map(|pos| {
                    let buffer = app.editor.current();
                    // Text after the mark may have been deleted since.
                    let pos = pos.min(buffer.text.len_chars());
                    let line_idx = buffer.text.char_to_line(pos);
                    let mut text = buffer.text.line(line_idx).to_string();
                    if text.ends_with('\n') {
                        text.pop();
                    }
                    if text.ends_with('\r') {
                        text.pop();
                    }
                    let preview = text.chars().take(160).collect::<String>();
                    Candidate {
                        label: format!("line {}: {}", line_idx + 1, preview),
                        annotation: format!("char {}", pos + 1),
                        action: CandidateAction::Mark(pos),
                    }
                })
                .collect(),
            MinibufferMode::GotoLine => unreachable!("consult-line ranks on its worker"),
            MinibufferMode::ThemePicker => app.theme_candidates(),
            MinibufferMode::FindFile => app.find_file_candidates(),
            MinibufferMode::Ripgrep => app.ripgrep_candidates(),
            MinibufferMode::AgendaCaptureCategory | MinibufferMode::AgendaEditCategory => {
                app.agenda_categories_candidates()
            }
            MinibufferMode::AgendaCapturePriority => app.agenda_priority_candidates(),
            MinibufferMode::OpenFile
            | MinibufferMode::ConfirmCreateFile
            | MinibufferMode::ConfirmCreateNote
            | MinibufferMode::ConfirmCreateAgenda
            | MinibufferMode::ConfirmGitOperation
            | MinibufferMode::ConfirmGitStageAll
            | MinibufferMode::ConfirmSaveConflict
            | MinibufferMode::ConfirmQuitSave
            | MinibufferMode::ConfirmQuitTerminal
            | MinibufferMode::ConfirmKillBufferSave
            | MinibufferMode::ConfirmKillTerminal
            | MinibufferMode::ConfirmForceCloseBuffers
            | MinibufferMode::DiredRename
            | MinibufferMode::DiredAdd
            | MinibufferMode::DiredFilter
            | MinibufferMode::ConfirmDiredDelete
            | MinibufferMode::ConfirmDiredArchive
            | MinibufferMode::ConfirmDiredExtract
            | MinibufferMode::LspStart
            | MinibufferMode::RegexMultiCursor
            | MinibufferMode::MoveToCharForward
            | MinibufferMode::MoveToCharBackward
            | MinibufferMode::GotoLineDirect
            | MinibufferMode::AgendaCaptureDescription
            | MinibufferMode::AgendaCaptureDueDate
            | MinibufferMode::AgendaEditDescription
            | MinibufferMode::AgendaEditDueDate
            | MinibufferMode::JumpCharTarget
            | MinibufferMode::JumpCharHint
            | MinibufferMode::NewNoteTitle
            | MinibufferMode::GitCommitMessage
            | MinibufferMode::GitStashMessage
            | MinibufferMode::GitBranchName
            | MinibufferMode::GitLogSearch
            | MinibufferMode::GitStashBranchName
            | MinibufferMode::GitHttpUsername
            | MinibufferMode::GitHttpPassword
            | MinibufferMode::QueryReplaceSearch
            | MinibufferMode::QueryReplaceReplace
            | MinibufferMode::QueryReplaceConfirm => Vec::new(),
            MinibufferMode::GitBranchCheckout => app
                .current_git_status_repo_root()
                .map(|repo_root| app.git_branch_checkout_candidates(&repo_root))
                .unwrap_or_default(),
        };

        if !input.is_empty() && !matches!(mode, MinibufferMode::Ripgrep) {
            let query = FuzzyQuery::new(&input);
            let mut scored = candidates
                .into_iter()
                .filter_map(|candidate| {
                    let label_score = query.score(&candidate.label);
                    let annotation_score = query.score(&candidate.annotation);
                    let score = match (label_score, annotation_score) {
                        (Some(a), Some(b)) => Some(a.min(b)),
                        (Some(a), None) => Some(a),
                        (None, Some(b)) => Some(b),
                        (None, None) => None,
                    }?;
                    Some((score, candidate))
                })
                .collect::<Vec<_>>();
            scored.sort_by(|(sa, ca), (sb, cb)| sa.cmp(sb).then_with(|| ca.label.cmp(&cb.label)));
            candidates = scored.into_iter().map(|(_, candidate)| candidate).collect();
        }

        candidates.truncate(MAX_CANDIDATES);
        app.minibuffer.candidates = candidates;
        app.clamp_minibuffer_selection(mode);
    }
}
