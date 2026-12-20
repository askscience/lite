//! Names shown for the theme sections and keys, from the translation catalogs.
//!
//! A key without a name in the catalogs (an app's own, say) shows its key turned into words.

use lite_ui::i18n;

/// Name of a section (`palette`, `dock`...).
pub fn section(s: &str) -> String {
    let n = i18n::tn("lite.theme.section", s);
    if n.is_empty() { words(s) } else { n.to_string() }
}

/// Name of a key (`dock.radius`...).
pub fn key(k: &str) -> String {
    let n = i18n::tn("lite.theme.key", k);
    if n.is_empty() { words(k.rsplit('.').next().unwrap_or(k)) } else { n.to_string() }
}

/// Name of one word of a choice key (`icons.set` = `infinity`).
pub fn choice(k: &str, word: &str) -> String {
    let n = i18n::tn("lite.theme.choice", &format!("{k}.{word}"));
    if n.is_empty() { words(word) } else { n.to_string() }
}

/// Name of a theme: the built-in ones are translated, the others keep their own.
pub fn theme_name(id: &str, name: &str) -> String {
    let n = i18n::tn("lite.theme.theme", id);
    if n.is_empty() { name.to_string() } else { n.to_string() }
}

/// Strings of the editor itself.
pub fn ui(k: &str) -> &'static str {
    i18n::tn("lite.theme", k)
}

/// "3 changes", with the plural form of the language.
pub fn changes(count: usize) -> String {
    i18n::tp("lite.theme.changes", count as i64, &[])
}

/// `user_bubble` becomes `User bubble`.
fn words(s: &str) -> String {
    let s = s.replace('_', " ");
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}
