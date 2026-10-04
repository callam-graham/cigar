//! Native clipboard effects, with guarded asynchronous paste delivery.
use std::{cell::RefCell, io};

use super::{App, Focus};
use crate::frontend::ClipboardRequest;

#[derive(Default)]
pub(super) struct ClipboardState {
    generation: u64,
    requests: Vec<ClipboardRequest>,
    pending: Option<PasteTarget>,
}

struct PasteTarget {
    request_id: u64,
    buffer_id: usize,
    revision: u64,
    cursor: usize,
    secondary_cursors: Vec<usize>,
    selections: Vec<(usize, usize)>,
}

impl App {
    /// Open new files on a worker and install them through service events.
    /// Terminal frontends keep their existing synchronous open behavior.
    pub fn use_frontend_async_file_loading(&mut self) {
        self.frontend_async_file_loading = true;
    }

    /// Let a frontend provide its own bounded, asynchronous previews instead of
    /// the core's Dired cache and transient consult-find buffers.
    pub fn use_frontend_file_previews(&mut self) {
        self.drop_find_preview_buffer();
        self.clear_find_preview_cache();
        self.frontend_manages_file_previews = true;
    }

    /// Delegate OS clipboard access to the owning frontend. The internal text
    /// clipboard and its multi-cursor segments remain owned by the core.
    /// Calling this more than once does not reset outstanding request IDs.
    pub fn use_frontend_clipboard(&mut self) {
        self.frontend_clipboard
            .get_or_insert_with(|| RefCell::new(ClipboardState::default()));
    }

    /// Drain native effects in order after input and service updates.
    pub fn take_clipboard_requests(&mut self) -> Vec<ClipboardRequest> {
        self.frontend_clipboard
            .as_ref()
            .map(|state| std::mem::take(&mut state.borrow_mut().requests))
            .unwrap_or_default()
    }

    pub(super) fn write_system_clipboard(&self, text: &str) -> io::Result<()> {
        if let Some(state) = &self.frontend_clipboard {
            state
                .borrow_mut()
                .requests
                .push(ClipboardRequest::WriteText(text.to_owned()));
            Ok(())
        } else {
            self.system_clipboard.write_text(text)
        }
    }

    pub(super) fn cancel_frontend_clipboard_paste(&mut self) {
        if let Some(state) = &self.frontend_clipboard {
            let mut state = state.borrow_mut();
            let cancelled = state.pending.take().is_some();
            // A request still in the queue has not reached the platform yet.
            state
                .requests
                .retain(|request| !matches!(request, ClipboardRequest::ReadText { .. }));
            if cancelled && self.status == "Reading system clipboard…" {
                self.status = "Clipboard paste cancelled".into();
            }
        }
    }

    pub(super) fn shutdown_frontend_clipboard(&mut self) {
        if let Some(state) = &self.frontend_clipboard {
            let mut state = state.borrow_mut();
            state.pending = None;
            state.requests.clear();
        }
    }

    pub(super) fn request_frontend_clipboard_paste(&mut self) -> bool {
        let Some(state) = &self.frontend_clipboard else {
            return false;
        };
        if !matches!(self.focus, Focus::Editor) {
            self.status = "Focus the editor before pasting from the system clipboard".into();
            return true;
        }
        let mut state = state.borrow_mut();
        state.generation = state
            .generation
            .checked_add(1)
            .expect("clipboard request ID overflow");
        let request_id = state.generation;
        let buffer = self.editor.current();
        state.pending = Some(PasteTarget {
            request_id,
            buffer_id: buffer.id,
            revision: buffer.text_revision,
            cursor: buffer.cursor,
            secondary_cursors: buffer.secondary_cursors().to_vec(),
            selections: self.selection_ranges(),
        });
        state
            .requests
            .push(ClipboardRequest::ReadText { request_id });
        self.status = "Reading system clipboard…".into();
        true
    }

    pub(super) fn complete_frontend_clipboard_paste(
        &mut self,
        request_id: u64,
        text: Option<String>,
    ) {
        let pending = {
            let Some(state) = &self.frontend_clipboard else {
                return;
            };
            let mut state = state.borrow_mut();
            if state.pending.as_ref().map(|pending| pending.request_id) != Some(request_id) {
                return;
            }
            state.pending.take().expect("matching pending request")
        };
        let buffer = self.editor.current();
        // Check state as well as the token: background updates and direct core
        // operations may change the target without going through dispatch.
        if !self.running
            || !matches!(self.focus, Focus::Editor)
            || !buffer.is_text_mode()
            || buffer.id != pending.buffer_id
            || buffer.text_revision != pending.revision
            || buffer.cursor != pending.cursor
            || buffer.secondary_cursors() != pending.secondary_cursors
            || self.selection_ranges() != pending.selections
        {
            if self.status == "Reading system clipboard…" {
                self.status = "Clipboard paste cancelled: editor state changed".into();
            }
            return;
        }
        match text {
            Some(text) => self.insert_system_clipboard_text(text),
            None => self.status = "System clipboard has no text or is unavailable".into(),
        }
    }
}
