//! Fuzzy ranking on top of `nucleo-matcher`, with Arabic letter folding.

use std::borrow::Cow;

use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

/// Letters people routinely type interchangeably in Arabic, and marks that are
/// normally left out. `None` drops the character.
fn fold_char(c: char) -> Option<char> {
    match c {
        'أ' | 'إ' | 'آ' | 'ٱ' => Some('ا'),
        'ى' | 'ی' => Some('ي'),
        'ة' => Some('ه'),
        'ک' => Some('ك'),
        // Tashkeel, superscript alef and tatweel
        '\u{064B}'..='\u{065F}' | '\u{0670}' | '\u{0640}' => None,
        _ => Some(c),
    }
}

pub fn fold(text: &str) -> Cow<'_, str> {
    if text.is_ascii() || text.chars().all(|c| fold_char(c) == Some(c)) {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(text.chars().filter_map(fold_char).collect())
    }
}

/// Scores names against one query. Cheap to clone per worker thread.
#[derive(Clone)]
pub struct Ranker {
    pattern: Pattern,
    needle: String,
    /// Below this the match is scattered letters rather than something typed.
    minimum: u32,
    matcher: Matcher,
    buffer: Vec<char>,
}

impl Ranker {
    pub fn new(query: &str) -> Self {
        let needle = fold(query.trim()).to_lowercase();
        let letters = needle.chars().filter(|c| !c.is_whitespace()).count() as u32;
        Self {
            pattern: Pattern::new(&needle, CaseMatching::Ignore, Normalization::Smart, AtomKind::Fuzzy),
            minimum: letters * 14,
            needle,
            matcher: Matcher::new(Config::DEFAULT),
            buffer: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.needle.is_empty()
    }

    /// Higher is better; `None` means no match. An empty query matches all.
    pub fn score(&mut self, name: &str) -> Option<u32> {
        if self.is_empty() {
            return Some(0);
        }
        let folded = fold(name);
        let base = self.pattern.score(Utf32Str::new(&folded, &mut self.buffer), &mut self.matcher)?;
        if base < self.minimum {
            return None;
        }
        Some(base + self.literal_bonus(&folded))
    }

    /// Score another name for something, which only counts from the start of one
    /// of its words. The Arabic article is optional.
    pub fn keyword(&self, keyword: &str) -> Option<u32> {
        if self.is_empty() {
            return None;
        }
        let keyword = fold(keyword).to_lowercase();
        let bare =
            |text: &'_ str| text.strip_prefix("ال").filter(|t| !t.is_empty()).unwrap_or(text).to_owned();
        let best = |keyword: &str, needle: &str| {
            if keyword == needle {
                Some(140)
            } else if keyword.starts_with(needle) {
                Some(85)
            } else {
                keyword.split(' ').skip(1).any(|w| w.starts_with(needle)).then_some(60)
            }
        };
        let place = best(&keyword, &self.needle).or_else(|| {
            let words: Vec<String> = keyword.split(' ').map(bare).collect();
            best(&words.join(" "), &bare(&self.needle))
        })?;
        Some(place + self.minimum / 14 * 24)
    }

    /// The words of a query that has several.
    pub fn words(&self) -> Vec<&str> {
        let words: Vec<&str> = self.needle.split_whitespace().take(8).collect();
        if words.len() > 1 { words } else { Vec::new() }
    }

    /// Reward names that literally contain the query: exact, then prefix, then
    /// start-of-word, then anywhere. Shorter names win ties.
    fn literal_bonus(&self, folded: &str) -> u32 {
        let lower = folded.to_lowercase();
        let stem = lower.rsplit_once('.').map_or(lower.as_str(), |(stem, _)| stem);
        let literal = if lower == self.needle || stem == self.needle {
            120
        } else if lower.starts_with(&self.needle) {
            70
        } else if let Some(at) = lower.find(&self.needle) {
            let at_word = lower[..at].chars().next_back().is_some_and(|c| !c.is_alphanumeric());
            if at_word { 45 } else { 25 }
        } else {
            0
        };
        literal + 20u32.saturating_sub(lower.chars().count() as u32 / 4)
    }

    /// Character positions in the *original* name that matched.
    pub fn highlight(&mut self, name: &str) -> Vec<u32> {
        if self.is_empty() {
            return Vec::new();
        }
        let folded = fold(name);
        let mut indices = Vec::new();
        let text = Utf32Str::new(&folded, &mut self.buffer);
        if self.pattern.indices(text, &mut self.matcher, &mut indices).is_none() {
            indices.clear();
            let lower: Vec<char> = folded.chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect();
            for word in self.words() {
                let word: Vec<char> = word.chars().collect();
                if let Some(at) = lower.windows(word.len()).position(|w| w == word) {
                    indices.extend(at as u32..(at + word.len()) as u32);
                }
            }
        }
        indices.sort_unstable();
        indices.dedup();
        if matches!(folded, Cow::Owned(_)) {
            // Folding drops marks, so map back through the characters it kept.
            let kept: Vec<u32> =
                (0u32..).zip(name.chars()).filter(|(_, c)| fold_char(*c).is_some()).map(|(i, _)| i).collect();
            indices = indices.iter().filter_map(|&i| kept.get(i as usize).copied()).collect();
        }
        indices
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order<'a>(query: &str, names: &[&'a str]) -> Vec<&'a str> {
        let mut ranker = Ranker::new(query);
        let mut scored: Vec<_> = names.iter().filter_map(|n| ranker.score(n).map(|s| (s, *n))).collect();
        scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        scored.into_iter().map(|(_, n)| n).collect()
    }

    #[test]
    fn exact_beats_prefix_beats_word_beats_scattered() {
        let ranked =
            order("report", &["r-e-p-o-r-t.txt", "annual report.pdf", "reporting.docx", "Report.pdf"]);
        assert_eq!(ranked[..3], ["Report.pdf", "reporting.docx", "annual report.pdf"]);
    }

    #[test]
    fn abbreviations_match() {
        assert_eq!(order("vsc", &["Visual Studio Code", "Notepad"]), ["Visual Studio Code"]);
    }

    #[test]
    fn scattered_letters_are_rejected() {
        assert!(order("invoice", &["mainframe solver topic notes.md"]).is_empty());
    }

    #[test]
    fn words_match_in_any_order() {
        assert_eq!(order("2026 budget", &["Budget Q1 2026.xlsx", "Budget.xlsx"]), ["Budget Q1 2026.xlsx"]);
    }

    #[test]
    fn arabic_variants_match() {
        assert_eq!(order("احمد", &["أحمد.docx"]), ["أحمد.docx"]);
        assert_eq!(order("مدرسة", &["المدرسه"]), ["المدرسه"]);
        assert_eq!(order("كتاب", &["كِتَابٌ.pdf"]), ["كِتَابٌ.pdf"]);
    }

    #[test]
    fn keywords_match_from_word_starts() {
        let score = |query: &str, keyword| Ranker::new(query).keyword(keyword);
        assert!(score("cmd", "cmd") > score("cm", "cmd"));
        assert!(score("line", "command line").is_some());
        assert!(score("الاعدادات", "إعدادات").is_some());
        assert_eq!(score("mand", "command line"), None);
        assert_eq!(score("", "cmd"), None);
    }

    #[test]
    fn highlight_maps_back_over_dropped_marks() {
        // ك ِ ت : the kasra at index 1 is folded away
        assert_eq!(Ranker::new("كت").highlight("كِتاب"), [0, 2]);
        assert_eq!(Ranker::new("ab").highlight("xab"), [1, 2]);
    }
}
