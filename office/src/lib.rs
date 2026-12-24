//! What Lite's office apps share (lite-word, lite-calc, lite-impress):
//!
//! - [`keep`]: what a save would drop from a file, and what is carried over as it is;
//! - [`shell`]: the window around a document (top, formatting row, status line, popups);
//! - [`start`]: the start page, the recent documents as cards;
//! - [`widget`]: the Recent documents desktop widget;
//! - [`jobs`]: work on threads;
//! - [`files`]: recent documents, saving in one step with earlier versions,
//!   recovery copies, the Trash;
//! - [`metafile`]: pictures made of drawing commands (WMF, EMF, SVM) as SVG;
//! - [`repair`]: what can still be read of a damaged package;
//! - [`strict`]: strict Open XML files as the usual kind;
//! - [`xml`]: XML by position, edits that leave the rest as it was;
//! - [`pdf`]: a PDF of drawn pages; [`shell::print`] hands one to Scan & Print.
pub mod crypt;
pub mod embed;
pub mod files;
pub mod jobs;
pub mod keep;
pub mod metafile;
pub mod pdf;
pub mod repair;
pub mod shell;
pub mod start;
pub mod strict;
pub mod widget;
pub mod xml;

const EN: &str = include_str!("../i18n/en.json");
const CATALOGS: &[(&str, &str)] = &[
    ("bg", include_str!("../i18n/bg.json")),
    ("cs", include_str!("../i18n/cs.json")),
    ("da", include_str!("../i18n/da.json")),
    ("de", include_str!("../i18n/de.json")),
    ("el", include_str!("../i18n/el.json")),
    ("es", include_str!("../i18n/es.json")),
    ("et", include_str!("../i18n/et.json")),
    ("fi", include_str!("../i18n/fi.json")),
    ("fr", include_str!("../i18n/fr.json")),
    ("ga", include_str!("../i18n/ga.json")),
    ("hr", include_str!("../i18n/hr.json")),
    ("hu", include_str!("../i18n/hu.json")),
    ("it", include_str!("../i18n/it.json")),
    ("lt", include_str!("../i18n/lt.json")),
    ("lv", include_str!("../i18n/lv.json")),
    ("mt", include_str!("../i18n/mt.json")),
    ("nl", include_str!("../i18n/nl.json")),
    ("pl", include_str!("../i18n/pl.json")),
    ("pt", include_str!("../i18n/pt.json")),
    ("ro", include_str!("../i18n/ro.json")),
    ("ru", include_str!("../i18n/ru.json")),
    ("sk", include_str!("../i18n/sk.json")),
    ("sl", include_str!("../i18n/sl.json")),
    ("sv", include_str!("../i18n/sv.json")),
    ("uk", include_str!("../i18n/uk.json")),
];

/// Loads the strings the office apps share (`lite.office.*`), built in for the 26 languages.
pub fn load_strings() {
    let lang = lite_ui::i18n::language();
    lite_ui::i18n::load_str(EN, CATALOGS.iter().find(|(c, _)| *c == lang).map(|(_, s)| *s));
}

/// The names of what a save would drop, as a list for a sentence.
pub fn lost_list(lost: &[keep::Lost]) -> String {
    lost.iter().map(|l| lite_ui::i18n::t(l.key())).collect::<Vec<_>>().join(", ")
}
