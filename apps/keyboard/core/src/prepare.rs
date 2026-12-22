//! From a downloaded word count to the list the keyboard suggests from.
//!
//! - Words are lower-cased (counts of `Casa` and `casa` add up) and kept only
//!   when every letter is in the language's alphabet; an apostrophe may end a
//!   word in languages that elide (dell', qu', ta').
//! - Single letters stay only when they are among the most used words (the
//!   real one-letter words: a, e, è, o, y, i, в…), never as noise.
//! - Italian: film subtitles drop and bend accents all the time ("perche",
//!   "perchè", "piu", "perche'"); those spellings are folded into the right one
//!   so the keyboard suggests and corrects to "perché", "più". A short list of
//!   offensive words is never offered unasked (a user who types them teaches
//!   them to the keyboard).
//! - The most used [`KEEP`] words remain.

use std::collections::HashMap;

use crate::languages::Language;

/// Words kept per language.
pub const KEEP: usize = 45_000;
/// A one-letter word must rank this high to be a word rather than noise.
const SINGLE_LETTER_RANK: usize = 300;
/// Leipzig counts words that appear once in its corpus; those are mostly
/// names and typos.
const MIN_COUNT: u64 = 2;

/// Parse `word count` (FrequencyWords) or `id<TAB>word<TAB>count` (Leipzig)
/// lines into raw pairs.
pub fn parse_counts(text: &str) -> Vec<(String, u64)> {
    text.lines()
        .filter_map(|line| {
            let parts: Vec<&str> = if line.contains('\t') {
                line.split('\t').collect()
            } else {
                line.split_whitespace().collect()
            };
            match parts.as_slice() {
                [word, count] => Some((word.to_string(), count.trim().parse().ok()?)),
                [_, word, count, ..] => Some((word.to_string(), count.trim().parse().ok()?)),
                _ => None,
            }
        })
        .collect()
}

fn allowed(lang: &Language, word: &str) -> bool {
    let body = if lang.elision { word.strip_suffix('\'').unwrap_or(word) } else { word };
    !body.is_empty() && body.chars().all(|c| lang.script.has(c)) && word.chars().count() <= 40
}

/// The keyboard's word list for `lang` from raw counts, most used first.
pub fn prepare(lang: &Language, raw: Vec<(String, u64)>) -> Vec<(String, u64)> {
    let mut freq: HashMap<String, u64> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    for (word, count) in raw {
        if count < MIN_COUNT {
            continue;
        }
        let mut w = word.trim().to_lowercase();
        if lang.code == "ro" {
            // ş and ţ (cedilla) are the old spellings of ș and ț (comma).
            w = w.replace('ş', "ș").replace('ţ', "ț");
        }
        if lang.code == "it" {
            if let Some(alias) = italian_alias(&w) {
                w = alias.to_string();
            }
            if ITALIAN_OFFENSIVE.contains(&w.as_str()) {
                continue;
            }
        }
        if !allowed(lang, &w) {
            continue;
        }
        if !freq.contains_key(&w) {
            order.push(w.clone());
        }
        *freq.entry(w).or_insert(0) += count;
    }

    if lang.code == "it" {
        fold_italian_accents(&mut freq);
    }

    let mut words: Vec<(String, u64)> = freq.into_iter().collect();
    words.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let mut out = Vec::with_capacity(KEEP.min(words.len()));
    for (rank, (w, f)) in words.into_iter().enumerate() {
        if w.chars().count() == 1 && rank >= SINGLE_LETTER_RANK {
            continue;
        }
        out.push((w, f));
        if out.len() == KEEP {
            break;
        }
    }
    out
}

/* ── Italian ─────────────────────────────────────────────────── */

const ITALIAN_OFFENSIVE: &[&str] = &[
    "cazzo", "cazzi", "cazzate", "cazzata", "cazzone", "merda", "merde", "stronzo", "stronza",
    "stronzi", "stronze", "stronzate", "puttana", "puttane", "puttanate", "troia", "troie",
    "vaffanculo", "fanculo", "fottuto", "fottuta", "fottuti", "fottere", "fottiti", "scopare",
    "scopato", "coglione", "coglioni", "cogliona", "figa", "fica", "minchia", "frocio", "froci",
    "negro", "negri", "troione", "bastardo", "bastarda", "bastardi", "culo", "incazzato",
    "incazzata", "sfigato", "zoccola", "zoccole",
];

/// Both spellings are words: the bare one is never folded into the accented.
const ITALIAN_BOTH_WORDS: &[&str] = &["papa", "meta", "menu", "pero", "mori", "rene", "merce", "ali", "andre"];

fn italian_alias(w: &str) -> Option<&'static str> {
    match w {
        "e'" => Some("è"),
        "pò" => Some("po'"),
        _ => None,
    }
}

fn accent_base(c: char) -> Option<char> {
    Some(match c {
        'à' | 'á' => 'a',
        'è' | 'é' => 'e',
        'ì' | 'í' => 'i',
        'ò' | 'ó' => 'o',
        'ù' | 'ú' => 'u',
        _ => return None,
    })
}

/// perche/perchè → perché, piu/piu' → più, caffé → caffè.
fn fold_italian_accents(freq: &mut HashMap<String, u64>) {
    // Accented spellings of one word, keyed by the bare spelling.
    let mut groups: HashMap<String, Vec<String>> = HashMap::new();
    for w in freq.keys() {
        let mut cs: Vec<char> = w.chars().collect();
        if let Some(b) = cs.last().and_then(|&c| accent_base(c)) {
            let n = cs.len();
            cs[n - 1] = b;
            groups.entry(cs.into_iter().collect()).or_default().push(w.clone());
        }
    }
    let mut bases: Vec<String> = groups.keys().cloned().collect();
    bases.sort();
    for base in bases {
        let mut forms = groups.remove(&base).unwrap_or_default();
        forms.sort_by(|a, b| freq[b].cmp(&freq[a]).then_with(|| a.cmp(b)));
        let Some(main) = forms.first().cloned() else { continue };
        for other in &forms[1..] {
            let f = freq.remove(other).unwrap_or(0);
            *freq.entry(main.clone()).or_insert(0) += f;
        }
        let main_f = freq[&main];
        if base.chars().count() >= 3 && !ITALIAN_BOTH_WORDS.contains(&base.as_str()) {
            if let Some(&bare) = freq.get(&base) {
                if main_f.saturating_mul(4) >= bare {
                    freq.remove(&base);
                    *freq.entry(main.clone()).or_insert(0) += bare;
                }
            }
        }
        // perche' / piu': an apostrophe written for the accent.
        let apostrophe = format!("{base}'");
        if let Some(f) = freq.remove(&apostrophe) {
            *freq.entry(main).or_insert(0) += f;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::languages::find;

    fn get(list: &[(String, u64)], w: &str) -> Option<u64> {
        list.iter().find(|(k, _)| k == w).map(|(_, f)| *f)
    }

    #[test]
    fn parses_both_formats() {
        assert_eq!(parse_counts("casa 120\nla 99\n"), vec![("casa".into(), 120), ("la".into(), 99)]);
        assert_eq!(parse_counts("1\tduine\t927\n2\tMar\t764\nbroken\n"), vec![("duine".into(), 927), ("Mar".into(), 764)]);
    }

    #[test]
    fn keeps_the_alphabet_and_merges_case() {
        let it = find("it").unwrap();
        let raw = vec![("Casa".into(), 10), ("casa".into(), 5), ("e-mail".into(), 9), ("mr.".into(), 9), ("dell'".into(), 7), ("x2".into(), 9)];
        let out = prepare(it, raw);
        assert_eq!(get(&out, "casa"), Some(15));
        assert_eq!(get(&out, "dell'"), Some(7));
        assert!(get(&out, "e-mail").is_none() && get(&out, "mr.").is_none() && get(&out, "x2").is_none());

        let ru = find("ru").unwrap();
        let out = prepare(ru, vec![("Привет".into(), 9), ("hello".into(), 9), ("ёлка".into(), 3)]);
        assert_eq!(get(&out, "привет"), Some(9));
        assert!(get(&out, "hello").is_none());
        assert_eq!(get(&out, "ёлка"), Some(3));
    }

    #[test]
    fn an_apostrophe_only_where_words_elide() {
        let en = find("en").unwrap();
        let out = prepare(en, vec![("don't".into(), 9), ("dogs'".into(), 9), ("dog".into(), 9)]);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn italian_accent_slips_fold() {
        let it = find("it").unwrap();
        let raw = vec![
            ("perche".into(), 489), ("perché".into(), 417), ("perchè".into(), 71), ("perche'".into(), 5),
            ("piu".into(), 394), ("più".into(), 424), ("e'".into(), 77), ("è".into(), 2559),
            ("lavoro".into(), 227), ("lavorò".into(), 2), ("papa".into(), 70), ("papà".into(), 66),
            ("cazzo".into(), 999),
        ];
        let out = prepare(it, raw);
        assert_eq!(get(&out, "perché"), Some(489 + 417 + 71 + 5));
        assert!(get(&out, "perche").is_none() && get(&out, "perchè").is_none() && get(&out, "perche'").is_none());
        assert_eq!(get(&out, "più"), Some(818));
        assert_eq!(get(&out, "è"), Some(2636));
        assert_eq!(get(&out, "lavoro"), Some(227), "a real word stays");
        assert_eq!(get(&out, "papa"), Some(70), "both are words");
        assert!(get(&out, "cazzo").is_none());
    }

    #[test]
    fn romanian_cedillas_become_commas() {
        let ro = find("ro").unwrap();
        let out = prepare(ro, vec![("mulţumesc".into(), 5), ("mulțumesc".into(), 7)]);
        assert_eq!(out, vec![("mulțumesc".to_string(), 12)]);
    }

    #[test]
    fn single_letters_only_when_frequent() {
        let es = find("es").unwrap();
        // 400 distinct two-letter-plus words, all more used than "q".
        let letters: Vec<char> = ('a'..='z').collect();
        let mut raw: Vec<(String, u64)> = (0..400)
            .map(|i| (format!("w{}{}", letters[i % 26], letters[i / 26]), 1000 - i as u64))
            .collect();
        raw.push(("y".into(), 5000));
        raw.push(("q".into(), 3));
        let out = prepare(es, raw);
        assert!(get(&out, "y").is_some());
        assert!(get(&out, "q").is_none());
    }
}
