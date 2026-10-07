//! Coalesced regex previews. Serialization and matching stay off the input/draw paths.
use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Origin {
    buffer: usize,
    revision: u64,
    pane: usize,
    selection: (usize, usize),
    window: (usize, usize),
    pattern: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_worker_delivers_preview_and_shutdown_joins() {
        let mut app = App::new().unwrap();
        app.regex_preview.start(app.app_event_tx.clone());
        let generation = app.regex_preview.generation.load(Ordering::Relaxed);
        *app.regex_preview.latest.lock().unwrap() = Some(Job {
            origin: Origin {
                buffer: 1,
                revision: 0,
                pane: 0,
                selection: (0, 11),
                window: (0, 11),
                pattern: "foo".into(),
            },
            source: Rope::from_str("foo bar foo"),
            generation,
        });
        app.regex_preview
            .wake
            .as_ref()
            .unwrap()
            .try_send(())
            .unwrap();
        let (reply_generation, ranges) = app
            .regex_preview
            .replies
            .as_ref()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        assert_eq!(reply_generation, generation);
        assert_eq!(ranges.unwrap(), vec![(0, 3), (8, 11)]);
        app.regex_preview.shutdown();
        assert!(app.regex_preview.worker.is_none());
    }
}

struct Job {
    origin: Origin,
    source: Rope,
    generation: u64,
}

#[derive(Default)]
pub(super) struct PreviewState {
    origin: Option<Origin>,
    ranges: Vec<(usize, usize)>,
    generation: Arc<AtomicU64>,
    latest: Arc<Mutex<Option<Job>>>,
    wake: Option<SyncSender<()>>,
    replies: Option<Receiver<(u64, Result<Vec<(usize, usize)>, String>)>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

fn matches(job: &Job, generation: &AtomicU64) -> Result<Vec<(usize, usize)>, String> {
    let regex = RegexBuilder::new(&job.origin.pattern)
        .build()
        .map_err(|_| "Invalid regex".to_string())?;
    let (start, end) = job.origin.selection;
    let segment = job.source.slice(start..end).to_string();
    let mut ranges = Vec::new();
    for mat in regex.find_iter(&segment) {
        if generation.load(Ordering::Relaxed) != job.generation {
            break;
        }
        let a = start + job.source.slice(start..end).byte_to_char(mat.start());
        let b = start + job.source.slice(start..end).byte_to_char(mat.end());
        if a >= job.origin.window.1 {
            break;
        }
        if a < b && b > job.origin.window.0 {
            ranges.push((a.max(job.origin.window.0), b.min(job.origin.window.1)));
        }
    }
    Ok(ranges)
}

impl PreviewState {
    fn start(&mut self, events: AppEventSender) {
        if self.worker.is_some() {
            return;
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let (result_tx, result_rx) = mpsc::channel();
        let latest = self.latest.clone();
        let generation = self.generation.clone();
        self.wake = Some(tx);
        self.replies = Some(result_rx);
        self.worker = Some(std::thread::spawn(move || {
            while rx.recv().is_ok() {
                let job = latest.lock().unwrap().take();
                if let Some(job) = job {
                    let result = matches(&job, &generation);
                    if generation.load(Ordering::Relaxed) == job.generation {
                        let _ = result_tx.send((job.generation, result));
                        let _ = events.send(AppEvent::RegexPreviewWake);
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
    pub(super) fn service_regex_preview(&mut self) -> bool {
        let buffer = self.editor.current();
        let origin = if self.focus == Focus::Minibuffer(MinibufferMode::RegexMultiCursor) {
            buffer
                .primary_selection_range()
                .filter(|_| !self.minibuffer.input.trim().is_empty())
                .map(|selection| {
                    let top = self.active_viewport_top().min(buffer.line_count());
                    let bottom = top
                        .saturating_add(self.viewport_rows.max(1))
                        .min(buffer.line_count());
                    Origin {
                        buffer: buffer.id,
                        revision: buffer.text_revision,
                        pane: self.active_pane,
                        selection,
                        window: (
                            buffer.text.line_to_char(top),
                            buffer.text.line_to_char(bottom),
                        ),
                        pattern: self.minibuffer.input.trim().to_string(),
                    }
                })
        } else {
            None
        };
        let mut changed = false;
        if self.regex_preview.origin != origin {
            self.regex_preview
                .generation
                .fetch_add(1, Ordering::Relaxed);
            self.regex_preview.ranges.clear();
            self.regex_preview.origin = origin.clone();
            self.regex_preview.latest.lock().unwrap().take();
            changed = true;
            if let Some(origin) = origin {
                self.status = "Previewing regex matches…".to_string();
                let job = Job {
                    origin,
                    source: buffer.text.clone(),
                    generation: self.regex_preview.generation.load(Ordering::Relaxed),
                };
                #[cfg(test)]
                {
                    match matches(&job, &self.regex_preview.generation) {
                        Ok(ranges) => {
                            self.status = format!(
                                "{} regex matches in view; Enter adds cursors",
                                ranges.len()
                            );
                            self.regex_preview.ranges = ranges;
                        }
                        Err(err) => self.status = err,
                    }
                }
                #[cfg(not(test))]
                {
                    self.regex_preview.start(self.app_event_tx.clone());
                    *self.regex_preview.latest.lock().unwrap() = Some(job);
                    let _ = self.regex_preview.wake.as_ref().unwrap().try_send(());
                }
            } else if self.focus == Focus::Minibuffer(MinibufferMode::RegexMultiCursor) {
                self.status = if buffer.primary_selection_range().is_none() {
                    "Select a region first".to_string()
                } else {
                    "Type regex and press Enter".to_string()
                };
            }
        }
        if let Some(rx) = &self.regex_preview.replies {
            while let Ok((generation, result)) = rx.try_recv() {
                if generation == self.regex_preview.generation.load(Ordering::Relaxed) {
                    match result {
                        Ok(ranges) => {
                            self.status = format!(
                                "{} regex matches in view; Enter adds cursors",
                                ranges.len()
                            );
                            self.regex_preview.ranges = ranges;
                        }
                        Err(err) => self.status = err,
                    }
                    changed = true;
                }
            }
        }
        changed
    }

    pub fn regex_preview_matches(&self, buffer_id: usize) -> &[(usize, usize)] {
        if self.focus == Focus::Minibuffer(MinibufferMode::RegexMultiCursor)
            && self.regex_preview.origin.as_ref().is_some_and(|origin| {
                origin.buffer == buffer_id
                    && origin.buffer == self.editor.current().id
                    && origin.pane == self.active_pane
                    && origin.revision == self.editor.current().text_revision
                    && origin.pattern == self.minibuffer.input.trim()
                    && Some(origin.selection) == self.editor.current().primary_selection_range()
            })
        {
            &self.regex_preview.ranges
        } else {
            &[]
        }
    }
}
