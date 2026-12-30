//! One-line text editing, independent of drawing. Offsets are UTF-8 bytes.

#[derive(Debug, Default, Clone)]
pub struct Edit {
    text: String,
    cursor: usize,
    anchor: usize,
}

const DOT: &str = "•";

/// Marks are part of the letter before them, so the caret skips over them.
fn is_mark(c: char) -> bool {
    matches!(c, '\u{0300}'..='\u{036F}' | '\u{064B}'..='\u{065F}' | '\u{0670}' | '\u{06D6}'..='\u{06DC}' | '\u{200D}' | '\u{FE00}'..='\u{FE0F}')
}

impl Edit {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn selection(&self) -> std::ops::Range<usize> {
        self.cursor.min(self.anchor)..self.cursor.max(self.anchor)
    }

    pub fn selected(&self) -> &str {
        &self.text[self.selection()]
    }

    pub fn set(&mut self, text: &str) {
        text.clone_into(&mut self.text);
        self.cursor = self.text.len();
        self.anchor = self.cursor;
    }

    pub fn select_all(&mut self) {
        (self.anchor, self.cursor) = (0, self.text.len());
    }

    /// Replace the selection. Newlines become spaces: this is a single line.
    pub fn insert(&mut self, text: &str) {
        let clean: String = text
            .chars()
            .map(|c| if c.is_whitespace() { ' ' } else { c })
            .filter(|c| !c.is_control())
            .collect();
        let range = self.selection();
        self.cursor = range.start + clean.len();
        self.anchor = self.cursor;
        self.text.replace_range(range, &clean);
    }

    /// The same with a dot for every letter, for passwords.
    pub fn masked(&self) -> Self {
        let dots = |end: usize| self.text[..end].chars().count() * DOT.len();
        Self {
            text: DOT.repeat(self.text.chars().count()),
            cursor: dots(self.cursor),
            anchor: dots(self.anchor),
        }
    }

    /// A place in [`Self::masked`] as a place in this text.
    pub fn unmasked(&self, at: usize) -> usize {
        self.text.char_indices().nth(at / DOT.len()).map_or(self.text.len(), |(i, _)| i)
    }

    pub fn move_to(&mut self, position: usize, extend: bool) {
        self.cursor = self.text.floor_char_boundary(position);
        if !extend {
            self.anchor = self.cursor;
        }
    }

    fn previous(&self) -> usize {
        let before = self.text[..self.cursor].char_indices().rev();
        before.into_iter().find(|&(_, c)| !is_mark(c)).map_or(0, |(i, _)| i)
    }

    fn next(&self) -> usize {
        let mut after = self.text[self.cursor..].char_indices().skip(1);
        after.find(|&(_, c)| !is_mark(c)).map_or(self.text.len(), |(i, _)| self.cursor + i)
    }

    fn previous_word(&self) -> usize {
        let before = self.text[..self.cursor].trim_end();
        before.rfind(char::is_whitespace).map_or(0, |i| i + 1)
    }

    fn next_word(&self) -> usize {
        let after = &self.text[self.cursor..];
        let word_end = after.find(char::is_whitespace).unwrap_or(after.len());
        let gap = after[word_end..].len() - after[word_end..].trim_start().len();
        self.cursor + word_end + gap
    }

    /// Move in logical order: `forward` is towards the end of the text.
    pub fn step(&mut self, forward: bool, word: bool, extend: bool) {
        let range = self.selection();
        let target = match (forward, word) {
            // Without Shift, an arrow first collapses the selection to that side.
            (true, false) if !extend && !range.is_empty() => range.end,
            (false, false) if !extend && !range.is_empty() => range.start,
            (true, false) => self.next(),
            (false, false) => self.previous(),
            (true, true) => self.next_word(),
            (false, true) => self.previous_word(),
        };
        self.move_to(target, extend);
    }

    /// Backspace (`forward == false`) or Delete.
    pub fn delete(&mut self, forward: bool, word: bool) {
        if self.selection().is_empty() {
            self.anchor = match (forward, word) {
                (true, false) => self.next(),
                (true, true) => self.next_word(),
                (false, true) => self.previous_word(),
                // Backspace removes one mark at a time, as in other editors.
                (false, false) => self.text[..self.cursor].char_indices().next_back().map_or(0, |(i, _)| i),
            };
        }
        self.insert("");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(text: &str) -> Edit {
        let mut edit = Edit::default();
        edit.set(text);
        edit
    }

    #[test]
    fn typing_replaces_the_selection() {
        let mut e = edit("hello world");
        e.step(false, true, true);
        assert_eq!(e.selected(), "world");
        e.insert("a\nb");
        assert_eq!((e.text(), e.cursor()), ("hello a b", 9));
    }

    #[test]
    fn arabic_movement_and_deletion() {
        let mut e = edit("كِتاب");
        e.move_to(0, false);
        e.step(true, false, false);
        assert_eq!(e.cursor(), "كِ".len());
        e.step(false, false, false);
        assert_eq!(e.cursor(), 0);
        e.move_to("كِ".len(), false);
        e.delete(false, false);
        assert_eq!(e.text(), "كتاب");
    }

    #[test]
    fn word_deletion_and_bounds() {
        let mut e = edit("one two  ");
        e.delete(false, true);
        assert_eq!(e.text(), "one ");
        e.delete(false, true);
        e.delete(false, false);
        e.delete(true, true);
        assert_eq!(e.text(), "");
        e.step(true, false, false);
        e.step(false, true, false);
        assert_eq!(e.cursor(), 0);
    }

    #[test]
    fn passwords_show_dots() {
        let mut e = edit("aسb");
        e.step(false, false, false);
        let masked = e.masked();
        assert_eq!((masked.text(), masked.cursor()), ("•••", 6));
        assert_eq!((e.unmasked(3), e.unmasked(6), e.unmasked(9)), (1, 3, 4));
    }

    #[test]
    fn arrows_collapse_a_selection() {
        let mut e = edit("abc");
        e.select_all();
        e.step(false, false, false);
        assert_eq!((e.cursor(), e.selected()), (0, ""));
        e.move_to(999, false);
        assert_eq!(e.cursor(), 3);
    }
}
