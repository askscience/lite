//! What a key press does to the text: the word being typed, the suggestion that
//! goes in its place, autocorrect on space and taking it back, the words worth
//! learning (LiteAura's `keyboard.js` and `keyboardSuggest.js`, without a DOM).
//!
//! The field itself belongs to another program. When that program says what is
//! before the caret ([`Typist::caret`]) the word is read from there; otherwise
//! it is what was typed since the last [`Typist::reset`].

use std::collections::HashSet;

/// What is known about the field typed into.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Field {
    /// The program does not say what the field is. It may be a password or a
    /// terminal: words are suggested, but nothing is corrected or learned.
    #[default]
    Unknown,
    /// Plain text.
    Prose,
    /// A password, an address, a number, a terminal: no suggestions at all.
    Private,
}

/// An edit of the field: remove `back` characters before the caret, then type
/// `text`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Edit {
    pub back: usize,
    pub text: String,
    /// A word to count as used.
    pub learn: Option<String>,
}

/// The engine's answer for one word.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Suggested {
    pub word: String,
    /// Best first.
    pub items: Vec<String>,
    pub autocorrect: Option<String>,
}

#[derive(Default)]
pub struct Typist {
    word: String,
    pub field: Field,
    /// Space puts the correction in (the user's setting).
    pub autocorrect: bool,
    suggested: Option<Suggested>,
    /// An autocorrect Backspace can still take back: (typed, put in).
    undo: Option<(String, String)>,
    /// Words taken back from autocorrect: left alone from then on.
    kept: HashSet<String>,
}

/// The letters right before `caret` (a byte offset in `text`). An apostrophe
/// ends a word ("dell'" then "acqua").
pub fn word_before(text: &str, caret: usize) -> &str {
    let mut end = caret.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let before = &text[..end];
    let start = before.char_indices().rev().take_while(|(_, c)| c.is_alphabetic()).last().map_or(end, |(i, _)| i);
    &before[start..]
}

impl Typist {
    /// The word being typed.
    pub fn word(&self) -> &str {
        &self.word
    }

    /// The caret may be anywhere now: start over.
    pub fn reset(&mut self) {
        self.word.clear();
        self.undo = None;
        self.suggested = None;
    }

    /// The program told what is around the caret. True when the word changed.
    pub fn caret(&mut self, text: &str, cursor: usize, anchor: usize) -> bool {
        let word = if cursor == anchor { word_before(text, cursor) } else { "" };
        // The correction can be taken back only while it is right before the caret.
        if let Some((_, put)) = &self.undo {
            let head = text.get(..cursor.min(text.len())).unwrap_or("");
            if !head.strip_suffix(' ').is_some_and(|h| h.ends_with(put.as_str())) && !head.ends_with(put.as_str()) {
                self.undo = None;
            }
        }
        if word == self.word {
            return false;
        }
        self.word = word.to_string();
        true
    }

    pub fn suggested(&mut self, s: Suggested) {
        self.suggested = Some(s);
    }

    /// The answer for the word as it is now.
    fn fresh(&self) -> Option<&Suggested> {
        self.suggested.as_ref().filter(|s| !self.word.is_empty() && s.word == self.word && self.field != Field::Private)
    }

    /// What space would put in place of the word.
    fn fix(&self) -> Option<&str> {
        if self.field != Field::Prose || !self.autocorrect || self.kept.contains(&self.word.to_lowercase()) {
            return None;
        }
        self.fresh()?.autocorrect.as_deref().filter(|a| *a != self.word)
    }

    /// The strip as on a phone: the best suggestion in the middle, the second on
    /// the left, the third on the right; and whether space puts the middle one in.
    pub fn strip(&self) -> ([&str; 3], bool) {
        let Some(s) = self.fresh() else { return ([""; 3], false) };
        let at = |i: usize| s.items.get(i).map_or("", String::as_str);
        ([at(1), at(0), at(2)], !at(0).is_empty() && self.fix() == Some(at(0)))
    }

    fn learnt(&self, word: &str) -> Option<String> {
        (self.field == Field::Prose && word.chars().count() >= 2).then(|| word.to_string())
    }

    /// A letter, a digit or a sign.
    pub fn text(&mut self, k: &str) -> Edit {
        self.undo = None;
        let mut learn = None;
        if k.chars().all(char::is_alphabetic) {
            self.word.push_str(k);
        } else {
            // Punctuation ends a word like a space, without correcting it.
            learn = self.learnt(&self.word);
            self.word.clear();
        }
        Edit { back: 0, text: k.to_string(), learn }
    }

    pub fn space(&mut self) -> Edit {
        let fix = self.fix().map(str::to_string);
        self.undo = None;
        let typed = std::mem::take(&mut self.word);
        match fix {
            Some(fix) => {
                let e = Edit { back: typed.chars().count(), text: format!("{fix} "), learn: None };
                self.undo = Some((typed, fix));
                e
            }
            None => Edit { back: 0, text: " ".into(), learn: self.learnt(&typed) },
        }
    }

    /// Enter (the caller sends the key itself): the word it ends.
    pub fn enter(&mut self) -> Option<String> {
        self.undo = None;
        let typed = std::mem::take(&mut self.word);
        self.learnt(&typed)
    }

    pub fn backspace(&mut self) -> Edit {
        if let Some((typed, put)) = self.undo.take() {
            // The typed word comes back, and is never corrected again.
            self.kept.insert(typed.to_lowercase());
            self.word = typed.clone();
            return Edit { back: put.chars().count() + 1, learn: self.learnt(&typed), text: typed };
        }
        self.word.pop();
        Edit { back: 1, ..Edit::default() }
    }

    /// A tap on the strip: the word being typed becomes `word`.
    pub fn pick(&mut self, word: &str) -> Edit {
        self.undo = None;
        let typed = std::mem::take(&mut self.word);
        Edit { back: typed.chars().count(), text: format!("{word} "), learn: self.learnt(word) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(field: Field, word: &str) -> Typist {
        let mut t = Typist { field, autocorrect: true, ..Typist::default() };
        for c in word.chars() {
            t.text(&c.to_string());
        }
        t
    }

    fn answer(word: &str, items: &[&str], fix: Option<&str>) -> Suggested {
        Suggested { word: word.into(), items: items.iter().map(|s| s.to_string()).collect(), autocorrect: fix.map(Into::into) }
    }

    #[test]
    fn the_word_before_the_caret() {
        assert_eq!(word_before("ciao cas", 8), "cas");
        assert_eq!(word_before("ciao cas", 4), "ciao");
        assert_eq!(word_before("dell'acq", 8), "acq");
        assert_eq!(word_before("dell'", 5), "");
        assert_eq!(word_before("perché", 7), "perché");
        assert_eq!(word_before("perché", 6), "perch", "never cut inside a letter");
        assert_eq!(word_before("", 9), "");
    }

    #[test]
    fn best_in_the_middle_and_only_for_this_word() {
        let mut t = typed(Field::Prose, "cas");
        t.suggested(answer("cas", &["casa", "caso", "casi"], None));
        assert_eq!(t.strip(), (["caso", "casa", "casi"], false));
        t.text("t");
        assert_eq!(t.strip(), ([""; 3], false), "an answer for an older word is not shown");
    }

    #[test]
    fn space_corrects_and_backspace_takes_it_back() {
        let mut t = typed(Field::Prose, "grazei");
        t.suggested(answer("grazei", &["grazie"], Some("grazie")));
        assert!(t.strip().1);
        assert_eq!(t.space(), Edit { back: 6, text: "grazie ".into(), learn: None });
        assert_eq!(t.backspace(), Edit { back: 7, text: "grazei".into(), learn: Some("grazei".into()) });
        assert_eq!(t.word(), "grazei");
        // Never corrected again.
        t.suggested(answer("grazei", &["grazie"], Some("grazie")));
        assert!(!t.strip().1);
        assert_eq!(t.space(), Edit { back: 0, text: " ".into(), learn: Some("grazei".into()) });
    }

    #[test]
    fn an_unknown_field_is_neither_corrected_nor_learned() {
        let mut t = typed(Field::Unknown, "grazei");
        t.suggested(answer("grazei", &["grazie"], Some("grazie")));
        assert_eq!(t.strip(), (["", "grazie", ""], false));
        assert_eq!(t.space(), Edit { back: 0, text: " ".into(), learn: None });
        let mut t = typed(Field::Unknown, "secret");
        assert_eq!(t.enter(), None);
        assert_eq!(t.pick("casa").learn, None);
    }

    #[test]
    fn a_private_field_shows_nothing() {
        let mut t = typed(Field::Private, "cas");
        t.suggested(answer("cas", &["casa"], Some("casa")));
        assert_eq!(t.strip(), ([""; 3], false));
        assert_eq!(t.space().learn, None);
    }

    #[test]
    fn picking_replaces_the_word() {
        let mut t = typed(Field::Prose, "perch");
        assert_eq!(t.pick("perché"), Edit { back: 5, text: "perché ".into(), learn: Some("perché".into()) });
        assert_eq!(t.word(), "");
    }

    #[test]
    fn signs_end_a_word() {
        let mut t = typed(Field::Prose, "ciao");
        assert_eq!(t.text(",").learn.as_deref(), Some("ciao"));
        assert_eq!(t.word(), "");
        let mut t = typed(Field::Prose, "a");
        assert_eq!(t.text(".").learn, None, "one letter teaches nothing");
    }

    #[test]
    fn the_programs_text_wins() {
        let mut t = typed(Field::Prose, "xx");
        assert!(t.caret("la mia cas", 10, 10));
        assert_eq!(t.word(), "cas");
        assert!(t.caret("la mia cas", 10, 3), "a selection has no word");
        assert_eq!(t.word(), "");
        // A caret moved away from the correction: Backspace is just Backspace.
        let mut t = typed(Field::Prose, "grazei");
        t.suggested(answer("grazei", &["grazie"], Some("grazie")));
        t.space();
        t.caret("grazie ", 7, 7);
        assert!(t.undo.is_some());
        t.caret("grazie ", 0, 0);
        assert_eq!(t.backspace().back, 1);
    }
}
