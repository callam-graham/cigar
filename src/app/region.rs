//! Region discovery can scan a document; keep it off the input thread.
use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug)]
pub(crate) struct Reply {
    generation: u64,
    epoch: u64,
    pane: usize,
    buffer: Buffer,
    target: Option<SemanticExpandTarget>,
    regions: Vec<Option<(usize, usize)>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_worker_result_rejects_input_changes_and_shutdown_joins() {
        let mut app = App::new().unwrap();
        app.editor.current_mut().text = Rope::from_str("one two");
        app.editor.current_mut().cursor = 1;
        app.region.start(app.app_event_tx.clone());
        let generation = app.region.generation.fetch_add(1, Ordering::Relaxed) + 1;
        *app.region.latest.lock().unwrap() = Some(Job {
            reply: Reply {
                generation,
                epoch: app.lsp_input_epoch,
                pane: app.active_pane,
                buffer: app.editor.current().frontend_view_snapshot(),
                target: None,
                regions: Vec::new(),
            },
        });
        app.region.wake.as_ref().unwrap().try_send(()).unwrap();
        let reply = loop {
            if let AppEvent::RegionExpanded(reply) = app
                .app_event_rx
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
            {
                break reply;
            }
        };
        let original = reply.buffer.frontend_view_snapshot();
        assert!(app.apply_region_expansion(*reply));
        assert_eq!(app.editor.current().primary_selection_range(), Some((0, 3)));
        app.editor.current_mut().place_cursor(1, false);
        let reply = calculate(Job {
            reply: Reply {
                generation,
                epoch: app.lsp_input_epoch,
                pane: app.active_pane,
                buffer: original,
                target: None,
                regions: Vec::new(),
            },
        });
        app.lsp_input_epoch += 1;
        assert!(!app.apply_region_expansion(reply));
        assert!(app.editor.current().primary_selection_range().is_none());
        app.region.shutdown();
        assert!(app.region.worker.is_none());
    }
}

struct Job {
    reply: Reply,
}

fn calculate(mut job: Job) -> Reply {
    let buffer = &job.reply.buffer;
    job.reply.regions = if let Some(target) = job.reply.target {
        let kind = match target {
            SemanticExpandTarget::Function => crate::syntax::SemanticRegionKind::Function,
            SemanticExpandTarget::Argument => crate::syntax::SemanticRegionKind::Argument,
            SemanticExpandTarget::Class => crate::syntax::SemanticRegionKind::Class,
        };
        let cursors: Vec<_> = buffer
            .cursor_selections()
            .iter()
            .map(|pair| pair.0)
            .collect();
        SyntaxEngine::semantic_regions(
            &buffer.text,
            buffer
                .path
                .as_deref()
                .and_then(Path::extension)
                .and_then(|ext| ext.to_str()),
            &cursors,
            kind,
        )
    } else {
        buffer.expanded_regions()
    };
    job.reply
}

#[derive(Default)]
pub(super) struct RegionState {
    generation: Arc<AtomicU64>,
    latest: Arc<Mutex<Option<Job>>>,
    wake: Option<SyncSender<()>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl RegionState {
    fn start(&mut self, events: AppEventSender) {
        if self.worker.is_some() {
            return;
        }
        let (tx, rx) = mpsc::sync_channel(1);
        self.wake = Some(tx);
        let latest = self.latest.clone();
        let generation = self.generation.clone();
        self.worker = Some(std::thread::spawn(move || {
            while rx.recv().is_ok() {
                let job = latest.lock().unwrap().take();
                if let Some(job) = job {
                    let reply = calculate(job);
                    if generation.load(Ordering::Relaxed) == reply.generation {
                        let _ = events.send(AppEvent::RegionExpanded(Box::new(reply)));
                    }
                }
            }
        }));
    }

    pub(super) fn shutdown(&mut self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        self.latest.lock().unwrap().take();
        self.wake.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl App {
    pub(super) fn request_region_expansion(&mut self, target: Option<SemanticExpandTarget>) {
        if !self.require_text_buffer() {
            return;
        }
        let generation = self.region.generation.fetch_add(1, Ordering::Relaxed) + 1;
        let job = Job {
            reply: Reply {
                generation,
                epoch: self.lsp_input_epoch,
                pane: self.active_pane,
                buffer: self.editor.current().frontend_view_snapshot(),
                target,
                regions: Vec::new(),
            },
        };
        #[cfg(test)]
        self.apply_region_expansion(calculate(job));
        #[cfg(not(test))]
        {
            self.region.start(self.app_event_tx.clone());
            *self.region.latest.lock().unwrap() = Some(job);
            let _ = self.region.wake.as_ref().unwrap().try_send(());
        }
    }

    pub(super) fn apply_region_expansion(&mut self, reply: Reply) -> bool {
        let buffer = self.editor.current();
        if reply.generation != self.region.generation.load(Ordering::Relaxed)
            || reply.epoch != self.lsp_input_epoch
            || reply.pane != self.active_pane
            || self.focus != Focus::Editor
            || reply.buffer.id != buffer.id
            || reply.buffer.text_revision != buffer.text_revision
            || reply.buffer.path != buffer.path
            || reply.buffer.cursor_selections() != buffer.cursor_selections()
        {
            return false;
        }
        let count = self
            .editor
            .current_mut()
            .apply_expanded_regions(&reply.regions);
        self.ensure_cursor_visible();
        self.status = if count == 0 {
            match reply.target {
                None => "No larger region".to_string(),
                Some(SemanticExpandTarget::Function) => {
                    "No treesitter function region at cursor".to_string()
                }
                Some(SemanticExpandTarget::Argument) => {
                    "No treesitter argument region at cursor".to_string()
                }
                Some(SemanticExpandTarget::Class) => {
                    "No treesitter class region at cursor".to_string()
                }
            }
        } else if reply.regions.len() > 1 {
            format!("Expanded regions at {count} cursors")
        } else {
            match reply.target {
                None => {
                    let (start, end) = reply.regions[0].unwrap();
                    format!("Expanded region to {} chars", end - start)
                }
                Some(SemanticExpandTarget::Function) => "Expanded region to function".to_string(),
                Some(SemanticExpandTarget::Argument) => "Expanded region to argument".to_string(),
                Some(SemanticExpandTarget::Class) => "Expanded region to class".to_string(),
            }
        };
        true
    }
}
