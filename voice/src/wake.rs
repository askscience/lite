//! The wake words: "hey" and the assistant's name, found in what was heard.
//!
//! Recognizers know words, not names: a name comes back as a word like it, split in
//! two, or in another alphabet. Both sides are folded to their sound and compared
//! with little tolerance; "hey" has to be there, since the name may be a person's.

/// Ways to call somebody, as [`fold`] leaves them.
const HEY: [&str; 11] = ["ei", "oc", "ocai", "ochei", "eila", "oi", "oie", "alo", "ola", "ciao", "eco"];

/// The ways to call that are listened for when the sound has to decide.
pub const CALLS: [&str; 4] = ["ehi", "hey", "ei", "эй"];

/// A word by its sound, more or less: lower case, no accents, Latin letters, one
/// spelling for what sounds the same.
fn fold(word: &str) -> String {
    let mut s = String::new();
    for c in word.chars().flat_map(char::to_lowercase) {
        let one = match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' | 'а' | 'я' | 'α' | 'ά' => "a",
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' | 'е' | 'э' | 'ё' | 'є' | 'ε' | 'έ' => "e",
            'ì' | 'í' | 'î' | 'ï' | 'ī' | 'į' | 'и' | 'й' | 'і' | 'ї' | 'ы' | 'ι' | 'ί' | 'η' | 'ή' | 'υ' | 'ύ' | 'y' | 'ý' | 'j' => "i",
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ő' | 'о' | 'ο' | 'ό' | 'ω' | 'ώ' => "o",
            'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' | 'у' | 'ю' => "u",
            'ç' | 'ć' | 'č' | 'ч' | 'ц' | 'к' | 'κ' | 'k' | 'q' => "c",
            'б' | 'β' => "b",
            'в' | 'w' => "v",
            'г' | 'ґ' | 'γ' => "g",
            'д' | 'ď' | 'đ' | 'δ' => "d",
            'з' | 'ž' | 'ź' | 'ż' | 'ж' | 'ζ' => "z",
            'л' | 'ł' | 'ľ' | 'λ' => "l",
            'м' | 'μ' => "m",
            'н' | 'ñ' | 'ń' | 'ň' | 'ν' => "n",
            'п' | 'π' => "p",
            'р' | 'ř' | 'ρ' => "r",
            'с' | 'ś' | 'š' | 'ş' | 'ș' | 'ш' | 'щ' | 'σ' | 'ς' | 'ß' => "s",
            'т' | 'ť' | 'ţ' | 'ț' | 'τ' => "t",
            'ф' | 'φ' => "f",
            'x' | 'ξ' => "cs",
            'h' | 'х' | 'χ' => "h",
            c => {
                if c.is_ascii_alphanumeric() {
                    s.push(c);
                }
                ""
            }
        };
        s.push_str(one);
    }
    let s = s.replace("ph", "f").replace('h', "");
    let mut out = String::with_capacity(s.len());
    s.chars().for_each(|c| {
        if !out.ends_with(c) {
            out.push(c);
        }
    });
    out
}

/// How many letters have to change to go from `a` to `b`.
fn apart(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut corner = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let up = row[j + 1];
            row[j + 1] = (up + 1).min(row[j] + 1).min(corner + usize::from(x != *y));
            corner = up;
        }
    }
    row[b.len()]
}

/// The wake words in what was heard.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Found<'a> {
    /// Both as they are; otherwise only something like them, and the sound has to say.
    pub sure: bool,
    /// What was heard in their place.
    pub heard: &'a str,
    /// What follows them, with its capitals and marks.
    pub rest: &'a str,
}

/// Looks for "hey" and `name` in `text`.
pub fn find<'a>(text: &'a str, name: &str) -> Option<Found<'a>> {
    let name: String = name.split_whitespace().map(fold).collect();
    if name.is_empty() {
        return None;
    }
    // The words, each with where it begins and ends.
    let mut words: Vec<(String, usize, usize)> = Vec::new();
    let mut from = 0;
    for part in text.split_inclusive(|c: char| c.is_whitespace() || matches!(c, ',' | '-' | '\'' | '’')) {
        let w = fold(part);
        if !w.is_empty() {
            words.push((w, from, from + part.len()));
        }
        from += part.len();
    }
    let near = match name.chars().count() {
        0..=2 => 0,
        3 => 1,
        4..=5 => 2,
        _ => 3,
    };
    let hey = |i: usize| HEY.contains(&words[i].0.as_str());
    let mut found: Option<Found> = None;
    for at in 0..words.len() {
        let called = at > 0 && hey(at - 1);
        // Without a call before it only the first words of a sentence can be the wake words.
        if !called && at > 2 {
            continue;
        }
        let mut said = String::new();
        // A name may come back in up to three pieces. The nearest is the one.
        let best = words[at..].iter().take(3).map(|(w, _, end)| {
            said.push_str(w);
            (apart(&said, &name), *end)
        });
        let Some((d, end)) = best.min_by_key(|b| b.0).filter(|b| b.0 <= near) else { continue };
        let begin = words[at.saturating_sub(1)].1;
        let f = Found { sure: called && d == 0, heard: text[begin..end].trim(), rest: text[end..].trim_start_matches(|c: char| c.is_whitespace() || c.is_ascii_punctuation()) };
        if f.sure {
            return Some(f);
        }
        found = found.or(Some(f));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sure<'a>(text: &'a str, name: &str) -> Option<&'a str> {
        find(text, name).filter(|f| f.sure).map(|f| f.rest)
    }

    #[test]
    fn the_request_follows_the_name() {
        assert_eq!(sure("ehi laura che tempo fa domani", "Laura"), Some("che tempo fa domani"));
        assert_eq!(sure("Ehi, Laura. Apri il Calendario!", "Laura"), Some("Apri il Calendario!"));
        assert_eq!(sure("hey laura", "Laura"), Some(""));
        assert_eq!(sure("ehi l'aura che tempo fa", "Laura"), Some("che tempo fa"));
        assert_eq!(sure("allora ehi laura metti un po' di musica", "Laura"), Some("metti un po' di musica"));
        assert_eq!(sure("эй лаура apri", "Laura"), Some("apri"));
        assert_eq!(sure("hey jar vis play", "Jarvis"), Some("play"));
        assert_eq!(sure("ok mia sveglia", "Mia"), Some("sveglia"));
        assert_eq!(sure("ehi anna maria senti", "Anna Maria"), Some("senti"));
    }

    #[test]
    fn what_sounds_like_it_is_for_the_sound_to_say() {
        for (s, heard) in [("hai paura che tempo fa", "hai paura"), ("laura che tempo fa", "laura"), ("they laura che tempo fa", "they laura"), ("e lora che tempo fa", "e lora"), ("ehi aula che tempo fa", "ehi aula")] {
            assert_eq!(find(s, "Laura"), Some(Found { sure: false, heard, rest: "che tempo fa" }), "{s}");
        }
    }

    #[test]
    fn talking_of_other_things_is_nothing() {
        for s in ["ieri ho visto anche laura", "che bella giornata di sole", "hey what is up", "sono le sette", ""] {
            assert_eq!(find(s, "Laura"), None, "{s}");
        }
        assert!(["ehi marta dove sei", "e la casa è grande", "ho paura di volare"].iter().all(|s| !find(s, "Laura").is_some_and(|f| f.sure)));
        assert_eq!(find("ehi laura", ""), None);
    }
}
