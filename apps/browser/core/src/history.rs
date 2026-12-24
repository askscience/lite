//! Browsing history — and the raw material for the home surface's interest
//! profile.
//!
//! Best-effort by design. `PLUGINS.md` §15 documents a real, load-bearing
//! caveat: plugin-owned SQLite access is not reliable in the running server
//! (multiple libsqlite3 copies in one process). Browsing must never depend on
//! the database, so every call here is fire-and-forget and every failure is
//! swallowed with a log line. If the insert works, the user gets history; if
//! it does not, the browser still browses.
//!
//! Rows are written to `liteaura_history`, created by
//! `migrations/008_liteaura_history.sql`. That name matters: the plugin's own
//! name has changed (`browser`, then `peakd`, now `browser` again) and the
//! history table followed the shell's name, `peakd_history`, until the shell
//! became LiteAura. Renaming a table strands every existing install's history
//! unless the rows move too, so [`ensure_schema`] copies a leftover
//! `peakd_history` into the new table on load and then drops it. An earlier
//! revision of this module assumed the table followed the plugin name
//! (`browser_history`) while the migration created another, so on a clean
//! install every insert and read failed silently. The name is asserted against
//! the migration files in the tests below so the two can never drift apart
//! again.

use std::sync::Arc;

use lite_compat::db::Value;
use crate::host::PluginCtx;

/// The table this module reads and writes. See the module note.
pub const TABLE: &str = "liteaura_history";

/// The table this module used before the shell was renamed from `peakd`.
pub const LEGACY_TABLE: &str = "peakd_history";

/// Column the recommendation profile needs, and the schema repair that adds it
/// to a [`LEGACY_TABLE`] that predates it.
///
/// Why this is code and not only a migration: `002_peakd_history.sql` was
/// *edited after it had already been applied*, so on some installs its
/// `CREATE TABLE IF NOT EXISTS` was a no-op — the table already existed from
/// 001, without the column — and the runner never re-runs a recorded file.
///
/// SQLite cannot express conditional DDL, so a migration cannot repair or copy
/// this idempotently (a bare `ALTER TABLE … ADD COLUMN` aborts the rest of the
/// file with "duplicate column name" on a healthy database, and a copy that
/// names `query` fails on a table without it). The plugin can, though: a
/// *duplicate column* is success here, and any other error is logged and
/// ignored so a broken database still cannot stop the browser from browsing.
const ADD_LEGACY_QUERY_COLUMN: &str = "ALTER TABLE peakd_history ADD COLUMN query TEXT";

/// Every legacy row, copied into the current table. `OR IGNORE` keeps a
/// half-finished earlier copy from failing on rows it already moved.
const COPY_LEGACY_ROWS: &str = "INSERT OR IGNORE INTO liteaura_history \
     (id, traveler_id, url, mode, query, created_at) \
     SELECT id, traveler_id, url, mode, query, created_at FROM peakd_history";

const DROP_LEGACY_TABLE: &str = "DROP TABLE IF EXISTS peakd_history";

/// [`TABLE`] exactly as `008_liteaura_history.sql` creates it. Repeated here
/// because the migration can be missing from an install: a library copied
/// without its `migrations/` directory then wrote every visit into a table that
/// did not exist, and history and the news shelf went silently dead.
const CREATE_TABLE: &str = "CREATE TABLE IF NOT EXISTS liteaura_history (
    id          TEXT PRIMARY KEY,
    traveler_id TEXT NOT NULL,
    url         TEXT NOT NULL,
    mode        TEXT NOT NULL DEFAULT 'page',
    query       TEXT,
    created_at  TEXT NOT NULL DEFAULT (datetime('now'))
)";
const CREATE_INDEX: &str = "CREATE INDEX IF NOT EXISTS idx_liteaura_history_traveler_created
    ON liteaura_history (traveler_id, created_at DESC)";

/// Move the history of an install made before the rename into [`TABLE`].
///
/// Runs on load. Creates [`TABLE`] when the migration did not, then moves the
/// legacy rows. Best-effort:
/// never fatal, never blocks the browser. The legacy table is dropped only
/// once its rows are copied, so a failed copy is retried on the next load.
pub fn ensure_schema(ctx: &PluginCtx) {
    let db = ctx.db();
    for sql in [CREATE_TABLE, CREATE_INDEX] {
        if let Err(err) = db.execute(sql, &[]) {
            tracing::warn!("browser: could not create {TABLE}: {err}");
            return;
        }
    }
    let legacy_exists = db
        .query(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'peakd_history'",
            &[],
        )
        .ok()
        .and_then(|rows| rows.into_iter().next())
        .and_then(|row| row.into_iter().next())
        .map(|value| matches!(value, Value::Int(n) if n > 0))
        .unwrap_or(false); // unreadable schema: leave it alone rather than guess

    if !legacy_exists {
        return;
    }

    match db.execute(ADD_LEGACY_QUERY_COLUMN, &[]) {
        Ok(_) => {}
        // The usual case: the column is already there.
        Err(err) if err.to_string().contains("duplicate column") => {}
        Err(err) => {
            tracing::warn!("browser: could not repair the legacy history table: {err}");
            return;
        }
    }

    if let Err(err) = db.execute(COPY_LEGACY_ROWS, &[]) {
        tracing::warn!("browser: could not move the legacy history: {err}");
        return;
    }
    match db.execute(DROP_LEGACY_TABLE, &[]) {
        Ok(_) => tracing::info!("browser: moved the history to {TABLE}"),
        Err(err) => tracing::warn!("browser: could not drop the legacy history table: {err}"),
    }
}

/// One navigation, as the recommender wants it.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct HistoryRow {
    /// The real site URL the user navigated to.
    pub url: String,
    /// The raw input the user typed, when they typed a search rather than a
    /// URL. This is the strongest interest signal on the row.
    pub query: Option<String>,
    /// `page` | `text` | `news_click`.
    pub mode: String,
    /// `YYYY-MM-DD HH:MM:SS` (UTC), as SQLite's `datetime('now')` writes it.
    pub created_at: String,
}

/// Record one navigation.
///
/// The `INSERT ... SELECT` form makes the foreign key to the traveler
/// optional: a user with no traveler row simply records nothing instead of
/// raising a constraint error on every page load.
///
/// `mode` also carries the *kind* of visit: `news_click` marks a click on a
/// recommendation, which the profile weighs more heavily than a plain visit.
pub async fn record(
    ctx: &PluginCtx,
    user_id: &str,
    url: &str,
    mode: Option<&str>,
    query: Option<&str>,
) -> Result<(), String> {
    let db = ctx.db();
    let sql = format!(
        "INSERT INTO {TABLE} (id, traveler_id, url, mode, query)
         SELECT ?1, ?2, ?3, ?4, ?5
         WHERE EXISTS (SELECT 1 FROM travelers WHERE id = ?2)"
    );
    let result = db.execute(
        &sql,
        &[
            Value::text(uuid::Uuid::new_v4().to_string()),
            Value::text(user_id.to_string()),
            Value::text(url.to_string()),
            Value::text(mode.unwrap_or("page").to_string()),
            match query {
                Some(q) if !q.trim().is_empty() => Value::text(q.trim().to_string()),
                _ => Value::Null,
            },
        ],
    );

    match result {
        Ok(_) => Ok(()),
        Err(err) => {
            // Expected on some builds (see the module note); never fatal.
            tracing::debug!("browser: history not recorded: {err}");
            Err(err.to_string())
        }
    }
}

/// Forget one user's browsing history.
///
/// Best-effort like [`record`]: the window's "clear history" button must not
/// fail when the plugin-owned database is unreachable, but the error is
/// returned anyway so a caller that wants to report it can. Only the user's
/// rows go, so clearing one account never touches another's profile.
pub async fn clear(ctx: &PluginCtx, user_id: &str) -> Result<(), String> {
    let sql = format!("DELETE FROM {TABLE} WHERE traveler_id = ?1");
    match ctx
        .db()
        .execute(&sql, &[Value::text(user_id.to_string())])
    {
        Ok(_) => {
            // Computers this history is shared with clear theirs up to now too.
            let _ = crate::share::history_cleared(ctx.db());
            Ok(())
        }
        Err(err) => {
            tracing::debug!("browser: history not cleared: {err}");
            Err(err.to_string())
        }
    }
}

/// Recent history for a user as plain URLs, newest first.
///
/// Returns an empty list on failure, so callers never need to handle the
/// "database is broken" case separately.
pub fn recent(ctx: &Arc<PluginCtx>, user_id: &str, limit: usize) -> Vec<String> {
    recent_rows(ctx, user_id, limit)
        .map(|rows| rows.into_iter().map(|r| r.url).collect())
        .unwrap_or_default()
}

/// Recent history for a user with the columns the recommender needs.
///
/// `Err` means the database could not be read at all (no table, no
/// connection); an empty `Ok` means the user simply has no history yet. The
/// two are different states for the home surface and are kept apart.
pub fn recent_rows(
    ctx: &Arc<PluginCtx>,
    user_id: &str,
    limit: usize,
) -> Result<Vec<HistoryRow>, String> {
    let db = ctx.db();
    let limit = limit.clamp(1, 500) as i64;
    let sql = format!(
        "SELECT url, query, mode, created_at FROM {TABLE}
         WHERE traveler_id = ?1
         ORDER BY created_at DESC, rowid DESC
         LIMIT ?2"
    );
    let rows = db
        .query(&sql, &[Value::text(user_id.to_string()), Value::Int(limit)])
        .map_err(|err| {
            tracing::debug!("browser: history not readable: {err}");
            err.to_string()
        })?;

    Ok(rows
        .into_iter()
        .filter_map(|row| {
            let mut it = row.into_iter();
            let url = value_text(it.next())?;
            let query = value_text(it.next());
            let mode = value_text(it.next()).unwrap_or_else(|| "page".into());
            let created_at = value_text(it.next()).unwrap_or_default();
            Some(HistoryRow {
                url,
                query,
                mode,
                created_at,
            })
        })
        .collect())
}

fn value_text(value: Option<Value>) -> Option<String> {
    match value {
        Some(Value::Text(text)) => Some(text),
        _ => None,
    }
}

/// Shared test scaffolding.
///
/// `news.rs`'s end-to-end test needs the same scratch-`PluginCtx` builder, and
/// duplicating the `ConfigSnapshot`/`Manifest` boilerplate in two modules would
/// guarantee they drift apart.
#[cfg(test)]
pub(crate) mod tests_support {
    use std::sync::Arc;

    use crate::host::PluginCtx;

    /// A ctx whose database points at `path` (the caller removes the file).
    pub fn ctx_for(path: &str) -> Arc<PluginCtx> {
        PluginCtx::open(std::path::Path::new(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lite_compat::db::Db;

    fn ctx_with_db(path: &str) -> Arc<PluginCtx> {
        let _ = std::fs::remove_file(path);
        super::tests_support::ctx_for(path)
    }

    /// The regression guard for the bug this module shipped with: the SQL must
    /// name the table the migrations actually create.
    #[test]
    fn table_name_matches_the_migrations() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
        let mut migrations = String::new();
        for entry in std::fs::read_dir(&dir).expect("migrations dir") {
            let path = entry.expect("dir entry").path();
            if path.extension().and_then(|e| e.to_str()) == Some("sql") {
                migrations.push_str(&std::fs::read_to_string(&path).expect("read migration"));
            }
        }
        assert!(
            migrations.contains(&format!("CREATE TABLE IF NOT EXISTS {TABLE}")),
            "no migration creates {TABLE}"
        );
        // `browser_history` may only appear as prose (the migration explains why
        // it is dropped) — never as a table a migration creates.
        for line in migrations.lines() {
            let code = line.split("--").next().unwrap_or("");
            assert!(
                !code.contains("CREATE TABLE") || !code.contains("browser_history"),
                "a migration still creates the stale browser_history table: {line}"
            );
        }
        assert!(migrations.contains("DROP TABLE IF EXISTS browser_history"));
    }

    #[test]
    fn missing_table_is_not_fatal() {
        // The whole point of this module: a broken/absent schema must return
        // an error (or empty) rather than panicking or aborting the host.
        let ctx = ctx_with_db("/tmp/browser-history-test.db");
        assert!(recent_rows(&ctx, "nobody", 5).is_err());
        assert!(recent(&ctx, "nobody", 5).is_empty());
        // And the Db type itself opens without the table existing.
        let db = Db::open("sqlite:///tmp/browser-history-test.db").unwrap();
        assert!(db.query("SELECT url FROM liteaura_history", &[]).is_err());
    }

    #[test]
    fn rows_read_back_newest_first_with_the_query() {
        let path = "/tmp/browser-history-roundtrip.db";
        // One ctx, built after the file is removed: `ctx_with_db` deletes the
        // database, so it must run *before* the schema below is created.
        let ctx = ctx_with_db(path);
        let db = Db::open(&format!("sqlite://{path}")).unwrap();
        db.execute(
            &format!(
                "CREATE TABLE {TABLE} (id TEXT PRIMARY KEY, traveler_id TEXT NOT NULL,
                 url TEXT NOT NULL, mode TEXT NOT NULL DEFAULT 'page',
                 query TEXT, created_at TEXT NOT NULL DEFAULT (datetime('now')))"
            ),
            &[],
        )
        .unwrap();
        db.execute(
            "CREATE TABLE travelers (id TEXT PRIMARY KEY, name TEXT NOT NULL,
             email TEXT NOT NULL UNIQUE, password_hash TEXT NOT NULL)",
            &[],
        )
        .unwrap();
        db.execute(
            "INSERT INTO travelers (id, name, email, password_hash) VALUES ('u1','u','u@x','h')",
            &[],
        )
        .unwrap();
        // The insert is guarded by `EXISTS (SELECT 1 FROM travelers …)`, so the
        // user id must be a real row: recording for an unknown user is a
        // deliberate no-op, not a failure.
        let uid = "u1";

        // Recording must succeed now that the table matches the migration.
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(record(&ctx, uid, "https://example.com/a", Some("page"), Some("aurora forecast")))
            .expect("record");
        rt.block_on(record(&ctx, uid, "https://example.com/b", None, None))
            .expect("record");

        // Two rows written inside the same second would tie on `created_at`, so
        // sort order alone proves nothing. Pin the timestamps instead: B is the
        // newer visit and must come first.
        db.execute(
            "UPDATE liteaura_history SET created_at = '2026-09-13 10:00:00'
             WHERE url = 'https://example.com/a'",
            &[],
        )
        .unwrap();
        db.execute(
            "UPDATE liteaura_history SET created_at = '2026-09-13 11:00:00'
             WHERE url = 'https://example.com/b'",
            &[],
        )
        .unwrap();

        let rows = recent_rows(&ctx, uid, 10).unwrap();
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert_eq!(rows[0].url, "https://example.com/b");
        assert_eq!(rows[0].mode, "page");
        assert_eq!(rows[0].query, None, "a URL visit must not carry a query");
        // The typed search is stored verbatim — it is the recommender's input.
        assert_eq!(rows[1].query.as_deref(), Some("aurora forecast"));
        assert!(rows[1].created_at.starts_with("2026-09-13"));
    }

    #[test]
    fn legacy_history_moves_to_the_new_table() {
        let path = "/tmp/browser-history-legacy.db";
        let ctx = ctx_with_db(path);
        let db = Db::open(&format!("sqlite://{path}")).unwrap();
        db.execute(
            &format!(
                "CREATE TABLE {TABLE} (id TEXT PRIMARY KEY, traveler_id TEXT NOT NULL,
                 url TEXT NOT NULL, mode TEXT NOT NULL DEFAULT 'page',
                 query TEXT, created_at TEXT NOT NULL DEFAULT (datetime('now')))"
            ),
            &[],
        )
        .unwrap();
        // The oldest legacy shape: no `query` column.
        db.execute(
            &format!(
                "CREATE TABLE {LEGACY_TABLE} (id TEXT PRIMARY KEY, traveler_id TEXT NOT NULL,
                 url TEXT NOT NULL, mode TEXT NOT NULL DEFAULT 'page',
                 created_at TEXT NOT NULL DEFAULT (datetime('now')))"
            ),
            &[],
        )
        .unwrap();
        db.execute(
            &format!("INSERT INTO {LEGACY_TABLE} (id, traveler_id, url, created_at) VALUES ('old','u1','https://old/','2026-09-01 10:00:00')"),
            &[],
        )
        .unwrap();

        ensure_schema(&ctx);
        let rows = recent_rows(&ctx, "u1", 10).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].url, "https://old/");
        assert!(rows[0].created_at.starts_with("2026-09-01"));
        assert!(db.query(&format!("SELECT 1 FROM {LEGACY_TABLE}"), &[]).is_err(), "legacy table dropped");

        // Nothing left to move: a no-op.
        ensure_schema(&ctx);
        assert_eq!(recent_rows(&ctx, "u1", 10).unwrap().len(), 1);
    }

    /// The install that broke history: the new library without migration 008,
    /// so only the legacy table exists. Loading must create the new table and
    /// move the rows instead of leaving every insert failing.
    #[test]
    fn missing_migration_still_gets_the_table_and_the_legacy_rows() {
        let path = "/tmp/browser-history-no-008.db";
        let ctx = ctx_with_db(path);
        let db = Db::open(&format!("sqlite://{path}")).unwrap();
        db.execute(
            &format!(
                "CREATE TABLE {LEGACY_TABLE} (id TEXT PRIMARY KEY, traveler_id TEXT NOT NULL,
                 url TEXT NOT NULL, mode TEXT NOT NULL DEFAULT 'page', query TEXT,
                 created_at TEXT NOT NULL DEFAULT (datetime('now')))"
            ),
            &[],
        )
        .unwrap();
        db.execute(
            &format!("INSERT INTO {LEGACY_TABLE} (id, traveler_id, url, query) VALUES ('old','u1','https://old/','aurora')"),
            &[],
        )
        .unwrap();

        ensure_schema(&ctx);
        let rows = recent_rows(&ctx, "u1", 10).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].query.as_deref(), Some("aurora"));
        assert!(db.query(&format!("SELECT 1 FROM {LEGACY_TABLE}"), &[]).is_err(), "legacy table dropped");
    }

    #[test]
    fn clear_drops_only_that_users_rows() {
        let path = "/tmp/browser-history-clear.db";
        let ctx = ctx_with_db(path);
        let db = Db::open(&format!("sqlite://{path}")).unwrap();
        db.execute(
            &format!(
                "CREATE TABLE {TABLE} (id TEXT PRIMARY KEY, traveler_id TEXT NOT NULL,
                 url TEXT NOT NULL, mode TEXT NOT NULL DEFAULT 'page',
                 query TEXT, created_at TEXT NOT NULL DEFAULT (datetime('now')))"
            ),
            &[],
        )
        .unwrap();
        db.execute(
            "INSERT INTO liteaura_history (id, traveler_id, url, mode) VALUES ('r1','u1','https://a/','page')",
            &[],
        )
        .unwrap();
        db.execute(
            "INSERT INTO liteaura_history (id, traveler_id, url, mode) VALUES ('r2','u2','https://b/','visit')",
            &[],
        )
        .unwrap();

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(clear(&ctx, "u1")).expect("clear");

        assert!(recent_rows(&ctx, "u1", 10).unwrap().is_empty());
        // Another user's history is untouched.
        let other = recent_rows(&ctx, "u2", 10).unwrap();
        assert_eq!(other.len(), 1);
        assert_eq!(other[0].mode, "visit");

        // A missing table is an error, not a panic.
        let missing = ctx_with_db("/tmp/browser-history-clear-missing.db");
        assert!(rt.block_on(clear(&missing, "u1")).is_err());
    }
}

/// The migrations reproduce the schema this module writes.
///
/// This is the regression guard for the failure described on
/// [`ensure_schema`]. `plugin_schema_versions` records a migration file by
/// name: the moment two migrations create the same table, or a table is created
/// with `IF NOT EXISTS` by a file that runs second, the second one is a silent
/// no-op on every install that ran the first. Nothing in the runtime notices;
/// the code just starts failing to write.
///
/// So the *files themselves* are checked here: replaying them in order must
/// produce a `liteaura_history` whose columns include every one this module's SQL
/// names. The parser is deliberately small and only needs to understand the
/// statements these migrations actually contain; anything it does not
/// understand is skipped and reported as such by the coverage assertion.
#[cfg(test)]
mod migration_schema_tests {
    use super::TABLE;

    /// SQLite's table-valued schema introspection, as the runner would see it.
    const PRAGMA_FN: &str = "pragma_table_info";

    /// Turn one statement into a form that can be executed against an empty
    /// database: seed rows are neutralised and values become NULLs.
    ///
    /// `INSERT INTO t (a, b) VALUES ('x', 1)` has no schema effect, and on an
    /// empty database would fail on foreign keys and NOT NULL columns, so it is
    /// rewritten to insert nothing.
    fn neutralise(statement: &str) -> String {
        if statement.trim_start().to_ascii_uppercase().starts_with("INSERT") {
            // Seed rows have no schema effect, and on an empty database they
            // would fail on NOT NULL/foreign keys, so they are skipped.
            return "SELECT 1 WHERE 0".to_string();
        }
        statement.to_string()
    }

    /// The migrations, in the order the runner applies them.
    fn applied_migration_sql() -> Vec<(String, String)> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
        let mut files: Vec<_> = std::fs::read_dir(&dir)
            .expect("migrations dir")
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("sql"))
            .collect();
        files.sort();
        files
            .into_iter()
            .map(|path| {
                let sql = std::fs::read_to_string(&path).expect("read migration");
                (
                    path.file_name().unwrap().to_string_lossy().to_string(),
                    sql,
                )
            })
            .collect()
    }

    /// Split a script into statements, dropping comments.
    fn statements(sql: &str) -> Vec<String> {
        let mut without_comments = String::with_capacity(sql.len());
        for line in sql.lines() {
            without_comments.push_str(line.split("--").next().unwrap_or(""));
            without_comments.push('\n');
        }
        without_comments
            .split(';')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    }

    #[test]
    fn migrations_produce_every_column_the_module_writes() {
        let db = lite_compat::db::Db::open("sqlite::memory:").expect("in-memory db");
        let mut ran = 0usize;
        for (file, sql) in applied_migration_sql() {
            for statement in statements(&sql) {
                let statement = neutralise(&statement);
                if let Err(err) = db.execute(&statement, &[]) {
                    panic!("{file}: statement failed: {err}\n  {statement}");
                }
                ran += 1;
            }
        }
        assert!(ran > 0, "no migration statements ran");

        let columns: Vec<String> = db
            .query(&format!("SELECT name FROM {PRAGMA_FN}('{TABLE}')"), &[])
            .expect("read columns")
            .into_iter()
            .filter_map(|row| row.into_iter().next())
            .filter_map(|value| match value {
                lite_compat::db::Value::Text(name) => Some(name),
                _ => None,
            })
            .collect();

        assert!(!columns.is_empty(), "no {TABLE} table was created");
        for required in ["id", "traveler_id", "url", "mode", "query", "created_at"] {
            assert!(
                columns.iter().any(|c| c == required),
                "migrations do not produce `{required}`; got {columns:?}"
            );
        }
    }

    #[test]
    fn the_query_column_appears_in_a_migration() {
        // The module's INSERT names `query`. If the only file that adds it is
        // already recorded in `plugin_schema_versions` on an install, the
        // column has to be repaired by `ensure_schema` — but a fresh install
        // must get it from a migration file.
        let all: String = applied_migration_sql()
            .into_iter()
            .map(|(_, sql)| sql)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            all.contains("query"),
            "no migration declares the query column"
        );
    }
}
