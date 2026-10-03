use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitOrientation {
    Vertical,
    Horizontal,
}

#[derive(Clone, Debug)]
pub(super) struct PaneState {
    pub(super) buffer_id: usize,
    pub(super) viewport_top: usize,
    pub(super) viewport_left: usize,
    pub(super) viewport_rows: usize,
    pub(super) viewport_cols: usize,
}

impl App {
    /// Accept a measured frontend viewport for one pane. GUI values are logical
    /// display rows/columns derived from its pixel layout, not terminal cell
    /// dimensions copied from the TUI.
    pub fn report_frontend_viewport(
        &mut self,
        pane: usize,
        buffer_id: usize,
        revision: u64,
        top: usize,
        left: usize,
        rows: usize,
        columns: usize,
    ) -> bool {
        let Some(index) = self.editor.find_buffer_index_by_id(buffer_id) else {
            return false;
        };
        if self.editor.buffers[index].text_revision != revision {
            return false;
        }
        let rows = rows.clamp(1, 512);
        let columns = columns.clamp(1, 1024);
        let max_top = self.editor.buffers[index].line_count().saturating_sub(rows);
        let Some(state) = self.pane_state_mut(pane) else {
            return false;
        };
        if state.buffer_id != buffer_id {
            return false;
        }
        state.viewport_top = top.min(max_top);
        state.viewport_left = left;
        state.viewport_rows = rows;
        state.viewport_cols = columns;
        if pane == self.active_pane {
            self.viewport_rows = rows;
        }
        true
    }

    /// Report the terminal widget's measured cell grid independently of editor
    /// pane viewport dimensions. This updates only the matching live PTY.
    pub fn report_frontend_terminal_grid(
        &mut self,
        pane: usize,
        buffer_id: usize,
        revision: u64,
        rows: usize,
        columns: usize,
    ) -> bool {
        let Some(index) = self.editor.find_buffer_index_by_id(buffer_id) else {
            return false;
        };
        let buffer = &self.editor.buffers[index];
        if buffer.text_revision != revision || !buffer.is_terminal_mode() {
            return false;
        }
        if self.pane_state(pane).map(|state| state.buffer_id) != Some(buffer_id) {
            return false;
        }
        let Some(session) = self.terminal_sessions.get_mut(&buffer_id) else {
            return false;
        };
        session.resize(rows.clamp(1, 512) as u16, columns.clamp(1, 1024) as u16);
        true
    }

    pub fn focus_pane(&mut self, pane: usize) -> bool {
        let Some(buffer_id) = self.pane_state(pane).map(|state| state.buffer_id) else {
            return false;
        };
        let Some(index) = self.editor.find_buffer_index_by_id(buffer_id) else {
            return false;
        };
        self.active_pane = pane;
        self.switch_current_buffer(index, false);
        self.ensure_cursor_visible();
        true
    }

    /// Read-only pane data for non-terminal frontends. Measurements are logical
    /// editor rows/columns; GUI frontends must report their pixel geometry
    /// separately rather than interpreting these values as pixels.
    pub fn frontend_panes(&self) -> Vec<crate::frontend::PaneSnapshot> {
        (0..self.pane_count())
            .filter_map(|index| {
                let pane = self.pane_state(index)?;
                Some(crate::frontend::PaneSnapshot {
                    index,
                    buffer_id: pane.buffer_id,
                    active: index == self.active_pane,
                    horizontal_split: self.split_orientation.map(|orientation| {
                        orientation == SplitOrientation::Horizontal
                    }),
                    top: pane.viewport_top,
                    left: pane.viewport_left,
                    rows: pane.viewport_rows,
                    columns: pane.viewport_cols,
                })
            })
            .collect()
    }

    pub(super) fn invalidate_pane_geometry(&mut self) {
        self.viewport_rows = 1;
        self.primary_pane.viewport_rows = 0;
        self.primary_pane.viewport_cols = 0;
        if let Some(pane) = &mut self.secondary_pane {
            pane.viewport_rows = 0;
            pane.viewport_cols = 0;
        }
    }

    pub fn split_orientation(&self) -> Option<SplitOrientation> {
        self.split_orientation
    }

    pub fn active_pane(&self) -> usize {
        self.active_pane
    }

    pub fn pane_count(&self) -> usize {
        if self.secondary_pane.is_some() { 2 } else { 1 }
    }

    pub fn pane_buffer_index(&self, pane: usize) -> Option<usize> {
        let pane_state = self.pane_state(pane)?;
        self.editor.find_buffer_index_by_id(pane_state.buffer_id)
    }

    pub fn pane_viewport_top(&self, pane: usize) -> usize {
        self.pane_state(pane).map(|p| p.viewport_top).unwrap_or(0)
    }

    pub fn pane_viewport_left(&self, pane: usize) -> usize {
        self.pane_state(pane).map(|p| p.viewport_left).unwrap_or(0)
    }

    fn pane_state(&self, pane: usize) -> Option<&PaneState> {
        match pane {
            0 => Some(&self.primary_pane),
            1 => self.secondary_pane.as_ref(),
            _ => None,
        }
    }

    fn pane_state_mut(&mut self, pane: usize) -> Option<&mut PaneState> {
        match pane {
            0 => Some(&mut self.primary_pane),
            1 => self.secondary_pane.as_mut(),
            _ => None,
        }
    }

    fn active_pane_mut(&mut self) -> &mut PaneState {
        self.pane_state_mut(self.active_pane)
            .expect("active pane must be valid")
    }

    pub(super) fn active_viewport_top(&self) -> usize {
        self.pane_state(self.active_pane)
            .map(|p| p.viewport_top)
            .unwrap_or(0)
    }

    pub(super) fn active_viewport_left(&self) -> usize {
        self.pane_state(self.active_pane)
            .map(|p| p.viewport_left)
            .unwrap_or(0)
    }

    pub(super) fn active_viewport_cols(&self) -> usize {
        self.pane_state(self.active_pane)
            .map(|p| p.viewport_cols.max(1))
            .unwrap_or(1)
    }

    /// Raw size of the active pane, where `0` means no frame has measured it
    /// yet. Callers that need a drawable size clamp it themselves; callers
    /// that can do better with a real default (a pty, say) keep the zero.
    pub(super) fn active_viewport_size(&self) -> (usize, usize) {
        self.pane_state(self.active_pane)
            .map(|p| (p.viewport_rows, p.viewport_cols))
            .unwrap_or((0, 0))
    }

    pub(super) fn set_active_viewport_top(&mut self, top: usize) {
        if let Some(pane) = self.pane_state_mut(self.active_pane) {
            pane.viewport_top = top;
        }
    }

    pub(super) fn set_active_viewport_left(&mut self, left: usize) {
        if let Some(pane) = self.pane_state_mut(self.active_pane) {
            pane.viewport_left = left;
        }
    }

    pub(crate) fn update_pane_viewport_size(&mut self, pane: usize, rows: usize, cols: usize) {
        let buffer_id = self.pane_state(pane).map(|state| state.buffer_id);
        let rows = rows.max(1);
        let cols = cols.max(1);
        let size_changed = self
            .pane_state(pane)
            .map(|state| state.viewport_rows != rows || state.viewport_cols != cols)
            .unwrap_or(false);
        if pane == self.active_pane {
            self.viewport_rows = rows;
        }
        if let Some(state) = self.pane_state_mut(pane) {
            state.viewport_rows = rows;
            state.viewport_cols = cols;
        }
        if size_changed
            && let Some(buffer_id) = buffer_id
            && let Some(session) = self.terminal_sessions.get_mut(&buffer_id)
        {
            session.resize(rows as u16, cols as u16);
        }
        if pane == self.active_pane {
            if self.pending_cursor_center {
                self.center_cursor_in_view();
                self.pending_cursor_center = false;
            } else {
                self.ensure_cursor_visible();
            }
        }
    }

    pub(super) fn switch_current_buffer(&mut self, idx: usize, remember_previous: bool) {
        if idx >= self.editor.buffers.len() {
            return;
        }
        if remember_previous && self.editor.current_buffer != idx {
            let current_id = self.editor.buffers[self.editor.current_buffer].id;
            self.previous_buffer_id = Some(current_id);
        }
        self.editor.current_buffer = idx;
        let id = self.editor.buffers[idx].id;
        self.active_pane_mut().buffer_id = id;
    }

    pub(super) fn normalize_panes_after_buffer_change(&mut self) {
        if self.editor.buffers.is_empty() {
            return;
        }
        let fallback_idx = self
            .editor
            .current_buffer
            .min(self.editor.buffers.len() - 1);
        self.editor.current_buffer = fallback_idx;
        let fallback_id = self.editor.buffers[fallback_idx].id;

        if self
            .editor
            .find_buffer_index_by_id(self.primary_pane.buffer_id)
            .is_none()
        {
            self.primary_pane.buffer_id = fallback_id;
        }
        if let Some(secondary) = &mut self.secondary_pane
            && self
                .editor
                .find_buffer_index_by_id(secondary.buffer_id)
                .is_none()
        {
            secondary.buffer_id = fallback_id;
        }

        if self.editor.buffers.len() <= 1 {
            self.split_orientation = None;
            self.secondary_pane = None;
            self.active_pane = 0;
        }
        if self.secondary_pane.is_none() {
            self.split_orientation = None;
            self.active_pane = 0;
        }
        if self.active_pane > 0 && self.secondary_pane.is_none() {
            self.active_pane = 0;
        }
        self.sync_editor_to_active_pane();
    }

    pub(super) fn sync_editor_to_active_pane(&mut self) {
        let desired_id = self
            .pane_state(self.active_pane)
            .map(|pane| pane.buffer_id)
            .unwrap_or_else(|| self.editor.current().id);
        if let Some(idx) = self.editor.find_buffer_index_by_id(desired_id) {
            self.editor.current_buffer = idx;
            return;
        }
        self.editor.current_buffer = self
            .editor
            .current_buffer
            .min(self.editor.buffers.len() - 1);
        let fallback_id = self.editor.current().id;
        self.active_pane_mut().buffer_id = fallback_id;
    }

    fn choose_split_buffer_id(&self) -> usize {
        let current_id = self.editor.current().id;
        if let Some(prev_id) = self.previous_buffer_id
            && prev_id != current_id
            && self.editor.find_buffer_index_by_id(prev_id).is_some()
        {
            return prev_id;
        }
        self.editor
            .buffers
            .iter()
            .find(|buffer| buffer.id != current_id)
            .map(|buffer| buffer.id)
            .unwrap_or(current_id)
    }

    pub(super) fn open_split(&mut self, orientation: SplitOrientation) {
        if self.secondary_pane.is_none() {
            let buffer_id = self.choose_split_buffer_id();
            // The new pane inherits the active pane's size verbatim, including
            // an unmeasured zero, until the next frame measures it for real.
            let (viewport_rows, viewport_cols) = self.active_viewport_size();
            self.secondary_pane = Some(PaneState {
                buffer_id,
                viewport_top: self.active_viewport_top(),
                viewport_left: self.active_viewport_left(),
                viewport_rows,
                viewport_cols,
            });
        }
        self.split_orientation = Some(orientation);
        self.status = match orientation {
            SplitOrientation::Vertical => "Vertical split".to_string(),
            SplitOrientation::Horizontal => "Horizontal split".to_string(),
        };
    }

    pub(super) fn close_split_keep_focused_buffer(&mut self) {
        let Some(secondary) = self.secondary_pane.clone() else {
            self.status = "No split to close".to_string();
            return;
        };
        let kept = if self.active_pane == 0 {
            self.primary_pane.clone()
        } else {
            secondary
        };
        self.primary_pane = kept;
        self.secondary_pane = None;
        self.split_orientation = None;
        self.active_pane = 0;
        self.sync_editor_to_active_pane();
        self.ensure_cursor_visible();
        self.status = "Closed split".to_string();
    }

    pub(super) fn move_focus_between_vertical_split(&mut self) {
        if self.secondary_pane.is_none() {
            self.status = "No split active".to_string();
            return;
        }
        if self.split_orientation != Some(SplitOrientation::Vertical) {
            self.status = "Focus move expects a vertical split".to_string();
            return;
        }
        self.active_pane = 1 - self.active_pane;
        self.sync_editor_to_active_pane();
        self.ensure_cursor_visible();
        self.status = "Moved focus between vertical panes".to_string();
    }

    pub(super) fn move_focus_between_horizontal_split(&mut self) {
        if self.secondary_pane.is_none() {
            self.status = "No split active".to_string();
            return;
        }
        if self.split_orientation != Some(SplitOrientation::Horizontal) {
            self.status = "Focus move expects a horizontal split".to_string();
            return;
        }
        self.active_pane = 1 - self.active_pane;
        self.sync_editor_to_active_pane();
        self.ensure_cursor_visible();
        self.status = "Moved focus between horizontal panes".to_string();
    }
}
