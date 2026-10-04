//! Consult-line indexing and ranking stay on a lazy worker. The frontend only
//! hands off shared Rope snapshots and receives at most MAX_CANDIDATES rows.
use std::collections::BinaryHeap;
use std::sync::atomic::{AtomicU64, Ordering};

use super::helpers::FuzzyQuery;
use super::*;

const PREVIEW_CHARS: usize = 160;
const INDEX_CACHE_SIZE: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Source {
    buffer_id: usize,
    revision: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct LineRequest {
    generation: u64,
    session: u64,
    source: Source,
    pane: usize,
    origin: Option<(usize, usize)>,
    query: String,
}

impl LineRequest {
    fn matches(&self, app: &App) -> bool {
        matches!(app.focus, Focus::Minibuffer(MinibufferMode::GotoLine))
            && self.session == app.consult_line.session
            && self.source.buffer_id == app.editor.current().id
            && self.source.revision == app.editor.current().text_revision
            && self.pane == app.active_pane
            && self.origin == app.preview_origin
            && self.query == app.minibuffer.input.trim()
    }
}

struct LineJob {
    request: LineRequest,
    text: Rope,
    source_epoch: u64,
}

#[derive(Default)]
struct Cancellation {
    source: AtomicU64,
    query: AtomicU64,
}

#[derive(Default)]
pub(super) struct LineState {
    generation: u64,
    session: u64,
    source_epoch: u64,
    source: Option<Source>,
    cancellation: Arc<Cancellation>,
    desired: Option<LineRequest>,
    pending: Option<LineJob>,
    inflight: Option<u64>,
    ready: Option<(LineRequest, Vec<Candidate>)>,
    worker: Option<Worker>,
    #[cfg(test)]
    cache: IndexCache,
}

impl LineState {
    pub(super) fn begin_picker(&mut self) {
        self.cancel();
        self.session = self.session.wrapping_add(1);
    }

    pub(super) fn cancel(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.source_epoch = self.source_epoch.wrapping_add(1);
        self.cancellation
            .query
            .store(self.generation, Ordering::Release);
        self.cancellation
            .source
            .store(self.source_epoch, Ordering::Release);
        self.source = None;
        self.desired = None;
        self.pending = None;
        self.ready = None;
        // Keep the active slot occupied until its cancellation reply arrives.
    }

    pub(super) fn shutdown(&mut self) {
        self.cancel();
        self.worker.take();
        #[cfg(test)]
        self.cache.entries.clear();
    }
}

impl Drop for LineState {
    fn drop(&mut self) {
        self.shutdown();
    }
}

enum WorkerCommand {
    Search(LineJob),
    Forget(usize),
    Stop,
}

struct Worker {
    tx: Sender<WorkerCommand>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Worker {
    fn start(events: AppEventSender, cancellation: Arc<Cancellation>) -> Self {
        let (tx, rx) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("cigar-consult-line".into())
            .spawn(move || {
                let mut cache = IndexCache::default();
                while let Ok(command) = rx.recv() {
                    match command {
                        WorkerCommand::Search(job) => {
                            let candidates = cache.search(&job, &cancellation);
                            let _ = events.send(AppEvent::ConsultLineReady {
                                request: job.request,
                                candidates,
                            });
                        }
                        WorkerCommand::Forget(id) => {
                            cache.entries.retain(|index| index.source.buffer_id != id)
                        }
                        WorkerCommand::Stop => break,
                    }
                }
            })
            .expect("start consult-line worker");
        Self {
            tx,
            thread: Some(thread),
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.tx.send(WorkerCommand::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct IndexedLine {
    line: usize,
    label: String,
    // Avoid a duplicate allocation when the label is already lowercase.
    normalized: Option<String>,
}

impl IndexedLine {
    fn candidate(&self) -> Candidate {
        Candidate {
            label: self.label.clone(),
            annotation: "line".to_string(),
            action: CandidateAction::GotoLine(self.line),
        }
    }
}

struct LineIndex {
    source: Source,
    rows: Vec<IndexedLine>,
}

impl LineIndex {
    fn build(job: &LineJob, cancellation: &Cancellation) -> Option<Self> {
        let mut rows = Vec::new();
        for (line_idx, line) in job.text.lines().enumerate() {
            if cancellation.source.load(Ordering::Acquire) != job.source_epoch {
                return None;
            }
            let mut end = line.len_chars();
            if end > 0 && crate::editor::is_line_break(line.char(end - 1)) {
                let last = line.char(end - 1);
                end -= 1;
                if last == '\n' && end > 0 && line.char(end - 1) == '\r' {
                    end -= 1;
                }
            }
            let mut preview = String::new();
            let mut nonblank = false;
            for (position, ch) in line.slice(..end).chars().enumerate() {
                if position % 1024 == 0
                    && cancellation.source.load(Ordering::Acquire) != job.source_epoch
                {
                    return None;
                }
                if position < PREVIEW_CHARS {
                    preview.push(ch);
                }
                nonblank |= !ch.is_whitespace();
                if position + 1 >= PREVIEW_CHARS && nonblank {
                    break;
                }
            }
            if !nonblank {
                continue;
            }
            let label = format!("{:>5}: {preview}", line_idx + 1);
            let normalized: String = label.chars().flat_map(char::to_lowercase).collect();
            rows.push(IndexedLine {
                line: line_idx,
                normalized: (normalized != label).then_some(normalized),
                label,
            });
        }
        Some(Self {
            source: job.request.source,
            rows,
        })
    }

    fn rank(&self, job: &LineJob, cancellation: &Cancellation) -> Vec<Candidate> {
        let cancelled = || {
            cancellation.source.load(Ordering::Acquire) != job.source_epoch
                || cancellation.query.load(Ordering::Acquire) != job.request.generation
        };
        if cancelled() {
            return Vec::new();
        }
        if job.request.query.is_empty() {
            return self
                .rows
                .iter()
                .take(MAX_CANDIDATES)
                .map(IndexedLine::candidate)
                .collect();
        }
        let query = FuzzyQuery::new(&job.request.query);
        let annotation_score = query.score_normalized("line");
        // The root is the worst retained result. Only the best 200 candidates
        // are materialized, and only that bounded set is sorted at the end.
        let mut best = BinaryHeap::with_capacity(MAX_CANDIDATES);
        for (ordinal, row) in self.rows.iter().enumerate() {
            if ordinal % 64 == 0 && cancelled() {
                return Vec::new();
            }
            let label_score =
                query.score_normalized(row.normalized.as_deref().unwrap_or(&row.label));
            let score = match (label_score, annotation_score) {
                (Some(a), Some(b)) => a.min(b),
                (Some(a), None) | (None, Some(a)) => a,
                (None, None) => continue,
            };
            let ranked = (score, row.label.as_str(), ordinal);
            if best.len() < MAX_CANDIDATES {
                best.push(ranked);
            } else if ranked < *best.peek().expect("bounded heap") {
                *best.peek_mut().expect("bounded heap") = ranked;
            }
        }
        if cancelled() {
            return Vec::new();
        }
        best.into_sorted_vec()
            .into_iter()
            .map(|(_, _, ordinal)| self.rows[ordinal].candidate())
            .collect()
    }
}

#[derive(Default)]
struct IndexCache {
    entries: VecDeque<LineIndex>,
    #[cfg(test)]
    builds: usize,
}

impl IndexCache {
    fn search(&mut self, job: &LineJob, cancellation: &Cancellation) -> Vec<Candidate> {
        if cancellation.source.load(Ordering::Acquire) != job.source_epoch {
            return Vec::new();
        }
        if let Some(position) = self
            .entries
            .iter()
            .position(|index| index.source == job.request.source)
        {
            let index = self.entries.remove(position).expect("cached index");
            self.entries.push_front(index);
        } else {
            let Some(index) = LineIndex::build(job, cancellation) else {
                return Vec::new();
            };
            #[cfg(test)]
            {
                self.builds += 1;
            }
            // Cache disposal, including large allocations, stays on the worker.
            self.entries
                .retain(|cached| cached.source.buffer_id != index.source.buffer_id);
            self.entries.push_front(index);
            self.entries.truncate(INDEX_CACHE_SIZE);
        }
        self.entries
            .front()
            .expect("indexed source")
            .rank(job, cancellation)
    }
}

impl App {
    pub(super) fn goto_line_candidates(&mut self) -> Vec<Candidate> {
        if self
            .consult_line
            .desired
            .as_ref()
            .is_none_or(|request| !request.matches(self))
        {
            let buffer = self.editor.current();
            let source = Source {
                buffer_id: buffer.id,
                revision: buffer.text_revision,
            };
            if self.consult_line.source != Some(source) {
                self.consult_line.source_epoch = self.consult_line.source_epoch.wrapping_add(1);
                self.consult_line
                    .cancellation
                    .source
                    .store(self.consult_line.source_epoch, Ordering::Release);
                self.consult_line.source = Some(source);
            }
            self.consult_line.generation = self.consult_line.generation.wrapping_add(1);
            let request = LineRequest {
                generation: self.consult_line.generation,
                session: self.consult_line.session,
                source,
                pane: self.active_pane,
                origin: self.preview_origin,
                query: self.minibuffer.input.trim().to_string(),
            };
            self.consult_line
                .cancellation
                .query
                .store(request.generation, Ordering::Release);
            self.consult_line.pending = Some(LineJob {
                request: request.clone(),
                text: buffer.text.clone(),
                source_epoch: self.consult_line.source_epoch,
            });
            self.consult_line.desired = Some(request);
            self.consult_line.ready = None;
            self.status = "Indexing consult-line…".to_string();
        }
        self.launch_consult_line();
        self.consult_line
            .ready
            .as_ref()
            .filter(|(request, _)| request.matches(self))
            .map(|(_, candidates)| candidates.clone())
            .unwrap_or_default()
    }

    fn launch_consult_line(&mut self) {
        if self.consult_line.inflight.is_some() {
            return;
        }
        let Some(job) = self.consult_line.pending.take() else {
            return;
        };
        self.consult_line.inflight = Some(job.request.generation);
        #[cfg(test)]
        {
            let candidates = self
                .consult_line
                .cache
                .search(&job, &self.consult_line.cancellation);
            self.apply_consult_line_result(job.request, candidates);
        }
        #[cfg(not(test))]
        {
            let events = self.app_event_tx.clone();
            let cancellation = self.consult_line.cancellation.clone();
            let worker = self
                .consult_line
                .worker
                .get_or_insert_with(|| Worker::start(events, cancellation));
            worker
                .tx
                .send(WorkerCommand::Search(job))
                .expect("consult-line worker running");
        }
    }

    pub(super) fn consult_line_is_loading(&self) -> bool {
        matches!(self.focus, Focus::Minibuffer(MinibufferMode::GotoLine))
            && self
                .consult_line
                .ready
                .as_ref()
                .is_none_or(|(request, _)| !request.matches(self))
    }

    pub(super) fn apply_consult_line_result(
        &mut self,
        request: LineRequest,
        mut candidates: Vec<Candidate>,
    ) -> bool {
        if self.consult_line.inflight != Some(request.generation) {
            return false;
        }
        self.consult_line.inflight = None;
        if !request.matches(self)
            || self
                .consult_line
                .desired
                .as_ref()
                .is_none_or(|desired| desired.generation != request.generation)
        {
            return false;
        }
        candidates.truncate(MAX_CANDIDATES);
        self.consult_line.ready = Some((request, candidates.clone()));
        self.minibuffer.candidates = candidates;
        self.clamp_minibuffer_selection(MinibufferMode::GotoLine);
        self.apply_minibuffer_preview(MinibufferMode::GotoLine);
        if self.status == "Indexing consult-line…"
            || self.status == "Consult-line results are still loading"
        {
            self.status.clear();
        }
        true
    }

    pub(super) fn service_consult_line(&mut self) -> bool {
        if !matches!(self.focus, Focus::Minibuffer(MinibufferMode::GotoLine)) {
            if self.consult_line.desired.is_some() {
                self.consult_line.cancel();
            }
            return false;
        }
        let changed = self
            .consult_line
            .desired
            .as_ref()
            .is_none_or(|request| !request.matches(self));
        if changed {
            self.refresh_candidates(MinibufferMode::GotoLine);
        }
        self.launch_consult_line();
        changed
    }

    pub(super) fn forget_consult_line_buffer(&mut self, id: usize) {
        if self
            .consult_line
            .desired
            .as_ref()
            .is_some_and(|request| request.source.buffer_id == id)
        {
            self.consult_line.cancel();
        }
        #[cfg(test)]
        self.consult_line
            .cache
            .entries
            .retain(|index| index.source.buffer_id != id);
        #[cfg(not(test))]
        if let Some(worker) = &self.consult_line.worker {
            let _ = worker.tx.send(WorkerCommand::Forget(id));
        }
    }
}

#[cfg(test)]
mod tests;
