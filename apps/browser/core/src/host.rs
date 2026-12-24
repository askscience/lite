//! What LiteAura's plugin context gave the browser's modules, without a host:
//! one SQLite database (`~/.local/share/lite/browser/browser.db` in the app).
//!
//! The ported modules keep their `ctx.db()` calls and their SQL unchanged.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use lite_compat::db::Db;

/// The browser's store: the database, opened on first use.
pub struct PluginCtx {
    url: String,
    db: OnceLock<Db>,
}

impl PluginCtx {
    /// A context on the SQLite file at `path` (created when missing).
    pub fn open(path: &Path) -> Arc<Self> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        Arc::new(Self { url: format!("sqlite://{}", path.display()), db: OnceLock::new() })
    }

    /// The database. Panics only when SQLite cannot open the file at all, the
    /// same rule as LiteAura's context.
    pub fn db(&self) -> &Db {
        self.db.get_or_init(|| Db::open(&self.url).expect("browser: cannot open the SQLite database"))
    }

    /// A second connection, for a transaction that is not mixed up with what the other
    /// threads do on the first.
    pub fn another(&self) -> Result<Db, lite_compat::errors::AppError> {
        Db::open(&self.url).map_err(|e| lite_compat::errors::AppError::Internal(e.to_string()))
    }

    /// Creates or repairs every table the browser uses: LiteAura's migrations,
    /// its `on_load` repairs, and the one account row (`USER`) the history's
    /// inserts check for (LiteAura's `travelers` table lived in core's database).
    pub fn ensure_schema(&self) {
        let db = self.db();
        let _ = db.execute("CREATE TABLE IF NOT EXISTS travelers (id TEXT PRIMARY KEY)", &[]);
        let _ = db.execute("INSERT OR IGNORE INTO travelers (id) VALUES (?1)", &[lite_compat::db::Value::text(crate::USER)]);
        let _ = db.migrate(crate::MIGRATIONS);
        crate::history::ensure_schema(self);
        crate::settings::ensure_schema(self);
        crate::downloads::ensure_schema(self);
        crate::bookmarks::ensure_schema(self);
        crate::vault::ensure_schema(self);
        crate::zoom::ensure_schema(self);
        // Names the database, for lite-sync.
        let _ = lite_sync_core::browser::ensure(db);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fresh_store_records_and_reads_history() {
        let dir = std::env::temp_dir().join(format!("lite-browser-host-{}", std::process::id()));
        let ctx = PluginCtx::open(&dir.join("browser.db"));
        ctx.ensure_schema();
        ctx.ensure_schema(); // idempotent
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        rt.block_on(crate::history::record(&ctx, crate::USER, "https://example.org/a", Some("page"), Some("rust"))).unwrap();
        let rows = crate::history::recent_rows(&ctx, crate::USER, 10).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].query.as_deref(), Some("rust"));
        let b = crate::bookmarks::add(&ctx, crate::USER, "https://example.org/", Some("Example")).unwrap();
        assert_eq!(crate::bookmarks::list(&ctx, crate::USER, 10)[0].id, b.id);
        let s = crate::suggest::suggest(&ctx, crate::USER, "exa", 8);
        assert!(s.completion.is_some() || !s.items.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
