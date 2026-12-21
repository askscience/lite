//! Starter feeds offered per interface language. Nothing is subscribed
//! automatically: the window shows them on an empty list and the user adds
//! the ones they want with one tap.

use serde_json::{json, Value as Json};

/// (title, feed URL, kind).
type Starter = (&'static str, &'static str, &'static str);

/// Starters per language.
const STARTERS: &[(&str, &[Starter])] = &[
    (
        "it",
        &[
            ("ANSA", "https://www.ansa.it/sito/ansait_rss.xml", "news"),
            ("Il Post", "https://www.ilpost.it/feed", "news"),
            ("la Repubblica", "https://www.repubblica.it/rss/homepage/rss2.0.xml", "news"),
            ("Corriere della Sera", "https://xml2.corriereobjects.it/rss/homepage.xml", "news"),
            ("Wired Italia", "https://www.wired.it/feed/rss", "news"),
            ("Internazionale", "https://www.internazionale.it/sitemaps/rss.xml", "news"),
        ],
    ),
    (
        "en",
        &[
            ("BBC News", "https://feeds.bbci.co.uk/news/rss.xml", "news"),
            ("The Guardian: World", "https://www.theguardian.com/world/rss", "news"),
            ("NPR News", "https://feeds.npr.org/1001/rss.xml", "news"),
            ("Ars Technica", "https://feeds.arstechnica.com/arstechnica/index", "news"),
            ("Hacker News", "https://news.ycombinator.com/rss", "news"),
            ("NPR Up First", "https://feeds.npr.org/510318/podcast.xml", "podcast"),
            ("BBC Global News Podcast", "https://podcasts.files.bbci.co.uk/p02nq0gn.rss", "podcast"),
        ],
    ),
    (
        "de",
        &[
            ("tagesschau", "https://www.tagesschau.de/xml/rss2/", "news"),
            ("DER SPIEGEL", "https://www.spiegel.de/schlagzeilen/index.rss", "news"),
            ("heise online", "https://www.heise.de/rss/heise-atom.xml", "news"),
            ("Deutsche Welle", "https://rss.dw.com/xml/rss-de-all", "news"),
        ],
    ),
    (
        "fr",
        &[
            ("Le Monde", "https://www.lemonde.fr/rss/une.xml", "news"),
            ("France 24", "https://www.france24.com/fr/rss", "news"),
            ("franceinfo", "https://www.francetvinfo.fr/titres.rss", "news"),
        ],
    ),
    (
        "es",
        &[
            ("El País", "https://feeds.elpais.com/mrss-s/pages/ep/site/elpais.com/portada", "news"),
            ("BBC Mundo", "https://feeds.bbci.co.uk/mundo/rss.xml", "news"),
            ("RTVE Noticias", "https://api2.rtve.es/rss/temas_noticias.xml", "news"),
        ],
    ),
];

/// The starters for `lang` (a code such as "it" or "it-IT"); English when the
/// language has none, and English as a second group otherwise.
pub fn starters(lang: &str) -> Vec<Json> {
    let base = lang.split(['-', '_']).next().unwrap_or("en").to_ascii_lowercase();
    let mut out = Vec::new();
    let mut push = |code: &str| {
        if let Some((_, list)) = STARTERS.iter().find(|(c, _)| *c == code) {
            for (title, url, kind) in list.iter() {
                out.push(json!({ "title": title, "url": url, "kind": kind, "lang": code }));
            }
        }
    };
    if base != "en" && STARTERS.iter().any(|(c, _)| *c == base) {
        push(&base);
    }
    push("en");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn italian_first_then_english() {
        let s = starters("it-IT");
        assert_eq!(s[0]["lang"], "it");
        assert!(s.iter().any(|x| x["lang"] == "en"));
        assert!(starters("pl").iter().all(|x| x["lang"] == "en"));
        for (_, list) in STARTERS {
            for (_, url, _) in list.iter() {
                assert!(url.starts_with("https://"));
            }
        }
    }
}
