//! The languages the keyboard can suggest words in (every LiteAura UI
//! language), and where each one's word list comes from.
//!
//! Nothing is shipped: a word list is downloaded the first time it is wanted
//! (the user's language automatically, any other from Settings → Keyboard),
//! prepared (`prepare.rs`) and kept as an `fst` file (`store.rs`).

/// Where a language's word counts live and in which format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// FrequencyWords (Hermit Dave), OpenSubtitles 2018: `word count` lines,
    /// the 50,000 most used words. CC BY-SA 4.0.
    FrequencyWords(&'static str),
    /// Leipzig Corpora Collection: a `.tar.gz` whose `*-words.txt` holds
    /// `id<TAB>word<TAB>count` lines. CC BY 4.0. Used where FrequencyWords
    /// has no list.
    Leipzig(&'static str),
}

/// The alphabet a language's words are written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Script {
    Latin,
    Cyrillic,
    Greek,
}

pub struct Language {
    pub code: &'static str,
    pub script: Script,
    pub source: Source,
    /// An apostrophe can end a word (Italian dell', French qu', Maltese ta').
    pub elision: bool,
}

const fn lang(code: &'static str, script: Script, source: Source, elision: bool) -> Language {
    Language { code, script, source, elision }
}

use Script::{Cyrillic, Greek, Latin};
use Source::{FrequencyWords as Fw, Leipzig};

/// Every UI language of LiteAura (web/i18n/index.json).
pub const LANGUAGES: &[Language] = &[
    lang("bg", Cyrillic, Fw("bg"), false),
    lang("cs", Latin, Fw("cs"), false),
    lang("da", Latin, Fw("da"), false),
    lang("de", Latin, Fw("de"), false),
    lang("el", Greek, Fw("el"), false),
    lang("en", Latin, Fw("en"), false),
    lang("es", Latin, Fw("es"), false),
    lang("et", Latin, Fw("et"), false),
    lang("fi", Latin, Fw("fi"), false),
    lang("fr", Latin, Fw("fr"), true),
    lang("ga", Latin, Leipzig("gle_wikipedia_2021_30K"), false),
    lang("hr", Latin, Fw("hr"), false),
    lang("hu", Latin, Fw("hu"), false),
    lang("it", Latin, Fw("it"), true),
    lang("lt", Latin, Fw("lt"), false),
    lang("lv", Latin, Fw("lv"), false),
    lang("mt", Latin, Leipzig("mlt_wikipedia_2021_30K"), true),
    lang("nl", Latin, Fw("nl"), false),
    lang("pl", Latin, Fw("pl"), false),
    lang("pt", Latin, Fw("pt"), false),
    lang("ro", Latin, Fw("ro"), false),
    lang("ru", Cyrillic, Fw("ru"), false),
    lang("sk", Latin, Fw("sk"), false),
    lang("sl", Latin, Fw("sl"), false),
    lang("sv", Latin, Fw("sv"), false),
    lang("uk", Cyrillic, Fw("uk"), false),
];

pub fn find(code: &str) -> Option<&'static Language> {
    LANGUAGES.iter().find(|l| l.code == code)
}

impl Source {
    pub fn url(self) -> String {
        match self {
            Source::FrequencyWords(code) => format!(
                "https://raw.githubusercontent.com/hermitdave/FrequencyWords/master/content/2018/{code}/{code}_50k.txt"
            ),
            Source::Leipzig(corpus) => format!("https://downloads.wortschatz-leipzig.de/corpora/{corpus}.tar.gz"),
        }
    }

    /// A short credit for Settings.
    pub fn credit(self) -> &'static str {
        match self {
            Source::FrequencyWords(_) => "FrequencyWords (OpenSubtitles 2018), CC BY-SA 4.0",
            Source::Leipzig(_) => "Leipzig Corpora Collection (Wikipedia 2021), CC BY 4.0",
        }
    }
}

impl Script {
    /// Whether `c` belongs to this alphabet (any letter of its Unicode blocks).
    pub fn has(self, c: char) -> bool {
        let u = c as u32;
        c.is_alphabetic()
            && match self {
                // Basic Latin, Latin-1 Supplement, Latin Extended-A/B/Additional.
                Script::Latin => c.is_ascii_alphabetic() || (0xC0..=0x24F).contains(&u) || (0x1E00..=0x1EFF).contains(&u),
                Script::Cyrillic => (0x400..=0x52F).contains(&u),
                Script::Greek => (0x370..=0x3FF).contains(&u) || (0x1F00..=0x1FFF).contains(&u),
            }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_ui_language_has_a_source() {
        // The UI languages, from web/i18n/index.json.
        let index = include_str!("../assets/web/i18n/index.json");
        for code in ["bg", "cs", "da", "de", "el", "en", "es", "et", "fi", "fr", "ga", "hr", "hu", "it", "lt", "lv", "mt", "nl", "pl", "pt", "ro", "ru", "sk", "sl", "sv", "uk"] {
            assert!(index.contains(&format!("\"{code}\"")), "{code} not in index.json");
            assert!(find(code).is_some(), "{code} has no word list");
        }
        assert_eq!(LANGUAGES.len(), 26);
    }

    #[test]
    fn scripts() {
        assert!(Script::Latin.has('ż') && Script::Latin.has('ħ') && !Script::Latin.has('ж'));
        assert!(Script::Cyrillic.has('ї') && !Script::Cyrillic.has('a'));
        assert!(Script::Greek.has('ά') && !Script::Greek.has('x'));
        assert!(!Script::Latin.has('1') && !Script::Latin.has('-'));
    }
}
