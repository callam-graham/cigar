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

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Result, anyhow};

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
                if upstream.is_empty() || upstream.starts_with('-') {
                    return Err(anyhow!("Invalid rebase upstream"));
                }
                vec!["rebase", "--interactive", "--", upstream]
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
        let plan = AdvancedGitPlan::InteractiveRebase {
            upstream: "--exec=bad".into(),
        };
        assert!(plan.command(Path::new("/repo")).is_err());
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
