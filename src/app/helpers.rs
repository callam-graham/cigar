use super::commands::COMMANDS;
use super::*;

pub(super) fn command_candidates() -> Vec<Candidate> {
    COMMANDS
        .iter()
        .map(|entry| Candidate {
            label: entry.spec.name.to_string(),
            annotation: entry.spec.annotation.to_string(),
            action: CandidateAction::Command(entry.spec.id),
        })
        .collect()
}

pub(super) fn detect_git_branch(root: &Path) -> Option<String> {
    let output = ProcessCommand::new("git")
        .arg("-C")
        .arg(root)
        .arg("rev-parse")
        .arg("--abbrev-ref")
        .arg("HEAD")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let branch = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if branch.is_empty() {
        None
    } else {
        Some(branch)
    }
}

/// Describes what `HEAD` points at for confirmation prompts. `git rev-parse
/// --abbrev-ref HEAD` prints the literal `HEAD` when detached, which would
/// otherwise be shown as if it were a branch named "HEAD".
pub(super) fn describe_git_head(root: &Path) -> String {
    match detect_git_branch(root) {
        Some(branch) if branch != "HEAD" => branch,
        _ => match short_head_commit(root) {
            Some(id) => format!("(detached HEAD at {id})"),
            None => "(unborn HEAD)".to_string(),
        },
    }
}

/// Abbreviates a full object id for display. Object ids are hex, so slicing on
/// bytes is safe here.
pub(super) fn short_git_id(id: &str) -> &str {
    &id[..id.len().min(8)]
}

fn short_head_commit(root: &Path) -> Option<String> {
    let output = ProcessCommand::new("git")
        .arg("-C")
        .arg(root)
        .arg("rev-parse")
        .arg("--short")
        .arg("HEAD")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let id = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!id.is_empty()).then_some(id)
}

pub(super) fn fuzzy_match_score(candidate: &str, input: &str) -> Option<usize> {
    let needle: Vec<char> = input.chars().flat_map(|c| c.to_lowercase()).collect();
    if needle.is_empty() {
        return Some(0);
    }

    let hay: Vec<char> = candidate.chars().flat_map(|c| c.to_lowercase()).collect();
    let mut score = 0usize;
    let mut needle_idx = 0usize;
    let mut prev_match = 0usize;
    let mut first = true;

    for (i, ch) in hay.iter().enumerate() {
        if *ch != needle[needle_idx] {
            continue;
        }
        if first {
            score += i;
            first = false;
        } else {
            score += i.saturating_sub(prev_match).saturating_sub(1);
        }
        prev_match = i;
        needle_idx += 1;
        if needle_idx == needle.len() {
            return Some(score);
        }
    }
    None
}

pub(super) fn line_col_to_char(text: &Rope, line: usize, col: usize) -> usize {
    let line = line.min(text.len_lines().saturating_sub(1));
    let line_start = text.line_to_char(line);
    let line_end = crate::editor::line_content_end(text, line);
    line_start.saturating_add(col).min(line_end)
}

pub(super) fn char_col_to_utf16_col(text: &Rope, line: usize, col: usize) -> usize {
    let line = line.min(text.len_lines().saturating_sub(1));
    let line_start = text.line_to_char(line);
    let line_end = text.line_to_char(line + 1);
    let max_col = col.min(line_end.saturating_sub(line_start));
    let mut utf16_col = 0usize;
    for idx in line_start..(line_start + max_col) {
        let ch = text.char(idx);
        if crate::editor::is_line_break(ch) {
            break;
        }
        utf16_col += ch.len_utf16();
    }
    utf16_col
}

pub(super) fn utf16_col_to_char_col(text: &Rope, line: usize, utf16_col: usize) -> usize {
    let line = line.min(text.len_lines().saturating_sub(1));
    let line_start = text.line_to_char(line);
    let line_end = text.line_to_char(line + 1);
    let mut cur_utf16 = 0usize;
    let mut char_col = 0usize;
    for idx in line_start..line_end {
        let ch = text.char(idx);
        if crate::editor::is_line_break(ch) {
            break;
        }
        let next = cur_utf16 + ch.len_utf16();
        if next > utf16_col {
            break;
        }
        cur_utf16 = next;
        char_col += 1;
    }
    char_col
}

pub(super) fn line_utf16_col_to_char(text: &Rope, line: usize, utf16_col: usize) -> usize {
    let char_col = utf16_col_to_char_col(text, line, utf16_col);
    line_col_to_char(text, line, char_col)
}

pub(super) fn normalize_path(path: &Path, root: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    }
}

pub(super) fn generate_hints(count: usize) -> Vec<String> {
    let alphabet: Vec<char> = JUMP_ALPHABET.chars().collect();
    if count == 0 || alphabet.is_empty() {
        return Vec::new();
    }

    let base = alphabet.len();
    let mut hints = Vec::with_capacity(count);
    let mut n = 0usize;
    while hints.len() < count {
        let mut x = n;
        let mut chars = vec![alphabet[x % base]];
        x /= base;
        while x > 0 {
            chars.push(alphabet[x % base]);
            x /= base;
        }
        chars.reverse();
        hints.push(chars.into_iter().collect());
        n += 1;
    }
    hints
}

pub(super) fn language_id_for_path(path: &Path) -> &'static str {
    match path.extension().and_then(|ext| ext.to_str()) {
        Some("rs") => "rust",
        Some("json") => "json",
        Some("toml") => "toml",
        Some("md") => "markdown",
        Some("py") => "python",
        Some("js") | Some("mjs") | Some("cjs") | Some("jsx") => "javascript",
        Some("html") | Some("htm") | Some("xhtml") => "html",
        Some("xml") | Some("xsd") | Some("svg") => "xml",
        Some("ts") => "typescript",
        _ => "plaintext",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_column_round_trip_handles_surrogates() {
        let text = Rope::from_str("a😀b\n");
        let line = 0usize;
        let col = 2usize;
        let utf16 = char_col_to_utf16_col(&text, line, col);
        assert_eq!(utf16, 3);
        let back = utf16_col_to_char_col(&text, line, utf16);
        assert_eq!(back, col);
    }

    #[test]
    fn line_utf16_col_to_char_maps_to_char_index() {
        let text = Rope::from_str("a😀b\n");
        let idx = line_utf16_col_to_char(&text, 0, 3);
        assert_eq!(idx, 2);
    }
}
