//! Word suggestions for the virtual keyboard.
//!
//! A [`Lexicon`] is one language's word list (word → frequency) held as an
//! `fst::Map`: a compact, sorted automaton that answers "every word starting
//! with `cas`" and "every word within one or two edits of `csa`" in well under
//! a millisecond. [`Lexicon::suggest`] merges three kinds of candidates for the
//! word being typed and ranks them:
//!
//! - **completions**: words that start with what was typed (`cas` → `casa`);
//! - **corrections**: whole words a typo or two away (`csa` → `casa`), where a
//!   slip onto a neighbouring key costs less than any other edit;
//! - **typo completions**: completions of a corrected prefix (`csaa` → `casale`),
//!   only for prefixes long enough to mean something.
//!
//! The score is the word's log frequency, plus what the user's own typing
//! taught (`user` counts), minus a cost per edit. When the typed word is not a
//! word at all and the best candidate is a cheap correction that clearly leads,
//! it is offered as the `autocorrect` the keyboard applies on space.

use std::collections::HashMap;

use fst::automaton::{Automaton, Levenshtein, Str};
use fst::{IntoStreamer, Map, MapBuilder, Streamer};
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

/// How many suggestions the keyboard strip shows.
pub const STRIP: usize = 3;

/// Per-edit cost, in log-frequency units (e ≈ 2.7× rarer per unit).
const EDIT_COST: f32 = 3.2;
/// A substitution onto a neighbouring key: a slip, not a different word.
const NEIGHBOUR_COST: f32 = 0.45;
/// A completion is a guess at the rest of the word: it must be a little more
/// frequent than the word typed so far to beat it.
const COMPLETION_COST: f32 = 0.6;
/// The typed word itself, when it is a word: kept visible and preferred.
const EXACT_BONUS: f32 = 3.0;
/// Weight of the user's own uses of a word.
const USER_WEIGHT: f32 = 1.6;
/// An accent slip typed exactly gives up the exact-word bonus and this much.
const SLIP_COST: f32 = 1.0;
/// Frequency one use of a word only the user knows is worth.
const USER_ONLY_FREQ: u64 = 2000;
/// While the letters typed start real words, they are probably right: a
/// different whole word (fre → are, bre → be) has to beat the completions by
/// this much more.
const LIVE_PREFIX_COST: f32 = 2.5;
/// Words this long are completed, not corrected.
const LONG: usize = 26;
/// Autocorrect needs this much score over the runner-up.
const AUTOCORRECT_MARGIN: f32 = 1.0;

/// A missing or different accent: nearly the same letter.
const ACCENT_COST: f32 = 0.1;
/// QWERTY rows (the Italian layout adds è and ù at the ends).
const ROWS: [&str; 3] = ["qwertyuiopè", "asdfghjklù", "zxcvbnm"];

pub struct Lexicon {
    /// word → frequency.
    map: Map<Vec<u8>>,
    /// The same words without accents, written in `alphabet` codes → index
    /// into `groups`. Every search runs here: typing without accents finds
    /// the accented word (perche → perché, zolw → żółw), and the automata
    /// only ever see one byte per letter, whatever the script.
    folded: Map<Vec<u8>>,
    /// The words sharing one folded spelling (papa, papà), as a range of
    /// `entries`.
    groups: Vec<(u32, u32)>,
    entries: Vec<Entry>,
    /// Every word's letters, end to end: one allocation for them all.
    letters: String,
    /// Folded letter → its one-byte code (printable ASCII).
    alphabet: HashMap<char, u8>,
}

/// A word of the list: where it is in `Lexicon::letters`, how often it is used.
#[derive(Clone, Copy)]
struct Entry {
    at: u32,
    len: u32,
    freq: u64,
    /// It has accents (another folded spelling).
    accented: bool,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Suggestions {
    /// Best first, at most [`STRIP`].
    pub items: Vec<String>,
    /// The word to put in place of the typed one when space is pressed.
    pub autocorrect: Option<String>,
    /// The typed word is a word (in the list or taught by the user).
    pub known: bool,
}

fn build_map<'a>(entries: impl Iterator<Item = (&'a str, u64)>) -> Map<Vec<u8>> {
    let mut builder = MapBuilder::memory();
    for (k, v) in entries {
        // Callers pass sorted, unique keys, so insert cannot fail.
        let _ = builder.insert(k, v);
    }
    let bytes = builder.into_inner().unwrap_or_default();
    Map::new(bytes).unwrap_or_default()
}

/// First code of the alphabet; codes run through printable ASCII.
const CODE_FIRST: u8 = 0x21;
const CODE_LAST: u8 = 0x7e;
/// A typed letter the language does not have: never matches, costs an edit.
const CODE_FOREIGN: char = ' ';

impl Lexicon {
    /// Build from lines of `word frequency`.
    pub fn from_list(text: &str) -> Lexicon {
        Lexicon::from_words(
            text.lines()
                .filter_map(|line| {
                    let mut it = line.split_whitespace();
                    Some((it.next()?.to_string(), it.next()?.parse::<u64>().ok()?))
                })
                .collect(),
        )
    }

    /// Build from `(word, frequency)` pairs. Words are lower-cased; a word
    /// listed twice keeps its higher count.
    pub fn from_words(words: Vec<(String, u64)>) -> Lexicon {
        let mut words: Vec<(String, u64)> = words.into_iter().map(|(w, f)| (w.to_lowercase(), f)).collect();
        words.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
        words.dedup_by(|a, b| a.0 == b.0);

        let map = build_map(words.iter().map(|(w, f)| (w.as_str(), *f)));
        Lexicon::with_map(map)
    }

    /// Rebuild from the bytes [`Lexicon::fst_bytes`] gave (a word list saved
    /// on disk).
    pub fn from_fst_bytes(bytes: Vec<u8>) -> Result<Lexicon, String> {
        Ok(Lexicon::with_map(Map::new(bytes).map_err(|e| e.to_string())?))
    }

    /// Everything else a lexicon holds, from its word → frequency map. A few
    /// growing buffers and no allocation per word: this runs each time the
    /// keyboard opens, also on machines with a slow allocator (musl).
    fn with_map(map: Map<Vec<u8>>) -> Lexicon {
        let mut letters = String::new();
        let mut entries: Vec<Entry> = Vec::with_capacity(map.len());
        // The folded words, end to end, and where each one ends.
        let mut folded = String::new();
        let mut ends: Vec<u32> = Vec::with_capacity(map.len());
        // The alphabet, most used letters first (so they get codes when a
        // script has more letters than codes, which none of ours does).
        let mut counts: HashMap<char, u64> = HashMap::new();
        let mut ascii = [0u64; 128];
        let mut stream = map.stream();
        while let Some((k, freq)) = stream.next() {
            let w = std::str::from_utf8(k).unwrap_or_default();
            let start = folded.len();
            if w.is_ascii() {
                folded.push_str(w);
                w.bytes().for_each(|b| ascii[b as usize] += freq);
            } else {
                folded.extend(folded_chars(w));
                for c in folded[start..].chars() {
                    match c.is_ascii() {
                        true => ascii[c as usize] += freq,
                        false => *counts.entry(c).or_insert(0) += freq,
                    }
                }
            }
            entries.push(Entry { at: letters.len() as u32, len: w.len() as u32, freq, accented: folded[start..] != *w });
            letters.push_str(w);
            ends.push(folded.len() as u32);
        }
        let mut used: Vec<(char, u64)> = counts.into_iter().collect();
        used.extend(ascii.iter().enumerate().filter(|(_, n)| **n > 0).map(|(c, n)| (c as u8 as char, *n)));
        used.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let alphabet: HashMap<char, u8> = used.into_iter().zip(CODE_FIRST..=CODE_LAST).map(|((c, _), code)| (c, code)).collect();

        // The folded words in alphabet codes, then the words in their order.
        let mut codes = String::with_capacity(folded.len());
        let mut keyed: Vec<(u32, u32, u32)> = Vec::with_capacity(entries.len());
        let mut from = 0;
        for (i, &end) in ends.iter().enumerate() {
            let at = codes.len() as u32;
            codes.extend(folded[from..end as usize].chars().map(|c| alphabet.get(&c).map_or(CODE_FOREIGN, |&b| b as char)));
            keyed.push((at, codes.len() as u32, i as u32));
            from = end as usize;
        }
        let key = |k: &(u32, u32, u32)| &codes[k.0 as usize..k.1 as usize];
        keyed.sort_unstable_by(|a, b| key(a).cmp(key(b)).then(a.2.cmp(&b.2)));
        let sorted: Vec<Entry> = keyed.iter().map(|k| entries[k.2 as usize]).collect();
        let mut groups: Vec<(u32, u32)> = Vec::with_capacity(keyed.len());
        let mut keys: Vec<(&str, u64)> = Vec::with_capacity(keyed.len());
        for (i, k) in keyed.iter().enumerate() {
            match (keys.last(), groups.last_mut()) {
                (Some((last, _)), Some(g)) if *last == key(k) => g.1 = i as u32 + 1,
                _ => {
                    keys.push((key(k), groups.len() as u64));
                    groups.push((i as u32, i as u32 + 1));
                }
            }
        }
        let folded = build_map(keys.into_iter());
        letters.shrink_to_fit();
        groups.shrink_to_fit();
        Lexicon { map, folded, groups, entries: sorted, letters, alphabet }
    }

    /// The word → frequency map, to save on disk.
    pub fn fst_bytes(&self) -> &[u8] {
        self.map.as_fst().as_bytes()
    }

    /// A folded word in alphabet codes.
    fn encode(&self, folded: &str) -> String {
        folded
            .chars()
            .map(|c| self.alphabet.get(&c).map_or(CODE_FOREIGN, |&b| b as char))
            .collect()
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn freq(&self, word: &str) -> Option<u64> {
        self.map.get(word.to_lowercase())
    }

    /// Every word whose folded spelling the automaton accepts, with whether
    /// it is an accent slip: a word without accents whose accented twin is
    /// used at least a quarter as often (subtitles write "tambien" for
    /// "también", "manana" for "mañana"). A slip stays a word (never
    /// autocorrected away, since "esta" and "está" are both right) but its
    /// accented twin is offered first.
    fn each<'a, A: Automaton>(&'a self, aut: A, mut f: impl FnMut(&'a str, u64, bool)) {
        let mut stream = self.folded.search(aut).into_stream();
        while let Some((_, idx)) = stream.next() {
            let Some(&(from, to)) = self.groups.get(idx as usize) else { continue };
            let group = &self.entries[from as usize..to as usize];
            let accented = group.iter().filter(|e| e.accented).map(|e| e.freq).max().unwrap_or(0);
            for e in group {
                let slip = accented > 0 && accented.saturating_mul(4) >= e.freq && !e.accented;
                f(&self.letters[e.at as usize..(e.at + e.len) as usize], e.freq, slip);
            }
        }
    }

    /// Suggestions for `typed` (the letters before the caret). `user` maps
    /// lower-case words to how often this user typed them; words only the
    /// user knows take part too.
    pub fn suggest<'a>(&'a self, typed: &str, user: &'a HashMap<String, u32>) -> Suggestions {
        let lower = typed.to_lowercase();
        let plain = self.encode(&fold(&lower));
        let n = lower.chars().count();
        if n == 0 {
            return Suggestions { items: Vec::new(), autocorrect: None, known: false };
        }
        let known = self.map.contains_key(&lower) || user.contains_key(&lower);

        // word → (score, edit cost); the best way to reach each word wins.
        let mut best: HashMap<&'a str, (f32, f32)> = HashMap::new();
        let mut offer = |word: &'a str, freq: u64, cost: f32, extra: f32| {
            let boost = user.get(word).map_or(0.0, |&c| USER_WEIGHT * (1.0 + c as f32).ln());
            let score = (1.0 + freq as f32).ln() + boost + extra - EDIT_COST * cost;
            let slot = best.entry(word).or_insert((f32::MIN, cost));
            if score > slot.0 {
                *slot = (score, cost);
            }
        };
        let head = |w: &'a str| -> &'a str { w.char_indices().nth(n).map_or(w, |(i, _)| &w[..i]) };

        // Completions, the typed word itself included (accents aside:
        // perch → perché costs only the accent).
        let mut live_prefix = false;
        self.each(Str::new(&plain).starts_with(), |w, f, slip| {
            if w.chars().count() > n {
                live_prefix = true;
            }
            if w == lower {
                offer(w, f, 0.0, if slip { -SLIP_COST } else { EXACT_BONUS });
            } else {
                let cost = typo_cost(&lower, head(w));
                let extra = if w.chars().count() == n { 0.0 } else { -COMPLETION_COST };
                offer(w, f, cost, extra);
            }
        });

        // Corrections: whole words a few edits away. 
        // Two letters are a word being started, not a typo to fix.
        let reach = match n {
            0..=2 => 0,
            3..=4 => 1,
            // Past any word of the list a correction is noise, and its automaton slow.
            LONG.. => 0,
            _ => 2,
        };
        let doubt = if live_prefix { -LIVE_PREFIX_COST } else { 0.0 };
        let mut correction = |w: &'a str, f: u64, _slip: bool| {
            if w == lower {
                return;
            }
            let cost = typo_cost(&lower, w);
            if cost <= reach as f32 {
                offer(w, f, cost, doubt);
            }
        };
        if reach > 0 {
            if let Ok(lev) = Levenshtein::new(&plain, reach) {
                self.each(&lev, &mut correction);
            }
        }

        // Two letters typed the wrong way round count as one slip, but as two
        // edits to the automaton: search from each swapped spelling as well,
        // so a swap plus one more slip (comunqeu → comunque) stays in reach.
        if (4..LONG).contains(&n) {
            let chars: Vec<char> = plain.chars().collect();
            for i in 0..chars.len().saturating_sub(1) {
                if chars[i] == chars[i + 1] {
                    continue;
                }
                let mut swapped = chars.clone();
                swapped.swap(i, i + 1);
                let swapped: String = swapped.into_iter().collect();
                if let Ok(lev) = Levenshtein::new(&swapped, 1) {
                    self.each(&lev, &mut correction);
                }
            }
        }

        // Completions of a prefix with one typo, once the prefix says enough.
        if (4..LONG).contains(&n) {
            if let Ok(lev) = Levenshtein::new(&plain, 1) {
                self.each(lev.starts_with(), |w, f, _slip| {
                    if self.encode(&fold(w)).starts_with(&plain) {
                        return; // already a plain completion
                    }
                    let cost = typo_cost(&lower, head(w)).max(0.5);
                    offer(w, f, cost, -COMPLETION_COST);
                });
            }
        }

        // Words only this user typed.
        for (w, &c) in user {
            if w.starts_with(&lower) && !self.map.contains_key(w) {
                let extra = if *w == lower { EXACT_BONUS } else { -COMPLETION_COST };
                // Not in the list: count each use as a mid-frequency word's
                // worth, so a name typed a few times soon shows up.
                offer(w, USER_ONLY_FREQ * u64::from(c), 0.0, extra);
            }
        }

        let mut ranked: Vec<(&str, f32, f32)> =
            best.into_iter().map(|(w, (s, c))| (w, s, c)).collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));

        let autocorrect = match ranked.as_slice() {
            [first, rest @ ..] if !known && n >= 2 && first.2 > 0.0 && first.2 <= 1.1 => {
                let margin = rest.first().map_or(f32::MAX, |second| first.1 - second.1);
                (margin >= AUTOCORRECT_MARGIN).then(|| match_case(typed, first.0))
            }
            _ => None,
        };

        let items = ranked.into_iter().take(STRIP).map(|(w, _, _)| match_case(typed, w)).collect();
        Suggestions { items, autocorrect, known }
    }
}

/// A word with its accents taken off: perché → perche, żółw → zolw,
/// ёлка → елка, ά → α. Unicode decomposition drops the combining marks; a few
/// letters that do not decompose are mapped by hand.
pub fn fold(w: &str) -> String {
    if w.is_ascii() {
        return w.to_string();
    }
    folded_chars(w).collect()
}

fn folded_chars(w: &str) -> impl Iterator<Item = char> + '_ {
    w.nfd().filter(|&c| !is_combining_mark(c)).map(|c| match c {
        'ł' => 'l',
        'đ' => 'd',
        'ħ' => 'h',
        'ø' => 'o',
        'ı' => 'i',
        other => other,
    })
}

/// Where a key sits on the keyboard, for the neighbour discount.
fn key_pos(c: char) -> Option<(i32, i32)> {
    // Every key is below U+0100: looked up, not searched for, on each letter
    // of each candidate.
    static KEYS: std::sync::OnceLock<[Option<(i32, i32)>; 256]> = std::sync::OnceLock::new();
    let keys = KEYS.get_or_init(|| {
        let mut t = [None; 256];
        for (r, row) in ROWS.iter().enumerate() {
            for (col, k) in row.chars().enumerate() {
                t[k as usize] = Some((r as i32, col as i32));
            }
        }
        t
    });
    keys.get(c as usize).copied().flatten()
}

fn neighbours(a: char, b: char) -> bool {
    match (key_pos(a), key_pos(b)) {
        // Rows are staggered: a key touches two keys in the rows around it.
        // Each row sits a little to the right of the one above, so a key
        // touches the keys at its own column and one to the left in the row
        // below (w: a, s), and at its own column and one to the right above.
        (Some((ra, ca)), Some((rb, cb))) => match rb - ra {
            0 => (ca - cb).abs() == 1,
            1 => ca - cb == 0 || ca - cb == 1,
            -1 => cb - ca == 0 || cb - ca == 1,
            _ => false,
        },
        _ => false,
    }
}

/// Accents are the same key to the eye: e/è/é, c/č, и/й…
fn base(c: char) -> char {
    if c.is_ascii() {
        return c;
    }
    let mut buf = [0u8; 4];
    fold(c.encode_utf8(&mut buf)).chars().next().unwrap_or(c)
}

/// Edit distance (Damerau: a swap of two letters is one edit) where a slip
/// onto a neighbouring key or a missing accent costs less than a full edit.
pub fn typo_cost(typed: &str, word: &str) -> f32 {
    // Runs on every candidate: words up to this long (all of ours) need no
    // allocation, only the last three rows of the table are kept.
    const N: usize = 48;
    let mut buf = [['\0'; N]; 2];
    let mut len = [0; 2];
    for (k, w) in [typed, word].into_iter().enumerate() {
        for c in w.chars().take(N) {
            buf[k][len[k]] = c;
            len[k] += 1;
        }
    }
    let (a, b) = (&buf[0][..len[0]], &buf[1][..len[1]]);
    let m = b.len();
    let mut rows = [[0f32; N + 1]; 3];
    for (j, cell) in rows[0].iter_mut().enumerate() {
        *cell = j as f32;
    }
    for i in 1..=a.len() {
        let (cur, last, before) = (i % 3, (i + 2) % 3, (i + 1) % 3);
        rows[cur][0] = i as f32;
        for j in 1..=m {
            let (x, y) = (a[i - 1], b[j - 1]);
            let sub = if x == y {
                0.0
            } else if base(x) == base(y) {
                ACCENT_COST
            } else if neighbours(x, y) {
                NEIGHBOUR_COST
            } else {
                1.0
            };
            let mut v = (rows[last][j] + 1.0).min(rows[cur][j - 1] + 1.0).min(rows[last][j - 1] + sub);
            if i > 1 && j > 1 && x == b[j - 2] && a[i - 2] == y {
                v = v.min(rows[before][j - 2] + 0.8);
            }
            rows[cur][j] = v;
        }
    }
    rows[a.len() % 3][m]
}

/// Give `word` the case the user typed: `Cas` → `Casa`, `CAS` → `CASA`.
fn match_case(typed: &str, word: &str) -> String {
    let letters: Vec<char> = typed.chars().filter(|c| c.is_alphabetic()).collect();
    if letters.len() > 1 && letters.iter().all(|c| c.is_uppercase()) {
        return word.to_uppercase();
    }
    if letters.first().is_some_and(|c| c.is_uppercase()) {
        let mut cs = word.chars();
        return match cs.next() {
            Some(f) => f.to_uppercase().chain(cs).collect(),
            None => String::new(),
        };
    }
    word.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn it() -> Lexicon {
        Lexicon::from_list(include_str!("../words/it.txt"))
    }

    fn none() -> HashMap<String, u32> {
        HashMap::new()
    }

    #[test]
    fn loads_the_italian_list() {
        let lx = it();
        assert!(lx.len() > 30_000);
        assert!(lx.freq("casa").is_some());
        assert!(lx.freq("dell'").is_some());
    }

    #[test]
    fn completes_a_prefix() {
        let s = it().suggest("cas", &none());
        assert!(s.items.iter().any(|w| w == "casa"), "{s:?}");
        assert_eq!(s.items.len(), STRIP);
    }

    #[test]
    fn keeps_a_real_word_first_and_never_autocorrects_it() {
        let s = it().suggest("casa", &none());
        assert_eq!(s.items[0], "casa", "{s:?}");
        assert!(s.known);
        assert_eq!(s.autocorrect, None);
    }

    #[test]
    fn corrects_typos() {
        let lx = it();
        for (typo, want) in [("csa", "casa"), ("prechè", "perché"), ("comunqeu", "comunque"), ("grazei", "grazie"), ("bello", "bello"), ("amcio", "amico")] {
            let s = lx.suggest(typo, &none());
            assert!(s.items.iter().any(|w| w == want), "{typo}: {s:?}");
        }
    }

    #[test]
    fn autocorrects_a_clear_slip() {
        let s = it().suggest("grazei", &none());
        assert_eq!(s.autocorrect.as_deref(), Some("grazie"), "{s:?}");
    }

    #[test]
    fn a_missing_accent_is_nearly_free() {
        assert!(typo_cost("perche", "perché") < 0.5);
        let s = it().suggest("perche", &none());
        assert_eq!(s.items[0], "perché", "{s:?}");
    }

    #[test]
    fn neighbouring_keys_cost_less() {
        assert!(typo_cost("cqsa", "casa") < typo_cost("cpsa", "casa"));
    }

    #[test]
    fn follows_the_typed_case() {
        let s = it().suggest("Cas", &none());
        assert!(s.items.iter().all(|w| w.starts_with('C')), "{s:?}");
        let s = it().suggest("CAS", &none());
        assert!(s.items.iter().all(|w| w.chars().all(|c| !c.is_lowercase())), "{s:?}");
    }

    #[test]
    fn learns_the_users_words() {
        let mut user = none();
        user.insert("liteaura".into(), 3);
        let s = it().suggest("litea", &user);
        assert_eq!(s.items[0], "liteaura", "{s:?}");
        let s = it().suggest("lite", &user);
        assert!(s.items.iter().any(|w| w == "liteaura"), "{s:?}");
        let s = it().suggest("liteaura", &user);
        assert!(s.known && s.autocorrect.is_none(), "{s:?}");
    }

    #[test]
    fn empty_and_unknown_input() {
        let lx = it();
        assert!(lx.suggest("", &none()).items.is_empty());
        let s = lx.suggest("xqzw", &none());
        assert!(!s.known);
    }

    #[test]
    fn is_fast_enough_for_every_keystroke() {
        let lx = it();
        let t = std::time::Instant::now();
        for w in ["c", "ca", "cas", "casz", "comunqeu", "prechè", "sfortunatamenet"] {
            let _ = lx.suggest(w, &none());
        }
        let limit = if cfg!(debug_assertions) { 3000 } else { 300 };
        assert!(t.elapsed().as_millis() < limit, "{:?}", t.elapsed());
    }
}

#[cfg(test)]
mod sample {
    /// `cargo test -p lite-keyboard-core --release sample -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn print_samples() {
        let lx = super::Lexicon::from_list(include_str!("../words/it.txt"));
        let none = std::collections::HashMap::new();
        let bytes = lx.fst_bytes().to_vec();
        let t = std::time::Instant::now();
        let lx = super::Lexicon::from_fst_bytes(bytes).unwrap();
        println!("load {:>6}µs", t.elapsed().as_micros());
        for w in ["c", "ca", "cas", "csa", "pe", "perc", "perche", "citta", "domani", "doma", "dmoani", "grazei", "ciao", "cioa", "buon", "buongiorn", "bgiorno", "Mart", "piu", "qualcsoa", "settimna", "appuntamneto", "ristoarnte", "sfortunatamente", "l", "dell", "xyz", "andaimo", "facciamo", "fcciamo", "vedimao"] {
            let t = std::time::Instant::now();
            let s = lx.suggest(w, &none);
            println!("{w:>16} {:>6}µs  {:?}  auto={:?} known={}", t.elapsed().as_micros(), s.items, s.autocorrect, s.known);
        }
    }
}

#[cfg(test)]
mod slips {
    use super::*;

    /// "fre" starts free, fresh, French: those come first, not "are", a far
    /// more frequent word one letter away. Same for "bre" and "be".
    #[test]
    fn a_prefix_that_starts_words_is_completed_not_corrected() {
        let lx = Lexicon::from_words(vec![
            ("are".into(), 2_000_000),
            ("be".into(), 3_000_000),
            ("free".into(), 150_000),
            ("french".into(), 60_000),
            ("fresh".into(), 40_000),
            ("break".into(), 80_000),
            ("bread".into(), 20_000),
            ("brew".into(), 2_000),
        ]);
        let none = HashMap::new();
        let s = lx.suggest("fre", &none);
        assert_eq!(s.items.first().map(String::as_str), Some("free"), "{s:?}");
        assert!(!s.items.iter().any(|w| w == "are"), "{s:?}");
        let s = lx.suggest("bre", &none);
        assert_eq!(&s.items[..2], ["break", "bread"], "{s:?}");
        assert!(!s.items.iter().any(|w| w == "are"), "{s:?}");
        // A typed word with no completions is still corrected.
        let s = lx.suggest("frre", &none);
        assert_eq!(s.items.first().map(String::as_str), Some("free"), "{s:?}");
    }

    #[test]
    fn the_accented_twin_comes_first_but_the_bare_word_stays_a_word() {
        let lx = Lexicon::from_words(vec![
            ("tambien".into(), 2000), ("también".into(), 1500), ("esta".into(), 9000), ("está".into(), 8000),
            ("tampoco".into(), 900),
        ]);
        let none = HashMap::new();
        let s = lx.suggest("tambien", &none);
        assert_eq!(s.items[0], "también", "{s:?}");
        assert!(s.known && s.autocorrect.is_none(), "{s:?}");
        let s = lx.suggest("esta", &none);
        assert_eq!(s.items[0], "está", "{s:?}");
        assert!(s.items.contains(&"esta".to_string()) && s.autocorrect.is_none(), "{s:?}");
    }

    #[test]
    fn folds_every_script() {
        assert_eq!(fold("żółw"), "zolw");
        assert_eq!(fold("ďakujem"), "dakujem");
        assert_eq!(fold("ёлка"), "елка");
        assert_eq!(fold("καλημέρα"), "καλημερα");
        assert_eq!(fold("għaliex"), "ghaliex");
        assert_eq!(fold("mulțumesc"), "multumesc");
    }

    #[test]
    fn cyrillic_corrections_work() {
        let lx = Lexicon::from_words(vec![("спасибо".into(), 5000), ("способ".into(), 800), ("завтра".into(), 3000)]);
        let s = lx.suggest("спосибо", &HashMap::new());
        assert_eq!(s.autocorrect.as_deref(), Some("спасибо"), "{s:?}");
    }
}

#[cfg(test)]
mod cost {
    use super::*;

    /// The table as LiteAura writes it, whole.
    fn whole(typed: &str, word: &str) -> f32 {
        let (a, b): (Vec<char>, Vec<char>) = (typed.chars().collect(), word.chars().collect());
        let mut d = vec![vec![0f32; b.len() + 1]; a.len() + 1];
        (0..=a.len()).for_each(|i| d[i][0] = i as f32);
        (0..=b.len()).for_each(|j| d[0][j] = j as f32);
        for i in 1..=a.len() {
            for j in 1..=b.len() {
                let (x, y) = (a[i - 1], b[j - 1]);
                let sub = if x == y { 0.0 } else if fold(&x.to_string()) == fold(&y.to_string()) { ACCENT_COST } else if neighbours(x, y) { NEIGHBOUR_COST } else { 1.0 };
                let mut v = (d[i - 1][j] + 1.0).min(d[i][j - 1] + 1.0).min(d[i - 1][j - 1] + sub);
                if i > 1 && j > 1 && x == b[j - 2] && a[i - 2] == y {
                    v = v.min(d[i - 2][j - 2] + 0.8);
                }
                d[i][j] = v;
            }
        }
        d[a.len()][b.len()]
    }

    #[test]
    fn three_rows_cost_the_same_as_the_whole_table() {
        let words: Vec<&str> = include_str!("../words/it.txt").lines().step_by(97).filter_map(|l| l.split(' ').next()).chain(["", "żółw", "спасибо", "é"]).collect();
        for typed in ["", "c", "prechè", "comunqeu", "grazei", "спосибо", "zolw", "sfortunatamenet"] {
            for w in &words {
                assert_eq!(typo_cost(typed, w), whole(typed, w), "{typed} {w}");
            }
        }
    }
}
