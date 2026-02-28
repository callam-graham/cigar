use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use ropey::Rope;

#[derive(Clone, Debug)]
struct BufferSnapshot {
    text: String,
    cursor: usize,
    secondary_cursors: Vec<usize>,
    selection_anchor: Option<usize>,
    secondary_selection_anchors: Vec<Option<usize>>,
}

#[derive(Clone, Debug)]
pub struct Buffer {
    pub id: usize,
    pub name: String,
    pub path: Option<PathBuf>,
    pub text: Rope,
    pub cursor: usize,
    secondary_cursors: Vec<usize>,
    selection_anchor: Option<usize>,
    secondary_selection_anchors: Vec<Option<usize>>,
    pub mark_ring: Vec<usize>,
    pub dirty: bool,
    pub lsp_version: i32,
    pub text_revision: u64,
    undo_stack: Vec<BufferSnapshot>,
    redo_stack: Vec<BufferSnapshot>,
}

impl Buffer {
    pub fn scratch(id: usize) -> Self {
        Self {
            id,
            name: "*scratch*".to_string(),
            path: None,
            text: Rope::from_str("Welcome to Cigar.\n\nAlt+X or F4 opens the command minibuffer.\n"),
            cursor: 0,
            secondary_cursors: Vec::new(),
            selection_anchor: None,
            secondary_selection_anchors: Vec::new(),
            mark_ring: Vec::new(),
            dirty: false,
            lsp_version: 1,
            text_revision: 0,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    pub fn from_path(id: usize, path: PathBuf) -> Result<Self> {
        let content = fs::read_to_string(&path)?;
        let name = path
            .file_name()
            .and_then(|v| v.to_str())
            .unwrap_or("*buffer*")
            .to_string();
        Ok(Self {
            id,
            name,
            path: Some(path),
            text: Rope::from_str(&content),
            cursor: 0,
            secondary_cursors: Vec::new(),
            selection_anchor: None,
            secondary_selection_anchors: Vec::new(),
            mark_ring: Vec::new(),
            dirty: false,
            lsp_version: 1,
            text_revision: 0,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        })
    }

    pub fn empty_for_path(id: usize, path: PathBuf) -> Self {
        let name = path
            .file_name()
            .and_then(|v| v.to_str())
            .unwrap_or("*buffer*")
            .to_string();
        Self {
            id,
            name,
            path: Some(path),
            text: Rope::new(),
            cursor: 0,
            secondary_cursors: Vec::new(),
            selection_anchor: None,
            secondary_selection_anchors: Vec::new(),
            mark_ring: Vec::new(),
            dirty: false,
            lsp_version: 1,
            text_revision: 0,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    pub fn display_name(&self) -> String {
        if self.dirty {
            format!("{}*", self.name)
        } else {
            self.name.clone()
        }
    }

    pub fn len_chars(&self) -> usize {
        self.text.len_chars()
    }

    pub fn line_count(&self) -> usize {
        self.text.len_lines().max(1)
    }

    pub fn secondary_cursors(&self) -> &[usize] {
        &self.secondary_cursors
    }

    pub fn clear_secondary_cursors(&mut self) {
        self.secondary_cursors.clear();
        self.secondary_selection_anchors.clear();
    }

    pub fn clear_selection(&mut self) {
        self.selection_anchor = None;
        self.secondary_selection_anchors.fill(None);
    }

    pub fn selection_ranges(&self) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        if let Some(anchor) = self.selection_anchor
            && anchor != self.cursor
        {
            out.push((anchor.min(self.cursor), anchor.max(self.cursor)));
        }
        for (idx, &cursor) in self.secondary_cursors.iter().enumerate() {
            if let Some(Some(anchor)) = self.secondary_selection_anchors.get(idx)
                && *anchor != cursor
            {
                out.push(((*anchor).min(cursor), (*anchor).max(cursor)));
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    pub fn delete_selections(&mut self) -> bool {
        let ranges = self.selection_ranges();
        if ranges.is_empty() {
            return false;
        }

        self.record_undo_snapshot();
        let merged = merge_ranges(ranges);
        let old_primary = self.cursor;
        let old_secondary = self.secondary_cursors.clone();

        for &(start, end) in merged.iter().rev() {
            self.text.remove(start..end);
        }

        self.cursor = map_cursor_after_deletions(old_primary, &merged);
        self.secondary_cursors = old_secondary
            .into_iter()
            .map(|pos| map_cursor_after_deletions(pos, &merged))
            .collect();
        self.selection_anchor = None;
        self.secondary_selection_anchors = vec![None; self.secondary_cursors.len()];
        self.normalize_secondary_pairs();
        self.dirty = true;
        self.text_revision = self.text_revision.saturating_add(1);
        true
    }

    pub fn add_cursor_above(&mut self) -> bool {
        self.add_cursor_vertical(-1)
    }

    pub fn add_cursor_below(&mut self) -> bool {
        self.add_cursor_vertical(1)
    }

    pub fn move_left(&mut self, selecting: bool) {
        self.update_selection_for_motion(selecting);
        self.cursor = self.cursor.saturating_sub(1);
        for cursor in &mut self.secondary_cursors {
            *cursor = cursor.saturating_sub(1);
        }
        self.collapse_empty_selection();
    }

    pub fn move_right(&mut self, selecting: bool) {
        self.update_selection_for_motion(selecting);
        let len = self.len_chars();
        self.cursor = (self.cursor + 1).min(len);
        for cursor in &mut self.secondary_cursors {
            *cursor = (*cursor + 1).min(len);
        }
        self.collapse_empty_selection();
    }

    pub fn move_line_start(&mut self, selecting: bool) {
        self.update_selection_for_motion(selecting);
        let (line, _) = self.line_col();
        self.cursor = self.text.line_to_char(line);
        let lines = self
            .secondary_cursors
            .iter()
            .map(|&cursor| self.line_col_for_cursor(cursor).0)
            .collect::<Vec<_>>();
        for (idx, line) in lines.into_iter().enumerate() {
            self.secondary_cursors[idx] = self.text.line_to_char(line);
        }
        self.collapse_empty_selection();
    }

    pub fn move_line_end(&mut self, selecting: bool) {
        self.update_selection_for_motion(selecting);
        let (line, _) = self.line_col();
        self.cursor = self.char_index_for_line_col(line, usize::MAX);
        let lines = self
            .secondary_cursors
            .iter()
            .map(|&cursor| self.line_col_for_cursor(cursor).0)
            .collect::<Vec<_>>();
        for (idx, line) in lines.into_iter().enumerate() {
            self.secondary_cursors[idx] = self.char_index_for_line_col(line, usize::MAX);
        }
        self.collapse_empty_selection();
    }

    pub fn move_word_left(&mut self, selecting: bool) {
        self.update_selection_for_motion(selecting);
        self.cursor = self.move_word_left_single(self.cursor);
        let old = self.secondary_cursors.clone();
        self.secondary_cursors = old
            .into_iter()
            .map(|cursor| self.move_word_left_single(cursor))
            .collect();
        self.collapse_empty_selection();
    }

    pub fn move_word_right(&mut self, selecting: bool) {
        self.update_selection_for_motion(selecting);
        self.cursor = self.move_word_right_single(self.cursor);
        let old = self.secondary_cursors.clone();
        self.secondary_cursors = old
            .into_iter()
            .map(|cursor| self.move_word_right_single(cursor))
            .collect();
        self.collapse_empty_selection();
    }

    pub fn move_vertical(&mut self, direction: isize, selecting: bool) {
        self.update_selection_for_motion(selecting);
        let (line, col) = self.line_col();
        let target_line = if direction < 0 {
            line.saturating_sub(direction.unsigned_abs())
        } else {
            line.saturating_add(direction as usize)
        };
        self.cursor = self.char_index_for_line_col(target_line, col);

        let secondary_line_cols = self
            .secondary_cursors
            .iter()
            .map(|&cursor| self.line_col_for_cursor(cursor))
            .collect::<Vec<_>>();
        for (idx, (line, col)) in secondary_line_cols.into_iter().enumerate() {
            let target_line = if direction < 0 {
                line.saturating_sub(direction.unsigned_abs())
            } else {
                line.saturating_add(direction as usize)
            };
            self.secondary_cursors[idx] = self.char_index_for_line_col(target_line, col);
        }
        self.collapse_empty_selection();
    }

    pub fn insert_char(&mut self, ch: char) {
        self.record_undo_snapshot();
        let positions = self.sorted_unique_cursors();
        let old_primary = self.cursor;
        let mut delta = 0usize;
        let mut new_primary = old_primary;
        let mut new_secondary = Vec::new();

        for pos in positions {
            let idx = pos + delta;
            self.text.insert_char(idx, ch);
            let new_pos = idx + 1;
            if pos == old_primary {
                new_primary = new_pos;
            } else {
                new_secondary.push(new_pos);
            }
            delta += 1;
        }

        self.cursor = new_primary;
        self.secondary_cursors = new_secondary;
        self.selection_anchor = None;
        self.secondary_selection_anchors = vec![None; self.secondary_cursors.len()];
        self.normalize_secondary_pairs();
        self.dirty = true;
        self.text_revision = self.text_revision.saturating_add(1);
    }

    pub fn insert_str(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.record_undo_snapshot();
        let insert_len = text.chars().count();
        let positions = self.sorted_unique_cursors();
        let old_primary = self.cursor;
        let mut delta = 0usize;
        let mut new_primary = old_primary;
        let mut new_secondary = Vec::new();

        for pos in positions {
            let idx = pos + delta;
            self.text.insert(idx, text);
            let new_pos = idx + insert_len;
            if pos == old_primary {
                new_primary = new_pos;
            } else {
                new_secondary.push(new_pos);
            }
            delta += insert_len;
        }

        self.cursor = new_primary;
        self.secondary_cursors = new_secondary;
        self.selection_anchor = None;
        self.secondary_selection_anchors = vec![None; self.secondary_cursors.len()];
        self.normalize_secondary_pairs();
        self.dirty = true;
        self.text_revision = self.text_revision.saturating_add(1);
    }

    pub fn backspace(&mut self) {
        let positions = self.sorted_unique_cursors();
        if positions.iter().all(|pos| *pos == 0) {
            return;
        }

        self.record_undo_snapshot();
        let old_primary = self.cursor;
        let mut deleted = 0usize;
        let mut new_primary = old_primary;
        let mut new_secondary = Vec::new();

        for pos in positions {
            if pos == 0 {
                if pos == old_primary {
                    new_primary = 0;
                } else {
                    new_secondary.push(0);
                }
                continue;
            }

            let start = pos - 1;
            let adj = start.saturating_sub(deleted);
            self.text.remove(adj..adj + 1);
            let new_pos = pos.saturating_sub(1).saturating_sub(deleted);
            if pos == old_primary {
                new_primary = new_pos;
            } else {
                new_secondary.push(new_pos);
            }
            deleted += 1;
        }

        self.cursor = new_primary;
        self.secondary_cursors = new_secondary;
        self.selection_anchor = None;
        self.secondary_selection_anchors = vec![None; self.secondary_cursors.len()];
        self.normalize_secondary_pairs();
        self.dirty = true;
        self.text_revision = self.text_revision.saturating_add(1);
    }

    pub fn replace_range(&mut self, start: usize, end: usize, insert: &str) {
        if start > end || end > self.len_chars() {
            return;
        }
        self.record_undo_snapshot();
        self.text.remove(start..end);
        self.text.insert(start, insert);
        self.cursor = start + insert.chars().count();
        self.secondary_cursors.clear();
        self.selection_anchor = None;
        self.secondary_selection_anchors.clear();
        self.dirty = true;
        self.text_revision = self.text_revision.saturating_add(1);
    }

    pub fn text_range(&self, start: usize, end: usize) -> String {
        if start >= end || end > self.len_chars() {
            return String::new();
        }
        self.text.slice(start..end).to_string()
    }

    pub fn undo(&mut self) -> bool {
        let Some(snapshot) = self.undo_stack.pop() else {
            return false;
        };
        self.redo_stack.push(BufferSnapshot {
            text: self.text.to_string(),
            cursor: self.cursor,
            secondary_cursors: self.secondary_cursors.clone(),
            selection_anchor: self.selection_anchor,
            secondary_selection_anchors: self.secondary_selection_anchors.clone(),
        });
        self.text = Rope::from_str(&snapshot.text);
        self.cursor = snapshot.cursor.min(self.text.len_chars());
        self.secondary_cursors = snapshot
            .secondary_cursors
            .into_iter()
            .map(|pos| pos.min(self.text.len_chars()))
            .collect();
        self.selection_anchor = snapshot.selection_anchor;
        self.secondary_selection_anchors = snapshot.secondary_selection_anchors;
        self.normalize_secondary_pairs();
        self.dirty = true;
        self.text_revision = self.text_revision.saturating_add(1);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(snapshot) = self.redo_stack.pop() else {
            return false;
        };
        self.undo_stack.push(BufferSnapshot {
            text: self.text.to_string(),
            cursor: self.cursor,
            secondary_cursors: self.secondary_cursors.clone(),
            selection_anchor: self.selection_anchor,
            secondary_selection_anchors: self.secondary_selection_anchors.clone(),
        });
        self.text = Rope::from_str(&snapshot.text);
        self.cursor = snapshot.cursor.min(self.text.len_chars());
        self.secondary_cursors = snapshot
            .secondary_cursors
            .into_iter()
            .map(|pos| pos.min(self.text.len_chars()))
            .collect();
        self.selection_anchor = snapshot.selection_anchor;
        self.secondary_selection_anchors = snapshot.secondary_selection_anchors;
        self.normalize_secondary_pairs();
        self.dirty = true;
        self.text_revision = self.text_revision.saturating_add(1);
        true
    }

    fn record_undo_snapshot(&mut self) {
        self.undo_stack.push(BufferSnapshot {
            text: self.text.to_string(),
            cursor: self.cursor,
            secondary_cursors: self.secondary_cursors.clone(),
            selection_anchor: self.selection_anchor,
            secondary_selection_anchors: self.secondary_selection_anchors.clone(),
        });
        self.redo_stack.clear();
    }

    pub fn line_col(&self) -> (usize, usize) {
        self.line_col_for_cursor(self.cursor)
    }

    pub fn line_col_for_cursor(&self, cursor: usize) -> (usize, usize) {
        if self.len_chars() == 0 {
            return (0, 0);
        }
        let len = self.len_chars();
        let cursor = cursor.min(len);
        if cursor == len {
            let line = self.text.len_lines().saturating_sub(1);
            let start = self.text.line_to_char(line);
            let end = self.text.line_to_char(line + 1);
            let mut max_col = end.saturating_sub(start);
            if end > start && self.text.char(end.saturating_sub(1)) == '\n' {
                max_col = max_col.saturating_sub(1);
            }
            return (line, max_col);
        }

        let line = self.text.char_to_line(cursor);
        let col = cursor.saturating_sub(self.text.line_to_char(line));
        (line, col)
    }

    pub fn set_cursor_line_col(&mut self, line: usize, col: usize) {
        self.cursor = self.char_index_for_line_col(line, col);
        self.clear_selection();
    }

    fn move_word_left_single(&self, cursor: usize) -> usize {
        if cursor == 0 {
            return 0;
        }

        let mut idx = cursor.saturating_sub(1);
        while idx > 0 && !is_word_char(self.text.char(idx)) {
            idx = idx.saturating_sub(1);
        }
        while idx > 0 && is_word_char(self.text.char(idx.saturating_sub(1))) {
            idx = idx.saturating_sub(1);
        }
        idx
    }

    fn move_word_right_single(&self, cursor: usize) -> usize {
        let len = self.len_chars();
        if cursor >= len {
            return len;
        }

        let mut idx = cursor;
        if idx < len && is_word_char(self.text.char(idx)) {
            while idx < len && is_word_char(self.text.char(idx)) {
                idx += 1;
            }
        }
        while idx < len && !is_word_char(self.text.char(idx)) {
            idx += 1;
        }
        idx.min(len)
    }

    fn sorted_unique_cursors(&self) -> Vec<usize> {
        let mut out = Vec::with_capacity(1 + self.secondary_cursors.len());
        out.push(self.cursor.min(self.len_chars()));
        out.extend(
            self.secondary_cursors
                .iter()
                .copied()
                .map(|pos| pos.min(self.len_chars())),
        );
        out.sort_unstable();
        out.dedup();
        out
    }

    fn add_cursor_vertical(&mut self, direction: isize) -> bool {
        let (line, col) = self.line_col();
        let target_line = if direction < 0 {
            line.saturating_sub(direction.unsigned_abs())
        } else {
            line.saturating_add(direction as usize)
        }
        .min(self.line_count().saturating_sub(1));

        if target_line == line {
            return false;
        }

        let pos = self.char_index_for_line_col(target_line, col);
        if pos == self.cursor || self.secondary_cursors.contains(&pos) {
            return false;
        }
        self.secondary_cursors.push(pos);
        self.secondary_selection_anchors.push(None);
        self.normalize_secondary_pairs();
        true
    }

    fn update_selection_for_motion(&mut self, selecting: bool) {
        if selecting {
            if self.selection_anchor.is_none() {
                self.selection_anchor = Some(self.cursor);
            }
            if self.secondary_selection_anchors.len() < self.secondary_cursors.len() {
                self.secondary_selection_anchors
                    .resize(self.secondary_cursors.len(), None);
            }
            for (idx, cursor) in self.secondary_cursors.iter().enumerate() {
                if self.secondary_selection_anchors[idx].is_none() {
                    self.secondary_selection_anchors[idx] = Some(*cursor);
                }
            }
        } else {
            self.clear_selection();
        }
    }

    fn collapse_empty_selection(&mut self) {
        if self.selection_anchor == Some(self.cursor) {
            self.selection_anchor = None;
        }
        for (idx, cursor) in self.secondary_cursors.iter().enumerate() {
            if let Some(anchor) = self.secondary_selection_anchors[idx]
                && anchor == *cursor
            {
                self.secondary_selection_anchors[idx] = None;
            }
        }
    }

    fn normalize_secondary_pairs(&mut self) {
        let mut pairs = self
            .secondary_cursors
            .iter()
            .copied()
            .zip(self.secondary_selection_anchors.iter().copied())
            .filter(|(cursor, _)| *cursor != self.cursor)
            .collect::<Vec<_>>();
        pairs.sort_by_key(|(cursor, _)| *cursor);
        pairs.dedup_by(|a, b| a.0 == b.0);
        self.secondary_cursors = pairs.iter().map(|(cursor, _)| *cursor).collect();
        self.secondary_selection_anchors = pairs.into_iter().map(|(_, anchor)| anchor).collect();
    }

    fn char_index_for_line_col(&self, line: usize, col: usize) -> usize {
        let line = line.min(self.text.len_lines().saturating_sub(1));
        let start = self.text.line_to_char(line);
        let end = self.text.line_to_char(line + 1);
        let mut max_col = end.saturating_sub(start);
        if end > start && self.text.char(end.saturating_sub(1)) == '\n' {
            max_col = max_col.saturating_sub(1);
        }
        start + col.min(max_col)
    }
}

fn map_cursor_after_deletions(pos: usize, ranges: &[(usize, usize)]) -> usize {
    let mut deleted_before = 0usize;
    for &(start, end) in ranges {
        if pos >= end {
            deleted_before += end - start;
            continue;
        }
        if pos >= start {
            return start.saturating_sub(deleted_before);
        }
        break;
    }
    pos.saturating_sub(deleted_before)
}

fn merge_ranges(mut ranges: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    if ranges.is_empty() {
        return ranges;
    }
    ranges.sort_unstable();
    let mut merged = vec![ranges[0]];
    for (start, end) in ranges.into_iter().skip(1) {
        if let Some((_, last_end)) = merged.last_mut()
            && start <= *last_end
        {
            *last_end = (*last_end).max(end);
        } else {
            merged.push((start, end));
        }
    }
    merged
}

#[derive(Debug)]
pub struct EditorState {
    pub buffers: Vec<Buffer>,
    pub current_buffer: usize,
    next_id: usize,
}

impl EditorState {
    pub fn new() -> Self {
        Self {
            buffers: vec![Buffer::scratch(0)],
            current_buffer: 0,
            next_id: 1,
        }
    }

    pub fn current(&self) -> &Buffer {
        &self.buffers[self.current_buffer]
    }

    pub fn current_mut(&mut self) -> &mut Buffer {
        &mut self.buffers[self.current_buffer]
    }

    pub fn alloc_id(&mut self) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn find_buffer_by_path(&self, path: &Path) -> Option<usize> {
        self.buffers
            .iter()
            .enumerate()
            .find(|(_, buffer)| buffer.path.as_deref() == Some(path))
            .map(|(idx, _)| idx)
    }

    pub fn add_buffer(&mut self, buffer: Buffer) -> usize {
        self.buffers.push(buffer);
        self.buffers.len() - 1
    }

    pub fn find_buffer_index_by_id(&self, id: usize) -> Option<usize> {
        self.buffers
            .iter()
            .enumerate()
            .find(|(_, buffer)| buffer.id == id)
            .map(|(idx, _)| idx)
    }

    pub fn remove_buffer_by_id(&mut self, id: usize) -> Option<Buffer> {
        let idx = self.find_buffer_index_by_id(id)?;
        self.remove_buffer_by_index(idx)
    }

    pub fn remove_buffer_by_index(&mut self, idx: usize) -> Option<Buffer> {
        if self.buffers.len() <= 1 || idx >= self.buffers.len() {
            return None;
        }
        let removed = self.buffers.remove(idx);
        if self.current_buffer > idx {
            self.current_buffer = self.current_buffer.saturating_sub(1);
        } else if self.current_buffer == idx {
            self.current_buffer = idx.min(self.buffers.len().saturating_sub(1));
        }
        Some(removed)
    }
}

fn is_word_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

#[cfg(test)]
mod tests {
    use super::Buffer;

    #[test]
    fn move_right_stops_at_eof() {
        let mut b = Buffer::scratch(0);
        b.text = ropey::Rope::from_str("abc");
        b.cursor = 3;
        b.move_right(false);
        assert_eq!(b.cursor, 3);
    }

    #[test]
    fn line_end_is_insertion_point() {
        let mut b = Buffer::scratch(0);
        b.text = ropey::Rope::from_str("abc\n");
        b.set_cursor_line_col(0, usize::MAX);
        assert_eq!(b.cursor, 3);
        b.insert_char('x');
        assert_eq!(b.text.to_string(), "abcx\n");
    }

    #[test]
    fn multi_cursor_insert_and_backspace() {
        let mut b = Buffer::scratch(0);
        b.text = ropey::Rope::from_str("ab\ncd");
        b.set_cursor_line_col(0, 1);
        assert!(b.add_cursor_below());
        b.insert_char('X');
        assert_eq!(b.text.to_string(), "aXb\ncXd");
        b.backspace();
        assert_eq!(b.text.to_string(), "ab\ncd");
    }

    #[test]
    fn mirrored_selection_delete() {
        let mut b = Buffer::scratch(0);
        b.text = ropey::Rope::from_str("abc\ndef");
        b.set_cursor_line_col(0, 0);
        assert!(b.add_cursor_below());
        b.move_right(true);
        b.move_right(true);
        assert_eq!(b.selection_ranges(), vec![(0, 2), (4, 6)]);
        assert!(b.delete_selections());
        assert_eq!(b.text.to_string(), "c\nf");
    }
}
