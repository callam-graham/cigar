use super::*;
use std::fs;
use std::io::Write;

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(mode: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "cigar-lsp-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("mode"), mode).unwrap();
        Self { root }
    }

    fn command(&self) -> String {
        format!(
            "\"{}\" --exact lsp::client::tests::fake_server --ignored --nocapture --quiet",
            std::env::current_exe().unwrap().display()
        )
    }

    fn release(&self) {
        fs::write(self.root.join("release"), "ready").unwrap();
    }

    fn wait_started(&self) -> u32 {
        wait_until(|| self.root.join("started").exists());
        fs::read_to_string(self.root.join("started"))
            .unwrap()
            .parse()
            .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn wait_until(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !condition() {
        assert!(Instant::now() < deadline, "fake LSP operation timed out");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn delayed_initialize_keeps_commands_nonblocking_and_preserves_document_order() {
    let fixture = Fixture::new("wait");
    let mut manager = LspManager::default();
    let (wake_tx, wake_rx) = mpsc::channel();
    manager.set_wake(move || {
        let _ = wake_tx.send(());
    });
    manager.start(fixture.command(), &fixture.root).unwrap();
    fixture.wait_started();
    assert!(manager.starting, "initialize is still waiting for release");
    let path = fixture.root.join("document.py");
    manager.did_open(&path, "python", &Rope::from_str("a😀b\n"));
    manager.did_change(&path, 2, &Rope::from_str("a😀Xb\n"));
    manager.did_change(&path, 3, &Rope::from_str("a😀XYb\n"));
    let completion = manager.request_completion(&path, 0, 5).unwrap();
    let hover = manager.request_hover(&path, 0, 5).unwrap();
    let definition = manager.request_definition(&path, 0, 5).unwrap();
    let hints = manager.request_inlay_hints(&path, 0, 0, 5).unwrap();
    manager.did_save(&path, None);
    assert!(
        !manager.poll(),
        "no completed initialize result before release"
    );
    fixture.release();
    let mut items = None;
    let mut hover_text = None;
    let mut target = None;
    let mut inlay_hints = None;
    wait_until(|| {
        manager.poll();
        if items.is_none() {
            items = manager.poll_completion_request(completion, 0, 5);
        }
        if hover_text.is_none() {
            hover_text = manager.poll_hover_request(hover);
        }
        if target.is_none() {
            target = manager.poll_definition_request(definition);
        }
        if inlay_hints.is_none() {
            inlay_hints = manager.poll_inlay_hint_request(hints);
        }
        items.is_some() && hover_text.is_some() && target.is_some() && inlay_hints.is_some()
    });
    assert_eq!(items.unwrap().unwrap()[0].label, "a😀XYb\n");
    assert_eq!(hover_text.unwrap().unwrap().as_deref(), Some("hover ready"));
    assert_eq!(target.unwrap().unwrap().unwrap().path, path);
    assert_eq!(inlay_hints.unwrap().unwrap()[0].label, ": str");
    assert!(!manager.starting);
    assert!(
        wake_rx.try_recv().is_ok(),
        "worker results wake the frontend"
    );
    manager.did_close(&path);
    wait_until(|| {
        // The line is complete only once its newline has been written.
        let messages = fs::read_to_string(fixture.root.join("messages")).unwrap_or_default();
        messages.contains("textDocument/didClose") && messages.ends_with('\n')
    });
    manager.shutdown();
    let methods: Vec<String> = fs::read_to_string(fixture.root.join("messages"))
        .unwrap()
        .lines()
        .map(|line| {
            serde_json::from_str::<Value>(line).unwrap()["method"]
                .as_str()
                .unwrap()
                .into()
        })
        .collect();
    let open = methods
        .iter()
        .position(|method| method == "textDocument/didOpen")
        .unwrap();
    assert_eq!(
        &methods[open..open + 3],
        &[
            "textDocument/didOpen",
            "textDocument/didChange",
            "textDocument/didChange"
        ]
    );
    assert!(
        methods
            .iter()
            .any(|method| method == "textDocument/didSave")
    );
}

#[test]
fn restart_cancels_initialization_and_discards_queued_old_session_work() {
    let old = Fixture::new("wait");
    let new = Fixture::new("ready");
    let mut manager = LspManager::default();
    manager.start(old.command(), &old.root).unwrap();
    let old_pid = old.wait_started();
    manager.did_open(
        &old.root.join("old.py"),
        "python",
        &Rope::from_str("obsolete"),
    );
    let obsolete = manager
        .request_completion(&old.root.join("old.py"), 0, 0)
        .unwrap();
    manager.start(new.command(), &new.root).unwrap();
    let path = new.root.join("new.py");
    manager.did_open(&path, "python", &Rope::from_str("current"));
    let current = manager.request_completion(&path, 0, 0).unwrap();
    let mut reply = None;
    wait_until(|| {
        manager.poll();
        reply = manager.poll_completion_request(current, 0, 0);
        reply.is_some()
    });
    assert_eq!(reply.unwrap().unwrap()[0].label, "current");
    assert!(
        manager
            .poll_completion_request(obsolete, 0, 0)
            .unwrap()
            .is_err()
    );
    assert!(manager.status().contains(new.root.to_str().unwrap()));
    #[cfg(target_os = "linux")]
    assert!(
        !Path::new(&format!("/proc/{old_pid}")).exists(),
        "cancelled server must be reaped"
    );
    #[cfg(not(target_os = "linux"))]
    let _ = old_pid;
    manager.shutdown();
}

#[test]
fn stop_during_initialize_cancels_and_joins_all_owned_threads() {
    let fixture = Fixture::new("wait");
    let mut manager = LspManager::default();
    manager.start(fixture.command(), &fixture.root).unwrap();
    let pid = fixture.wait_started();
    manager.stop();
    assert!(manager.current_command().is_none());
    manager.shutdown();
    assert!(manager.worker.is_none());
    #[cfg(target_os = "linux")]
    assert!(!Path::new(&format!("/proc/{pid}")).exists());
    #[cfg(not(target_os = "linux"))]
    let _ = pid;
}

#[test]
fn failed_initialize_reports_error_and_reaps_the_partially_started_server() {
    let fixture = Fixture::new("reject");
    let mut manager = LspManager::default();
    manager.start(fixture.command(), &fixture.root).unwrap();
    let pid = fixture.wait_started();
    wait_until(|| {
        manager.poll();
        !manager.starting
    });
    assert!(manager.current_command().is_none());
    assert!(manager.status().contains("initialize rejected"));
    manager.shutdown();
    #[cfg(target_os = "linux")]
    assert!(!Path::new(&format!("/proc/{pid}")).exists());
    #[cfg(not(target_os = "linux"))]
    let _ = pid;
}

#[test]
fn an_unanswered_hover_does_not_block_completion_or_shutdown() {
    let fixture = Fixture::new("slow-hover");
    let mut manager = LspManager::default();
    manager.start(fixture.command(), &fixture.root).unwrap();
    let path = fixture.root.join("document.py");
    manager.did_open(&path, "python", &Rope::from_str("responsive"));
    let hover = manager.request_hover(&path, 0, 0).unwrap();
    let completion = manager.request_completion(&path, 0, 0).unwrap();
    let mut reply = None;
    wait_until(|| {
        manager.poll();
        reply = manager.poll_completion_request(completion, 0, 0);
        reply.is_some()
    });
    assert_eq!(reply.unwrap().unwrap()[0].label, "responsive");
    assert!(manager.poll_hover_request(hover).is_none());
    manager.shutdown();
}

#[test]
fn editor_keeps_editing_and_services_running_while_initialize_is_delayed() {
    use crate::app::{App, CommandId};
    use crate::frontend::{FrontendCommand, FrontendController};
    let fixture = Fixture::new("wait");
    let path = fixture.root.join("document.txt");
    fs::write(&path, "initial\n").unwrap();
    let mut app = App::new().unwrap();
    app.lsp.start(fixture.command(), &fixture.root).unwrap();
    fixture.wait_started();
    app.dispatch(FrontendCommand::OpenPath(path));
    app.dispatch(FrontendCommand::InsertText("typed ".into()));
    app.dispatch(FrontendCommand::Execute(CommandId::LspHover));
    app.dispatch(FrontendCommand::InsertText("more ".into()));
    app.dispatch(FrontendCommand::Execute(CommandId::LspComplete));
    let update = app.service_step();
    assert!(update.running);
    assert_eq!(
        app.editor.current().text.to_string(),
        "typed more initial\n"
    );
    assert!(app.lsp.starting, "server has not yet been released");
    fixture.release();
    wait_until(|| {
        app.service_step();
        app.snapshot().overlays.completion
    });
    assert!(
        !app.snapshot().overlays.hover,
        "late hover for the pre-edit origin is discarded"
    );
    assert_eq!(
        app.editor.current().text.to_string(),
        "typed more initial\n"
    );
    app.lsp.shutdown();
}

// Invoked only as a subprocess by the tests above. The quiet test harness adds
// no text before our Content-Length header. Exit directly to avoid its footer.
#[test]
#[ignore = "mock LSP subprocess helper"]
fn fake_server() {
    let mut stdin = BufReader::new(std::io::stdin());
    let mut stdout = BufWriter::new(std::io::stdout());
    let initialize = read_message(&mut stdin).unwrap();
    let root = uri_to_path(initialize["params"]["rootUri"].as_str().unwrap()).unwrap();
    let mut log = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(root.join("messages"))
        .unwrap();
    writeln!(log, "{initialize}").unwrap();
    fs::write(root.join("started"), std::process::id().to_string()).unwrap();
    let mode = fs::read_to_string(root.join("mode")).unwrap();
    if mode == "wait" {
        while !root.join("release").exists() {
            thread::sleep(Duration::from_millis(5));
        }
    }
    if mode == "reject" {
        write_message(&mut stdout, json!({"jsonrpc":"2.0", "id":initialize["id"], "error":{"code":-32603,"message":"initialize rejected"}})).unwrap();
        while read_message(&mut stdin).is_ok() {}
        std::process::exit(0);
    }
    write_message(&mut stdout, json!({"jsonrpc":"2.0", "id":initialize["id"], "result":{"capabilities":{"textDocumentSync":2}}})).unwrap();
    let mut document = Rope::new();
    let mut uri = String::new();
    while let Ok(message) = read_message(&mut stdin) {
        writeln!(log, "{message}").unwrap();
        let method = message["method"].as_str().unwrap();
        let params = &message["params"];
        let result = match method {
            "textDocument/didOpen" => {
                document = Rope::from_str(params["textDocument"]["text"].as_str().unwrap());
                uri = params["textDocument"]["uri"].as_str().unwrap().into();
                None
            }
            "textDocument/didChange" => {
                for change in params["contentChanges"].as_array().unwrap() {
                    let text = change["text"].as_str().unwrap();
                    if let Some(range) = change.get("range") {
                        let index = |position: &Value| {
                            let line = position["line"].as_u64().unwrap() as usize;
                            let col = position["character"].as_u64().unwrap() as usize;
                            let mut utf16 = 0;
                            let chars = document
                                .line(line)
                                .chars()
                                .take_while(|ch| {
                                    if utf16 >= col {
                                        false
                                    } else {
                                        utf16 += ch.len_utf16();
                                        true
                                    }
                                })
                                .count();
                            document.line_to_char(line) + chars
                        };
                        let start = index(&range["start"]);
                        let end = index(&range["end"]);
                        document.remove(start..end);
                        document.insert(start, text);
                    } else {
                        document = Rope::from_str(text);
                    }
                }
                None
            }
            "textDocument/completion" => Some(json!([{"label":document.to_string()}])),
            "textDocument/hover" if mode == "slow-hover" => None,
            "textDocument/hover" => Some(json!({"contents":"hover ready"})),
            "textDocument/definition" => Some(
                json!({"uri":uri, "range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}}}),
            ),
            "textDocument/inlayHint" => {
                Some(json!([{"position":{"line":0,"character":0},"label":": str"}]))
            }
            "shutdown" => Some(Value::Null),
            "exit" => std::process::exit(0),
            _ => None,
        };
        if let Some(result) = result {
            write_message(
                &mut stdout,
                json!({"jsonrpc":"2.0", "id":message["id"], "result":result}),
            )
            .unwrap();
        }
    }
    std::process::exit(0);
}
