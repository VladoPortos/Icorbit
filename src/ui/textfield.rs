//! Single-line edit state. Positions are char indices (not bytes).

pub const MAX_LEN: usize = 120;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextField {
    chars: Vec<char>,
    caret: usize,
    anchor: Option<usize>,
}

impl TextField {
    pub fn text(&self) -> String {
        self.chars.iter().collect()
    }
    pub fn caret(&self) -> usize {
        self.caret
    }
    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }
    pub fn clear(&mut self) {
        *self = Self::default();
    }
    pub fn set(&mut self, s: &str) {
        self.clear();
        self.insert_str(s);
    }

    /// Selected range `(start, end)`, if any.
    pub fn selection(&self) -> Option<(usize, usize)> {
        let a = self.anchor?;
        (a != self.caret).then(|| (a.min(self.caret), a.max(self.caret)))
    }

    pub fn set_selection(&mut self, anchor: usize, caret: usize) {
        self.caret = caret.min(self.chars.len());
        self.anchor = Some(anchor.min(self.chars.len()));
    }

    fn delete_selection(&mut self) -> bool {
        let Some((s, e)) = self.selection() else {
            self.anchor = None;
            return false;
        };
        self.chars.drain(s..e);
        self.caret = s;
        self.anchor = None;
        true
    }

    pub fn insert(&mut self, c: char) {
        if c.is_control() {
            return;
        }
        self.delete_selection();
        if self.chars.len() >= MAX_LEN {
            return;
        }
        self.chars.insert(self.caret, c);
        self.caret += 1;
    }

    pub fn insert_str(&mut self, s: &str) {
        s.chars().for_each(|c| self.insert(c));
    }

    pub fn backspace(&mut self) {
        if !self.delete_selection() && self.caret > 0 {
            self.caret -= 1;
            self.chars.remove(self.caret);
        }
    }

    pub fn delete(&mut self) {
        if !self.delete_selection() && self.caret < self.chars.len() {
            self.chars.remove(self.caret);
        }
    }

    /// Ctrl+Backspace: delete back to the previous word start.
    pub fn delete_word_back(&mut self) {
        if self.delete_selection() {
            return;
        }
        let mut i = self.caret;
        while i > 0 && self.chars[i - 1].is_whitespace() {
            i -= 1;
        }
        while i > 0 && !self.chars[i - 1].is_whitespace() {
            i -= 1;
        }
        self.chars.drain(i..self.caret);
        self.caret = i;
    }

    fn move_to(&mut self, pos: usize, extend: bool) {
        if extend {
            self.anchor.get_or_insert(self.caret);
        } else {
            self.anchor = None;
        }
        self.caret = pos.min(self.chars.len());
    }

    pub fn left(&mut self, extend: bool) {
        self.move_to(self.caret.saturating_sub(1), extend);
    }
    pub fn right(&mut self, extend: bool) {
        self.move_to(self.caret + 1, extend);
    }
    pub fn home(&mut self) {
        self.move_to(0, false);
    }
    pub fn end(&mut self) {
        self.move_to(self.chars.len(), false);
    }
    pub fn select_all(&mut self) {
        self.anchor = Some(0);
        self.caret = self.chars.len();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tf(s: &str) -> TextField {
        let mut t = TextField::default();
        t.insert_str(s);
        t
    }

    #[test]
    fn textfield_editing_ops() {
        let mut t = tf("héllo");
        assert_eq!(t.caret(), 5);
        t.backspace();
        assert_eq!(t.text(), "héll");
        t.home();
        t.insert('X');
        assert_eq!(t.text(), "Xhéll");
        t.end();
        t.left(false);
        t.delete();
        assert_eq!(t.text(), "Xhél");
        t.select_all();
        t.insert('a');
        assert_eq!(t.text(), "a");
        let mut t = tf("unity hub");
        t.delete_word_back();
        assert_eq!(t.text(), "unity ");
        t.delete_word_back();
        assert_eq!(t.text(), "");
        let mut t = tf("abc");
        t.left(true);
        t.left(true);
        assert_eq!(t.selection(), Some((1, 3)));
        t.backspace();
        assert_eq!(t.text(), "a");
        t.insert_str("b\r\n\tc");
        assert_eq!(t.text(), "abc", "control characters are dropped");
        t.clear();
        assert!(t.is_empty() && t.caret() == 0);
    }

    #[test]
    fn length_is_capped() {
        let mut t = TextField::default();
        t.insert_str(&"x".repeat(1000));
        assert_eq!(t.text().chars().count(), MAX_LEN);
    }
}
