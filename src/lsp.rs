use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use lsp_types::{ClientCapabilities, InitializeParams};
use serde_json::{Value, json};

#[derive(Debug, Default)]
pub struct LspManager {
    session: Option<LspSession>,
    last_error: Option<String>,
}

#[derive(Debug)]
struct LspSession {
    child: Child,
    stdin: BufWriter<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    next_id: i64,
    command: String,
    root: String,
}

impl LspManager {
    pub fn start(&mut self, command: String, root: &Path) -> Result<String, String> {
        self.stop_session();

        let Some(parts) = shlex::split(&command) else {
            return Err("Invalid command quoting".to_string());
        };
        let Some((program, args)) = parts.split_first() else {
            return Err("Expected an LSP server command".to_string());
        };

        let mut child = Command::new(program)
            .args(args)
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

        let mut session = LspSession {
            child,
            stdin: BufWriter::new(stdin),
            stdout: BufReader::new(stdout),
            next_id: 1,
            command: command.clone(),
            root: root.display().to_string(),
        };

        let id = session.next_id;
        session.next_id += 1;

        #[allow(deprecated)]
        let init_params = InitializeParams {
            process_id: Some(std::process::id()),
            root_path: None,
            root_uri: None,
            initialization_options: None,
            capabilities: ClientCapabilities::default(),
            trace: None,
            workspace_folders: None,
            client_info: None,
            locale: None,
            work_done_progress_params: Default::default(),
        };

        session.send_request(id, "initialize", serde_json::to_value(init_params).unwrap_or(json!({})))?;
        session.wait_for_response(id)?;
        session.send_notification("initialized", json!({}))?;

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

    fn stop_session(&mut self) -> bool {
        if let Some(mut session) = self.session.take() {
            let _ = session.send_notification("exit", json!(null));
            let _ = session.child.kill();
            let _ = session.child.wait();
            return true;
        }
        false
    }
}

impl LspSession {
    fn send_request(&mut self, id: i64, method: &str, params: Value) -> Result<(), String> {
        self.send_message(json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }))
    }

    fn send_notification(&mut self, method: &str, params: Value) -> Result<(), String> {
        self.send_message(json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        }))
    }

    fn send_message(&mut self, message: Value) -> Result<(), String> {
        let body = serde_json::to_vec(&message).map_err(|err| format!("LSP encode error: {err}"))?;
        write!(self.stdin, "Content-Length: {}\r\n\r\n", body.len())
            .map_err(|err| format!("LSP write header error: {err}"))?;
        self.stdin
            .write_all(&body)
            .map_err(|err| format!("LSP write body error: {err}"))?;
        self.stdin
            .flush()
            .map_err(|err| format!("LSP flush error: {err}"))
    }

    fn wait_for_response(&mut self, expected_id: i64) -> Result<Value, String> {
        loop {
            let message = self.read_message()?;
            let Some(id_value) = message.get("id") else {
                continue;
            };
            if id_value.as_i64() == Some(expected_id) {
                if let Some(err) = message.get("error") {
                    return Err(format!("LSP initialize failed: {err}"));
                }
                return Ok(message);
            }
        }
    }

    fn read_message(&mut self) -> Result<Value, String> {
        let mut content_len = None;
        loop {
            let mut line = String::new();
            let bytes = self
                .stdout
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
        self.stdout
            .read_exact(&mut body)
            .map_err(|err| format!("LSP read body error: {err}"))?;

        serde_json::from_slice(&body).map_err(|err| format!("LSP JSON parse error: {err}"))
    }
}
