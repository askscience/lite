//! The keyboard's layouts, one per interface language plus Arabic, and the
//! accent variants a long press offers (LiteAura's `keyboardLayouts.js`).
//!
//! Keys carry the lower-case letter; Shift types its capital, which also covers
//! Greek and Cyrillic. Each layout keeps three letter rows of at most twelve
//! keys; the letters a row has no room for sit behind a long press on their
//! base letter.

/// A key and the letters its long press offers, in order.
pub type Variants = &'static [(&'static str, &'static str)];

pub struct Layout {
    /// The language, also the dictionary's.
    pub code: &'static str,
    /// The language's own name.
    pub name: &'static str,
    /// The language key's caption.
    pub label: &'static str,
    /// Rows run from right to left.
    pub rtl: bool,
    /// The script has capitals.
    pub shift: bool,
    /// Keys separated by spaces.
    pub rows: [&'static str; 3],
    pub variants: Variants,
}

pub const LAYOUTS: &[Layout] = &[
    Layout {
        code: "en",
        name: "English",
        label: "EN",
        rtl: false,
        shift: true,
        rows: ["q w e r t y u i o p", "a s d f g h j k l", "z x c v b n m"],
        variants: &[("a", "àáâäã"), ("e", "éèêë"), ("i", "íìîï"), ("o", "óòôöõ"), ("u", "úùûü"), ("c", "ç"), ("n", "ñ")],
    },
    Layout {
        code: "it",
        name: "Italiano",
        label: "IT",
        rtl: false,
        shift: true,
        rows: ["q w e r t y u i o p", "a s d f g h j k l è", "z x c v b n m ù"],
        variants: &[("a", "à"), ("e", "èé"), ("i", "ì"), ("o", "ò"), ("u", "ù"), ("è", "é")],
    },
    Layout {
        code: "es",
        name: "Español",
        label: "ES",
        rtl: false,
        shift: true,
        rows: ["q w e r t y u i o p", "a s d f g h j k l ñ", "z x c v b n m"],
        variants: &[("a", "á"), ("e", "é"), ("i", "í"), ("o", "ó"), ("u", "úü"), ("n", "ñ")],
    },
    Layout {
        code: "pt",
        name: "Português",
        label: "PT",
        rtl: false,
        shift: true,
        rows: ["q w e r t y u i o p", "a s d f g h j k l ç", "z x c v b n m"],
        variants: &[("a", "ãáàâ"), ("e", "éê"), ("i", "í"), ("o", "õóô"), ("u", "úü"), ("c", "ç")],
    },
    Layout {
        code: "fr",
        name: "Français",
        label: "FR",
        rtl: false,
        shift: true,
        rows: ["a z e r t y u i o p", "q s d f g h j k l m", "w x c v b n é"],
        variants: &[("a", "àâæ"), ("e", "éèêë"), ("é", "èêë"), ("i", "îï"), ("o", "ôœ"), ("u", "ùûü"), ("c", "ç"), ("y", "ÿ")],
    },
    Layout {
        code: "de",
        name: "Deutsch",
        label: "DE",
        rtl: false,
        shift: true,
        rows: ["q w e r t z u i o p ü", "a s d f g h j k l ö ä", "y x c v b n m"],
        variants: &[("s", "ß"), ("a", "ä"), ("o", "ö"), ("u", "ü"), ("e", "é")],
    },
    Layout {
        code: "nl",
        name: "Nederlands",
        label: "NL",
        rtl: false,
        shift: true,
        rows: ["q w e r t y u i o p", "a s d f g h j k l", "z x c v b n m"],
        variants: &[("a", "áä"), ("e", "éëè"), ("i", "ïí"), ("o", "óö"), ("u", "üú")],
    },
    Layout {
        code: "da",
        name: "Dansk",
        label: "DA",
        rtl: false,
        shift: true,
        rows: ["q w e r t y u i o p å", "a s d f g h j k l æ ø", "z x c v b n m"],
        variants: &[("a", "åæ"), ("o", "øó"), ("e", "é")],
    },
    Layout {
        code: "sv",
        name: "Svenska",
        label: "SV",
        rtl: false,
        shift: true,
        rows: ["q w e r t y u i o p å", "a s d f g h j k l ö ä", "z x c v b n m"],
        variants: &[("a", "åä"), ("o", "ö"), ("e", "é")],
    },
    Layout {
        code: "fi",
        name: "Suomi",
        label: "FI",
        rtl: false,
        shift: true,
        rows: ["q w e r t y u i o p å", "a s d f g h j k l ö ä", "z x c v b n m"],
        variants: &[("a", "äå"), ("o", "ö"), ("s", "š"), ("z", "ž")],
    },
    Layout {
        code: "et",
        name: "Eesti",
        label: "ET",
        rtl: false,
        shift: true,
        rows: ["q w e r t y u i o p ü õ", "a s d f g h j k l ö ä", "z x c v b n m"],
        variants: &[("a", "ä"), ("o", "öõ"), ("u", "ü"), ("s", "š"), ("z", "ž")],
    },
    Layout {
        code: "pl",
        name: "Polski",
        label: "PL",
        rtl: false,
        shift: true,
        rows: ["q w e r t y u i o p", "a s d f g h j k l", "z x c v b n m"],
        variants: &[("a", "ą"), ("c", "ć"), ("e", "ę"), ("l", "ł"), ("n", "ń"), ("o", "ó"), ("s", "ś"), ("z", "żź")],
    },
    Layout {
        code: "cs",
        name: "Čeština",
        label: "CS",
        rtl: false,
        shift: true,
        rows: ["q w e r t z u i o p", "a s d f g h j k l", "y x c v b n m"],
        variants: &[("a", "á"), ("c", "č"), ("d", "ď"), ("e", "ěé"), ("i", "í"), ("n", "ň"), ("o", "ó"), ("r", "ř"), ("s", "š"), ("t", "ť"), ("u", "ůú"), ("y", "ý"), ("z", "ž")],
    },
    Layout {
        code: "sk",
        name: "Slovenčina",
        label: "SK",
        rtl: false,
        shift: true,
        rows: ["q w e r t z u i o p", "a s d f g h j k l", "y x c v b n m"],
        variants: &[("a", "áä"), ("c", "č"), ("d", "ď"), ("e", "é"), ("i", "í"), ("l", "ľĺ"), ("n", "ň"), ("o", "ôó"), ("r", "ŕ"), ("s", "š"), ("t", "ť"), ("u", "ú"), ("y", "ý"), ("z", "ž")],
    },
    Layout {
        code: "hu",
        name: "Magyar",
        label: "HU",
        rtl: false,
        shift: true,
        rows: ["q w e r t z u i o p ö ü", "a s d f g h j k l é á", "y x c v b n m"],
        variants: &[("a", "á"), ("e", "é"), ("i", "í"), ("o", "óöő"), ("ö", "ő"), ("u", "úüű"), ("ü", "ű")],
    },
    Layout {
        code: "hr",
        name: "Hrvatski",
        label: "HR",
        rtl: false,
        shift: true,
        rows: ["q w e r t z u i o p", "a s d f g h j k l", "y x c v b n m"],
        variants: &[("c", "čć"), ("d", "đ"), ("s", "š"), ("z", "ž")],
    },
    Layout {
        code: "sl",
        name: "Slovenščina",
        label: "SL",
        rtl: false,
        shift: true,
        rows: ["q w e r t z u i o p", "a s d f g h j k l", "y x c v b n m"],
        variants: &[("c", "čć"), ("s", "š"), ("z", "ž")],
    },
    Layout {
        code: "ro",
        name: "Română",
        label: "RO",
        rtl: false,
        shift: true,
        rows: ["q w e r t y u i o p", "a s d f g h j k l", "z x c v b n m"],
        variants: &[("a", "ăâ"), ("i", "î"), ("s", "ș"), ("t", "ț")],
    },
    Layout {
        code: "lt",
        name: "Lietuvių",
        label: "LT",
        rtl: false,
        shift: true,
        rows: ["q w e r t y u i o p", "a s d f g h j k l", "z x c v b n m"],
        variants: &[("a", "ą"), ("c", "č"), ("e", "ėę"), ("i", "į"), ("s", "š"), ("u", "ūų"), ("z", "ž")],
    },
    Layout {
        code: "lv",
        name: "Latviešu",
        label: "LV",
        rtl: false,
        shift: true,
        rows: ["q w e r t y u i o p", "a s d f g h j k l", "z x c v b n m"],
        variants: &[("a", "ā"), ("c", "č"), ("e", "ē"), ("g", "ģ"), ("i", "ī"), ("k", "ķ"), ("l", "ļ"), ("n", "ņ"), ("s", "š"), ("u", "ū"), ("z", "ž")],
    },
    Layout {
        code: "ga",
        name: "Gaeilge",
        label: "GA",
        rtl: false,
        shift: true,
        rows: ["q w e r t y u i o p", "a s d f g h j k l", "z x c v b n m"],
        variants: &[("a", "á"), ("e", "é"), ("i", "í"), ("o", "ó"), ("u", "ú")],
    },
    Layout {
        code: "mt",
        name: "Malti",
        label: "MT",
        rtl: false,
        shift: true,
        rows: ["q w e r t y u i o p ġ ħ", "a s d f g h j k l ż", "z x c v b n m ċ"],
        variants: &[("a", "à"), ("c", "ċ"), ("e", "è"), ("g", "ġ"), ("h", "ħ"), ("i", "ìî"), ("o", "ò"), ("u", "ù"), ("z", "ż")],
    },
    Layout {
        code: "el",
        name: "Ελληνικά",
        label: "ΕΛ",
        rtl: false,
        shift: true,
        rows: ["ς ε ρ τ υ θ ι ο π", "α σ δ φ γ η ξ κ λ", "ζ χ ψ ω β ν μ"],
        variants: &[("α", "ά"), ("ε", "έ"), ("η", "ή"), ("ι", "ίϊΐ"), ("ο", "ό"), ("υ", "ύϋΰ"), ("ω", "ώ")],
    },
    Layout {
        code: "ru",
        name: "Русский",
        label: "RU",
        rtl: false,
        shift: true,
        rows: ["й ц у к е н г ш щ з х", "ф ы в а п р о л д ж э", "я ч с м и т ь б ю"],
        variants: &[("е", "ё"), ("ь", "ъ")],
    },
    Layout {
        code: "uk",
        name: "Українська",
        label: "УК",
        rtl: false,
        shift: true,
        rows: ["й ц у к е н г ш щ з х ї", "ф і в а п р о л д ж є", "я ч с м и т ь б ю"],
        variants: &[("г", "ґ"), ("і", "ї"), ("е", "є")],
    },
    Layout {
        code: "bg",
        name: "Български",
        label: "БГ",
        rtl: false,
        shift: true,
        rows: ["я в е р т ъ у и о п ч", "а с д ф г х й к л ш щ", "з ь ц ж б н м ю"],
        variants: &[("и", "ѝ")],
    },
    Layout {
        code: "ar",
        name: "العربية",
        label: "ع",
        rtl: true,
        shift: false,
        rows: ["ض ص ث ق ف غ ع ه خ ح ج د", "ش س ي ب ل ا ت ن م ك ط", "ئ ء ؤ ر لا ى ة و ز ظ"],
        variants: &[("ا", "أإآ"), ("ي", "ى"), ("ه", "ة")],
    },
];

/// The symbols page (123), the same in every language.
pub const SYMBOL_ROWS: [&str; 3] = ["1 2 3 4 5 6 7 8 9 0", "- / : ; ( ) $ & @ \"", "# = + . , ? ! '"];

/// Long press on the symbols page.
pub const SYMBOL_VARIANTS: Variants = &[("0", "°"), ("$", "€£¥"), ("-", "–_"), ("?", "¿"), ("!", "¡"), ("\"", "«»„“”"), ("'", "’‘"), (".", "…"), ("/", "\\|"), ("(", "[{<"), (")", "]}>"), ("=", "≠≈"), ("+", "±"), ("#", "%‰")];

pub fn find(code: &str) -> Option<&'static Layout> {
    LAYOUTS.iter().find(|l| l.code == code)
}

/// The letters a long press on `key` offers ("" when it has none).
pub fn variants(layout: &Layout, key: &str, symbols: bool) -> &'static str {
    let map = if symbols { SYMBOL_VARIANTS } else { layout.variants };
    map.iter().find(|(k, _)| *k == key).map_or("", |(_, v)| v)
}

/// The layouts a new user starts with: the interface language's, then English
/// for addresses and code.
pub fn defaults(locale: &str) -> Vec<String> {
    let mut codes: Vec<String> = find(locale).map(|l| l.code.to_string()).into_iter().collect();
    if locale != "en" {
        codes.push("en".into());
    }
    codes
}

/// Only codes that have a layout, in the order given, without repeats; the
/// defaults when none is left.
pub fn clean(codes: &[String], locale: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in codes {
        if find(c).is_some() && !out.contains(c) {
            out.push(c.clone());
        }
    }
    if out.is_empty() {
        defaults(locale)
    } else {
        out
    }
}

/// Every character a layout's keys type, capitals and the symbols page
/// included: what the virtual keyboard's keymap must hold.
pub fn characters(layout: &Layout) -> String {
    let mut out = String::new();
    let mut add = |s: &str| {
        for c in s.chars().filter(|c| *c != ' ') {
            for c in std::iter::once(c).chain(c.to_uppercase()) {
                if !out.contains(c) {
                    out.push(c);
                }
            }
        }
    };
    layout.rows.iter().chain(&SYMBOL_ROWS).for_each(|r| add(r));
    layout.variants.iter().chain(SYMBOL_VARIANTS).for_each(|(_, v)| add(v));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_layout_per_language_and_arabic() {
        assert_eq!(LAYOUTS.len(), 27);
        for l in crate::languages::LANGUAGES {
            assert!(find(l.code).is_some(), "{} has no layout", l.code);
        }
        assert!(find("ar").is_some_and(|l| l.rtl && !l.shift));
    }

    #[test]
    fn rows_fit_and_variants_belong_to_keys() {
        for l in LAYOUTS {
            for r in l.rows {
                assert!(r.split(' ').count() <= 12, "{}: {r}", l.code);
            }
            for (k, v) in l.variants {
                assert!(l.rows.iter().any(|r| r.split(' ').any(|x| x == *k)), "{}: no key {k}", l.code);
                assert!(!v.is_empty());
            }
        }
    }

    #[test]
    fn defaults_and_cleaning() {
        assert_eq!(defaults("it"), ["it", "en"]);
        assert_eq!(defaults("en"), ["en"]);
        assert_eq!(defaults("xx"), ["en"]);
        assert_eq!(clean(&["fr".into(), "xx".into(), "fr".into()], "it"), ["fr"]);
        assert_eq!(clean(&[], "it"), ["it", "en"]);
    }

    #[test]
    fn long_press() {
        let it = find("it").unwrap();
        assert_eq!(variants(it, "e", false), "èé");
        assert_eq!(variants(it, "e", true), "");
        assert_eq!(variants(it, "$", true), "€£¥");
    }

    #[test]
    fn characters_hold_capitals_and_symbols() {
        let c = characters(find("uk").unwrap());
        assert!(c.contains('Ґ') && c.contains('ї') && c.contains('€') && c.contains('7'));
        assert!(!c.contains(' '));
    }
}
