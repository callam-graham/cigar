//! GUI-owned logical windows. No terminal geometry or document-sized scans.
use std::collections::{HashMap, HashSet};

use cigar_core::{Buffer, EditorState};

pub const MAX_ROWS: usize = 512;
pub const MAX_COLUMNS: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub top: usize,
    pub left: usize,
    pub rows: usize,
    pub columns: usize,
}

impl Window {
    pub fn contains(&self, line: usize, column: usize) -> bool {
        (self.top..self.top.saturating_add(self.rows)).contains(&line)
            && (self.left..self.left.saturating_add(self.columns)).contains(&column)
    }

    fn reveal(&mut self, line: usize, column: usize) {
        self.top = reveal_axis(self.top, self.rows, line);
        self.left = reveal_axis(self.left, self.columns, column);
    }
}

fn reveal_axis(start: usize, count: usize, cursor: usize) -> usize {
    if cursor < start {
        cursor
    } else if cursor >= start.saturating_add(count) {
        cursor.saturating_sub(count - 1)
    } else {
        start
    }
}

#[derive(Debug)]
struct Viewport {
    visual_columns: usize,
    window: Window,
    observed: (usize, u64),
    remainder: (f64, f64),
    reveal_pending: bool,
}

impl Viewport {
    fn new(buffer: &Buffer, rows: usize, columns: usize) -> Self {
        let mut window = Window {
            top: 0,
            left: 0,
            rows,
            columns,
        };
        let (line, column) = buffer.line_col();
        window.reveal(line, column);
        Self {
            visual_columns: 0,
            window,
            observed: (buffer.cursor, buffer.text_revision),
            remainder: (0.0, 0.0),
            reveal_pending: true,
        }
    }

    fn sync(&mut self, buffer: &Buffer, rows: usize, columns: usize) {
        let (line, column) = buffer.line_col();
        let changed = self.observed != (buffer.cursor, buffer.text_revision);
        let was_visible = self.window.contains(line, column);
        let resized = self.window.rows != rows || self.window.columns != columns;
        self.window.rows = rows;
        self.window.columns = columns;
        if changed || (resized && was_visible) {
            self.reveal_pending = true;
            self.window.reveal(line, column);
            self.remainder = (0.0, 0.0);
        }
        self.observed = (buffer.cursor, buffer.text_revision);
        self.clamp(buffer);
    }

    fn clamp(&mut self, buffer: &Buffer) {
        self.window.top = self
            .window
            .top
            .min(buffer.line_count().saturating_sub(self.window.rows));
        // Only inspect line metadata in the visible window, never the whole file.
        let end = self
            .window
            .top
            .saturating_add(self.window.rows)
            .min(buffer.line_count());
        let longest = (self.window.top..end)
            .map(|line| buffer.text.line(line).len_chars())
            .max()
            .unwrap_or(0);
        self.window.left = self.window.left.min(
            longest
                .max(self.visual_columns)
                .saturating_add(1)
                .saturating_sub(self.window.columns),
        );
    }

    fn scroll(&mut self, buffer: &Buffer, x: f64, y: f64) -> bool {
        let before = self.window;
        self.window.left = scroll_axis(self.window.left, &mut self.remainder.0, x);
        self.window.top = scroll_axis(self.window.top, &mut self.remainder.1, y);
        self.clamp(buffer);
        if self.window.left == before.left && x != 0.0 {
            // Do not build up momentum against a boundary.
            if (x < 0.0 && self.window.left == 0) || x.abs() >= 1.0 {
                self.remainder.0 = 0.0;
            }
        }
        if self.window.top == before.top && y != 0.0 {
            if (y < 0.0 && self.window.top == 0) || y.abs() >= 1.0 {
                self.remainder.1 = 0.0;
            }
        }
        self.window != before
    }
}

fn scroll_axis(position: usize, remainder: &mut f64, delta: f64) -> usize {
    if !delta.is_finite() {
        return position;
    }
    *remainder += delta;
    let whole = remainder.trunc();
    *remainder -= whole;
    if whole < 0.0 {
        position.saturating_sub((-whole) as usize)
    } else {
        position.saturating_add(whole as usize)
    }
}

#[derive(Default)]
pub struct Viewports {
    entries: HashMap<usize, Viewport>,
}

impl Viewports {
    pub fn set_visual_columns(&mut self, buffer: &Buffer, columns: usize) {
        if let Some(viewport) = self.entries.get_mut(&buffer.id) {
            viewport.visual_columns = columns;
            viewport.clamp(buffer);
        }
    }

    pub fn reveal_visual(&mut self, buffer: &Buffer, x: f32, width: f32, unit: f32) {
        if let Some(viewport) = self.entries.get_mut(&buffer.id) {
            let left = viewport.window.left as f32 * unit;
            if x < left {
                viewport.window.left = (x.max(0.0) / unit).floor() as usize;
            } else if x >= left + width {
                viewport.window.left = ((x - width).max(0.0) / unit).ceil() as usize + 1;
            }
            viewport.remainder.0 = 0.0;
            viewport.clamp(buffer);
        }
    }
    pub fn sync(&mut self, editor: &EditorState, rows: usize, columns: usize) -> Window {
        let live: HashSet<_> = editor.buffers.iter().map(|buffer| buffer.id).collect();
        self.entries.retain(|id, _| live.contains(id));
        let buffer = editor.current();
        let rows = rows.clamp(1, MAX_ROWS);
        let columns = columns.clamp(1, MAX_COLUMNS);
        let viewport = self
            .entries
            .entry(buffer.id)
            .or_insert_with(|| Viewport::new(buffer, rows, columns));
        viewport.sync(buffer, rows, columns);
        viewport.window
    }

    pub fn take_reveal_request(&mut self, buffer: &Buffer) -> bool {
        self.entries
            .get_mut(&buffer.id)
            .is_some_and(|viewport| std::mem::take(&mut viewport.reveal_pending))
    }

    pub fn reveal_horizontal(&mut self, buffer: &Buffer, left: usize) {
        if let Some(viewport) = self.entries.get_mut(&buffer.id) {
            viewport.window.left = left;
            viewport.remainder.0 = 0.0;
            viewport.clamp(buffer);
        }
    }

    /// Deltas are in logical rows/columns, positive toward the end of the file.
    /// The caller first synchronizes the current buffer and surface dimensions.
    pub fn scroll(&mut self, buffer: &Buffer, x: f64, y: f64) -> bool {
        self.entries
            .get_mut(&buffer.id)
            .is_some_and(|viewport| viewport.scroll(buffer, x, y))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor() -> EditorState {
        let mut editor = EditorState::new();
        editor
            .current_mut()
            .insert_str(&format!("{}\n", "x".repeat(200)).repeat(100));
        editor.current_mut().set_cursor_line_col(0, 0);
        editor
    }

    #[test]
    fn scrolling_survives_idle_sync_and_never_moves_the_cursor() {
        let editor = editor();
        let mut views = Viewports::default();
        views.sync(&editor, 10, 40);
        assert!(views.scroll(editor.current(), 30.0, 20.0));
        for _ in 0..100 {
            assert_eq!(
                views.sync(&editor, 10, 40),
                Window {
                    top: 20,
                    left: 30,
                    rows: 10,
                    columns: 40
                }
            );
        }
        assert_eq!(editor.current().cursor, 0);
    }

    #[test]
    fn movement_reveals_only_when_needed_and_edits_reveal_even_at_same_cursor() {
        let mut editor = editor();
        let mut views = Viewports::default();
        views.sync(&editor, 10, 40);
        editor.current_mut().set_cursor_line_col(5, 20);
        assert_eq!(views.sync(&editor, 10, 40).top, 0);
        editor.current_mut().set_cursor_line_col(20, 80);
        let window = views.sync(&editor, 10, 40);
        assert_eq!((window.top, window.left), (11, 41));
        views.scroll(editor.current(), 0.0, 30.0);
        editor.current_mut().delete_forward();
        assert!(views.sync(&editor, 10, 40).contains(20, 80));
    }

    #[test]
    fn fractional_trackpad_deltas_accumulate_and_edges_saturate() {
        let editor = editor();
        let mut views = Viewports::default();
        views.sync(&editor, 10, 40);
        for _ in 0..3 {
            views.scroll(editor.current(), 0.25, 0.25);
        }
        assert_eq!(views.sync(&editor, 10, 40).top, 0);
        views.scroll(editor.current(), 0.25, 0.25);
        assert_eq!(
            (
                views.sync(&editor, 10, 40).top,
                views.sync(&editor, 10, 40).left
            ),
            (1, 1)
        );
        views.scroll(editor.current(), f64::MAX, f64::MAX);
        assert_eq!(
            views.sync(&editor, 10, 40).top,
            editor.current().line_count() - 10
        );
        views.scroll(editor.current(), -f64::MAX, -f64::MAX);
        let window = views.sync(&editor, 10, 40);
        assert_eq!((window.top, window.left), (0, 0));
        views.scroll(editor.current(), f64::NAN, f64::INFINITY);
        assert_eq!(views.sync(&editor, 10, 40), window);
    }

    #[test]
    fn resize_preserves_a_scrolled_view_but_keeps_a_visible_cursor_visible() {
        let mut editor = editor();
        let mut views = Viewports::default();
        views.sync(&editor, 10, 40);
        views.scroll(editor.current(), 0.0, 30.0);
        assert_eq!(views.sync(&editor, 5, 20).top, 30);
        editor.current_mut().set_cursor_line_col(34, 10);
        views.sync(&editor, 5, 20);
        assert!(views.sync(&editor, 2, 5).contains(34, 10));
    }

    #[test]
    fn buffer_switch_restores_each_window_and_closed_entries_are_removed() {
        let mut editor = editor();
        let mut second = editor.current().clone();
        second.id = editor.alloc_id();
        editor.add_buffer(second);
        let mut views = Viewports::default();
        views.sync(&editor, 10, 40);
        views.scroll(editor.current(), 10.0, 20.0);
        editor.current_buffer = 1;
        views.sync(&editor, 10, 40);
        views.scroll(editor.current(), 20.0, 40.0);
        editor.current_buffer = 0;
        let first = views.sync(&editor, 10, 40);
        assert_eq!((first.top, first.left), (20, 10));
        editor.current_buffer = 1;
        assert_eq!(views.sync(&editor, 10, 40).top, 40);
        editor.remove_buffer_by_id(0);
        views.sync(&editor, 10, 40);
        assert_eq!(views.entries.len(), 1);
    }

    #[test]
    fn dimensions_are_bounded_and_document_shrink_clamps_the_view() {
        let mut editor = editor();
        let mut views = Viewports::default();
        let window = views.sync(&editor, usize::MAX, usize::MAX);
        assert_eq!((window.rows, window.columns), (MAX_ROWS, MAX_COLUMNS));
        views.sync(&editor, 0, 0);
        views.scroll(editor.current(), 100.0, 100.0);
        editor.current_mut().undo();
        let window = views.sync(&editor, 10, 40);
        assert_eq!(window.top, 0);
        assert!(window.left < 40);
    }
}
