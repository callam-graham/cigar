use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use lsp_types::{ClientCapabilities, InitializeParams, Uri, WorkspaceFolder};
use serde_json::{Value, json};
use url::Url;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// Replies are polled every loop iteration, so anything this far back belongs to
/// a request that was abandoned and will never be collected.
const MAX_RESPONSE_BACKLOG: usize = 64;

#[derive(Debug, Default)]
pub struct LspManager {
    session: Option<LspSession>,
    last_error: Option<String>,
    response_backlog: VecDeque<Value>,
    notification_backlog: VecDeque<Value>,
    diagnostics: HashMap<String, Vec<DiagnosticItem>>,
    /// Bumped whenever the server publishes new diagnostics, so callers can tell
    /// the set is unchanged without re-fetching and comparing it every frame.
    diagnostics_revision: u64,
    #[cfg(test)]
    mock_goto_definition: Option<Result<Option<GotoLocation>, String>>,
    #[cfg(test)]
    last_did_change: Option<(PathBuf, i32, String)>,
    #[cfg(test)]
    last_did_close: Option<PathBuf>,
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
    open_docs: HashSet<String>,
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

impl LspManager {
    pub fn current_command(&self) -> Option<&str> {
        self.session
            .as_ref()
            .map(|session| session.command.as_str())
    }

    pub fn health_check(&self) -> String {
        let checks = [("Rust", "rust-analyzer"), ("Python", "pylsp")];
        let mut lines = Vec::new();
        for (lang, cmd) in checks {
            lines.push(command_health_line(lang, cmd));
        }
        lines.join(" | ")
    }

    pub fn status_brief(&self) -> String {
        if let Some(session) = &self.session {
            return format!("LSP: {}", session.command);
        }
        if let Some(err) = &self.last_error {
            return format!("LSP: stopped ({err})");
        }
        "LSP: stopped".to_string()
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

        let rx = spawn_reader(stdout);
        let (tx, error_rx) = spawn_writer(stdin);

        let mut session = LspSession {
            child,
            tx,
            rx,
            error_rx,
            next_id: 1,
            command: command.clone(),
            root: root.display().to_string(),
            open_docs: HashSet::new(),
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
        let _ = wait_for_response(
            &mut session,
            &mut self.response_backlog,
            &mut self.notification_backlog,
            id,
            REQUEST_TIMEOUT,
        )?;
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
        if let Some(session) = &mut self.session {
            while let Ok(message) = session.rx.try_recv() {
                inbox.push(message);
            }
        }
        for message in inbox {
            self.process_incoming(message);
            changed = true;
        }
        changed
    }

    pub fn did_open(&mut self, path: &Path, language_id: &str, text: String) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let uri = path_to_uri(path);
        if session.open_docs.contains(&uri) {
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
                    "text": text,
                }
            }),
        );
        if let Err(err) = result {
            self.last_error = Some(err);
            return;
        }
        session.open_docs.insert(uri);
    }

    pub fn did_change(&mut self, path: &Path, version: i32, text: String) {
        #[cfg(test)]
        {
            self.last_did_change = Some((path.to_path_buf(), version, text.clone()));
        }
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let uri = path_to_uri(path);
        if !session.open_docs.contains(&uri) {
            return;
        }
        if let Err(err) = send_notification(
            &session.tx,
            "textDocument/didChange",
            json!({
                "textDocument": {
                    "uri": uri,
                    "version": version,
                },
                "contentChanges": [
                    {
                        "text": text,
                    }
                ]
            }),
        ) {
            self.last_error = Some(err);
        }
    }

    pub fn did_close(&mut self, path: &Path) {
        #[cfg(test)]
        {
            self.last_did_close = Some(path.to_path_buf());
        }
        let uri = path_to_uri(path);
        self.diagnostics.remove(&uri);

        let Some(session) = self.session.as_mut() else {
            return;
        };
        if !session.open_docs.remove(&uri) {
            return;
        }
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
        let uri = path_to_uri(path);
        if !session.open_docs.contains(&uri) {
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

    pub fn goto_definition(
        &mut self,
        path: &Path,
        line: usize,
        col: usize,
    ) -> Result<Option<GotoLocation>, String> {
        #[cfg(test)]
        if let Some(result) = self.mock_goto_definition.clone() {
            return result;
        }
        let Some(session) = self.session.as_mut() else {
            return Err("LSP is not running".to_string());
        };
        let uri = path_to_uri(path);
        if !session.open_docs.contains(&uri) {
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

        let response = wait_for_response(
            session,
            &mut self.response_backlog,
            &mut self.notification_backlog,
            id,
            REQUEST_TIMEOUT,
        )?;
        let Some(result) = response.get("result") else {
            return Ok(None);
        };
        Ok(parse_goto_result(result))
    }

    pub fn hover(
        &mut self,
        path: &Path,
        line: usize,
        col: usize,
    ) -> Result<Option<String>, String> {
        let Some(session) = self.session.as_mut() else {
            return Err("LSP is not running".to_string());
        };
        let uri = path_to_uri(path);
        if !session.open_docs.contains(&uri) {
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
        let response = wait_for_response(
            session,
            &mut self.response_backlog,
            &mut self.notification_backlog,
            id,
            REQUEST_TIMEOUT,
        )?;
        let Some(result) = response.get("result") else {
            return Ok(None);
        };
        Ok(parse_hover_result(result))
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
        let uri = path_to_uri(path);
        if !session.open_docs.contains(&uri) {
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

    pub fn diagnostics_revision(&self) -> u64 {
        self.diagnostics_revision
    }

    pub fn diagnostics_for_path(&self, path: &Path) -> Vec<DiagnosticItem> {
        let uri = path_to_uri(path);
        self.diagnostics.get(&uri).cloned().unwrap_or_default()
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
        let uri = path_to_uri(path);
        if !session.open_docs.contains(&uri) {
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
            );
            let _ = send_notification(&session.tx, "exit", json!(null));
            let _ = session.tx.send(WriterMessage::Shutdown);
            let _ = session.child.kill();
            let _ = session.child.wait();
            self.response_backlog.clear();
            self.notification_backlog.clear();
            self.diagnostics.clear();
            return true;
        }
        false
    }
}

pub fn health_report() -> String {
    let manager = LspManager::default();
    manager.health_check()
}

#[cfg(test)]
impl LspManager {
    pub(crate) fn set_mock_goto_definition(
        &mut self,
        result: Result<Option<GotoLocation>, String>,
    ) {
        self.mock_goto_definition = Some(result);
    }

    pub(crate) fn set_test_diagnostics(&mut self, path: &Path, diagnostics: Vec<DiagnosticItem>) {
        let uri = path_to_uri(path);
        self.diagnostics.insert(uri, diagnostics);
    }

    pub(crate) fn last_did_change(&self) -> Option<(PathBuf, i32, String)> {
        self.last_did_change.clone()
    }

    pub(crate) fn last_did_close(&self) -> Option<PathBuf> {
        self.last_did_close.clone()
    }
}

fn command_health_line(language: &str, command: &str) -> String {
    match Command::new(command).arg("--version").output() {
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
        process.arg("-lc").arg(command);
        process
    }
}

fn spawn_reader(stdout: ChildStdout) -> Receiver<Value> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        while let Ok(value) = read_message(&mut reader) {
            if tx.send(value).is_err() {
                break;
            }
        }
    });
    rx
}

fn spawn_writer(stdin: ChildStdin) -> (Sender<WriterMessage>, Receiver<String>) {
    let (tx, rx) = mpsc::channel();
    let (error_tx, error_rx) = mpsc::channel();
    thread::spawn(move || {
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
    (tx, error_rx)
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

fn send_message(tx: &Sender<WriterMessage>, message: Value) -> Result<(), String> {
    tx.send(WriterMessage::Json(message))
        .map_err(|err| format!("LSP send queue error: {err}"))
}

fn write_message(stdin: &mut BufWriter<ChildStdin>, message: Value) -> Result<(), String> {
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
