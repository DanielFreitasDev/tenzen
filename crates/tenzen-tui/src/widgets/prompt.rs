//! Single-line text-input prompt used by search and the commit form.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// State of an inline text input.
#[derive(Clone, Debug, Default)]
pub(crate) struct Prompt {
    /// The current text the user has typed.
    pub(crate) text: String,
    /// Byte cursor inside `text`. Always at a UTF-8 boundary.
    pub(crate) cursor: usize,
}

/// What [`Prompt::handle_key`] resolved the key to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PromptOutcome {
    /// The text changed — caller should refresh whatever depends on it.
    Edited,
    /// The user pressed `Enter`. Caller takes `text` and acts on it.
    Submit,
    /// The user pressed `Esc`. Caller discards the prompt.
    Cancel,
    /// The key was not relevant to the prompt.
    Ignored,
}

impl Prompt {
    /// Creates an empty prompt.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Drives the prompt with one key event.
    pub(crate) fn handle_key(&mut self, key: KeyEvent) -> PromptOutcome {
        match key.code {
            KeyCode::Enter => PromptOutcome::Submit,
            KeyCode::Esc => PromptOutcome::Cancel,
            KeyCode::Backspace => {
                if self.cursor > 0 {
                    // Pop the previous char.
                    let mut prev = self.cursor;
                    while prev > 0 {
                        prev -= 1;
                        if self.text.is_char_boundary(prev) {
                            break;
                        }
                    }
                    self.text.replace_range(prev..self.cursor, "");
                    self.cursor = prev;
                    PromptOutcome::Edited
                } else {
                    PromptOutcome::Ignored
                }
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                let mut buf = [0u8; 4];
                let s = c.encode_utf8(&mut buf);
                self.text.insert_str(self.cursor, s);
                self.cursor += s.len();
                PromptOutcome::Edited
            }
            _ => PromptOutcome::Ignored,
        }
    }
}
