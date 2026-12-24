//! A single-line text editor used by every form, the search bar, and the
//! routing tester.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
};

use super::widgets::DIM;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextInput {
    value: String,
    /// Cursor position in characters, not bytes.
    cursor: usize,
    /// Shown as dots.
    secret: bool,
}

impl TextInput {
    pub fn new(value: impl Into<String>) -> Self {
        let value = value.into();
        let cursor = value.chars().count();
        Self {
            value,
            cursor,
            secret: false,
        }
    }

    pub fn secret() -> Self {
        Self {
            secret: true,
            ..Self::default()
        }
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn trimmed(&self) -> &str {
        self.value.trim()
    }

    pub fn insert_str(&mut self, text: &str) {
        // Pasted text may carry a trailing newline; a single line never wants it.
        for ch in text.chars().filter(|ch| !ch.is_control()) {
            self.insert(ch);
        }
    }

    fn insert(&mut self, ch: char) {
        let at = self.byte_index(self.cursor);
        self.value.insert(at, ch);
        self.cursor += 1;
    }

    fn byte_index(&self, chars: usize) -> usize {
        self.value
            .char_indices()
            .nth(chars)
            .map_or(self.value.len(), |(index, _)| index)
    }

    fn len(&self) -> usize {
        self.value.chars().count()
    }

    /// Remove the characters in `from..to` (character positions).
    fn remove(&mut self, from: usize, to: usize) {
        let (start, end) = (self.byte_index(from), self.byte_index(to));
        self.value.replace_range(start..end, "");
        self.cursor = from;
    }

    fn previous_word_start(&self) -> usize {
        let chars: Vec<char> = self.value.chars().take(self.cursor).collect();
        let mut index = chars.len();
        while index > 0 && chars[index - 1].is_whitespace() {
            index -= 1;
        }
        while index > 0 && !chars[index - 1].is_whitespace() {
            index -= 1;
        }
        index
    }

    /// Apply an editing key. Returns false for keys the input does not use,
    /// so the caller can treat them as commands.
    pub fn handle_key(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if key.modifiers.contains(KeyModifiers::ALT) {
            return false;
        }
        match key.code {
            KeyCode::Char('a') if ctrl => self.cursor = 0,
            KeyCode::Char('e') if ctrl => self.cursor = self.len(),
            KeyCode::Char('u') if ctrl => self.remove(0, self.cursor),
            KeyCode::Char('k') if ctrl => self.remove(self.cursor, self.len()),
            KeyCode::Char('w') if ctrl => self.remove(self.previous_word_start(), self.cursor),
            KeyCode::Char(ch) if !ctrl => self.insert(ch),
            KeyCode::Backspace if self.cursor > 0 => self.remove(self.cursor - 1, self.cursor),
            KeyCode::Delete if self.cursor < self.len() => {
                self.remove(self.cursor, self.cursor + 1)
            }
            KeyCode::Backspace | KeyCode::Delete => {}
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(self.len()),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.len(),
            _ => return false,
        }
        true
    }

    /// Draw the value on one row, scrolled so the cursor stays visible, and
    /// place the terminal cursor when focused.
    pub fn render(&self, frame: &mut Frame<'_>, area: Rect, focused: bool, placeholder: &str) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        let width = usize::from(area.width);
        let line = if self.value.is_empty() {
            Line::from(Span::styled(
                placeholder.to_string(),
                DIM.add_modifier(Modifier::ITALIC),
            ))
        } else {
            let skip = (self.cursor + 1).saturating_sub(width);
            Line::from(
                self.value
                    .chars()
                    .skip(skip)
                    .take(width)
                    .map(|ch| if self.secret { '•' } else { ch })
                    .collect::<String>(),
            )
        };
        frame.render_widget(line.style(Style::default()), area);
        if focused {
            let column = self.cursor.min(width.saturating_sub(1));
            frame.set_cursor_position((area.x + column as u16, area.y));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(input: &mut TextInput, code: KeyCode) {
        input.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    #[test]
    fn edits_at_the_cursor_with_multibyte_text() {
        let mut input = TextInput::new("naïve");
        press(&mut input, KeyCode::Left);
        press(&mut input, KeyCode::Left);
        press(&mut input, KeyCode::Backspace);
        assert_eq!(input.value(), "nave");
        press(&mut input, KeyCode::Char('i'));
        assert_eq!(input.value(), "naive");
        press(&mut input, KeyCode::Home);
        press(&mut input, KeyCode::Delete);
        assert_eq!(input.value(), "aive");
    }

    #[test]
    fn ctrl_w_deletes_the_previous_word_and_paste_drops_newlines() {
        let mut input = TextInput::new("hello big world");
        input.handle_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
        assert_eq!(input.value(), "hello big ");
        input.insert_str("there\n");
        assert_eq!(input.value(), "hello big there");
        assert!(!input.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)));
    }
}
