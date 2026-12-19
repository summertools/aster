//! Multi-line input editor with grapheme-aware cursor movement and wrapping.

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::sanitize::sanitize_text;

pub const MAX_INPUT_CHARS: usize = 32_000;

/// Editable multi-line input buffer.
#[derive(Clone, Debug, Default)]
pub struct InputEditor {
    text: String,
    cursor: usize,
}

/// Visual layout of the editor for one row width.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputLayout {
    pub rows: Vec<String>,
    pub cursor_row: usize,
    pub cursor_col: usize,
}

impl InputEditor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Replace the contents, sanitising control characters and capping length.
    pub fn set_text(&mut self, text: &str) {
        self.text = normalize_input(text);
        self.cursor = self.text.len();
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
    }

    /// Insert pasted or typed text at the cursor.
    pub fn insert(&mut self, input: &str) {
        let clean = normalize_input(input);
        if clean.is_empty() {
            return;
        }
        let current_chars = self.text.chars().count();
        let remaining = MAX_INPUT_CHARS.saturating_sub(current_chars);
        if remaining == 0 {
            return;
        }
        let mut taken = String::new();
        for ch in clean.chars().take(remaining) {
            taken.push(ch);
        }
        self.text.insert_str(self.cursor, &taken);
        self.cursor += taken.len();
    }

    pub fn newline(&mut self) {
        self.insert("\n");
    }

    pub fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let start = self.prev_boundary();
        self.text.drain(start..self.cursor);
        self.cursor = start;
    }

    pub fn delete(&mut self) {
        if self.cursor >= self.text.len() {
            return;
        }
        let end = self.next_boundary();
        self.text.drain(self.cursor..end);
    }

    pub fn move_left(&mut self) {
        self.cursor = self.prev_boundary();
    }

    pub fn move_right(&mut self) {
        self.cursor = self.next_boundary();
    }

    pub fn move_home(&mut self) {
        self.cursor = self.line_start();
    }

    pub fn move_end(&mut self) {
        self.cursor = self.line_end();
    }

    pub fn move_word_left(&mut self) {
        let before = &self.text[..self.cursor];
        let mut iter = before.grapheme_indices(true).rev().peekable();
        while let Some((_, grapheme)) = iter.peek() {
            if grapheme.chars().all(char::is_whitespace) {
                iter.next();
            } else {
                break;
            }
        }
        while let Some((_, grapheme)) = iter.peek() {
            if grapheme.chars().all(|ch| !ch.is_whitespace()) {
                iter.next();
            } else {
                break;
            }
        }
        self.cursor = iter
            .peek()
            .map_or(0, |(index, grapheme)| index + grapheme.len());
    }

    pub fn move_word_right(&mut self) {
        let after = &self.text[self.cursor..];
        let mut offset = 0usize;
        let mut iter = after.grapheme_indices(true).peekable();
        while let Some((_, grapheme)) = iter.peek() {
            if grapheme.chars().all(char::is_whitespace) {
                offset += grapheme.len();
                iter.next();
            } else {
                break;
            }
        }
        while let Some((_, grapheme)) = iter.peek() {
            if grapheme.chars().all(|ch| !ch.is_whitespace()) {
                offset += grapheme.len();
                iter.next();
            } else {
                break;
            }
        }
        self.cursor += offset;
    }

    /// Ctrl+U: delete from the cursor to the start of the current line.
    pub fn kill_to_line_start(&mut self) {
        let start = self.line_start();
        self.text.drain(start..self.cursor);
        self.cursor = start;
    }

    /// Ctrl+K: delete from the cursor to the end of the current line.
    pub fn kill_to_line_end(&mut self) {
        let end = self.line_end();
        self.text.drain(self.cursor..end);
    }

    /// Ctrl+W: delete the word before the cursor.
    pub fn delete_word_back(&mut self) {
        let target = {
            let saved = self.cursor;
            self.move_word_left();
            let target = self.cursor;
            self.cursor = saved;
            target
        };
        self.text.drain(target..self.cursor);
        self.cursor = target;
    }

    /// Move up one logical line, preserving the character column when possible.
    pub fn move_line_up(&mut self) {
        let line_start = self.line_start();
        if line_start == 0 {
            return;
        }
        let column = self.text[line_start..self.cursor].chars().count();
        let previous_end = line_start - 1;
        let previous_start = self.text[..previous_end]
            .rfind('\n')
            .map_or(0, |index| index + 1);
        let previous_line = &self.text[previous_start..previous_end];
        self.cursor = byte_at_char_column(previous_line, column) + previous_start;
    }

    /// Move down one logical line, preserving the character column when possible.
    pub fn move_line_down(&mut self) {
        let line_end = self.line_end();
        if line_end >= self.text.len() {
            return;
        }
        let line_start = self.line_start();
        let column = self.text[line_start..self.cursor].chars().count();
        let next_start = line_end + 1;
        let next_end = self.text[next_start..]
            .find('\n')
            .map_or(self.text.len(), |offset| next_start + offset);
        let next_line = &self.text[next_start..next_end];
        self.cursor = byte_at_char_column(next_line, column) + next_start;
    }

    pub fn has_newline(&self) -> bool {
        self.text.contains('\n')
    }

    fn prev_boundary(&self) -> usize {
        self.text[..self.cursor]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(index, _)| index)
    }

    fn next_boundary(&self) -> usize {
        self.text[self.cursor..]
            .graphemes(true)
            .next()
            .map_or(self.text.len(), |grapheme| self.cursor + grapheme.len())
    }

    fn line_start(&self) -> usize {
        self.text[..self.cursor]
            .rfind('\n')
            .map_or(0, |index| index + 1)
    }

    fn line_end(&self) -> usize {
        self.text[self.cursor..]
            .find('\n')
            .map_or(self.text.len(), |offset| self.cursor + offset)
    }

    /// Compute wrapped rows and the visual cursor position for `width`.
    pub fn layout(&self, width: usize) -> InputLayout {
        let width = width.max(1);
        let mut rows: Vec<String> = Vec::new();
        let mut row = String::new();
        let mut row_width = 0usize;
        let mut cursor_row = 0usize;
        let mut cursor_col = 0usize;
        let mut cursor_set = false;

        for (byte_index, grapheme) in self.text.grapheme_indices(true) {
            if grapheme == "\n" {
                if byte_index == self.cursor && !cursor_set {
                    cursor_row = rows.len();
                    cursor_col = row_width;
                    cursor_set = true;
                }
                rows.push(std::mem::take(&mut row));
                row_width = 0;
                continue;
            }
            let glyph_width = grapheme
                .chars()
                .map(|ch| UnicodeWidthChar::width(ch).unwrap_or(0))
                .sum::<usize>();
            if row_width > 0 && row_width + glyph_width > width {
                rows.push(std::mem::take(&mut row));
                row_width = 0;
            }
            if byte_index == self.cursor && !cursor_set {
                cursor_row = rows.len();
                cursor_col = row_width;
                cursor_set = true;
            }
            row.push_str(grapheme);
            row_width += glyph_width;
        }
        if !cursor_set {
            // Cursor at end of text (or inside a position not at a grapheme boundary).
            cursor_row = rows.len();
            cursor_col = row_width;
        }
        rows.push(row);
        if cursor_row >= rows.len() {
            cursor_row = rows.len() - 1;
        }
        // If the cursor sits just past a full row, keep it inside the visible
        // viewport by clamping the column.
        let row_len_width = UnicodeWidthStr::width(rows[cursor_row].as_str());
        if cursor_col > width {
            cursor_col = width;
        }
        if cursor_col == width && row_len_width == width {
            cursor_col = width.saturating_sub(1);
        }
        InputLayout {
            rows,
            cursor_row,
            cursor_col,
        }
    }
}

fn normalize_input(input: &str) -> String {
    let sanitised = sanitize_text(input);
    if sanitised.chars().count() <= MAX_INPUT_CHARS {
        sanitised
    } else {
        sanitised.chars().take(MAX_INPUT_CHARS).collect()
    }
}

fn byte_at_char_column(line: &str, column: usize) -> usize {
    line.char_indices()
        .nth(column)
        .map_or(line.len(), |(index, _)| index)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_backspace_and_graphemes() {
        let mut editor = InputEditor::new();
        editor.insert("a👨‍👩‍👧‍👦b");
        assert_eq!(editor.text(), "a👨‍👩‍👧‍👦b");
        editor.backspace();
        assert_eq!(editor.text(), "a👨‍👩‍👧‍👦");
        editor.move_left();
        editor.delete();
        assert_eq!(editor.text(), "a");
        editor.delete();
        assert_eq!(editor.text(), "a");
        editor.backspace();
        assert_eq!(editor.text(), "");
    }

    #[test]
    fn strips_control_characters_and_caps_length() {
        let mut editor = InputEditor::new();
        editor.insert("hi\u{1b}]52;c;bad\u{07}\u{202e}!");
        assert_eq!(editor.text(), "hi!");
        editor.set_text(&"x".repeat(MAX_INPUT_CHARS + 100));
        assert_eq!(editor.text().chars().count(), MAX_INPUT_CHARS);
    }

    #[test]
    fn newline_and_line_navigation() {
        let mut editor = InputEditor::new();
        editor.insert("hello\nworld");
        assert!(editor.has_newline());
        editor.move_line_up();
        assert_eq!(editor.cursor(), 5); // column 5 on the previous 5-character line
        editor.move_home();
        editor.insert("> ");
        assert_eq!(editor.text(), "> hello\nworld");
        editor.move_end();
        editor.newline();
        editor.insert("next");
        assert_eq!(editor.text(), "> hello\nnext\nworld");
    }

    #[test]
    fn line_start_end_editing_shortcuts() {
        let mut editor = InputEditor::new();
        editor.insert("first line\nsecond line");
        editor.move_home();
        editor.kill_to_line_start();
        assert_eq!(editor.text(), "first line\nsecond line");
        editor.move_end();
        editor.kill_to_line_end();
        assert_eq!(editor.text(), "first line\nsecond line");
        editor.move_left();
        editor.kill_to_line_end();
        assert_eq!(editor.text(), "first line\nsecond lin");
        editor.insert("\nthird");
        editor.move_line_up();
        editor.move_home();
        editor.kill_to_line_end();
        assert_eq!(editor.text(), "first line\n\nthird");
    }

    #[test]
    fn word_movement_and_deletion() {
        let mut editor = InputEditor::new();
        editor.insert("fix the bug now");
        editor.delete_word_back();
        assert_eq!(editor.text(), "fix the bug ");
        editor.delete_word_back();
        assert_eq!(editor.text(), "fix the ");
        editor.move_word_left();
        editor.insert("X");
        assert_eq!(editor.text(), "fix Xthe ");
        editor.move_word_right();
        editor.insert("Y");
        assert_eq!(editor.text(), "fix XtheY ");
    }

    #[test]
    fn layout_wraps_and_tracks_cursor() {
        let mut editor = InputEditor::new();
        editor.insert("abcdefghij");
        let layout = editor.layout(4);
        assert_eq!(layout.rows, vec!["abcd", "efgh", "ij"]);
        assert_eq!((layout.cursor_row, layout.cursor_col), (2, 2));
        editor.set_text("");
        let layout = editor.layout(10);
        assert_eq!(layout.rows, vec![""]);
        assert_eq!((layout.cursor_row, layout.cursor_col), (0, 0));
    }

    #[test]
    fn layout_handles_cjk_and_explicit_newlines() {
        let mut editor = InputEditor::new();
        editor.insert("你好世界\nab");
        editor.move_line_up();
        let layout = editor.layout(4);
        assert_eq!(layout.rows, vec!["你好", "世界", "ab"]);
        assert_eq!((layout.cursor_row, layout.cursor_col), (1, 0));
    }
}
