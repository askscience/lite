//! The calculation log, in `~/.local/share/lite/calculator/history.json` (newest
//! first). LiteAura kept it in the server's database (`calculator_history`).
//! The window and the MCP server (`lite-calculator --mcp`) both write it; each
//! write starts from what is on disk, so neither drops the other's entries.

use std::path::PathBuf;

/// How many calculations are kept.
const KEEP: usize = 200;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub expression: String,
    pub result: String,
    /// When, in UTC as `YYYY-MM-DD HH:MM:SS` (LiteAura's `created_at`). Entries
    /// written before this was kept have none.
    pub at: Option<String>,
}

pub struct History {
    path: PathBuf,
    pub items: Vec<Entry>,
}

impl History {
    pub fn load() -> History {
        let path = lite_core::paths::data_dir("calculator").join("history.json");
        let items = read(&path);
        History { path, items }
    }

    /// Reads the file again (another process wrote it).
    pub fn reload(&mut self) {
        self.items = read(&self.path);
    }

    pub fn push(&mut self, expression: &str, result: &str) {
        self.reload();
        self.items.insert(0, Entry { expression: expression.into(), result: result.into(), at: Some(now_utc()) });
        self.items.truncate(KEEP);
        self.save();
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.save();
    }

    fn save(&self) {
        let v: Vec<_> = self
            .items
            .iter()
            .map(|e| match &e.at {
                Some(at) => serde_json::json!({ "expression": e.expression, "result": e.result, "at": at }),
                None => serde_json::json!({ "expression": e.expression, "result": e.result }),
            })
            .collect();
        let data = serde_json::to_vec(&v).unwrap_or_default();
        if let Err(e) = lite_core::paths::write_atomic(&self.path, &data) {
            eprintln!("lite-calculator: cannot save the history: {e}");
        }
    }
}

fn read(path: &std::path::Path) -> Vec<Entry> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|e| {
            Some(Entry {
                expression: e.get("expression")?.as_str()?.to_string(),
                result: e.get("result")?.as_str()?.to_string(),
                at: e.get("at").and_then(|a| a.as_str()).map(str::to_string),
            })
        })
        .collect()
}

/// The time now in UTC, as SQLite's `datetime('now')` writes it.
pub fn now_utc() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    format_utc(secs)
}

fn format_utc(secs: i64) -> String {
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

#[cfg(test)]
mod tests {
    #[test]
    fn utc_dates() {
        assert_eq!(super::format_utc(0), "1970-01-01 00:00:00");
        assert_eq!(super::format_utc(951_782_400 + 3_723), "2000-02-29 01:02:03");
        assert_eq!(super::format_utc(1_798_675_200), "2026-12-31 00:00:00");
    }
}
