//! Read-only git gutter markers for text buffers.
//!
//! Diffing runs on a background worker (see `AppEvent::GitGutterReady`); this
//! module only owns the git lookups and the diff-to-marker mapping so both can
//! be unit tested without an `App`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ropey::Rope;

use super::git_status::{DiffOp, diff_lines, gutter_baseline_text, split_lines};

/// Marker rendered in the gutter for one buffer line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GutterMark {
    Added,
    Modified,
    /// Lines were removed at this seam in the working copy.
    Deleted,
}

impl GutterMark {
    pub(crate) fn symbol(self) -> &'static str {
        match self {
            Self::Added => "+",
            Self::Modified => "~",
            Self::Deleted => "_",
        }
    }
}

/// Sparse map of zero-based buffer line to gutter marker.
pub(crate) type GutterMarks = HashMap<usize, GutterMark>;

/// Worktree root of the repository containing `path`, if any.
pub(crate) fn discover_repo_root(path: &Path) -> Option<PathBuf> {
    let start = if path.is_dir() { path } else { path.parent()? };
    let repo = gix::discover(start).ok()?;
    repo.workdir().map(Path::to_path_buf)
}

/// Computes gutter markers for `path` by diffing its git baseline against the
/// in-memory buffer text. Returns `None` when the file is not tracked, is
/// binary, or lives outside a repository, in which case no gutter is drawn.
///
/// This performs git object reads and must only be called off the UI thread.
/// Computes markers while optionally reusing a previously discovered worktree.
/// The root is returned even when the file is untracked, allowing subsequent
/// buffer revisions to avoid walking parent directories again.
pub(crate) fn compute_marks_in_repo(
    path: &Path,
    current: &Rope,
    known_repo_root: Option<&Path>,
) -> (Option<PathBuf>, Option<GutterMarks>) {
    let repo_root = known_repo_root
        .filter(|root| path.starts_with(root) && root.join(".git").exists())
        .map(Path::to_path_buf)
        .or_else(|| discover_repo_root(path));
    let Some(repo_root) = repo_root else {
        return (None, None);
    };
    let Ok(rel_path) = path.strip_prefix(&repo_root) else {
        return (Some(repo_root), None);
    };
    let marks = gutter_baseline_text(&repo_root, rel_path)
        .ok()
        .flatten()
        .map(|baseline| marks_from_texts(&baseline, &current.to_string()));
    (Some(repo_root), marks)
}

/// Diffs two texts line-wise and maps the result onto buffer line markers.
///
/// Identical leading and trailing lines can never carry a marker, so they are
/// stripped before diffing. That also keeps the quadratic LCS well under the
/// size guard in [`diff_lines`] for the localized edits a gutter cares about;
/// without it, any file over a few hundred lines would fall back to the
/// "delete everything, insert everything" path and light up every line.
pub(crate) fn marks_from_texts(baseline: &str, current: &str) -> GutterMarks {
    let old = split_lines(baseline);
    let new = split_lines(current);

    let mut head = 0usize;
    while head < old.len() && head < new.len() && old[head] == new[head] {
        head += 1;
    }
    let mut tail = 0usize;
    while tail < old.len() - head
        && tail < new.len() - head
        && old[old.len() - 1 - tail] == new[new.len() - 1 - tail]
    {
        tail += 1;
    }

    let old_mid = &old[head..old.len() - tail];
    let new_mid = &new[head..new.len() - tail];
    marks_from_ops(&diff_lines(old_mid, new_mid), head)
}

/// `offset` is the buffer line the diffed region starts at, so all marker line
/// numbers land in absolute buffer coordinates.
fn marks_from_ops(ops: &[DiffOp], offset: usize) -> GutterMarks {
    let mut marks = GutterMarks::new();
    let mut line = offset;
    let mut idx = 0usize;
    while idx < ops.len() {
        if matches!(ops[idx], DiffOp::Equal(_)) {
            line += 1;
            idx += 1;
            continue;
        }

        let mut deleted = 0usize;
        let mut inserted = 0usize;
        while idx < ops.len() {
            match ops[idx] {
                DiffOp::Delete(_) => deleted += 1,
                DiffOp::Insert(_) => inserted += 1,
                DiffOp::Equal(_) => break,
            }
            idx += 1;
        }

        if inserted == 0 {
            // Pure removal: flag the surviving line at the seam.
            let target = line.saturating_sub(1);
            marks.entry(target).or_insert(GutterMark::Deleted);
            continue;
        }

        let replaced = inserted.min(deleted);
        for nth in 0..inserted {
            let mark = if nth < replaced {
                GutterMark::Modified
            } else {
                GutterMark::Added
            };
            marks.insert(line + nth, mark);
        }
        line += inserted;
    }
    marks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unchanged_text_has_no_markers() {
        let marks = marks_from_texts("a\nb\nc\n", "a\nb\nc\n");
        assert!(marks.is_empty());
    }

    #[test]
    fn appended_lines_are_marked_as_added() {
        let marks = marks_from_texts("a\n", "a\nb\nc\n");
        assert_eq!(marks.get(&0), None);
        assert_eq!(marks.get(&1), Some(&GutterMark::Added));
        assert_eq!(marks.get(&2), Some(&GutterMark::Added));
    }

    #[test]
    fn replaced_line_is_marked_as_modified() {
        let marks = marks_from_texts("a\nb\nc\n", "a\nB\nc\n");
        assert_eq!(marks.get(&1), Some(&GutterMark::Modified));
        assert_eq!(marks.len(), 1);
    }

    #[test]
    fn removed_lines_flag_the_preceding_line() {
        let marks = marks_from_texts("a\nb\nc\n", "a\nc\n");
        assert_eq!(marks.get(&0), Some(&GutterMark::Deleted));
        assert_eq!(marks.get(&1), None);
    }

    #[test]
    fn removal_at_the_top_flags_the_first_line() {
        let marks = marks_from_texts("a\nb\n", "b\n");
        assert_eq!(marks.get(&0), Some(&GutterMark::Deleted));
    }

    #[test]
    fn growing_a_block_marks_modified_then_added() {
        let marks = marks_from_texts("a\nx\nb\n", "a\ny\nz\nb\n");
        assert_eq!(marks.get(&1), Some(&GutterMark::Modified));
        assert_eq!(marks.get(&2), Some(&GutterMark::Added));
        assert_eq!(marks.get(&3), None);
    }

    #[test]
    fn every_line_of_a_new_file_is_added() {
        let marks = marks_from_texts("", "a\nb\n");
        assert_eq!(marks.get(&0), Some(&GutterMark::Added));
        assert_eq!(marks.get(&1), Some(&GutterMark::Added));
    }

    #[test]
    fn a_local_edit_in_a_large_file_only_marks_the_edited_line() {
        // Both sides are far past the point where the raw LCS bails out
        // (`old.len() * new.len() > 200_000`), so this only stays precise
        // because identical head/tail lines are trimmed first.
        let baseline = (0..2000)
            .map(|idx| format!("line {idx}\n"))
            .collect::<String>();
        let current = baseline.replace("line 1000\n", "line 1000 edited\n");

        let marks = marks_from_texts(&baseline, &current);

        assert_eq!(marks.len(), 1);
        assert_eq!(marks.get(&1000), Some(&GutterMark::Modified));
    }

    #[test]
    fn an_insertion_in_a_large_file_marks_only_the_new_lines() {
        let baseline = (0..2000)
            .map(|idx| format!("line {idx}\n"))
            .collect::<String>();
        let current = baseline.replace("line 500\n", "line 500\nextra\n");

        let marks = marks_from_texts(&baseline, &current);

        assert_eq!(marks.len(), 1);
        assert_eq!(marks.get(&501), Some(&GutterMark::Added));
    }

    #[test]
    fn markers_carry_stable_single_width_symbols() {
        assert_eq!(GutterMark::Added.symbol(), "+");
        assert_eq!(GutterMark::Modified.symbol(), "~");
        assert_eq!(GutterMark::Deleted.symbol(), "_");
    }
}
