//! Downloaded word lists: one `fst` file per language, loaded on first use.
//!
//! Files live in `$LITE_KEYBOARD_WORDS_DIR`, else
//! `$XDG_DATA_HOME/lite/keyboard/words`, else
//! `~/.local/share/lite/keyboard/words`:
//!
//! - `<lang>.fst`  the word → frequency map ([`Lexicon::fst_bytes`]);
//! - `<lang>.json` what it is: words, source, when it was downloaded.
//!
//! A download runs in the background (the Settings row shows its state and
//! asks again); a finished one replaces the file atomically and the next
//! suggestion uses it.

use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Duration;

use serde_json::{json, Value};

use crate::languages::{find, Language, Source, LANGUAGES};
use crate::prepare::{parse_counts, prepare};
use crate::suggest::Lexicon;

/// Refuse anything bigger: our sources are under 25 MB.
const MAX_DOWNLOAD: usize = 64 * 1024 * 1024;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, PartialEq)]
enum Job {
    Downloading,
    Failed(String),
}

pub struct Store {
    dir: PathBuf,
    loaded: RwLock<HashMap<String, Arc<Lexicon>>>,
    jobs: Mutex<HashMap<String, Job>>,
}

pub fn store() -> &'static Store {
    static STORE: OnceLock<Store> = OnceLock::new();
    STORE.get_or_init(|| Store::new(words_dir()))
}

fn words_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("LITE_KEYBOARD_WORDS_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    crate::data_dir().join("words")
}

impl Store {
    pub fn new(dir: PathBuf) -> Store {
        Store { dir, loaded: RwLock::new(HashMap::new()), jobs: Mutex::new(HashMap::new()) }
    }

    fn fst_path(&self, lang: &str) -> PathBuf {
        self.dir.join(format!("{lang}.fst"))
    }

    fn meta_path(&self, lang: &str) -> PathBuf {
        self.dir.join(format!("{lang}.json"))
    }

    /// Whether the word list for `lang` is on disk (it may not be loaded yet).
    pub fn installed(&self, lang: &str) -> bool {
        self.fst_path(lang).exists()
    }

    /// Whether any download runs now.
    pub fn downloading(&self) -> bool {
        self.jobs.lock().is_ok_and(|j| j.values().any(|j| *j == Job::Downloading))
    }

    /// Drops the loaded word lists except `keep`'s (they are read again when
    /// wanted): one language is a few MB in memory.
    pub fn keep_only(&self, keep: &str) {
        if let Ok(mut loaded) = self.loaded.write() {
            loaded.retain(|l, _| l == keep);
        }
    }

    /// The word list for `lang`, when it has been downloaded.
    pub fn lexicon(&self, lang: &str) -> Option<Arc<Lexicon>> {
        find(lang)?;
        if let Some(lx) = self.loaded.read().ok()?.get(lang) {
            return Some(lx.clone());
        }
        let bytes = std::fs::read(self.fst_path(lang)).ok()?;
        match Lexicon::from_fst_bytes(bytes) {
            Ok(lx) => {
                let lx = Arc::new(lx);
                if let Ok(mut loaded) = self.loaded.write() {
                    loaded.insert(lang.to_string(), lx.clone());
                }
                Some(lx)
            }
            Err(err) => {
                eprintln!("lite-keyboard: the {lang} word list is unreadable ({err}); download it again");
                None
            }
        }
    }

    /// Keep a prepared list on disk and in memory.
    pub fn save(&self, lang: &Language, words: Vec<(String, u64)>) -> Result<Value, String> {
        let lexicon = Lexicon::from_words(words);
        std::fs::create_dir_all(&self.dir).map_err(|e| format!("cannot create {}: {e}", self.dir.display()))?;
        let fst = self.fst_path(lang.code);
        let tmp = fst.with_extension("fst.tmp");
        std::fs::write(&tmp, lexicon.fst_bytes()).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &fst).map_err(|e| format!("cannot replace {}: {e}", fst.display()))?;
        let meta = json!({
            "words": lexicon.len(),
            "source": lang.source.url(),
            "downloaded_at": chrono_now(),
        });
        std::fs::write(self.meta_path(lang.code), meta.to_string()).map_err(|e| e.to_string())?;
        if let Ok(mut loaded) = self.loaded.write() {
            loaded.insert(lang.code.to_string(), Arc::new(lexicon));
        }
        Ok(self.info(lang))
    }

    pub fn remove(&self, lang: &str) -> bool {
        if let Ok(mut loaded) = self.loaded.write() {
            loaded.remove(lang);
        }
        let had = std::fs::remove_file(self.fst_path(lang)).is_ok();
        let _ = std::fs::remove_file(self.meta_path(lang));
        if let Ok(mut jobs) = self.jobs.lock() {
            jobs.remove(lang);
        }
        had
    }

    /// One language's row for Settings.
    pub fn info(&self, lang: &Language) -> Value {
        let job = self.jobs.lock().ok().and_then(|j| j.get(lang.code).cloned());
        let file = std::fs::metadata(self.fst_path(lang.code)).ok();
        let meta: Value = std::fs::read_to_string(self.meta_path(lang.code))
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or(Value::Null);
        let state = match (&job, &file) {
            (Some(Job::Downloading), _) => "downloading",
            (_, Some(_)) => "installed",
            (Some(Job::Failed(_)), None) => "failed",
            (None, None) => "missing",
        };
        json!({
            "lang": lang.code,
            "state": state,
            "bytes": file.map(|m| m.len()),
            "words": meta.get("words"),
            "downloaded_at": meta.get("downloaded_at"),
            "credit": lang.source.credit(),
            "error": match job { Some(Job::Failed(e)) => Some(e), _ => None },
        })
    }

    pub fn all(&self) -> Vec<Value> {
        LANGUAGES.iter().map(|l| self.info(l)).collect()
    }

    /// Mark `lang` as downloading; false when it already is.
    fn begin(&self, lang: &str) -> bool {
        let Ok(mut jobs) = self.jobs.lock() else { return false };
        if jobs.get(lang) == Some(&Job::Downloading) {
            return false;
        }
        jobs.insert(lang.to_string(), Job::Downloading);
        true
    }

    fn finish(&self, lang: &str, result: Result<(), String>) {
        if let Ok(mut jobs) = self.jobs.lock() {
            match result {
                Ok(()) => {
                    jobs.remove(lang);
                }
                Err(e) => {
                    eprintln!("lite-keyboard: downloading the {lang} word list failed: {e}");
                    jobs.insert(lang.to_string(), Job::Failed(e));
                }
            }
        }
    }
}



/// Starts downloading `lang` on a thread of its own and calls `done` when it is
/// over, well or not ([`Store::info`] says which). False when it already runs.
pub fn start_download(lang: &'static Language, done: impl FnOnce() + Send + 'static) -> bool {
    if !store().begin(lang.code) {
        return false;
    }
    std::thread::spawn(move || {
        let result = download(lang);
        store().finish(lang.code, result);
        done();
    });
    true
}

fn download(lang: &'static Language) -> Result<(), String> {
    let url = lang.source.url();
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(DOWNLOAD_TIMEOUT)
        .user_agent("Lite keyboard")
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client.get(&url).send().map_err(|e| format!("cannot reach {url}: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("{url} answered {}", resp.status()));
    }
    let mut body: Vec<u8> = Vec::new();
    resp.take(MAX_DOWNLOAD as u64 + 1).read_to_end(&mut body).map_err(|e| e.to_string())?;
    if body.len() > MAX_DOWNLOAD {
        return Err("the word list is larger than expected".into());
    }
    let text = match lang.source {
        Source::FrequencyWords(_) => String::from_utf8_lossy(&body).into_owned(),
        Source::Leipzig(_) => leipzig_words(&body)?,
    };
    drop(body);
    let words = prepare(lang, parse_counts(&text));
    if words.len() < 1000 {
        return Err(format!("the {} word list has only {} words", lang.code, words.len()));
    }
    store().save(lang, words).map(|_| ())
}

/// The `*-words.txt` member of a Leipzig corpus archive.
pub fn leipzig_words(tar_gz: &[u8]) -> Result<String, String> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(tar_gz));
    for entry in archive.entries().map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let is_words = entry.path().map(|p| p.to_string_lossy().ends_with("-words.txt")).unwrap_or(false);
        if is_words {
            let mut text = String::new();
            entry
                .take(MAX_DOWNLOAD as u64)
                .read_to_string(&mut text)
                .map_err(|e| e.to_string())?;
            return Ok(text);
        }
    }
    Err("the archive has no word list".into())
}

/// Seconds since the epoch, as text (no date crate needed for a label the
/// page formats itself).
fn chrono_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_store(name: &str) -> Store {
        let dir = std::env::temp_dir().join(format!("kbd-words-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Store::new(dir)
    }

    #[test]
    fn save_load_remove() {
        let st = tmp_store("roundtrip");
        let it = find("it").unwrap();
        assert!(st.lexicon("it").is_none());
        assert_eq!(st.info(it)["state"], "missing");
        st.save(it, vec![("casa".into(), 100), ("caso".into(), 50), ("perché".into(), 70)]).unwrap();
        let info = st.info(it);
        assert_eq!(info["state"], "installed");
        assert_eq!(info["words"], 3);
        // A fresh store (another process) loads it from disk.
        let again = Store::new(st.dir.clone());
        let lx = again.lexicon("it").unwrap();
        assert_eq!(lx.freq("perché"), Some(70));
        assert!(again.remove("it"));
        assert!(again.lexicon("it").is_none());
        assert_eq!(again.info(it)["state"], "missing");
        let _ = std::fs::remove_dir_all(&st.dir);
    }

    #[test]
    fn unknown_language_has_no_list() {
        assert!(tmp_store("unknown").lexicon("xx").is_none());
    }

    #[test]
    fn download_state() {
        let st = tmp_store("jobs");
        assert!(st.begin("fr"));
        assert!(!st.begin("fr"), "one download at a time");
        assert_eq!(st.info(find("fr").unwrap())["state"], "downloading");
        st.finish("fr", Err("offline".into()));
        let info = st.info(find("fr").unwrap());
        assert_eq!(info["state"], "failed");
        assert_eq!(info["error"], "offline");
        assert!(st.begin("fr"), "a failed download can be retried");
    }

    #[test]
    fn reads_a_leipzig_archive() {
        let mut tar_bytes = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut tar_bytes);
            let body = b"1\tduine\t927\n2\tMar\t764\n";
            let mut header = tar::Header::new_gnu();
            header.set_size(body.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder.append_data(&mut header, "gle_x/gle_x-words.txt", &body[..]).unwrap();
            builder.finish().unwrap();
        }
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        std::io::Write::write_all(&mut gz, &tar_bytes).unwrap();
        let text = leipzig_words(&gz.finish().unwrap()).unwrap();
        assert_eq!(parse_counts(&text).len(), 2);
    }
}

#[cfg(test)]
mod live {
    use super::*;

    /// Downloads every language's list (network!) and prints a sample:
    /// `cargo test -p lite-keyboard-core --release live -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn every_language_downloads_and_suggests() {
        let samples: &[(&str, &[&str])] = &[
            ("bg", &["здр", "благодар", "кажи"]), ("cs", &["dek", "dekuji", "prosim"]),
            ("da", &["tak", "hvordn", "maske"]), ("de", &["dan", "vielleich", "schoen"]),
            ("el", &["ευχαρ", "καλημερα", "γιατι"]), ("en", &["thnk", "becuase", "tomorow"]),
            ("es", &["grac", "tambien", "manana"]), ("et", &["aitäh", "tere", "kuidsa"]),
            ("fi", &["kiit", "hyva", "huomena"]), ("fr", &["merc", "aujourd", "tres"]),
            ("ga", &["dui", "gaeilg", "failte"]), ("hr", &["hval", "dobro", "zasto"]),
            ("hu", &["kosz", "koszonom", "holnap"]), ("it", &["grazei", "perche", "cas"]),
            ("lt", &["aci", "labas", "rytoj"]), ("lv", &["pald", "labdien", "riit"]),
            ("mt", &["grazz", "ghaliex", "issa"]), ("nl", &["bedan", "misschein", "alsjeblieft"]),
            ("pl", &["dzieku", "zolw", "prosze"]), ("pt", &["obrig", "voce", "amanha"]),
            ("ro", &["mult", "multumesc", "maine"]), ("ru", &["спас", "спосибо", "завтр"]),
            ("sk", &["dakuj", "prosim", "zajtra"]), ("sl", &["hval", "jutri", "zakaj"]),
            ("sv", &["tack", "imorgn", "kanske"]), ("uk", &["дяк", "дякую", "завтр"]),
        ];
        let none = HashMap::new();
        for (code, words) in samples {
            let lang = find(code).unwrap();
            let t = std::time::Instant::now();
            let r = reqwest::blocking::get(lang.source.url()).unwrap();
            assert!(r.status().is_success(), "{code}: {}", r.status());
            let body = r.bytes().unwrap().to_vec();
            let text = match lang.source {
                Source::FrequencyWords(_) => String::from_utf8_lossy(&body).into_owned(),
                Source::Leipzig(_) => leipzig_words(&body).unwrap(),
            };
            let list = prepare(lang, parse_counts(&text));
            let lx = Lexicon::from_words(list.clone());
            let bytes = lx.fst_bytes().len();
            println!("{code}: {} words, {} KB fst, {} KB download, {:?}", lx.len(), bytes / 1024, body.len() / 1024, t.elapsed());
            for w in *words {
                let t = std::time::Instant::now();
                let s = lx.suggest(w, &none);
                println!("   {w:>12} {:>5}µs {:?} auto={:?}", t.elapsed().as_micros(), s.items, s.autocorrect);
            }
            assert!(lx.len() > 10_000, "{code}: only {} words", lx.len());
        }
    }
}
