//! Multi-line text editor widget — minimal but real.
//!
//! Used by the conflict resolver's inline-edit mode (`e` key opens an
//! editor pre-filled with the current hunk; `Esc` commits the edit;
//! `Ctrl+C` cancels). Not a vim — just enough to type, delete, navigate.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

/// Outcome of feeding one key into the editor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LineEditorOutcome {
    /// Some character was inserted / deleted / cursor moved.
    Edited,
    /// User pressed `Esc` — caller should take `lines()` and commit.
    Commit,
    /// User pressed `Ctrl+C` — caller should discard the edit.
    Cancel,
    /// Key was not relevant.
    Ignored,
}

/// State of a multi-line editor.
#[derive(Clone, Debug, Default)]
pub(crate) struct LineEditor {
    /// One entry per visible line (without `\n`).
    lines: Vec<String>,
    /// Cursor row (0-based, into `lines`). Always `< lines.len().max(1)`.
    row: usize,
    /// Cursor column (byte offset into `lines[row]`, char-boundary safe).
    col: usize,
}

impl LineEditor {
    /// Builds an editor pre-filled with `initial`. Each entry is one line.
    pub(crate) fn from_lines(initial: Vec<String>) -> Self {
        let lines = if initial.is_empty() {
            vec![String::new()]
        } else {
            initial
        };
        let row = lines.len().saturating_sub(1);
        let col = lines[row].len();
        Self { lines, row, col }
    }

    /// Snapshots the editor's content as a `Vec<String>` (no trailing
    /// newline tracking — the caller can append one if needed).
    pub(crate) fn lines(&self) -> Vec<String> {
        self.lines.clone()
    }

    /// Drives the editor with one key event.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn handle_key(&mut self, key: KeyEvent) -> LineEditorOutcome {
        // Modifier shortcuts that are not character-input.
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('c' | 'C') => return LineEditorOutcome::Cancel,
                KeyCode::Char('a' | 'A') => {
                    self.col = 0;
                    return LineEditorOutcome::Edited;
                }
                KeyCode::Char('e' | 'E') => {
                    self.col = self.lines[self.row].len();
                    return LineEditorOutcome::Edited;
                }
                KeyCode::Char('k' | 'K') => {
                    // kill to end of line
                    let line = &mut self.lines[self.row];
                    line.truncate(self.col);
                    return LineEditorOutcome::Edited;
                }
                _ => return LineEditorOutcome::Ignored,
            }
        }

        match key.code {
            KeyCode::Esc => LineEditorOutcome::Commit,
            KeyCode::Enter => {
                let tail = self.lines[self.row].split_off(self.col);
                self.lines.insert(self.row + 1, tail);
                self.row += 1;
                self.col = 0;
                LineEditorOutcome::Edited
            }
            KeyCode::Backspace => {
                if self.col > 0 {
                    let line = &mut self.lines[self.row];
                    let mut prev = self.col;
                    while prev > 0 {
                        prev -= 1;
                        if line.is_char_boundary(prev) {
                            break;
                        }
                    }
                    line.replace_range(prev..self.col, "");
                    self.col = prev;
                    LineEditorOutcome::Edited
                } else if self.row > 0 {
                    // Join with previous line.
                    let current = self.lines.remove(self.row);
                    self.row -= 1;
                    self.col = self.lines[self.row].len();
                    self.lines[self.row].push_str(&current);
                    LineEditorOutcome::Edited
                } else {
                    LineEditorOutcome::Ignored
                }
            }
            KeyCode::Delete => {
                let line_len = self.lines[self.row].len();
                if self.col < line_len {
                    let line = &mut self.lines[self.row];
                    let mut nxt = self.col + 1;
                    while nxt < line.len() && !line.is_char_boundary(nxt) {
                        nxt += 1;
                    }
                    line.replace_range(self.col..nxt, "");
                    LineEditorOutcome::Edited
                } else if self.row + 1 < self.lines.len() {
                    let next = self.lines.remove(self.row + 1);
                    self.lines[self.row].push_str(&next);
                    LineEditorOutcome::Edited
                } else {
                    LineEditorOutcome::Ignored
                }
            }
            KeyCode::Left => {
                if self.col > 0 {
                    let line = &self.lines[self.row];
                    let mut prev = self.col;
                    while prev > 0 {
                        prev -= 1;
                        if line.is_char_boundary(prev) {
                            break;
                        }
                    }
                    self.col = prev;
                } else if self.row > 0 {
                    self.row -= 1;
                    self.col = self.lines[self.row].len();
                }
                LineEditorOutcome::Edited
            }
            KeyCode::Right => {
                let line_len = self.lines[self.row].len();
                if self.col < line_len {
                    let line = &self.lines[self.row];
                    let mut nxt = self.col + 1;
                    while nxt < line.len() && !line.is_char_boundary(nxt) {
                        nxt += 1;
                    }
                    self.col = nxt;
                } else if self.row + 1 < self.lines.len() {
                    self.row += 1;
                    self.col = 0;
                }
                LineEditorOutcome::Edited
            }
            KeyCode::Up => {
                if self.row > 0 {
                    self.row -= 1;
                    self.col = self.col.min(self.lines[self.row].len());
                }
                LineEditorOutcome::Edited
            }
            KeyCode::Down => {
                if self.row + 1 < self.lines.len() {
                    self.row += 1;
                    self.col = self.col.min(self.lines[self.row].len());
                }
                LineEditorOutcome::Edited
            }
            KeyCode::Home => {
                self.col = 0;
                LineEditorOutcome::Edited
            }
            KeyCode::End => {
                self.col = self.lines[self.row].len();
                LineEditorOutcome::Edited
            }
            KeyCode::Char(c) => {
                let mut buf = [0u8; 4];
                let s = c.encode_utf8(&mut buf);
                self.lines[self.row].insert_str(self.col, s);
                self.col += s.len();
                LineEditorOutcome::Edited
            }
            KeyCode::Tab => {
                self.lines[self.row].insert_str(self.col, "    ");
                self.col += 4;
                LineEditorOutcome::Edited
            }
            _ => LineEditorOutcome::Ignored,
        }
    }
}

/// Renders the editor inside `area`, with the cursor row highlighted.
/// `title` appears in the border; `cursor_style` is applied to the
/// current-row gutter glyph so the user can spot the focus.
pub(crate) fn render(
    frame: &mut Frame<'_>,
    area: Rect,
    editor: &LineEditor,
    title: &str,
    cursor_style: Style,
) {
    let block = Block::default().borders(Borders::ALL).title(title);
    let mut out: Vec<Line<'static>> = Vec::with_capacity(editor.lines.len());
    for (idx, text) in editor.lines.iter().enumerate() {
        let marker_text = if idx == editor.row { "▌ " } else { "  " };
        let marker_span = Span::styled(marker_text, cursor_style);
        let body = if idx == editor.row {
            render_with_cursor(text, editor.col)
        } else {
            text.clone()
        };
        out.push(Line::from(vec![marker_span, Span::raw(body)]));
    }
    if out.is_empty() {
        out.push(Line::from(""));
    }
    let paragraph = Paragraph::new(out).block(block);
    frame.render_widget(paragraph, area);
}

fn render_with_cursor(line: &str, col: usize) -> String {
    if col >= line.len() {
        // Cursor sits past the last char.
        let mut s = String::with_capacity(line.len() + 1);
        s.push_str(line);
        s.push('▏');
        s
    } else {
        let mut s = String::with_capacity(line.len() + 1);
        s.push_str(&line[..col]);
        s.push('▏');
        s.push_str(&line[col..]);
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::empty())
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    #[test]
    fn from_lines_empty_input_yields_one_blank() {
        let ed = LineEditor::from_lines(Vec::new());
        assert_eq!(ed.lines().len(), 1);
        assert_eq!(ed.lines()[0], "");
    }

    #[test]
    fn typing_inserts_chars() {
        let mut ed = LineEditor::from_lines(vec![String::new()]);
        let _ = ed.handle_key(key(KeyCode::Char('h')));
        let _ = ed.handle_key(key(KeyCode::Char('i')));
        assert_eq!(ed.lines()[0], "hi");
    }

    #[test]
    fn enter_splits_line_at_cursor() {
        let mut ed = LineEditor::from_lines(vec!["hello world".to_string()]);
        // Cursor starts at end; move to position 5.
        ed.col = 5;
        let _ = ed.handle_key(key(KeyCode::Enter));
        assert_eq!(ed.lines(), vec!["hello".to_string(), " world".to_string()]);
        assert_eq!(ed.row, 1);
        assert_eq!(ed.col, 0);
    }

    #[test]
    fn backspace_at_line_start_joins_previous() {
        let mut ed = LineEditor::from_lines(vec!["a".to_string(), "b".to_string()]);
        ed.row = 1;
        ed.col = 0;
        let _ = ed.handle_key(key(KeyCode::Backspace));
        assert_eq!(ed.lines(), vec!["ab".to_string()]);
    }

    #[test]
    fn arrow_keys_move_cursor_across_lines() {
        let mut ed = LineEditor::from_lines(vec!["abc".to_string(), "de".to_string()]);
        ed.row = 0;
        ed.col = 3;
        let _ = ed.handle_key(key(KeyCode::Right));
        assert_eq!((ed.row, ed.col), (1, 0));
        let _ = ed.handle_key(key(KeyCode::Left));
        assert_eq!((ed.row, ed.col), (0, 3));
    }

    #[test]
    fn esc_commits_ctrl_c_cancels() {
        let mut ed = LineEditor::from_lines(vec!["x".to_string()]);
        assert_eq!(ed.handle_key(key(KeyCode::Esc)), LineEditorOutcome::Commit);
        assert_eq!(ed.handle_key(ctrl('c')), LineEditorOutcome::Cancel);
    }

    #[test]
    fn ctrl_k_kills_to_end_of_line() {
        let mut ed = LineEditor::from_lines(vec!["hello world".to_string()]);
        ed.col = 5;
        let _ = ed.handle_key(ctrl('k'));
        assert_eq!(ed.lines()[0], "hello");
    }
}
