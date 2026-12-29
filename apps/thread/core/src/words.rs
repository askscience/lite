//! Words as a search compares them: small letters, no accents.

/// `s` in small letters without accents.
pub fn plain(s: &str) -> String {
    s.chars().flat_map(char::to_lowercase).map(base).collect()
}

fn base(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'ď' | 'đ' => 'd',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ę' | 'ě' => 'e',
        'ğ' => 'g',
        'ì' | 'í' | 'î' | 'ï' | 'ī' | 'ı' => 'i',
        'ł' => 'l',
        'ñ' | 'ń' | 'ň' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' => 'o',
        'ř' => 'r',
        'ś' | 'š' | 'ş' | 'ș' => 's',
        'ť' | 'ţ' | 'ț' => 't',
        'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' => 'u',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        c => c,
    }
}

/// The words of `s`, plain.
pub fn split(s: &str) -> Vec<String> {
    plain(s).split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect()
}

/// Every word of `query` starts a word of `text`. Scripts written without spaces
/// match anywhere.
pub fn matches(query: &[String], text: &str) -> bool {
    if query.is_empty() {
        return false;
    }
    let all = plain(text);
    let words: Vec<&str> = all.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    query.iter().all(|q| words.iter().any(|w| w.starts_with(q.as_str())) || q.chars().any(|c| c as u32 > 0x0e00) && all.contains(q.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_of_each_word() {
        let q = split("Citta tra");
        assert!(matches(&q, "Travel to the città"));
        assert!(!matches(&q, "Extra città"));
        assert!(!matches(&[], "anything"));
        assert!(matches(&split("旅行"), "リスボン旅行"));
    }
}
