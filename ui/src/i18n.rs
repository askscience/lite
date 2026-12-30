//! Translations, in LiteAura's catalog format.
//!
//! A catalog is a flat JSON object in `<dir>/<code>.json`, the same files LiteAura's
//! plugins ship in `web/i18n/`, so they are reused as they are:
//!
//! ```json
//! { "plugin.calculator.display.error": "Errore",
//!   "plugin.files.count.one": "{count} file",
//!   "plugin.files.count.other": "{count} files" }
//! ```
//!
//! Keys are dotted. Placeholders are `{name}`, filled by [`tf`]; [`tp`] picks the
//! plural form (`<key>.one`, `.two`, `.few`, `.many`, `.other`) for a count. English
//! is the reference catalog and the fallback: a key missing from the active language
//! shows its English text, a key missing everywhere shows the key itself.
//!
//! Only the active language and English are read, once; a lookup is a hash probe
//! that returns a `&'static str`, with no allocation.
//!
//! Each thread has its own table: one that never loaded a catalog (a worker) reads
//! the ones the main thread loaded with [`load`], at its first message.
//!
//! ```no_run
//! use lite_ui::i18n;
//! i18n::load("lite-calculator", r#"{"plugin.calculator.widget.calculator.name": "Calculator"}"#);
//! let title = i18n::t("plugin.calculator.widget.calculator.name");
//! let n = i18n::tp("plugin.calculator.history.count", 3, &[]);
//! ```

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

thread_local! {
    static TABLE: RefCell<Table> = RefCell::new(Table::default());
}

/// What the main thread loaded with [`load`], for the other threads.
static LOADED: Mutex<Vec<(String, &'static str)>> = Mutex::new(Vec::new());

#[derive(Default)]
struct Table {
    /// Whether this thread has looked at [`LOADED`].
    asked: bool,
    lang: Option<&'static str>,
    /// The active language's messages.
    active: HashMap<&'static str, &'static str>,
    /// English, for keys the active language lacks.
    english: HashMap<&'static str, &'static str>,
}

/// The interface language: `LITE_LANG`, else the one chosen in Settings
/// ([`language_file`]), else the POSIX locale (`LC_ALL`, `LC_MESSAGES`,
/// `LANG`), as a catalog code (`it`, `pt`, ...). Default `en`.
pub fn language() -> &'static str {
    TABLE.with(|t| {
        if let Some(l) = t.borrow().lang {
            return l;
        }
        let l: &'static str = Box::leak(detect().into_boxed_str());
        t.borrow_mut().lang = Some(l);
        l
    })
}

/// Where Settings › Language and region keeps the chosen language: one
/// catalog code (`it`); missing or empty is the system's.
pub fn language_file() -> PathBuf {
    crate::theme::config_dir().join("language")
}

/// The language chosen in Settings, if any.
pub fn chosen_language() -> Option<String> {
    let v = std::fs::read_to_string(language_file()).ok()?;
    let code = code_of(&v);
    (!code.is_empty()).then_some(code)
}

/// "it_IT.UTF-8" -> "it"; "C" and "POSIX" say nothing (empty).
fn code_of(v: &str) -> String {
    let code: String = v.trim().chars().take_while(|c| c.is_ascii_alphabetic()).collect::<String>().to_ascii_lowercase();
    if code.len() >= 2 && code != "c" && code != "posix" {
        code
    } else {
        String::new()
    }
}

fn detect() -> String {
    let env = |var: &str| std::env::var(var).ok().map(|v| code_of(&v)).filter(|c| !c.is_empty());
    if let Some(c) = env("LITE_LANG") {
        return c;
    }
    if let Some(c) = chosen_language() {
        return c;
    }
    system_language()
}

/// The language the system's locale names (what "Automatic" means).
/// `LITE_SYSTEM_LANG` is that locale as it was before lite-session gave the
/// session the language chosen in Settings.
pub fn system_language() -> String {
    ["LITE_SYSTEM_LANG", "LC_ALL", "LC_MESSAGES", "LANG"].iter().filter_map(|v| std::env::var(v).ok()).map(|v| code_of(&v)).find(|c| !c.is_empty()).unwrap_or_else(|| "en".into())
}

/// Where the catalogs of `app` are installed: `$LITE_I18N_DIR/<app>`, else
/// `<prefix>/share/lite/i18n/<app>` next to the running binary's `bin/`.
pub fn catalog_dir(app: &str) -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("LITE_I18N_DIR") {
        return Some(PathBuf::from(d).join(app));
    }
    let exe = std::env::current_exe().ok()?;
    let own = exe.parent()?.parent()?.join("share/lite/i18n").join(app);
    // A program outside of bin/ (the experimental session's) may use another package's.
    let shared = ["/usr/share", "/usr/local/share"].map(|d| PathBuf::from(d).join("lite/i18n").join(app));
    Some(shared.into_iter().find(|d| !own.is_dir() && d.is_dir()).unwrap_or(own))
}

/// Loads the catalogs of `app`: the active language's file from [`catalog_dir`],
/// and `english` (the app's `en.json`, usually built in with `include_str!`) as the
/// fallback. Can be called for several catalogs (an app and a shared one); later
/// keys win.
pub fn load(app: &str, english: &'static str) {
    if std::thread::current().name() == Some("main") {
        LOADED.lock().unwrap_or_else(|e| e.into_inner()).push((app.to_string(), english));
    }
    add(app, english);
}

fn add(app: &str, english: &str) {
    let lang = language();
    let en = parse(english);
    let active = if lang == "en" {
        HashMap::new()
    } else {
        catalog_dir(app)
            .and_then(|d| std::fs::read_to_string(d.join(format!("{lang}.json"))).ok())
            .map(|s| parse(&s))
            .unwrap_or_default()
    };
    TABLE.with(|t| {
        let mut t = t.borrow_mut();
        t.english.extend(en);
        t.active.extend(active);
    });
}

/// Loads catalogs a library carries inside the binary (lite-ui's file
/// chooser): `english` is the fallback, `active` the active language's text
/// when the library has one. Later keys win, as with [`load`].
pub fn load_str(english: &str, active: Option<&str>) {
    let en = parse(english);
    let active = active.map(parse).unwrap_or_default();
    TABLE.with(|t| {
        let mut t = t.borrow_mut();
        t.english.extend(en);
        t.active.extend(active);
    });
}

/// Loads catalogs from a directory directly (tests, tools): `en.json` and the
/// active language's file.
pub fn load_dir(dir: &std::path::Path) {
    let read = |code: &str| std::fs::read_to_string(dir.join(format!("{code}.json"))).ok();
    let en = read("en").map(|s| parse(&s)).unwrap_or_default();
    let lang = language();
    let active = if lang == "en" { HashMap::new() } else { read(lang).map(|s| parse(&s)).unwrap_or_default() };
    TABLE.with(|t| {
        let mut t = t.borrow_mut();
        t.english.extend(en);
        t.active.extend(active);
    });
}

/// Reads a flat catalog. Strings are kept for the life of the process.
fn parse(src: &str) -> HashMap<&'static str, &'static str> {
    let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(src) else {
        eprintln!("lite-ui: a translation catalog is not a JSON object");
        return HashMap::new();
    };
    map.into_iter()
        .filter_map(|(k, v)| match v {
            serde_json::Value::String(s) => Some((&*Box::leak(k.into_boxed_str()), &*Box::leak(s.into_boxed_str()))),
            _ => None,
        })
        .collect()
}

/// Gives a thread with no catalog the main thread's, once.
fn borrow_catalogs() {
    let empty = TABLE.with(|t| {
        let mut t = t.borrow_mut();
        !std::mem::replace(&mut t.asked, true) && t.english.is_empty() && t.active.is_empty()
    });
    if empty {
        let all = LOADED.lock().unwrap_or_else(|e| e.into_inner()).clone();
        for (app, english) in all {
            add(&app, english);
        }
    }
}

fn lookup(key: &str) -> Option<&'static str> {
    if !TABLE.with(|t| t.borrow().asked) {
        borrow_catalogs();
    }
    TABLE.with(|t| {
        let t = t.borrow();
        t.active.get(key).or_else(|| t.english.get(key)).copied()
    })
}

/// The message for `key` in the active language (English, then the key itself,
/// when missing).
pub fn t(key: &str) -> &str {
    lookup(key).unwrap_or(key)
}

/// The message for `<prefix>.<name>`, for keys picked at run time (a menu item's
/// name). The key is built in a buffer kept between calls: no allocation.
pub fn tn(prefix: &str, name: &str) -> &'static str {
    thread_local! {
        static KEY: RefCell<String> = RefCell::new(String::with_capacity(64));
    }
    KEY.with(|k| {
        let mut k = k.borrow_mut();
        k.clear();
        k.push_str(prefix);
        k.push('.');
        k.push_str(name);
        lookup(&k).unwrap_or("")
    })
}

/// Whether `key` has a message (in the active language or English).
pub fn has(key: &str) -> bool {
    lookup(key).is_some()
}

/// The message for `key` with its `{name}` placeholders filled from `params`.
pub fn tf(key: &str, params: &[(&str, &str)]) -> String {
    fill(t(key), params)
}

/// The plural form of `key` for `count` (`<key>.<category>`, then `<key>.other`),
/// with `{count}` and `params` filled.
pub fn tp(key: &str, count: i64, params: &[(&str, &str)]) -> String {
    let cat = plural(language(), count);
    let msg = lookup(&format!("{key}.{cat}")).or_else(|| lookup(&format!("{key}.other"))).unwrap_or(key);
    let n = count.to_string();
    let mut all = Vec::with_capacity(params.len() + 1);
    all.push(("count", n.as_str()));
    all.extend_from_slice(params);
    fill(msg, &all)
}

/// Fills `{name}` placeholders; unknown ones stay as they are.
pub fn fill(msg: &str, params: &[(&str, &str)]) -> String {
    if params.is_empty() || !msg.contains('{') {
        return msg.to_string();
    }
    let mut out = String::with_capacity(msg.len() + 16);
    let mut rest = msg;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close) if after[..close].chars().all(|c| c.is_alphanumeric() || c == '_') => {
                let name = &after[..close];
                match params.iter().find(|(k, _)| *k == name) {
                    Some((_, v)) => out.push_str(v),
                    None => {
                        out.push('{');
                        out.push_str(name);
                        out.push('}');
                    }
                }
                rest = &after[close + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The CLDR plural category of an integer `n` in language `lang`, for the
/// languages LiteAura ships.
pub fn plural(lang: &str, n: i64) -> &'static str {
    let n = n.unsigned_abs();
    let (m10, m100) = (n % 10, n % 100);
    match lang {
        "fr" | "pt" => {
            if n <= 1 {
                "one"
            } else {
                "other"
            }
        }
        "cs" | "sk" => match n {
            1 => "one",
            2..=4 => "few",
            _ => "other",
        },
        "pl" => {
            if n == 1 {
                "one"
            } else if (2..=4).contains(&m10) && !(12..=14).contains(&m100) {
                "few"
            } else {
                "many"
            }
        }
        "ru" | "uk" => {
            if m10 == 1 && m100 != 11 {
                "one"
            } else if (2..=4).contains(&m10) && !(12..=14).contains(&m100) {
                "few"
            } else {
                "many"
            }
        }
        "hr" => {
            if m10 == 1 && m100 != 11 {
                "one"
            } else if (2..=4).contains(&m10) && !(12..=14).contains(&m100) {
                "few"
            } else {
                "other"
            }
        }
        "sl" => match m100 {
            1 => "one",
            2 => "two",
            3 | 4 => "few",
            _ => "other",
        },
        "lt" => {
            if m10 == 1 && !(11..=19).contains(&m100) {
                "one"
            } else if (2..=9).contains(&m10) && !(11..=19).contains(&m100) {
                "few"
            } else {
                "other"
            }
        }
        "lv" => {
            if m10 == 0 || (11..=19).contains(&m100) {
                "zero"
            } else if m10 == 1 && m100 != 11 {
                "one"
            } else {
                "other"
            }
        }
        "ro" => {
            if n == 1 {
                "one"
            } else if n == 0 || (1..=19).contains(&m100) {
                "few"
            } else {
                "other"
            }
        }
        "ga" => match n {
            1 => "one",
            2 => "two",
            3..=6 => "few",
            7..=10 => "many",
            _ => "other",
        },
        "mt" => {
            if n == 1 {
                "one"
            } else if n == 2 {
                "two"
            } else if n == 0 || (3..=10).contains(&m100) {
                "few"
            } else if (11..=19).contains(&m100) {
                "many"
            } else {
                "other"
            }
        }
        _ => {
            if n == 1 {
                "one"
            } else {
                "other"
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_placeholders() {
        assert_eq!(fill("{count} of {total}", &[("count", "2"), ("total", "5")]), "2 of 5");
        assert_eq!(fill("keep {unknown} and {", &[("x", "1")]), "keep {unknown} and {");
        assert_eq!(fill("no params", &[]), "no params");
    }

    #[test]
    fn plural_categories() {
        assert_eq!(plural("en", 1), "one");
        assert_eq!(plural("en", 0), "other");
        assert_eq!(plural("fr", 0), "one");
        assert_eq!(plural("pl", 22), "few");
        assert_eq!(plural("pl", 25), "many");
        assert_eq!(plural("ru", 21), "one");
        assert_eq!(plural("ru", 11), "many");
        assert_eq!(plural("cs", 3), "few");
        assert_eq!(plural("ga", 8), "many");
    }

    /// A worker thread says the same words as the window, not their keys.
    #[test]
    fn a_worker_reads_the_main_threads_catalogs() {
        LOADED.lock().unwrap().push(("lite-none".into(), r#"{"worker.word": "Hello"}"#));
        assert_eq!(std::thread::spawn(|| t("worker.word").to_string()).join().unwrap(), "Hello");
    }

    #[test]
    fn english_is_the_fallback() {
        let en = parse(r#"{"a.b": "Hello", "n.one": "{count} item", "n.other": "{count} items"}"#);
        TABLE.with(|t| {
            let mut t = t.borrow_mut();
            t.lang = Some("en");
            t.english = en;
            t.active = parse(r#"{"a.b": "Ciao"}"#);
        });
        assert_eq!(t("a.b"), "Ciao");
        assert_eq!(t("missing.key"), "missing.key");
        assert_eq!(tp("n", 1, &[]), "1 item");
        assert_eq!(tp("n", 4, &[]), "4 items");
    }
}
