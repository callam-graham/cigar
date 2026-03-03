use super::*;

pub(super) fn command_candidates() -> Vec<Candidate> {
    COMMANDS
        .iter()
        .map(|spec| Candidate {
            label: spec.name.to_string(),
            annotation: spec.annotation.to_string(),
            action: CandidateAction::Command(spec.id),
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
    let line_end = text.line_to_char(line + 1);
    (line_start + col).min(line_end)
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
        Some("js") => "javascript",
        Some("ts") => "typescript",
        _ => "plaintext",
    }
}
