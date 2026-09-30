use std::collections::VecDeque;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
#[cfg(target_os = "linux")]
use std::process::Command as ProcessCommand;
#[cfg(target_os = "linux")]
use std::process::Stdio;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

use anyhow::{Context, Result};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::app::{AppEvent, AppEventSender};
use crate::keys::{Key, KeyEventKind, KeyModifiers, KeyPress};
use crate::style::{Color, Style};
#[cfg(test)]
use crate::style::{StyledLine, StyledSpan};

const DEFAULT_TERMINAL_ROWS: u16 = 24;
const DEFAULT_TERMINAL_COLS: u16 = 80;
const TERMINAL_SCROLLBACK: usize = 10_000;
const TERMINAL_OUTPUT_QUEUE_CAPACITY: usize = 1024 * 1024;

#[derive(Clone, Debug)]
pub enum TerminalCommand {
    DefaultShell,
    #[cfg_attr(not(test), allow(dead_code))]
    Program {
        program: String,
        args: Vec<String>,
    },
}

#[derive(Clone, Debug)]
pub struct TerminalView {
    pub cursor_row: usize,
    pub cursor_col: usize,
    pub line_count: usize,
    pub mouse_tracking: TerminalMouseTracking,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
struct TerminalStyleState {
    fg: Option<Color>,
    bg: Option<Color>,
    bold: bool,
    dim: bool,
    italic: bool,
    underlined: bool,
    reverse: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TerminalCell {
    ch: char,
    style: TerminalStyleState,
}

impl Default for TerminalCell {
    fn default() -> Self {
        Self {
            ch: ' ',
            style: TerminalStyleState::default(),
        }
    }
}

/// One rendered terminal cell, frontend-neutral. A frontend paints these
/// itself; the terminal emulator has no rendering-library dependency.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VisibleCell {
    pub ch: char,
    pub style: Style,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TerminalMouseTracking {
    pub button_events: bool,
    pub button_motion: bool,
    pub any_motion: bool,
    pub sgr: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalMouseEvent {
    /// X10 button code: 0 left, 1 middle, 2 right, 64/65 wheel up/down.
    pub button: u8,
    pub column: usize,
    pub row: usize,
    pub pressed: bool,
    pub motion: bool,
    pub button_down: bool,
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

struct TerminalScreen {
    rows: u16,
    cols: u16,
    main: ScreenState,
    alternate: ScreenState,
    alternate_active: bool,
    scrollback: VecDeque<Vec<TerminalCell>>,
    saved_cursor: (usize, usize),
    pen: TerminalStyleState,
    parse_state: ParseState,
    pending_text: Vec<u8>,
    mouse_tracking: TerminalMouseTracking,
}

struct ScreenState {
    cells: Vec<Vec<TerminalCell>>,
    row_occupancy: Vec<usize>,
    cursor_row: usize,
    cursor_col: usize,
    scroll_top: usize,
    scroll_bottom: usize,
    last_non_empty_row: Option<usize>,
}

enum ParseState {
    Ground,
    Escape,
    Csi(String),
    Osc,
    OscEscape,
}

impl Default for ParseState {
    fn default() -> Self {
        Self::Ground
    }
}

#[derive(Default)]
struct TerminalReaderState {
    output: VecDeque<u8>,
    exited: bool,
    shutdown: bool,
    wake_pending: bool,
    reader_error: Option<String>,
}

fn take_output_batch(state: &mut TerminalReaderState, budget: usize) -> Vec<u8> {
    let count = state.output.len().min(budget);
    state.output.drain(..count).collect()
}

fn update_wake_after_drain(state: &mut TerminalReaderState, drained: bool) -> bool {
    if !drained {
        return false;
    }
    state.wake_pending = false;
    if state.output.is_empty() {
        false
    } else {
        state.wake_pending = true;
        true
    }
}

fn queue_output(state: &mut TerminalReaderState, bytes: &[u8], capacity: usize) -> (usize, bool) {
    let count = bytes.len().min(capacity.saturating_sub(state.output.len()));
    state.output.extend(&bytes[..count]);
    let should_wake = count > 0 && !state.wake_pending;
    state.wake_pending |= should_wake;
    (count, should_wake)
}

pub struct TerminalSession {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn Child + Send>,
    screen: TerminalScreen,
    reader_state: Arc<(Mutex<TerminalReaderState>, Condvar)>,
    reader_thread: Option<std::thread::JoinHandle<()>>,
    wake_tx: AppEventSender,
    last_view: TerminalView,
    exited: bool,
    reaped: bool,
    failure: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalLaunchInfo {
    pub title: String,
    pub shell_name: String,
}

impl ScreenState {
    fn new(rows: u16, cols: u16) -> Self {
        Self {
            cells: blank_rows(rows, cols),
            row_occupancy: vec![0; rows as usize],
            cursor_row: 0,
            cursor_col: 0,
            scroll_top: 0,
            scroll_bottom: rows.saturating_sub(1) as usize,
            last_non_empty_row: None,
        }
    }

    fn resize(&mut self, rows: u16, cols: u16) {
        self.cells.resize_with(rows as usize, || {
            vec![TerminalCell::default(); cols as usize]
        });
        for row in &mut self.cells {
            row.resize(cols as usize, TerminalCell::default());
        }
        self.row_occupancy.resize(rows as usize, 0);
        for row in 0..self.cells.len() {
            self.recompute_row_occupancy(row);
        }
        self.cursor_row = self.cursor_row.min(rows.saturating_sub(1) as usize);
        self.cursor_col = self.cursor_col.min(cols.saturating_sub(1) as usize);
        self.scroll_top = self.scroll_top.min(rows.saturating_sub(1) as usize);
        self.scroll_bottom = self
            .scroll_bottom
            .clamp(self.scroll_top, rows.saturating_sub(1) as usize);
        self.recompute_last_non_empty_row();
    }

    fn row_has_content(&self, row: usize) -> bool {
        self.row_occupancy.get(row).copied().unwrap_or(0) > 0
    }

    fn note_row_changed(&mut self, row: usize) {
        if self.row_has_content(row) {
            self.last_non_empty_row =
                Some(self.last_non_empty_row.map_or(row, |last| last.max(row)));
        } else if self.last_non_empty_row == Some(row) {
            self.recompute_last_non_empty_row();
        }
    }

    fn recompute_last_non_empty_row(&mut self) {
        self.last_non_empty_row = self.row_occupancy.iter().rposition(|&count| count > 0);
    }

    fn recompute_row_occupancy(&mut self, row: usize) {
        let count = self
            .cells
            .get(row)
            .map(|cells| cells.iter().filter(|cell| cell.ch != ' ').count())
            .unwrap_or(0);
        if let Some(slot) = self.row_occupancy.get_mut(row) {
            *slot = count;
        }
    }

    fn set_cell(&mut self, row: usize, col: usize, cell: TerminalCell) {
        let Some(current_row) = self.cells.get_mut(row) else {
            return;
        };
        let Some(existing) = current_row.get_mut(col) else {
            return;
        };
        let was_content = existing.ch != ' ';
        let is_content = cell.ch != ' ';
        if was_content != is_content
            && let Some(count) = self.row_occupancy.get_mut(row)
        {
            if is_content {
                *count += 1;
            } else {
                *count = count.saturating_sub(1);
            }
        }
        *existing = cell;
        self.note_row_changed(row);
    }

    #[cfg(test)]
    fn rendered_row(&self, row: usize) -> StyledLine {
        let cells = self
            .cells
            .get(row)
            .map(|row| &row[..trimmed_row_len(row)])
            .unwrap_or(&[]);
        render_terminal_row(cells)
    }
}

impl TerminalScreen {
    fn new(rows: u16, cols: u16) -> Self {
        Self {
            rows,
            cols,
            main: ScreenState::new(rows, cols),
            alternate: ScreenState::new(rows, cols),
            alternate_active: false,
            scrollback: VecDeque::new(),
            saved_cursor: (0, 0),
            pen: TerminalStyleState::default(),
            parse_state: ParseState::Ground,
            pending_text: Vec::new(),
            mouse_tracking: TerminalMouseTracking::default(),
        }
    }

    fn resize(&mut self, rows: u16, cols: u16) {
        self.rows = rows.max(1);
        self.cols = cols.max(1);
        self.main.resize(self.rows, self.cols);
        self.alternate.resize(self.rows, self.cols);
        self.trim_scrollback();
    }

    fn process(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        let mut state = std::mem::take(&mut self.parse_state);
        let mut pending = std::mem::take(&mut self.pending_text);
        let mut responses = Vec::new();
        for &byte in bytes {
            match &mut state {
                ParseState::Ground => match byte {
                    0x1b => {
                        self.flush_text(&mut pending);
                        state = ParseState::Escape;
                    }
                    b'\r' => {
                        self.flush_text(&mut pending);
                        self.current_mut().cursor_col = 0;
                    }
                    b'\n' => {
                        self.flush_text(&mut pending);
                        self.current_mut().cursor_col = 0;
                        self.linefeed();
                    }
                    0x08 => {
                        self.flush_text(&mut pending);
                        self.backspace();
                    }
                    b'\t' => {
                        self.flush_text(&mut pending);
                        self.tab();
                    }
                    0x00..=0x1f | 0x7f => {
                        self.flush_text(&mut pending);
                    }
                    _ => pending.push(byte),
                },
                ParseState::Escape => match byte {
                    b'[' => state = ParseState::Csi(String::new()),
                    b']' => state = ParseState::Osc,
                    b'7' => {
                        self.saved_cursor = {
                            let current = self.current();
                            (current.cursor_row, current.cursor_col)
                        };
                        state = ParseState::Ground;
                    }
                    b'8' => {
                        let (row, col) = self.saved_cursor;
                        let max_row = self.rows.saturating_sub(1) as usize;
                        let max_col = self.cols.saturating_sub(1) as usize;
                        let current = self.current_mut();
                        current.cursor_row = row.min(max_row);
                        current.cursor_col = col.min(max_col);
                        state = ParseState::Ground;
                    }
                    b'c' => {
                        self.reset();
                        state = ParseState::Ground;
                    }
                    _ => state = ParseState::Ground,
                },
                ParseState::Csi(params) => {
                    if (0x40..=0x7e).contains(&byte) {
                        let final_byte = byte as char;
                        let args = std::mem::take(params);
                        if let Some(response) = self.handle_csi(&args, final_byte) {
                            responses.push(response);
                        }
                        state = ParseState::Ground;
                    } else {
                        params.push(byte as char);
                    }
                }
                ParseState::Osc => {
                    if byte == 0x07 {
                        state = ParseState::Ground;
                    } else if byte == 0x1b {
                        state = ParseState::OscEscape;
                    }
                }
                ParseState::OscEscape => {
                    state = ParseState::Ground;
                    if byte != b'\\' {
                        match byte {
                            b'[' => state = ParseState::Csi(String::new()),
                            b']' => state = ParseState::Osc,
                            b'7' => {
                                self.saved_cursor = {
                                    let current = self.current();
                                    (current.cursor_row, current.cursor_col)
                                };
                            }
                            b'8' => {
                                let (row, col) = self.saved_cursor;
                                let max_row = self.rows.saturating_sub(1) as usize;
                                let max_col = self.cols.saturating_sub(1) as usize;
                                let current = self.current_mut();
                                current.cursor_row = row.min(max_row);
                                current.cursor_col = col.min(max_col);
                            }
                            b'c' => self.reset(),
                            _ => {}
                        }
                    }
                }
            }
        }
        if matches!(state, ParseState::Ground) {
            self.flush_complete_text(&mut pending);
        }
        self.parse_state = state;
        self.pending_text = pending;
        responses
    }

    fn flush_complete_text(&mut self, pending: &mut Vec<u8>) {
        if pending.is_empty() {
            return;
        }
        match std::str::from_utf8(pending) {
            Ok(_) => self.flush_text(pending),
            Err(err) if err.error_len().is_none() => {
                let complete = err.valid_up_to();
                if complete > 0 {
                    let suffix = pending.split_off(complete);
                    self.flush_text(pending);
                    *pending = suffix;
                }
            }
            Err(_) => self.flush_text(pending),
        }
    }

    fn visible_end(&self) -> usize {
        let current = self.current();
        current
            .last_non_empty_row
            .unwrap_or(0)
            .max(current.cursor_row)
            + 1
    }

    fn view(&self) -> TerminalView {
        let visible_end = self.visible_end();
        let cursor_row = if self.alternate_active {
            self.current().cursor_row
        } else {
            self.scrollback.len() + self.current().cursor_row
        };
        let line_count = if self.alternate_active {
            visible_end
        } else {
            self.scrollback.len() + visible_end
        }
        .max(1);

        TerminalView {
            cursor_row,
            cursor_col: self.current().cursor_col,
            line_count,
            mouse_tracking: self.mouse_tracking,
        }
    }

    /// Plain text for `count` rows starting at absolute row `start`. Rows are
    /// addressed exactly like rendering does, so scrollback and the live screen
    /// share one coordinate space.
    fn plain_lines(&self, start: usize, count: usize) -> Vec<String> {
        let visible_end = self.visible_end();
        let scrollback_len = if self.alternate_active {
            0
        } else {
            self.scrollback.len()
        };
        let current = self.current();
        let mut lines = Vec::with_capacity(count);
        for offset in 0..count {
            let row_index = start + offset;
            let row = if !self.alternate_active && row_index < scrollback_len {
                Some(self.scrollback[row_index].as_slice())
            } else {
                let visible_row = row_index.saturating_sub(scrollback_len);
                if visible_row < visible_end {
                    current.cells.get(visible_row).map(Vec::as_slice)
                } else {
                    None
                }
            };
            lines.push(row.map(plain_terminal_row).unwrap_or_default());
        }
        lines
    }

    #[cfg(test)]
    fn render_lines(&self, start: usize, count: usize) -> Vec<StyledLine> {
        if count == 0 {
            return Vec::new();
        }

        let visible_end = self.visible_end();
        let end = start.saturating_add(count);
        let mut lines = Vec::new();

        if !self.alternate_active {
            let scrollback_end = end.min(self.scrollback.len());
            for row in self
                .scrollback
                .iter()
                .skip(start.min(self.scrollback.len()))
                .take(scrollback_end.saturating_sub(start))
            {
                lines.push(render_terminal_row(row));
            }
        }

        let visible_start = start.saturating_sub(self.scrollback.len());
        let visible_end_idx = end.saturating_sub(self.scrollback.len()).min(visible_end);
        if visible_start < visible_end_idx {
            let current = self.current();
            for row_idx in visible_start..visible_end_idx {
                lines.push(current.rendered_row(row_idx));
            }
        }

        lines
    }

    fn current(&self) -> &ScreenState {
        if self.alternate_active {
            &self.alternate
        } else {
            &self.main
        }
    }

    fn current_mut(&mut self) -> &mut ScreenState {
        if self.alternate_active {
            &mut self.alternate
        } else {
            &mut self.main
        }
    }

    fn flush_text(&mut self, pending: &mut Vec<u8>) {
        if pending.is_empty() {
            return;
        }
        if pending.is_ascii() {
            for &byte in pending.iter() {
                self.put_char(byte as char);
            }
        } else {
            let text = String::from_utf8_lossy(pending);
            for ch in text.chars() {
                self.put_char(ch);
            }
        }
        pending.clear();
    }

    fn put_char(&mut self, ch: char) {
        if self.current().cursor_col >= self.cols as usize {
            self.current_mut().cursor_col = 0;
            self.linefeed();
        }
        let rows = self.rows as usize;
        let cols = self.cols as usize;
        let pen = self.pen;
        let current = self.current_mut();
        current.cursor_row = current.cursor_row.min(rows.saturating_sub(1));
        current.cursor_col = current.cursor_col.min(cols.saturating_sub(1));
        let row = current.cursor_row;
        current.set_cell(row, current.cursor_col, TerminalCell { ch, style: pen });
        current.cursor_col += 1;
    }

    fn linefeed(&mut self) {
        let (scroll_top, scroll_bottom, cursor_row) = {
            let current = self.current();
            (
                current.scroll_top,
                current.scroll_bottom,
                current.cursor_row,
            )
        };
        if cursor_row >= scroll_bottom {
            self.scroll_up_region(scroll_top, scroll_bottom);
        } else {
            self.current_mut().cursor_row += 1;
        }
    }

    fn backspace(&mut self) {
        self.current_mut().cursor_col = self.current().cursor_col.saturating_sub(1);
    }

    fn tab(&mut self) {
        let next = ((self.current().cursor_col / 8) + 1) * 8;
        self.current_mut().cursor_col = next.min(self.cols.saturating_sub(1) as usize);
    }

    fn scroll_up_region(&mut self, top: usize, bottom: usize) {
        let cols = self.cols as usize;
        if top > bottom {
            return;
        }
        if self.alternate_active {
            let current = self.current_mut();
            if bottom < current.cells.len() {
                current.cells[top..=bottom].rotate_left(1);
                current.cells[bottom] = vec![TerminalCell::default(); cols];
                current.cursor_row = current.cursor_row.clamp(top, bottom);
                current.row_occupancy[top..=bottom].rotate_left(1);
                current.row_occupancy[bottom] = 0;
                current.recompute_last_non_empty_row();
            }
            return;
        }

        if bottom < self.main.cells.len() {
            if top == 0 {
                let row = &self.main.cells[0];
                self.scrollback
                    .push_back(row[..trimmed_row_len(row)].to_vec());
                self.trim_scrollback();
            }
            self.main.cells[top..=bottom].rotate_left(1);
            self.main.cells[bottom] = vec![TerminalCell::default(); cols];
            self.main.cursor_row = self.main.cursor_row.clamp(top, bottom);
            self.main.row_occupancy[top..=bottom].rotate_left(1);
            self.main.row_occupancy[bottom] = 0;
            self.main.recompute_last_non_empty_row();
        }
    }

    fn scroll_down_region(&mut self, top: usize, bottom: usize) {
        let cols = self.cols as usize;
        if top > bottom {
            return;
        }
        let current = self.current_mut();
        if bottom < current.cells.len() {
            current.cells[top..=bottom].rotate_right(1);
            current.cells[top] = vec![TerminalCell::default(); cols];
            current.cursor_row = current.cursor_row.clamp(top, bottom);
            current.row_occupancy[top..=bottom].rotate_right(1);
            current.row_occupancy[top] = 0;
            current.recompute_last_non_empty_row();
        }
    }

    fn trim_scrollback(&mut self) {
        if self.scrollback.len() > TERMINAL_SCROLLBACK {
            let drop_n = self.scrollback.len() - TERMINAL_SCROLLBACK;
            self.scrollback.drain(..drop_n);
        }
    }

    fn reset(&mut self) {
        self.main = ScreenState::new(self.rows, self.cols);
        self.alternate = ScreenState::new(self.rows, self.cols);
        self.alternate_active = false;
        self.scrollback.clear();
        self.saved_cursor = (0, 0);
        self.pen = TerminalStyleState::default();
        self.parse_state = ParseState::Ground;
        self.pending_text.clear();
    }

    fn handle_csi(&mut self, params: &str, final_byte: char) -> Option<Vec<u8>> {
        match final_byte {
            'A' => self.move_cursor_row(-(first_param(params).unwrap_or(1) as isize)),
            'B' => self.move_cursor_row(first_param(params).unwrap_or(1) as isize),
            'C' => self.move_cursor_col(first_param(params).unwrap_or(1) as isize),
            'D' => self.move_cursor_col(-(first_param(params).unwrap_or(1) as isize)),
            'E' => {
                self.move_cursor_row(first_param(params).unwrap_or(1) as isize);
                self.current_mut().cursor_col = 0;
            }
            'F' => {
                self.move_cursor_row(-(first_param(params).unwrap_or(1) as isize));
                self.current_mut().cursor_col = 0;
            }
            'G' => {
                self.current_mut().cursor_col =
                    first_param(params).unwrap_or(1).saturating_sub(1) as usize;
            }
            'H' | 'f' => {
                let (row, col) = two_params(params);
                let current = self.current_mut();
                current.cursor_row = row.saturating_sub(1) as usize;
                current.cursor_col = col.saturating_sub(1) as usize;
            }
            'J' => self.erase_in_display(first_param(params).unwrap_or(0)),
            'K' => self.erase_in_line(first_param(params).unwrap_or(0)),
            'P' => self.delete_chars(first_param(params).unwrap_or(1) as usize),
            '@' => self.insert_blank_chars(first_param(params).unwrap_or(1) as usize),
            'L' => self.insert_lines(first_param(params).unwrap_or(1) as usize),
            'M' => self.delete_lines(first_param(params).unwrap_or(1) as usize),
            'S' => self.scroll_up_n(first_param(params).unwrap_or(1) as usize),
            'T' => self.scroll_down_n(first_param(params).unwrap_or(1) as usize),
            'd' => {
                self.current_mut().cursor_row =
                    first_param(params).unwrap_or(1).saturating_sub(1) as usize;
            }
            'r' => self.set_scroll_region(params),
            'm' => self.apply_sgr(params),
            's' => {
                let current = self.current();
                self.saved_cursor = (current.cursor_row, current.cursor_col);
            }
            'u' => {
                let (row, col) = self.saved_cursor;
                let current = self.current_mut();
                current.cursor_row = row;
                current.cursor_col = col;
            }
            'h' => self.handle_private_mode(params, true),
            'l' => self.handle_private_mode(params, false),
            'n' => {
                if params.trim() == "6" {
                    self.clamp_cursor();
                    let current = self.current();
                    return Some(
                        format!(
                            "\x1b[{};{}R",
                            current.cursor_row + 1,
                            current.cursor_col + 1
                        )
                        .into_bytes(),
                    );
                }
            }
            _ => {}
        }
        self.clamp_cursor();
        None
    }

    fn apply_sgr(&mut self, params: &str) {
        let codes = sgr_codes(params);
        if codes.is_empty() {
            self.pen = TerminalStyleState::default();
            return;
        }

        let mut idx = 0usize;
        while idx < codes.len() {
            match codes[idx] {
                0 => self.pen = TerminalStyleState::default(),
                1 => self.pen.bold = true,
                2 => self.pen.dim = true,
                3 => self.pen.italic = true,
                4 => self.pen.underlined = true,
                7 => self.pen.reverse = true,
                22 => {
                    self.pen.bold = false;
                    self.pen.dim = false;
                }
                23 => self.pen.italic = false,
                24 => self.pen.underlined = false,
                27 => self.pen.reverse = false,
                30..=37 => self.pen.fg = Some(ansi_base_color((codes[idx] - 30) as usize, false)),
                39 => self.pen.fg = None,
                40..=47 => self.pen.bg = Some(ansi_base_color((codes[idx] - 40) as usize, false)),
                49 => self.pen.bg = None,
                90..=97 => self.pen.fg = Some(ansi_base_color((codes[idx] - 90) as usize, true)),
                100..=107 => self.pen.bg = Some(ansi_base_color((codes[idx] - 100) as usize, true)),
                38 | 48 => {
                    let is_fg = codes[idx] == 38;
                    if let Some((color, consumed)) = extended_sgr_color(&codes[idx + 1..]) {
                        if is_fg {
                            self.pen.fg = Some(color);
                        } else {
                            self.pen.bg = Some(color);
                        }
                        idx += consumed;
                    }
                }
                _ => {}
            }
            idx += 1;
        }
    }

    fn handle_private_mode(&mut self, params: &str, enabled: bool) {
        if !params.starts_with('?') {
            return;
        }
        for mode in params.trim_start_matches('?').split(';') {
            match mode {
            "1000" => self.mouse_tracking.button_events = enabled,
            "1002" => self.mouse_tracking.button_motion = enabled,
            "1003" => self.mouse_tracking.any_motion = enabled,
            "1006" => self.mouse_tracking.sgr = enabled,
            "1048" => {
                if enabled {
                    let current = self.current();
                    self.saved_cursor = (current.cursor_row, current.cursor_col);
                } else {
                    let (row, col) = self.saved_cursor;
                    let current = self.current_mut();
                    current.cursor_row = row;
                    current.cursor_col = col;
                }
            }
            "1049" => {
                if enabled {
                    let current = self.current();
                    self.saved_cursor = (current.cursor_row, current.cursor_col);
                    self.alternate_active = true;
                    self.alternate = ScreenState::new(self.rows, self.cols);
                } else {
                    self.alternate_active = false;
                    let (row, col) = self.saved_cursor;
                    self.main.cursor_row = row;
                    self.main.cursor_col = col;
                }
            }
            "1047" => {
                self.alternate_active = enabled;
                if enabled {
                    self.alternate = ScreenState::new(self.rows, self.cols);
                }
            }
            _ => {}
            }
        }
    }

    fn encode_mouse_event(&self, event: TerminalMouseEvent) -> Option<Vec<u8>> {
        let tracking = self.mouse_tracking;
        if !tracking.button_events && !tracking.button_motion && !tracking.any_motion {
            return None;
        }
        if event.motion
            && !tracking.any_motion
            && !(tracking.button_motion && event.button_down)
        {
            return None;
        }
        let mut button = event.button;
        if event.motion {
            button |= 32;
        }
        if event.shift { button |= 4; }
        if event.alt { button |= 8; }
        if event.ctrl { button |= 16; }
        let column = event.column.saturating_add(1);
        let row = event.row.saturating_add(1);
        if tracking.sgr {
            Some(
                format!(
                    "\x1b[<{};{};{}{}",
                    button,
                    column,
                    row,
                    if event.pressed { 'M' } else { 'm' }
                )
                .into_bytes(),
            )
        } else {
            let button = if event.pressed { button } else { 3 | (button & 28) };
            Some(vec![
                0x1b,
                b'[',
                b'M',
                button.saturating_add(32),
                column.saturating_add(32).min(255) as u8,
                row.saturating_add(32).min(255) as u8,
            ])
        }
    }

    fn move_cursor_row(&mut self, delta: isize) {
        let max_row = self.rows.saturating_sub(1) as usize;
        let current = self.current_mut();
        current.cursor_row = offset_clamped(current.cursor_row, delta, max_row);
    }

    fn move_cursor_col(&mut self, delta: isize) {
        let max_col = self.cols.saturating_sub(1) as usize;
        let current = self.current_mut();
        current.cursor_col = offset_clamped(current.cursor_col, delta, max_col);
    }

    fn erase_in_display(&mut self, mode: usize) {
        let rows = self.rows as usize;
        let cols = self.cols as usize;
        let current = self.current_mut();
        match mode {
            1 => {
                for row in 0..=current.cursor_row.min(rows.saturating_sub(1)) {
                    let end = if row == current.cursor_row {
                        current.cursor_col.min(cols.saturating_sub(1))
                    } else {
                        cols.saturating_sub(1)
                    };
                    for col in 0..=end {
                        current.set_cell(row, col, TerminalCell::default());
                    }
                }
            }
            2 => {
                current.cells = blank_rows(rows as u16, cols as u16);
                current.row_occupancy.fill(0);
                current.last_non_empty_row = None;
            }
            _ => {
                for row in current.cursor_row.min(rows.saturating_sub(1))..rows {
                    let start = if row == current.cursor_row {
                        current.cursor_col.min(cols.saturating_sub(1))
                    } else {
                        0
                    };
                    for col in start..cols {
                        current.set_cell(row, col, TerminalCell::default());
                    }
                }
            }
        }
    }

    fn erase_in_line(&mut self, mode: usize) {
        let cols = self.cols as usize;
        let current = self.current_mut();
        if current.cells.is_empty() {
            return;
        }
        let row = current
            .cursor_row
            .min(current.cells.len().saturating_sub(1));
        match mode {
            1 => {
                for col in 0..=current.cursor_col.min(cols.saturating_sub(1)) {
                    current.set_cell(row, col, TerminalCell::default());
                }
            }
            2 => {
                for col in 0..cols {
                    current.set_cell(row, col, TerminalCell::default());
                }
            }
            _ => {
                for col in current.cursor_col.min(cols.saturating_sub(1))..cols {
                    current.set_cell(row, col, TerminalCell::default());
                }
            }
        }
    }

    fn insert_blank_chars(&mut self, count: usize) {
        let cols = self.cols as usize;
        let current = self.current_mut();
        let row = current
            .cursor_row
            .min(current.cells.len().saturating_sub(1));
        let col = current.cursor_col.min(cols.saturating_sub(1));
        let count = count.min(cols.saturating_sub(col));
        if count == 0 {
            return;
        }
        let row_cells = &mut current.cells[row];
        row_cells.copy_within(col..cols - count, col + count);
        row_cells[col..col + count].fill(TerminalCell::default());
        current.recompute_row_occupancy(row);
        current.note_row_changed(row);
    }

    fn delete_chars(&mut self, count: usize) {
        let cols = self.cols as usize;
        let current = self.current_mut();
        let row = current
            .cursor_row
            .min(current.cells.len().saturating_sub(1));
        let col = current.cursor_col.min(cols.saturating_sub(1));
        let count = count.min(cols.saturating_sub(col));
        if count == 0 {
            return;
        }
        let row_cells = &mut current.cells[row];
        row_cells.copy_within(col + count..cols, col);
        row_cells[cols - count..cols].fill(TerminalCell::default());
        current.recompute_row_occupancy(row);
        current.note_row_changed(row);
    }

    fn insert_lines(&mut self, count: usize) {
        let cols = self.cols as usize;
        let (row, scroll_bottom) = {
            let current = self.current();
            (current.cursor_row, current.scroll_bottom)
        };
        if row > scroll_bottom {
            return;
        }
        let count = count.min(scroll_bottom.saturating_sub(row) + 1);
        let current = self.current_mut();
        if count == 0 {
            return;
        }
        current.cells[row..=scroll_bottom].rotate_right(count);
        for idx in row..row + count {
            current.cells[idx] = vec![TerminalCell::default(); cols];
        }
        current.row_occupancy[row..=scroll_bottom].rotate_right(count);
        for idx in row..row + count {
            current.row_occupancy[idx] = 0;
        }
        current.recompute_last_non_empty_row();
    }

    fn delete_lines(&mut self, count: usize) {
        let cols = self.cols as usize;
        let (row, scroll_bottom) = {
            let current = self.current();
            (current.cursor_row, current.scroll_bottom)
        };
        if row > scroll_bottom {
            return;
        }
        let count = count.min(scroll_bottom.saturating_sub(row) + 1);
        let current = self.current_mut();
        if count == 0 {
            return;
        }
        current.cells[row..=scroll_bottom].rotate_left(count);
        for idx in (scroll_bottom + 1).saturating_sub(count)..=scroll_bottom {
            current.cells[idx] = vec![TerminalCell::default(); cols];
        }
        current.row_occupancy[row..=scroll_bottom].rotate_left(count);
        for idx in (scroll_bottom + 1).saturating_sub(count)..=scroll_bottom {
            current.row_occupancy[idx] = 0;
        }
        current.recompute_last_non_empty_row();
    }

    fn set_scroll_region(&mut self, params: &str) {
        let rows = self.rows.saturating_sub(1) as usize;
        let (mut top, mut bottom) = two_params(params);
        top = top.saturating_sub(1);
        bottom = bottom.saturating_sub(1).min(rows);
        if top >= bottom {
            top = 0;
            bottom = rows;
        }
        let current = self.current_mut();
        current.scroll_top = top.min(rows);
        current.scroll_bottom = bottom;
        current.cursor_row = current.scroll_top;
        current.cursor_col = 0;
    }

    fn scroll_up_n(&mut self, count: usize) {
        let (top, bottom) = {
            let current = self.current();
            (current.scroll_top, current.scroll_bottom)
        };
        for _ in 0..count.max(1) {
            self.scroll_up_region(top, bottom);
        }
    }

    fn scroll_down_n(&mut self, count: usize) {
        let (top, bottom) = {
            let current = self.current();
            (current.scroll_top, current.scroll_bottom)
        };
        for _ in 0..count.max(1) {
            self.scroll_down_region(top, bottom);
        }
    }

    fn clamp_cursor(&mut self) {
        let rows = self.rows.saturating_sub(1) as usize;
        let cols = self.cols.saturating_sub(1) as usize;
        let current = self.current_mut();
        current.cursor_row = current.cursor_row.min(rows);
        current.cursor_col = current.cursor_col.min(cols);
    }
}

impl TerminalSession {
    pub fn spawn(
        command: TerminalCommand,
        cwd: &Path,
        rows: u16,
        cols: u16,
        wake_tx: AppEventSender,
    ) -> Result<Self> {
        let rows = if rows == 0 {
            DEFAULT_TERMINAL_ROWS
        } else {
            rows
        };
        let cols = if cols == 0 {
            DEFAULT_TERMINAL_COLS
        } else {
            cols
        };

        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .context("failed to allocate terminal pty")?;

        let mut builder = terminal_command_builder(command);
        builder.cwd(cwd.as_os_str());

        let child = pair
            .slave
            .spawn_command(builder)
            .context("failed to spawn terminal shell")?;
        let writer = pair
            .master
            .take_writer()
            .context("failed to open terminal writer")?;
        let mut reader = pair
            .master
            .try_clone_reader()
            .context("failed to open terminal reader")?;
        let reader_state = Arc::new((
            Mutex::new(TerminalReaderState {
                output: VecDeque::with_capacity(8192),
                exited: false,
                shutdown: false,
                wake_pending: false,
                reader_error: None,
            }),
            Condvar::new(),
        ));
        let shared_state = Arc::clone(&reader_state);
        let reader_wake_tx = wake_tx.clone();
        let reader_thread = std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => {
                        let (lock, _) = &*shared_state;
                        if let Ok(mut state) = lock.lock() {
                            state.exited = true;
                            if !state.wake_pending {
                                state.wake_pending = true;
                                let _ = reader_wake_tx.send(AppEvent::TerminalWake);
                            }
                        }
                        break;
                    }
                    Ok(n) => {
                        let (lock, space_available) = &*shared_state;
                        let mut offset = 0;
                        while offset < n {
                            let Ok(state) = lock.lock() else { return };
                            let Ok(mut state) = space_available.wait_while(state, |state| {
                                state.output.len() >= TERMINAL_OUTPUT_QUEUE_CAPACITY
                                    && !state.shutdown
                            }) else {
                                return;
                            };
                            if state.shutdown {
                                return;
                            }
                            let (count, should_wake) = queue_output(
                                &mut state,
                                &buf[offset..n],
                                TERMINAL_OUTPUT_QUEUE_CAPACITY,
                            );
                            offset += count;
                            if should_wake {
                                let _ = reader_wake_tx.send(AppEvent::TerminalWake);
                            }
                        }
                    }
                    Err(err) => {
                        let (lock, _) = &*shared_state;
                        if let Ok(mut state) = lock.lock() {
                            state.exited = true;
                            state.reader_error = Some(format!("reader failed: {err}"));
                            if !state.wake_pending {
                                state.wake_pending = true;
                                let _ = reader_wake_tx.send(AppEvent::TerminalWake);
                            }
                        }
                        break;
                    }
                }
            }
        });

        let screen = TerminalScreen::new(rows, cols);
        let last_view = screen.view();
        Ok(Self {
            master: pair.master,
            writer,
            child,
            screen,
            reader_state,
            reader_thread: Some(reader_thread),
            wake_tx,
            last_view,
            exited: false,
            reaped: false,
            failure: None,
        })
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        let rows = rows.max(1);
        let cols = cols.max(1);
        if self.screen.rows == rows && self.screen.cols == cols {
            return;
        }
        let _ = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
        self.screen.resize(rows, cols);
        self.last_view = self.screen.view();
    }

    pub fn grid_size(&self) -> (usize, usize) {
        (self.screen.rows as usize, self.screen.cols as usize)
    }

    pub fn send_key(&mut self, key: KeyPress) -> Result<()> {
        let bytes = encode_key(key);
        if bytes.is_empty() {
            return Ok(());
        }
        self.writer
            .write_all(&bytes)
            .context("failed to write to terminal")?;
        Ok(())
    }

    pub fn send_mouse_event(&mut self, event: TerminalMouseEvent) -> Result<()> {
        let Some(bytes) = self.screen.encode_mouse_event(event) else {
            return Ok(());
        };
        self.writer
            .write_all(&bytes)
            .context("failed to forward mouse event to terminal")?;
        Ok(())
    }

    pub fn send_paste(&mut self, text: &str) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        self.writer
            .write_all(text.as_bytes())
            .context("failed to paste into terminal")?;
        Ok(())
    }

    pub fn pending_output_len(&self) -> usize {
        let (lock, _) = &*self.reader_state;
        lock.lock().map(|state| state.output.len()).unwrap_or(0)
    }

    pub fn poll(&mut self, byte_budget: usize) -> bool {
        let mut changed = false;
        let mut output = Vec::new();
        let mut rearm_wake = false;
        let (lock, space_available) = &*self.reader_state;
        if let Ok(mut state) = lock.lock() {
            if !state.output.is_empty() && byte_budget > 0 {
                output = take_output_batch(&mut state, byte_budget);
                changed = true;
                space_available.notify_one();
                // The notification which led to this poll has been consumed.
                rearm_wake = update_wake_after_drain(&mut state, true);
            }
            if state.output.is_empty() {
                state.wake_pending = false;
            }
            if let Some(error) = state.reader_error.take() {
                self.failure.get_or_insert(error);
                changed = true;
            }
            if state.exited && !self.exited {
                self.exited = true;
                changed = true;
            }
        }
        if rearm_wake {
            let _ = self.wake_tx.send(AppEvent::TerminalWake);
        }
        let mut responses = Vec::new();
        if !output.is_empty() {
            responses = self.screen.process(&output);
        }
        let mut wrote_response = false;
        for response in responses {
            match self.writer.write_all(&response) {
                Ok(()) => wrote_response = true,
                Err(err) => {
                    self.failure
                        .get_or_insert_with(|| format!("response write failed: {err}"));
                    changed = true;
                    break;
                }
            }
        }
        if wrote_response {
            if let Err(err) = self.writer.flush() {
                self.failure
                    .get_or_insert_with(|| format!("response flush failed: {err}"));
                changed = true;
            }
        }
        if self.reap_child() {
            changed = true;
        }
        if changed {
            self.last_view = self.screen.view();
        }
        changed
    }

    pub fn view(&self) -> &TerminalView {
        &self.last_view
    }

    /// Plain text of the requested rows, used by scrollback copy-out.
    pub fn text_lines(&self, start: usize, count: usize) -> Vec<String> {
        self.screen.plain_lines(start, count)
    }

    /// Returns the requested viewport as a `height`-by-`width` grid, row
    /// major; `None` marks a cell a frontend need not redraw (blank with no
    /// styling).
    pub fn visible_cells(
        &self,
        width: usize,
        height: usize,
        start: usize,
        left: usize,
    ) -> Vec<Vec<Option<VisibleCell>>> {
        self.screen.visible_cells(width, height, start, left)
    }

    pub fn exited(&self) -> bool {
        self.exited
    }

    pub fn failure(&self) -> Option<&str> {
        self.failure.as_deref()
    }

    fn reap_child(&mut self) -> bool {
        if self.reaped {
            return false;
        }
        match self.child.try_wait() {
            Ok(Some(_)) => {
                self.exited = true;
                self.reaped = true;
                true
            }
            Ok(None) => false,
            Err(err) => {
                if self.failure.is_none() {
                    self.failure = Some(format!("child reap failed: {err}"));
                    true
                } else {
                    false
                }
            }
        }
    }

    /// Stop the child and join its reader. Safe to call before `Drop`.
    pub fn shutdown(&mut self) {
        {
            let (lock, space_available) = &*self.reader_state;
            if let Ok(mut state) = lock.lock() {
                state.shutdown = true;
                space_available.notify_all();
            }
        }
        if !self.reaped {
            let _ = self.child.kill();
            let _ = self.child.wait();
            self.reaped = true;
            self.exited = true;
        }
        if let Some(reader) = self.reader_thread.take() {
            let _ = reader.join();
        }
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl TerminalScreen {
    fn visible_cells(
        &self,
        width: usize,
        height: usize,
        start: usize,
        left: usize,
    ) -> Vec<Vec<Option<VisibleCell>>> {
        if width == 0 || height == 0 {
            return Vec::new();
        }
        let visible_end = self.visible_end();
        let scrollback_len = if self.alternate_active {
            0
        } else {
            self.scrollback.len()
        };
        let current = self.current();
        (0..height)
            .map(|y_off| {
                let row_index = start + y_off;
                let terminal_row = if !self.alternate_active && row_index < scrollback_len {
                    Some(self.scrollback[row_index].as_slice())
                } else {
                    let visible_row = row_index.saturating_sub(scrollback_len);
                    if visible_row < visible_end {
                        current.cells.get(visible_row).map(|row| {
                            let end = trimmed_row_len(row);
                            &row[..end]
                        })
                    } else {
                        None
                    }
                };
                let Some(row) = terminal_row else {
                    return vec![None; width];
                };
                (0..width)
                    .map(|x_off| {
                        let col = left + x_off;
                        let cell = row.get(col).copied()?;
                        if cell.ch == ' ' && cell.style == TerminalStyleState::default() {
                            return None;
                        }
                        Some(VisibleCell {
                            ch: cell.ch,
                            style: cell_style(cell.style),
                        })
                    })
                    .collect()
            })
            .collect()
    }
}

pub fn terminal_launch_info(command: &TerminalCommand) -> TerminalLaunchInfo {
    let shell_name = match command {
        TerminalCommand::DefaultShell => preferred_shell_name(),
        TerminalCommand::Program { program, .. } => PathBuf::from(program)
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or(program.as_str())
            .to_string(),
    };
    TerminalLaunchInfo {
        title: format!("*terminal:{shell_name}*"),
        shell_name,
    }
}

fn terminal_command_builder(command: TerminalCommand) -> CommandBuilder {
    match command {
        TerminalCommand::DefaultShell => default_shell_builder(),
        TerminalCommand::Program { program, args } => {
            let mut builder = CommandBuilder::new(program);
            builder.args(args);
            builder
        }
    }
}

fn default_shell_builder() -> CommandBuilder {
    #[cfg(target_os = "linux")]
    {
        if linux_prefers_nushell() {
            return CommandBuilder::new("nu");
        }
    }
    CommandBuilder::new_default_prog()
}

fn preferred_shell_name() -> String {
    #[cfg(target_os = "linux")]
    {
        if linux_prefers_nushell() {
            return "nu".to_string();
        }
    }
    std::env::var("SHELL")
        .ok()
        .map(PathBuf::from)
        .and_then(|path| {
            path.file_name()
                .and_then(|value| value.to_str())
                .map(str::to_string)
        })
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "shell".to_string())
}

#[cfg(target_os = "linux")]
fn linux_prefers_nushell() -> bool {
    ProcessCommand::new("nu")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

pub fn terminal_exited_state(buffer: &mut crate::editor::Buffer, exited: bool) {
    if let crate::editor::MajorMode::Terminal(state) = &mut buffer.major_mode {
        state.exited = exited;
        state.last_update = Some(Instant::now());
    }
}

pub fn encode_key(key: KeyPress) -> Vec<u8> {
    if !matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
        return Vec::new();
    }

    let mut out = Vec::new();
    if key.modifiers.contains(KeyModifiers::ALT)
        && !matches!(key.code, Key::Esc)
        && !key.modifiers.contains(KeyModifiers::CONTROL)
    {
        out.push(0x1b);
    }

    match key.code {
        Key::Backspace => out.push(0x7f),
        Key::Enter => out.push(b'\r'),
        Key::Left if key.modifiers.contains(KeyModifiers::CONTROL) => {
            encode_ctrl_arrow(&mut out, b'D', key.modifiers)
        }
        Key::Right if key.modifiers.contains(KeyModifiers::CONTROL) => {
            encode_ctrl_arrow(&mut out, b'C', key.modifiers)
        }
        Key::Left => out.extend_from_slice(b"\x1b[D"),
        Key::Right => out.extend_from_slice(b"\x1b[C"),
        Key::Up => out.extend_from_slice(b"\x1b[A"),
        Key::Down => out.extend_from_slice(b"\x1b[B"),
        Key::Home => out.extend_from_slice(b"\x1b[H"),
        Key::End => out.extend_from_slice(b"\x1b[F"),
        Key::PageUp => out.extend_from_slice(b"\x1b[5~"),
        Key::PageDown => out.extend_from_slice(b"\x1b[6~"),
        Key::Tab => out.push(b'\t'),
        Key::BackTab => out.extend_from_slice(b"\x1b[Z"),
        Key::Delete => out.extend_from_slice(b"\x1b[3~"),
        Key::Insert => out.extend_from_slice(b"\x1b[2~"),
        Key::Esc => out.push(0x1b),
        Key::Char(ch) => {
            if key.modifiers.contains(KeyModifiers::CONTROL) {
                if let Some(control) = control_char(ch) {
                    out.push(control);
                }
            } else {
                let mut buf = [0u8; 4];
                out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
            }
        }
        _ => {}
    }
    out
}

fn encode_ctrl_arrow(out: &mut Vec<u8>, direction: u8, modifiers: KeyModifiers) {
    let mut modifier = 5;
    if modifiers.contains(KeyModifiers::SHIFT) {
        modifier += 1;
    }
    if modifiers.contains(KeyModifiers::ALT) {
        modifier += 2;
    }
    out.extend_from_slice(format!("\x1b[1;{modifier}{}", direction as char).as_bytes());
}

fn control_char(ch: char) -> Option<u8> {
    let lower = ch.to_ascii_lowercase();
    match lower {
        '@' | ' ' => Some(0x00),
        'a'..='z' => Some((lower as u8) - b'a' + 1),
        '[' => Some(0x1b),
        '\\' => Some(0x1c),
        ']' => Some(0x1d),
        '^' => Some(0x1e),
        '_' => Some(0x1f),
        '6' => Some(0x1e),
        '7' | '?' => Some(0x7f),
        _ => None,
    }
}

fn blank_rows(rows: u16, cols: u16) -> Vec<Vec<TerminalCell>> {
    (0..rows)
        .map(|_| vec![TerminalCell::default(); cols as usize])
        .collect()
}

fn trimmed_row_len(row: &[TerminalCell]) -> usize {
    row.iter()
        .rposition(|cell| cell.ch != ' ')
        .map(|idx| idx + 1)
        .unwrap_or(0)
}

fn plain_terminal_row(row: &[TerminalCell]) -> String {
    row[..trimmed_row_len(row)]
        .iter()
        .map(|cell| cell.ch)
        .collect()
}

#[cfg(test)]
fn render_terminal_row(row: &[TerminalCell]) -> StyledLine {
    if row.is_empty() {
        return StyledLine::default();
    }
    let mut spans = Vec::new();
    let mut current_style = row[0].style;
    let mut buf = String::new();
    for cell in row {
        if cell.style != current_style {
            spans.push(StyledSpan::styled(
                std::mem::take(&mut buf),
                cell_style(current_style),
            ));
            current_style = cell.style;
        }
        buf.push(cell.ch);
    }
    if !buf.is_empty() {
        spans.push(StyledSpan::styled(buf, cell_style(current_style)));
    }
    StyledLine { spans }
}

fn cell_style(style: TerminalStyleState) -> Style {
    let (fg, bg) = if style.reverse {
        (style.bg, style.fg)
    } else {
        (style.fg, style.bg)
    };
    let mut out = Style::default();
    if let Some(fg) = fg {
        out = out.fg(fg);
    }
    if let Some(bg) = bg {
        out = out.bg(bg);
    }
    out.bold = style.bold;
    out.dim = style.dim;
    out.italic = style.italic;
    out.underline = style.underlined;
    out
}

fn ansi_base_color(index: usize, bright: bool) -> Color {
    match (index, bright) {
        (0, false) => Color::Black,
        (1, false) => Color::Red,
        (2, false) => Color::Green,
        (3, false) => Color::Yellow,
        (4, false) => Color::Blue,
        (5, false) => Color::Magenta,
        (6, false) => Color::Cyan,
        (7, false) => Color::Gray,
        (0, true) => Color::DarkGray,
        (1, true) => Color::LightRed,
        (2, true) => Color::LightGreen,
        (3, true) => Color::LightYellow,
        (4, true) => Color::LightBlue,
        (5, true) => Color::LightMagenta,
        (6, true) => Color::LightCyan,
        _ => Color::White,
    }
}

fn extended_sgr_color(codes: &[u16]) -> Option<(Color, usize)> {
    match codes {
        [5, color, ..] => Some((Color::Indexed((*color).min(u8::MAX as u16) as u8), 2)),
        [2, r, g, b, ..] => Some((
            Color::Rgb(
                (*r).min(u8::MAX as u16) as u8,
                (*g).min(u8::MAX as u16) as u8,
                (*b).min(u8::MAX as u16) as u8,
            ),
            4,
        )),
        _ => None,
    }
}

fn sgr_codes(params: &str) -> Vec<u16> {
    if params.is_empty() {
        return vec![0];
    }
    params
        .split(';')
        .map(|value| {
            if value.is_empty() {
                0
            } else {
                value.parse::<u16>().unwrap_or(0)
            }
        })
        .collect()
}

fn first_param(params: &str) -> Option<usize> {
    params
        .trim_start_matches('?')
        .split(';')
        .next()
        .filter(|value| !value.is_empty())
        .and_then(|value| value.parse().ok())
}

fn two_params(params: &str) -> (usize, usize) {
    let mut parts = params
        .trim_start_matches('?')
        .split(';')
        .filter_map(|value| value.parse::<usize>().ok());
    (parts.next().unwrap_or(1), parts.next().unwrap_or(1))
}

fn offset_clamped(value: usize, delta: isize, max: usize) -> usize {
    if delta.is_negative() {
        value.saturating_sub(delta.unsigned_abs()).min(max)
    } else {
        value.saturating_add(delta as usize).min(max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::Buffer;
    use std::fs;
    use std::hint::black_box;
    use std::thread;
    use std::time::{Duration, Instant};

    #[derive(Clone, Copy)]
    enum BenchmarkWorkload {
        Plain,
        AnsiHeavy,
        ScrollHeavy,
        AlternateScreen,
    }

    #[test]
    fn ctrl_c_encodes_sigint() {
        let bytes = encode_key(KeyPress::new(Key::Char('c'), KeyModifiers::CONTROL));
        assert_eq!(bytes, vec![0x03]);
    }

    #[test]
    fn terminal_mouse_modes_and_sgr_events_are_forwarded_in_standard_encoding() {
        let mut screen = TerminalScreen::new(24, 80);
        screen.process(b"\x1b[?1000;1006h");
        assert!(screen.mouse_tracking.button_events);
        assert!(screen.mouse_tracking.sgr);
        let event = TerminalMouseEvent {
            button: 0,
            column: 2,
            row: 1,
            pressed: true,
            motion: false,
            button_down: true,
            shift: true,
            alt: true,
            ctrl: true,
        };
        assert_eq!(screen.encode_mouse_event(event), Some(b"\x1b[<28;3;2M".to_vec()));
        assert_eq!(
            screen.encode_mouse_event(TerminalMouseEvent { pressed: false, ..event }),
            Some(b"\x1b[<28;3;2m".to_vec())
        );

        screen.process(b"\x1b[?1000;1006l");
        assert_eq!(screen.encode_mouse_event(event), None);
    }

    #[test]
    fn button_motion_requires_a_pressed_button_unless_any_motion_is_enabled() {
        let mut screen = TerminalScreen::new(24, 80);
        screen.process(b"\x1b[?1002h");
        let motion = TerminalMouseEvent {
            button: 0,
            column: 0,
            row: 0,
            pressed: true,
            motion: true,
            button_down: false,
            shift: false,
            alt: false,
            ctrl: false,
        };
        assert_eq!(screen.encode_mouse_event(motion), None);
        assert!(screen
            .encode_mouse_event(TerminalMouseEvent { button_down: true, ..motion })
            .is_some());
        screen.process(b"\x1b[?1003h");
        assert!(screen.encode_mouse_event(motion).is_some());
    }

    #[test]
    fn alt_char_encodes_escape_prefix() {
        let bytes = encode_key(KeyPress::new(Key::Char('x'), KeyModifiers::ALT));
        assert_eq!(bytes, b"\x1bx".to_vec());
    }

    #[test]
    fn ctrl_horizontal_arrows_encode_word_movement() {
        let left = encode_key(KeyPress::new(Key::Left, KeyModifiers::CONTROL));
        let right = encode_key(KeyPress::new(Key::Right, KeyModifiers::CONTROL));

        assert_eq!(left, b"\x1b[1;5D".to_vec());
        assert_eq!(right, b"\x1b[1;5C".to_vec());
    }

    #[test]
    fn ctrl_horizontal_arrows_preserve_shift_and_alt_modifiers() {
        let ctrl_shift = encode_key(KeyPress::new(
            Key::Left,
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        ));
        let ctrl_alt = encode_key(KeyPress::new(
            Key::Right,
            KeyModifiers::CONTROL | KeyModifiers::ALT,
        ));
        let ctrl_alt_shift = encode_key(KeyPress::new(
            Key::Left,
            KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SHIFT,
        ));

        assert_eq!(ctrl_shift, b"\x1b[1;6D".to_vec());
        assert_eq!(ctrl_alt, b"\x1b[1;7C".to_vec());
        assert_eq!(ctrl_alt_shift, b"\x1b[1;8D".to_vec());
    }

    #[test]
    fn horizontal_arrow_encoding_preserves_existing_non_control_behavior() {
        let plain = encode_key(KeyPress::new(Key::Left, KeyModifiers::NONE));
        let shifted = encode_key(KeyPress::new(Key::Right, KeyModifiers::SHIFT));
        let alt = encode_key(KeyPress::new(Key::Left, KeyModifiers::ALT));

        assert_eq!(plain, b"\x1b[D".to_vec());
        assert_eq!(shifted, b"\x1b[C".to_vec());
        assert_eq!(alt, b"\x1b\x1b[D".to_vec());
    }

    #[test]
    fn enhanced_keyboard_event_kinds_forward_press_and_repeat_only() {
        let press =
            KeyPress::new_with_kind(Key::Right, KeyModifiers::CONTROL, KeyEventKind::Press);
        let repeat =
            KeyPress::new_with_kind(Key::Right, KeyModifiers::CONTROL, KeyEventKind::Repeat);
        let release =
            KeyPress::new_with_kind(Key::Right, KeyModifiers::CONTROL, KeyEventKind::Release);

        assert_eq!(encode_key(press), b"\x1b[1;5C".to_vec());
        assert_eq!(encode_key(repeat), b"\x1b[1;5C".to_vec());
        assert!(encode_key(release).is_empty());
    }

    #[test]
    fn terminal_screen_handles_carriage_return() {
        let mut screen = TerminalScreen::new(4, 8);
        screen.process(b"hello\rxy");
        let view = screen.view();
        let lines = screen.render_lines(0, 1);
        assert_eq!(lines[0].spans[0].text.as_str(), "xyllo");
        assert_eq!((view.cursor_row, view.cursor_col), (0, 2));
    }

    #[test]
    fn terminal_screen_switches_alternate_buffer() {
        let mut screen = TerminalScreen::new(4, 8);
        screen.process(b"main\x1b[?1049halt\x1b[?1049l");
        let lines = screen.render_lines(0, 1);
        assert_eq!(lines[0].spans[0].text.as_str(), "main");
    }

    #[test]
    fn plain_lines_expose_scrollback_and_live_rows_in_one_coordinate_space() {
        let mut screen = TerminalScreen::new(2, 8);
        screen.process(b"one\r\ntwo\r\nthree\r\nfour");

        // Two rows scrolled off into scrollback, two rows still on screen.
        assert_eq!(screen.scrollback.len(), 2);
        let lines = screen.plain_lines(0, 4);
        assert_eq!(lines, vec!["one", "two", "three", "four"]);
    }

    #[test]
    fn plain_lines_trim_trailing_blanks_and_pad_past_the_end() {
        let mut screen = TerminalScreen::new(3, 8);
        screen.process(b"hi");

        let lines = screen.plain_lines(0, 3);
        assert_eq!(lines[0], "hi");
        assert_eq!(lines[1], "");
        assert_eq!(lines[2], "");
    }

    #[test]
    fn plain_lines_read_the_alternate_screen_without_scrollback() {
        let mut screen = TerminalScreen::new(2, 8);
        screen.process(b"one\r\ntwo\r\nthree\x1b[?1049halt");

        let lines = screen.plain_lines(0, 1);
        assert_eq!(lines, vec!["alt"]);
    }

    #[test]
    fn osc_sequences_terminated_by_st_do_not_render_backslashes() {
        let mut screen = TerminalScreen::new(4, 12);
        screen.process(b"\x1b]0;title\x1b\\prompt");
        let lines = screen.render_lines(0, 1);
        assert_eq!(lines[0].spans[0].text.as_str(), "prompt");
    }

    #[test]
    fn terminal_parser_preserves_escape_sequences_across_chunks() {
        let cases: &[&[&[u8]]] = &[
            &[b"\x1b", b"7abc\x1b", b"8Z"],
            &[b"\x1b[", b"2;3", b"H", b"X"],
            &[b"\x1b]0;ti", b"tle\x1b", b"\\", b"prompt"],
            &[b"\x1b]0;ti", b"tle", b"\x07", b"prompt"],
        ];
        let expected = ["Zbc", "  X", "prompt", "prompt"];

        for (chunks, expected) in cases.iter().zip(expected) {
            let mut screen = TerminalScreen::new(4, 16);
            for chunk in *chunks {
                screen.process(chunk);
            }
            let lines = screen.render_lines(0, 2);
            let rendered = lines
                .iter()
                .map(|line| {
                    line.spans
                        .iter()
                        .map(|span| span.text.as_str())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n");
            assert!(rendered.contains(expected), "rendered {rendered:?}");
        }
    }

    #[test]
    fn terminal_parser_preserves_multibyte_utf8_across_every_boundary() {
        for text in ["¢", "€", "😀"] {
            for split in 1..text.len() {
                let mut screen = TerminalScreen::new(2, 8);
                screen.process(&text.as_bytes()[..split]);
                screen.process(&text.as_bytes()[split..]);
                let lines = screen.render_lines(0, 1);
                assert_eq!(lines[0].spans[0].text.as_str(), text, "split {split}");
            }
        }
    }

    #[test]
    fn terminal_output_batches_are_bounded_without_data_loss() {
        let mut state = TerminalReaderState {
            output: (0..10).collect(),
            exited: false,
            shutdown: false,
            wake_pending: true,
            reader_error: None,
        };
        assert_eq!(take_output_batch(&mut state, 4), vec![0, 1, 2, 3]);
        assert_eq!(state.output.len(), 6);
        assert_eq!(take_output_batch(&mut state, 4), vec![4, 5, 6, 7]);
        assert_eq!(take_output_batch(&mut state, 4), vec![8, 9]);
        assert!(state.output.is_empty());
    }

    #[test]
    fn terminal_output_queue_is_bounded_and_wakes_are_coalesced() {
        let mut state = TerminalReaderState::default();
        assert_eq!(queue_output(&mut state, b"abcd", 6), (4, true));
        assert_eq!(queue_output(&mut state, b"efgh", 6), (2, false));
        assert_eq!(state.output.iter().copied().collect::<Vec<_>>(), b"abcdef");
        assert!(state.wake_pending);

        assert_eq!(take_output_batch(&mut state, 6), b"abcdef");
        state.wake_pending = false;
        assert_eq!(queue_output(&mut state, b"gh", 6), (2, true));
    }

    #[test]
    fn partial_terminal_drain_rearms_exactly_one_wake() {
        let mut state = TerminalReaderState::default();
        assert_eq!(queue_output(&mut state, b"abcdef", 8), (6, true));
        assert_eq!(take_output_batch(&mut state, 2), b"ab");
        assert!(update_wake_after_drain(&mut state, true));
        assert!(state.wake_pending);
        assert!(!update_wake_after_drain(&mut state, false));

        assert_eq!(take_output_batch(&mut state, 8), b"cdef");
        assert!(!update_wake_after_drain(&mut state, true));
        assert!(!state.wake_pending);
    }

    #[test]
    fn csi_6n_returns_cursor_position_report() {
        let mut screen = TerminalScreen::new(4, 12);
        screen.process(b"abc");
        let responses = screen.process(b"\x1b[6n");
        assert_eq!(responses, vec![b"\x1b[1;4R".to_vec()]);
    }

    #[test]
    fn erase_display_two_preserves_cursor_position() {
        let mut screen = TerminalScreen::new(4, 12);
        screen.process(b"abc");
        screen.process(b"\x1b[2J");
        let view = screen.view();
        assert_eq!((view.cursor_row, view.cursor_col), (0, 3));
    }

    #[test]
    fn sgr_colors_are_retained_in_rendered_lines() {
        let mut screen = TerminalScreen::new(4, 12);
        screen.process(b"\x1b[31mred\x1b[0m plain");
        let lines = screen.render_lines(0, 1);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].spans[0].text.as_str(), "red");
        assert_eq!(lines[0].spans[0].style.fg, Some(Color::Red));
    }

    #[test]
    fn terminal_screen_renders_only_requested_viewport_rows() {
        let mut screen = TerminalScreen::new(4, 12);
        screen.process(b"one\ntwo\nthree");
        let lines = screen.render_lines(1, 2);

        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].spans[0].text.as_str(), "two");
        assert_eq!(lines[1].spans[0].text.as_str(), "three");
    }

    #[test]
    fn terminal_screen_newline_resets_column() {
        let mut screen = TerminalScreen::new(4, 12);
        screen.process(b"one\ntwo");

        let view = screen.view();
        let lines = screen.render_lines(0, 2);
        assert_eq!((view.cursor_row, view.cursor_col), (1, 3));
        assert_eq!(lines[0].spans[0].text.as_str(), "one");
        assert_eq!(lines[1].spans[0].text.as_str(), "two");
    }

    #[test]
    fn terminal_screen_scroll_region_limits_bottom_scroll() {
        let mut screen = TerminalScreen::new(5, 12);
        screen.process(b"top1\ntop2\ntop3\ntop4\ntop5");
        screen.process(b"\x1b[2;5r");
        screen.process(b"\x1b[5;1H");
        screen.process(b"\n");

        let lines = screen.render_lines(0, 5);
        assert_eq!(lines[0].spans[0].text.as_str(), "top1");
        assert_eq!(lines[1].spans[0].text.as_str(), "top3");
        assert_eq!(lines[2].spans[0].text.as_str(), "top4");
        assert_eq!(lines[3].spans[0].text.as_str(), "top5");
    }

    #[test]
    fn terminal_screen_private_1048_restores_cursor() {
        let mut screen = TerminalScreen::new(4, 12);
        screen.process(b"\x1b[?1048h");
        screen.process(b"\x1b[3;4H");
        screen.process(b"\x1b[?1048l");

        let view = screen.view();
        assert_eq!((view.cursor_row, view.cursor_col), (0, 0));
    }

    #[test]
    fn terminal_exited_state_updates_mode_metadata() {
        let mut buffer = Buffer::terminal(7, "*terminal:test*".to_string());
        terminal_exited_state(&mut buffer, true);
        match buffer.major_mode {
            crate::editor::MajorMode::Terminal(state) => assert!(state.exited),
            _ => panic!("expected terminal mode"),
        }
    }

    #[test]
    fn terminal_session_reaps_exited_child() {
        let tmp = std::env::temp_dir();
        #[cfg(windows)]
        let command = TerminalCommand::Program {
            program: "cmd".to_string(),
            args: vec!["/C".to_string(), "exit 0".to_string()],
        };
        #[cfg(not(windows))]
        let command = TerminalCommand::Program {
            program: "sh".to_string(),
            args: vec!["-lc".to_string(), "exit 0".to_string()],
        };

        let (event_tx, _event_rx) = std::sync::mpsc::channel();
        let (wake_tx, _wake_rx) = std::sync::mpsc::sync_channel(1);
        let mut session =
            TerminalSession::spawn(
                command,
                &tmp,
                4,
                12,
                AppEventSender::with_wake(event_tx, wake_tx),
            )
            .expect("spawn terminal");
        for _ in 0..20 {
            session.poll(usize::MAX);
            if session.reaped {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }

        assert!(session.reaped);
        assert!(session.child.try_wait().expect("try_wait child").is_some());
    }

    fn ansi_payload(lines: usize, cols: usize) -> Vec<u8> {
        let colors = ["31", "32", "33", "34", "35", "36", "91", "96"];
        let mut out = Vec::with_capacity(lines * (cols + 16));
        for row in 0..lines {
            let color = colors[row % colors.len()];
            out.extend_from_slice(b"\x1b[");
            out.extend_from_slice(color.as_bytes());
            out.extend_from_slice(b"m");
            for col in 0..cols {
                out.push(b'a' + ((row + col) % 26) as u8);
            }
            out.extend_from_slice(b"\x1b[0m\n");
        }
        out
    }

    fn plain_payload(lines: usize, cols: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(lines * (cols + 1));
        for row in 0..lines {
            for col in 0..cols {
                out.push(b'a' + ((row + col) % 26) as u8);
            }
            out.push(b'\n');
        }
        out
    }

    fn scroll_payload(lines: usize, cols: usize, viewport_rows: usize) -> Vec<u8> {
        let total = lines.max(viewport_rows.saturating_mul(3));
        let mut out = Vec::with_capacity(total * (cols + 16));
        for row in 0..total {
            out.extend_from_slice(b"\x1b[2K\r");
            let label = format!("scroll-{row:05} ");
            out.extend_from_slice(label.as_bytes());
            for col in label.len()..cols {
                out.push(b'0' + ((row + col) % 10) as u8);
            }
            out.push(b'\n');
        }
        out
    }

    fn alternate_screen_payload(lines: usize, cols: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(lines * (cols + 16) + 32);
        out.extend_from_slice(b"\x1b[?1049h");
        for row in 0..lines {
            let target_row = (row % 60) + 1;
            out.extend_from_slice(format!("\x1b[{};1H", target_row).as_bytes());
            let color = if row % 2 == 0 { "36" } else { "93" };
            out.extend_from_slice(format!("\x1b[{color}m").as_bytes());
            for col in 0..cols {
                out.push(b'A' + ((row + col) % 26) as u8);
            }
            out.extend_from_slice(b"\x1b[0m");
        }
        out.extend_from_slice(b"\x1b[?1049l");
        out
    }

    fn benchmark_payload(
        workload: BenchmarkWorkload,
        lines: usize,
        cols: usize,
        viewport_rows: usize,
    ) -> Vec<u8> {
        match workload {
            BenchmarkWorkload::Plain => plain_payload(lines, cols),
            BenchmarkWorkload::AnsiHeavy => ansi_payload(lines, cols),
            BenchmarkWorkload::ScrollHeavy => scroll_payload(lines, cols, viewport_rows),
            BenchmarkWorkload::AlternateScreen => alternate_screen_payload(lines, cols),
        }
    }

    fn benchmark_temp_path(name: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system time before unix epoch")
            .as_nanos();
        std::env::temp_dir().join(format!("cigar-{name}-{}-{}.txt", std::process::id(), stamp))
    }

    #[cfg(windows)]
    fn benchmark_cat_command(path: &Path) -> TerminalCommand {
        let quoted = format!("\"{}\"", path.display());
        TerminalCommand::Program {
            program: "cmd".to_string(),
            args: vec!["/C".to_string(), "type".to_string(), quoted],
        }
    }

    #[cfg(not(windows))]
    fn benchmark_cat_command(path: &Path) -> TerminalCommand {
        TerminalCommand::Program {
            program: "sh".to_string(),
            args: vec![
                "-lc".to_string(),
                "cat \"$1\"".to_string(),
                "sh".to_string(),
                path.display().to_string(),
            ],
        }
    }

    fn benchmark_label(workload: BenchmarkWorkload) -> &'static str {
        match workload {
            BenchmarkWorkload::Plain => "plain",
            BenchmarkWorkload::AnsiHeavy => "ansi-heavy",
            BenchmarkWorkload::ScrollHeavy => "scroll-heavy",
            BenchmarkWorkload::AlternateScreen => "alternate-screen",
        }
    }

    fn run_parser_benchmark(
        workload: BenchmarkWorkload,
        lines: usize,
        cols: usize,
        viewport_rows: usize,
        iterations: usize,
    ) {
        let payload = benchmark_payload(workload, lines, cols, viewport_rows);
        let total_bytes = payload.len() * iterations;
        let start = Instant::now();
        let mut checksum = 0usize;
        for _ in 0..iterations {
            let mut screen = TerminalScreen::new(viewport_rows as u16, cols as u16);
            let responses = screen.process(black_box(&payload));
            checksum ^= responses.len();
            checksum ^= screen.view().line_count;
        }
        let elapsed = start.elapsed();
        let mib_per_s = total_bytes as f64 / elapsed.as_secs_f64() / (1024.0 * 1024.0);
        println!(
            "terminal parser benchmark [{}]: {:.2} MiB/s over {} bytes in {:?} (checksum {})",
            benchmark_label(workload),
            mib_per_s,
            total_bytes,
            elapsed,
            checksum
        );
    }

    fn run_render_benchmark(
        workload: BenchmarkWorkload,
        lines: usize,
        cols: usize,
        viewport_rows: usize,
        iterations: usize,
    ) {
        let payload = benchmark_payload(workload, lines, cols, viewport_rows);
        let mut screen = TerminalScreen::new(viewport_rows as u16, cols as u16);
        screen.process(&payload);
        let start = Instant::now();
        let mut checksum = 0usize;
        for _ in 0..iterations {
            let cells = screen.visible_cells(cols, viewport_rows, 0, 0);
            checksum ^= cells.iter().flatten().filter(|cell| cell.is_some()).count();
            checksum ^= screen.view().line_count;
        }
        let elapsed = start.elapsed();
        let cells_per_s =
            (cols * viewport_rows * iterations) as f64 / elapsed.as_secs_f64();
        println!(
            "terminal render benchmark [{}]: {:.0} cells/s over {} frames in {:?} (checksum {})",
            benchmark_label(workload),
            cells_per_s,
            iterations,
            elapsed,
            checksum
        );
    }

    fn run_end_to_end_benchmark(
        workload: BenchmarkWorkload,
        lines: usize,
        cols: usize,
        viewport_rows: usize,
    ) {
        let payload = benchmark_payload(workload, lines, cols, viewport_rows);
        let payload_path = benchmark_temp_path(benchmark_label(workload));
        fs::write(&payload_path, &payload).expect("write benchmark payload");

        let (event_tx, _event_rx) = std::sync::mpsc::channel();
        let (wake_tx, _wake_rx) = std::sync::mpsc::sync_channel(1);
        let mut session = TerminalSession::spawn(
            benchmark_cat_command(&payload_path),
            payload_path.parent().expect("payload parent"),
            viewport_rows as u16,
            cols as u16,
            AppEventSender::with_wake(event_tx, wake_tx),
        )
        .expect("spawn benchmark terminal");

        let start = Instant::now();
        let mut frame_count = 0usize;
        let mut idle_polls = 0usize;
        let mut checksum = 0usize;

        loop {
            let changed = session.poll(usize::MAX);
            if changed {
                let cells = session.visible_cells(cols, viewport_rows, 0, 0);
                checksum ^= cells.iter().flatten().filter(|cell| cell.is_some()).count();
                checksum ^= session.view().line_count;
                frame_count += 1;
                idle_polls = 0;
            } else if session.exited() {
                idle_polls += 1;
                if idle_polls >= 5 {
                    break;
                }
            }
            if start.elapsed() > Duration::from_secs(10) {
                panic!("terminal end-to-end benchmark timed out");
            }
            thread::sleep(Duration::from_millis(1));
        }

        let elapsed = start.elapsed();
        let mib_per_s = payload.len() as f64 / elapsed.as_secs_f64() / (1024.0 * 1024.0);
        println!(
            "terminal end-to-end benchmark [{}]: {:.2} MiB/s over {} bytes in {:?} across {} changed polls (checksum {})",
            benchmark_label(workload),
            mib_per_s,
            payload.len(),
            elapsed,
            frame_count,
            checksum
        );
        assert!(frame_count > 0);
        assert!(session.view().line_count > 0);

        let _ = fs::remove_file(&payload_path);
    }

    #[test]
    #[ignore]
    fn terminal_benchmark_parser_hot_path() {
        run_parser_benchmark(BenchmarkWorkload::AnsiHeavy, 400, 120, 60, 250);
    }

    #[test]
    #[ignore]
    fn terminal_benchmark_render_hot_path() {
        run_render_benchmark(BenchmarkWorkload::AnsiHeavy, 600, 160, 60, 2_000);
    }

    #[test]
    #[ignore]
    fn terminal_benchmark_end_to_end_session() {
        run_end_to_end_benchmark(BenchmarkWorkload::AnsiHeavy, 1_200, 120, 60);
    }

    #[test]
    #[ignore]
    fn terminal_benchmark_plain_text_variants() {
        run_parser_benchmark(BenchmarkWorkload::Plain, 500, 120, 60, 300);
        run_render_benchmark(BenchmarkWorkload::Plain, 800, 160, 60, 2_000);
        run_end_to_end_benchmark(BenchmarkWorkload::Plain, 1_500, 120, 60);
    }

    #[test]
    #[ignore]
    fn terminal_benchmark_scroll_heavy_variants() {
        run_parser_benchmark(BenchmarkWorkload::ScrollHeavy, 2_000, 120, 60, 180);
        run_render_benchmark(BenchmarkWorkload::ScrollHeavy, 2_000, 160, 60, 1_500);
        run_end_to_end_benchmark(BenchmarkWorkload::ScrollHeavy, 2_400, 120, 60);
    }

    #[test]
    #[ignore]
    fn terminal_benchmark_alternate_screen_variants() {
        run_parser_benchmark(BenchmarkWorkload::AlternateScreen, 1_200, 120, 60, 180);
        run_render_benchmark(BenchmarkWorkload::AlternateScreen, 1_200, 160, 60, 1_500);
        run_end_to_end_benchmark(BenchmarkWorkload::AlternateScreen, 1_200, 120, 60);
    }

    #[test]
    #[ignore]
    fn terminal_benchmark_large_viewport_variants() {
        run_parser_benchmark(BenchmarkWorkload::AnsiHeavy, 900, 220, 90, 140);
        run_render_benchmark(BenchmarkWorkload::AnsiHeavy, 1_200, 220, 90, 1_000);
        run_end_to_end_benchmark(BenchmarkWorkload::AnsiHeavy, 1_800, 220, 90);
    }
}
