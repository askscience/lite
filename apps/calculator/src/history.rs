//! The calculation log, in `~/.local/share/lite/calculator/history.json` (newest
//! first). LiteAura kept it in the server's database (`calculator_history`).

use std::path::PathBuf;

/// How many calculations are kept.
const KEEP: usize = 200;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub expression: String,
    pub result: String,
}

pub struct History {
    path: PathBuf,
    pub items: Vec<Entry>,
}

impl History {
    pub fn load() -> History {
        let path = lite_core::paths::data_dir("calculator").join("history.json");
        let items = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|e| {
                Some(Entry { expression: e.get("expression")?.as_str()?.to_string(), result: e.get("result")?.as_str()?.to_string() })
            })
            .collect();
        History { path, items }
    }

    pub fn push(&mut self, expression: &str, result: &str) {
        self.items.insert(0, Entry { expression: expression.into(), result: result.into() });
        self.items.truncate(KEEP);
        self.save();
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.save();
    }

    fn save(&self) {
        let v: Vec<_> = self.items.iter().map(|e| serde_json::json!({ "expression": e.expression, "result": e.result })).collect();
        let data = serde_json::to_vec(&v).unwrap_or_default();
        if let Err(e) = lite_core::paths::write_atomic(&self.path, &data) {
            eprintln!("lite-calculator: cannot save the history: {e}");
        }
    }
}
