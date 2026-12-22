//! The words the keyboard learned from the user's typing, one file per
//! language (`<data>/learned/<lang>.txt`, `word uses` lines); LiteAura keeps
//! them in its `keyboard_words` table. They raise a word in the strip.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::languages::find;

/// Words given to one suggestion: those with the typed word's first letter,
/// most used first.
const PER_QUERY: usize = 2000;
/// Words kept per language; beyond it the least used go.
const KEEP: usize = 10_000;
const MAX_WORD: usize = 40;

/// A word worth learning: letters, at most one trailing apostrophe.
pub fn learnable(word: &str) -> bool {
    let n = word.chars().count();
    (2..=MAX_WORD).contains(&n)
        && word.trim_end_matches('\'').chars().all(char::is_alphabetic)
        && word.chars().filter(|&c| c == '\'').count() <= 1
}

pub struct Learned {
    dir: PathBuf,
    langs: HashMap<String, Words>,
}

#[derive(Default)]
struct Words {
    uses: HashMap<String, u32>,
    dirty: bool,
}

impl Learned {
    pub fn new(dir: PathBuf) -> Learned {
        Learned { dir, langs: HashMap::new() }
    }

    fn path(dir: &Path, lang: &str) -> PathBuf {
        dir.join(format!("{lang}.txt"))
    }

    fn words(&mut self, lang: &str) -> &mut Words {
        let dir = &self.dir;
        self.langs.entry(lang.to_string()).or_insert_with(|| {
            let text = std::fs::read_to_string(Self::path(dir, lang)).unwrap_or_default();
            let uses = text
                .lines()
                .filter_map(|l| l.split_once(' '))
                .filter_map(|(w, n)| Some((w.to_string(), n.trim().parse().ok()?)))
                .collect();
            Words { uses, dirty: false }
        })
    }

    /// Counts one use of `word`. False when it is not a word worth keeping.
    pub fn learn(&mut self, lang: &str, word: &str) -> bool {
        let word = word.trim().to_lowercase();
        if find(lang).is_none() || !learnable(&word) {
            return false;
        }
        let w = self.words(lang);
        let n = w.uses.entry(word).or_insert(0);
        *n = n.saturating_add(1);
        w.dirty = true;
        true
    }

    /// The learned words that can matter for `typed`.
    pub fn like(&mut self, lang: &str, typed: &str) -> HashMap<String, u32> {
        let Some(first) = typed.to_lowercase().chars().next() else { return HashMap::new() };
        let mut v: Vec<(&String, u32)> = self.words(lang).uses.iter().filter(|(w, _)| w.starts_with(first)).map(|(w, n)| (w, *n)).collect();
        if v.len() > PER_QUERY {
            v.select_nth_unstable_by(PER_QUERY, |a, b| b.1.cmp(&a.1));
            v.truncate(PER_QUERY);
        }
        v.into_iter().map(|(w, n)| (w.clone(), n)).collect()
    }

    pub fn dirty(&self) -> bool {
        self.langs.values().any(|w| w.dirty)
    }

    /// Writes what changed (readable by the user only).
    pub fn save(&mut self) -> std::io::Result<()> {
        for (lang, w) in self.langs.iter_mut().filter(|(_, w)| w.dirty) {
            let mut list: Vec<(&String, &u32)> = w.uses.iter().collect();
            list.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
            list.truncate(KEEP);
            let text: String = list.iter().map(|(w, n)| format!("{w} {n}\n")).collect();
            crate::write_private(&Self::path(&self.dir, lang), text.as_bytes())?;
            w.dirty = false;
        }
        Ok(())
    }

    /// Forgets the learned words of every language.
    pub fn forget(&mut self) {
        self.langs.clear();
        let _ = std::fs::remove_dir_all(&self.dir);
    }

    /// Whether anything was learned.
    pub fn any(&self) -> bool {
        self.langs.values().any(|w| !w.uses.is_empty()) || std::fs::read_dir(&self.dir).is_ok_and(|mut d| d.next().is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn learns_only_words() {
        assert!(learnable("liteaura"));
        assert!(learnable("dell'"));
        assert!(learnable("perché"));
        assert!(!learnable("a"));
        assert!(!learnable("abc123"));
        assert!(!learnable("http://x"));
        assert!(!learnable("l''"));
    }

    #[test]
    fn counts_saves_and_forgets() {
        let dir = std::env::temp_dir().join(format!("lite-kbd-learned-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut l = Learned::new(dir.clone());
        assert!(!l.any());
        assert!(l.learn("it", "Casa") && l.learn("it", "casa") && l.learn("it", "perché"));
        assert!(!l.learn("xx", "casa") && !l.learn("it", "a1"));
        assert_eq!(l.like("it", "C"), HashMap::from([("casa".to_string(), 2)]));
        assert!(l.dirty());
        l.save().unwrap();
        assert!(!l.dirty());
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(dir.join("it.txt")).unwrap().permissions().mode() & 0o777, 0o600);
        let mut again = Learned::new(dir.clone());
        assert!(again.any());
        assert_eq!(again.like("it", "per")["perché"], 1);
        assert!(again.like("en", "c").is_empty());
        again.forget();
        assert!(!again.any() && !dir.exists());
    }
}
