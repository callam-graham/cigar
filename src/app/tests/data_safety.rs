//! Regressions that would lose the user's work or credentials.

use super::core::{init_committed_repo, init_tracking_repo_pair, run_git};
use super::*;
use crate::app::git_status::{
    amend_head_commit_repo, askpass_response, commit_repo, discard_hunk, discard_path,
    http_remote_origin, pop_stash, revert_worktree_hunk, stage_hunk, stash_push_repo,
};
use crate::editor::{GitChangeKind, GitTarget};

fn press(app: &mut App, ch: char) {
    app.handle_key(key(Key::Char(ch), KeyModifiers::NONE));
}

fn save(app: &mut App) {
    app.handle_key(key(Key::Char('s'), KeyModifiers::CONTROL));
}

fn open_with_edit(path: &Path) -> App {
    let mut app = App::new().unwrap();
    app.open_path(path).unwrap();
    press(&mut app, 'X');
    app
}

#[test]
fn saving_over_an_external_change_asks_first() {
    let dir = unique_tmp_dir();
    let path = dir.join("note.txt");
    for (answer, expected_file, expected_buffer) in [
        ('y', "Xmine\n", "Xmine\n"),
        ('n', "theirs\n", "Xmine\n"),
        ('r', "theirs\n", "theirs\n"),
    ] {
        fs::write(&path, "mine\n").unwrap();
        let mut app = open_with_edit(&path);
        fs::write(&path, "theirs\n").unwrap();
        save(&mut app);
        assert_eq!(
            app.focus,
            Focus::Minibuffer(MinibufferMode::ConfirmSaveConflict)
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "theirs\n");

        press(&mut app, answer);
        assert_eq!(app.focus, Focus::Editor);
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            expected_file,
            "{answer}"
        );
        assert_eq!(app.editor.current().text, expected_buffer, "{answer}");
        assert_eq!(app.editor.current().dirty, answer == 'n');
        if answer == 'r' {
            app.editor.current_mut().undo();
            assert_eq!(app.editor.current().text, "Xmine\n");
        }
    }
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn repeated_saves_and_rewrites_of_the_same_contents_do_not_ask() {
    let dir = unique_tmp_dir();
    let path = dir.join("note.txt");
    fs::write(&path, "one\n").unwrap();
    let mut app = open_with_edit(&path);
    save(&mut app);
    press(&mut app, 'Y');
    fs::write(&path, "Xone\n").unwrap();
    save(&mut app);
    assert_eq!(app.focus, Focus::Editor);
    assert_eq!(fs::read_to_string(&path).unwrap(), "XYone\n");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn failed_save_is_reported_and_keeps_the_buffer_dirty() {
    let dir = unique_tmp_dir();
    let path = dir.join("sub").join("note.txt");
    fs::create_dir(dir.join("sub")).unwrap();
    fs::write(&path, "one\n").unwrap();
    let mut app = open_with_edit(&path);
    fs::remove_dir_all(dir.join("sub")).unwrap();
    save(&mut app);
    assert!(app.status.starts_with("Save failed"), "{}", app.status);
    assert!(app.editor.current().dirty);

    app.request_quit();
    press(&mut app, 'y');
    assert!(app.running, "an unsaved buffer must cancel the quit");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn git_operations_reload_clean_buffers_and_leave_edited_ones() {
    let dir = init_committed_repo();
    let tracked = dir.join("tracked.txt");
    let other = dir.join("other.txt");
    fs::write(&other, "other\n").unwrap();
    let mut app = open_with_edit(&other);
    app.open_path(&tracked).unwrap();
    fs::write(&tracked, "changed by git\n").unwrap();
    fs::write(&other, "also changed\n").unwrap();

    app.reload_unmodified_buffers();

    let text = |path: &Path| {
        let index = app.editor.find_buffer_by_path(path).unwrap();
        app.editor.buffers[index].text.to_string()
    };
    assert_eq!(text(&tracked), "changed by git\n");
    assert_eq!(text(&other), "Xother\n");
    let _ = fs::remove_dir_all(dir);
}

fn unstaged(path: &str) -> GitTarget {
    GitTarget::File {
        path: path.into(),
        source_path: None,
        staged: false,
        kind: GitChangeKind::Modified,
    }
}

/// Discarding used to fall back to one whole-file hunk above ~450 lines.
#[test]
fn discarding_one_hunk_of_a_long_file_keeps_the_others() {
    let dir = init_committed_repo();
    let path = dir.join("long.txt");
    let original = (0..3000).map(|n| format!("line {n}\n")).collect::<String>();
    fs::write(&path, &original).unwrap();
    run_git(&dir, &["add", "long.txt"]);
    run_git(&dir, &["commit", "-qm", "long"]);
    let late_edit = original.replace("line 2500\n", "late\n");
    let edited = late_edit.replace("line 10\n", "early\n");

    fs::write(&path, &edited).unwrap();
    discard_hunk(&dir, &unstaged("long.txt"), 0).unwrap();
    assert!(fs::read_to_string(&path).unwrap() == late_edit);

    fs::write(&path, &edited).unwrap();
    revert_worktree_hunk(&dir, &path, 10).unwrap();
    assert!(fs::read_to_string(&path).unwrap() == late_edit);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn hunk_operations_refuse_files_that_are_not_utf8() {
    let dir = init_committed_repo();
    let path = dir.join("tracked.txt");
    let bytes = b"caf\xe9\ntwo\n";
    fs::write(&path, bytes).unwrap();
    assert!(discard_hunk(&dir, &unstaged("tracked.txt"), 0).is_err());
    assert_eq!(fs::read(&path).unwrap(), bytes);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn popping_a_stash_restores_untracked_files_and_keeps_older_stashes() {
    let dir = init_committed_repo();
    let tracked = dir.join("tracked.txt");
    let untracked = dir.join("new.txt");
    fs::write(&tracked, "older\n").unwrap();
    run_git(&dir, &["stash", "-q"]);
    fs::write(&tracked, "newer\n").unwrap();
    fs::write(&untracked, "precious\n").unwrap();
    run_git(&dir, &["stash", "-q", "--include-untracked"]);
    assert!(!untracked.exists());

    pop_stash(&dir, 0).unwrap();
    assert_eq!(fs::read_to_string(&untracked).unwrap(), "precious\n");
    assert_eq!(fs::read_to_string(&tracked).unwrap(), "newer\n");

    fs::remove_file(&untracked).unwrap();
    run_git(&dir, &["checkout", "-q", "--", "tracked.txt"]);
    pop_stash(&dir, 0).unwrap();
    assert_eq!(fs::read_to_string(&tracked).unwrap(), "older\n");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn http_origin_follows_the_remote_git_will_use() {
    let (dir, remote) = init_tracking_repo_pair();
    let origin = |operation| http_remote_origin(&dir, operation).unwrap();
    assert_eq!(origin(GitRemoteOperation::Pull), None);

    run_git(
        &dir,
        &["remote", "set-url", "origin", "https://me@one.test/r.git"],
    );
    run_git(
        &dir,
        &["remote", "add", "fork", "http://two.test:8080/r.git"],
    );
    let one = Some("https://one.test".to_string());
    let two = Some("http://two.test:8080".to_string());
    assert_eq!(origin(GitRemoteOperation::Pull), one);
    assert_eq!(origin(GitRemoteOperation::Push), one);
    run_git(&dir, &["config", "remote.pushDefault", "fork"]);
    assert_eq!(origin(GitRemoteOperation::Pull), one);
    assert_eq!(origin(GitRemoteOperation::Push), two);
    let _ = fs::remove_dir_all(dir);
    let _ = fs::remove_dir_all(remote);
}

#[test]
fn credentials_are_only_given_to_the_server_they_were_typed_for() {
    let ask = |prompt: &str, origin: &str| askpass_response(prompt, origin, "me", "secret");
    let https = "https://git.test";
    assert_eq!(
        ask("Username for 'https://git.test': ", https).as_deref(),
        Some("me")
    );
    // The word "username" in the URL must not change which one is sent.
    assert_eq!(
        ask("Password for 'https://username@git.test': ", https).as_deref(),
        Some("secret")
    );
    assert_eq!(
        ask("Password for 'https://me@git.test': ", "http://git.test").as_deref(),
        Some("secret")
    );
    for prompt in [
        "Password for 'https://evil.test': ",
        "Password for 'https://git.test@evil.test': ",
        "Password for 'https://git.test.evil.test': ",
        "Password for 'http://me@git.test': ",
        "Password for 'https://me@git.test:8443': ",
        "Password: ",
        "",
    ] {
        assert_eq!(ask(prompt, https), None, "{prompt}");
    }
}

/// Draws the app and returns the screen, one string per row.
fn screen(app: &mut App, width: u16, height: u16) -> Vec<String> {
    let backend = ratatui::backend::TestBackend::new(width, height);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|frame| crate::ui::draw(frame, app)).unwrap();
    let buffer = terminal.backend().buffer();
    (0..height)
        .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect())
        .collect()
}

#[test]
fn overlays_fit_every_terminal_size() {
    let dir = init_committed_repo();
    let mut app = App::new().unwrap();
    app.editor.current_mut().path = Some(dir.join("main.txt"));
    app.editor
        .current_mut()
        .replace_text("one\ntwo\npri\n", false);
    app.editor.current_mut().set_cursor_line_col(2, 3);
    let item = CompletionItemData {
        label: "print".to_string(),
        detail: "fn".to_string(),
        edit: CompletionEdit {
            insert_text: "print".to_string(),
            start_line: 2,
            start_col: 0,
            end_line: 2,
            end_col: 3,
        },
    };
    app.completion_popup = Some(CompletionPopupState {
        items: vec![item; 8],
        selected: 0,
    });
    app.hover_overlay = Some(vec!["hover".to_string(); 20]);
    app.diagnostics_panel = true;

    // A git status buffer with a discard waiting for confirmation.
    fs::write(dir.join("tracked.txt"), "changed\n").unwrap();
    let mut confirming = App::new_with_initial_path(Some(dir.clone())).unwrap();
    confirming.handle_key(key(Key::F(6), KeyModifiers::NONE));
    press(&mut confirming, 'k');
    assert!(confirming.git_destructive_confirmation_lines().is_some());

    for width in (1..16).chain([30, 60, 100]) {
        for height in (1..14).chain([24]) {
            app.pending_input = PendingInput::None;
            screen(&mut app, width, height);
            app.pending_input = PendingInput::DiredGoto;
            screen(&mut app, width, height);
            app.pending_input = PendingInput::Leader;
            screen(&mut app, width, height);
            screen(&mut confirming, width, height);
        }
    }
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn stale_positions_past_the_end_of_a_shorter_buffer_are_harmless() {
    let mut app = App::new().unwrap();
    app.editor.current_mut().replace_text("one\ntwo\n", false);
    app.inline_lsp.diagnostics = vec![DiagnosticItem {
        line: 40,
        col: 3,
        severity: 1,
        message: "gone".to_string(),
    }];
    app.inline_lsp.inlay_hints = vec![crate::lsp::InlayHintItem {
        line: 41,
        col: 3,
        label: "gone".to_string(),
        padding_left: false,
        padding_right: false,
    }];
    let rows = screen(&mut app, 60, 60);
    assert!(!rows.iter().any(|row| row.contains("gone")));

    app.editor.current_mut().mark_ring = vec![500];
    app.focus = Focus::Minibuffer(MinibufferMode::MarkPicker);
    app.refresh_candidates(MinibufferMode::MarkPicker);
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    assert!(app.editor.current().cursor <= app.editor.current().text.len_chars());
    screen(&mut app, 60, 20);
}

#[test]
fn file_contents_cannot_send_control_sequences_to_the_terminal() {
    let dir = unique_tmp_dir();
    let hostile = "a\x1b]52;c;cHduZWQ=\x07b\u{9b}31mc\x7fd\n";
    for name in ["evil.txt", "evil.rs", "evil.diff"] {
        let path = dir.join(name);
        fs::write(&path, hostile).unwrap();
        let mut app = App::new().unwrap();
        app.open_path(&path).unwrap();
        app.status = "bad\x1b[2J".to_string();
        app.hover_overlay = Some(vec!["hover\x1b[31m".to_string()]);
        let rows = screen(&mut app, 100, 30);
        assert!(
            !rows.iter().any(|row| row.contains(char::is_control)),
            "{rows:?}"
        );
        // Each control character takes the one cell the cursor maths expects.
        assert!(
            rows[0..3]
                .iter()
                .any(|row| row.contains("a␛]52;c;cHduZWQ=␇b\u{fffd}31mc␡d"))
        );
        let column = crate::text_metrics::char_col_to_screen_col(app.editor.current(), 0, 100);
        assert_eq!(column, hostile.chars().count() - 1);
    }
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn status_messages_are_visible() {
    let mut app = App::new().unwrap();
    app.status = "Save failed: /tmp/x:\nNo space left on device".to_string();
    let rows = screen(&mut app, 80, 10);
    assert!(
        rows.iter()
            .any(|row| row.contains("Status: Save failed: /tmp/x: No space left on device")),
        "{rows:?}"
    );
    let narrow = screen(&mut app, 24, 10);
    assert!(
        narrow
            .iter()
            .any(|row| row.contains("Status: Save failed:"))
    );
    assert!(narrow.iter().any(|row| row.contains('…')));
}

#[test]
fn a_panic_is_contained_and_unsaved_text_is_recovered() {
    let dir = unique_tmp_dir();
    let path = dir.join("note.txt");
    fs::write(&path, "one\n").unwrap();
    let mut app = open_with_edit(&path);

    let report = app.recover_unsaved_buffers(&dir.join("recovered"));
    assert_eq!(report.len(), 1, "{report:?}");
    let copies = fs::read_dir(dir.join("recovered"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();
    assert_eq!(copies.len(), 1);
    assert!(report[0].contains(copies[0].to_str().unwrap()));
    assert_eq!(fs::read_to_string(&copies[0]).unwrap(), "Xone\n");
    assert_eq!(fs::read_to_string(&path).unwrap(), "one\n");

    save(&mut app);
    assert!(
        app.recover_unsaved_buffers(&dir.join("recovered"))
            .is_empty()
    );
    let _ = fs::remove_dir_all(dir);
}

fn git_output(dir: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// Every way of undoing a change used to write through a symlink that had
/// replaced the tracked file, or one of its parent directories.
#[cfg(unix)]
#[test]
fn undoing_changes_never_writes_through_a_symlink() {
    use std::os::unix::fs::symlink;
    let dir = init_committed_repo();
    let outside = unique_tmp_dir();
    let precious = outside.join("file.txt");
    let tracked = dir.join("tracked.txt");
    fs::create_dir(dir.join("sub")).unwrap();
    fs::write(dir.join("sub").join("file.txt"), "inner\n").unwrap();
    run_git(&dir, &["add", "."]);
    run_git(&dir, &["commit", "-qm", "sub"]);

    type Undo = fn(&Path);
    let undo: [Undo; 2] = [
        |dir| {
            assert!(discard_hunk(dir, &unstaged("tracked.txt"), 0).is_err());
            assert!(discard_hunk(dir, &unstaged("sub/file.txt"), 0).is_err());
            assert!(stage_hunk(dir, &unstaged("tracked.txt"), 0).is_err());
            discard_path(dir, Path::new("tracked.txt")).unwrap();
            discard_path(dir, Path::new("sub/file.txt")).unwrap();
        },
        |dir| {
            // Git will not stash a path behind a symlink, and changes nothing.
            assert!(stash_push_repo(dir, Some("links")).is_err());
            assert!(dir.join("sub").is_symlink());
            discard_path(dir, Path::new("sub/file.txt")).unwrap();
            stash_push_repo(dir, Some("links")).unwrap();
        },
    ];
    for undo in undo {
        fs::write(&precious, "precious\n").unwrap();
        fs::remove_file(&tracked).unwrap();
        symlink(&precious, &tracked).unwrap();
        fs::remove_dir_all(dir.join("sub")).unwrap();
        symlink(&outside, dir.join("sub")).unwrap();

        undo(&dir);

        assert_eq!(fs::read_to_string(&precious).unwrap(), "precious\n");
        assert!(!tracked.is_symlink());
        assert_eq!(fs::read_to_string(&tracked).unwrap(), "one\n");
        assert!(!dir.join("sub").is_symlink());
        assert_eq!(
            fs::read_to_string(dir.join("sub").join("file.txt")).unwrap(),
            "inner\n"
        );
    }
    let _ = fs::remove_dir_all(dir);
    let _ = fs::remove_dir_all(outside);
}

#[cfg(unix)]
#[test]
fn discarding_an_untracked_symlink_keeps_its_target() {
    let dir = init_committed_repo();
    let outside = unique_tmp_dir();
    fs::write(outside.join("keep.txt"), "keep\n").unwrap();
    std::os::unix::fs::symlink(&outside, dir.join("link")).unwrap();
    discard_path(&dir, Path::new("link")).unwrap();
    assert!(!dir.join("link").is_symlink());
    assert!(outside.join("keep.txt").exists());
    let _ = fs::remove_dir_all(dir);
    let _ = fs::remove_dir_all(outside);
}

#[test]
fn discard_keeps_what_was_staged() {
    let dir = init_committed_repo();
    let tracked = dir.join("tracked.txt");
    // Brackets must not be read as a pattern that also matches `new1.txt`.
    let added = dir.join("new[1].txt");
    fs::write(&tracked, "staged\n").unwrap();
    fs::write(&added, "staged\n").unwrap();
    run_git(&dir, &["add", "."]);
    fs::write(&tracked, "unstaged\n").unwrap();
    fs::write(&added, "unstaged\n").unwrap();
    fs::write(dir.join("new1.txt"), "untracked\n").unwrap();

    discard_path(&dir, Path::new("tracked.txt")).unwrap();
    discard_path(&dir, Path::new("new[1].txt")).unwrap();
    assert_eq!(fs::read_to_string(&tracked).unwrap(), "staged\n");
    assert_eq!(fs::read_to_string(&added).unwrap(), "staged\n");
    assert!(dir.join("new1.txt").exists());
    discard_path(&dir, Path::new("new1.txt")).unwrap();
    assert!(!dir.join("new1.txt").exists());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn discarding_refuses_to_delete_a_nested_repository() {
    let dir = init_committed_repo();
    let nested = dir.join("vendor").join("nested");
    fs::create_dir_all(&nested).unwrap();
    run_git(&nested, &["init", "-q"]);
    fs::write(nested.join("work.txt"), "work\n").unwrap();
    for path in ["vendor", "vendor/nested"] {
        let err = discard_path(&dir, Path::new(path)).unwrap_err();
        assert!(err.to_string().contains("another Git repository"), "{err}");
    }
    assert!(nested.join("work.txt").exists());
    assert!(nested.join(".git").exists());
    let _ = fs::remove_dir_all(dir);
}

/// Leaves a repo in a conflicted merge of `topic`, with `ours` kept on disk.
fn init_conflicted_merge() -> PathBuf {
    let dir = init_committed_repo();
    let tracked = dir.join("tracked.txt");
    run_git(&dir, &["checkout", "-qb", "topic"]);
    fs::write(&tracked, "theirs\n").unwrap();
    run_git(&dir, &["commit", "-qam", "theirs"]);
    run_git(&dir, &["checkout", "-q", "-"]);
    fs::write(&tracked, "ours\n").unwrap();
    run_git(&dir, &["commit", "-qam", "ours"]);
    git_output(&dir, &["merge", "topic"]);
    assert!(dir.join(".git").join("MERGE_HEAD").exists());
    dir
}

#[test]
fn committing_a_resolved_merge_keeps_both_parents() {
    // The second resolution keeps our side, so the commit changes no files.
    for resolution in ["both\n", "ours\n"] {
        let dir = init_conflicted_merge();
        assert!(commit_repo(&dir, "too early").is_err());

        fs::write(dir.join("tracked.txt"), resolution).unwrap();
        run_git(&dir, &["add", "tracked.txt"]);
        let id = commit_repo(&dir, "Merge topic\n\n# kept").unwrap();

        assert_eq!(git_output(&dir, &["rev-parse", "HEAD"]), id.to_string());
        let parents = git_output(&dir, &["log", "-1", "--format=%P"]);
        assert_eq!(parents.split(' ').count(), 2, "{parents}");
        assert_eq!(
            git_output(&dir, &["log", "-1", "--format=%B"]),
            "Merge topic\n\n# kept"
        );
        assert!(!dir.join(".git").join("MERGE_HEAD").exists());
        assert!(commit_repo(&dir, "nothing").is_err());
        let _ = fs::remove_dir_all(dir);
    }
}

#[test]
fn discarding_a_conflicted_file_returns_to_our_version() {
    let dir = init_conflicted_merge();
    discard_path(&dir, Path::new("tracked.txt")).unwrap();
    assert_eq!(
        fs::read_to_string(dir.join("tracked.txt")).unwrap(),
        "ours\n"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn amending_keeps_the_original_author() {
    let dir = init_committed_repo();
    let author = "--author=Someone Else <else@example.com>";
    run_git(&dir, &["commit", "-q", "--amend", "--no-edit", author]);
    assert!(amend_head_commit_repo(&dir, "initial").is_err());
    amend_head_commit_repo(&dir, "renamed").unwrap();
    assert_eq!(
        git_output(&dir, &["log", "-1", "--format=%an %s"]),
        "Someone Else renamed"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn directories_cannot_be_moved_or_copied_into_themselves() {
    use crate::app::dired::{FileSystem, RealFileSystem};
    let dir = unique_tmp_dir();
    let source = dir.join("source");
    fs::create_dir_all(source.join("child")).unwrap();
    fs::write(source.join("file.txt"), "text\n").unwrap();
    let mut targets = vec![
        source.join("source"),
        source.join("child").join("source"),
        source.join("missing").join("source"),
    ];
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&source, dir.join("alias")).unwrap();
        targets.push(dir.join("alias").join("source"));
    }
    for target in targets {
        assert!(RealFileSystem.move_path(&source, &target).is_err());
        assert!(
            RealFileSystem
                .copy_path_recursive(&source, &target)
                .is_err()
        );
        assert_eq!(fs::read_dir(&source).unwrap().count(), 2, "{target:?}");
        assert_eq!(fs::read_dir(source.join("child")).unwrap().count(), 0);
    }
    // A name that merely starts the same is a different directory.
    let sibling = dir.join("source2").join("source");
    RealFileSystem
        .copy_path_recursive(&source, &sibling)
        .unwrap();
    assert!(sibling.join("file.txt").exists());
    RealFileSystem
        .move_path(&source, &dir.join("moved"))
        .unwrap();
    assert!(dir.join("moved").join("child").exists());
    assert!(!source.exists());
    let _ = fs::remove_dir_all(dir);
}
