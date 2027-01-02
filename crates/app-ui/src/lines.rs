//! Text of several lines: a value of a database, or statements. Each line is an
//! [`Edit`], and keys go to the one with the caret.

use eframe::egui::{Key, Modifiers};

use crate::desk::edit_key;
use crate::edit::Edit;

#[derive(Debug, Clone)]
pub struct Lines {
    rows: Vec<Edit>,
    at: usize,
    /// Everything is selected; the next letter replaces it.
    is_all: bool,
    /// How the lines ended.
    end: &'static str,
    pub scroll: f32,
}

fn row(text: &str) -> Edit {
    let mut edit = Edit::default();
    edit.set(text);
    edit
}

impl Lines {
    pub fn new(text: &str) -> Self {
        let end = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let rows: Vec<Edit> = text.split('\n').map(|l| row(l.strip_suffix('\r').unwrap_or(l))).collect();
        Self { at: rows.len() - 1, rows, is_all: false, end, scroll: 0.0 }
    }

    pub fn text(&self) -> String {
        self.rows.iter().map(Edit::text).collect::<Vec<_>>().join(self.end)
    }

    pub fn rows(&mut self) -> &mut [Edit] {
        &mut self.rows
    }

    pub fn at(&self) -> usize {
        self.at
    }

    pub fn is_all(&self) -> bool {
        self.is_all
    }

    pub fn select_all(&mut self) {
        self.is_all = true;
    }

    pub fn select_line(&mut self, at: usize) {
        (self.at, self.is_all) = (at.min(self.rows.len() - 1), false);
    }

    /// What Ctrl+C takes: the selection, or everything.
    pub fn selected(&self) -> String {
        let selected = self.rows[self.at].selected();
        if self.is_all || selected.is_empty() { self.text() } else { selected.to_owned() }
    }

    fn clear_if_all(&mut self) -> bool {
        if std::mem::take(&mut self.is_all) {
            (self.rows, self.at) = (vec![Edit::default()], 0);
            return true;
        }
        false
    }

    pub fn insert(&mut self, text: &str) {
        self.clear_if_all();
        for (index, part) in text.split('\n').enumerate() {
            if index > 0 {
                self.split();
            }
            self.rows[self.at].insert(part.strip_suffix('\r').unwrap_or(part));
        }
    }

    fn split(&mut self) {
        self.rows[self.at].insert("");
        let line = &mut self.rows[self.at];
        let (cursor, text) = (line.cursor(), line.text().to_owned());
        line.set(&text[..cursor]);
        let mut next = row(&text[cursor..]);
        next.move_to(0, false);
        self.at += 1;
        self.rows.insert(self.at, next);
    }

    fn join(&mut self, first: usize) {
        let second = self.rows.remove(first + 1);
        let start = self.rows[first].text().len();
        let text = self.rows[first].text().to_owned() + second.text();
        self.rows[first].set(&text);
        self.rows[first].move_to(start, false);
        self.at = first;
    }

    pub fn key(&mut self, key: Key, modifiers: Modifiers) {
        let line = &self.rows[self.at];
        let (cursor, length, is_free) = (line.cursor(), line.text().len(), line.selection().is_empty());
        if matches!(key, Key::Backspace | Key::Delete) && self.clear_if_all() {
            return;
        }
        match key {
            Key::A if modifiers.ctrl => {
                self.is_all = true;
                return;
            }
            Key::Enter => {
                self.clear_if_all();
                self.split();
            }
            Key::ArrowUp | Key::ArrowDown => {
                let next = if key == Key::ArrowUp { self.at.checked_sub(1) } else { Some(self.at + 1) };
                if let Some(next) = next.filter(|n| *n < self.rows.len()) {
                    self.at = next;
                    self.rows[next].move_to(cursor, false);
                }
            }
            Key::Backspace if cursor == 0 && is_free && self.at > 0 => self.join(self.at - 1),
            Key::Delete if cursor == length && is_free && self.at + 1 < self.rows.len() => self.join(self.at),
            _ => {
                edit_key(&mut self.rows[self.at], key, modifiers);
            }
        }
        self.is_all = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_split_and_joined() {
        let plain = Modifiers::default();
        let mut lines = Lines::new("one\r\ntwo");
        assert_eq!((lines.text().as_str(), lines.at()), ("one\r\ntwo", 1));
        lines.key(Key::Home, plain);
        lines.key(Key::Backspace, plain);
        assert_eq!((lines.text().as_str(), lines.at()), ("onetwo", 0));
        lines.key(Key::Enter, plain);
        assert_eq!(lines.text(), "one\r\ntwo");
        lines.key(Key::ArrowUp, plain);
        lines.key(Key::End, plain);
        lines.insert("!\nسطر\n");
        assert_eq!((lines.text().as_str(), lines.at()), ("one!\r\nسطر\r\n\r\ntwo", 2));
        lines.key(Key::Delete, plain);
        assert_eq!(lines.text(), "one!\r\nسطر\r\ntwo");
        lines.key(Key::A, Modifiers::CTRL);
        assert_eq!(lines.selected(), lines.text());
        lines.insert("x");
        assert_eq!((lines.text().as_str(), lines.selected().as_str()), ("x", "x"));
        lines.key(Key::A, Modifiers::CTRL);
        lines.key(Key::Delete, plain);
        assert_eq!(lines.text(), "");
    }
}
