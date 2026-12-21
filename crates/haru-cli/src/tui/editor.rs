//! Multiline prompt editor and prompt history.
//!
//! The editor is a small, dependency-free state machine (no hidden terminal
//! state), so every key behaviour is unit-testable without a terminal. It is
//! deliberately not a full vim: insert, newline, backspace/delete, cursor
//! motion (chars, words, lines), and the readline kills the chat window needs.

use std::path::Path;

/// Multiline buffer with a char-indexed cursor. Rows are lines, columns are
/// char indices (not bytes) so wide/combining characters never land the cursor
/// mid-character.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Editor {
    lines: Vec<String>,
    row: usize,
    col: usize,
}

impl Default for Editor {
    fn default() -> Self {
        Self::new()
    }
}

impl Editor {
    pub fn new() -> Self {
        Self {
            lines: vec![String::new()],
            row: 0,
            col: 0,
        }
    }

    pub fn with_text(text: &str) -> Self {
        let mut editor = Self::new();
        editor.insert_str(text);
        editor
    }

    pub fn set_text(&mut self, text: &str) {
        *self = Self::new();
        self.insert_str(text);
    }

    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    /// Take the buffer and reset to an empty prompt.
    pub fn take(&mut self) -> String {
        let text = self.text();
        *self = Self::new();
        text
    }

    pub fn clear(&mut self) {
        *self = Self::new();
    }

    pub fn is_empty(&self) -> bool {
        self.lines.len() == 1 && self.lines[0].is_empty()
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    pub fn line(&self, row: usize) -> &str {
        self.lines.get(row).map(String::as_str).unwrap_or("")
    }

    pub fn cursor(&self) -> (usize, usize) {
        (self.row, self.col)
    }

    pub fn set_cursor(&mut self, row: usize, col: usize) {
        self.row = row.min(self.lines.len().saturating_sub(1));
        self.col = col.min(char_len(&self.lines[self.row]));
    }

    /// Byte offset of the cursor in [`Editor::text`], for completion splitting.
    pub fn cursor_byte(&self) -> usize {
        let mut offset = 0usize;
        for row in 0..self.row {
            offset += self.lines[row].len() + 1; // '\n'
        }
        offset + char_to_byte(&self.lines[self.row], self.col)
    }

    pub fn col_byte(&self) -> usize {
        char_to_byte(&self.lines[self.row], self.col)
    }

    pub fn insert_char(&mut self, c: char) {
        let byte = self.col_byte();
        let line = &mut self.lines[self.row];
        line.insert(byte, c);
        self.col += 1;
    }

    /// Insert text, treating `\n`, `\r\n`, and a lone `\r` as line breaks and
    /// dropping other control characters (paste is untrusted input).
    pub fn insert_str(&mut self, text: &str) {
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\r' => {
                    if chars.peek() != Some(&'\n') {
                        self.newline();
                    }
                }
                '\n' => self.newline(),
                '\t' => {
                    for _ in 0..4 {
                        self.insert_char(' ');
                    }
                }
                c if c.is_control() => {}
                c => self.insert_char(c),
            }
        }
    }

    pub fn newline(&mut self) {
        let byte = self.col_byte();
        let rest = self.lines[self.row].split_off(byte);
        self.lines.insert(self.row + 1, rest);
        self.row += 1;
        self.col = 0;
    }

    pub fn backspace(&mut self) {
        if self.col > 0 {
            let byte = self.col_byte();
            let line = &mut self.lines[self.row];
            let start = prev_char_boundary(line, byte);
            line.replace_range(start..byte, "");
            self.col -= 1;
        } else if self.row > 0 {
            let line = self.lines.remove(self.row);
            self.row -= 1;
            self.col = char_len(&self.lines[self.row]);
            self.lines[self.row].push_str(&line);
        }
    }

    pub fn delete(&mut self) {
        let byte = self.col_byte();
        let line = &mut self.lines[self.row];
        if byte < line.len() {
            let end = next_char_boundary(line, byte);
            line.replace_range(byte..end, "");
        } else if self.row + 1 < self.lines.len() {
            let next = self.lines.remove(self.row + 1);
            self.lines[self.row].push_str(&next);
        }
    }

    pub fn move_left(&mut self) {
        if self.col > 0 {
            self.col -= 1;
        } else if self.row > 0 {
            self.row -= 1;
            self.col = char_len(&self.lines[self.row]);
        }
    }

    pub fn move_right(&mut self) {
        if self.col < char_len(&self.lines[self.row]) {
            self.col += 1;
        } else if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.col = 0;
        }
    }

    pub fn move_up(&mut self) {
        if self.row > 0 {
            self.row -= 1;
            self.col = self.col.min(char_len(&self.lines[self.row]));
        }
    }

    pub fn move_down(&mut self) {
        if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.col = self.col.min(char_len(&self.lines[self.row]));
        }
    }

    pub fn home(&mut self) {
        self.col = 0;
    }

    pub fn end(&mut self) {
        self.col = char_len(&self.lines[self.row]);
    }

    /// Start of the previous word (separators skipped, then the word run).
    pub fn word_left(&mut self) {
        if self.col == 0 {
            if self.row == 0 {
                return;
            }
            self.row -= 1;
            self.col = char_len(&self.lines[self.row]);
        }
        let chars: Vec<char> = self.lines[self.row].chars().collect();
        let mut i = self.col;
        while i > 0 && !is_word_char(chars[i - 1]) {
            i -= 1;
        }
        while i > 0 && is_word_char(chars[i - 1]) {
            i -= 1;
        }
        self.col = i;
    }

    /// End of the next word (separators skipped, then the word run).
    pub fn word_right(&mut self) {
        let chars: Vec<char> = self.lines[self.row].chars().collect();
        let mut i = self.col;
        while i < chars.len() && !is_word_char(chars[i]) {
            i += 1;
        }
        while i < chars.len() && is_word_char(chars[i]) {
            i += 1;
        }
        self.col = i;
    }

    /// Ctrl+K: delete from the cursor to the end of the line.
    pub fn kill_to_end(&mut self) {
        let byte = self.col_byte();
        self.lines[self.row].truncate(byte);
    }

    /// Ctrl+U: delete from the start of the line to the cursor.
    pub fn kill_before_cursor(&mut self) {
        let byte = self.col_byte();
        let line = &mut self.lines[self.row];
        line.replace_range(..byte, "");
        self.col = 0;
    }

    /// Ctrl+W / Alt+Backspace: delete the previous word.
    pub fn delete_word_back(&mut self) {
        if self.col == 0 {
            self.backspace();
            return;
        }
        let target = {
            let chars: Vec<char> = self.lines[self.row].chars().collect();
            let mut i = self.col;
            while i > 0 && !is_word_char(chars[i - 1]) {
                i -= 1;
            }
            while i > 0 && is_word_char(chars[i - 1]) {
                i -= 1;
            }
            i
        };
        let (start, end) = (char_to_byte(&self.lines[self.row], target), self.col_byte());
        self.lines[self.row].replace_range(start..end, "");
        self.col = target;
    }

    /// True when the cursor is on the first / last row (history boundaries).
    pub fn on_first_row(&self) -> bool {
        self.row == 0
    }
    pub fn on_last_row(&self) -> bool {
        self.row + 1 == self.lines.len()
    }
}

/// A cursor "word": letters, digits, underscore. Punctuation and whitespace
/// are separators (so `foo-bar` is two words, like Ctrl+Right in an editor).
fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

pub fn char_len(line: &str) -> usize {
    line.chars().count()
}

pub fn char_to_byte(line: &str, index: usize) -> usize {
    line.char_indices()
        .nth(index)
        .map(|(byte, _)| byte)
        .unwrap_or(line.len())
}

fn prev_char_boundary(line: &str, byte: usize) -> usize {
    line[..byte]
        .char_indices()
        .last()
        .map(|(index, _)| index)
        .unwrap_or(0)
}

fn next_char_boundary(line: &str, byte: usize) -> usize {
    line[byte..]
        .char_indices()
        .nth(1)
        .map(|(index, _)| byte + index)
        .unwrap_or(line.len())
}

/// Display column of a char index (wide characters count two).
pub fn display_col(line: &str, char_index: usize) -> usize {
    line.chars()
        .take(char_index)
        .map(crate::ui::char_width)
        .sum()
}

// --------------------------------------------------------------- history

/// Prompt history: chronological entries, a browsing cursor over them, and
/// the draft saved while browsing. Persisted one entry per line (newlines in
/// an entry are flattened), bounded to `max`.
#[derive(Debug, Clone)]
pub struct History {
    entries: Vec<String>,
    index: Option<usize>,
    draft: String,
    max: usize,
}

pub const DEFAULT_HISTORY_MAX: usize = 1000;

impl Default for History {
    fn default() -> Self {
        Self::new(DEFAULT_HISTORY_MAX)
    }
}

impl History {
    pub fn new(max: usize) -> Self {
        Self {
            entries: Vec::new(),
            index: None,
            draft: String::new(),
            max: max.max(1),
        }
    }

    pub fn from_entries(entries: Vec<String>, max: usize) -> Self {
        let mut history = Self::new(max);
        for entry in entries {
            history.add(&entry);
        }
        history
    }

    pub fn entries(&self) -> &[String] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Append an entry (trimmed, single-line, consecutive duplicates skipped)
    /// and reset browsing.
    pub fn add(&mut self, entry: &str) {
        let entry = entry.trim().replace('\n', " ");
        if entry.is_empty() {
            self.reset();
            return;
        }
        if self.entries.last().map(String::as_str) != Some(entry.as_str()) {
            self.entries.push(entry);
            if self.entries.len() > self.max {
                let overflow = self.entries.len() - self.max;
                self.entries.drain(..overflow);
            }
        }
        self.reset();
    }

    pub fn reset(&mut self) {
        self.index = None;
        self.draft.clear();
    }

    /// Previous entry while browsing; `current` is saved as the draft on the
    /// first call. Returns None at the oldest entry.
    pub fn prev(&mut self, current: &str) -> Option<String> {
        if self.entries.is_empty() {
            return None;
        }
        match self.index {
            None => {
                self.draft = current.to_string();
                self.index = Some(self.entries.len() - 1);
            }
            Some(0) => return None,
            Some(index) => self.index = Some(index - 1),
        }
        self.index.map(|index| self.entries[index].clone())
    }

    /// Next entry; past the newest returns the saved draft.
    pub fn next(&mut self) -> Option<String> {
        match self.index {
            None => None,
            Some(index) if index + 1 < self.entries.len() => {
                self.index = Some(index + 1);
                Some(self.entries[index + 1].clone())
            }
            Some(_) => {
                self.index = None;
                Some(std::mem::take(&mut self.draft))
            }
        }
    }

    /// Substring search, newest first by default (reuses the chat helper).
    pub fn search(&self, needle: &str, newest_first: bool) -> Vec<(usize, String)> {
        crate::chat::search_history(&self.entries, needle, newest_first)
    }

    /// Load a history file; a missing file is an empty history.
    pub fn load(path: &Path) -> Self {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let entries: Vec<String> = text.lines().map(str::to_string).collect();
        Self::from_entries(entries, DEFAULT_HISTORY_MAX)
    }

    /// Save one entry per line. Best effort: an unwritable history must not
    /// break the chat.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut text = String::new();
        for entry in &self.entries {
            text.push_str(&entry.replace('\n', " "));
            text.push('\n');
        }
        std::fs::write(path, text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // -- editor ---------------------------------------------------------

    #[test]
    fn typing_inserts_at_the_cursor() {
        let mut e = Editor::new();
        e.insert_str("hello");
        e.move_left();
        e.move_left();
        e.insert_char('X');
        assert_eq!(e.text(), "helXlo");
        assert_eq!(e.cursor(), (0, 4));
    }

    #[test]
    fn newline_splits_and_backspace_joins() {
        let mut e = Editor::with_text("abc");
        e.move_left();
        e.newline();
        assert_eq!(e.text(), "ab\nc");
        assert_eq!(e.cursor(), (1, 0));
        e.backspace();
        assert_eq!(e.text(), "abc");
        assert_eq!(e.cursor(), (0, 2));
    }

    #[test]
    fn delete_at_eol_joins_the_next_line() {
        let mut e = Editor::with_text("a\nb");
        e.set_cursor(0, 1);
        e.delete();
        assert_eq!(e.text(), "ab");
        e.end();
        e.delete();
        assert_eq!(e.text(), "ab");
    }

    #[test]
    fn vertical_motion_clamps_to_line_length() {
        let mut e = Editor::with_text("long line\nx");
        e.end();
        e.move_down();
        assert_eq!(e.cursor(), (1, 1));
        e.move_up();
        assert_eq!(e.cursor(), (0, 1));
    }

    #[test]
    fn paste_normalizes_newlines_and_drops_controls() {
        let mut e = Editor::new();
        e.insert_str("one\r\ntwo\rthree\x07\tfour");
        assert_eq!(e.text(), "one\ntwo\nthree    four");
    }

    #[test]
    fn word_motion_and_kills() {
        let mut e = Editor::with_text("alpha beta gamma");
        e.word_left();
        assert_eq!(e.cursor(), (0, 11));
        e.kill_to_end();
        assert_eq!(e.text(), "alpha beta ");
        e.word_left();
        assert_eq!(e.cursor(), (0, 6));
        e.kill_before_cursor();
        assert_eq!(e.text(), "beta ");
        e.end();
        e.delete_word_back();
        assert_eq!(e.text(), "");
    }

    #[test]
    fn word_right_stops_at_the_word_end() {
        let mut e = Editor::with_text("foo-bar baz");
        e.home();
        e.word_right();
        assert_eq!(e.cursor(), (0, 3));
        e.word_right();
        assert_eq!(e.cursor(), (0, 7));
        e.word_right();
        assert_eq!(e.cursor(), (0, 11));
    }

    #[test]
    fn take_resets_the_editor() {
        let mut e = Editor::with_text("done");
        assert_eq!(e.take(), "done");
        assert!(e.is_empty());
        assert_eq!(e.cursor(), (0, 0));
    }

    #[test]
    fn cursor_byte_counts_rows_and_newlines() {
        let mut e = Editor::with_text("ab\ncd");
        e.set_cursor(1, 1);
        assert_eq!(e.cursor_byte(), 4);
        assert_eq!(e.col_byte(), 1);
    }

    #[test]
    fn display_col_counts_wide_chars() {
        assert_eq!(display_col("你好x", 2), 4);
        assert_eq!(display_col("abc", 3), 3);
    }

    // -- history --------------------------------------------------------

    #[test]
    fn history_browses_and_restores_the_draft() {
        let mut h = History::from_entries(vec!["one".into(), "two".into()], 10);
        assert_eq!(h.prev("draft"), Some("two".into()));
        assert_eq!(h.prev("ignored"), Some("one".into()));
        assert_eq!(h.prev("ignored"), None);
        assert_eq!(h.next(), Some("two".into()));
        assert_eq!(h.next(), Some("draft".into()));
        assert_eq!(h.next(), None);
    }

    #[test]
    fn history_is_bounded_and_dedupes_consecutive() {
        let mut h = History::new(2);
        h.add("a");
        h.add("b");
        h.add("b");
        h.add("c");
        assert_eq!(h.entries(), &["b".to_string(), "c".to_string()]);
    }

    #[test]
    fn history_flattens_multiline_entries() {
        let mut h = History::new(4);
        h.add("line one\nline two");
        assert_eq!(h.entries(), &["line one line two".to_string()]);
    }

    #[test]
    fn history_round_trips_through_a_file() {
        let dir = std::env::temp_dir().join(format!("haru-history-{}", std::process::id()));
        let path = dir.join("history.txt");
        let mut h = History::new(10);
        h.add("first");
        h.add("second");
        h.save(&path).expect("save");
        let loaded = History::load(&path);
        assert_eq!(loaded.entries(), h.entries());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_search_is_substring() {
        let h = History::from_entries(vec!["fix build".into(), "run tests".into()], 10);
        let hits = h.search("fix", true);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].1, "fix build");
        assert_eq!(h.search("", true).len(), 2);
    }
}
