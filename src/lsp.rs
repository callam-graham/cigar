use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use lsp_types::{ClientCapabilities, InitializeParams, Uri, WorkspaceFolder};
use ropey::Rope;
use serde_json::{Value, json};
use url::Url;

mod client;
pub use client::LspManager;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// Replies are polled every loop iteration, so anything this far back belongs to
/// a request that was abandoned and will never be collected.
const MAX_RESPONSE_BACKLOG: usize = 64;

#[derive(Debug, Default)]
struct LspTransport {
    session: Option<LspSession>,
    last_error: Option<String>,
    response_backlog: VecDeque<Value>,
    notification_backlog: VecDeque<Value>,
    diagnostics: HashMap<String, Vec<DiagnosticItem>>,
    /// Bumped whenever the server publishes new diagnostics, so callers can tell
    /// the set is unchanged without re-fetching and comparing it every frame.
    diagnostics_revision: u64,
    cancellation: Option<(std::sync::Arc<std::sync::atomic::AtomicU64>, u64)>,
}

/// How the server wants document updates delivered. Sending incremental changes
/// to a server that did not advertise support would silently desynchronise its
/// copy of the file, so this is only ever set from the initialize response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextSyncKind {
    Full,
    Incremental,
}

#[derive(Debug)]
struct LspSession {
    child: Child,
    tx: Sender<WriterMessage>,
    rx: Receiver<Value>,
    error_rx: Receiver<String>,
    next_id: i64,
    command: String,
    root: String,
    /// Open documents mapped to the text the server currently has. Keeping the
    /// server's view lets `did_change` send just the edited range instead of
    /// re-serialising the whole file on every keystroke.
    open_docs: HashMap<String, Rope>,
    /// Remember the canonical URI so revisiting an open buffer does not touch
    /// the filesystem, and edits keep using the URI sent in didOpen.
    document_uris: HashMap<PathBuf, String>,
    sync_kind: TextSyncKind,
    reader_thread: Option<thread::JoinHandle<()>>,
    writer_thread: Option<thread::JoinHandle<()>>,
}

impl Drop for LspSession {
    fn drop(&mut self) {
        // Also covers a failed/cancelled initialize, before the transport owns
        // the session. Never leave that partially initialized process running.
        let _ = self.tx.send(WriterMessage::Shutdown);
        terminate_child(&mut self.child);
        if let Some(handle) = self.reader_thread.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.writer_thread.take() {
            let _ = handle.join();
        }
    }
}

#[derive(Debug)]
enum WriterMessage {
    Json(Value),
    Shutdown,
}

#[derive(Debug, Clone)]
pub struct GotoLocation {
    pub path: PathBuf,
    pub line: usize,
    pub col: usize,
}

#[derive(Debug, Clone)]
pub struct CompletionEdit {
    pub insert_text: String,
    pub start_line: usize,
    pub start_col: usize,
    pub end_line: usize,
    pub end_col: usize,
}

#[derive(Debug, Clone)]
pub struct CompletionItemData {
    pub label: String,
    pub detail: String,
    pub edit: CompletionEdit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticItem {
    pub line: usize,
    pub col: usize,
    pub severity: u8,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlayHintItem {
    pub line: usize,
    pub col: usize,
    pub label: String,
    pub padding_left: bool,
    pub padding_right: bool,
}

impl LspTransport {
    pub fn health_check(&self) -> String {
        let checks = [("Rust", "rust-analyzer"), ("Python", "pylsp")];
        let mut lines = Vec::new();
        for (lang, cmd) in checks {
            lines.push(command_health_line(lang, cmd, self.cancellation.as_ref()));
        }
        lines.join(" | ")
    }

    pub fn start(&mut self, command: String, root: &Path) -> Result<String, String> {
        self.stop_session();
        if command.trim().is_empty() {
            return Err("Expected an LSP server command".to_string());
        }

        let mut child = build_lsp_command(&command)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|err| format!("Failed to start server: {err}"))?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "Could not open LSP stdin".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "Could not open LSP stdout".to_string())?;

        let (rx, reader_thread) = spawn_reader(stdout);
        let (tx, error_rx, writer_thread) = spawn_writer(stdin);

        let mut session = LspSession {
            child,
            tx,
            rx,
            error_rx,
            next_id: 1,
            command: command.clone(),
            root: root.display().to_string(),
            open_docs: HashMap::new(),
            document_uris: HashMap::new(),
            sync_kind: TextSyncKind::Full,
            reader_thread: Some(reader_thread),
            writer_thread: Some(writer_thread),
        };

        let id = session.next_id;
        session.next_id += 1;

        let root_uri = path_to_uri(root);
        let root_uri_parsed: Uri = root_uri
            .parse()
            .map_err(|err| format!("Invalid workspace URI: {err}"))?;
        let workspace_folders = Some(vec![WorkspaceFolder {
            uri: root_uri_parsed.clone(),
            name: root
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("workspace")
                .to_string(),
        }]);
        #[allow(deprecated)]
        let init_params = InitializeParams {
            process_id: Some(std::process::id()),
            root_path: None,
            root_uri: Some(root_uri_parsed),
            initialization_options: None,
            capabilities: ClientCapabilities::default(),
            trace: None,
            workspace_folders,
            client_info: None,
            locale: None,
            work_done_progress_params: Default::default(),
        };

        send_request(
            &session.tx,
            id,
            "initialize",
            serde_json::to_value(init_params).unwrap_or_else(|_| json!({})),
        )?;
        let initialize_result = wait_for_response(
            &mut session,
            &mut self.response_backlog,
            &mut self.notification_backlog,
            id,
            REQUEST_TIMEOUT,
            self.cancellation.as_ref(),
        )?;
        session.sync_kind = parse_text_sync_kind(&initialize_result);
        send_notification(&session.tx, "initialized", json!({}))?;

        self.last_error = None;
        self.session = Some(session);

        Ok(format!("LSP started: {command}"))
    }

    pub fn stop(&mut self) -> String {
        if self.stop_session() {
            "LSP stopped".to_string()
        } else {
            "LSP already stopped".to_string()
        }
    }

    pub fn status(&self) -> String {
        if let Some(session) = &self.session {
            let mut status = format!(
                "LSP: running | cmd={} | pid={} | root={}",
                session.command,
                session.child.id(),
                session.root
            );
            if let Some(err) = &self.last_error {
                status.push_str(&format!(" | last_error={err}"));
            }
            return status;
        }
        if let Some(err) = &self.last_error {
            return format!("LSP: stopped | last_error={err}");
        }
        "LSP: stopped".to_string()
    }

    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        if let Some(session) = &mut self.session {
            while let Ok(err) = session.error_rx.try_recv() {
                self.last_error = Some(err);
                changed = true;
            }
        }
        while let Some(message) = self.notification_backlog.pop_front() {
            self.process_incoming(message);
            changed = true;
        }
        let mut inbox = Vec::new();
        let mut disconnected = false;
        if let Some(session) = &mut self.session {
            loop {
                match session.rx.try_recv() {
                    Ok(message) => inbox.push(message),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        for message in inbox {
            self.process_incoming(message);
            changed = true;
        }
        if disconnected {
            self.stop_session();
            self.last_error = Some("LSP connection closed".into());
            changed = true;
        }
        changed
    }

    pub fn did_open(&mut self, path: &Path, language_id: &str, text: &Rope) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if session.document_uris.contains_key(path) {
            return;
        }
        let uri = path_to_uri(path);
        if session.open_docs.contains_key(&uri) {
            session.document_uris.insert(path.to_path_buf(), uri);
            return;
        }
        let result = send_notification(
            &session.tx,
            "textDocument/didOpen",
            json!({
                "textDocument": {
                    "uri": uri,
                    "languageId": language_id,
                    "version": 1,
                    "text": text.to_string(),
                }
            }),
        );
        if let Err(err) = result {
            self.last_error = Some(err);
            return;
        }
        // Rope clones share structure, so keeping the server's view costs the
        // size of the edits rather than a second copy of the file.
        session
            .document_uris
            .insert(path.to_path_buf(), uri.clone());
        session.open_docs.insert(uri, text.clone());
    }

    pub fn did_change(&mut self, path: &Path, version: i32, text: &Rope) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let Some(uri) = session.document_uris.get(path).cloned() else {
            return;
        };
        let Some(previous) = session.open_docs.get(&uri) else {
            return;
        };

        // Identical documents need no notification at all.
        let Some(content_changes) = content_changes(session.sync_kind, previous, text) else {
            return;
        };

        if let Err(err) = send_notification(
            &session.tx,
            "textDocument/didChange",
            json!({
                "textDocument": {
                    "uri": uri,
                    "version": version,
                },
                "contentChanges": content_changes,
            }),
        ) {
            self.last_error = Some(err);
            return;
        }
        if let Some(session) = self.session.as_mut() {
            session.open_docs.insert(uri, text.clone());
        }
    }

    pub fn did_close(&mut self, path: &Path) {
        let uri = self
            .session
            .as_ref()
            .and_then(|session| session.document_uris.get(path))
            .cloned()
            .unwrap_or_else(|| path_to_uri(path));
        if self.diagnostics.remove(&uri).is_some() {
            self.diagnostics_revision = self.diagnostics_revision.wrapping_add(1);
        }

        let Some(session) = self.session.as_mut() else {
            return;
        };
        if session.open_docs.remove(&uri).is_none() {
            return;
        }
        session
            .document_uris
            .retain(|_, known_uri| known_uri != &uri);
        if let Err(err) = send_notification(
            &session.tx,
            "textDocument/didClose",
            json!({
                "textDocument": {
                    "uri": uri,
                }
            }),
        ) {
            self.last_error = Some(err);
        }
    }

    pub fn did_save(&mut self, path: &Path, text: Option<String>) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let Some(uri) = session.document_uris.get(path).cloned() else {
            return;
        };
        if !session.open_docs.contains_key(&uri) {
            return;
        }
        if let Err(err) = send_notification(
            &session.tx,
            "textDocument/didSave",
            json!({
                "textDocument": {
                    "uri": uri,
                },
                "text": text,
            }),
        ) {
            self.last_error = Some(err);
        }
    }

    pub fn request_definition(
        &mut self,
        path: &Path,
        line: usize,
        col: usize,
    ) -> Result<i64, String> {
        let Some(session) = self.session.as_mut() else {
            return Err("LSP is not running".to_string());
        };
        let Some(uri) = session.document_uris.get(path).cloned() else {
            return Err("Current file not opened with LSP".into());
        };
        if !session.open_docs.contains_key(&uri) {
            return Err("Current file not opened with LSP".to_string());
        }

        let id = session.next_id;
        session.next_id += 1;

        send_request(
            &session.tx,
            id,
            "textDocument/definition",
            json!({
                "textDocument": { "uri": uri },
                "position": { "line": line, "character": col }
            }),
        )?;

        Ok(id)
    }

    pub fn request_hover(&mut self, path: &Path, line: usize, col: usize) -> Result<i64, String> {
        let Some(session) = self.session.as_mut() else {
            return Err("LSP is not running".to_string());
        };
        let Some(uri) = session.document_uris.get(path).cloned() else {
            return Err("Current file not opened with LSP".into());
        };
        if !session.open_docs.contains_key(&uri) {
            return Err("Current file not opened with LSP".to_string());
        }

        let id = session.next_id;
        session.next_id += 1;
        send_request(
            &session.tx,
            id,
            "textDocument/hover",
            json!({
                "textDocument": { "uri": uri },
                "position": { "line": line, "character": col }
            }),
        )?;
        Ok(id)
    }

    fn poll_response(&mut self, id: i64) -> Option<Result<Value, String>> {
        let index = self
            .response_backlog
            .iter()
            .position(|message| message.get("id").and_then(Value::as_i64) == Some(id))?;
        let message = self.response_backlog.remove(index)?;
        Some(if let Some(error) = message.get("error") {
            Err(format!("LSP request failed: {error}"))
        } else {
            Ok(message.get("result").cloned().unwrap_or(Value::Null))
        })
    }

    /// Sends a completion request and returns its id. Completion is triggered by
    /// ordinary typing, so it must never block the editor waiting on the server.
    pub fn request_completion(
        &mut self,
        path: &Path,
        line: usize,
        col: usize,
    ) -> Result<i64, String> {
        let Some(session) = self.session.as_mut() else {
            return Err("LSP is not running".to_string());
        };
        let Some(uri) = session.document_uris.get(path).cloned() else {
            return Err("Current file not opened with LSP".into());
        };
        if !session.open_docs.contains_key(&uri) {
            return Err("Current file not opened with LSP".to_string());
        }

        let id = session.next_id;
        session.next_id += 1;
        send_request(
            &session.tx,
            id,
            "textDocument/completion",
            json!({
                "textDocument": { "uri": uri },
                "position": { "line": line, "character": col }
            }),
        )?;
        Ok(id)
    }

    pub fn poll_completion_request(
        &mut self,
        request_id: i64,
        line: usize,
        col: usize,
    ) -> Option<Result<Vec<CompletionItemData>, String>> {
        let idx = self
            .response_backlog
            .iter()
            .position(|msg| msg.get("id").and_then(Value::as_i64) == Some(request_id))?;
        let message = self.response_backlog.remove(idx)?;
        if let Some(err) = message.get("error") {
            return Some(Err(format!("LSP request failed: {err}")));
        }
        let items = message
            .get("result")
            .map(|result| parse_completion_result(result, line, col))
            .unwrap_or_default();
        Some(Ok(items))
    }

    /// Requests hints for a line range. Callers should ask for roughly what is on
    /// screen: asking for the whole file makes the server compute, and this
    /// process parse, hints that will never be drawn.
    pub fn request_inlay_hints(
        &mut self,
        path: &Path,
        start_line: usize,
        end_line: usize,
        end_col: usize,
    ) -> Result<i64, String> {
        let Some(session) = self.session.as_mut() else {
            return Err("LSP is not running".to_string());
        };
        let Some(uri) = session.document_uris.get(path).cloned() else {
            return Err("Current file not opened with LSP".into());
        };
        if !session.open_docs.contains_key(&uri) {
            return Err("Current file not opened with LSP".to_string());
        }

        let id = session.next_id;
        session.next_id += 1;
        send_request(
            &session.tx,
            id,
            "textDocument/inlayHint",
            json!({
                "textDocument": { "uri": uri },
                "range": {
                    "start": { "line": start_line, "character": 0 },
                    "end": { "line": end_line, "character": end_col }
                }
            }),
        )?;
        Ok(id)
    }

    pub fn poll_inlay_hint_request(
        &mut self,
        request_id: i64,
    ) -> Option<Result<Vec<InlayHintItem>, String>> {
        let idx = self
            .response_backlog
            .iter()
            .position(|msg| msg.get("id").and_then(Value::as_i64) == Some(request_id))?;
        let message = self.response_backlog.remove(idx)?;
        if let Some(err) = message.get("error") {
            return Some(Err(format!("LSP request failed: {err}")));
        }
        let result = message
            .get("result")
            .map(parse_inlay_hint_result)
            .unwrap_or_default();
        Some(Ok(result))
    }

    fn process_incoming(&mut self, message: Value) {
        if let Some(method) = message.get("method").and_then(Value::as_str) {
            if method == "textDocument/publishDiagnostics"
                && let Some(params) = message.get("params")
            {
                let uri = params
                    .get("uri")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let list = params
                    .get("diagnostics")
                    .and_then(Value::as_array)
                    .map(|v| v.iter().filter_map(parse_diagnostic).collect::<Vec<_>>())
                    .unwrap_or_default();
                let changed = self.diagnostics.get(&uri) != Some(&list);
                self.diagnostics.insert(uri, list);
                if changed {
                    self.diagnostics_revision = self.diagnostics_revision.wrapping_add(1);
                }
            }
            return;
        }

        if message.get("id").is_some() {
            // Typing fires a completion request per keystroke and abandons the
            // superseded ones, so replies nobody is waiting for arrive routinely.
            // Without a cap they would accumulate for the life of the session.
            while self.response_backlog.len() >= MAX_RESPONSE_BACKLOG {
                self.response_backlog.pop_front();
            }
            self.response_backlog.push_back(message);
        }
    }

    fn stop_session(&mut self) -> bool {
        if let Some(mut session) = self.session.take() {
            let shutdown_id = session.next_id;
            session.next_id += 1;
            let _ = send_request(&session.tx, shutdown_id, "shutdown", json!(null));
            let _ = wait_for_response(
                &mut session,
                &mut self.response_backlog,
                &mut self.notification_backlog,
                shutdown_id,
                Duration::from_secs(1),
                self.cancellation.as_ref(),
            );
            let _ = send_notification(&session.tx, "exit", json!(null));
            let _ = session.tx.send(WriterMessage::Shutdown);
            self.response_backlog.clear();
            self.notification_backlog.clear();
            if !self.diagnostics.is_empty() {
                self.diagnostics.clear();
                self.diagnostics_revision = self.diagnostics_revision.wrapping_add(1);
            }
            return true;
        }
        false
    }
}

impl Drop for LspTransport {
    fn drop(&mut self) {
        self.stop_session();
    }
}

pub fn health_report() -> String {
    let manager = LspTransport::default();
    manager.health_check()
}

fn command_health_line(
    language: &str,
    command: &str,
    cancellation: Option<&(std::sync::Arc<std::sync::atomic::AtomicU64>, u64)>,
) -> String {
    let cancelled = || {
        cancellation.is_some_and(|(generation, expected)| {
            generation.load(std::sync::atomic::Ordering::Acquire) != *expected
        })
    };
    if cancelled() {
        return format!("{language}: check cancelled");
    }
    let Ok(mut child) = Command::new(command)
        .arg("--version")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    else {
        return format!("{language}: {command} not found");
    };
    let deadline = Instant::now() + REQUEST_TIMEOUT;
    loop {
        if cancelled() || Instant::now() >= deadline {
            terminate_child(&mut child);
            return format!("{language}: {command} check cancelled or timed out");
        }
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => thread::sleep(Duration::from_millis(10)),
            Err(_) => {
                terminate_child(&mut child);
                return format!("{language}: {command} unavailable");
            }
        }
    }
    match child.wait_with_output() {
        Ok(output) if output.status.success() => {
            let mut version = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if version.is_empty() {
                version = String::from_utf8_lossy(&output.stderr).trim().to_string();
            }
            if version.is_empty() {
                format!("{language}: {command} OK")
            } else {
                format!("{language}: {command} OK ({version})")
            }
        }
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            if stderr.is_empty() {
                format!("{language}: {command} unavailable")
            } else {
                format!("{language}: {command} unavailable ({stderr})")
            }
        }
        Err(_) => format!("{language}: {command} not found"),
    }
}

fn build_lsp_command(command: &str) -> Command {
    #[cfg(windows)]
    {
        let mut process = Command::new("cmd");
        process.arg("/C").arg(command);
        process
    }

    #[cfg(not(windows))]
    {
        let mut process = Command::new("sh");
        process.arg("-lc").arg(format!("exec {command}"));
        process
    }
}

fn terminate_child(child: &mut Child) {
    #[cfg(windows)]
    if child.try_wait().ok().flatten().is_none() {
        // cmd /C and Python launchers may own descendants holding the pipes.
        // Terminate the tree before joining readers/writers.
        let _ = Command::new("taskkill")
            .args(["/PID", &child.id().to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn spawn_reader(stdout: ChildStdout) -> (Receiver<Value>, thread::JoinHandle<()>) {
    let (tx, rx) = mpsc::channel();
    let handle = thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        while let Ok(value) = read_message(&mut reader) {
            if tx.send(value).is_err() {
                break;
            }
        }
    });
    (rx, handle)
}

fn spawn_writer(
    stdin: ChildStdin,
) -> (
    Sender<WriterMessage>,
    Receiver<String>,
    thread::JoinHandle<()>,
) {
    let (tx, rx) = mpsc::channel();
    let (error_tx, error_rx) = mpsc::channel();
    let handle = thread::spawn(move || {
        let mut stdin = BufWriter::new(stdin);
        while let Ok(message) = rx.recv() {
            match message {
                WriterMessage::Json(message) => {
                    if let Err(err) = write_message(&mut stdin, message) {
                        let _ = error_tx.send(err);
                        break;
                    }
                }
                WriterMessage::Shutdown => break,
            }
        }
    });
    (tx, error_rx, handle)
}

fn send_request(
    tx: &Sender<WriterMessage>,
    id: i64,
    method: &str,
    params: Value,
) -> Result<(), String> {
    send_message(
        tx,
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }),
    )
}

fn send_notification(
    tx: &Sender<WriterMessage>,
    method: &str,
    params: Value,
) -> Result<(), String> {
    send_message(
        tx,
        json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        }),
    )
}

/// Builds the `contentChanges` payload for a `didChange`. Returns `None` when
/// the document is unchanged and no notification is warranted.
fn content_changes(sync_kind: TextSyncKind, previous: &Rope, text: &Rope) -> Option<Value> {
    match sync_kind {
        TextSyncKind::Incremental => {
            let change = single_replacement(previous, text)?;
            Some(json!([{
                "range": {
                    "start": { "line": change.start.0, "character": change.start.1 },
                    "end": { "line": change.end.0, "character": change.end.1 },
                },
                "rangeLength": change.range_length,
                "text": change.text,
            }]))
        }
        TextSyncKind::Full => {
            if previous == text {
                return None;
            }
            Some(json!([{ "text": text.to_string() }]))
        }
    }
}

/// A single ranged edit that turns one document into another. Positions are LSP
/// positions: zero-based line, UTF-16 code units within the line.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SingleReplacement {
    start: (usize, usize),
    end: (usize, usize),
    /// UTF-16 length of the replaced span, for servers that still read the
    /// deprecated `rangeLength` field.
    range_length: usize,
    text: String,
}

/// The smallest single replacement turning `old` into `new`, found by trimming
/// the shared prefix and suffix. Returns `None` when the documents match.
///
/// Deriving the edit from the two texts rather than threading edit ranges
/// through every buffer mutation means undo, redo, multi-cursor edits and
/// clipboard pastes are all handled by construction, and the server's copy
/// cannot drift out of step with a mutation someone forgot to instrument.
fn single_replacement(old: &Rope, new: &Rope) -> Option<SingleReplacement> {
    if old == new {
        return None;
    }

    let mut prefix = common_prefix_bytes(old, new);
    while prefix > 0 && !is_char_start(old, prefix) {
        prefix -= 1;
    }

    let max_suffix = old.len_bytes().min(new.len_bytes()) - prefix;
    let mut suffix = common_suffix_bytes(old, new, max_suffix);
    while suffix > 0 && !is_char_start(old, old.len_bytes() - suffix) {
        suffix -= 1;
    }

    let old_start = prefix;
    let old_end = old.len_bytes() - suffix;
    let new_start = prefix;
    let new_end = new.len_bytes() - suffix;

    let start = byte_to_position(old, old_start);
    let end = byte_to_position(old, old_end);
    let range_length = utf16_len(&old.byte_slice(old_start..old_end));

    Some(SingleReplacement {
        start,
        end,
        range_length,
        text: new.byte_slice(new_start..new_end).to_string(),
    })
}

/// Whether `byte_idx` sits on a character boundary.
fn is_char_start(rope: &Rope, byte_idx: usize) -> bool {
    if byte_idx == 0 || byte_idx >= rope.len_bytes() {
        return true;
    }
    rope.char_to_byte(rope.byte_to_char(byte_idx)) == byte_idx
}

fn common_prefix_bytes(old: &Rope, new: &Rope) -> usize {
    let mut old_chunks = old.chunks();
    let mut new_chunks = new.chunks();
    let mut old_buf: &[u8] = &[];
    let mut new_buf: &[u8] = &[];
    let mut total = 0usize;

    loop {
        while old_buf.is_empty() {
            match old_chunks.next() {
                Some(chunk) => old_buf = chunk.as_bytes(),
                None => return total,
            }
        }
        while new_buf.is_empty() {
            match new_chunks.next() {
                Some(chunk) => new_buf = chunk.as_bytes(),
                None => return total,
            }
        }
        let n = old_buf.len().min(new_buf.len());
        // `new` is almost always a clone of `previous` with one small edit, so
        // most leaves are literally the same allocation. Identical pointers mean
        // identical bytes, and a bulk slice compare beats a byte-at-a-time scan
        // for the rest; only the chunk that actually differs is scanned.
        if shared_memory(old_buf, new_buf, n) || old_buf[..n] == new_buf[..n] {
            total += n;
            old_buf = &old_buf[n..];
            new_buf = &new_buf[n..];
            continue;
        }
        return total
            + old_buf[..n]
                .iter()
                .zip(new_buf[..n].iter())
                .take_while(|(a, b)| a == b)
                .count();
    }
}

/// Whether the first `n` bytes of both slices are the same memory, which makes
/// a byte comparison unnecessary.
fn shared_memory(a: &[u8], b: &[u8], n: usize) -> bool {
    n > 0 && a.len() >= n && b.len() >= n && std::ptr::eq(a.as_ptr(), b.as_ptr())
}

fn common_suffix_bytes(old: &Rope, new: &Rope, limit: usize) -> usize {
    let (mut old_chunks, ..) = old.chunks_at_byte(old.len_bytes());
    let (mut new_chunks, ..) = new.chunks_at_byte(new.len_bytes());
    let mut old_buf: &[u8] = &[];
    let mut new_buf: &[u8] = &[];
    let mut total = 0usize;

    loop {
        if total >= limit {
            return limit;
        }
        while old_buf.is_empty() {
            match old_chunks.prev() {
                Some(chunk) => old_buf = chunk.as_bytes(),
                None => return total,
            }
        }
        while new_buf.is_empty() {
            match new_chunks.prev() {
                Some(chunk) => new_buf = chunk.as_bytes(),
                None => return total,
            }
        }
        let n = old_buf.len().min(new_buf.len()).min(limit - total);
        let old_tail = &old_buf[old_buf.len() - n..];
        let new_tail = &new_buf[new_buf.len() - n..];
        if shared_memory(old_tail, new_tail, n) || old_tail == new_tail {
            total += n;
            old_buf = &old_buf[..old_buf.len() - n];
            new_buf = &new_buf[..new_buf.len() - n];
            continue;
        }
        // The tails differ, so the run of shared bytes ends inside this window.
        return total
            + old_tail
                .iter()
                .rev()
                .zip(new_tail.iter().rev())
                .take_while(|(a, b)| a == b)
                .count();
    }
}

/// Byte offset to a zero-based (line, UTF-16 column) LSP position.
fn byte_to_position(rope: &Rope, byte_idx: usize) -> (usize, usize) {
    let char_idx = rope.byte_to_char(byte_idx.min(rope.len_bytes()));
    let line = rope.char_to_line(char_idx);
    let line_start = rope.line_to_char(line);
    (line, utf16_len(&rope.slice(line_start..char_idx)))
}

fn utf16_len(slice: &ropey::RopeSlice<'_>) -> usize {
    slice.chars().map(|ch| ch.len_utf16()).sum()
}

/// Reads the server's document sync preference out of the initialize response.
/// Anything unrecognised falls back to full-document sync, which every server
/// understands.
fn parse_text_sync_kind(initialize_result: &Value) -> TextSyncKind {
    let sync = initialize_result
        .get("result")
        .and_then(|result| result.get("capabilities"))
        .and_then(|capabilities| capabilities.get("textDocumentSync"));
    let change = match sync {
        // `textDocumentSync` is either the kind itself or options containing it.
        Some(Value::Number(number)) => number.as_i64(),
        Some(Value::Object(options)) => options.get("change").and_then(Value::as_i64),
        _ => None,
    };
    match change {
        Some(2) => TextSyncKind::Incremental,
        _ => TextSyncKind::Full,
    }
}

fn send_message(tx: &Sender<WriterMessage>, message: Value) -> Result<(), String> {
    tx.send(WriterMessage::Json(message))
        .map_err(|err| format!("LSP send queue error: {err}"))
}

fn write_message<W: Write>(stdin: &mut BufWriter<W>, message: Value) -> Result<(), String> {
    let body = serde_json::to_vec(&message).map_err(|err| format!("LSP encode error: {err}"))?;
    write!(stdin, "Content-Length: {}\r\n\r\n", body.len())
        .map_err(|err| format!("LSP write header error: {err}"))?;
    stdin
        .write_all(&body)
        .map_err(|err| format!("LSP write body error: {err}"))?;
    stdin
        .flush()
        .map_err(|err| format!("LSP flush error: {err}"))
}

fn wait_for_response(
    session: &mut LspSession,
    response_backlog: &mut VecDeque<Value>,
    notification_backlog: &mut VecDeque<Value>,
    expected_id: i64,
    timeout: Duration,
    cancellation: Option<&(std::sync::Arc<std::sync::atomic::AtomicU64>, u64)>,
) -> Result<Value, String> {
    if let Some(idx) = response_backlog
        .iter()
        .position(|msg| msg.get("id").and_then(Value::as_i64) == Some(expected_id))
        && let Some(message) = response_backlog.remove(idx)
    {
        if let Some(err) = message.get("error") {
            return Err(format!("LSP request failed: {err}"));
        }
        return Ok(message);
    }

    let deadline = Instant::now() + timeout;
    loop {
        if cancellation.is_some_and(|(generation, expected)| {
            generation.load(std::sync::atomic::Ordering::Acquire) != *expected
        }) {
            return Err("LSP request cancelled".to_string());
        }
        let now = Instant::now();
        if now >= deadline {
            return Err("LSP request timed out".to_string());
        }
        let wait = deadline.saturating_duration_since(now);
        match session
            .rx
            .recv_timeout(wait.min(Duration::from_millis(100)))
        {
            Ok(message) => {
                if message.get("method").is_some() {
                    notification_backlog.push_back(message);
                    continue;
                }
                let id = message.get("id").and_then(Value::as_i64);
                if id == Some(expected_id) {
                    if let Some(err) = message.get("error") {
                        return Err(format!("LSP request failed: {err}"));
                    }
                    return Ok(message);
                }
                response_backlog.push_back(message);
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => {
                return Err("LSP connection closed".to_string());
            }
        }
    }
}

fn read_message<R>(reader: &mut BufReader<R>) -> Result<Value, String>
where
    R: Read,
{
    let mut content_len = None;
    loop {
        let mut line = String::new();
        let bytes = reader
            .read_line(&mut line)
            .map_err(|err| format!("LSP read header error: {err}"))?;
        if bytes == 0 {
            return Err("LSP server closed output".to_string());
        }
        if line == "\r\n" {
            break;
        }

        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("Content-Length")
        {
            content_len = value.trim().parse::<usize>().ok();
        }
    }

    let len = content_len.ok_or_else(|| "LSP missing Content-Length".to_string())?;
    let mut body = vec![0u8; len];
    reader
        .read_exact(&mut body)
        .map_err(|err| format!("LSP read body error: {err}"))?;

    serde_json::from_slice(&body).map_err(|err| format!("LSP JSON parse error: {err}"))
}

fn path_to_uri(path: &Path) -> String {
    let absolute = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    Url::from_file_path(&absolute)
        .ok()
        .map(|url| url.to_string())
        .unwrap_or_else(|| format!("file://{}", absolute.to_string_lossy().replace('\\', "/")))
}

fn uri_to_path(uri: &str) -> Option<PathBuf> {
    Url::parse(uri).ok()?.to_file_path().ok()
}

fn parse_goto_result(result: &Value) -> Option<GotoLocation> {
    if result.is_null() {
        return None;
    }

    if let Some(arr) = result.as_array() {
        for item in arr {
            if let Some(location) = parse_single_location(item) {
                return Some(location);
            }
        }
        return None;
    }

    parse_single_location(result)
}

fn parse_single_location(value: &Value) -> Option<GotoLocation> {
    if let (Some(uri), Some(range)) = (value.get("uri").and_then(Value::as_str), value.get("range"))
    {
        return build_location(uri, range);
    }

    if let (Some(uri), Some(range)) = (
        value.get("targetUri").and_then(Value::as_str),
        value.get("targetSelectionRange"),
    ) {
        return build_location(uri, range);
    }

    None
}

fn build_location(uri: &str, range: &Value) -> Option<GotoLocation> {
    let path = uri_to_path(uri)?;
    let start = range.get("start")?;
    let line = start.get("line")?.as_u64()? as usize;
    let col = start.get("character")?.as_u64()? as usize;
    Some(GotoLocation { path, line, col })
}

fn parse_hover_result(result: &Value) -> Option<String> {
    let contents = result.get("contents")?;
    if let Some(text) = contents.as_str() {
        return Some(text.to_string());
    }
    if let Some(marked) = contents.as_array() {
        let merged = marked
            .iter()
            .filter_map(marked_string_to_text)
            .collect::<Vec<_>>()
            .join("\n");
        if !merged.is_empty() {
            return Some(merged);
        }
    }
    marked_string_to_text(contents)
}

fn marked_string_to_text(value: &Value) -> Option<String> {
    if let Some(text) = value.as_str() {
        return Some(text.to_string());
    }
    if let Some(text) = value.get("value").and_then(Value::as_str) {
        return Some(text.to_string());
    }
    None
}

fn parse_completion_result(result: &Value, line: usize, col: usize) -> Vec<CompletionItemData> {
    let items = if let Some(arr) = result.as_array() {
        arr
    } else if let Some(arr) = result.get("items").and_then(Value::as_array) {
        arr
    } else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for item in items {
        let Some(label) = item.get("label").and_then(Value::as_str) else {
            continue;
        };
        let detail = item
            .get("detail")
            .and_then(Value::as_str)
            .unwrap_or("lsp")
            .to_string();

        let default_insert = item
            .get("insertText")
            .and_then(Value::as_str)
            .unwrap_or(label)
            .to_string();

        let (insert_text, start_line, start_col, end_line, end_col) =
            if let Some(text_edit) = item.get("textEdit") {
                parse_text_edit(text_edit, &default_insert, line, col)
            } else {
                (default_insert, line, col, line, col)
            };

        out.push(CompletionItemData {
            label: label.to_string(),
            detail,
            edit: CompletionEdit {
                insert_text,
                start_line,
                start_col,
                end_line,
                end_col,
            },
        });
    }
    out
}

fn parse_text_edit(
    text_edit: &Value,
    fallback: &str,
    line: usize,
    col: usize,
) -> (String, usize, usize, usize, usize) {
    let new_text = text_edit
        .get("newText")
        .and_then(Value::as_str)
        .unwrap_or(fallback)
        .to_string();

    let range = text_edit.get("range").or_else(|| text_edit.get("insert"));
    let Some(range) = range else {
        return (new_text, line, col, line, col);
    };

    let start = range.get("start");
    let end = range.get("end");
    let (Some(start), Some(end)) = (start, end) else {
        return (new_text, line, col, line, col);
    };

    let sl = start
        .get("line")
        .and_then(Value::as_u64)
        .unwrap_or(line as u64) as usize;
    let sc = start
        .get("character")
        .and_then(Value::as_u64)
        .unwrap_or(col as u64) as usize;
    let el = end
        .get("line")
        .and_then(Value::as_u64)
        .unwrap_or(line as u64) as usize;
    let ec = end
        .get("character")
        .and_then(Value::as_u64)
        .unwrap_or(col as u64) as usize;
    (new_text, sl, sc, el, ec)
}

fn parse_diagnostic(value: &Value) -> Option<DiagnosticItem> {
    let range = value.get("range")?;
    let start = range.get("start")?;
    let line = start.get("line")?.as_u64()? as usize;
    let col = start.get("character")?.as_u64()? as usize;
    let severity = value.get("severity").and_then(Value::as_u64).unwrap_or(3) as u8;
    let message = value
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("diagnostic")
        .to_string();
    Some(DiagnosticItem {
        line,
        col,
        severity,
        message,
    })
}

fn parse_inlay_hint_result(result: &Value) -> Vec<InlayHintItem> {
    let Some(items) = result.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let Some(position) = item.get("position") else {
            continue;
        };
        let Some(line) = position.get("line").and_then(Value::as_u64) else {
            continue;
        };
        let Some(col) = position.get("character").and_then(Value::as_u64) else {
            continue;
        };
        let label = parse_inlay_hint_label(item.get("label"));
        if label.is_empty() {
            continue;
        }
        out.push(InlayHintItem {
            line: line as usize,
            col: col as usize,
            label,
            padding_left: item
                .get("paddingLeft")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            padding_right: item
                .get("paddingRight")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        });
    }
    out
}

fn parse_inlay_hint_label(label: Option<&Value>) -> String {
    let Some(label) = label else {
        return String::new();
    };
    if let Some(text) = label.as_str() {
        return text.to_string();
    }
    if let Some(parts) = label.as_array() {
        return parts
            .iter()
            .filter_map(|part| part.get("value").and_then(Value::as_str))
            .collect::<String>();
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::{parse_inlay_hint_result, path_to_uri, uri_to_path};
    use serde_json::json;

    #[test]
    fn file_uri_roundtrip_with_spaces() {
        let path = std::env::temp_dir().join("cigar test.rs");
        let uri = path_to_uri(&path);
        let back = uri_to_path(&uri).expect("uri should convert back to path");
        assert_eq!(back, path);
    }

    #[test]
    fn parse_inlay_hints_supports_string_and_part_labels() {
        let parsed = parse_inlay_hint_result(&json!([
            {
                "position": { "line": 2, "character": 8 },
                "label": ": i32",
                "paddingLeft": true,
                "paddingRight": false
            },
            {
                "position": { "line": 4, "character": 3 },
                "label": [
                    { "value": "name" },
                    { "value": ": " },
                    { "value": "&str" }
                ],
                "paddingLeft": false,
                "paddingRight": true
            }
        ]));

        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].line, 2);
        assert_eq!(parsed[0].col, 8);
        assert_eq!(parsed[0].label, ": i32");
        assert!(parsed[0].padding_left);
        assert!(!parsed[0].padding_right);
        assert_eq!(parsed[1].label, "name: &str");
        assert!(!parsed[1].padding_left);
        assert!(parsed[1].padding_right);
    }
}

#[cfg(test)]
mod incremental_sync_tests {
    use super::*;

    #[test]
    fn open_document_revisit_and_edits_keep_the_original_uri() {
        // Use an inert child handle; protocol messages are captured directly
        // without an installed language server or an initialize round trip.
        let mut child = Command::new(std::env::current_exe().unwrap())
            .arg("--list")
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        child.wait().unwrap();
        let (tx, messages) = mpsc::channel();
        let (_, rx) = mpsc::channel();
        let (_, error_rx) = mpsc::channel();
        let path = PathBuf::from("cached-document.py");
        // Deliberately differs from canonicalizing `path` again, as can happen
        // when a symlink target changes or a file is removed while still open.
        let uri = "file:///original-target.py".to_string();
        let old = Rope::from_str("value = 1\n");
        let mut manager = LspTransport::default();
        manager.session = Some(LspSession {
            child,
            tx,
            rx,
            error_rx,
            next_id: 1,
            command: "test".into(),
            root: String::new(),
            open_docs: HashMap::from([(uri.clone(), old.clone())]),
            document_uris: HashMap::from([(path.clone(), uri.clone())]),
            sync_kind: TextSyncKind::Incremental,
            reader_thread: None,
            writer_thread: None,
        });
        manager.did_open(&path, "python", &old);
        assert!(
            messages.try_recv().is_err(),
            "revisits must not resend didOpen"
        );
        manager.did_change(&path, 2, &Rope::from_str("value = 2\n"));
        manager.did_save(&path, None);
        manager.did_close(&path);
        for method in [
            "textDocument/didChange",
            "textDocument/didSave",
            "textDocument/didClose",
        ] {
            let WriterMessage::Json(message) = messages.try_recv().unwrap() else {
                panic!("expected notification");
            };
            assert_eq!(message["method"], method);
            assert_eq!(message["params"]["textDocument"]["uri"], uri);
        }
        let session = manager.session.take().unwrap();
        assert!(session.open_docs.is_empty());
        assert!(session.document_uris.is_empty());
    }

    /// Applies a replacement the way a language server would: resolve the LSP
    /// positions against the document it currently holds, then splice. If this
    /// round-trips for every edit, the server's copy cannot drift.
    fn apply(old: &Rope, replacement: &SingleReplacement) -> Rope {
        let to_char = |(line, utf16_col): (usize, usize)| {
            let line_start = old.line_to_char(line);
            let mut consumed = 0usize;
            let mut char_idx = line_start;
            for ch in old.chars_at(line_start) {
                if consumed >= utf16_col {
                    break;
                }
                consumed += ch.len_utf16();
                char_idx += 1;
            }
            char_idx
        };
        let start = to_char(replacement.start);
        let end = to_char(replacement.end);
        let mut out = old.clone();
        out.remove(start..end);
        out.insert(start, &replacement.text);
        out
    }

    #[track_caller]
    fn assert_round_trips(old: &str, new: &str) {
        let old_rope = Rope::from_str(old);
        let new_rope = Rope::from_str(new);
        match single_replacement(&old_rope, &new_rope) {
            None => assert_eq!(old, new, "no change reported for differing documents"),
            Some(replacement) => {
                let rebuilt = apply(&old_rope, &replacement);
                assert_eq!(
                    rebuilt.to_string(),
                    new,
                    "replacement {replacement:?} did not turn {old:?} into {new:?}"
                );
            }
        }
    }

    #[test]
    fn identical_documents_produce_no_change() {
        let rope = Rope::from_str("fn main() {}\n");
        assert_eq!(single_replacement(&rope, &rope.clone()), None);
    }

    #[test]
    fn single_keystroke_sends_only_the_typed_character() {
        let old = Rope::from_str("let a = 1;\nlet b = 2;\n");
        let new = Rope::from_str("let a = 1;\nlet bx = 2;\n");
        let change = single_replacement(&old, &new).expect("change");

        assert_eq!(change.text, "x");
        // Column 5 is just past "let b" on the second line.
        assert_eq!(change.start, (1, 5));
        assert_eq!(change.end, (1, 5));
        assert_eq!(change.range_length, 0);
        assert_eq!(
            apply(&old, &change).to_string(),
            "let a = 1;\nlet bx = 2;\n"
        );
    }

    #[test]
    fn deletion_reports_an_empty_replacement_over_the_removed_span() {
        let old = Rope::from_str("alpha beta gamma\n");
        let new = Rope::from_str("alpha gamma\n");
        let change = single_replacement(&old, &new).expect("change");

        assert_eq!(change.text, "");
        assert_eq!(change.start, (0, 6));
        assert_eq!(change.end, (0, 11));
        assert_eq!(change.range_length, 5);
    }

    #[test]
    fn round_trips_across_edit_shapes() {
        let cases = [
            ("", "a"),
            ("a", ""),
            ("", ""),
            ("abc", "abc"),
            ("abc", "abxc"),
            ("abc", "xabc"),
            ("abc", "abcx"),
            ("abc", "ac"),
            ("abc", "c"),
            ("abc", "ab"),
            ("abc", "xyz"),
            ("one\ntwo\nthree\n", "one\ntwo two\nthree\n"),
            ("one\ntwo\nthree\n", "one\nthree\n"),
            ("one\ntwo\nthree\n", "one\ntwo\nthree\nfour\n"),
            ("one\ntwo\nthree\n", "\n"),
            ("aaaa", "aa"),
            ("aa", "aaaa"),
            ("abab", "abababab"),
            ("\n\n\n", "\n\n"),
        ];
        for (old, new) in cases {
            assert_round_trips(old, new);
        }
    }

    #[test]
    fn round_trips_with_multibyte_and_astral_characters() {
        let cases = [
            ("héllo wörld", "héllo wxörld"),
            ("héllo wörld", "héllo wrld"),
            ("naïve", "naive"),
            ("日本語のテキスト", "日本語のテキスト!"),
            ("日本語のテキスト", "日本のテキスト"),
            ("a😀b", "a😀xb"),
            ("a😀b", "ab"),
            ("😀😀😀", "😀😀"),
            ("emoji 👨‍👩‍👧 family", "emoji 👨‍👩‍👧‍👦 family"),
            ("línea uno\nlínea dos\n", "línea uno\nlínea DOS\n"),
        ];
        for (old, new) in cases {
            assert_round_trips(old, new);
        }
    }

    #[test]
    fn astral_characters_count_as_two_utf16_units() {
        // The server reads columns as UTF-16 code units, so an emoji before the
        // edit point must advance the column by two, not one.
        let old = Rope::from_str("😀abc");
        let new = Rope::from_str("😀abXc");
        let change = single_replacement(&old, &new).expect("change");

        assert_eq!(change.text, "X");
        assert_eq!(change.start, (0, 4), "2 for the emoji plus 2 for \"ab\"");
        assert_eq!(change.end, (0, 4));
    }

    #[test]
    fn edits_never_split_a_multibyte_character() {
        // "ä" and "ö" share a leading byte, so a naive byte diff would land
        // mid-character here.
        let old = Rope::from_str("xäy");
        let new = Rope::from_str("xöy");
        let change = single_replacement(&old, &new).expect("change");

        assert!(
            change.text.chars().count() > 0 || change.range_length > 0,
            "expected a real edit"
        );
        assert_eq!(apply(&old, &change).to_string(), "xöy");
    }

    #[test]
    fn round_trips_over_randomised_edits() {
        // Deterministic xorshift: reproducible without a dev-dependency.
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let alphabet: Vec<char> = "ab\nc é😀\t".chars().collect();

        for _ in 0..2_000 {
            let len = (next() % 40) as usize;
            let old: String = (0..len)
                .map(|_| alphabet[(next() as usize) % alphabet.len()])
                .collect();

            let chars: Vec<char> = old.chars().collect();
            let mut new_chars = chars.clone();
            match next() % 3 {
                0 if !new_chars.is_empty() => {
                    let at = (next() as usize) % new_chars.len();
                    new_chars.remove(at);
                }
                1 => {
                    let at = (next() as usize) % (new_chars.len() + 1);
                    new_chars.insert(at, alphabet[(next() as usize) % alphabet.len()]);
                }
                _ if !new_chars.is_empty() => {
                    let at = (next() as usize) % new_chars.len();
                    new_chars[at] = alphabet[(next() as usize) % alphabet.len()];
                }
                _ => {}
            }
            let new: String = new_chars.into_iter().collect();
            assert_round_trips(&old, &new);
        }
    }

    #[test]
    fn incremental_payload_carries_only_the_edited_range() {
        let previous = Rope::from_str("fn main() {\n    let x = 1;\n}\n");
        let text = Rope::from_str("fn main() {\n    let xy = 1;\n}\n");

        let payload =
            content_changes(TextSyncKind::Incremental, &previous, &text).expect("changed document");
        let change = &payload.as_array().expect("array")[0];

        assert_eq!(change["text"], "y");
        assert_eq!(change["range"]["start"]["line"], 1);
        assert_eq!(change["range"]["start"]["character"], 9);
        assert_eq!(change["range"]["end"]["character"], 9);
        assert!(
            change.get("range").is_some(),
            "incremental payloads must be ranged"
        );
    }

    #[test]
    fn full_sync_payload_carries_the_whole_document() {
        let previous = Rope::from_str("one\n");
        let text = Rope::from_str("one\ntwo\n");

        let payload =
            content_changes(TextSyncKind::Full, &previous, &text).expect("changed document");
        let change = &payload.as_array().expect("array")[0];

        assert_eq!(change["text"], "one\ntwo\n");
        assert!(
            change.get("range").is_none(),
            "full sync must not send a range"
        );
    }

    #[test]
    fn unchanged_documents_send_nothing_under_either_sync_kind() {
        let rope = Rope::from_str("unchanged\n");
        assert!(content_changes(TextSyncKind::Incremental, &rope, &rope.clone()).is_none());
        assert!(content_changes(TextSyncKind::Full, &rope, &rope.clone()).is_none());
    }

    #[test]
    fn sync_kind_comes_from_the_initialize_response() {
        let numeric = json!({ "result": { "capabilities": { "textDocumentSync": 2 } } });
        assert_eq!(parse_text_sync_kind(&numeric), TextSyncKind::Incremental);

        let options =
            json!({ "result": { "capabilities": { "textDocumentSync": { "change": 2 } } } });
        assert_eq!(parse_text_sync_kind(&options), TextSyncKind::Incremental);

        let full = json!({ "result": { "capabilities": { "textDocumentSync": 1 } } });
        assert_eq!(parse_text_sync_kind(&full), TextSyncKind::Full);

        let none = json!({ "result": { "capabilities": { "textDocumentSync": 0 } } });
        assert_eq!(parse_text_sync_kind(&none), TextSyncKind::Full);

        // An unknown or absent capability must fall back to full sync, which
        // every server understands.
        let missing = json!({ "result": { "capabilities": {} } });
        assert_eq!(parse_text_sync_kind(&missing), TextSyncKind::Full);
        assert_eq!(parse_text_sync_kind(&json!({})), TextSyncKind::Full);
    }
}
