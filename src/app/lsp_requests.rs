use super::*;
use crate::lsp::GotoLocation;

#[derive(Debug)]
pub(super) struct Origin {
    buffer_id: usize,
    revision: u64,
    cursor: usize,
    epoch: u64,
    lsp_generation: u64,
}

impl Origin {
    pub(super) fn new(app: &App) -> Self {
        let buffer = app.editor.current();
        Self {
            buffer_id: buffer.id,
            revision: buffer.text_revision,
            cursor: buffer.cursor,
            epoch: app.lsp_input_epoch,
            lsp_generation: app.lsp.generation(),
        }
    }

    pub(super) fn matches(&self, app: &App) -> bool {
        let buffer = app.editor.current();
        app.focus == Focus::Editor
            && buffer.id == self.buffer_id
            && buffer.text_revision == self.revision
            && buffer.cursor == self.cursor
            && app.lsp_input_epoch == self.epoch
            && app.lsp.generation() == self.lsp_generation
    }
}

#[derive(Debug)]
pub(super) struct PendingNavigation {
    request_id: i64,
    origin: Origin,
    definition: bool,
}

impl PendingNavigation {
    pub(super) fn new(app: &App, request_id: i64, definition: bool) -> Self {
        Self {
            request_id,
            origin: Origin::new(app),
            definition,
        }
    }
}

pub(super) struct DefinitionTarget {
    pub generation: u64,
    pub origin: Origin,
    pub location: GotoLocation,
}

impl App {
    pub(super) fn cancel_lsp_navigation(&mut self) {
        self.lsp_input_epoch = self.lsp_input_epoch.wrapping_add(1);
        self.pending_lsp_navigation = None;
    }

    pub(super) fn poll_lsp_navigation(&mut self) -> bool {
        let Some(pending) = self.pending_lsp_navigation.take() else {
            return false;
        };
        if !pending.origin.matches(self) {
            return false;
        }
        if pending.definition {
            let Some(result) = self.lsp.poll_definition_request(pending.request_id) else {
                self.pending_lsp_navigation = Some(pending);
                return false;
            };
            match result {
                Ok(Some(location)) => {
                    self.push_mark_current();
                    if let Some(index) = self.editor.find_buffer_by_path(&location.path) {
                        self.switch_current_buffer(index, true);
                        self.sync_current_lsp_open();
                        self.finish_definition_jump(location);
                    } else {
                        #[cfg(test)]
                        {
                            if self.open_path(&location.path).is_ok() {
                                self.finish_definition_jump(location);
                            }
                        }
                        #[cfg(not(test))]
                        {
                            self.request_file_open(location.path.clone(), true);
                            self.pending_definition_target = Some(DefinitionTarget {
                                generation: self.file_open_generation,
                                origin: pending.origin,
                                location,
                            });
                        }
                    }
                }
                Ok(None) => self.status = "No definition found".into(),
                Err(error) => self.status = error,
            }
        } else {
            let Some(result) = self.lsp.poll_hover_request(pending.request_id) else {
                self.pending_lsp_navigation = Some(pending);
                return false;
            };
            self.apply_lsp_hover(result);
        }
        true
    }

    pub(super) fn finish_definition_jump(&mut self, location: GotoLocation) {
        let col = utf16_col_to_char_col(&self.editor.current().text, location.line, location.col);
        self.editor
            .current_mut()
            .set_cursor_line_col(location.line, col);
        self.clear_selection();
        self.center_cursor_in_view();
        self.status = format!(
            "Definition: {}:{}:{}",
            location.path.display(),
            location.line + 1,
            col + 1
        );
    }
}
