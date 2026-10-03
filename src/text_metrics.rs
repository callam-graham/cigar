use unicode_width::UnicodeWidthChar;

use crate::editor::Buffer;

const TAB_WIDTH: usize = 4;

pub(crate) fn char_col_to_screen_col(buffer: &Buffer, line: usize, char_col: usize) -> usize {
    let line = line.min(buffer.line_count().saturating_sub(1));
    let start = buffer.text.line_to_char(line);
    let end = buffer.text.line_to_char(line + 1);
    let stop = (start + char_col).min(end);
    let mut out = 0usize;
    for idx in start..stop {
        let ch = buffer.text.char(idx);
        if crate::editor::is_line_break(ch) {
            break;
        }
        out += display_width(ch, out);
    }
    out
}

fn display_width(ch: char, current_col: usize) -> usize {
    if ch == '\t' {
        let step = TAB_WIDTH - (current_col % TAB_WIDTH);
        return step.max(1);
    }
    UnicodeWidthChar::width(ch).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::char_col_to_screen_col;
    use crate::editor::Buffer;
    use ropey::Rope;
    use std::path::PathBuf;

    #[test]
    fn screen_col_counts_wide_characters() {
        let mut buffer = Buffer::empty_for_path(1, PathBuf::from("wide.txt"));
        buffer.text = Rope::from_str("a😀b\n");
        assert_eq!(char_col_to_screen_col(&buffer, 0, 2), 3);
    }

    #[test]
    fn screen_col_expands_tabs() {
        let mut buffer = Buffer::empty_for_path(2, PathBuf::from("tabs.txt"));
        buffer.text = Rope::from_str("\tX\n");
        assert_eq!(char_col_to_screen_col(&buffer, 0, 1), 4);
        assert_eq!(char_col_to_screen_col(&buffer, 0, 2), 5);
    }
}
