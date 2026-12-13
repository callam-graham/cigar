//! Bounded preview loading. Drawing and picker input only consult memory; worker
//! results are applied after validating their generation and editor origin.
use std::fs::File;
use std::io::Read;

use super::*;
use crate::file_io::DiskSnapshot;

const FIND_PREVIEW_DEBOUNCE: Duration = Duration::from_millis(120);
const FIND_PREVIEW_MAX_BYTES: u64 = 2 * 1024 * 1024;
const FIND_PREVIEW_CACHE_SIZE: usize = 4;
const DIRED_PREVIEW_CACHE_SIZE: usize = 6;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DiredPreviewKey {
    buffer_id: usize,
    revision: u64,
    path: PathBuf,
}

#[derive(Clone, Debug)]
pub(crate) struct FindPreviewRequest {
    generation: u64,
    path: PathBuf,
    buffer_id: usize,
    origin_buffer_id: usize,
    origin_revision: u64,
    origin_cursor: usize,
    pane: usize,
    query: String,
    selected: usize,
    preview_origin: Option<(usize, usize)>,
    requested_at: Instant,
    completed: bool,
}

impl FindPreviewRequest {
    fn matches(&self, app: &App) -> bool {
        !app.frontend_manages_file_previews
            && matches!(app.focus, Focus::Minibuffer(MinibufferMode::FindFile))
            && app.active_pane == self.pane
            && app.preview_origin == self.preview_origin
            && app.minibuffer.input == self.query
            && app.minibuffer.selected == self.selected
            && app.editor.current().id == self.origin_buffer_id
            && app.editor.current().text_revision == self.origin_revision
            && app.editor.current().cursor == self.origin_cursor
            && matches!(app.find_file_selected_candidate_action(), Some(CandidateAction::File(path))
                if normalize_path(&path, &app.root_dir) == self.path)
    }
}

#[derive(Default)]
pub(super) struct PreviewState {
    dired_generation: u64,
    dired_target: Option<DiredPreviewKey>,
    dired_inflight: Option<u64>,
    dired_cache: VecDeque<(DiredPreviewKey, String)>,
    find_generation: u64,
    find_request: Option<FindPreviewRequest>,
    find_inflight: Option<u64>,
    // Only bounded, fully loaded text is cached, never a truncated editable file.
    find_cache: VecDeque<(PathBuf, DiskSnapshot)>,
}

impl App {
    fn dired_preview_key(&self, index: usize) -> Option<DiredPreviewKey> {
        let buffer = self.editor.buffers.get(index)?;
        let MajorMode::Dired(state) = &buffer.major_mode else {
            return None;
        };
        let entry = state.entries.get(buffer.line_col().0)?;
        Some(DiredPreviewKey {
            buffer_id: buffer.id,
            revision: buffer.text_revision,
            path: entry.path.clone(),
        })
    }

    /// Read-only cache access: never opens a file or schedules work during draw.
    pub(crate) fn dired_preview_text_for_buffer(&self, index: usize) -> Option<&str> {
        let key = self.dired_preview_key(index)?;
        Some(
            self.previews
                .dired_cache
                .iter()
                .find(|(cached, _)| *cached == key)
                .map(|(_, text)| text.as_str())
                .unwrap_or("(loading preview…)"),
        )
    }

    pub(super) fn service_previews(&mut self, now: Instant) -> bool {
        let target = if self.frontend_manages_file_previews {
            None
        } else {
            (0..self.pane_count())
                .filter_map(|pane| self.pane_buffer_index(pane))
                .find_map(|index| self.dired_preview_key(index))
        };
        let mut changed = target != self.previews.dired_target;
        if changed {
            self.previews.dired_generation = self.previews.dired_generation.wrapping_add(1);
            self.previews.dired_target = target;
        }
        // Drop closed/replaced buffer entries without ever stat'ing cached paths.
        self.previews.dired_cache.retain(|(key, _)| {
            self.editor
                .find_buffer_index_by_id(key.buffer_id)
                .is_some_and(|index| self.editor.buffers[index].text_revision == key.revision)
        });
        if self.previews.dired_inflight.is_none()
            && let Some(key) = self.previews.dired_target.clone()
            && !self
                .previews
                .dired_cache
                .iter()
                .any(|(cached, _)| *cached == key)
            && let Some(index) = self.editor.find_buffer_index_by_id(key.buffer_id)
            && let MajorMode::Dired(state) = &self.editor.buffers[index].major_mode
            && let Some(entry) = state
                .entries
                .get(self.editor.buffers[index].line_col().0)
                .cloned()
        {
            let generation = self.previews.dired_generation;
            self.previews.dired_inflight = Some(generation);
            changed = true;
            #[cfg(test)]
            {
                let text = dired::load_preview(&entry);
                changed |= self.apply_dired_preview_result(generation, key, text);
            }
            #[cfg(not(test))]
            {
                let tx = self.app_event_tx.clone();
                std::thread::spawn(move || {
                    let text = dired::load_preview(&entry);
                    let _ = tx.send(AppEvent::DiredPreviewReady {
                        generation,
                        key,
                        text,
                    });
                });
            }
        }

        if self
            .previews
            .find_request
            .as_ref()
            .is_some_and(|request| !request.matches(self))
        {
            self.cancel_find_preview_request();
        }
        if self.previews.find_inflight.is_none()
            && let Some(request) = self.previews.find_request.clone()
            && !request.completed
            && now.saturating_duration_since(request.requested_at) >= FIND_PREVIEW_DEBOUNCE
        {
            self.previews.find_inflight = Some(request.generation);
            changed = true;
            #[cfg(test)]
            {
                let result = load_find_preview(request.buffer_id, &request.path);
                changed |= self.apply_find_preview_result(request, result);
            }
            #[cfg(not(test))]
            {
                let tx = self.app_event_tx.clone();
                std::thread::spawn(move || {
                    let result = load_find_preview(request.buffer_id, &request.path);
                    let _ = tx.send(AppEvent::FindPreviewReady { request, result });
                });
            }
        }
        changed
    }

    pub(super) fn apply_dired_preview_result(
        &mut self,
        generation: u64,
        key: DiredPreviewKey,
        text: String,
    ) -> bool {
        if self.previews.dired_inflight != Some(generation) {
            return false;
        }
        self.previews.dired_inflight = None;
        if generation != self.previews.dired_generation
            || self.previews.dired_target.as_ref() != Some(&key)
            || self
                .editor
                .find_buffer_index_by_id(key.buffer_id)
                .and_then(|index| self.dired_preview_key(index))
                .as_ref()
                != Some(&key)
            || !(0..self.pane_count()).any(|pane| {
                self.pane_buffer_index(pane)
                    .is_some_and(|index| self.editor.buffers[index].id == key.buffer_id)
            })
        {
            return false;
        }
        self.previews
            .dired_cache
            .retain(|(cached, _)| *cached != key);
        self.previews.dired_cache.push_front((key, text));
        self.previews.dired_cache.truncate(DIRED_PREVIEW_CACHE_SIZE);
        true
    }

    pub(super) fn request_find_preview(&mut self, path: PathBuf) {
        if self.frontend_manages_file_previews
            || !matches!(self.focus, Focus::Minibuffer(MinibufferMode::FindFile))
        {
            self.cancel_find_preview_request();
            return;
        }
        if self.editor.current().path.as_ref() == Some(&path) {
            self.cancel_find_preview_request();
            return;
        }
        if self
            .previews
            .find_request
            .as_ref()
            .is_some_and(|request| request.path == path && request.matches(self))
        {
            return;
        }
        self.drop_find_preview_buffer();
        if let Some(index) = self.editor.find_buffer_by_path(&path) {
            self.switch_current_buffer(index, false);
            self.clear_selection();
            self.center_cursor_in_view();
            self.status = format!("Previewing {}", path.display());
            return;
        }
        if let Some(index) = self
            .previews
            .find_cache
            .iter()
            .position(|(cached, _)| *cached == path)
        {
            let cached = self
                .previews
                .find_cache
                .remove(index)
                .expect("cached preview");
            let mut buffer = Buffer::empty_for_path(self.editor.alloc_id(), path.clone());
            buffer.text = cached.1.text().clone();
            buffer.disk = Some(cached.1.clone());
            self.previews.find_cache.push_front(cached);
            self.install_find_preview(buffer);
            return;
        }
        let buffer = self.editor.current();
        let origin_buffer_id = buffer.id;
        let origin_revision = buffer.text_revision;
        let origin_cursor = buffer.cursor;
        let buffer_id = self.editor.alloc_id();
        let request = FindPreviewRequest {
            generation: self.previews.find_generation,
            path: path.clone(),
            buffer_id,
            origin_buffer_id,
            origin_revision,
            origin_cursor,
            pane: self.active_pane,
            query: self.minibuffer.input.clone(),
            selected: self.minibuffer.selected,
            preview_origin: self.preview_origin,
            requested_at: Instant::now(),
            completed: false,
        };
        self.previews.find_request = Some(request);
        self.status = format!("Loading preview {}…", path.display());
    }

    fn install_find_preview(&mut self, buffer: Buffer) {
        let id = buffer.id;
        let path = buffer.path.clone().expect("preview file path");
        let index = self.editor.add_buffer(buffer);
        self.switch_current_buffer(index, false);
        self.find_preview_buffer_id = Some(id);
        self.clear_selection();
        self.set_active_viewport_top(0);
        self.set_active_viewport_left(0);
        self.center_cursor_in_view();
        self.status = format!("Previewing {}", path.display());
    }

    pub(super) fn apply_find_preview_result(
        &mut self,
        request: FindPreviewRequest,
        result: std::result::Result<Buffer, String>,
    ) -> bool {
        if self.previews.find_inflight != Some(request.generation) {
            return false;
        }
        self.previews.find_inflight = None;
        if request.generation != self.previews.find_generation
            || !request.matches(self)
            || self
                .previews
                .find_request
                .as_ref()
                .is_none_or(|pending| pending.generation != request.generation)
        {
            return false;
        }
        self.previews
            .find_request
            .as_mut()
            .expect("pending preview")
            .completed = true;
        let buffer = match result {
            Ok(buffer) => buffer,
            Err(error) => {
                self.status = format!("Preview {}: {error}", request.path.display());
                return true;
            }
        };
        if buffer.id != request.buffer_id || buffer.path.as_ref() != Some(&request.path) {
            return false;
        }
        // A file may have been opened/edited while its worker was running.
        if let Some(index) = self.editor.find_buffer_by_path(&request.path) {
            self.switch_current_buffer(index, false);
            self.center_cursor_in_view();
            return true;
        }
        self.previews
            .find_cache
            .retain(|(path, _)| *path != request.path);
        if let Some(disk) = buffer.disk.clone() {
            self.previews.find_cache.push_front((request.path, disk));
        }
        self.previews.find_cache.truncate(FIND_PREVIEW_CACHE_SIZE);
        self.install_find_preview(buffer);
        true
    }

    pub(super) fn cancel_find_preview_request(&mut self) {
        self.previews.find_generation = self.previews.find_generation.wrapping_add(1);
        self.previews.find_request = None;
        // Keep the active slot until its reply arrives, so cancellation cannot
        // spawn another worker alongside an obsolete but still blocked read.
    }

    pub(super) fn clear_find_preview_cache(&mut self) {
        self.previews.find_cache.clear();
    }

    pub(super) fn invalidate_preview_caches(&mut self) {
        self.cancel_find_preview_request();
        self.clear_find_preview_cache();
        self.previews.dired_generation = self.previews.dired_generation.wrapping_add(1);
        self.previews.dired_target = None;
        self.previews.dired_cache.clear();
    }

    pub(super) fn cancel_preview_loads(&mut self) {
        self.invalidate_preview_caches();
    }
}

fn load_find_preview(id: usize, path: &Path) -> std::result::Result<Buffer, String> {
    let load = || -> Result<Buffer> {
        let metadata = fs::metadata(path)?;
        anyhow::ensure!(metadata.is_file(), "preview skipped (not a regular file)");
        anyhow::ensure!(
            metadata.len() <= FIND_PREVIEW_MAX_BYTES,
            "preview skipped (file exceeds 2 MiB)"
        );
        let mut bytes = Vec::new();
        File::open(path)?
            .take(FIND_PREVIEW_MAX_BYTES + 1)
            .read_to_end(&mut bytes)?;
        anyhow::ensure!(
            bytes.len() as u64 <= FIND_PREVIEW_MAX_BYTES,
            "preview skipped (file exceeds 2 MiB)"
        );
        anyhow::ensure!(
            !bytes.iter().take(4096).any(|byte| *byte == 0),
            "binary preview skipped"
        );
        let text = String::from_utf8(bytes)?;
        let mut buffer = Buffer::empty_for_path(id, path.to_path_buf());
        buffer.text = Rope::from_str(&text);
        buffer.disk = Some(DiskSnapshot::new(&metadata, buffer.text.clone()));
        Ok(buffer)
    };
    load().map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::DiredEntry;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "cigar-preview-{nanos}-{}",
                NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn files(&self, count: usize) -> Vec<PathBuf> {
            (0..count)
                .map(|index| {
                    let path = self.0.join(format!("file-{index}.txt"));
                    fs::write(&path, format!("preview {index}")).unwrap();
                    path
                })
                .collect()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn find_app(paths: &[PathBuf]) -> App {
        let mut app = App::new().unwrap();
        app.editor.current_mut().replace_text("origin", false);
        app.start_minibuffer_preview();
        app.focus = Focus::Minibuffer(MinibufferMode::FindFile);
        app.minibuffer.candidates = paths
            .iter()
            .map(|path| Candidate {
                label: path.display().to_string(),
                annotation: "file".to_string(),
                action: CandidateAction::File(path.clone()),
            })
            .collect();
        app.minibuffer.selected = 1;
        app.request_find_preview(paths[0].clone());
        app
    }

    #[test]
    fn find_debounce_and_single_active_load_keep_only_the_latest_selection() {
        let fixture = Fixture::new();
        let paths = fixture.files(3);
        let mut app = find_app(&paths);
        let first = app.previews.find_request.clone().unwrap();
        assert!(!app.service_previews(
            first.requested_at + FIND_PREVIEW_DEBOUNCE - Duration::from_millis(1)
        ));
        assert_eq!(app.editor.buffers.len(), 1);
        app.previews.find_inflight = Some(first.generation);
        app.minibuffer.selected = 2;
        app.request_find_preview(paths[1].clone());
        app.minibuffer.selected = 3;
        app.request_find_preview(paths[2].clone());
        let latest = app.previews.find_request.clone().unwrap();
        assert_eq!(app.previews.find_inflight, Some(first.generation));
        assert_eq!(latest.path, paths[2]);
        app.service_previews(latest.requested_at + FIND_PREVIEW_DEBOUNCE);
        assert_eq!(
            app.editor.buffers.len(),
            1,
            "obsolete active read prevents a second worker"
        );
        let result = load_find_preview(first.buffer_id, &first.path);
        assert!(!app.apply_find_preview_result(first, result));
        app.service_previews(latest.requested_at + FIND_PREVIEW_DEBOUNCE);
        assert_eq!(app.editor.current().text.to_string(), "preview 2");
        assert_eq!(app.previews.find_cache.len(), 1);
    }

    #[test]
    fn late_find_results_reject_cancelled_or_changed_origins() {
        let fixture = Fixture::new();
        let paths = fixture.files(2);
        for change in [
            "cancel",
            "focus",
            "query",
            "selection",
            "cursor",
            "revision",
            "buffer",
            "pane",
            "origin",
            "frontend",
            "accept",
        ] {
            let mut app = find_app(&paths);
            let request = app.previews.find_request.clone().unwrap();
            app.previews.find_inflight = Some(request.generation);
            let result = load_find_preview(request.buffer_id, &request.path);
            match change {
                "cancel" => app.finish_minibuffer_preview(false),
                "focus" => app.focus = Focus::Editor,
                "query" => app.minibuffer.input.push('x'),
                "selection" => app.minibuffer.selected = 2,
                "cursor" => app.editor.current_mut().cursor = 1,
                "revision" => app.editor.current_mut().insert_str("changed"),
                "buffer" => {
                    let index = app.editor.add_buffer(Buffer::scratch(99));
                    app.switch_current_buffer(index, false);
                }
                "pane" => app.active_pane = 1,
                "origin" => app.preview_origin = None,
                "frontend" => app.use_frontend_file_previews(),
                "accept" => {
                    app.finish_minibuffer_preview(true);
                    app.focus = Focus::Editor;
                }
                _ => unreachable!(),
            }
            let count = app.editor.buffers.len();
            let current = app.editor.current().id;
            assert!(!app.apply_find_preview_result(request, result), "{change}");
            assert_eq!(app.editor.buffers.len(), count, "{change}");
            assert_eq!(app.editor.current().id, current, "{change}");
            assert!(app.previews.find_cache.is_empty());
        }
    }

    #[test]
    fn same_path_after_cancel_uses_a_new_generation_and_preview_caches_are_bounded() {
        let fixture = Fixture::new();
        let paths = fixture.files(8);
        let mut app = find_app(&paths);
        let old = app.previews.find_request.clone().unwrap();
        app.previews.find_inflight = Some(old.generation);
        app.cancel_find_preview_request();
        app.request_find_preview(paths[0].clone());
        let latest = app.previews.find_request.clone().unwrap();
        assert_ne!(latest.generation, old.generation);
        let result = load_find_preview(old.buffer_id, &old.path);
        assert!(!app.apply_find_preview_result(old, result));
        for (index, path) in paths.iter().enumerate() {
            app.minibuffer.selected = index + 1;
            app.request_find_preview(path.clone());
            app.service_previews(Instant::now() + Duration::from_secs(1));
            assert!(app.previews.find_cache.len() <= FIND_PREVIEW_CACHE_SIZE);
        }
        assert_eq!(app.previews.find_cache.len(), FIND_PREVIEW_CACHE_SIZE);
        assert!(
            !app.previews
                .find_cache
                .iter()
                .any(|(path, _)| *path == paths[0])
        );

        let mut app = App::new_with_initial_path(Some(fixture.0.clone())).unwrap();
        for path in &paths {
            select_dired(&mut app, path);
            app.service_previews(Instant::now());
            assert!(app.previews.dired_cache.len() <= DIRED_PREVIEW_CACHE_SIZE);
        }
        assert_eq!(app.previews.dired_cache.len(), DIRED_PREVIEW_CACHE_SIZE);
    }

    fn select_dired(app: &mut App, path: &Path) {
        let MajorMode::Dired(state) = &app.editor.current().major_mode else {
            panic!("dired");
        };
        let row = state
            .entries
            .iter()
            .position(|entry| entry.path == path)
            .unwrap();
        app.editor.current_mut().set_cursor_line_col(row, 0);
    }

    #[test]
    fn dired_late_results_reject_selection_revision_and_closed_buffer_changes() {
        let fixture = Fixture::new();
        let paths = fixture.files(2);
        let mut app = App::new_with_initial_path(Some(fixture.0.clone())).unwrap();
        select_dired(&mut app, &paths[0]);
        let first = app.dired_preview_key(app.editor.current_buffer).unwrap();
        app.previews.dired_generation = 1;
        app.previews.dired_target = Some(first.clone());
        app.previews.dired_inflight = Some(1);
        select_dired(&mut app, &paths[1]);
        app.service_previews(Instant::now());
        assert!(!app.apply_dired_preview_result(1, first, "obsolete".to_string()));
        app.service_previews(Instant::now());
        assert_eq!(
            app.dired_preview_text_for_buffer(app.editor.current_buffer),
            Some("preview 1")
        );

        let key = app.dired_preview_key(app.editor.current_buffer).unwrap();
        let generation = app.previews.dired_generation;
        app.previews.dired_inflight = Some(generation);
        app.editor.current_mut().text_revision += 1;
        assert!(!app.apply_dired_preview_result(generation, key, "old revision".to_string()));
        app.service_previews(Instant::now());
        let key = app.dired_preview_key(app.editor.current_buffer).unwrap();
        let generation = app.previews.dired_generation;
        app.previews.dired_inflight = Some(generation);
        app.remove_buffer_with_cleanup(key.buffer_id);
        app.normalize_panes_after_buffer_change();
        assert!(!app.apply_dired_preview_result(generation, key, "closed".to_string()));
    }

    #[test]
    fn preview_workers_bound_reads_lines_and_directory_enumeration() {
        let fixture = Fixture::new();
        let path = fixture.0.join("text.txt");
        fs::write(&path, format!("{}\n", "界".repeat(2048)).repeat(250)).unwrap();
        let entry = DiredEntry {
            path: path.clone(),
            name: "text.txt".to_string(),
            is_dir: false,
            marked: false,
            extension: Some("txt".to_string()),
            size_bytes: 0,
            modified_unix_secs: None,
        };
        let text = dired::load_preview(&entry);
        assert_eq!(text.lines().count(), 200);
        assert!(
            text.lines()
                .all(|line| line.chars().count() <= 1025 && line.ends_with('…'))
        );
        let buffer = load_find_preview(42, &path).unwrap();
        assert_eq!(
            buffer.text.len_lines(),
            251,
            "editable find previews are complete, not truncated"
        );
        File::create(&path)
            .unwrap()
            .set_len(FIND_PREVIEW_MAX_BYTES + 1)
            .unwrap();
        assert!(load_find_preview(42, &path).unwrap_err().contains("2 MiB"));
        assert!(
            dired::load_preview(&entry).contains("2 MiB"),
            "fresh size beats stale entry metadata"
        );
        fs::write(&path, b"binary\0content").unwrap();
        assert!(load_find_preview(42, &path).unwrap_err().contains("binary"));
        assert!(dired::load_preview(&entry).contains("binary"));
        fs::write(&path, b"\xff").unwrap();
        assert!(load_find_preview(42, &path).is_err());
        assert!(
            load_find_preview(42, &fixture.0)
                .unwrap_err()
                .contains("not a regular file")
        );
        let directory = fixture.0.join("directory");
        fs::create_dir(&directory).unwrap();
        for index in 0..1005 {
            fs::write(directory.join(format!("entry-{index}")), "").unwrap();
        }
        let directory_entry = DiredEntry {
            path: directory,
            is_dir: true,
            ..entry
        };
        let text = dired::load_preview(&directory_entry);
        assert!(text.lines().count() <= 200);
        assert!(text.ends_with("(directory preview limited)"));
    }

    #[test]
    fn find_results_preserve_existing_edits_and_failures_wait_for_a_new_request() {
        let fixture = Fixture::new();
        let paths = fixture.files(2);
        let mut app = find_app(&paths);
        let request = app.previews.find_request.clone().unwrap();
        app.previews.find_inflight = Some(request.generation);
        let result = load_find_preview(request.buffer_id, &request.path);
        let mut edited = Buffer::empty_for_path(99, paths[0].clone());
        edited.insert_str("unsaved edits");
        app.editor.add_buffer(edited);
        assert!(app.apply_find_preview_result(request, result));
        assert_eq!(app.editor.current().id, 99);
        assert!(app.editor.current().dirty);
        assert_eq!(app.editor.current().text.to_string(), "unsaved edits");
        assert!(app.find_preview_buffer_id.is_none());

        let mut app = find_app(&paths);
        fs::remove_file(&paths[0]).unwrap();
        app.service_previews(Instant::now() + Duration::from_secs(1));
        assert_eq!(app.editor.buffers.len(), 1);
        let failed_status = app.status.clone();
        fs::write(&paths[0], "now available").unwrap();
        assert!(!app.service_previews(Instant::now() + Duration::from_secs(2)));
        assert_eq!(app.status, failed_status);
        assert_eq!(app.editor.buffers.len(), 1);
        app.minibuffer.input.push('x');
        app.request_find_preview(paths[0].clone());
        app.service_previews(Instant::now() + Duration::from_secs(1));
        assert_eq!(app.editor.current().text.to_string(), "now available");
    }
}
