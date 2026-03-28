use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
#[cfg(target_os = "linux")]
use std::process::Command as ProcessCommand;
#[cfg(target_os = "linux")]
use std::process::Stdio;
use std::sync::mpsc::{self, Receiver};
use std::time::Instant;

use anyhow::{Context, Result};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

const DEFAULT_TERMINAL_ROWS: u16 = 24;
const DEFAULT_TERMINAL_COLS: u16 = 80;
const TERMINAL_SCROLLBACK: usize = 10_000;

#[derive(Clone, Debug)]
pub enum TerminalCommand {
    DefaultShell,
    #[cfg_attr(not(test), allow(dead_code))]
    Program {
        program: String,
        args: Vec<String>,
    },
}

#[derive(Debug)]
enum TerminalEvent {
    Output(Vec<u8>),
    Exited,
}

#[derive(Clone, Debug)]
pub struct TerminalView {
    pub cursor_row: usize,
    pub cursor_col: usize,
    pub line_count: usize,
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

struct TerminalScreen {
    rows: u16,
    cols: u16,
    main: ScreenState,
    alternate: ScreenState,
    alternate_active: bool,
    scrollback: VecDeque<Line<'static>>,
    saved_cursor: (usize, usize),
    pen: TerminalStyleState,
}

struct ScreenState {
    cells: Vec<Vec<TerminalCell>>,
    render_cache: RefCell<Vec<Option<Line<'static>>>>,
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

pub struct TerminalSession {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn Child + Send>,
    screen: TerminalScreen,
    rx: Receiver<TerminalEvent>,
    last_view: TerminalView,
    exited: bool,
    reaped: bool,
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
            render_cache: RefCell::new(vec![None; rows as usize]),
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
        self.render_cache
            .borrow_mut()
            .resize(rows as usize, None);
        self.cursor_row = self.cursor_row.min(rows.saturating_sub(1) as usize);
        self.cursor_col = self.cursor_col.min(cols.saturating_sub(1) as usize);
        self.scroll_top = self.scroll_top.min(rows.saturating_sub(1) as usize);
        self.scroll_bottom = self
            .scroll_bottom
            .clamp(self.scroll_top, rows.saturating_sub(1) as usize);
        self.clear_render_cache();
        self.recompute_last_non_empty_row();
    }

    fn row_has_content(&self, row: usize) -> bool {
        self.cells
            .get(row)
            .map(|cells| cells.iter().any(|cell| cell.ch != ' '))
            .unwrap_or(false)
    }

    fn note_row_changed(&mut self, row: usize) {
        self.invalidate_rendered_row(row);
        if self.row_has_content(row) {
            self.last_non_empty_row = Some(self.last_non_empty_row.map_or(row, |last| last.max(row)));
        } else if self.last_non_empty_row == Some(row) {
            self.recompute_last_non_empty_row();
        }
    }

    fn recompute_last_non_empty_row(&mut self) {
        self.last_non_empty_row = self
            .cells
            .iter()
            .rposition(|row| row.iter().any(|cell| cell.ch != ' '));
    }

    fn invalidate_rendered_row(&self, row: usize) {
        if let Some(slot) = self.render_cache.borrow_mut().get_mut(row) {
            *slot = None;
        }
    }

    fn clear_render_cache(&self) {
        for cached in self.render_cache.borrow_mut().iter_mut() {
            *cached = None;
        }
    }

    fn rendered_row(&self, row: usize) -> Line<'static> {
        if let Some(line) = self
            .render_cache
            .borrow()
            .get(row)
            .and_then(|line| line.clone())
        {
            return line;
        }

        let cells = self
            .cells
            .get(row)
            .map(|row| &row[..trimmed_row_len(row)])
            .unwrap_or(&[]);
        let line = render_terminal_row(cells);
        if let Some(slot) = self.render_cache.borrow_mut().get_mut(row) {
            *slot = Some(line.clone());
        }
        line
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
        let mut state = ParseState::Ground;
        let mut pending = Vec::new();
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
        self.flush_text(&mut pending);
        responses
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
        }
    }

    fn render_lines(&self, start: usize, count: usize) -> Vec<Line<'static>> {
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
                lines.push(row.clone());
            }
        }

        let visible_start = start.saturating_sub(self.scrollback.len());
        let visible_end_idx = end
            .saturating_sub(self.scrollback.len())
            .min(visible_end);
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
        let text = String::from_utf8_lossy(pending);
        for ch in text.chars() {
            self.put_char(ch);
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
        current.cells[row][current.cursor_col] = TerminalCell { ch, style: pen };
        current.cursor_col += 1;
        current.note_row_changed(row);
    }

    fn linefeed(&mut self) {
        let (scroll_top, scroll_bottom, cursor_row) = {
            let current = self.current();
            (current.scroll_top, current.scroll_bottom, current.cursor_row)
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
                current.clear_render_cache();
                current.recompute_last_non_empty_row();
            }
            return;
        }

        if bottom < self.main.cells.len() {
            if top == 0 {
                let row = &self.main.cells[0];
                self.scrollback
                    .push_back(render_terminal_row(&row[..trimmed_row_len(row)]));
                self.trim_scrollback();
            }
            self.main.cells[top..=bottom].rotate_left(1);
            self.main.cells[bottom] = vec![TerminalCell::default(); cols];
            self.main.cursor_row = self.main.cursor_row.clamp(top, bottom);
            self.main.clear_render_cache();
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
            current.clear_render_cache();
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
        match params {
            "?1048" => {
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
            "?1049" => {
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
            "?1047" => {
                self.alternate_active = enabled;
                if enabled {
                    self.alternate = ScreenState::new(self.rows, self.cols);
                }
            }
            _ => {}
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
                        current.cells[row][col] = TerminalCell::default();
                    }
                }
            }
            2 => {
                current.cells = blank_rows(rows as u16, cols as u16);
                current.render_cache = RefCell::new(vec![None; rows]);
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
                        current.cells[row][col] = TerminalCell::default();
                    }
                }
            }
        }
        current.recompute_last_non_empty_row();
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
                    current.cells[row][col] = TerminalCell::default();
                }
            }
            2 => {
                for col in 0..cols {
                    current.cells[row][col] = TerminalCell::default();
                }
            }
            _ => {
                for col in current.cursor_col.min(cols.saturating_sub(1))..cols {
                    current.cells[row][col] = TerminalCell::default();
                }
            }
        }
        current.note_row_changed(row);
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
        current.clear_render_cache();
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
        current.clear_render_cache();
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
    pub fn spawn(command: TerminalCommand, cwd: &Path, rows: u16, cols: u16) -> Result<Self> {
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
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => {
                        let _ = tx.send(TerminalEvent::Exited);
                        break;
                    }
                    Ok(n) => {
                        if tx.send(TerminalEvent::Output(buf[..n].to_vec())).is_err() {
                            break;
                        }
                    }
                    Err(_) => {
                        let _ = tx.send(TerminalEvent::Exited);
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
            rx,
            last_view,
            exited: false,
            reaped: false,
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

    pub fn send_key(&mut self, key: KeyEvent) -> Result<()> {
        let bytes = encode_key(key);
        if bytes.is_empty() {
            return Ok(());
        }
        self.writer
            .write_all(&bytes)
            .context("failed to write to terminal")?;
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

    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok(event) = self.rx.try_recv() {
            changed = true;
            match event {
                TerminalEvent::Output(bytes) => {
                    let responses = self.screen.process(&bytes);
                    let mut wrote_response = false;
                    for response in responses {
                        if self.writer.write_all(&response).is_ok() {
                            wrote_response = true;
                        }
                    }
                    if wrote_response {
                        let _ = self.writer.flush();
                    }
                }
                TerminalEvent::Exited => self.exited = true,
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

    pub fn render_lines(&self, start: usize, count: usize) -> Vec<Line<'static>> {
        self.screen.render_lines(start, count)
    }

    pub fn exited(&self) -> bool {
        self.exited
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
            Err(_) => false,
        }
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        if self.reaped {
            return;
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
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

pub fn encode_key(key: KeyEvent) -> Vec<u8> {
    let mut out = Vec::new();
    if key.modifiers.contains(KeyModifiers::ALT)
        && !matches!(key.code, KeyCode::Esc)
        && !key.modifiers.contains(KeyModifiers::CONTROL)
    {
        out.push(0x1b);
    }

    match key.code {
        KeyCode::Backspace => out.push(0x7f),
        KeyCode::Enter => out.push(b'\r'),
        KeyCode::Left => out.extend_from_slice(b"\x1b[D"),
        KeyCode::Right => out.extend_from_slice(b"\x1b[C"),
        KeyCode::Up => out.extend_from_slice(b"\x1b[A"),
        KeyCode::Down => out.extend_from_slice(b"\x1b[B"),
        KeyCode::Home => out.extend_from_slice(b"\x1b[H"),
        KeyCode::End => out.extend_from_slice(b"\x1b[F"),
        KeyCode::PageUp => out.extend_from_slice(b"\x1b[5~"),
        KeyCode::PageDown => out.extend_from_slice(b"\x1b[6~"),
        KeyCode::Tab => out.push(b'\t'),
        KeyCode::BackTab => out.extend_from_slice(b"\x1b[Z"),
        KeyCode::Delete => out.extend_from_slice(b"\x1b[3~"),
        KeyCode::Insert => out.extend_from_slice(b"\x1b[2~"),
        KeyCode::Esc => out.push(0x1b),
        KeyCode::Char(ch) => {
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

fn render_terminal_row(row: &[TerminalCell]) -> Line<'static> {
    if row.is_empty() {
        return Line::default();
    }
    let mut spans = Vec::new();
    let mut current_style = row[0].style;
    let mut buf = String::new();
    for cell in row {
        if cell.style != current_style {
            spans.push(Span::styled(
                std::mem::take(&mut buf),
                ratatui_style(current_style),
            ));
            current_style = cell.style;
        }
        buf.push(cell.ch);
    }
    if !buf.is_empty() {
        spans.push(Span::styled(buf, ratatui_style(current_style)));
    }
    Line::from(spans)
}

fn ratatui_style(style: TerminalStyleState) -> Style {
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
    if style.bold {
        out = out.add_modifier(Modifier::BOLD);
    }
    if style.dim {
        out = out.add_modifier(Modifier::DIM);
    }
    if style.italic {
        out = out.add_modifier(Modifier::ITALIC);
    }
    if style.underlined {
        out = out.add_modifier(Modifier::UNDERLINED);
    }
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
    use std::thread;
    use std::time::Duration;

    #[test]
    fn ctrl_c_encodes_sigint() {
        let bytes = encode_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        assert_eq!(bytes, vec![0x03]);
    }

    #[test]
    fn alt_char_encodes_escape_prefix() {
        let bytes = encode_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::ALT));
        assert_eq!(bytes, b"\x1bx".to_vec());
    }

    #[test]
    fn terminal_screen_handles_carriage_return() {
        let mut screen = TerminalScreen::new(4, 8);
        screen.process(b"hello\rxy");
        let view = screen.view();
        let lines = screen.render_lines(0, 1);
        assert_eq!(lines[0].spans[0].content.as_ref(), "xyllo");
        assert_eq!((view.cursor_row, view.cursor_col), (0, 2));
    }

    #[test]
    fn terminal_screen_switches_alternate_buffer() {
        let mut screen = TerminalScreen::new(4, 8);
        screen.process(b"main\x1b[?1049halt\x1b[?1049l");
        let lines = screen.render_lines(0, 1);
        assert_eq!(lines[0].spans[0].content.as_ref(), "main");
    }

    #[test]
    fn osc_sequences_terminated_by_st_do_not_render_backslashes() {
        let mut screen = TerminalScreen::new(4, 12);
        screen.process(b"\x1b]0;title\x1b\\prompt");
        let lines = screen.render_lines(0, 1);
        assert_eq!(lines[0].spans[0].content.as_ref(), "prompt");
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
        assert_eq!(lines[0].spans[0].content.as_ref(), "red");
        assert_eq!(lines[0].spans[0].style.fg, Some(Color::Red));
    }

    #[test]
    fn terminal_screen_renders_only_requested_viewport_rows() {
        let mut screen = TerminalScreen::new(4, 12);
        screen.process(b"one\ntwo\nthree");
        let lines = screen.render_lines(1, 2);

        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].spans[0].content.as_ref(), "two");
        assert_eq!(lines[1].spans[0].content.as_ref(), "three");
    }

    #[test]
    fn terminal_screen_newline_resets_column() {
        let mut screen = TerminalScreen::new(4, 12);
        screen.process(b"one\ntwo");

        let view = screen.view();
        let lines = screen.render_lines(0, 2);
        assert_eq!((view.cursor_row, view.cursor_col), (1, 3));
        assert_eq!(lines[0].spans[0].content.as_ref(), "one");
        assert_eq!(lines[1].spans[0].content.as_ref(), "two");
    }

    #[test]
    fn terminal_screen_scroll_region_limits_bottom_scroll() {
        let mut screen = TerminalScreen::new(5, 12);
        screen.process(b"top1\ntop2\ntop3\ntop4\ntop5");
        screen.process(b"\x1b[2;5r");
        screen.process(b"\x1b[5;1H");
        screen.process(b"\n");

        let lines = screen.render_lines(0, 5);
        assert_eq!(lines[0].spans[0].content.as_ref(), "top1");
        assert_eq!(lines[1].spans[0].content.as_ref(), "top3");
        assert_eq!(lines[2].spans[0].content.as_ref(), "top4");
        assert_eq!(lines[3].spans[0].content.as_ref(), "top5");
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

        let mut session = TerminalSession::spawn(command, &tmp, 4, 12).expect("spawn terminal");
        for _ in 0..20 {
            session.poll();
            if session.reaped {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }

        assert!(session.reaped);
        assert!(session.child.try_wait().expect("try_wait child").is_some());
    }
}
