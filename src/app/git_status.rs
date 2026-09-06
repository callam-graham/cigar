use anyhow::{Result, anyhow};
use gix::bstr::{BString, ByteSlice};
use gix::refs::transaction::{Change, LogChange, PreviousValue, RefEdit, RefLog};
use gix::refs::{FullName, Target};
use gix::status::Item;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use super::App;
use crate::editor::{Buffer, GitChangeKind, GitStatusRow, GitTarget, MajorMode};

#[derive(Clone, Debug)]
struct StashEntry {
    index: usize,
    name: String,
    stash_oid: gix::hash::ObjectId,
    previous_oid: gix::hash::ObjectId,
}

#[derive(Clone, Debug)]
struct CommitEntry {
    id: gix::hash::ObjectId,
    short_id: String,
    summary: String,
}

#[derive(Clone, Debug)]
pub(crate) struct BranchEntry {
    pub name: String,
    pub current: bool,
}

#[derive(Clone, Debug)]
struct BranchTrackingSummary {
    display: String,
}

#[derive(Clone, Debug)]
pub(crate) struct GitStatusSnapshot {
    pub repo_root: PathBuf,
    pub branch: Option<String>,
    pub rows: Vec<GitStatusRow>,
}

const DEFERRED_SECTIONS: [&str; 5] = [
    "Stashes",
    "Recent Commits",
    "HEAD Reflog",
    "Recent Branches",
    "Branches",
];

const LOG_SEARCH_LIMIT: usize = 100;

pub(crate) fn status_snapshot(path: &Path) -> Result<GitStatusSnapshot> {
    status_snapshot_with_sections(path, &HashSet::new())
}

pub(crate) fn status_snapshot_with_sections(
    path: &Path,
    expanded_sections: &HashSet<String>,
) -> Result<GitStatusSnapshot> {
    let repo = gix::discover(path)?;
    let repo_root = repo
        .workdir()
        .map(Path::to_path_buf)
        .ok_or_else(|| anyhow!("Bare repositories are not supported"))?;
    let branch = repo.head_name()?.map(|name| name.shorten().to_string());
    let head_display = match (repo.head_name()?, repo.head_id().ok()) {
        (Some(name), Some(_)) => name.shorten().to_string(),
        (Some(name), None) => format!("(unborn: {})", name.shorten()),
        (None, Some(id)) => format!("(detached at {})", id.shorten_or_id()),
        (None, None) => "(unborn HEAD)".to_string(),
    };
    let (staged, unstaged, untracked) = worktree_status_rows(&repo)?;
    let tracking = current_branch_tracking_summary(&repo);

    let mut rows = vec![
        GitStatusRow::Header(format!("Repository: {}", repo_root.display())),
        GitStatusRow::Header(format!("Branch: {head_display}")),
    ];
    match tracking {
        Ok(Some(tracking)) => rows.push(GitStatusRow::Header(format!(
            "Upstream: {}",
            tracking.display
        ))),
        Ok(None) => {}
        Err(err) => rows.push(GitStatusRow::Error(format!("Upstream unavailable: {err}"))),
    }
    append_section(&mut rows, "Staged", staged);
    append_section(&mut rows, "Unstaged", unstaged);
    append_section(&mut rows, "Untracked", untracked);
    for title in DEFERRED_SECTIONS {
        if expanded_sections.contains(title) {
            let section_rows = deferred_section_rows(&repo_root, title)
                .unwrap_or_else(|err| vec![GitStatusRow::Error(err.to_string())]);
            append_section(&mut rows, title, section_rows);
        } else {
            append_deferred_section(&mut rows, title);
        }
    }

    Ok(GitStatusSnapshot {
        repo_root,
        branch,
        rows,
    })
}

pub(crate) fn deferred_section_rows(repo_root: &Path, title: &str) -> Result<Vec<GitStatusRow>> {
    let repo = gix::discover(repo_root)?;
    let mut rows = Vec::new();
    match title {
        "Stashes" => append_rows_or_error(&mut rows, list_stashes(&repo), |entry| {
            GitStatusRow::Stash {
                index: entry.index,
                object_id: entry.stash_oid.to_string(),
                name: entry.name,
            }
        }),
        "Recent Commits" => {
            append_rows_or_error(&mut rows, list_recent_commits(&repo, 5), |entry| {
                GitStatusRow::Commit {
                    id: entry.short_id,
                    object_id: entry.id.to_string(),
                    summary: entry.summary,
                }
            })
        }
        "HEAD Reflog" => {
            append_rows_or_error(&mut rows, list_head_reflog_commits(&repo, 8), |entry| {
                GitStatusRow::Commit {
                    id: entry.short_id,
                    object_id: entry.id.to_string(),
                    summary: entry.summary,
                }
            })
        }
        "Branches" => append_rows_or_error(&mut rows, list_local_branches(&repo), |entry| {
            GitStatusRow::Branch {
                name: entry.name,
                current: entry.current,
            }
        }),
        "Recent Branches" => {
            let local = list_local_branches(&repo);
            let recent = local
                .as_ref()
                .map(|entries| list_recent_branches(&repo, entries, 5))
                .unwrap_or_else(|err| Err(anyhow!(err.to_string())));
            append_rows_or_error(&mut rows, recent, |entry| GitStatusRow::Branch {
                name: entry.name,
                current: entry.current,
            });
        }
        _ => return Err(anyhow!("Unknown deferred git section: {title}")),
    }
    Ok(rows)
}

pub(crate) fn search_log(repo_root: &Path, query: &str) -> Result<Vec<GitStatusRow>> {
    let mut command = Command::new("git");
    command
        .args([
            "log",
            "--all",
            "--regexp-ignore-case",
            "--fixed-strings",
            &format!("--max-count={LOG_SEARCH_LIMIT}"),
            "--format=%H%x00%h%x00%s",
        ])
        .current_dir(repo_root);
    if !query.is_empty() {
        command.arg(format!("--grep={query}"));
    }
    let output = command.output()?;
    if !output.status.success() {
        return Err(anyhow!(
            "{}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let mut rows = Vec::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let mut fields = line.splitn(3, '\0');
        let (Some(object_id), Some(id), Some(summary)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        rows.push(GitStatusRow::Commit {
            id: id.to_string(),
            object_id: object_id.to_string(),
            summary: summary.to_string(),
        });
    }
    Ok(rows)
}

pub(crate) fn drop_stash(repo_root: &Path, index: usize) -> Result<()> {
    run_git_cli(
        repo_root,
        &["stash", "drop", &format!("stash@{{{index}}}")],
        format!("Dropped stash@{{{index}}}"),
    )?;
    Ok(())
}

pub(crate) fn branch_from_stash(repo_root: &Path, index: usize, name: &str) -> Result<()> {
    run_git_cli(
        repo_root,
        &["stash", "branch", name, &format!("stash@{{{index}}}")],
        format!("Created {name} from stash@{{{index}}}"),
    )?;
    Ok(())
}

pub(crate) fn is_deferred_placeholder(rows: &[GitStatusRow], title: &str) -> bool {
    rows.windows(2).any(|pair| {
        matches!(
            pair,
            [GitStatusRow::Section { title: found, .. }, GitStatusRow::Message(message)]
                if found == title && message == "(not loaded)"
        )
    })
}

pub(crate) fn replace_section_rows(
    rows: &mut Vec<GitStatusRow>,
    title: &str,
    section_rows: Vec<GitStatusRow>,
) {
    let Some(start) = rows.iter().position(
        |row| matches!(row, GitStatusRow::Section { title: found, .. } if found == title),
    ) else {
        return;
    };
    let end = rows[start + 1..]
        .iter()
        .position(|row| matches!(row, GitStatusRow::Section { .. } | GitStatusRow::Header(_)))
        .map(|offset| start + 1 + offset)
        .unwrap_or(rows.len());
    rows.drain(start..end);
    let mut replacement = Vec::new();
    append_section(&mut replacement, title, section_rows);
    rows.splice(start..start, replacement);
}

pub(crate) fn upsert_log_search_rows(
    rows: &mut Vec<GitStatusRow>,
    section_rows: Vec<GitStatusRow>,
) {
    const TITLE: &str = "Log Search";
    if rows
        .iter()
        .any(|row| matches!(row, GitStatusRow::Section { title, .. } if title == TITLE))
    {
        replace_section_rows(rows, TITLE, section_rows);
    } else {
        append_section(rows, TITLE, section_rows);
    }
}

fn worktree_status_rows(
    repo: &gix::Repository,
) -> Result<(Vec<GitStatusRow>, Vec<GitStatusRow>, Vec<GitStatusRow>)> {
    let mut staged = Vec::new();
    let mut unstaged = Vec::new();
    let mut untracked = Vec::new();
    let iter = repo
        .status(gix::progress::Discard)?
        .untracked_files(gix::status::UntrackedFiles::Files)
        .index_worktree_rewrites(Some(Default::default()))
        .into_iter(Vec::<BString>::new())?;

    for item in iter {
        let item = item?;
        match item {
            Item::TreeIndex(change) => staged.push(tree_index_status_row(change)),
            Item::IndexWorktree(change) => {
                let Some(row) = index_worktree_status_row(change) else {
                    continue;
                };
                if matches!(
                    row,
                    GitStatusRow::File {
                        kind: GitChangeKind::Untracked,
                        ..
                    }
                ) {
                    untracked.push(row);
                } else {
                    unstaged.push(row);
                }
            }
        }
    }

    Ok((staged, unstaged, untracked))
}

fn append_rows_or_error<T>(
    rows: &mut Vec<GitStatusRow>,
    result: Result<Vec<T>>,
    map: impl Fn(T) -> GitStatusRow,
) {
    match result {
        Ok(entries) => rows.extend(entries.into_iter().map(map)),
        Err(err) => rows.push(GitStatusRow::Error(err.to_string())),
    }
}

pub(crate) fn visible_rows<'a>(
    rows: &'a [GitStatusRow],
    collapsed_sections: &HashSet<String>,
) -> Vec<&'a GitStatusRow> {
    let mut visible = Vec::new();
    let mut section_collapsed = false;
    for row in rows {
        match row {
            GitStatusRow::Section { title, .. } => {
                section_collapsed = collapsed_sections.contains(title);
                visible.push(row);
            }
            GitStatusRow::Header(_) => {
                section_collapsed = false;
                visible.push(row);
            }
            _ if !section_collapsed => visible.push(row),
            _ => {}
        }
    }
    visible
}

pub(crate) fn visible_row_indices(
    rows: &[GitStatusRow],
    collapsed_sections: &HashSet<String>,
) -> Vec<usize> {
    let mut section_collapsed = false;
    rows.iter()
        .enumerate()
        .filter_map(|(idx, row)| match row {
            GitStatusRow::Section { title, .. } => {
                section_collapsed = collapsed_sections.contains(title);
                Some(idx)
            }
            GitStatusRow::Header(_) => {
                section_collapsed = false;
                Some(idx)
            }
            _ if !section_collapsed => Some(idx),
            _ => None,
        })
        .collect()
}

pub(crate) fn render_rows(rows: &[GitStatusRow], collapsed_sections: &HashSet<String>) -> String {
    visible_rows(rows, collapsed_sections)
        .into_iter()
        .map(|row| match row {
            GitStatusRow::Header(text) => text.clone(),
            GitStatusRow::Section { title, count } => {
                let marker = if collapsed_sections.contains(title) {
                    "[+]"
                } else {
                    "[-]"
                };
                format!("{marker} {title} ({count})")
            }
            GitStatusRow::File {
                path,
                source_path,
                kind,
                staged,
            } => {
                let prefix = if *staged { "  S" } else { "  W" };
                format!(
                    "{prefix} {} {}",
                    kind_label(*kind),
                    display_change_path(path, source_path.as_deref())
                )
            }
            GitStatusRow::Stash { index, name, .. } => format!("  stash@{{{index}}} {name}"),
            GitStatusRow::Commit { id, summary, .. } => format!("  {id} {summary}"),
            GitStatusRow::Branch { name, current } => {
                let marker = if *current { "*" } else { " " };
                format!("  {marker} {name}")
            }
            GitStatusRow::Message(text) => format!("  {text}"),
            GitStatusRow::Error(text) => format!("  Error: {text}"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn open_status_buffer(app: &mut App, snapshot: GitStatusSnapshot, activate: bool) {
    if let Some((idx, buffer)) = app
        .editor
        .buffers
        .iter_mut()
        .enumerate()
        .find(|(_, buffer)| match &buffer.major_mode {
            MajorMode::GitStatus(state) => state.repo_root == snapshot.repo_root,
            _ => false,
        })
    {
        let selected_target = match &buffer.major_mode {
            MajorMode::GitStatus(state) => visible_rows(&state.rows, &state.collapsed_sections)
                .into_iter()
                .nth(buffer.line_col().0)
                .and_then(target_for_row),
            _ => None,
        };
        let collapsed_sections = match &buffer.major_mode {
            MajorMode::GitStatus(state) => state.collapsed_sections.clone(),
            _ => HashSet::new(),
        };
        let text = render_rows(&snapshot.rows, &collapsed_sections);
        let initial_line = selected_target
            .as_ref()
            .and_then(|target| visible_row_for_target(&snapshot.rows, &collapsed_sections, target))
            .unwrap_or_else(|| first_actionable_row(&snapshot.rows, &collapsed_sections));
        buffer.name = format!("*git-status:{}*", snapshot.repo_root.display());
        buffer.path = Some(snapshot.repo_root.clone());
        let visible_row_indices = visible_row_indices(&snapshot.rows, &collapsed_sections);
        buffer.major_mode = MajorMode::GitStatus(crate::editor::GitStatusState {
            repo_root: snapshot.repo_root.clone(),
            branch: snapshot.branch.clone(),
            rows: snapshot.rows.clone(),
            collapsed_sections,
            visible_row_indices,
        });
        buffer.replace_text(&text, false);
        buffer.set_cursor_line_col(initial_line, 0);
        if activate {
            app.switch_current_buffer(idx, true);
            app.center_cursor_in_view();
        }
        return;
    }

    let collapsed_sections = deferred_placeholder_titles(&snapshot.rows);
    let text = render_rows(&snapshot.rows, &collapsed_sections);
    let initial_line = first_actionable_row(&snapshot.rows, &collapsed_sections);
    let id = app.editor.alloc_id();
    let buffer = Buffer::git_status(
        id,
        snapshot.repo_root,
        snapshot.branch,
        snapshot.rows,
        collapsed_sections,
        text,
    );
    app.editor.buffers.push(buffer);
    let idx = app.editor.buffers.len().saturating_sub(1);
    app.switch_current_buffer(idx, true);
    app.editor
        .current_mut()
        .set_cursor_line_col(initial_line, 0);
    app.center_cursor_in_view();
}

fn deferred_placeholder_titles(rows: &[GitStatusRow]) -> HashSet<String> {
    DEFERRED_SECTIONS
        .into_iter()
        .filter(|title| is_deferred_placeholder(rows, title))
        .map(str::to_string)
        .collect()
}

fn visible_row_for_target(
    rows: &[GitStatusRow],
    collapsed_sections: &HashSet<String>,
    target: &GitTarget,
) -> Option<usize> {
    visible_rows(rows, collapsed_sections)
        .into_iter()
        .position(|row| {
            target_for_row(row)
                .as_ref()
                .is_some_and(|candidate| same_git_identity(candidate, target))
        })
}

fn same_git_identity(left: &GitTarget, right: &GitTarget) -> bool {
    match (left, right) {
        (GitTarget::Section { title: left }, GitTarget::Section { title: right }) => left == right,
        (GitTarget::File { path: left, .. }, GitTarget::File { path: right, .. }) => left == right,
        (
            GitTarget::Stash {
                object_id: left, ..
            },
            GitTarget::Stash {
                object_id: right, ..
            },
        ) => left == right,
        (
            GitTarget::Commit {
                object_id: left, ..
            },
            GitTarget::Commit {
                object_id: right, ..
            },
        ) => left == right,
        (GitTarget::Branch { name: left, .. }, GitTarget::Branch { name: right, .. }) => {
            left == right
        }
        _ => false,
    }
}

pub(crate) fn current_row(app: &App) -> Option<&GitStatusRow> {
    let row = app.editor.current().line_col().0;
    match &app.editor.current().major_mode {
        MajorMode::GitStatus(state) => visible_rows(&state.rows, &state.collapsed_sections)
            .into_iter()
            .nth(row),
        _ => None,
    }
}

pub(crate) fn target_for_row(row: &GitStatusRow) -> Option<GitTarget> {
    match row {
        GitStatusRow::Section { title, .. } => Some(GitTarget::Section {
            title: title.clone(),
        }),
        GitStatusRow::File {
            path,
            source_path,
            kind,
            staged,
        } => Some(GitTarget::File {
            path: path.clone(),
            source_path: source_path.clone(),
            kind: *kind,
            staged: *staged,
        }),
        GitStatusRow::Stash {
            index, object_id, ..
        } => Some(GitTarget::Stash {
            index: *index,
            object_id: object_id.clone(),
        }),
        GitStatusRow::Commit { id, object_id, .. } => Some(GitTarget::Commit {
            id: id.clone(),
            object_id: object_id.clone(),
        }),
        GitStatusRow::Branch { name, current } => Some(GitTarget::Branch {
            name: name.clone(),
            current: *current,
        }),
        GitStatusRow::Header(_) | GitStatusRow::Message(_) | GitStatusRow::Error(_) => None,
    }
}

pub(crate) fn stage_path(repo_root: &Path, rel_path: &Path) -> Result<()> {
    let repo = gix::discover(repo_root)?;
    let (mut pipeline, index) = repo.filter_pipeline(None)?;
    let mut index = index.into_owned();
    let rel_bstr = repo_relative_bstring(rel_path);
    let full_path = repo_root.join(rel_path);

    match pipeline.worktree_file_to_object(rel_bstr.as_ref(), &index)? {
        Some((id, kind, _)) => {
            let stat = gix::index::entry::Stat::from_fs(
                &gix::index::fs::Metadata::from_path_no_follow(&full_path)?,
            )?;
            replace_index_entry(
                &mut index,
                rel_bstr.as_ref(),
                stat,
                id,
                gix::index::entry::Mode::from(kind),
            );
        }
        None => {
            remove_index_entry(&mut index, rel_bstr.as_ref());
        }
    }

    clear_index_extensions(&mut index);
    index.write(Default::default())?;
    Ok(())
}

pub(crate) fn stage_all_unstaged_paths(repo_root: &Path) -> Result<usize> {
    let repo = gix::discover(repo_root)?;
    let (_, unstaged, untracked) = worktree_status_rows(&repo)?;
    let paths = unstaged
        .into_iter()
        .chain(untracked)
        .filter_map(|row| match row {
            GitStatusRow::File { path, staged, .. } if !staged => Some(path),
            _ => None,
        })
        .collect::<BTreeSet<_>>();
    if paths.is_empty() {
        return Err(anyhow!("No unstaged changes to stage"));
    }
    let count = paths.len();
    for path in paths {
        stage_path(repo_root, &path)?;
    }
    Ok(count)
}

pub(crate) fn list_local_branch_candidates(repo_root: &Path) -> Result<Vec<BranchEntry>> {
    let repo = gix::discover(repo_root)?;
    list_local_branches(&repo)
}

pub(crate) fn unstage_path(repo_root: &Path, rel_path: &Path) -> Result<()> {
    let repo = gix::discover(repo_root)?;
    let shared_index = repo.index_or_empty()?;
    let mut index = gix::index::File::clone(&*shared_index);
    let rel_bstr = repo_relative_bstring(rel_path);

    if let Some(head_entry) = head_entry_for_path(&repo, rel_path)? {
        replace_index_entry(
            &mut index,
            rel_bstr.as_ref(),
            gix::index::entry::Stat::default(),
            head_entry.object_id(),
            gix::index::entry::Mode::from(head_entry.mode().kind()),
        );
    } else {
        remove_index_entry(&mut index, rel_bstr.as_ref());
    }

    clear_index_extensions(&mut index);
    index.write(Default::default())?;
    Ok(())
}

pub(crate) fn discard_path(repo_root: &Path, rel_path: &Path) -> Result<()> {
    let repo = gix::discover(repo_root)?;
    if let Some(head_entry) = head_entry_for_path(&repo, rel_path)? {
        restore_head_entry_to_worktree(&repo, rel_path, &head_entry)?;
    } else {
        let full_path = repo_root.join(rel_path);
        remove_worktree_path(&full_path)?;
    }

    Ok(())
}

pub(crate) fn commit_repo(repo_root: &Path, message: &str) -> Result<gix::hash::ObjectId> {
    let repo = gix::discover(repo_root)?;
    let index = repo.index_or_empty()?;
    let tree_id = write_tree_from_index(&repo, &index)?;
    let head_tree_id = repo.head_tree_id_or_empty()?.detach();
    if tree_id == head_tree_id {
        return Err(anyhow!("No staged changes to commit"));
    }

    let parents = repo
        .head_id()
        .map(|id| vec![id.detach()])
        .unwrap_or_default();
    let commit_id = repo.commit("HEAD", message, tree_id, parents)?.detach();
    Ok(commit_id)
}

pub(crate) fn amend_head_commit_repo(
    repo_root: &Path,
    message: &str,
) -> Result<gix::hash::ObjectId> {
    let repo = gix::discover(repo_root)?;
    let head_commit = repo
        .head_commit()
        .map_err(|_| anyhow!("Amend requires an existing HEAD commit"))?;
    let head_tree_id = head_commit.tree_id()?.detach();
    let head_summary = head_commit
        .message()?
        .summary()
        .to_str_lossy()
        .trim()
        .to_string();
    let index = repo.index_or_empty()?;
    let tree_id = write_tree_from_index(&repo, &index)?;
    if tree_id == head_tree_id && message.trim() == head_summary {
        return Err(anyhow!("No staged changes or message change to amend"));
    }

    let parents = head_commit
        .parent_ids()
        .map(|id| id.detach())
        .collect::<Vec<_>>();
    let commit = repo.new_commit(message, tree_id, parents)?;
    let commit_id = commit.id;
    let head_ref: FullName = match repo.head_name()? {
        Some(name) => name,
        None => "HEAD".try_into()?,
    };
    repo.edit_reference(RefEdit {
        change: Change::Update {
            log: LogChange {
                mode: RefLog::AndReference,
                force_create_reflog: false,
                message: format!("commit (amend): {}", message.trim()).into(),
            },
            expected: PreviousValue::MustExistAndMatch(Target::Object(head_commit.id)),
            new: Target::Object(commit_id),
        },
        name: head_ref,
        deref: false,
    })?;
    Ok(commit_id)
}

pub(crate) fn head_commit_message(repo_root: &Path) -> Result<String> {
    let repo = gix::discover(repo_root)?;
    let head_commit = repo
        .head_commit()
        .map_err(|_| anyhow!("No HEAD commit available"))?;
    Ok(head_commit
        .message_raw()?
        .to_str_lossy()
        .trim_end()
        .to_string())
}

pub(crate) fn head_commit_short_id(repo_root: &Path) -> Result<String> {
    let repo = gix::discover(repo_root)?;
    let head_commit = repo
        .head_commit()
        .map_err(|_| anyhow!("No HEAD commit available"))?;
    Ok(head_commit.short_id()?.to_string())
}

pub(crate) fn create_branch_and_checkout_repo(repo_root: &Path, name: &str) -> Result<()> {
    let repo = gix::discover(repo_root)?;
    let name = name.trim();
    if name.is_empty() {
        return Err(anyhow!("Expected branch name"));
    }
    let full_name: FullName = format!("refs/heads/{name}").try_into()?;
    let head_id = repo
        .head_id()
        .map(|id| id.detach())
        .map_err(|_| anyhow!("Branch creation requires an existing HEAD commit"))?;
    repo.reference(
        full_name.clone(),
        head_id,
        PreviousValue::MustNotExist,
        format!("branch: Created from HEAD {name}"),
    )?;
    checkout_branch_ref(&repo, &full_name, name)
}

pub(crate) fn checkout_branch_repo(repo_root: &Path, name: &str) -> Result<()> {
    let repo = gix::discover(repo_root)?;
    let name = name.trim();
    if name.is_empty() {
        return Err(anyhow!("Expected branch name"));
    }
    let full_name: FullName = format!("refs/heads/{name}").try_into()?;
    checkout_branch_ref(&repo, &full_name, name)
}

pub(crate) fn checkout_previous_branch_repo(repo_root: &Path) -> Result<String> {
    let repo = gix::discover(repo_root)?;
    let head = repo.head()?;
    let branches = head.prior_checked_out_branches()?.unwrap_or_default();
    let current = repo.head_name()?.map(|name| name.shorten().to_string());
    let name = branches
        .into_iter()
        .rev()
        .filter_map(|(name, _)| name.to_str().ok().map(ToString::to_string))
        .find(|name| current.as_deref() != Some(name.as_str()))
        .ok_or_else(|| anyhow!("No previous branch recorded in HEAD reflog"))?;
    checkout_branch_repo(repo_root, &name)?;
    Ok(name)
}

pub(crate) fn delete_branch_repo(repo_root: &Path, name: &str) -> Result<()> {
    let repo = gix::discover(repo_root)?;
    let name = name.trim();
    if name.is_empty() {
        return Err(anyhow!("Expected branch name"));
    }
    let current = repo.head_name()?.map(|head| head.shorten().to_string());
    if current.as_deref() == Some(name) {
        return Err(anyhow!("Cannot delete the currently checked out branch"));
    }
    let full_name = format!("refs/heads/{name}");
    repo.find_reference(full_name.as_str())?.delete()?;
    Ok(())
}

pub(crate) fn merge_branch_repo(repo_root: &Path, name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(anyhow!("Expected branch name"));
    }
    run_git_cli(
        repo_root,
        &["merge", "--no-edit", name],
        format!("Merged {name} into current branch"),
    )
}

pub(crate) fn push_current_branch_repo(repo_root: &Path) -> Result<String> {
    run_git_cli(repo_root, &["push"], "Pushed current branch".to_string())
}

pub(crate) fn push_current_branch_with_http_auth(
    repo_root: &Path,
    username: &str,
    password: &str,
) -> Result<String> {
    run_git_cli_with_http_auth(
        repo_root,
        &["push"],
        "Pushed current branch".to_string(),
        username,
        password,
    )
}

pub(crate) fn pull_current_branch_repo(repo_root: &Path) -> Result<String> {
    run_git_cli(
        repo_root,
        &["pull", "--ff-only"],
        "Pulled current branch".to_string(),
    )
}

pub(crate) fn pull_current_branch_with_http_auth(
    repo_root: &Path,
    username: &str,
    password: &str,
) -> Result<String> {
    run_git_cli_with_http_auth(
        repo_root,
        &["pull", "--ff-only"],
        "Pulled current branch".to_string(),
        username,
        password,
    )
}

pub(crate) fn has_http_remote(repo_root: &Path) -> Result<bool> {
    let output = Command::new("git")
        .args(["config", "--get-regexp", r"^remote\..*\.(url|pushurl)$"])
        .current_dir(repo_root)
        .output()?;
    if !output.status.success() {
        return Ok(false);
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.split_once(char::is_whitespace).map(|(_, url)| url.trim()))
        .any(|url| matches!(url.to_ascii_lowercase().as_str(), value if value.starts_with("http://") || value.starts_with("https://"))))
}

pub(crate) fn stash_push_repo(
    repo_root: &Path,
    message: Option<&str>,
) -> Result<gix::hash::ObjectId> {
    let repo = gix::discover(repo_root)?;
    let head_id = repo
        .head_id()
        .map(|id| id.detach())
        .map_err(|_| anyhow!("Stash requires an existing HEAD commit"))?;
    let head_tree_id = repo.head_tree_id()?.detach();
    let index = repo.index_or_empty()?;
    let index_tree_id = write_tree_from_index(&repo, &index)?;

    let (staged_rows, unstaged_rows, _) = worktree_status_rows(&repo)?;
    let status_rows = staged_rows.into_iter().chain(unstaged_rows);
    let mut tracked_paths = HashSet::new();
    let mut unstaged_tracked_paths = Vec::new();
    for row in status_rows {
        let GitStatusRow::File {
            path, kind, staged, ..
        } = row
        else {
            continue;
        };
        if !staged && matches!(kind, GitChangeKind::Untracked) {
            continue;
        }
        tracked_paths.insert(path.clone());
        if !staged {
            unstaged_tracked_paths.push(path);
        }
    }
    if tracked_paths.is_empty() {
        return Err(anyhow!("No tracked changes to stash"));
    }

    let mut worktree_index = gix::index::File::clone(&*index);
    for rel_path in &unstaged_tracked_paths {
        stage_path_into_index(repo_root, &repo, &mut worktree_index, rel_path)?;
    }
    let worktree_tree_id = write_tree_from_index(&repo, &worktree_index)?;
    if worktree_tree_id == head_tree_id && index_tree_id == head_tree_id {
        return Err(anyhow!("No tracked changes to stash"));
    }

    let branch = super::helpers::detect_git_branch(repo_root);
    let label = stash_label(&branch, message);
    let index_commit = repo.new_commit(format!("index on {label}"), index_tree_id, [head_id])?;
    let stash_commit = repo.new_commit(
        format!("WIP on {label}"),
        worktree_tree_id,
        [head_id, index_commit.id],
    )?;

    update_stash_ref(&repo, stash_commit.id, &label)?;
    reset_index_to_head(&repo, head_tree_id)?;
    restore_tracked_paths_to_head(&repo, &tracked_paths)?;

    Ok(stash_commit.id)
}

pub(crate) fn apply_stash(repo_root: &Path, index: usize) -> Result<()> {
    let repo = gix::discover(repo_root)?;
    ensure_repo_clean_for_stash_apply(repo_root)?;
    let entry = stash_entry(&repo, index)?;
    apply_stash_entry(&repo, &entry)?;
    Ok(())
}

pub(crate) fn pop_stash(repo_root: &Path, index: usize) -> Result<()> {
    let repo = gix::discover(repo_root)?;
    ensure_repo_clean_for_stash_apply(repo_root)?;
    let entry = stash_entry(&repo, index)?;
    if entry.index != 0 {
        return Err(anyhow!("Only stash@{{0}} pop is supported right now"));
    }
    apply_stash_entry(&repo, &entry)?;
    drop_top_stash(&repo, &entry)?;
    Ok(())
}

/// Identity and blast radius of one stash entry, used to describe a stash
/// operation before it is confirmed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StashSummary {
    pub index: usize,
    pub name: String,
    pub object_id: String,
    pub base_commit: String,
    pub affected_paths: Vec<PathBuf>,
}

pub(crate) fn stash_summary(repo_root: &Path, index: usize) -> Result<StashSummary> {
    let repo = gix::discover(repo_root)?;
    let entry = stash_entry(&repo, index)?;
    let stash_commit = repo.find_object(entry.stash_oid)?.into_commit();
    let base_commit_id = stash_commit
        .parent_ids()
        .next()
        .ok_or_else(|| anyhow!("Malformed stash: missing base parent"))?
        .detach();
    Ok(StashSummary {
        index: entry.index,
        name: entry.name.clone(),
        object_id: entry.stash_oid.to_string(),
        base_commit: base_commit_id.to_string(),
        affected_paths: stash_changed_paths(&repo, &entry)?,
    })
}

/// Paths whose index or worktree content the stash carries, compared tree to
/// tree. The rendered stash diff cannot answer this: it has no `diff --git`
/// headers and it walks every tracked path, including unchanged ones.
fn stash_changed_paths(repo: &gix::Repository, entry: &StashEntry) -> Result<Vec<PathBuf>> {
    let stash_commit = repo.find_object(entry.stash_oid)?.into_commit();
    let mut parents = stash_commit.parent_ids();
    let base_commit_id = parents
        .next()
        .ok_or_else(|| anyhow!("Malformed stash: missing base parent"))?
        .detach();
    let index_commit_id = parents.next().map(|id| id.detach());
    let untracked_commit_id = parents.next().map(|id| id.detach());
    let base_tree_id = repo
        .find_object(base_commit_id)?
        .into_commit()
        .tree_id()?
        .detach();
    let worktree_tree_id = stash_commit.tree_id()?.detach();

    let mut paths = changed_paths_between_trees(repo, base_tree_id, worktree_tree_id)?;
    // Applying a stash also resets the index to the stash's index commit, so
    // paths that differ only there are affected too.
    if let Some(index_commit_id) = index_commit_id {
        let index_tree_id = repo
            .find_object(index_commit_id)?
            .into_commit()
            .tree_id()?
            .detach();
        paths.extend(changed_paths_between_trees(
            repo,
            base_tree_id,
            index_tree_id,
        )?);
    }
    // `git stash --include-untracked` stores untracked content in a third
    // parent whose tree contains only those paths. They are part of the stash's
    // blast radius too, even though they do not appear in either tracked tree.
    if let Some(untracked_commit_id) = untracked_commit_id {
        let untracked_tree_id = repo
            .find_object(untracked_commit_id)?
            .into_commit()
            .tree_id()?
            .detach();
        paths.extend(tree_blob_entries(repo, untracked_tree_id)?.into_keys());
    }
    Ok(paths.into_iter().collect())
}

fn changed_paths_between_trees(
    repo: &gix::Repository,
    old_tree_id: gix::hash::ObjectId,
    new_tree_id: gix::hash::ObjectId,
) -> Result<BTreeSet<PathBuf>> {
    let old = tree_blob_entries(repo, old_tree_id)?;
    let new = tree_blob_entries(repo, new_tree_id)?;
    let mut changed = BTreeSet::new();
    for (path, entry) in &new {
        if old.get(path) != Some(entry) {
            changed.insert(path.clone());
        }
    }
    for path in old.keys() {
        if !new.contains_key(path) {
            changed.insert(path.clone());
        }
    }
    Ok(changed)
}

fn tree_blob_entries(
    repo: &gix::Repository,
    tree_id: gix::hash::ObjectId,
) -> Result<BTreeMap<PathBuf, (gix::hash::ObjectId, u32)>> {
    let index = repo.index_from_tree(&tree_id)?;
    Ok(index
        .entries()
        .iter()
        .map(|entry| {
            (
                PathBuf::from(entry.path(&index).to_str_lossy().to_string()),
                (entry.id, entry.mode.bits()),
            )
        })
        .collect())
}

pub(crate) fn stage_hunk(repo_root: &Path, target: &GitTarget, diff_line: usize) -> Result<()> {
    let preview = diff_preview_for_target(repo_root, target)?;
    let GitTarget::File { path, staged, .. } = target else {
        return Err(anyhow!("Hunk staging is only available for file diffs"));
    };
    if *staged {
        return Err(anyhow!("Use `u` to unstage hunks from a staged diff"));
    }
    let hunk = preview
        .current_hunk(diff_line)
        .ok_or_else(|| anyhow!("No diff hunk at the cursor"))?;
    let target_lines = apply_hunk_to_old(&preview.old_lines, hunk);
    let target_exists = preview.old_exists || !target_lines.is_empty();
    write_index_text(
        repo_root,
        path,
        target_exists.then(|| join_lines(&target_lines).into_bytes()),
    )?;
    Ok(())
}

pub(crate) fn unstage_hunk(repo_root: &Path, target: &GitTarget, diff_line: usize) -> Result<()> {
    let preview = diff_preview_for_target(repo_root, target)?;
    let GitTarget::File { path, staged, .. } = target else {
        return Err(anyhow!("Hunk unstaging is only available for file diffs"));
    };
    if !*staged {
        return Err(anyhow!("Use `s` to stage hunks from an unstaged diff"));
    }
    let hunk = preview
        .current_hunk(diff_line)
        .ok_or_else(|| anyhow!("No diff hunk at the cursor"))?;
    let target_lines = apply_hunk_to_new(&preview.new_lines, hunk);
    let target_exists = preview.old_exists || !target_lines.is_empty();
    write_index_text(
        repo_root,
        path,
        target_exists.then(|| join_lines(&target_lines).into_bytes()),
    )?;
    Ok(())
}

pub(crate) fn discard_hunk(repo_root: &Path, target: &GitTarget, diff_line: usize) -> Result<()> {
    let preview = diff_preview_for_target(repo_root, target)?;
    let GitTarget::File { path, staged, .. } = target else {
        return Err(anyhow!("Hunk discard is only available for file diffs"));
    };
    if *staged {
        return Err(anyhow!("Discarding staged hunks is not supported"));
    }
    let hunk = preview
        .current_hunk(diff_line)
        .ok_or_else(|| anyhow!("No diff hunk at the cursor"))?;
    let target_lines = apply_hunk_to_new(&preview.new_lines, hunk);
    let target_exists = preview.old_exists || !target_lines.is_empty();
    write_worktree_text(
        repo_root,
        path,
        target_exists.then(|| join_lines(&target_lines).into_bytes()),
    )?;
    Ok(())
}

fn worktree_target_for_path(repo_root: &Path, path: &Path) -> Result<GitTarget> {
    let rel = path
        .strip_prefix(repo_root)
        .map_err(|_| anyhow!("File is outside repository"))?;
    Ok(GitTarget::File {
        path: rel.to_path_buf(),
        source_path: None,
        kind: GitChangeKind::Modified,
        staged: false,
    })
}

pub(crate) fn worktree_hunk_display_line(
    repo_root: &Path,
    path: &Path,
    line: usize,
) -> Result<usize> {
    let target = worktree_target_for_path(repo_root, path)?;
    let preview = diff_preview_for_target(repo_root, &target)?;
    preview
        .hunks
        .iter()
        .find(|hunk| {
            if hunk.new_len == 0 {
                line == hunk.new_start.saturating_sub(1)
            } else {
                line >= hunk.new_start && line < hunk.new_start + hunk.new_len
            }
        })
        .map(|hunk| hunk.display_start_line)
        .ok_or_else(|| anyhow!("No Git hunk at the cursor"))
}

pub(crate) fn stage_worktree_hunk(repo_root: &Path, path: &Path, line: usize) -> Result<()> {
    let target = worktree_target_for_path(repo_root, path)?;
    stage_hunk(
        repo_root,
        &target,
        worktree_hunk_display_line(repo_root, path, line)?,
    )
}

pub(crate) fn revert_worktree_hunk(repo_root: &Path, path: &Path, line: usize) -> Result<()> {
    let target = worktree_target_for_path(repo_root, path)?;
    discard_hunk(
        repo_root,
        &target,
        worktree_hunk_display_line(repo_root, path, line)?,
    )
}

pub(crate) fn unstage_index_hunk(repo_root: &Path, path: &Path, line: usize) -> Result<()> {
    let rel = path
        .strip_prefix(repo_root)
        .map_err(|_| anyhow!("File is outside repository"))?;
    let target = GitTarget::File {
        path: rel.to_path_buf(),
        source_path: None,
        kind: GitChangeKind::Modified,
        staged: true,
    };
    let preview = diff_preview_for_target(repo_root, &target)?;
    let display = preview
        .hunks
        .iter()
        .find(|hunk| {
            if hunk.new_len == 0 {
                line == hunk.new_start.saturating_sub(1)
            } else {
                line >= hunk.new_start && line < hunk.new_start + hunk.new_len
            }
        })
        .map(|hunk| hunk.display_start_line)
        .ok_or_else(|| anyhow!("No staged Git hunk at the cursor"))?;
    unstage_hunk(repo_root, &target, display)
}

pub(crate) fn diff_for_target(repo_root: &Path, target: &GitTarget) -> Result<(String, String)> {
    let preview = diff_preview_for_target(repo_root, target)?;
    Ok((preview.name, preview.text))
}

fn append_section(rows: &mut Vec<GitStatusRow>, title: &str, section_rows: Vec<GitStatusRow>) {
    rows.push(GitStatusRow::Section {
        title: title.to_string(),
        count: section_rows.len(),
    });
    if section_rows.is_empty() {
        rows.push(GitStatusRow::Message("(none)".to_string()));
    } else {
        rows.extend(section_rows);
    }
}

fn append_deferred_section(rows: &mut Vec<GitStatusRow>, title: &str) {
    rows.push(GitStatusRow::Section {
        title: title.to_string(),
        count: 0,
    });
    rows.push(GitStatusRow::Message("(not loaded)".to_string()));
}

#[derive(Clone, Debug)]
struct DiffHunk {
    display_start_line: usize,
    old_start: usize,
    old_len: usize,
    new_start: usize,
    new_len: usize,
    ops: Vec<DiffOp>,
}

#[derive(Clone, Debug)]
struct DiffPreview {
    name: String,
    text: String,
    old_exists: bool,
    old_lines: Vec<String>,
    new_lines: Vec<String>,
    hunks: Vec<DiffHunk>,
}

impl DiffPreview {
    fn current_hunk(&self, diff_line: usize) -> Option<&DiffHunk> {
        self.hunks
            .iter()
            .take_while(|hunk| hunk.display_start_line <= diff_line)
            .last()
            .or_else(|| self.hunks.first())
    }
}

fn diff_preview_for_target(repo_root: &Path, target: &GitTarget) -> Result<DiffPreview> {
    let repo = gix::discover(repo_root)?;
    match target {
        GitTarget::File {
            path,
            source_path,
            staged,
            kind,
        } => {
            let (old, new) = if *staged {
                (
                    head_blob_bytes(&repo, source_path.as_deref().unwrap_or(path))?,
                    index_blob_bytes(&repo, path)?,
                )
            } else if matches!(kind, GitChangeKind::Untracked) {
                (None, worktree_blob_bytes(repo_root, path)?)
            } else {
                (
                    index_blob_bytes(&repo, path)?,
                    worktree_blob_bytes(repo_root, path)?,
                )
            };
            let rendered = render_unified_diff(
                &format!("a/{}", path.display()),
                old.as_deref(),
                &format!("b/{}", path.display()),
                new.as_deref(),
            );
            Ok(DiffPreview {
                name: format!("*git-diff:{}*", path.display()),
                text: rendered.text,
                old_exists: old.is_some(),
                old_lines: rendered.old_lines,
                new_lines: rendered.new_lines,
                hunks: rendered.hunks,
            })
        }
        GitTarget::Stash { index, .. } => {
            let entry = stash_entry(&repo, *index)?;
            let diff = stash_diff(&repo, &entry)?;
            Ok(DiffPreview {
                name: format!("*git-diff:stash@{{{index}}}*"),
                text: diff,
                old_exists: false,
                old_lines: Vec::new(),
                new_lines: Vec::new(),
                hunks: Vec::new(),
            })
        }
        GitTarget::Commit { id, object_id } => {
            let entry = commit_entry_from_target(&repo, id, object_id)?;
            let diff = commit_diff(&repo, &entry)?;
            Ok(DiffPreview {
                name: format!("*git-diff:commit:{}*", entry.short_id),
                text: diff,
                old_exists: false,
                old_lines: Vec::new(),
                new_lines: Vec::new(),
                hunks: Vec::new(),
            })
        }
        GitTarget::Section { .. } | GitTarget::Branch { .. } => {
            Err(anyhow!("No diff preview for this item"))
        }
    }
}

fn stash_diff(repo: &gix::Repository, entry: &StashEntry) -> Result<String> {
    let stash_commit = repo.find_object(entry.stash_oid)?.into_commit();
    let mut parents = stash_commit.parent_ids();
    let base_commit_id = parents
        .next()
        .ok_or_else(|| anyhow!("Malformed stash: missing base parent"))?
        .detach();
    let worktree_tree_id = stash_commit.tree_id()?.detach();
    let paths = union_tree_paths(repo, base_commit_id, worktree_tree_id)?;
    let base_tree_id = repo
        .find_object(base_commit_id)?
        .into_commit()
        .tree_id()?
        .detach();

    let mut out = vec![
        format!("stash@{{{}}} {}", entry.index, entry.name),
        String::new(),
    ];
    let mut paths = paths.into_iter().collect::<Vec<_>>();
    paths.sort();
    for path in paths {
        let old = tree_blob_bytes(repo, base_tree_id, &path)?;
        let new = tree_blob_bytes(repo, worktree_tree_id, &path)?;
        out.push(
            render_unified_diff(
                &format!("a/{}", path.display()),
                old.as_deref(),
                &format!("b/{}", path.display()),
                new.as_deref(),
            )
            .text,
        );
    }
    Ok(out.join("\n"))
}

fn commit_diff(repo: &gix::Repository, entry: &CommitEntry) -> Result<String> {
    let commit = repo.find_commit(entry.id)?;
    let commit_tree_id = commit.tree_id()?.detach();
    let parent_tree_id = commit
        .parent_ids()
        .next()
        .map(|id| {
            repo.find_commit(id.detach())?
                .tree_id()
                .map(|tree| tree.detach())
                .map_err(anyhow::Error::from)
        })
        .transpose()?;
    let paths = if let Some(parent_tree_id) = parent_tree_id {
        union_tree_paths_from_trees(repo, parent_tree_id, commit_tree_id)?
    } else {
        tree_paths(repo, commit_tree_id)?
    };

    let mut out = vec![
        format!("commit {} {}", entry.short_id, entry.summary),
        String::new(),
    ];
    let mut paths = paths.into_iter().collect::<Vec<_>>();
    paths.sort();
    for path in paths {
        let old = match parent_tree_id {
            Some(tree_id) => tree_blob_bytes(repo, tree_id, &path)?,
            None => None,
        };
        let new = tree_blob_bytes(repo, commit_tree_id, &path)?;
        out.push(
            render_unified_diff(
                &format!("a/{}", path.display()),
                old.as_deref(),
                &format!("b/{}", path.display()),
                new.as_deref(),
            )
            .text,
        );
    }
    Ok(out.join("\n"))
}

fn list_stashes(repo: &gix::Repository) -> Result<Vec<StashEntry>> {
    let reference = match repo.try_find_reference("refs/stash")? {
        Some(reference) => reference,
        None => return Ok(Vec::new()),
    };
    let mut platform = reference.log_iter();
    let Some(iter) = platform.rev()? else {
        return Ok(Vec::new());
    };
    let mut entries = Vec::new();
    for (index, line) in iter.enumerate() {
        let line = line?;
        let message = line.message.to_str_lossy().to_string();
        let message = message
            .strip_prefix("stash: ")
            .unwrap_or(message.as_str())
            .to_string();
        entries.push(StashEntry {
            index,
            name: message,
            stash_oid: line.new_oid,
            previous_oid: line.previous_oid,
        });
    }
    Ok(entries)
}

fn list_recent_commits(repo: &gix::Repository, limit: usize) -> Result<Vec<CommitEntry>> {
    let mut entries = Vec::new();
    let mut next_id = match repo.head_id() {
        Ok(id) => Some(id.detach()),
        Err(_) => None,
    };
    while let Some(id) = next_id {
        if entries.len() >= limit {
            break;
        }
        let commit = repo.find_commit(id)?;
        let summary = commit
            .message()?
            .summary()
            .to_str_lossy()
            .trim()
            .to_string();
        let short_id = commit.short_id()?.to_string();
        next_id = commit.parent_ids().next().map(|parent| parent.detach());
        entries.push(CommitEntry {
            id,
            short_id,
            summary,
        });
    }
    Ok(entries)
}

fn list_head_reflog_commits(repo: &gix::Repository, limit: usize) -> Result<Vec<CommitEntry>> {
    let head = repo.head()?;
    let mut seen = BTreeSet::new();
    let mut entries = Vec::new();
    let mut log_iter = head.log_iter();
    let Some(lines) = log_iter.rev()? else {
        return Ok(entries);
    };
    for line in lines {
        if entries.len() >= limit {
            break;
        }
        let line = line?;
        let oid = line.new_oid;
        if oid.is_null() || !seen.insert(oid) {
            continue;
        }
        let Ok(commit) = repo.find_commit(oid) else {
            continue;
        };
        let short_id = commit.short_id()?.to_string();
        let message = line.message.to_str_lossy().trim().to_string();
        let summary = if message.is_empty() {
            commit
                .message()?
                .summary()
                .to_str_lossy()
                .trim()
                .to_string()
        } else {
            message
        };
        entries.push(CommitEntry {
            id: oid,
            short_id,
            summary,
        });
    }
    Ok(entries)
}

fn commit_entry_from_target(
    repo: &gix::Repository,
    short_id: &str,
    object_id: &str,
) -> Result<CommitEntry> {
    let oid = gix::hash::ObjectId::from_hex(object_id.as_bytes())?;
    let commit = repo.find_commit(oid)?;
    let summary = commit
        .message()?
        .summary()
        .to_str_lossy()
        .trim()
        .to_string();
    Ok(CommitEntry {
        id: oid,
        short_id: short_id.to_string(),
        summary,
    })
}

fn list_local_branches(repo: &gix::Repository) -> Result<Vec<BranchEntry>> {
    let current = repo.head_name()?.map(|name| name.shorten().to_string());
    let refs = repo.references()?;
    let mut branches = refs
        .local_branches()?
        .map(|reference| {
            let reference = reference.map_err(|err| anyhow!("{err}"))?;
            let name = reference.name().shorten().to_string();
            Ok(BranchEntry {
                current: current.as_deref() == Some(name.as_str()),
                name,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    branches.sort_by(|a, b| b.current.cmp(&a.current).then_with(|| a.name.cmp(&b.name)));
    Ok(branches)
}

fn list_recent_branches(
    repo: &gix::Repository,
    local: &[BranchEntry],
    limit: usize,
) -> Result<Vec<BranchEntry>> {
    let current = repo.head_name()?.map(|name| name.shorten().to_string());
    let existing = local
        .iter()
        .map(|entry| entry.name.clone())
        .collect::<BTreeSet<_>>();
    let head = repo.head()?;
    let mut seen = BTreeSet::new();
    let entries = head
        .prior_checked_out_branches()?
        .unwrap_or_default()
        .into_iter()
        .rev()
        .filter_map(|(name, _)| name.to_str().ok().map(ToString::to_string))
        .filter(|name| existing.contains(name))
        .filter(|name| seen.insert(name.clone()))
        .take(limit)
        .map(|name| BranchEntry {
            current: current.as_deref() == Some(name.as_str()),
            name,
        })
        .collect();
    Ok(entries)
}

fn current_branch_tracking_summary(
    repo: &gix::Repository,
) -> Result<Option<BranchTrackingSummary>> {
    let head = repo.head()?;
    let Some(current_ref) = head.try_into_referent() else {
        return Ok(None);
    };
    let Some(tracking_name) = current_ref.remote_tracking_ref_name(gix::remote::Direction::Fetch)
    else {
        return Ok(None);
    };
    let tracking_name = tracking_name?;
    let tracking_short = tracking_name.shorten().to_string();
    let Some(tracking_ref) = repo.try_find_reference(tracking_name.as_ref())? else {
        return Ok(Some(BranchTrackingSummary {
            display: format!("{tracking_short} (missing)"),
        }));
    };
    let Some(local_id) = current_ref.try_id() else {
        return Ok(None);
    };
    let Some(tracking_id) = tracking_ref.try_id() else {
        return Ok(Some(BranchTrackingSummary {
            display: tracking_short,
        }));
    };
    let (ahead, behind) = ahead_behind_counts(repo, local_id.detach(), tracking_id.detach())?;
    let suffix = match (ahead, behind) {
        (0, 0) => " (up to date)".to_string(),
        (ahead, 0) => format!(" (ahead {ahead})"),
        (0, behind) => format!(" (behind {behind})"),
        (ahead, behind) => format!(" (ahead {ahead}, behind {behind})"),
    };
    Ok(Some(BranchTrackingSummary {
        display: format!("{tracking_short}{suffix}"),
    }))
}

fn ahead_behind_counts(
    repo: &gix::Repository,
    local_id: gix::hash::ObjectId,
    tracking_id: gix::hash::ObjectId,
) -> Result<(usize, usize)> {
    let base = repo.merge_base(local_id, tracking_id)?.detach();
    let ahead = count_commits_since(repo, local_id, base)?;
    let behind = count_commits_since(repo, tracking_id, base)?;
    Ok((ahead, behind))
}

fn count_commits_since(
    repo: &gix::Repository,
    tip: gix::hash::ObjectId,
    base: gix::hash::ObjectId,
) -> Result<usize> {
    Ok(repo
        .rev_walk([tip])
        .with_hidden([base])
        .all()?
        .filter_map(Result::ok)
        .count())
}

fn stash_entry(repo: &gix::Repository, index: usize) -> Result<StashEntry> {
    list_stashes(repo)?
        .into_iter()
        .find(|entry| entry.index == index)
        .ok_or_else(|| anyhow!("stash@{{{index}}} not found"))
}

fn run_git_cli(repo_root: &Path, args: &[&str], success_message: String) -> Result<String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(repo_root)
        .output()?;
    git_output_result(output, args, success_message)
}

fn run_git_cli_with_http_auth(
    repo_root: &Path,
    args: &[&str],
    success_message: String,
    username: &str,
    password: &str,
) -> Result<String> {
    let askpass = std::env::current_exe()?;
    let output = Command::new("git")
        .args(args)
        .current_dir(repo_root)
        .env("GIT_ASKPASS", askpass)
        .env("GIT_ASKPASS_REQUIRE", "force")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("CIGAR_GIT_USERNAME", username)
        .env("CIGAR_GIT_PASSWORD", password)
        .output()?;
    git_output_result(output, args, success_message)
}

fn git_output_result(
    output: std::process::Output,
    args: &[&str],
    success_message: String,
) -> Result<String> {
    if output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if stdout.is_empty() {
            Ok(success_message)
        } else {
            Ok(stdout)
        }
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        Err(anyhow!(
            "{}",
            if !stderr.is_empty() {
                stderr
            } else if !stdout.is_empty() {
                stdout
            } else {
                format!("git {:?} exited with {}", args, output.status)
            }
        ))
    }
}

fn write_tree_from_index(
    repo: &gix::Repository,
    index: &gix::index::File,
) -> Result<gix::hash::ObjectId> {
    let mut editor = repo.empty_tree().edit()?;
    for entry in index.entries() {
        if entry.stage() != gix::index::entry::Stage::Unconflicted {
            return Err(anyhow!("Conflicted index entries are not supported yet"));
        }
        let mode = entry
            .mode
            .to_tree_entry_mode()
            .ok_or_else(|| anyhow!("Unsupported index entry mode for {}", entry.path(index)))?;
        editor.upsert(entry.path(index), mode.kind(), entry.id)?;
    }
    Ok(editor.write()?.detach())
}

fn first_actionable_row(rows: &[GitStatusRow], collapsed_sections: &HashSet<String>) -> usize {
    visible_rows(rows, collapsed_sections)
        .into_iter()
        .position(|row| {
            matches!(
                row,
                GitStatusRow::File { .. }
                    | GitStatusRow::Stash { .. }
                    | GitStatusRow::Commit { .. }
                    | GitStatusRow::Branch { .. }
            )
        })
        .unwrap_or(0)
}

fn repo_relative_bstring(path: &Path) -> BString {
    BString::from(path.to_string_lossy().replace('\\', "/"))
}

fn stage_path_into_index(
    repo_root: &Path,
    repo: &gix::Repository,
    index: &mut gix::index::File,
    rel_path: &Path,
) -> Result<()> {
    let (mut pipeline, _) = repo.filter_pipeline(None)?;
    let rel_bstr = repo_relative_bstring(rel_path);
    let full_path = repo_root.join(rel_path);

    match pipeline.worktree_file_to_object(rel_bstr.as_ref(), index)? {
        Some((id, kind, _)) => {
            let stat = gix::index::entry::Stat::from_fs(
                &gix::index::fs::Metadata::from_path_no_follow(&full_path)?,
            )?;
            replace_index_entry(
                index,
                rel_bstr.as_ref(),
                stat,
                id,
                gix::index::entry::Mode::from(kind),
            );
        }
        None => remove_index_entry(index, rel_bstr.as_ref()),
    }

    clear_index_extensions(index);
    Ok(())
}

fn write_index_text(repo_root: &Path, rel_path: &Path, content: Option<Vec<u8>>) -> Result<()> {
    let repo = gix::discover(repo_root)?;
    let (mut pipeline, shared_index) = repo.filter_pipeline(None)?;
    let mut index = shared_index.into_owned();
    let rel_bstr = repo_relative_bstring(rel_path);

    match content {
        Some(content) => {
            let object_id =
                worktree_bytes_to_object(&repo, &mut pipeline, &index, rel_path, &content)?;
            let mode = index
                .entry_by_path(rel_bstr.as_ref())
                .map(|entry| entry.mode)
                .or_else(|| {
                    head_entry_for_path(&repo, rel_path)
                        .ok()
                        .flatten()
                        .and_then(|entry| Some(gix::index::entry::Mode::from(entry.mode().kind())))
                })
                .unwrap_or_else(|| worktree_entry_mode(repo_root.join(rel_path)));
            let stat = match worktree_blob_bytes(repo_root, rel_path)? {
                Some(worktree_bytes) if worktree_bytes == content => {
                    worktree_stat(repo_root.join(rel_path))?
                }
                _ => gix::index::entry::Stat::default(),
            };
            replace_index_entry(&mut index, rel_bstr.as_ref(), stat, object_id, mode);
        }
        None => remove_index_entry(&mut index, rel_bstr.as_ref()),
    }

    clear_index_extensions(&mut index);
    index.write(Default::default())?;
    Ok(())
}

fn write_worktree_text(repo_root: &Path, rel_path: &Path, content: Option<Vec<u8>>) -> Result<()> {
    let full_path = repo_root.join(rel_path);
    match content {
        Some(content) => {
            if let Some(parent) = full_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(full_path, content)?;
        }
        None => remove_worktree_path(&full_path)?,
    }
    Ok(())
}

fn worktree_bytes_to_object(
    repo: &gix::Repository,
    pipeline: &mut gix::filter::Pipeline<'_>,
    index: &gix::index::File,
    rel_path: &Path,
    content: &[u8],
) -> Result<gix::hash::ObjectId> {
    let mut outcome = pipeline.convert_to_git(std::io::Cursor::new(content), rel_path, index)?;
    let id = repo.write_blob_stream(&mut outcome)?;
    Ok(id.detach())
}

fn worktree_entry_mode(full_path: PathBuf) -> gix::index::entry::Mode {
    let executable = std::fs::symlink_metadata(full_path)
        .map(|metadata| {
            if metadata.file_type().is_symlink() {
                return false;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                metadata.permissions().mode() & 0o111 != 0
            }
            #[cfg(not(unix))]
            {
                false
            }
        })
        .unwrap_or(false);
    if executable {
        gix::index::entry::Mode::FILE_EXECUTABLE
    } else {
        gix::index::entry::Mode::FILE
    }
}

fn worktree_stat(full_path: PathBuf) -> Result<gix::index::entry::Stat> {
    let metadata = match gix::index::fs::Metadata::from_path_no_follow(&full_path) {
        Ok(metadata) => metadata,
        Err(_) => return Ok(gix::index::entry::Stat::default()),
    };
    Ok(gix::index::entry::Stat::from_fs(&metadata)?)
}

/// Baseline text the editor gutter diffs against: the committed `HEAD` blob,
/// falling back to the staged index blob for files that only exist in the
/// index. `Ok(None)` means the path is untracked or not diffable as text.
pub(crate) fn gutter_baseline_text(repo_root: &Path, rel_path: &Path) -> Result<Option<String>> {
    let repo = gix::discover(repo_root)?;
    let bytes = match head_blob_bytes(&repo, rel_path)? {
        Some(bytes) => Some(bytes),
        None => index_blob_bytes(&repo, rel_path)?,
    };
    let Some(bytes) = bytes else {
        return Ok(None);
    };
    if is_binary(&bytes) {
        return Ok(None);
    }
    Ok(String::from_utf8(bytes).ok())
}

fn head_blob_bytes(repo: &gix::Repository, rel_path: &Path) -> Result<Option<Vec<u8>>> {
    let head_tree_id = repo.head_tree_id_or_empty()?.detach();
    tree_blob_bytes(repo, head_tree_id, rel_path)
}

fn index_blob_bytes(repo: &gix::Repository, rel_path: &Path) -> Result<Option<Vec<u8>>> {
    let index = repo.index_or_empty()?;
    let rel_bstr = repo_relative_bstring(rel_path);
    let Some(entry) = index.entry_by_path(rel_bstr.as_ref()) else {
        return Ok(None);
    };
    Ok(Some(blob_id_to_worktree_bytes(repo, rel_path, entry.id)?))
}

fn tree_blob_bytes(
    repo: &gix::Repository,
    tree_id: gix::hash::ObjectId,
    rel_path: &Path,
) -> Result<Option<Vec<u8>>> {
    let tree = repo.find_object(tree_id)?.into_tree();
    let Some(entry) = tree.lookup_entry_by_path(rel_path)? else {
        return Ok(None);
    };
    if !matches!(
        entry.mode().kind(),
        gix::object::tree::EntryKind::Blob
            | gix::object::tree::EntryKind::BlobExecutable
            | gix::object::tree::EntryKind::Link
    ) {
        return Ok(None);
    }
    blob_id_to_worktree_bytes(repo, rel_path, entry.object_id()).map(Some)
}

fn blob_id_to_worktree_bytes(
    repo: &gix::Repository,
    rel_path: &Path,
    object_id: gix::hash::ObjectId,
) -> Result<Vec<u8>> {
    let object = repo.find_object(object_id)?;
    let blob = object.into_blob();
    let (mut pipeline, _) = repo.filter_pipeline(None)?;
    let rel_bstr = repo_relative_bstring(rel_path);
    let bytes = match pipeline.convert_to_worktree(
        &blob.data,
        rel_bstr.as_ref(),
        gix::filter::plumbing::driver::apply::Delay::Forbid,
    )? {
        gix::filter::plumbing::pipeline::convert::ToWorktreeOutcome::Unchanged(buf)
        | gix::filter::plumbing::pipeline::convert::ToWorktreeOutcome::Buffer(buf) => buf.to_vec(),
        gix::filter::plumbing::pipeline::convert::ToWorktreeOutcome::Process(
            gix::filter::plumbing::driver::apply::MaybeDelayed::Immediate(mut read),
        ) => {
            let mut out = Vec::new();
            std::io::copy(&mut read, &mut out)?;
            out
        }
        gix::filter::plumbing::pipeline::convert::ToWorktreeOutcome::Process(
            gix::filter::plumbing::driver::apply::MaybeDelayed::Delayed(_),
        ) => return Err(anyhow!("Delayed filter output is not supported here")),
    };
    Ok(bytes)
}

fn worktree_blob_bytes(repo_root: &Path, rel_path: &Path) -> Result<Option<Vec<u8>>> {
    let full_path = repo_root.join(rel_path);
    let metadata = match std::fs::symlink_metadata(&full_path) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    if metadata.file_type().is_symlink() {
        return Ok(Some(
            std::fs::read_link(&full_path)?
                .to_string_lossy()
                .into_owned()
                .into_bytes(),
        ));
    }
    if metadata.is_dir() {
        return Ok(None);
    }
    Ok(Some(std::fs::read(&full_path)?))
}

fn remove_index_entry(index: &mut gix::index::File, rel_path: &gix::bstr::BStr) {
    index.remove_entries(|_, path, _| path == rel_path);
}

fn replace_index_entry(
    index: &mut gix::index::File,
    rel_path: &gix::bstr::BStr,
    stat: gix::index::entry::Stat,
    id: gix::hash::ObjectId,
    mode: gix::index::entry::Mode,
) {
    remove_index_entry(index, rel_path);
    index.dangerously_push_entry(stat, id, gix::index::entry::Flags::empty(), mode, rel_path);
    index.sort_entries();
}

fn clear_index_extensions(index: &mut gix::index::File) {
    index.remove_tree();
    index.remove_resolve_undo();
}

fn ensure_repo_clean_for_stash_apply(repo_root: &Path) -> Result<()> {
    if repo_has_changes(repo_root)? {
        return Err(anyhow!(
            "Stash apply/pop requires a clean worktree and index"
        ));
    }
    Ok(())
}

fn repo_has_changes(repo_root: &Path) -> Result<bool> {
    let repo = gix::discover(repo_root)?;
    let mut iter = repo
        .status(gix::progress::Discard)?
        .untracked_files(gix::status::UntrackedFiles::Files)
        .into_iter(Vec::<BString>::new())?;
    Ok(iter.next().transpose()?.is_some())
}

fn stash_label(branch: &Option<String>, message: Option<&str>) -> String {
    match message.map(str::trim).filter(|value| !value.is_empty()) {
        Some(message) => message.to_string(),
        None => format!("{} worktree state", branch.as_deref().unwrap_or("detached")),
    }
}

struct RenderedDiff {
    text: String,
    old_lines: Vec<String>,
    new_lines: Vec<String>,
    hunks: Vec<DiffHunk>,
}

fn render_unified_diff(
    old_label: &str,
    old: Option<&[u8]>,
    new_label: &str,
    new: Option<&[u8]>,
) -> RenderedDiff {
    let mut out = vec![format!("--- {old_label}"), format!("+++ {new_label}")];
    match (old, new) {
        (None, None) => RenderedDiff {
            text: {
                out.push("(no content)".to_string());
                out.join("\n")
            },
            old_lines: Vec::new(),
            new_lines: Vec::new(),
            hunks: Vec::new(),
        },
        (Some(old), Some(new)) if is_binary(old) || is_binary(new) => RenderedDiff {
            text: {
                out.push("(binary diff preview unavailable)".to_string());
                out.join("\n")
            },
            old_lines: Vec::new(),
            new_lines: Vec::new(),
            hunks: Vec::new(),
        },
        (Some(old), None) if is_binary(old) => RenderedDiff {
            text: {
                out.push("(binary diff preview unavailable)".to_string());
                out.join("\n")
            },
            old_lines: Vec::new(),
            new_lines: Vec::new(),
            hunks: Vec::new(),
        },
        (None, Some(new)) if is_binary(new) => RenderedDiff {
            text: {
                out.push("(binary diff preview unavailable)".to_string());
                out.join("\n")
            },
            old_lines: Vec::new(),
            new_lines: Vec::new(),
            hunks: Vec::new(),
        },
        _ => {
            let old_text = String::from_utf8_lossy(old.unwrap_or_default()).to_string();
            let new_text = String::from_utf8_lossy(new.unwrap_or_default()).to_string();
            let old_lines = split_lines(&old_text);
            let new_lines = split_lines(&new_text);
            let ops = diff_lines(&old_lines, &new_lines);
            let mut hunks = build_diff_hunks(&ops, 3);
            if hunks.is_empty() {
                out.push("(no changes)".to_string());
            } else {
                for hunk in &mut hunks {
                    hunk.display_start_line = out.len();
                    out.push(format_hunk_header(hunk));
                    for op in &hunk.ops {
                        match op {
                            DiffOp::Equal(line) => push_diff_line(&mut out, ' ', line),
                            DiffOp::Delete(line) => push_diff_line(&mut out, '-', line),
                            DiffOp::Insert(line) => push_diff_line(&mut out, '+', line),
                        }
                    }
                }
            }
            RenderedDiff {
                text: out.join("\n"),
                old_lines,
                new_lines,
                hunks,
            }
        }
    }
}

fn is_binary(bytes: &[u8]) -> bool {
    bytes.contains(&0)
}

pub(crate) fn split_lines(text: &str) -> Vec<String> {
    if text.is_empty() {
        Vec::new()
    } else {
        text.split_inclusive('\n')
            .map(ToString::to_string)
            .collect()
    }
}

#[derive(Clone, Debug)]
pub(crate) enum DiffOp {
    Equal(String),
    Delete(String),
    Insert(String),
}

pub(crate) fn diff_lines(old: &[String], new: &[String]) -> Vec<DiffOp> {
    if old.len().saturating_mul(new.len()) > 200_000 {
        let mut ops = old.iter().cloned().map(DiffOp::Delete).collect::<Vec<_>>();
        ops.extend(new.iter().cloned().map(DiffOp::Insert));
        return ops;
    }

    let mut lcs = vec![vec![0usize; new.len() + 1]; old.len() + 1];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            lcs[i][j] = if old[i] == new[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }

    let mut i = 0;
    let mut j = 0;
    let mut ops = Vec::new();
    while i < old.len() && j < new.len() {
        if old[i] == new[j] {
            ops.push(DiffOp::Equal(old[i].clone()));
            i += 1;
            j += 1;
        } else if lcs[i + 1][j] >= lcs[i][j + 1] {
            ops.push(DiffOp::Delete(old[i].clone()));
            i += 1;
        } else {
            ops.push(DiffOp::Insert(new[j].clone()));
            j += 1;
        }
    }
    while i < old.len() {
        ops.push(DiffOp::Delete(old[i].clone()));
        i += 1;
    }
    while j < new.len() {
        ops.push(DiffOp::Insert(new[j].clone()));
        j += 1;
    }
    ops
}

fn build_diff_hunks(ops: &[DiffOp], context: usize) -> Vec<DiffHunk> {
    let change_indices = ops
        .iter()
        .enumerate()
        .filter_map(|(idx, op)| (!matches!(op, DiffOp::Equal(_))).then_some(idx))
        .collect::<Vec<_>>();
    if change_indices.is_empty() {
        return Vec::new();
    }

    let mut old_positions = vec![0usize; ops.len() + 1];
    let mut new_positions = vec![0usize; ops.len() + 1];
    for (idx, op) in ops.iter().enumerate() {
        old_positions[idx + 1] =
            old_positions[idx] + usize::from(matches!(op, DiffOp::Equal(_) | DiffOp::Delete(_)));
        new_positions[idx + 1] =
            new_positions[idx] + usize::from(matches!(op, DiffOp::Equal(_) | DiffOp::Insert(_)));
    }

    let mut ranges = Vec::<(usize, usize)>::new();
    for change_idx in change_indices {
        let start = change_idx.saturating_sub(context);
        let end = (change_idx + context + 1).min(ops.len());
        if let Some((_, current_end)) = ranges.last_mut()
            && start <= *current_end
        {
            *current_end = (*current_end).max(end);
        } else {
            ranges.push((start, end));
        }
    }

    ranges
        .into_iter()
        .map(|(start, end)| DiffHunk {
            display_start_line: 0,
            old_start: old_positions[start],
            old_len: old_positions[end].saturating_sub(old_positions[start]),
            new_start: new_positions[start],
            new_len: new_positions[end].saturating_sub(new_positions[start]),
            ops: ops[start..end].to_vec(),
        })
        .collect()
}

fn format_hunk_header(hunk: &DiffHunk) -> String {
    format!(
        "@@ -{},{} +{},{} @@",
        hunk.old_start + 1,
        hunk.old_len,
        hunk.new_start + 1,
        hunk.new_len
    )
}

fn apply_hunk_to_old(old_lines: &[String], hunk: &DiffHunk) -> Vec<String> {
    let mut out = Vec::new();
    out.extend_from_slice(&old_lines[..hunk.old_start]);
    for op in &hunk.ops {
        match op {
            DiffOp::Equal(line) | DiffOp::Insert(line) => out.push(line.clone()),
            DiffOp::Delete(_) => {}
        }
    }
    out.extend_from_slice(&old_lines[hunk.old_start + hunk.old_len..]);
    out
}

fn apply_hunk_to_new(new_lines: &[String], hunk: &DiffHunk) -> Vec<String> {
    let mut out = Vec::new();
    out.extend_from_slice(&new_lines[..hunk.new_start]);
    for op in &hunk.ops {
        match op {
            DiffOp::Equal(line) | DiffOp::Delete(line) => out.push(line.clone()),
            DiffOp::Insert(_) => {}
        }
    }
    out.extend_from_slice(&new_lines[hunk.new_start + hunk.new_len..]);
    out
}

fn join_lines(lines: &[String]) -> String {
    lines.concat()
}

fn push_diff_line(out: &mut Vec<String>, prefix: char, line: &str) {
    if line.ends_with('\n') {
        out.push(format!("{prefix}{}", line.trim_end_matches('\n')));
    } else {
        out.push(format!("{prefix}{line}"));
    }
}

fn update_stash_ref(
    repo: &gix::Repository,
    stash_commit_id: gix::hash::ObjectId,
    label: &str,
) -> Result<()> {
    update_stash_ref_to(repo, stash_commit_id, &format!("stash: {label}"))
}

fn update_stash_ref_to(
    repo: &gix::Repository,
    stash_commit_id: gix::hash::ObjectId,
    reflog_message: &str,
) -> Result<()> {
    let stash_ref: FullName = "refs/stash".try_into()?;
    repo.edit_reference(RefEdit {
        change: Change::Update {
            log: LogChange {
                mode: RefLog::AndReference,
                force_create_reflog: true,
                message: reflog_message.into(),
            },
            expected: PreviousValue::Any,
            new: Target::Object(stash_commit_id),
        },
        name: stash_ref,
        deref: false,
    })?;
    Ok(())
}

fn reset_index_to_head(repo: &gix::Repository, head_tree_id: gix::hash::ObjectId) -> Result<()> {
    let mut index = repo.index_from_tree(&head_tree_id)?;
    clear_index_extensions(&mut index);
    index.write(Default::default())?;
    Ok(())
}

fn reset_index_to_tree(repo: &gix::Repository, tree_id: gix::hash::ObjectId) -> Result<()> {
    let mut index = repo.index_from_tree(&tree_id)?;
    clear_index_extensions(&mut index);
    index.write(Default::default())?;
    Ok(())
}

fn head_entry_for_path<'repo>(
    repo: &'repo gix::Repository,
    rel_path: &Path,
) -> Result<Option<gix::object::tree::Entry<'repo>>> {
    let tree = repo.head_tree()?;
    Ok(tree.lookup_entry_by_path(rel_path)?)
}

fn restore_head_entry_to_worktree(
    repo: &gix::Repository,
    rel_path: &Path,
    head_entry: &gix::object::tree::Entry<'_>,
) -> Result<()> {
    let full_path = repo
        .workdir()
        .ok_or_else(|| anyhow!("Repository has no worktree"))?
        .join(rel_path);
    if let Some(parent) = full_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    match head_entry.mode().kind() {
        gix::object::tree::EntryKind::Blob | gix::object::tree::EntryKind::BlobExecutable => {
            let (mut pipeline, _) = repo.filter_pipeline(None)?;
            let blob = head_entry.object()?.into_blob();
            let rela = repo_relative_bstring(rel_path);
            let bytes = match pipeline.convert_to_worktree(
                &blob.data,
                rela.as_ref(),
                gix::filter::plumbing::driver::apply::Delay::Forbid,
            )? {
                gix::filter::plumbing::pipeline::convert::ToWorktreeOutcome::Unchanged(buf)
                | gix::filter::plumbing::pipeline::convert::ToWorktreeOutcome::Buffer(buf) => {
                    buf.to_vec()
                }
                gix::filter::plumbing::pipeline::convert::ToWorktreeOutcome::Process(
                    gix::filter::plumbing::driver::apply::MaybeDelayed::Immediate(mut read),
                ) => {
                    let mut out = Vec::new();
                    std::io::copy(&mut read, &mut out)?;
                    out
                }
                gix::filter::plumbing::pipeline::convert::ToWorktreeOutcome::Process(
                    gix::filter::plumbing::driver::apply::MaybeDelayed::Delayed(_),
                ) => return Err(anyhow!("Delayed filter output is not supported here")),
            };
            std::fs::write(&full_path, bytes)?;
            set_executable_bit(&full_path, head_entry.mode().kind())?;
        }
        gix::object::tree::EntryKind::Link => {
            let blob = head_entry.object()?.into_blob();
            remove_worktree_path(&full_path)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::symlink;
                let target =
                    std::path::PathBuf::from(String::from_utf8_lossy(&blob.data).to_string());
                symlink(target, &full_path)?;
            }
            #[cfg(not(unix))]
            {
                std::fs::write(&full_path, &blob.data)?;
            }
        }
        _ => return Err(anyhow!("Unsupported entry kind for discard")),
    }
    Ok(())
}

fn restore_tracked_paths_to_head(
    repo: &gix::Repository,
    tracked_paths: &HashSet<PathBuf>,
) -> Result<()> {
    let repo_root = repo
        .workdir()
        .ok_or_else(|| anyhow!("Repository has no worktree"))?;
    for rel_path in tracked_paths {
        if let Some(head_entry) = head_entry_for_path(repo, rel_path)? {
            restore_head_entry_to_worktree(repo, rel_path, &head_entry)?;
        } else {
            remove_worktree_path(&repo_root.join(rel_path))?;
        }
    }
    Ok(())
}

fn apply_stash_entry(repo: &gix::Repository, entry: &StashEntry) -> Result<()> {
    let current_head = repo
        .head_id()
        .map(|id| id.detach())
        .map_err(|_| anyhow!("Stash apply requires an existing HEAD commit"))?;
    let stash_commit = repo.find_object(entry.stash_oid)?.into_commit();
    let mut parents = stash_commit.parent_ids();
    let base_head = parents
        .next()
        .ok_or_else(|| anyhow!("Malformed stash: missing base parent"))?
        .detach();
    let index_parent = parents
        .next()
        .ok_or_else(|| anyhow!("Malformed stash: missing index parent"))?
        .detach();
    if current_head != base_head {
        return Err(anyhow!(
            "Stash apply/pop currently requires the current HEAD to match the stash base"
        ));
    }

    let worktree_tree_id = stash_commit.tree_id()?.detach();
    let index_tree_id = repo
        .find_object(index_parent)?
        .into_commit()
        .tree_id()?
        .detach();

    reset_index_to_tree(repo, index_tree_id)?;
    let paths = union_tree_paths(repo, base_head, worktree_tree_id)?;
    restore_paths_to_tree(repo, worktree_tree_id, &paths)?;
    Ok(())
}

fn union_tree_paths(
    repo: &gix::Repository,
    base_commit_id: gix::hash::ObjectId,
    worktree_tree_id: gix::hash::ObjectId,
) -> Result<HashSet<PathBuf>> {
    let base_tree_id = repo
        .find_object(base_commit_id)?
        .into_commit()
        .tree_id()?
        .detach();
    union_tree_paths_from_trees(repo, base_tree_id, worktree_tree_id)
}

fn union_tree_paths_from_trees(
    repo: &gix::Repository,
    base_tree_id: gix::hash::ObjectId,
    worktree_tree_id: gix::hash::ObjectId,
) -> Result<HashSet<PathBuf>> {
    let mut paths = tree_paths(repo, base_tree_id)?;
    paths.extend(tree_paths(repo, worktree_tree_id)?);
    Ok(paths)
}

fn tree_paths(repo: &gix::Repository, tree_id: gix::hash::ObjectId) -> Result<HashSet<PathBuf>> {
    let index = repo.index_from_tree(&tree_id)?;
    Ok(index
        .entries()
        .iter()
        .map(|entry| PathBuf::from(entry.path(&index).to_str_lossy().to_string()))
        .collect())
}

fn restore_paths_to_tree(
    repo: &gix::Repository,
    tree_id: gix::hash::ObjectId,
    paths: &HashSet<PathBuf>,
) -> Result<()> {
    let repo_root = repo
        .workdir()
        .ok_or_else(|| anyhow!("Repository has no worktree"))?;
    let tree = repo.find_object(tree_id)?.into_tree();
    for rel_path in paths {
        if let Some(entry) = tree.lookup_entry_by_path(rel_path)? {
            restore_head_entry_to_worktree(repo, rel_path, &entry)?;
        } else {
            remove_worktree_path(&repo_root.join(rel_path))?;
        }
    }
    Ok(())
}

fn drop_top_stash(repo: &gix::Repository, entry: &StashEntry) -> Result<()> {
    if entry.previous_oid.is_null() {
        repo.find_reference("refs/stash")?.delete()?;
        return Ok(());
    }
    update_stash_ref_to(repo, entry.previous_oid, "pop")?;
    Ok(())
}

fn checkout_branch_ref(
    repo: &gix::Repository,
    _branch_ref: &FullName,
    branch_name: &str,
) -> Result<()> {
    let repo_root = repo
        .workdir()
        .ok_or_else(|| anyhow!("Repository has no worktree"))?;
    // Let Git perform its normal two-tree checkout. It preserves unrelated staged and
    // unstaged edits, and rejects only paths whose contents would actually be lost
    // (including an untracked path that the destination branch would overwrite).
    run_git_cli(
        repo_root,
        &["checkout", "--quiet", branch_name],
        format!("Checked out {branch_name}"),
    )?;
    Ok(())
}

fn remove_worktree_path(path: &Path) -> Result<()> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err.into()),
    };
    if metadata.is_dir() {
        std::fs::remove_dir_all(path)?;
    } else {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

fn set_executable_bit(path: &Path, kind: gix::object::tree::EntryKind) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(path)?.permissions();
        let mode = if matches!(kind, gix::object::tree::EntryKind::BlobExecutable) {
            0o755
        } else {
            0o644
        };
        perms.set_mode(mode);
        std::fs::set_permissions(path, perms)?;
    }
    #[cfg(not(unix))]
    {
        let _ = (path, kind);
    }
    Ok(())
}

fn path_from_bstr(path: &gix::bstr::BStr) -> PathBuf {
    PathBuf::from(path.to_str_lossy().to_string())
}

fn tree_index_status_row(change: gix::diff::index::Change) -> GitStatusRow {
    let (path, source_path, kind) = match change {
        gix::diff::index::ChangeRef::Addition { location, .. } => {
            (path_from_bstr(&location), None, GitChangeKind::Added)
        }
        gix::diff::index::ChangeRef::Deletion { location, .. } => {
            (path_from_bstr(&location), None, GitChangeKind::Deleted)
        }
        gix::diff::index::ChangeRef::Modification {
            location,
            previous_entry_mode,
            entry_mode,
            ..
        } => {
            let kind = if previous_entry_mode != entry_mode {
                GitChangeKind::Rewritten
            } else {
                GitChangeKind::Modified
            };
            (path_from_bstr(&location), None, kind)
        }
        gix::diff::index::ChangeRef::Rewrite {
            source_location,
            location,
            copy,
            ..
        } => (
            path_from_bstr(&location),
            Some(path_from_bstr(&source_location)),
            if copy {
                GitChangeKind::Copied
            } else {
                GitChangeKind::Renamed
            },
        ),
    };
    GitStatusRow::File {
        path,
        source_path,
        kind,
        staged: true,
    }
}

fn index_worktree_status_row(change: gix::status::index_worktree::Item) -> Option<GitStatusRow> {
    use gix::status::index_worktree::{Item, iter::Summary};
    let path = path_from_bstr(change.rela_path());
    let source_path = match &change {
        Item::Rewrite { source, .. } => Some(path_from_bstr(source.rela_path())),
        _ => None,
    };
    let kind = match change.summary()? {
        Summary::Removed => GitChangeKind::Deleted,
        Summary::Added => GitChangeKind::Untracked,
        Summary::Modified | Summary::IntentToAdd => GitChangeKind::Modified,
        Summary::TypeChange => GitChangeKind::Rewritten,
        Summary::Renamed => GitChangeKind::Renamed,
        Summary::Copied => GitChangeKind::Copied,
        Summary::Conflict => GitChangeKind::Conflicted,
    };
    Some(GitStatusRow::File {
        path,
        source_path,
        kind,
        staged: false,
    })
}

fn display_change_path(path: &Path, source_path: Option<&Path>) -> String {
    match source_path {
        Some(source) => format!("{} -> {}", source.display(), path.display()),
        None => path.display().to_string(),
    }
}

fn kind_label(kind: GitChangeKind) -> &'static str {
    match kind {
        GitChangeKind::Added => "A",
        GitChangeKind::Modified => "M",
        GitChangeKind::Deleted => "D",
        GitChangeKind::Renamed => "R",
        GitChangeKind::Copied => "C",
        GitChangeKind::Rewritten => "T",
        GitChangeKind::Conflicted => "U",
        GitChangeKind::Untracked => "?",
    }
}

#[cfg(test)]
mod tests {
    use super::{append_rows_or_error, render_rows, visible_row_for_target, visible_row_indices};
    use crate::editor::{GitChangeKind, GitStatusRow, GitTarget};
    use anyhow::anyhow;
    use std::collections::HashSet;
    use std::path::PathBuf;

    #[test]
    fn render_rows_includes_section_counts_and_file_markers() {
        let text = render_rows(
            &[
                GitStatusRow::Header("Repository: /tmp/demo".to_string()),
                GitStatusRow::Section {
                    title: "Staged".to_string(),
                    count: 1,
                },
                GitStatusRow::File {
                    path: PathBuf::from("src/main.rs"),
                    source_path: None,
                    kind: GitChangeKind::Modified,
                    staged: true,
                },
            ],
            &HashSet::new(),
        );

        assert!(text.contains("Repository: /tmp/demo"));
        assert!(text.contains("Staged (1)"));
        assert!(text.contains("S M src/main.rs"));
    }

    #[test]
    fn visible_row_index_cache_skips_collapsed_section_contents() {
        let rows = vec![
            GitStatusRow::Header("header".to_string()),
            GitStatusRow::Section {
                title: "Large".to_string(),
                count: 2,
            },
            GitStatusRow::Message("hidden one".to_string()),
            GitStatusRow::Message("hidden two".to_string()),
            GitStatusRow::Section {
                title: "Next".to_string(),
                count: 1,
            },
            GitStatusRow::Message("visible".to_string()),
        ];
        let collapsed = HashSet::from(["Large".to_string()]);

        assert_eq!(visible_row_indices(&rows, &collapsed), vec![0, 1, 4, 5]);
    }

    #[test]
    fn semantic_target_survives_rows_inserted_before_it() {
        let target = GitTarget::File {
            path: PathBuf::from("keep.rs"),
            source_path: None,
            kind: GitChangeKind::Modified,
            staged: false,
        };
        let rows = vec![
            GitStatusRow::Header("new header".to_string()),
            GitStatusRow::Section {
                title: "Unstaged".to_string(),
                count: 2,
            },
            GitStatusRow::File {
                path: PathBuf::from("new.rs"),
                source_path: None,
                kind: GitChangeKind::Added,
                staged: false,
            },
            GitStatusRow::File {
                path: PathBuf::from("keep.rs"),
                source_path: None,
                kind: GitChangeKind::Added,
                staged: true,
            },
        ];
        assert_eq!(
            visible_row_for_target(&rows, &HashSet::new(), &target),
            Some(3)
        );
    }

    #[test]
    fn partial_section_failures_render_as_errors() {
        let mut rows = Vec::new();
        append_rows_or_error::<usize>(
            &mut rows,
            Err(anyhow!("reflog unreadable")),
            |_| unreachable!(),
        );
        assert_eq!(
            rows,
            vec![GitStatusRow::Error("reflog unreadable".to_string())]
        );
        assert!(render_rows(&rows, &HashSet::new()).contains("Error: reflog unreadable"));
    }
}
