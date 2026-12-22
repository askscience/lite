//! Per-site page zoom, remembered per host.
//!
//! The window zooms the active page with Ctrl +/-/0 (or the menu's zoom row)
//! and stores the level here, so the same site opens at the same size next
//! time. Levels are whole percents on a fixed ladder ([`LEVELS`]); 100% is the
//! absence of a row.
//!
//! Best-effort like [`crate::bookmarks`]: a broken database only means the
//! zoom is not remembered, never an error page.

use std::collections::BTreeMap;

use lite_compat::db::Value;
use crate::host::PluginCtx;

/// The table this module reads and writes (migration `009`).
pub const TABLE: &str = "browser_site_zoom";

/// Normal size.
pub const DEFAULT: i64 = 100;
/// Smallest and largest level accepted.
pub const MIN: i64 = 25;
pub const MAX: i64 = 500;

/// The steps Ctrl+= / Ctrl+- move along (the same ladder Chromium uses).
pub const LEVELS: [i64; 15] = [25, 33, 50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200, 250, 300];

/// Ensure the table exists on an install whose migration has not run.
pub fn ensure_schema(ctx: &PluginCtx) {
    let _ = ctx.db().execute(
        "CREATE TABLE IF NOT EXISTS browser_site_zoom (\
             traveler_id TEXT NOT NULL, \
             host TEXT NOT NULL, \
             zoom INTEGER NOT NULL, \
             updated_at TEXT NOT NULL DEFAULT (datetime('now')), \
             PRIMARY KEY (traveler_id, host))",
        &[],
    );
}

/// Clamp a requested level into range.
pub fn clamp(level: i64) -> i64 {
    level.clamp(MIN, MAX)
}

/// The next ladder step above (`dir > 0`) or below (`dir < 0`) `current`.
pub fn step(current: i64, dir: i32) -> i64 {
    if dir > 0 {
        LEVELS.iter().copied().find(|l| *l > current).unwrap_or(LEVELS[LEVELS.len() - 1].max(current))
    } else if dir < 0 {
        LEVELS.iter().rev().copied().find(|l| *l < current).unwrap_or(LEVELS[0].min(current))
    } else {
        DEFAULT
    }
}

/// Reduce a URL or a bare host to the key zoom is stored under: the lowercase
/// host without a leading `www.`. `None` for input that names no host.
pub fn host_key(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let host = match url::Url::parse(trimmed) {
        Ok(url) if url.host_str().is_some() => url.host_str()?.to_string(),
        _ => {
            // A bare host ("example.com", "example.com:8080/path").
            let candidate = trimmed.split(['/', '?', '#']).next()?;
            let candidate = candidate.rsplit_once('@').map_or(candidate, |(_, h)| h);
            let candidate = candidate.split(':').next()?;
            if candidate.is_empty() || candidate.contains(char::is_whitespace) {
                return None;
            }
            candidate.to_string()
        }
    };
    let host = host.to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host).to_string();
    if host.len() > 253 {
        return None;
    }
    Some(host)
}

/// Every host the user zoomed, with its level.
pub fn list(ctx: &PluginCtx, user_id: &str) -> BTreeMap<String, i64> {
    ctx.db()
        .query(
            &format!("SELECT host, zoom FROM {TABLE} WHERE traveler_id = ?1 ORDER BY host LIMIT 1000"),
            &[Value::text(user_id.to_string())],
        )
        .unwrap_or_default()
        .into_iter()
        .filter_map(|row| {
            let mut it = row.into_iter();
            let host = match it.next() {
                Some(Value::Text(h)) => h,
                _ => return None,
            };
            let zoom = match it.next() {
                Some(Value::Int(z)) => z,
                _ => return None,
            };
            Some((host, clamp(zoom)))
        })
        .collect()
}

/// One host's level, or [`DEFAULT`].
pub fn get(ctx: &PluginCtx, user_id: &str, host: &str) -> i64 {
    ctx.db()
        .query(
            &format!("SELECT zoom FROM {TABLE} WHERE traveler_id = ?1 AND host = ?2"),
            &[Value::text(user_id.to_string()), Value::text(host.to_string())],
        )
        .ok()
        .and_then(|rows| rows.into_iter().next())
        .and_then(|row| row.into_iter().next())
        .and_then(|v| match v {
            Value::Int(z) => Some(clamp(z)),
            _ => None,
        })
        .unwrap_or(DEFAULT)
}

/// Remember `level` for `host` (100% forgets it). Returns the stored level.
pub fn set(ctx: &PluginCtx, user_id: &str, host: &str, level: i64) -> i64 {
    let level = clamp(level);
    let db = ctx.db();
    if level == DEFAULT {
        let _ = db.execute(
            &format!("DELETE FROM {TABLE} WHERE traveler_id = ?1 AND host = ?2"),
            &[Value::text(user_id.to_string()), Value::text(host.to_string())],
        );
    } else {
        let _ = db.execute(
            &format!(
                "INSERT INTO {TABLE} (traveler_id, host, zoom, updated_at) VALUES (?1, ?2, ?3, datetime('now')) \
                 ON CONFLICT(traveler_id, host) DO UPDATE SET zoom = excluded.zoom, updated_at = excluded.updated_at"
            ),
            &[Value::text(user_id.to_string()), Value::text(host.to_string()), Value::Int(level)],
        );
    }
    level
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_key_normalizes() {
        assert_eq!(host_key("https://www.Example.com/a?b").as_deref(), Some("example.com"));
        assert_eq!(host_key("news.example.org:8080/x").as_deref(), Some("news.example.org"));
        assert_eq!(host_key("http://localhost:8080/").as_deref(), Some("localhost"));
        assert_eq!(host_key("   "), None);
        assert_eq!(host_key("two words"), None);
    }

    #[test]
    fn steps_follow_the_ladder() {
        assert_eq!(step(100, 1), 110);
        assert_eq!(step(100, -1), 90);
        assert_eq!(step(300, 1), 300);
        assert_eq!(step(25, -1), 25);
        assert_eq!(step(105, 1), 110);
        assert_eq!(step(105, -1), 100);
        assert_eq!(step(180, 0), DEFAULT);
    }

    #[test]
    fn clamp_bounds() {
        assert_eq!(clamp(1), MIN);
        assert_eq!(clamp(9000), MAX);
        assert_eq!(clamp(130), 130);
    }
}
