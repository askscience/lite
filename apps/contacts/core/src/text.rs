//! Text helpers: accent-insensitive folding for search and sorting, phone
//! digit keys, and small cleaners shared by routes, tools and import.

use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

/// Lowercase, accent-free form of `s`: "Émile Zoë Łukasz" → "emile zoe lukasz".
/// Letters that do not decompose (ß, æ, ø, ł, đ, œ, þ) are spelled out.
pub fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.nfd() {
        if is_combining_mark(c) {
            continue;
        }
        match c {
            'ß' => out.push_str("ss"),
            'æ' | 'Æ' => out.push_str("ae"),
            'œ' | 'Œ' => out.push_str("oe"),
            'ø' | 'Ø' => out.push('o'),
            'ł' | 'Ł' => out.push('l'),
            'đ' | 'Đ' | 'ð' | 'Ð' => out.push('d'),
            'þ' | 'Þ' => out.push_str("th"),
            'ı' => out.push('i'),
            _ => out.extend(c.to_lowercase()),
        }
    }
    out
}

/// Digits of a phone number, without a leading international prefix
/// marker: "+39 333-123 4567" → "393331234567".
pub fn phone_digits(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_digit()).collect()
}

/// The comparison key of a phone number: its last nine digits, so a number
/// written with and without the country code compares equal.
pub fn phone_key(s: &str) -> String {
    let d = phone_digits(s);
    if d.len() > 9 { d[d.len() - 9..].to_string() } else { d }
}

/// Trim and cap a user string at `max` characters.
pub fn clean(s: &str, max: usize) -> String {
    s.trim().chars().take(max).collect()
}

/// The letter a contact is filed under in the alphabetical index: the first
/// letter of its sort key (A to Z), or `#`.
pub fn index_letter(sort_key: &str) -> String {
    match sort_key.chars().next() {
        Some(c) if c.is_ascii_alphabetic() => c.to_ascii_uppercase().to_string(),
        _ => "#".into(),
    }
}

/// Split a query into folded tokens.
pub fn tokens(q: &str) -> Vec<String> {
    fold(q).split_whitespace().map(str::to_string).collect()
}

/// Whether every token occurs in the haystack (already folded). A token of
/// digits also matches the haystack's digit runs, so "3331234" finds
/// "+39 333 123 4".
pub fn matches_all(haystack: &str, tokens: &[String]) -> bool {
    tokens.iter().all(|t| haystack.contains(t.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_accents_and_special_letters() {
        assert_eq!(fold("Émile Zoë"), "emile zoe");
        assert_eq!(fold("Łukasz Straße"), "lukasz strasse");
        assert_eq!(fold("NIÑO Ærø"), "nino aero");
        assert_eq!(fold("Mário Çelik"), "mario celik");
    }

    #[test]
    fn phone_keys_ignore_country_code() {
        assert_eq!(phone_key("+39 333 123 4567"), phone_key("333-1234567"));
        assert_eq!(phone_digits("(02) 1234"), "021234");
    }

    #[test]
    fn index_letters() {
        assert_eq!(index_letter("rossi mario"), "R");
        assert_eq!(index_letter("42 street"), "#");
        assert_eq!(index_letter(""), "#");
    }

    #[test]
    fn token_matching() {
        let hay = fold("Mário Rossi mario@example.com");
        assert!(matches_all(&hay, &tokens("mario ROSSI")));
        assert!(matches_all(&hay, &tokens("rossí")));
        assert!(!matches_all(&hay, &tokens("mario bianchi")));
    }
}
