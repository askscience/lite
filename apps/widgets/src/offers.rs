//! The widgets there are to add, and the search in them.
//!
//! A widget is found by its own name, its app's name, what it says it does and the
//! words people would type for it (`lite.widgets.words.<app>.<widget>` in the
//! catalogs: "cpu ram" for the system's), in the interface's language and in
//! English, with accents and case folded.

use lite_core::text::fold;
use lite_core::widgets::Manifest;
use lite_core::{apps, widgets::WidgetDef};
use lite_ui::i18n;

/// One widget in the list.
pub struct Offer {
    /// The manifest and the widget in it.
    pub at: (usize, usize),
    pub name: String,
    pub description: String,
    pub sizes: String,
    /// The app's icon in the icon library.
    pub icon: String,
    /// Folded: the names of the widget, those of the app, the words, the descriptions.
    find: [String; 4],
}

impl Offer {
    fn new(at: (usize, usize), man: &Manifest, def: &WidgetDef, english: &serde_json::Value) -> Offer {
        let lang = i18n::language();
        let (name, description) = def.text_in(lang);
        let app = |l: &str| apps::find(&man.app, l).map(|a| a.name).unwrap_or_default();
        let key = words_key(&man.app, &def.id);
        let words = if i18n::has(&key) { i18n::t(&key) } else { "" };
        Offer {
            at,
            name: name.to_string(),
            description: description.to_string(),
            sizes: def.sizes.iter().map(|s| format!("{}×{}", s.w, s.h)).collect::<Vec<_>>().join("  \u{00b7}  "),
            icon: glyph(&man.app),
            find: [
                fold(&format!("{name}\n{}", def.name)),
                fold(&format!("{}\n{}\n{}", app(lang), app("en"), man.app.trim_start_matches("lite-"))),
                fold(&format!("{words}\n{}", english[&key].as_str().unwrap_or(""))),
                fold(&format!("{description}\n{}", def.description)),
            ],
        }
    }

    /// How well the folded words of a query fit: smaller is better, `None` not at
    /// all. Each word must be somewhere: anywhere in a name, at the start of a word
    /// elsewhere ("ram" is not in "program").
    fn rank(&self, query: &[String]) -> Option<u32> {
        let mut sum = 0;
        for q in query {
            let [name, app, words, text] = &self.find;
            sum += if starts(name, q) {
                0
            } else if starts(app, q) {
                1
            } else if starts(words, q) {
                2
            } else if name.contains(q) || app.contains(q) {
                3
            } else if starts(text, q) {
                4
            } else {
                return None;
            };
        }
        Some(sum)
    }
}

/// Whether a word of `text` starts with `q`.
fn starts(text: &str, q: &str) -> bool {
    text.match_indices(q).any(|(i, _)| !text[..i].chars().next_back().is_some_and(char::is_alphanumeric))
}

/// The app's glyph; some apps come with a picture of their own instead, which has no
/// place among the glyphs of the list.
fn glyph(app: &str) -> String {
    match app {
        "lite-videos" => "ui/video".into(),
        "lite-happywalk" => "ui/walk".into(),
        "lite-oorbit" => "ui/rocket".into(),
        _ => apps::library_icon(app),
    }
}

pub fn words_key(app: &str, widget: &str) -> String {
    format!("lite.widgets.words.{}.{widget}", app.trim_start_matches("lite-"))
}

/// Every widget of the installed apps, by name.
pub fn all(manifests: &[Manifest], english: &str) -> Vec<Offer> {
    let english = serde_json::from_str(english).unwrap_or_default();
    let mut out: Vec<Offer> = manifests.iter().enumerate().flat_map(|(m, man)| man.widgets.iter().enumerate().map(move |(w, def)| ((m, w), man, def))).map(|(at, man, def)| Offer::new(at, man, def, &english)).collect();
    out.sort_by_key(|o| fold(&o.name));
    out
}

/// The offers that fit `query`, the best first; all of them for an empty one.
pub fn found(offers: &[Offer], query: &str) -> Vec<usize> {
    let words: Vec<String> = fold(query).split_whitespace().map(str::to_string).collect();
    let mut out: Vec<(u32, usize)> = offers.iter().enumerate().filter_map(|(i, o)| Some((o.rank(&words)?, i))).collect();
    out.sort();
    out.into_iter().map(|(_, i)| i).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const EN: &str = include_str!("../i18n/en.json");

    fn repo() -> Vec<Manifest> {
        let apps = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut out: Vec<Manifest> = std::fs::read_dir(apps)
            .unwrap()
            .flatten()
            .filter_map(|d| Manifest::parse(&format!("lite-{}", d.file_name().to_string_lossy()), &std::fs::read_to_string(d.path().join("data/widgets.json")).ok()?))
            .collect();
        out.sort_by(|a, b| a.app.cmp(&b.app));
        out
    }

    fn ids(m: &[Manifest], offers: &[Offer], q: &str) -> Vec<String> {
        found(offers, q).into_iter().map(|i| offers[i].at).map(|(a, w)| format!("{}/{}", m[a].app.trim_start_matches("lite-"), m[a].widgets[w].id)).collect()
    }

    #[test]
    fn people_find_widgets_by_their_own_words() {
        let m = repo();
        assert!(m.len() > 20, "{}", m.len());
        let offers = all(&m, EN);
        let first = |q: &str| ids(&m, &offers, q).first().cloned().unwrap_or_default();
        assert_eq!(first("cpu"), "monitor/system");
        assert_eq!(first("RAM"), "monitor/system");
        assert_eq!(first("song"), "music/now-playing");
        assert_eq!(first("email"), "mail/inbox");
        assert_eq!(first("mail unread"), "mail/inbox");
        assert_eq!(first("to-do"), "tasks/todo");
        assert_eq!(first("printer"), "scanprint/printer");
        assert!(ids(&m, &offers, "zzz").is_empty());
        assert_eq!(ids(&m, &offers, " ").len(), offers.len());
    }

    #[test]
    fn every_widget_has_its_words_in_every_language() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("i18n");
        let m = repo();
        let mut n = 0;
        for f in std::fs::read_dir(dir).unwrap().flatten() {
            let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(f.path()).unwrap()).unwrap();
            for man in &m {
                for w in &man.widgets {
                    let k = words_key(&man.app, &w.id);
                    assert!(v[&k].as_str().is_some_and(|s| !s.is_empty()), "{k} in {:?}", f.path());
                }
            }
            n += 1;
        }
        assert_eq!(n, 26);
    }

    #[test]
    fn a_word_is_matched_from_its_start() {
        assert!(starts("next train\nhome", "home"));
        assert!(!starts("program", "ram"));
        assert!(starts("cpu/ram", "ram"));
    }
}
