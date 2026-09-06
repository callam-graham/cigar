//! Focused Git workflow primitives used by the interactive app.
//!
//! Parsing and command planning live here so they are deterministic and easy
//! to test. Repository reads and command execution are dispatched by `App` on
//! its Git background workers.
//!
//! Step 7 intentionally stops short of full interactive UIs for submodules,
//! worktrees, interactive rebase, and three-way merge. [`AdvancedGitPlan`]
//! provides validated argv-only descriptions for future background callers;
//! it does not execute commands, open an editor, or manage rebase/merge state.
//! The descriptions are the exact argv Git accepts (for example
//! `git rebase --interactive <upstream>`), so a caller can spawn them as-is.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Result, anyhow};
use unicode_width::UnicodeWidthChar;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConflictChoice {
    Ours,
    Theirs,
    Current,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ConflictRegion {
    pub start_line: usize,
    pub separator_line: usize,
    pub end_line: usize,
}

pub(crate) fn conflict_regions(text: &str) -> Result<Vec<ConflictRegion>> {
    let lines = text.lines().collect::<Vec<_>>();
    let mut regions = Vec::new();
    let mut line = 0;
    while line < lines.len() {
        if !lines[line].starts_with("<<<<<<< ") {
            line += 1;
            continue;
        }
        let start_line = line;
        let separator_line = (start_line + 1..lines.len())
            .find(|idx| lines[*idx] == "=======")
            .ok_or_else(|| {
                anyhow!(
                    "Conflict starting on line {} has no separator",
                    start_line + 1
                )
            })?;
        let end_line = (separator_line + 1..lines.len())
            .find(|idx| lines[*idx].starts_with(">>>>>>> "))
            .ok_or_else(|| {
                anyhow!(
                    "Conflict starting on line {} has no end marker",
                    start_line + 1
                )
            })?;
        regions.push(ConflictRegion {
            start_line,
            separator_line,
            end_line,
        });
        line = end_line + 1;
    }
    Ok(regions)
}

pub(crate) fn has_conflict_markers(text: &str) -> bool {
    text.lines().any(|line| {
        line.starts_with("<<<<<<< ") || line == "=======" || line.starts_with(">>>>>>> ")
    })
}

pub(crate) fn resolve_conflict_at_line(
    text: &str,
    cursor_line: usize,
    choice: ConflictChoice,
) -> Result<(String, usize)> {
    let region = conflict_regions(text)?
        .into_iter()
        .find(|region| cursor_line >= region.start_line && cursor_line <= region.end_line)
        .ok_or_else(|| anyhow!("Cursor is not inside a conflict region"))?;
    let mut lines = text.split_inclusive('\n').collect::<Vec<_>>();
    let ours = lines[region.start_line + 1..region.separator_line].concat();
    let theirs = lines[region.separator_line + 1..region.end_line].concat();
    let replacement = match choice {
        ConflictChoice::Ours => ours,
        ConflictChoice::Theirs => theirs,
        // "Current" keeps the user's currently visible edits from both sides,
        // removing only Git's structural marker lines.
        ConflictChoice::Current => ours + &theirs,
    };
    lines.splice(region.start_line..=region.end_line, [replacement.as_str()]);
    Ok((lines.concat(), region.start_line))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BlameLine {
    pub commit: String,
    pub author: String,
    pub summary: String,
    pub source_line: usize,
    pub text: String,
}

/// Display width of each blame metadata column. Widths are terminal cells, not
/// bytes or `char`s, so a CJK author name occupies the same column as an ASCII
/// one.
pub(crate) const BLAME_COMMIT_WIDTH: usize = 8;
pub(crate) const BLAME_AUTHOR_WIDTH: usize = 18;
pub(crate) const BLAME_SUMMARY_WIDTH: usize = 24;
pub(crate) const BLAME_SEPARATOR: &str = " | ";

/// One blame row split into padded columns. Both the buffer text and the
/// rendered spans are built from this, so they cannot drift apart and the
/// cursor column keeps matching what is on screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BlameColumns {
    pub commit: String,
    pub author: String,
    pub summary: String,
    pub text: String,
}

impl BlameLine {
    /// True for Git's all-zero "not committed yet" blame hash.
    pub(crate) fn is_uncommitted(&self) -> bool {
        !self.commit.is_empty() && self.commit.chars().all(|ch| ch == '0')
    }

    pub(crate) fn short_commit(&self) -> &str {
        let end = self
            .commit
            .char_indices()
            .nth(BLAME_COMMIT_WIDTH)
            .map(|(idx, _)| idx)
            .unwrap_or(self.commit.len());
        &self.commit[..end]
    }

    pub(crate) fn columns(&self) -> BlameColumns {
        BlameColumns {
            commit: fit_display_width(self.short_commit(), BLAME_COMMIT_WIDTH),
            author: fit_display_width(&self.author, BLAME_AUTHOR_WIDTH),
            summary: fit_display_width(&self.summary, BLAME_SUMMARY_WIDTH),
            text: self.text.clone(),
        }
    }
}

impl BlameColumns {
    pub(crate) fn to_line(&self) -> String {
        let metadata = format!("{} {} {}", self.commit, self.author, self.summary);
        format!("{}{}{}", metadata, BLAME_SEPARATOR, self.text)
    }
}

pub(crate) fn blame_row_line(row: &BlameLine) -> String {
    row.columns().to_line()
}

/// Pads or truncates `value` to exactly `width` terminal cells. Truncation marks
/// the cut with `…`; a wide grapheme that would straddle the boundary is dropped
/// and the gap padded, so every column starts at the same screen cell.
fn fit_display_width(value: &str, width: usize) -> String {
    let mut out = String::new();
    let mut used = 0usize;
    let mut truncated = false;
    for ch in value.chars() {
        let ch_width = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + ch_width > width {
            truncated = true;
            break;
        }
        out.push(ch);
        used += ch_width;
    }
    if truncated && width > 0 {
        while used + 1 > width {
            let Some(ch) = out.pop() else {
                break;
            };
            used -= UnicodeWidthChar::width(ch).unwrap_or(0);
        }
        out.push('…');
        used += 1;
    }
    out.push_str(&" ".repeat(width.saturating_sub(used)));
    out
}

pub(crate) fn parse_blame_porcelain(output: &str) -> Result<Vec<BlameLine>> {
    let mut rows = Vec::new();
    let mut commit = String::new();
    let mut author = String::new();
    let mut summary = String::new();
    let mut source_line = 0usize;
    for line in output.lines() {
        if let Some(text) = line.strip_prefix('\t') {
            if commit.is_empty() {
                return Err(anyhow!("Malformed git blame output"));
            }
            rows.push(BlameLine {
                commit: commit.clone(),
                author: author.clone(),
                summary: summary.clone(),
                source_line,
                text: text.to_string(),
            });
            continue;
        }
        if let Some(value) = line.strip_prefix("author ") {
            author = value.to_string();
        } else if let Some(value) = line.strip_prefix("summary ") {
            summary = value.to_string();
        } else {
            let fields = line.split_whitespace().collect::<Vec<_>>();
            if fields.len() >= 3
                && fields[0].len() >= 8
                && fields[0].chars().all(|ch| ch.is_ascii_hexdigit())
            {
                commit = fields[0].to_string();
                source_line = fields[2].parse::<usize>().unwrap_or(1).saturating_sub(1);
                author.clear();
                summary.clear();
            }
        }
    }
    Ok(rows)
}

pub(crate) fn blame_file(repo_root: &Path, path: &Path) -> Result<Vec<BlameLine>> {
    let rel = path
        .strip_prefix(repo_root)
        .map_err(|_| anyhow!("File is outside repository"))?;
    let output = Command::new("git")
        .current_dir(repo_root)
        .args(["blame", "--line-porcelain", "--"])
        .arg(rel)
        .output()?;
    if !output.status.success() {
        return Err(anyhow!(
            "git blame failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    parse_blame_porcelain(&String::from_utf8(output.stdout)?)
}

#[allow(dead_code)] // Safe interface reserved for the explicitly deferred step-7 UIs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AdvancedGitPlan {
    ListSubmodules,
    ListWorktrees,
    InteractiveRebase {
        upstream: String,
    },
    ThreeWayMerge {
        base: PathBuf,
        ours: PathBuf,
        theirs: PathBuf,
    },
}

#[allow(dead_code)] // Exercised by tests until the deferred interactive UIs call it.
impl AdvancedGitPlan {
    /// Builds an argv-only command description. Callers must still run it on a
    /// background worker and apply the normal confirmation policy.
    pub(crate) fn command(&self, repo_root: &Path) -> Result<(PathBuf, Vec<String>)> {
        if !repo_root.is_absolute() {
            return Err(anyhow!("Repository root must be absolute"));
        }
        let args = match self {
            Self::ListSubmodules => vec!["submodule", "status", "--recursive"],
            Self::ListWorktrees => vec!["worktree", "list", "--porcelain"],
            Self::InteractiveRebase { upstream } => {
                validate_revision_argument(upstream, "rebase upstream")?;
                // `git rebase` takes the upstream as a plain positional argument.
                // It has no pathspec section, so a `--` separator here is not the
                // documented form; option injection is prevented by validating the
                // revision instead.
                vec!["rebase", "--interactive", upstream]
            }
            Self::ThreeWayMerge { base, ours, theirs } => {
                for path in [base, ours, theirs] {
                    if !path.is_absolute() {
                        return Err(anyhow!("Three-way merge paths must be absolute"));
                    }
                }
                vec![
                    "merge-file",
                    "--",
                    ours.to_str().ok_or_else(|| anyhow!("Non-UTF-8 path"))?,
                    base.to_str().ok_or_else(|| anyhow!("Non-UTF-8 path"))?,
                    theirs.to_str().ok_or_else(|| anyhow!("Non-UTF-8 path"))?,
                ]
            }
        };
        Ok((
            repo_root.to_path_buf(),
            args.into_iter().map(str::to_string).collect(),
        ))
    }
}

/// Rejects revisions Git would parse as an option or refuse outright. Callers
/// pass these straight to `git` as positional arguments, so anything starting
/// with `-` (or carrying whitespace/control characters) must not get through.
fn validate_revision_argument(value: &str, label: &str) -> Result<()> {
    if value.is_empty() {
        return Err(anyhow!("Invalid {label}: value is empty"));
    }
    if value.starts_with('-') {
        return Err(anyhow!("Invalid {label}: must not start with `-`"));
    }
    if value
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err(anyhow!(
            "Invalid {label}: must not contain whitespace or control characters"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_each_conflict_choice() {
        let text = "before\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> topic\nafter\n";
        assert_eq!(
            resolve_conflict_at_line(text, 2, ConflictChoice::Ours)
                .unwrap()
                .0,
            "before\nours\nafter\n"
        );
        assert_eq!(
            resolve_conflict_at_line(text, 2, ConflictChoice::Theirs)
                .unwrap()
                .0,
            "before\ntheirs\nafter\n"
        );
        assert_eq!(
            resolve_conflict_at_line(text, 2, ConflictChoice::Current)
                .unwrap()
                .0,
            "before\nours\ntheirs\nafter\n"
        );
    }

    #[test]
    fn structured_plans_reject_option_injection() {
        for upstream in ["--exec=bad", "-i", "", "--", "main topic", "main\nrm"] {
            let plan = AdvancedGitPlan::InteractiveRebase {
                upstream: upstream.into(),
            };
            assert!(
                plan.command(Path::new("/repo")).is_err(),
                "expected {upstream:?} to be rejected"
            );
        }
    }

    #[test]
    fn interactive_rebase_emits_the_documented_git_argv() {
        let plan = AdvancedGitPlan::InteractiveRebase {
            upstream: "origin/main".into(),
        };
        let (root, args) = plan.command(Path::new("/repo")).expect("plan");

        assert_eq!(root, Path::new("/repo"));
        // `git rebase` has no pathspec section: a `--` separator before the
        // upstream is not the documented form Git accepts here.
        assert_eq!(args, ["rebase", "--interactive", "origin/main"]);

        let relative = AdvancedGitPlan::InteractiveRebase {
            upstream: "HEAD~2".into(),
        };
        assert!(relative.command(Path::new("/repo")).is_ok());
    }

    #[test]
    fn interactive_rebase_argv_runs_against_a_real_repository() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("cigar-rebase-{nanos}"));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let git = |args: &[&str]| {
            let output = Command::new("git")
                .current_dir(&dir)
                .args(args)
                .env("GIT_AUTHOR_NAME", "Cigar Test")
                .env("GIT_AUTHOR_EMAIL", "cigar@example.com")
                .env("GIT_COMMITTER_NAME", "Cigar Test")
                .env("GIT_COMMITTER_EMAIL", "cigar@example.com")
                .env("GIT_SEQUENCE_EDITOR", "true")
                .env("GIT_EDITOR", "true")
                .output()
                .expect("git");
            let stderr = String::from_utf8_lossy(&output.stderr).to_string();
            (output.status.success(), stderr)
        };
        git(&["init", "-q"]);
        git(&["commit", "-q", "--allow-empty", "-m", "first"]);
        git(&["commit", "-q", "--allow-empty", "-m", "second"]);

        let plan = AdvancedGitPlan::InteractiveRebase {
            upstream: "HEAD~1".into(),
        };
        let (_, args) = plan.command(&dir).expect("plan");
        let argv = args.iter().map(String::as_str).collect::<Vec<_>>();
        let (ok, stderr) = git(&argv);

        assert!(ok, "git {args:?} failed: {stderr}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_incomplete_conflict_markers() {
        assert!(has_conflict_markers("left\n=======\nright\n"));
        assert!(conflict_regions("<<<<<<< HEAD\nleft\n").is_err());
    }

    #[test]
    fn parses_line_porcelain_blame() {
        let output = concat!(
            "0123456789abcdef0123456789abcdef01234567 4 9 1\n",
            "author Ada Lovelace\n",
            "summary Explain the engine\n",
            "\tlet engine = build();\n",
        );
        assert_eq!(
            parse_blame_porcelain(output).unwrap(),
            vec![BlameLine {
                commit: "0123456789abcdef0123456789abcdef01234567".to_string(),
                author: "Ada Lovelace".to_string(),
                summary: "Explain the engine".to_string(),
                source_line: 8,
                text: "let engine = build();".to_string(),
            }]
        );
    }

    fn blame_row(author: &str, summary: &str) -> BlameLine {
        BlameLine {
            commit: "0123456789abcdef0123456789abcdef01234567".to_string(),
            author: author.to_string(),
            summary: summary.to_string(),
            source_line: 0,
            text: "let engine = build();".to_string(),
        }
    }

    fn width(value: &str) -> usize {
        unicode_width::UnicodeWidthStr::width(value)
    }

    fn metadata_width(line: &str) -> usize {
        let (metadata, _) = line.split_once(BLAME_SEPARATOR).expect("separator");
        width(metadata)
    }

    #[test]
    fn blame_columns_align_by_terminal_width_not_bytes() {
        let ascii = blame_row("Ada", "Explain the engine");
        let wide = blame_row("中文作者名", "宽字符摘要");
        let ascii_columns = ascii.columns();
        let wide_columns = wide.columns();

        assert_eq!(ascii_columns.commit, "01234567");
        assert_eq!(width(&ascii_columns.author), BLAME_AUTHOR_WIDTH);
        assert_eq!(width(&wide_columns.author), BLAME_AUTHOR_WIDTH);
        assert_eq!(width(&ascii_columns.summary), BLAME_SUMMARY_WIDTH);
        assert_eq!(width(&wide_columns.summary), BLAME_SUMMARY_WIDTH);

        // The code column starts at the same screen cell on both rows.
        let ascii_line = blame_row_line(&ascii);
        let wide_line = blame_row_line(&wide);
        assert_eq!(metadata_width(&ascii_line), metadata_width(&wide_line));
        assert!(ascii_line.ends_with("let engine = build();"));
    }

    #[test]
    fn blame_columns_truncate_overlong_metadata_to_one_cell_marker() {
        let author = "A Very Long Author Name That Overflows";
        let summary = "A summary that runs well past the reserved column";
        let columns = blame_row(author, summary).columns();

        assert!(columns.author.ends_with('…'));
        assert!(columns.summary.ends_with('…'));
        assert_eq!(width(&columns.author), BLAME_AUTHOR_WIDTH);
        assert_eq!(width(&columns.summary), BLAME_SUMMARY_WIDTH);
    }

    #[test]
    fn blame_rows_report_uncommitted_lines() {
        let mut row = BlameLine {
            commit: "0".repeat(40),
            author: "Not Committed Yet".to_string(),
            summary: "Version of tracked.txt in the worktree".to_string(),
            source_line: 0,
            text: "draft".to_string(),
        };
        assert!(row.is_uncommitted());
        assert_eq!(row.short_commit(), "00000000");
        row.commit = "0123456789abcdef".to_string();
        assert!(!row.is_uncommitted());
    }

    #[test]
    fn advanced_plans_are_argv_only_and_validate_paths() {
        assert_eq!(
            AdvancedGitPlan::ListSubmodules
                .command(Path::new("/repo"))
                .unwrap()
                .1,
            ["submodule", "status", "--recursive"]
        );
        assert_eq!(
            AdvancedGitPlan::ListWorktrees
                .command(Path::new("/repo"))
                .unwrap()
                .1,
            ["worktree", "list", "--porcelain"]
        );
        let merge = AdvancedGitPlan::ThreeWayMerge {
            base: "/tmp/base".into(),
            ours: "/tmp/ours".into(),
            theirs: "/tmp/theirs".into(),
        };
        assert_eq!(
            merge.command(Path::new("/repo")).unwrap().1[0],
            "merge-file"
        );
        assert!(merge.command(Path::new("repo")).is_err());
    }
}
