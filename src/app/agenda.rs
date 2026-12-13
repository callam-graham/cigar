use std::fs;
use std::path::PathBuf;

use anyhow::{Result, anyhow};
use time::{Date, Duration, Month, OffsetDateTime};

use super::*;
use crate::editor::{
    AgendaLink, AgendaPriority, AgendaRow, AgendaState, AgendaTask, AgendaView, Buffer, MajorMode,
};
use crate::file_io::{DiskSnapshot, changed_on_disk, write_file};

const AGENDA_FILE_NAME: &str = "agenda.md";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PendingAgendaAction {
    Open,
    Capture,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AgendaEditKind {
    Description,
    DueDate,
    Category,
}

#[derive(Clone, Debug)]
pub(super) struct PendingAgendaCapture {
    pub description: String,
    pub due_date: Option<String>,
    pub category: String,
    pub priority: AgendaPriority,
    pub link: Option<AgendaLink>,
}

#[derive(Clone, Debug)]
pub(super) struct PendingAgendaEdit {
    /// The task as it was displayed when the edit started.
    pub task: AgendaTask,
    pub kind: AgendaEditKind,
}

enum AgendaChange {
    ToggleDone,
    Description(String),
    DueDate(Option<String>),
    Category(String),
}

#[derive(Clone, Debug)]
pub(crate) struct CalendarPopupState {
    pub selected: Date,
    pub today: Date,
}

pub(super) fn agenda_priorities() -> &'static [&'static str] {
    &["neutral", "high", "low"]
}

pub(crate) fn agenda_priority_label(priority: AgendaPriority) -> &'static str {
    match priority {
        AgendaPriority::Low => "low",
        AgendaPriority::Neutral => "neutral",
        AgendaPriority::High => "high",
    }
}

pub(super) fn parse_agenda_priority(value: &str) -> Option<AgendaPriority> {
    match value.trim().to_ascii_lowercase().as_str() {
        "low" => Some(AgendaPriority::Low),
        "neutral" => Some(AgendaPriority::Neutral),
        "high" => Some(AgendaPriority::High),
        _ => None,
    }
}

pub(super) fn agenda_home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .or_else(|| {
                let drive = std::env::var_os("HOMEDRIVE")?;
                let path = std::env::var_os("HOMEPATH")?;
                Some(PathBuf::from(drive).join(path))
            })
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME").map(PathBuf::from)
    }
}

pub(super) fn notes_directory() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("CIGAR_NOTES_DIR") {
        return Some(PathBuf::from(path));
    }
    #[cfg(windows)]
    {
        agenda_home_dir().map(|home| home.join("Notes"))
    }
    #[cfg(not(windows))]
    {
        agenda_home_dir().map(|home| home.join("Documents").join("Notes"))
    }
}

pub(super) fn agenda_file_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("CIGAR_AGENDA_PATH") {
        return Some(PathBuf::from(path));
    }
    #[cfg(windows)]
    {
        notes_directory().map(|dir| dir.join(AGENDA_FILE_NAME))
    }
    #[cfg(not(windows))]
    {
        agenda_home_dir().map(|home| home.join("Documents").join(AGENDA_FILE_NAME))
    }
}

pub(super) fn agenda_priority_sort_key(priority: AgendaPriority) -> usize {
    match priority {
        AgendaPriority::High => 0,
        AgendaPriority::Neutral => 1,
        AgendaPriority::Low => 2,
    }
}

pub(super) fn render_agenda_summary_line(task: &AgendaTask) -> String {
    let due = task.due_date.as_deref().unwrap_or("-");
    let priority = agenda_priority_label(task.priority);
    let category = if task.category.is_empty() {
        "-"
    } else {
        task.category.as_str()
    };
    let link = task
        .link
        .as_ref()
        .map(render_agenda_link_label)
        .unwrap_or_else(|| "-".to_string());
    let status = if task.done { "[x]" } else { "[ ]" };
    format!(
        "{status} {due:<10}  {priority:<7}  {:<13}  {}  [{}]",
        category, task.description, link
    )
}

pub(crate) fn render_agenda_link_label(link: &AgendaLink) -> String {
    let name = link
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .map(ToString::to_string)
        .unwrap_or_else(|| link.path.to_string_lossy().into_owned());
    match (link.line_start, link.line_end) {
        (Some(start), Some(end)) if start != end => format!("{name}:{}-{}", start + 1, end + 1),
        (Some(start), _) => format!("{name}:{}", start + 1),
        _ => name,
    }
}

pub(super) fn parse_agenda_tasks(text: &str) -> Vec<AgendaTask> {
    text.lines()
        .enumerate()
        .filter_map(|(line_idx, line)| parse_agenda_task_line(line_idx, line))
        .collect()
}

fn parse_agenda_task_line(line_idx: usize, line: &str) -> Option<AgendaTask> {
    let (done, rest) = if let Some(rest) = line.strip_prefix("- [ ] ") {
        (false, rest)
    } else if let Some(rest) = line.strip_prefix("- [x] ") {
        (true, rest)
    } else {
        return None;
    };

    let mut parts = split_agenda_fields(rest).into_iter();
    let description = unescape_agenda_field(parts.next()?.trim());
    if description.is_empty() {
        return None;
    }

    let mut created_at = String::new();
    let mut due_date = None;
    let mut category = String::new();
    let mut priority = AgendaPriority::Neutral;
    let mut link = None;

    for part in parts {
        let Some((key, value)) = part.split_once(':') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = unescape_agenda_field(value.trim());
        match key.as_str() {
            "created" => created_at = value,
            "due" if !value.is_empty() && value != "-" => due_date = Some(value),
            "category" if !value.is_empty() && value != "-" => category = value,
            "priority" => {
                if let Some(parsed) = parse_agenda_priority(&value) {
                    priority = parsed;
                }
            }
            "link" if !value.is_empty() && value != "-" => {
                link = parse_agenda_link(&value);
            }
            _ => {}
        }
    }

    Some(AgendaTask {
        source_line: line_idx,
        description,
        created_at,
        due_date,
        category,
        priority,
        link,
        done,
    })
}

pub(super) fn serialize_agenda_task(task: &AgendaTask) -> String {
    let status = if task.done { 'x' } else { ' ' };
    let due = task.due_date.as_deref().unwrap_or("-");
    let category = if task.category.is_empty() {
        "-"
    } else {
        task.category.as_str()
    };
    let link = task
        .link
        .as_ref()
        .map(serialize_agenda_link)
        .unwrap_or_else(|| "-".to_string());
    format!(
        "- [{status}] {} | created:{} | due:{} | category:{} | priority:{} | link:{}",
        escape_agenda_field(&task.description),
        escape_agenda_field(&task.created_at),
        escape_agenda_field(due),
        escape_agenda_field(category),
        agenda_priority_label(task.priority),
        escape_agenda_field(&link)
    )
}

pub(super) fn serialize_agenda_link(link: &AgendaLink) -> String {
    match (link.line_start, link.line_end) {
        (Some(start), Some(end)) if start != end => {
            format!("{}#L{}-L{}", link.path.display(), start + 1, end + 1)
        }
        (Some(start), _) => format!("{}#L{}", link.path.display(), start + 1),
        _ => link.path.display().to_string(),
    }
}

fn parse_agenda_link(value: &str) -> Option<AgendaLink> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let (path_text, fragment) = if let Some((path, fragment)) = value.rsplit_once("#L") {
        (path, Some(fragment))
    } else {
        (value, None)
    };
    let path = PathBuf::from(path_text);
    let (line_start, line_end) = match fragment {
        Some(fragment) => parse_agenda_link_fragment(fragment)?,
        None => (None, None),
    };
    Some(AgendaLink {
        path,
        line_start,
        line_end,
    })
}

fn split_agenda_fields(input: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == ' ' && chars.peek() == Some(&'|') {
            let mut clone = chars.clone();
            clone.next();
            if clone.peek() == Some(&' ') {
                chars.next();
                chars.next();
                parts.push(current);
                current = String::new();
                continue;
            }
        }
        current.push(ch);
    }
    parts.push(current);
    parts
}

fn escape_agenda_field(value: &str) -> String {
    let mut escaped = String::new();
    for ch in value.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '|' => escaped.push_str("\\|"),
            // A task is one line; pasted text can contain breaks.
            '\r' | '\n' => escaped.push(' '),
            _ => escaped.push(ch),
        }
    }
    escaped
}

fn unescape_agenda_field(value: &str) -> String {
    let mut out = String::new();
    let mut escaped = false;
    for ch in value.chars() {
        if escaped {
            out.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else {
            out.push(ch);
        }
    }
    if escaped {
        out.push('\\');
    }
    out
}

fn parse_agenda_link_fragment(fragment: &str) -> Option<(Option<usize>, Option<usize>)> {
    if let Some((start, end)) = fragment.split_once("-L") {
        let start = start.trim().parse::<usize>().ok()?.saturating_sub(1);
        let end = end.trim().parse::<usize>().ok()?.saturating_sub(1);
        Some((Some(start), Some(end.max(start))))
    } else {
        let start = fragment.trim().parse::<usize>().ok()?.saturating_sub(1);
        Some((Some(start), Some(start)))
    }
}

pub(super) fn today_ymd() -> String {
    format_agenda_date(current_local_date())
}

pub(super) fn current_note_filename() -> String {
    let now = OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc());
    format!(
        "{:04}-{:02}-{:02}-{:02}-{:02}-{:02}.md",
        now.year(),
        now.month() as u8,
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    )
}

pub(super) fn current_note_created_at() -> String {
    let now = OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc());
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        now.year(),
        now.month() as u8,
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    )
}

pub(super) fn note_filename_with_title(title: Option<&str>) -> String {
    let base = current_note_filename();
    let stem = base.strip_suffix(".md").unwrap_or(base.as_str());
    let suffix = title
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map(slugify_note_title)
        .filter(|slug| !slug.is_empty());
    match suffix {
        Some(slug) => format!("{stem}-{slug}.md"),
        None => format!("{stem}.md"),
    }
}

pub(super) fn new_note_template(title: Option<&str>, created_at: &str) -> String {
    let mut lines = vec!["---".to_string(), format!("created: {created_at}")];
    if let Some(title) = title.map(str::trim).filter(|title| !title.is_empty()) {
        lines.push(format!("title: {title}"));
    }
    lines.push("tags: []".to_string());
    lines.push("---".to_string());
    lines.push(String::new());
    if let Some(title) = title.map(str::trim).filter(|title| !title.is_empty()) {
        lines.push(format!("# {title}"));
        lines.push(String::new());
    }
    lines.join("\n")
}

fn slugify_note_title(title: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = false;
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash {
            slug.push('-');
            last_dash = true;
        }
    }
    slug.trim_matches('-').to_string()
}

pub(super) fn current_local_date() -> Date {
    OffsetDateTime::now_local()
        .unwrap_or_else(|_| OffsetDateTime::now_utc())
        .date()
}

pub(crate) fn format_agenda_date(date: Date) -> String {
    format!(
        "{:04}-{:02}-{:02}",
        date.year(),
        date.month() as u8,
        date.day()
    )
}

pub(super) fn parse_agenda_date(value: &str) -> Option<Date> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let mut parts = value.split('-');
    let (Some(year), Some(month), Some(day), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    let year = year.parse::<i32>().ok()?;
    let month = month.parse::<u8>().ok()?;
    let day = day.parse::<u8>().ok()?;
    let month = Month::try_from(month).ok()?;
    Date::from_calendar_date(year, month, day).ok()
}

pub(super) fn validate_agenda_date(value: &str) -> bool {
    let value = value.trim();
    if value.is_empty() {
        return true;
    }
    parse_agenda_date(value).is_some()
}

fn filtered_agenda_tasks(mut tasks: Vec<AgendaTask>) -> Vec<AgendaTask> {
    tasks.retain(|task| !task.done);
    tasks.sort_by(|a, b| {
        a.category
            .cmp(&b.category)
            .then_with(|| match (&a.due_date, &b.due_date) {
                (Some(a), Some(b)) => a.cmp(b),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            })
            .then_with(|| {
                agenda_priority_sort_key(a.priority).cmp(&agenda_priority_sort_key(b.priority))
            })
            .then_with(|| a.description.cmp(&b.description))
    });
    tasks
}

fn agenda_rows(tasks: Vec<AgendaTask>) -> Vec<AgendaRow> {
    if tasks.is_empty() {
        return Vec::new();
    }
    let mut rows = Vec::new();
    let mut current_category = None::<String>;
    for task in tasks {
        if current_category.as_deref() != Some(task.category.as_str()) {
            current_category = Some(task.category.clone());
            rows.push(AgendaRow::Header(task.category.clone()));
        }
        rows.push(AgendaRow::Task(task));
    }
    rows
}

fn current_week_view() -> AgendaView {
    let today = current_local_date();
    AgendaView::Weekly {
        week_start: today - Duration::days(i64::from(today.weekday().number_days_from_monday())),
    }
}

fn agenda_view_rows(tasks: Vec<AgendaTask>, view: &AgendaView, today: Date) -> Vec<AgendaRow> {
    let AgendaView::Weekly { week_start } = view else {
        return agenda_rows(tasks);
    };
    let mut days: [Vec<AgendaTask>; 7] = Default::default();
    for task in tasks {
        let Some(due) = task.due_date.as_deref().and_then(parse_agenda_date) else {
            continue;
        };
        let offset = (due - *week_start).whole_days();
        if (0..7).contains(&offset) {
            days[offset as usize].push(task);
        }
    }
    let mut rows = Vec::new();
    for (offset, mut tasks) in days.into_iter().enumerate() {
        let date = *week_start + Duration::days(offset as i64);
        let marker = if date == today { " (today)" } else { "" };
        rows.push(AgendaRow::Header(format!(
            "{} {}{marker}",
            date.weekday(),
            format_agenda_date(date),
        )));
        tasks.sort_by(|a, b| {
            agenda_priority_sort_key(a.priority)
                .cmp(&agenda_priority_sort_key(b.priority))
                .then_with(|| a.category.cmp(&b.category))
                .then_with(|| a.description.cmp(&b.description))
        });
        rows.extend(tasks.into_iter().map(AgendaRow::Task));
    }
    rows
}

fn agenda_summary_text(rows: &[AgendaRow]) -> String {
    if rows.is_empty() {
        "(no pending tasks)".to_string()
    } else {
        rows.iter()
            .map(|row| match row {
                AgendaRow::Header(category) => format!("{category}:"),
                AgendaRow::Task(task) => render_agenda_summary_line(task),
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Finds the line that now holds `task`. Lines can be added or removed after the
/// agenda was displayed, so the remembered position is only a hint and a
/// different task is never accepted in its place.
fn locate_agenda_task(text: &str, task: &AgendaTask) -> Option<usize> {
    let same = |candidate: &AgendaTask| {
        *candidate
            == AgendaTask {
                source_line: candidate.source_line,
                ..task.clone()
            }
    };
    let matches = parse_agenda_tasks(text)
        .into_iter()
        .filter(same)
        .map(|candidate| candidate.source_line)
        .collect::<Vec<_>>();
    matches
        .iter()
        .find(|line| **line == task.source_line)
        .or_else(|| matches.first())
        .copied()
}

/// Applies `change` to one task line, leaving every other line, every other
/// field and the line endings exactly as written.
fn change_agenda_line(text: &str, source_line: usize, change: &AgendaChange) -> String {
    text.split_inclusive('\n')
        .enumerate()
        .map(|(index, line)| {
            if index != source_line {
                return line.to_string();
            }
            let body = line.trim_end_matches(['\r', '\n']);
            let ending = &line[body.len()..];
            format!("{}{ending}", change_agenda_task(body, change))
        })
        .collect()
}

fn change_agenda_task(line: &str, change: &AgendaChange) -> String {
    // Every task line starts with `- [ ] ` or `- [x] `.
    let (checkbox, rest) = line.split_at("- [ ] ".len());
    if matches!(change, AgendaChange::ToggleDone) {
        let toggled = if checkbox == "- [ ] " {
            "- [x] "
        } else {
            "- [ ] "
        };
        return format!("{toggled}{rest}");
    }
    let mut fields = split_agenda_fields(rest);
    match change {
        AgendaChange::ToggleDone => {}
        AgendaChange::Description(description) => fields[0] = escape_agenda_field(description),
        AgendaChange::DueDate(due) => {
            set_agenda_field(&mut fields, "due", due.as_deref().unwrap_or("-"));
        }
        AgendaChange::Category(category) if category.is_empty() => {
            set_agenda_field(&mut fields, "category", "-");
        }
        AgendaChange::Category(category) => set_agenda_field(&mut fields, "category", category),
    }
    format!("{checkbox}{}", fields.join(" | "))
}

fn set_agenda_field(fields: &mut Vec<String>, name: &str, value: &str) {
    let description = fields.remove(0);
    let is_field = |field: &String| {
        field
            .split_once(':')
            .is_some_and(|(key, _)| key.trim().eq_ignore_ascii_case(name))
    };
    let position = fields.iter().position(is_field).unwrap_or(fields.len());
    fields.retain(|field| !is_field(field));
    fields.insert(position, format!("{name}:{}", escape_agenda_field(value)));
    fields.insert(0, description);
}

impl App {
    /// The agenda as it should be shown and edited: an open text buffer wins over
    /// the file, unless the file has changed underneath it.
    fn read_agenda_text(&mut self, path: &Path) -> Result<String> {
        let Some(idx) = self
            .editor
            .find_buffer_by_path(path)
            .filter(|idx| self.editor.buffers[*idx].is_text_mode())
        else {
            return Ok(fs::read_to_string(path)?);
        };
        self.reload_if_unmodified(idx);
        let buffer = &self.editor.buffers[idx];
        if buffer.dirty && changed_on_disk(path, buffer.disk.as_ref(), &buffer.text) {
            return Err(anyhow!(
                "it changed on disk and its buffer has unsaved edits; save or reload that buffer first"
            ));
        }
        Ok(buffer.text.to_string())
    }

    fn write_agenda_text(&mut self, path: &Path, text: String) -> Result<()> {
        write_file(path, text.as_bytes())?;
        if let Some(idx) = self.editor.find_buffer_by_path(path)
            && self.editor.buffers[idx].is_text_mode()
        {
            let contents = Rope::from_str(&text);
            if let Some(disk) = DiskSnapshot::written(path, contents.clone()) {
                self.set_buffer_to_disk(idx, disk, contents);
            }
        }
        self.invalidate_project_search_cache();
        self.lsp.did_save(path, Some(text));
        Ok(())
    }

    /// Writes one change to the agenda file and returns the task's current line.
    fn change_task(&mut self, task: &AgendaTask, change: &AgendaChange) -> Result<usize> {
        let path = self
            .current_agenda_state()
            .map(|state| state.agenda_path.clone())
            .ok_or_else(|| anyhow!("no agenda task is selected"))?;
        let text = self.read_agenda_text(&path)?;
        let line = locate_agenda_task(&text, task)
            .ok_or_else(|| anyhow!("the task changed in {}; press g to refresh", path.display()))?;
        self.write_agenda_text(&path, change_agenda_line(&text, line, change))?;
        Ok(line)
    }

    pub(super) fn current_agenda_state(&self) -> Option<&AgendaState> {
        match &self.editor.current().major_mode {
            MajorMode::Agenda(state) => Some(state),
            _ => None,
        }
    }

    fn current_agenda_task(&self) -> Option<&AgendaTask> {
        let row = self.editor.current().line_col().0;
        let state = self.current_agenda_state()?;
        match state.rows.get(row)? {
            AgendaRow::Task(task) => Some(task),
            AgendaRow::Header(_) => None,
        }
    }

    fn find_agenda_buffer_index(&self) -> Option<usize> {
        self.editor
            .buffers
            .iter()
            .position(|buffer| buffer.is_agenda_mode())
    }

    pub(super) fn agenda_categories_candidates(&self) -> Vec<Candidate> {
        self.user_config
            .agenda_categories()
            .into_iter()
            .map(|category| Candidate {
                label: category.clone(),
                annotation: "category".to_string(),
                action: CandidateAction::Theme(category),
            })
            .collect()
    }

    pub(super) fn agenda_priority_candidates(&self) -> Vec<Candidate> {
        agenda_priorities()
            .iter()
            .map(|priority| Candidate {
                label: (*priority).to_string(),
                annotation: "priority".to_string(),
                action: CandidateAction::Theme((*priority).to_string()),
            })
            .collect()
    }

    pub(super) fn open_agenda_command(&mut self) {
        self.ensure_agenda_file(PendingAgendaAction::Open);
    }

    pub(super) fn capture_agenda_command(&mut self) {
        self.ensure_agenda_file(PendingAgendaAction::Capture);
    }

    fn ensure_agenda_file(&mut self, action: PendingAgendaAction) {
        let Some(path) = agenda_file_path() else {
            self.status = "Home directory is not available".to_string();
            return;
        };
        if path.exists() {
            match action {
                PendingAgendaAction::Open => {
                    let _ = self.open_agenda_summary(None, true);
                }
                PendingAgendaAction::Capture => {
                    self.start_agenda_capture();
                }
            }
            return;
        }
        self.pending_agenda = Some(PendingAgendaState::Create(action));
        self.focus = Focus::Minibuffer(MinibufferMode::ConfirmCreateAgenda);
        self.minibuffer.prompt = format!("Create {}? (y/n) ", path.display());
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status = "Type y to create or n to cancel".to_string();
    }

    pub(super) fn resolve_create_agenda_confirmation(&mut self, create: bool) {
        let action = match self.pending_agenda.take() {
            Some(PendingAgendaState::Create(action)) => Some(action),
            _ => None,
        };
        let Some(path) = agenda_file_path() else {
            self.status = "Home directory is not available".to_string();
            self.focus = Focus::Editor;
            return;
        };
        if !create {
            self.status = "Agenda creation cancelled".to_string();
            self.focus = Focus::Editor;
            return;
        }
        if let Some(parent) = path.parent()
            && let Err(err) = fs::create_dir_all(parent)
        {
            self.status = format!("Failed to create {}: {err}", parent.display());
            self.focus = Focus::Editor;
            return;
        }
        if let Err(err) = self.fs.create_file(&path) {
            self.status = format!("Failed to create {}: {err}", path.display());
            self.focus = Focus::Editor;
            return;
        }
        match action.unwrap_or(PendingAgendaAction::Open) {
            PendingAgendaAction::Open => {
                let _ = self.open_agenda_summary(None, true);
            }
            PendingAgendaAction::Capture => {
                self.start_agenda_capture();
            }
        }
    }

    fn open_agenda_summary(
        &mut self,
        selected_source_line: Option<usize>,
        focus_editor: bool,
    ) -> Result<()> {
        let path = agenda_file_path().ok_or_else(|| anyhow!("Home directory is not available"))?;
        let text = self.read_agenda_text(&path)?;
        let view = self
            .find_agenda_buffer_index()
            .and_then(|idx| match &self.editor.buffers[idx].major_mode {
                MajorMode::Agenda(state) => Some(state.view.clone()),
                _ => None,
            })
            .unwrap_or_else(current_week_view);
        let rows = agenda_view_rows(
            filtered_agenda_tasks(parse_agenda_tasks(&text)),
            &view,
            current_local_date(),
        );
        let display_text = agenda_summary_text(&rows);
        let idx = if let Some(existing) = self.find_agenda_buffer_index() {
            existing
        } else {
            let id = self.editor.alloc_id();
            self.editor.add_buffer(Buffer::agenda(
                id,
                path.clone(),
                rows.clone(),
                display_text.clone(),
            ))
        };

        let selected_row = selected_source_line
            .and_then(|source_line| {
                rows.iter().position(
                    |row| matches!(row, AgendaRow::Task(task) if task.source_line == source_line),
                )
            })
            .or_else(|| {
                rows.iter()
                    .position(|row| matches!(row, AgendaRow::Task(_)))
            })
            .unwrap_or(0);
        let buffer = &mut self.editor.buffers[idx];
        buffer.name = match &view {
            AgendaView::Weekly { week_start } => {
                format!("*agenda: week of {}*", format_agenda_date(*week_start))
            }
            AgendaView::Global => "*agenda: global*".to_string(),
        };
        buffer.path = None;
        buffer.major_mode = MajorMode::Agenda(AgendaState {
            agenda_path: path,
            rows,
            view,
        });
        buffer.text = Rope::from_str(&display_text);
        let row = selected_row.min(buffer.text.len_lines().saturating_sub(1));
        buffer.cursor = buffer.text.line_to_char(row);
        buffer.clear_selection();
        buffer.clear_secondary_cursors();
        buffer.dirty = false;
        buffer.text_revision = buffer.text_revision.saturating_add(1);
        self.switch_current_buffer(idx, true);
        self.set_active_viewport_top(0);
        self.set_active_viewport_left(0);
        self.ensure_cursor_visible();
        self.status =
            "Agenda refreshed | v weekly/global | [ previous week | ] next week | . this week"
                .to_string();
        if focus_editor {
            self.focus = Focus::Editor;
        }
        Ok(())
    }

    pub(super) fn refresh_agenda_buffer(&mut self) {
        let selected = self.current_agenda_task().map(|task| task.source_line);
        if let Err(err) = self.open_agenda_summary(selected, true) {
            self.status = format!("Failed to refresh agenda: {err}");
        }
    }

    fn set_agenda_view(&mut self, view: AgendaView) {
        let selected = self.current_agenda_task().map(|task| task.source_line);
        let Some(previous) = self.current_agenda_state().map(|state| state.view.clone()) else {
            return;
        };
        if let MajorMode::Agenda(state) = &mut self.editor.current_mut().major_mode {
            state.view = view;
        }
        if let Err(err) = self.open_agenda_summary(selected, true) {
            if let MajorMode::Agenda(state) = &mut self.editor.current_mut().major_mode {
                state.view = previous;
            }
            self.status = format!("Failed to refresh agenda: {err}");
        }
    }

    pub(super) fn agenda_toggle_view(&mut self) {
        let Some(state) = self.current_agenda_state() else {
            return;
        };
        let view = match state.view {
            AgendaView::Weekly { .. } => AgendaView::Global,
            AgendaView::Global => current_week_view(),
        };
        self.set_agenda_view(view);
    }

    pub(super) fn agenda_move_week(&mut self, direction: i64) {
        let Some(state) = self.current_agenda_state() else {
            return;
        };
        let AgendaView::Weekly { week_start } = state.view else {
            self.status = "Switch to weekly view with v to browse weeks".to_string();
            return;
        };
        if let Some(week_start) = week_start.checked_add(Duration::weeks(direction)) {
            if week_start.checked_add(Duration::days(6)).is_some() {
                self.set_agenda_view(AgendaView::Weekly { week_start });
            }
        }
    }

    pub(super) fn agenda_this_week(&mut self) {
        self.set_agenda_view(current_week_view());
    }

    pub(super) fn agenda_open_selected_source(&mut self) {
        let Some(task) = self.current_agenda_task().cloned() else {
            self.status = "No agenda task selected".to_string();
            return;
        };
        let Some(agenda_path) = self
            .current_agenda_state()
            .map(|state| state.agenda_path.clone())
        else {
            self.status = "No agenda task selected".to_string();
            return;
        };
        if self.open_path(&agenda_path).is_ok() {
            let buffer = self.editor.current_mut();
            let line =
                locate_agenda_task(&buffer.text.to_string(), &task).unwrap_or(task.source_line);
            buffer.set_cursor_line_col(line, 0);
            self.center_cursor_in_view();
            self.status = format!("Opened {} at task", agenda_path.display());
        }
    }

    pub(super) fn agenda_follow_link(&mut self) {
        let Some(task) = self.current_agenda_task().cloned() else {
            self.status = "No agenda task selected".to_string();
            return;
        };
        let Some(link) = task.link else {
            self.status = "Task has no link".to_string();
            return;
        };
        if !link.path.exists() {
            self.status = format!("Failed to open {}", link.path.display());
            return;
        }
        if self.open_path(&link.path).is_err() {
            self.status = format!("Failed to open {}", link.path.display());
            return;
        }
        if let Some(line) = link.line_start {
            self.editor.current_mut().set_cursor_line_col(line, 0);
            self.center_cursor_in_view();
        }
        self.status = format!("Opened {}", link.path.display());
    }

    pub(super) fn agenda_toggle_done(&mut self) {
        let Some(task) = self.current_agenda_task().cloned() else {
            self.status = "No agenda task selected".to_string();
            return;
        };
        let source_line = match self.change_task(&task, &AgendaChange::ToggleDone) {
            Ok(line) => line,
            Err(err) => {
                self.status = format!("Task not updated: {err}");
                return;
            }
        };
        let updated = AgendaTask {
            source_line,
            done: !task.done,
            ..task.clone()
        };
        let row_idx = self.editor.current().line_col().0;
        if let MajorMode::Agenda(state) = &mut self.editor.current_mut().major_mode {
            if let Some(AgendaRow::Task(current)) = state.rows.iter_mut().find(
                |row| matches!(row, AgendaRow::Task(item) if item.source_line == task.source_line),
            ) {
                *current = updated.clone();
            }
            let display_text = agenda_summary_text(&state.rows);
            let buffer = self.editor.current_mut();
            let row_idx = row_idx.min(buffer.text.len_lines().saturating_sub(1));
            buffer.text = Rope::from_str(&display_text);
            buffer.cursor = buffer.text.line_to_char(row_idx);
            buffer.text_revision = buffer.text_revision.saturating_add(1);
        }
        self.ensure_cursor_visible();
        self.status = if updated.done {
            "Marked task done".to_string()
        } else {
            "Marked task pending".to_string()
        };
    }

    fn selection_link_for_capture(&self) -> Option<AgendaLink> {
        let buffer = self.editor.current();
        let path = buffer.path.clone()?;
        let (start, end) = buffer.primary_selection_range()?;
        let start_line = buffer.line_col_for_cursor(start).0;
        let end_line = buffer.line_col_for_cursor(end.saturating_sub(1)).0;
        Some(AgendaLink {
            path,
            line_start: Some(start_line),
            line_end: Some(end_line.max(start_line)),
        })
    }

    fn open_calendar_popup(&mut self, mode: MinibufferMode, initial: Option<Date>) {
        let today = current_local_date();
        self.calendar_popup = Some(CalendarPopupState {
            selected: initial.unwrap_or(today),
            today,
        });
        self.focus = Focus::Calendar(mode);
        self.status =
            "Agenda date picker: arrows move, Enter accepts, Backspace clears, Esc cancels"
                .to_string();
    }

    pub(super) fn move_calendar_selection(&mut self, days: i64) {
        let Some(calendar) = &mut self.calendar_popup else {
            return;
        };
        calendar.selected += Duration::days(days);
    }

    pub(super) fn move_calendar_by_month(&mut self, months: i32) {
        let Some(calendar) = &mut self.calendar_popup else {
            return;
        };
        let month = calendar.selected.month() as i32;
        let total = calendar.selected.year() * 12 + (month - 1) + months;
        let year = total.div_euclid(12);
        let month_index = total.rem_euclid(12) + 1;
        let Ok(month) = Month::try_from(month_index as u8) else {
            return;
        };
        let day = calendar.selected.day();
        let next = (1..=day)
            .rev()
            .find_map(|candidate| Date::from_calendar_date(year, month, candidate).ok());
        if let Some(next) = next {
            calendar.selected = next;
        }
    }

    pub(super) fn reset_calendar_to_today(&mut self) {
        let Some(calendar) = &mut self.calendar_popup else {
            return;
        };
        calendar.selected = calendar.today;
    }

    pub(super) fn cancel_calendar(&mut self) {
        self.calendar_popup = None;
        self.pending_agenda = None;
        self.focus = Focus::Editor;
        self.status = "Cancelled".to_string();
    }

    pub(super) fn clear_calendar_selection(&mut self, mode: MinibufferMode) {
        self.calendar_popup = None;
        self.apply_calendar_date(mode, None);
    }

    pub(super) fn accept_calendar(&mut self, mode: MinibufferMode) {
        let value = self
            .calendar_popup
            .as_ref()
            .map(|calendar| format_agenda_date(calendar.selected));
        self.calendar_popup = None;
        self.apply_calendar_date(mode, value);
    }

    fn apply_calendar_date(&mut self, mode: MinibufferMode, value: Option<String>) {
        match mode {
            MinibufferMode::AgendaCaptureDueDate => {
                let Some(PendingAgendaState::Capture(capture)) = &mut self.pending_agenda else {
                    self.status = "No agenda capture in progress".to_string();
                    self.focus = Focus::Editor;
                    return;
                };
                capture.due_date = value;
                let selected_category = capture.category.clone();
                self.reload_user_config();
                self.focus = Focus::Minibuffer(MinibufferMode::AgendaCaptureCategory);
                self.minibuffer.prompt = "agenda category ".to_string();
                self.minibuffer.set_input(selected_category.clone());
                self.refresh_candidates(MinibufferMode::AgendaCaptureCategory);
                self.minibuffer.selected = self
                    .minibuffer
                    .candidates
                    .iter()
                    .position(|candidate| candidate.label == selected_category)
                    .unwrap_or(0);
                self.status = "Choose a category".to_string();
            }
            MinibufferMode::AgendaEditDueDate => {
                let Some(PendingAgendaState::Edit(edit)) = self.pending_agenda.clone() else {
                    self.status = "No agenda edit in progress".to_string();
                    self.focus = Focus::Editor;
                    return;
                };
                self.submit_agenda_change(&edit.task, &AgendaChange::DueDate(value));
            }
            _ => {
                self.focus = Focus::Editor;
            }
        }
    }

    fn start_agenda_capture(&mut self) {
        self.pending_agenda = Some(PendingAgendaState::Capture(PendingAgendaCapture {
            description: String::new(),
            due_date: None,
            category: String::new(),
            priority: AgendaPriority::Neutral,
            link: self.selection_link_for_capture(),
        }));
        self.focus = Focus::Minibuffer(MinibufferMode::AgendaCaptureDescription);
        self.minibuffer.prompt = "agenda task ".to_string();
        self.minibuffer.candidate_chosen = false;
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status = "Describe the new task (a source selection is optional)".to_string();
    }

    pub(super) fn resolve_agenda_capture_description(&mut self) {
        let description = self.minibuffer.input.trim().to_string();
        if description.is_empty() {
            self.status = "Task description is required".to_string();
            return;
        }
        let Some(PendingAgendaState::Capture(capture)) = &mut self.pending_agenda else {
            self.status = "No agenda capture in progress".to_string();
            return;
        };
        capture.description = description;
        let initial = capture
            .due_date
            .as_deref()
            .and_then(parse_agenda_date)
            .or_else(|| Some(current_local_date()));
        self.open_calendar_popup(MinibufferMode::AgendaCaptureDueDate, initial);
    }

    pub(super) fn resolve_agenda_capture_due_date(&mut self) {
        self.accept_calendar(MinibufferMode::AgendaCaptureDueDate);
    }

    pub(super) fn resolve_agenda_capture_category(&mut self) {
        let category = self.minibuffer.input.trim();
        let value = if self.minibuffer.candidate_chosen {
            self.minibuffer
                .candidates
                .get(self.minibuffer.selected)
                .map(|candidate| candidate.label.clone())
        } else if category.is_empty() {
            Some(String::new())
        } else {
            self.user_config
                .agenda_categories()
                .into_iter()
                .find(|item| item.eq_ignore_ascii_case(category))
                .or_else(|| {
                    self.minibuffer
                        .candidates
                        .get(self.minibuffer.selected)
                        .map(|candidate| candidate.label.clone())
                })
        };
        let Some(value) = value else {
            self.status = "Choose a valid agenda category".to_string();
            return;
        };
        let Some(PendingAgendaState::Capture(capture)) = &mut self.pending_agenda else {
            self.status = "No agenda capture in progress".to_string();
            return;
        };
        capture.category = value;
        self.focus = Focus::Minibuffer(MinibufferMode::AgendaCapturePriority);
        self.minibuffer.prompt = "agenda priority ".to_string();
        self.minibuffer
            .set_input(agenda_priority_label(capture.priority).to_string());
        self.refresh_candidates(MinibufferMode::AgendaCapturePriority);
        self.minibuffer.selected = self
            .minibuffer
            .candidates
            .iter()
            .position(|candidate| candidate.label == self.minibuffer.input)
            .unwrap_or(0);
        self.status = "Choose a priority".to_string();
    }

    pub(super) fn resolve_agenda_capture_priority(&mut self) {
        let priority = self.minibuffer.input.trim();
        let value = if self.minibuffer.candidate_chosen || priority.is_empty() {
            self.minibuffer
                .candidates
                .get(self.minibuffer.selected)
                .and_then(|candidate| parse_agenda_priority(&candidate.label))
        } else {
            parse_agenda_priority(priority)
        };
        let Some(priority) = value else {
            self.status = "Choose a valid agenda priority".to_string();
            return;
        };
        let Some(PendingAgendaState::Capture(capture)) = self.pending_agenda.take() else {
            self.status = "No agenda capture in progress".to_string();
            return;
        };
        let Some(path) = agenda_file_path() else {
            self.status = "Home directory is not available".to_string();
            self.focus = Focus::Editor;
            return;
        };
        let mut existing = match self.read_agenda_text(&path) {
            Ok(text) => text,
            Err(err) => {
                self.status = format!("Failed to read {}: {err}", path.display());
                self.focus = Focus::Editor;
                return;
            }
        };
        let task = AgendaTask {
            source_line: existing.lines().count(),
            description: capture.description,
            created_at: today_ymd(),
            due_date: capture.due_date,
            category: capture.category,
            priority,
            link: capture.link,
            done: false,
        };
        if !existing.is_empty() && !existing.ends_with('\n') {
            existing.push('\n');
        }
        existing.push_str(&serialize_agenda_task(&task));
        existing.push('\n');
        if let Err(err) = self.write_agenda_text(&path, existing) {
            self.status = format!("Failed to write {}: {err}", path.display());
            self.focus = Focus::Editor;
            return;
        }
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.focus = Focus::Editor;
        self.status = "Captured agenda task".to_string();
        if self.find_agenda_buffer_index().is_some() {
            let _ = self.open_agenda_summary(Some(task.source_line), true);
        }
    }

    pub(super) fn prompt_agenda_edit_description(&mut self) {
        let Some(task) = self.current_agenda_task().cloned() else {
            self.status = "No agenda task selected".to_string();
            return;
        };
        self.pending_agenda = Some(PendingAgendaState::Edit(PendingAgendaEdit {
            task: task.clone(),
            kind: AgendaEditKind::Description,
        }));
        self.focus = Focus::Minibuffer(MinibufferMode::AgendaEditDescription);
        self.minibuffer.prompt = "agenda edit ".to_string();
        self.minibuffer.set_input(task.description);
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status = "Edit task description".to_string();
    }

    pub(super) fn prompt_agenda_edit_due_date(&mut self) {
        let Some(task) = self.current_agenda_task().cloned() else {
            self.status = "No agenda task selected".to_string();
            return;
        };
        self.pending_agenda = Some(PendingAgendaState::Edit(PendingAgendaEdit {
            task: task.clone(),
            kind: AgendaEditKind::DueDate,
        }));
        let initial = task
            .due_date
            .as_deref()
            .and_then(parse_agenda_date)
            .or_else(|| Some(current_local_date()));
        self.open_calendar_popup(MinibufferMode::AgendaEditDueDate, initial);
    }

    pub(super) fn prompt_agenda_edit_category(&mut self) {
        let Some(task) = self.current_agenda_task().cloned() else {
            self.status = "No agenda task selected".to_string();
            return;
        };
        self.pending_agenda = Some(PendingAgendaState::Edit(PendingAgendaEdit {
            task: task.clone(),
            kind: AgendaEditKind::Category,
        }));
        self.reload_user_config();
        self.focus = Focus::Minibuffer(MinibufferMode::AgendaEditCategory);
        self.minibuffer.prompt = "agenda category ".to_string();
        self.minibuffer.set_input(task.category);
        self.refresh_candidates(MinibufferMode::AgendaEditCategory);
        self.minibuffer.selected = self
            .minibuffer
            .candidates
            .iter()
            .position(|candidate| candidate.label == self.minibuffer.input)
            .unwrap_or(0);
        self.status = "Choose a category or leave blank".to_string();
    }

    pub(super) fn resolve_agenda_edit_submit(&mut self) {
        let Some(PendingAgendaState::Edit(edit)) = self.pending_agenda.clone() else {
            self.status = "No agenda edit in progress".to_string();
            return;
        };
        let change = match edit.kind {
            AgendaEditKind::Description => {
                let description = self.minibuffer.input.trim();
                if description.is_empty() {
                    self.status = "Task description is required".to_string();
                    return;
                }
                AgendaChange::Description(description.to_string())
            }
            AgendaEditKind::DueDate => {
                let due = self.minibuffer.input.trim();
                if !validate_agenda_date(due) {
                    self.status = "Expected date in YYYY-MM-DD format".to_string();
                    return;
                }
                AgendaChange::DueDate((!due.is_empty()).then(|| due.to_string()))
            }
            AgendaEditKind::Category => {
                let value = self.minibuffer.input.trim();
                let next = if self.minibuffer.candidate_chosen {
                    self.minibuffer
                        .candidates
                        .get(self.minibuffer.selected)
                        .map(|candidate| candidate.label.clone())
                } else if value.is_empty() {
                    Some(String::new())
                } else {
                    self.user_config
                        .agenda_categories()
                        .into_iter()
                        .find(|item| item.eq_ignore_ascii_case(value))
                        .or_else(|| {
                            self.minibuffer
                                .candidates
                                .get(self.minibuffer.selected)
                                .map(|candidate| candidate.label.clone())
                        })
                };
                let Some(next) = next else {
                    self.status = "Choose a valid agenda category".to_string();
                    return;
                };
                AgendaChange::Category(next)
            }
        };
        self.submit_agenda_change(&edit.task, &change);
    }

    fn submit_agenda_change(&mut self, task: &AgendaTask, change: &AgendaChange) {
        self.pending_agenda = None;
        self.focus = Focus::Editor;
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        let updated = self
            .change_task(task, change)
            .and_then(|line| self.open_agenda_summary(Some(line), true));
        self.status = match updated {
            Ok(()) => "Agenda task updated".to_string(),
            Err(err) => format!("Task not updated: {err}"),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(
        description: &str,
        due_date: Option<&str>,
        category: &str,
        priority: AgendaPriority,
    ) -> AgendaTask {
        AgendaTask {
            source_line: 0,
            description: description.to_string(),
            created_at: "2026-03-19".to_string(),
            due_date: due_date.map(ToString::to_string),
            category: category.to_string(),
            priority,
            link: None,
            done: false,
        }
    }

    #[test]
    fn weekly_rows_group_dates_and_keep_empty_days_across_year_boundary() {
        let monday = parse_agenda_date("2025-12-29").unwrap();
        let today = parse_agenda_date("2026-01-01").unwrap();
        let tasks = vec![
            task("Sunday", Some("2026-01-04"), "Work", AgendaPriority::Low),
            task("Today low", Some("2026-01-01"), "Home", AgendaPriority::Low),
            task(
                "Monday",
                Some("2025-12-29"),
                "Work",
                AgendaPriority::Neutral,
            ),
            task(
                "Today high",
                Some("2026-01-01"),
                "Work",
                AgendaPriority::High,
            ),
            task("Overdue", Some("2025-12-28"), "Home", AgendaPriority::High),
            task(
                "Next week",
                Some("2026-01-05"),
                "Home",
                AgendaPriority::Neutral,
            ),
            task("Undated", None, "Home", AgendaPriority::Neutral),
            task("Invalid", Some("bad-date"), "Home", AgendaPriority::Neutral),
        ];
        let rows = agenda_view_rows(tasks, &AgendaView::Weekly { week_start: monday }, today);
        let headings: Vec<_> = rows
            .iter()
            .filter_map(|row| match row {
                AgendaRow::Header(heading) => Some(heading.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            headings,
            vec![
                "Monday 2025-12-29",
                "Tuesday 2025-12-30",
                "Wednesday 2025-12-31",
                "Thursday 2026-01-01 (today)",
                "Friday 2026-01-02",
                "Saturday 2026-01-03",
                "Sunday 2026-01-04",
            ]
        );
        let descriptions: Vec<_> = rows
            .iter()
            .filter_map(|row| match row {
                AgendaRow::Task(task) => Some(task.description.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            descriptions,
            vec!["Monday", "Today high", "Today low", "Sunday"]
        );
        // Tuesday and Wednesday stay visible even without tasks.
        assert!(matches!(
            (&rows[2], &rows[3]),
            (AgendaRow::Header(_), AgendaRow::Header(_))
        ));
    }

    #[test]
    fn parse_and_serialize_link_ranges_round_trip() {
        let link = AgendaLink {
            path: PathBuf::from("/tmp/note.md"),
            line_start: Some(2),
            line_end: Some(6),
        };
        let serialized = serialize_agenda_link(&link);
        let parsed = parse_agenda_link(&serialized).expect("parsed link");
        assert_eq!(parsed, link);
    }

    #[test]
    fn parse_agenda_task_preserves_escaped_pipes_and_trailing_backslashes() {
        let line = "- [ ] Review \\| finalize \\\\ | created:2026-03-19 | due:2026-03-20 | category:Work\\|Ops\\\\ | priority:high | link:-";
        let tasks = parse_agenda_tasks(line);
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].description, "Review | finalize \\");
        assert_eq!(tasks[0].category, "Work|Ops\\");
    }

    #[test]
    fn malformed_metadata_does_not_drop_task_line() {
        let line = "- [ ] Review draft | nonsense | due::2026-03-20 | category:Work | priority:neutral | link:-";
        let tasks = parse_agenda_tasks(line);
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].description, "Review draft");
        assert_eq!(tasks[0].category, "Work");
        assert_eq!(tasks[0].priority, AgendaPriority::Neutral);
    }

    #[test]
    fn filtered_agenda_tasks_sorts_by_category_due_priority_then_description() {
        let tasks = vec![
            task("z later", None, "Work", AgendaPriority::Neutral),
            task("a urgent", Some("2026-03-20"), "Work", AgendaPriority::High),
            task(
                "b neutral",
                Some("2026-03-20"),
                "Work",
                AgendaPriority::Neutral,
            ),
            task("c home", Some("2026-03-19"), "Home", AgendaPriority::Low),
        ];
        let tasks = filtered_agenda_tasks(tasks);
        let ordered = tasks
            .iter()
            .map(|task| {
                (
                    task.category.clone(),
                    task.due_date.clone(),
                    agenda_priority_label(task.priority).to_string(),
                    task.description.clone(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            ordered,
            vec![
                (
                    "Home".to_string(),
                    Some("2026-03-19".to_string()),
                    "low".to_string(),
                    "c home".to_string(),
                ),
                (
                    "Work".to_string(),
                    Some("2026-03-20".to_string()),
                    "high".to_string(),
                    "a urgent".to_string(),
                ),
                (
                    "Work".to_string(),
                    Some("2026-03-20".to_string()),
                    "neutral".to_string(),
                    "b neutral".to_string(),
                ),
                (
                    "Work".to_string(),
                    None,
                    "neutral".to_string(),
                    "z later".to_string(),
                ),
            ]
        );
    }
}
