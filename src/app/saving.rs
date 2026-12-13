//! Saving and reloading file buffers, including changes made outside the editor.

use super::*;
use crate::file_io::{DiskSnapshot, changed_on_disk, write_file};

impl App {
    /// Saves from an explicit user command. A file that changed on disk is never
    /// overwritten without asking.
    pub(crate) fn save_command(&mut self) {
        if self.current_buffer_changed_on_disk() {
            let buffer = self.editor.current();
            let prompt = format!(
                "{} changed on disk: overwrite, reload or cancel? (y/r/n) ",
                buffer.name
            );
            self.pending_confirm = Some(PendingConfirm::SaveConflict {
                buffer_id: buffer.id,
            });
            self.focus = Focus::Minibuffer(MinibufferMode::ConfirmSaveConflict);
            self.minibuffer.prompt = prompt;
            self.minibuffer.input.clear();
            self.minibuffer.candidates.clear();
            self.minibuffer.selected = 0;
            self.status = "Save stopped: the file changed outside this buffer".to_string();
            return;
        }
        // The outcome, including any failure, is already in the status line.
        let _ = self.save_current_buffer();
    }

    pub(super) fn resolve_save_conflict(&mut self, choice: char) {
        self.focus = Focus::Editor;
        let Some(PendingConfirm::SaveConflict { buffer_id }) = self.pending_confirm.take() else {
            self.status = "No pending save confirmation".to_string();
            return;
        };
        if self.editor.current().id != buffer_id {
            self.status = "Save cancelled: the buffer changed".to_string();
            return;
        }
        match choice {
            'y' => {
                let _ = self.write_current_buffer();
            }
            'r' => {
                let index = self.editor.current_buffer;
                self.status = match self.reload_buffer(index) {
                    Ok(()) => "Reloaded from disk (undo restores your version)".to_string(),
                    Err(err) => format!("Reload failed: {err}"),
                };
                self.ensure_cursor_visible();
            }
            _ => self.status = "Save cancelled".to_string(),
        }
    }

    fn current_buffer_changed_on_disk(&self) -> bool {
        let buffer = self.editor.current();
        buffer.is_text_mode()
            && buffer
                .path
                .as_deref()
                .is_some_and(|path| changed_on_disk(path, buffer.disk.as_ref(), &buffer.text))
    }

    /// Saves without prompting, failing if the file changed on disk. Failures are
    /// returned and shown in the status line.
    pub(crate) fn save_current_buffer(&mut self) -> Result<()> {
        if self.current_buffer_changed_on_disk() {
            let error = anyhow::anyhow!("the file changed on disk; save it on its own to choose");
            self.status = format!("Not saved: {error}");
            return Err(error);
        }
        self.write_current_buffer()
    }

    fn write_current_buffer(&mut self) -> Result<()> {
        if !self.editor.current().is_text_mode() {
            self.status = "Current buffer is not a file buffer".to_string();
            return Ok(());
        }
        self.flush_pending_lsp_changes(true);
        let Some(path) = self.editor.current().path.clone() else {
            self.status = "Current buffer has no file path. Use F4 find-file.".to_string();
            return Ok(());
        };
        let text = self.editor.current().text.to_string();
        if let Err(err) = write_file(&path, text.as_bytes()) {
            self.status = format!("Save failed: {err}: {}", path.display());
            return Err(err.into());
        }
        let buffer = self.editor.current_mut();
        buffer.dirty = false;
        buffer.disk = DiskSnapshot::written(&path, buffer.text.clone());
        self.invalidate_project_search_cache();
        self.lsp.did_save(&path, Some(text));
        self.status = format!("Saved {}", path.display());
        Ok(())
    }

    /// Replaces a buffer with its file's current contents as one undoable edit.
    pub(super) fn reload_buffer(&mut self, index: usize) -> Result<()> {
        let Some(path) = self.editor.buffers[index].path.clone() else {
            anyhow::bail!("buffer has no file");
        };
        let (disk, text) = DiskSnapshot::read(&path)?;
        self.set_buffer_to_disk(index, disk, text);
        Ok(())
    }

    /// Makes a buffer match `text`, which is what its file now contains.
    pub(super) fn set_buffer_to_disk(&mut self, index: usize, disk: DiskSnapshot, text: Rope) {
        let buffer = &mut self.editor.buffers[index];
        buffer.disk = Some(disk);
        if buffer.text != text {
            let (line, column) = buffer.line_col();
            buffer.replace_text_as_edit(text);
            buffer.set_cursor_line_col(line, column);
            buffer.lsp_version += 1;
            if let Some(path) = &buffer.path {
                self.lsp.did_change(path, buffer.lsp_version, &buffer.text);
            }
        }
        self.editor.buffers[index].dirty = false;
    }

    /// Git operations rewrite files behind open buffers. Buffers without unsaved
    /// edits follow the file; edited ones are left alone and caught when saved.
    pub(super) fn reload_unmodified_buffers(&mut self) {
        for index in 0..self.editor.buffers.len() {
            self.reload_if_unmodified(index);
        }
        self.ensure_cursor_visible();
    }

    pub(super) fn reload_if_unmodified(&mut self, index: usize) {
        let buffer = &self.editor.buffers[index];
        if buffer.is_text_mode()
            && !buffer.dirty
            && buffer
                .path
                .as_deref()
                .is_some_and(|path| changed_on_disk(path, buffer.disk.as_ref(), &buffer.text))
            && let Err(err) = self.reload_buffer(index)
        {
            self.status = format!(
                "Reload of {} failed: {err}",
                self.editor.buffers[index].name
            );
        }
    }
}
