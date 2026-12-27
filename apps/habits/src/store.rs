//! What the app keeps: a list of lines, in `~/.local/share/lite/habits/items.json`.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub text: String,
    /// The days it was done, as days since 1970.
    #[serde(default)]
    pub days: std::collections::BTreeSet<i64>,
}

impl Item {
    /// How many days in a row up to `today`; today not done yet does not break it.
    pub fn streak(&self, today: i64) -> usize {
        let last = if self.days.contains(&today) { today } else { today - 1 };
        (0..).take_while(|n| self.days.contains(&(last - n))).count()
    }
}

#[derive(Debug, Default)]
pub struct Store {
    pub items: Vec<Item>,
    file: PathBuf,
}

impl Store {
    pub fn load() -> Store {
        Store::open(lite_core::paths::data_dir("habits").join("items.json"))
    }

    fn open(file: PathBuf) -> Store {
        let items = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Store { items, file }
    }

    /// Written beside and put in place: a full disk never leaves half a file.
    fn save(&self) {
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(self.file.parent().unwrap_or(&self.file))?;
            let new = self.file.with_extension("new");
            std::fs::write(&new, serde_json::to_vec_pretty(&self.items)?)?;
            std::fs::rename(new, &self.file)
        };
        if let Err(e) = write() {
            eprintln!("lite-habits: {}: {e}", self.file.display());
        }
    }

    /// Adds a line on top; an empty one is not added.
    pub fn add(&mut self, text: &str) -> bool {
        let text = text.trim();
        if text.is_empty() {
            return false;
        }
        self.items.insert(0, Item { text: text.to_string(), days: Default::default() });
        self.save();
        true
    }

    /// Done or not on `day`.
    pub fn toggle(&mut self, i: usize, day: i64) {
        if let Some(item) = self.items.get_mut(i) {
            if !item.days.remove(&day) {
                item.days.insert(day);
            }
            self.save();
        }
    }

    pub fn remove(&mut self, i: usize) {
        if i < self.items.len() {
            self.items.remove(i);
            self.save();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_added_is_there_again() {
        let dir = std::env::temp_dir().join(format!("lite-habits-{}", std::process::id()));
        let file = dir.join("items.json");
        let mut s = Store::open(file.clone());
        assert!(!s.add("   "));
        assert!(s.add(" one ") && s.add("two"));
        s.toggle(1, 20000);
        s.toggle(1, 19999);
        s.toggle(1, 19997);
        s.remove(7);
        let again = Store::open(file);
        assert_eq!(again.items.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(), ["two", "one"]);
        assert_eq!((again.items[1].streak(20000), again.items[1].streak(20001), again.items[1].streak(20002)), (2, 2, 0));
        let _ = std::fs::remove_dir_all(dir);
    }
}
