//! Nonblocking editor-facing LSP boundary. The worker owns all transport state,
//! subprocess lifecycle, filesystem URI resolution, Rope diffing and parsing.
use super::*;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::JoinHandle;

const MAX_RESULTS_PER_POLL: usize = 64;
const WORKER_POLL: Duration = Duration::from_millis(10);

enum CommandMessage {
    Start(String, PathBuf),
    Stop,
    Open(PathBuf, String, Rope),
    Change(PathBuf, i32, Rope),
    Close(PathBuf),
    Save(PathBuf, Option<String>),
    Request(i64, Request),
    Health,
    Exit,
}

enum Request {
    Definition(PathBuf, usize, usize),
    Hover(PathBuf, usize, usize),
    Completion(PathBuf, usize, usize),
    Hints(PathBuf, usize, usize, usize),
}

#[derive(Debug)]
enum Reply {
    Definition(Result<Option<GotoLocation>, String>),
    Hover(Result<Option<String>, String>),
    Completion(Result<Vec<CompletionItemData>, String>),
    Hints(Result<Vec<InlayHintItem>, String>),
}

enum WorkerEvent {
    Started(Result<String, String>),
    Status(String),
    Disconnected(String),
    Notice(String),
    Opened(PathBuf, String),
    Diagnostics(HashMap<String, Vec<DiagnosticItem>>),
    Reply(i64, Reply),
}

struct Worker {
    tx: Sender<(u64, CommandMessage)>,
    rx: Receiver<(u64, WorkerEvent)>,
    handle: JoinHandle<()>,
}

#[derive(Default)]
pub struct LspManager {
    worker: Option<Worker>,
    generation: Arc<AtomicU64>,
    command: Option<String>,
    starting: bool,
    status: Option<String>,
    status_update: Option<String>,
    next_id: i64,
    first_request_id: i64,
    replies: HashMap<i64, Reply>,
    document_uris: HashMap<PathBuf, String>,
    diagnostics: HashMap<String, Vec<DiagnosticItem>>,
    diagnostics_revision: u64,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
    wake_pending: Arc<AtomicBool>,
    #[cfg(test)]
    mock_goto_definition: Option<Result<Option<GotoLocation>, String>>,
    #[cfg(test)]
    last_did_change: Option<(PathBuf, i32, Rope)>,
    #[cfg(test)]
    last_did_close: Option<PathBuf>,
}

impl std::fmt::Debug for LspManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LspManager")
            .field("command", &self.command)
            .field("starting", &self.starting)
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

impl LspManager {
    pub(crate) fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }
    pub(crate) fn set_wake(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        self.wake = Some(Arc::new(wake));
    }

    pub fn current_command(&self) -> Option<&str> {
        // Include the requested command during initialization, so repeated
        // buffer switches do not repeatedly restart the same pending server.
        self.command.as_deref()
    }

    pub fn status_brief(&self) -> String {
        if let Some(command) = &self.command {
            if self.starting {
                format!("LSP: starting {command}")
            } else {
                format!("LSP: {command}")
            }
        } else {
            self.status.clone().unwrap_or_else(|| "LSP: stopped".into())
        }
    }

    pub fn status(&self) -> String {
        self.status.clone().unwrap_or_else(|| self.status_brief())
    }

    pub(crate) fn take_status_update(&mut self) -> Option<String> {
        self.status_update.take()
    }

    pub fn start(&mut self, command: String, root: &Path) -> Result<String, String> {
        if command.trim().is_empty() {
            return Err("Expected an LSP server command".into());
        }
        self.ensure_worker()?;
        self.advance_generation();
        self.command = Some(command.clone());
        self.starting = true;
        let status = format!("LSP starting: {command}");
        self.status = Some(status.clone());
        if let Err(error) = self.send(CommandMessage::Start(command, root.to_path_buf())) {
            self.command = None;
            self.starting = false;
            self.status = Some(error.clone());
            return Err(error);
        }
        Ok(status)
    }

    pub fn stop(&mut self) -> String {
        let active = self.command.is_some();
        self.advance_generation();
        self.command = None;
        self.starting = false;
        let _ = self.send(CommandMessage::Stop);
        let status = if active {
            "LSP stopped"
        } else {
            "LSP already stopped"
        };
        self.status = Some(status.into());
        status.into()
    }

    /// Used at final app teardown only. Ordinary stop/restart never joins or
    /// waits on the editor thread; final teardown waits for owned worker cleanup.
    pub fn shutdown(&mut self) {
        self.advance_generation();
        self.command = None;
        self.starting = false;
        if let Some(worker) = self.worker.take() {
            let _ = worker.tx.send((
                self.generation.load(Ordering::Acquire),
                CommandMessage::Exit,
            ));
            let _ = worker.handle.join();
        }
    }

    fn advance_generation(&mut self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.replies.clear();
        self.first_request_id = self.next_id + 1;
        self.document_uris.clear();
        self.diagnostics.clear();
        self.diagnostics_revision = self.diagnostics_revision.wrapping_add(1);
        self.status_update = None;
    }

    fn ensure_worker(&mut self) -> Result<(), String> {
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| worker.handle.is_finished())
        {
            let worker = self.worker.take().unwrap();
            let _ = worker.handle.join();
        }
        if self.worker.is_some() {
            return Ok(());
        }
        let (tx, commands) = mpsc::channel();
        let (events, rx) = mpsc::channel();
        let generation = self.generation.clone();
        let wake = self.wake.clone();
        let wake_pending = self.wake_pending.clone();
        let handle = thread::Builder::new()
            .name("cigar-lsp".into())
            .spawn(move || worker_loop(commands, events, generation, wake, wake_pending))
            .map_err(|error| format!("Failed to start LSP worker: {error}"))?;
        self.worker = Some(Worker { tx, rx, handle });
        Ok(())
    }

    fn send(&self, command: CommandMessage) -> Result<(), String> {
        let worker = self.worker.as_ref().ok_or("LSP is not running")?;
        worker
            .tx
            .send((self.generation.load(Ordering::Acquire), command))
            .map_err(|_| "LSP worker stopped".into())
    }

    pub fn poll(&mut self) -> bool {
        self.wake_pending.store(false, Ordering::Release);
        let mut changed = false;
        for _ in 0..MAX_RESULTS_PER_POLL {
            let Some(worker) = &self.worker else { break };
            let (generation, event) = match worker.rx.try_recv() {
                Ok(event) => event,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    if self.command.is_some() || self.starting {
                        self.command = None;
                        self.starting = false;
                        self.status = Some("LSP worker stopped".into());
                        self.status_update = self.status.clone();
                        changed = true;
                    }
                    break;
                }
            };
            if generation != self.generation.load(Ordering::Acquire) {
                continue;
            }
            changed = true;
            match event {
                WorkerEvent::Started(result) => {
                    self.starting = false;
                    let status = match result {
                        Ok(status) => status,
                        Err(error) => {
                            self.command = None;
                            format!("LSP: stopped ({error})")
                        }
                    };
                    self.status = Some(status.clone());
                    self.status_update = Some(status);
                }
                WorkerEvent::Status(status) => {
                    self.status = Some(status.clone());
                    self.status_update = Some(status);
                }
                WorkerEvent::Disconnected(status) => {
                    self.command = None;
                    self.starting = false;
                    self.status = Some(status.clone());
                    self.status_update = Some(status);
                    self.document_uris.clear();
                    self.diagnostics.clear();
                    self.diagnostics_revision = self.diagnostics_revision.wrapping_add(1);
                }
                WorkerEvent::Notice(status) => {
                    self.status_update = Some(status);
                }
                WorkerEvent::Opened(path, uri) => {
                    self.document_uris.insert(path, uri);
                }
                WorkerEvent::Diagnostics(diagnostics) => {
                    self.diagnostics = diagnostics;
                    self.diagnostics_revision = self.diagnostics_revision.wrapping_add(1);
                }
                WorkerEvent::Reply(id, reply) => {
                    // Replies abandoned by typing/navigation must remain bounded.
                    if self.replies.len() >= MAX_RESPONSE_BACKLOG
                        && let Some(oldest) = self.replies.keys().min().copied()
                    {
                        self.replies.remove(&oldest);
                    }
                    self.replies.insert(id, reply);
                }
            }
        }
        changed
    }

    pub fn did_open(&mut self, path: &Path, language_id: &str, text: &Rope) {
        if self.command.is_some() {
            let _ = self.send(CommandMessage::Open(
                path.to_path_buf(),
                language_id.into(),
                text.clone(),
            ));
        }
    }

    pub fn did_change(&mut self, path: &Path, version: i32, text: &Rope) {
        #[cfg(test)]
        {
            self.last_did_change = Some((path.to_path_buf(), version, text.clone()));
        }
        if self.command.is_some() {
            let _ = self.send(CommandMessage::Change(
                path.to_path_buf(),
                version,
                text.clone(),
            ));
        }
    }

    pub fn did_close(&mut self, path: &Path) {
        #[cfg(test)]
        {
            self.last_did_close = Some(path.to_path_buf());
        }
        if let Some(uri) = self.document_uris.remove(path) {
            self.diagnostics.remove(&uri);
            self.diagnostics_revision = self.diagnostics_revision.wrapping_add(1);
        }
        if self.command.is_some() {
            let _ = self.send(CommandMessage::Close(path.to_path_buf()));
        }
    }

    pub fn did_save(&mut self, path: &Path, text: Option<String>) {
        if self.command.is_some() {
            let _ = self.send(CommandMessage::Save(path.to_path_buf(), text));
        }
    }

    fn request(&mut self, request: Request) -> Result<i64, String> {
        if self.command.is_none() {
            return Err("LSP is not running".into());
        }
        self.next_id += 1;
        let id = self.next_id;
        self.send(CommandMessage::Request(id, request))?;
        Ok(id)
    }

    pub fn request_definition(
        &mut self,
        path: &Path,
        line: usize,
        col: usize,
    ) -> Result<i64, String> {
        #[cfg(test)]
        if let Some(result) = self.mock_goto_definition.clone() {
            self.next_id += 1;
            self.replies.insert(self.next_id, Reply::Definition(result));
            return Ok(self.next_id);
        }
        self.request(Request::Definition(path.to_path_buf(), line, col))
    }

    pub fn request_hover(&mut self, path: &Path, line: usize, col: usize) -> Result<i64, String> {
        self.request(Request::Hover(path.to_path_buf(), line, col))
    }

    pub fn request_completion(
        &mut self,
        path: &Path,
        line: usize,
        col: usize,
    ) -> Result<i64, String> {
        self.request(Request::Completion(path.to_path_buf(), line, col))
    }

    pub fn request_inlay_hints(
        &mut self,
        path: &Path,
        start: usize,
        end: usize,
        col: usize,
    ) -> Result<i64, String> {
        self.request(Request::Hints(path.to_path_buf(), start, end, col))
    }

    pub fn poll_definition_request(
        &mut self,
        id: i64,
    ) -> Option<Result<Option<GotoLocation>, String>> {
        match self.replies.remove(&id)? {
            Reply::Definition(result) => Some(result),
            _ => None,
        }
    }

    pub fn poll_hover_request(&mut self, id: i64) -> Option<Result<Option<String>, String>> {
        match self.replies.remove(&id)? {
            Reply::Hover(result) => Some(result),
            _ => None,
        }
    }

    pub fn poll_completion_request(
        &mut self,
        id: i64,
        _line: usize,
        _col: usize,
    ) -> Option<Result<Vec<CompletionItemData>, String>> {
        if id < self.first_request_id {
            return Some(Err("LSP session changed".into()));
        }
        match self.replies.remove(&id)? {
            Reply::Completion(result) => Some(result),
            _ => None,
        }
    }

    pub fn poll_inlay_hint_request(
        &mut self,
        id: i64,
    ) -> Option<Result<Vec<InlayHintItem>, String>> {
        if id < self.first_request_id {
            return Some(Err("LSP session changed".into()));
        }
        match self.replies.remove(&id)? {
            Reply::Hints(result) => Some(result),
            _ => None,
        }
    }

    pub fn diagnostics_revision(&self) -> u64 {
        self.diagnostics_revision
    }

    pub fn diagnostics_for_path(&self, path: &Path) -> Vec<DiagnosticItem> {
        self.document_uris
            .get(path)
            .and_then(|uri| self.diagnostics.get(uri))
            .cloned()
            .unwrap_or_default()
    }

    pub fn request_health_check(&mut self) -> Result<String, String> {
        self.ensure_worker()?;
        self.send(CommandMessage::Health)?;
        Ok("Checking LSP health…".into())
    }

    #[cfg(test)]
    pub(crate) fn set_mock_goto_definition(
        &mut self,
        result: Result<Option<GotoLocation>, String>,
    ) {
        self.mock_goto_definition = Some(result);
    }

    #[cfg(test)]
    pub(crate) fn set_test_hover_reply(&mut self, id: i64, result: Result<Option<String>, String>) {
        self.replies.insert(id, Reply::Hover(result));
    }

    #[cfg(test)]
    pub(crate) fn set_test_definition_reply(
        &mut self,
        id: i64,
        result: Result<Option<GotoLocation>, String>,
    ) {
        self.replies.insert(id, Reply::Definition(result));
    }

    #[cfg(test)]
    pub(crate) fn set_test_diagnostics(&mut self, path: &Path, diagnostics: Vec<DiagnosticItem>) {
        let uri = path_to_uri(path);
        self.document_uris.insert(path.to_path_buf(), uri.clone());
        self.diagnostics.insert(uri, diagnostics);
        self.diagnostics_revision += 1;
    }

    #[cfg(test)]
    pub(crate) fn last_did_change(&self) -> Option<(PathBuf, i32, String)> {
        self.last_did_change
            .as_ref()
            .map(|(path, version, text)| (path.clone(), *version, text.to_string()))
    }

    #[cfg(test)]
    pub(crate) fn last_did_close(&self) -> Option<PathBuf> {
        self.last_did_close.clone()
    }
}

impl Drop for LspManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests;

enum PendingRequest {
    Definition(i64),
    Hover(i64),
    Completion(i64, usize, usize),
    Hints(i64),
}

fn worker_loop(
    commands: Receiver<(u64, CommandMessage)>,
    events: Sender<(u64, WorkerEvent)>,
    current: Arc<AtomicU64>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
    wake_pending: Arc<AtomicBool>,
) {
    let mut transport = LspTransport::default();
    let mut generation = 0;
    let mut pending: HashMap<i64, (PendingRequest, Instant)> = HashMap::new();
    let mut diagnostics_revision = 0;
    let mut reported_error = None;
    let emit = |generation, event| {
        if events.send((generation, event)).is_ok()
            && !wake_pending.swap(true, Ordering::AcqRel)
            && let Some(wake) = &wake
        {
            wake();
        }
    };
    loop {
        match commands.recv_timeout(WORKER_POLL) {
            Ok((requested, command)) => {
                if matches!(command, CommandMessage::Exit) {
                    break;
                }
                if requested != current.load(Ordering::Acquire) {
                    continue;
                }
                if generation != requested {
                    pending.clear();
                    transport.stop();
                    generation = requested;
                    transport.cancellation = Some((current.clone(), generation));
                    diagnostics_revision = transport.diagnostics_revision;
                    reported_error = None;
                }
                match command {
                    CommandMessage::Start(command, root) => {
                        let result = transport.start(command, &root).map(|_| transport.status());
                        emit(generation, WorkerEvent::Started(result));
                    }
                    CommandMessage::Stop => {
                        transport.stop();
                    }
                    CommandMessage::Open(path, language, text) => {
                        transport.did_open(&path, &language, &text);
                        if let Some(uri) = transport
                            .session
                            .as_ref()
                            .and_then(|session| session.document_uris.get(&path))
                        {
                            emit(generation, WorkerEvent::Opened(path, uri.clone()));
                        }
                    }
                    CommandMessage::Change(path, version, text) => {
                        transport.did_change(&path, version, &text)
                    }
                    CommandMessage::Close(path) => {
                        transport.did_close(&path);
                    }
                    CommandMessage::Save(path, text) => transport.did_save(&path, text),
                    CommandMessage::Health => {
                        emit(generation, WorkerEvent::Notice(transport.health_check()))
                    }
                    CommandMessage::Request(id, request) => match request {
                        Request::Definition(path, line, col) => {
                            match transport.request_definition(&path, line, col) {
                                Ok(wire_id) => {
                                    pending.insert(
                                        id,
                                        (PendingRequest::Definition(wire_id), Instant::now()),
                                    );
                                }
                                Err(error) => emit(
                                    generation,
                                    WorkerEvent::Reply(id, Reply::Definition(Err(error))),
                                ),
                            }
                        }
                        Request::Hover(path, line, col) => match transport
                            .request_hover(&path, line, col)
                        {
                            Ok(wire_id) => {
                                pending
                                    .insert(id, (PendingRequest::Hover(wire_id), Instant::now()));
                            }
                            Err(error) => {
                                emit(generation, WorkerEvent::Reply(id, Reply::Hover(Err(error))))
                            }
                        },
                        Request::Completion(path, line, col) => {
                            match transport.request_completion(&path, line, col) {
                                Ok(wire_id) => {
                                    pending.insert(
                                        id,
                                        (
                                            PendingRequest::Completion(wire_id, line, col),
                                            Instant::now(),
                                        ),
                                    );
                                }
                                Err(error) => emit(
                                    generation,
                                    WorkerEvent::Reply(id, Reply::Completion(Err(error))),
                                ),
                            }
                        }
                        Request::Hints(path, start, end, col) => match transport
                            .request_inlay_hints(&path, start, end, col)
                        {
                            Ok(wire_id) => {
                                pending
                                    .insert(id, (PendingRequest::Hints(wire_id), Instant::now()));
                            }
                            Err(error) => {
                                emit(generation, WorkerEvent::Reply(id, Reply::Hints(Err(error))))
                            }
                        },
                    },
                    CommandMessage::Exit => unreachable!(),
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if generation != current.load(Ordering::Acquire) {
            continue;
        }
        transport.poll();
        if reported_error != transport.last_error {
            reported_error = transport.last_error.clone();
            if reported_error.is_some() {
                emit(
                    generation,
                    if transport.session.is_some() {
                        WorkerEvent::Status(transport.status())
                    } else {
                        WorkerEvent::Disconnected(transport.status())
                    },
                );
            }
        }
        if diagnostics_revision != transport.diagnostics_revision {
            diagnostics_revision = transport.diagnostics_revision;
            emit(
                generation,
                WorkerEvent::Diagnostics(transport.diagnostics.clone()),
            );
        }
        pending.retain(|id, (request, sent)| {
            let timed_out = sent.elapsed() >= REQUEST_TIMEOUT || transport.session.is_none();
            let reply = match request {
                PendingRequest::Definition(wire_id) => transport
                    .poll_response(*wire_id)
                    .or_else(|| timed_out.then(|| Err("LSP request timed out".into())))
                    .map(|result| Reply::Definition(result.map(|value| parse_goto_result(&value)))),
                PendingRequest::Hover(wire_id) => transport
                    .poll_response(*wire_id)
                    .or_else(|| timed_out.then(|| Err("LSP request timed out".into())))
                    .map(|result| Reply::Hover(result.map(|value| parse_hover_result(&value)))),
                PendingRequest::Completion(wire_id, line, col) => transport
                    .poll_completion_request(*wire_id, *line, *col)
                    .or_else(|| timed_out.then(|| Err("LSP request timed out".into())))
                    .map(Reply::Completion),
                PendingRequest::Hints(wire_id) => transport
                    .poll_inlay_hint_request(*wire_id)
                    .or_else(|| timed_out.then(|| Err("LSP request timed out".into())))
                    .map(Reply::Hints),
            };
            if let Some(reply) = reply {
                emit(generation, WorkerEvent::Reply(*id, reply));
                false
            } else {
                true
            }
        });
    }
    // Cancellation has already changed the generation, so teardown does not
    // wait for a shutdown reply from an obsolete or unresponsive server.
    transport.stop();
}
