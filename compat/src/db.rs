//! Synchronous SQLite access, copied from LiteAura's plugin SDK (`db.rs`), with a
//! migration runner for Lite: a ported core keeps its SQL and its `Db` calls.
//!
//! With the `db` feature; SQLite is built into the binary (`bundled`, with FTS5).

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};
use std::sync::Mutex;

use libsqlite3_sys::{
    sqlite3, sqlite3_stmt, SQLITE_BLOB, SQLITE_DONE, SQLITE_INTEGER, SQLITE_NULL, SQLITE_OK,
    SQLITE_ROW,
};

use crate::errors::AppError;

/// A SQL value used as a bind parameter or returned as a column value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Int(i64),
    Text(String),
    Blob(Vec<u8>),
}

impl Value {
    pub fn text(s: impl Into<String>) -> Self {
        Value::Text(s.into())
    }
    pub fn blob(b: Vec<u8>) -> Self {
        Value::Blob(b)
    }
}

/// A plugin-owned synchronous SQLite connection.
pub struct Db {
    raw: Mutex<*mut sqlite3>,
}

// SAFETY: `Db` is only ever accessed from the plugin's single dedicated runtime
// thread (see `rt::bridge`); the Mutex serializes any residual access. The
// underlying connection is therefore never used concurrently.
unsafe impl Send for Db {}
unsafe impl Sync for Db {}

/// The file behind the host's `DATABASE_URL`. Its query (`?mode=rwc`, which
/// sqlx reads) is not part of the path: kept, it made every plugin open an
/// empty `shiny.db?mode=rwc` beside the real database.
fn sqlite_path(url: &str) -> String {
    let path = if let Some(p) = url.strip_prefix("sqlite://") {
        p
    } else if let Some(p) = url.strip_prefix("sqlite:") {
        p
    } else {
        url
    };
    path.split_once('?').map_or(path, |(file, _)| file).to_string()
}

fn errmsg(db: *mut sqlite3) -> String {
    unsafe { CStr::from_ptr(libsqlite3_sys::sqlite3_errmsg(db)) }
        .to_string_lossy()
        .into_owned()
}

impl Db {
    pub fn open(url: &str) -> Result<Self, AppError> {
        // Explicitly initialize the (plugin's own) sqlite before opening, so
        // its global config is set up regardless of the dlopen'd copy's
        // initialization order.
        let _ = unsafe { libsqlite3_sys::sqlite3_initialize() };
        let path = sqlite_path(url);
        let cpath = CString::new(path)
            .map_err(|_| AppError::Internal("invalid database path".into()))?;
        let mut raw: *mut sqlite3 = std::ptr::null_mut();
        let rc = unsafe { libsqlite3_sys::sqlite3_open(cpath.as_ptr(), &mut raw) };
        if rc != SQLITE_OK {
            let msg = if raw.is_null() {
                "failed to open database".to_string()
            } else {
                errmsg(raw)
            };
            if !raw.is_null() {
                unsafe { libsqlite3_sys::sqlite3_close(raw) };
            }
            return Err(AppError::Internal(msg));
        }
        // A plugin write must wait for the host/another plugin's transaction
        // instead of failing immediately with "database is locked". The core
        // pool already sets 5 s; the synchronous plugin handle did not.
        unsafe { libsqlite3_sys::sqlite3_busy_timeout(raw, 5_000) };
        let db = Db { raw: Mutex::new(raw) };
        db.relax_sync_in_wal();
        Ok(db)
    }

    /// On a database the host switched to write-ahead logging, commit without
    /// an fsync each (`synchronous=NORMAL`): safe against corruption there,
    /// and the setting the host's own connections use. A rollback-journal
    /// database keeps SQLite's default.
    fn relax_sync_in_wal(&self) {
        let wal = matches!(
            self.query("PRAGMA journal_mode", &[]).ok().and_then(|rows| rows.into_iter().next()).and_then(|row| row.into_iter().next()),
            Some(Value::Text(mode)) if mode.eq_ignore_ascii_case("wal")
        );
        if wal {
            let _ = self.execute("PRAGMA synchronous=NORMAL", &[]);
        }
    }

    /// Run a non-SELECT statement; returns the number of affected rows.
    pub fn execute(&self, sql: &str, params: &[Value]) -> Result<usize, AppError> {
        let guard = self.raw.lock().unwrap();
        let db = *guard;
        let mut stmt: *mut sqlite3_stmt = std::ptr::null_mut();
        let csql = CString::new(sql).map_err(|_| AppError::Internal("invalid SQL".into()))?;
        let rc = unsafe {
            libsqlite3_sys::sqlite3_prepare_v2(
                db,
                csql.as_ptr(),
                -1,
                &mut stmt,
                std::ptr::null_mut(),
            )
        };
        if rc != SQLITE_OK {
            return Err(AppError::Internal(format!("sqlite: {}", errmsg(db))));
        }
        // Finalize on bind failure too — an early `?` here leaked the
        // statement (and its DB locks) for the life of the connection.
        if let Err(e) = bind_all(stmt, params) {
            unsafe { libsqlite3_sys::sqlite3_finalize(stmt) };
            return Err(e);
        }
        let step = unsafe { libsqlite3_sys::sqlite3_step(stmt) };
        if step != SQLITE_DONE && step != SQLITE_ROW {
            let e = AppError::Internal(format!("sqlite: {}", errmsg(db)));
            unsafe { libsqlite3_sys::sqlite3_finalize(stmt) };
            return Err(e);
        }
        let changes = unsafe { libsqlite3_sys::sqlite3_changes(db) } as usize;
        unsafe { libsqlite3_sys::sqlite3_finalize(stmt) };
        Ok(changes)
    }

    /// Run a SELECT; returns rows (each row is a column vector).
    pub fn query(&self, sql: &str, params: &[Value]) -> Result<Vec<Vec<Value>>, AppError> {
        let guard = self.raw.lock().unwrap();
        let db = *guard;
        let mut stmt: *mut sqlite3_stmt = std::ptr::null_mut();
        let csql = CString::new(sql).map_err(|_| AppError::Internal("invalid SQL".into()))?;
        let rc = unsafe {
            libsqlite3_sys::sqlite3_prepare_v2(
                db,
                csql.as_ptr(),
                -1,
                &mut stmt,
                std::ptr::null_mut(),
            )
        };
        if rc != SQLITE_OK {
            return Err(AppError::Internal(format!("sqlite: {}", errmsg(db))));
        }
        // See `execute`: never leak the statement on a bind failure.
        if let Err(e) = bind_all(stmt, params) {
            unsafe { libsqlite3_sys::sqlite3_finalize(stmt) };
            return Err(e);
        }

        let mut rows = Vec::new();
        loop {
            let step = unsafe { libsqlite3_sys::sqlite3_step(stmt) };
            match step {
                SQLITE_ROW => {
                    let count = unsafe { libsqlite3_sys::sqlite3_column_count(stmt) };
                    let mut row = Vec::with_capacity(count as usize);
                    for i in 0..count {
                        row.push(column(stmt, i));
                    }
                    rows.push(row);
                }
                SQLITE_DONE => break,
                _ => {
                    let e = AppError::Internal(format!("sqlite: {}", errmsg(db)));
                    unsafe { libsqlite3_sys::sqlite3_finalize(stmt) };
                    return Err(e);
                }
            }
        }
        unsafe { libsqlite3_sys::sqlite3_finalize(stmt) };
        Ok(rows)
    }
}

impl Drop for Db {
    fn drop(&mut self) {
        // A poisoned mutex (some thread panicked mid-query) must not turn
        // Drop into a second panic during unwinding — that aborts the
        // process. The raw handle is still valid either way.
        let raw = match self.raw.get_mut() {
            Ok(r) => *r,
            Err(poisoned) => *poisoned.into_inner(),
        };
        if !raw.is_null() {
            unsafe { libsqlite3_sys::sqlite3_close(raw) };
        }
    }
}

fn bind_all(stmt: *mut sqlite3_stmt, params: &[Value]) -> Result<(), AppError> {
    for (i, p) in params.iter().enumerate() {
        let idx = (i + 1) as c_int;
        let rc = match p {
            Value::Null => unsafe { libsqlite3_sys::sqlite3_bind_null(stmt, idx) },
            Value::Int(n) => unsafe { libsqlite3_sys::sqlite3_bind_int64(stmt, idx, *n) },
            Value::Text(s) => {
                let cs = CString::new(s.as_str())
                    .map_err(|_| AppError::Internal("invalid text parameter".into()))?;
                unsafe {
                    libsqlite3_sys::sqlite3_bind_text(
                        stmt,
                        idx,
                        cs.as_ptr(),
                        -1,
                        libsqlite3_sys::SQLITE_TRANSIENT(),
                    )
                }
            }
            Value::Blob(b) => unsafe {
                libsqlite3_sys::sqlite3_bind_blob(
                    stmt,
                    idx,
                    b.as_ptr() as *const c_void,
                    b.len() as c_int,
                    libsqlite3_sys::SQLITE_TRANSIENT(),
                )
            },
        };
        if rc != SQLITE_OK {
            return Err(AppError::Internal(format!("sqlite bind failed at {}", idx)));
        }
    }
    Ok(())
}

fn column(stmt: *mut sqlite3_stmt, i: c_int) -> Value {
    let ty = unsafe { libsqlite3_sys::sqlite3_column_type(stmt, i) };
    match ty {
        SQLITE_NULL => Value::Null,
        SQLITE_INTEGER => Value::Int(unsafe { libsqlite3_sys::sqlite3_column_int64(stmt, i) }),
        SQLITE_BLOB => {
            let ptr = unsafe { libsqlite3_sys::sqlite3_column_blob(stmt, i) } as *const u8;
            let len = unsafe { libsqlite3_sys::sqlite3_column_bytes(stmt, i) } as usize;
            if ptr.is_null() || len == 0 {
                Value::Blob(Vec::new())
            } else {
                Value::Blob(unsafe { std::slice::from_raw_parts(ptr, len).to_vec() })
            }
        }
        _ => {
            // TEXT (and fallback for anything else).
            let ptr = unsafe { libsqlite3_sys::sqlite3_column_text(stmt, i) };
            if ptr.is_null() {
                Value::Null
            } else {
                let cstr = unsafe { CStr::from_ptr(ptr as *const c_char) };
                Value::Text(cstr.to_string_lossy().into_owned())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_url_query_is_not_part_of_the_path() {
        assert_eq!(sqlite_path("sqlite:///tmp/a/shiny.db?mode=rwc"), "/tmp/a/shiny.db");
        assert_eq!(sqlite_path("sqlite://data/traveler.db"), "data/traveler.db");
        assert_eq!(sqlite_path("sqlite::memory:"), ":memory:");
    }

    #[test]
    fn open_and_query_file() {
        let tmp = std::env::temp_dir().join("shiny_dbtest.db");
        let _ = std::fs::remove_file(&tmp);
        let db = Db::open(&format!("sqlite:{}", tmp.display())).unwrap();
        db.execute("CREATE TABLE t (id INTEGER, name TEXT)", &[]).unwrap();
        db.execute("INSERT INTO t VALUES (?1, ?2)", &[Value::Int(1), Value::text("hi")]).unwrap();
        assert_eq!(db.query("SELECT name FROM t", &[]).unwrap()[0][0], Value::Text("hi".into()));
        drop(db);
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn a_wal_database_commits_with_normal_sync_and_a_journal_one_keeps_full() {
        let path = std::env::temp_dir().join(format!("shiny_dbtest_wal_{}.db", std::process::id()));
        let cleanup = || {
            for suffix in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
            }
        };
        cleanup();
        let url = format!("sqlite:{}", path.display());
        let sync = |db: &Db| db.query("PRAGMA synchronous", &[]).unwrap()[0][0].clone();

        let first = Db::open(&url).unwrap();
        assert_eq!(sync(&first), Value::Int(2), "rollback journal: FULL");
        first.query("PRAGMA journal_mode=WAL", &[]).unwrap();
        first.execute("CREATE TABLE t (id INTEGER)", &[]).unwrap();

        // What a plugin process sees once the host switched the file.
        let second = Db::open(&url).unwrap();
        assert_eq!(sync(&second), Value::Int(1), "WAL: NORMAL");
        second.execute("INSERT INTO t VALUES (1)", &[]).unwrap();
        assert_eq!(first.query("SELECT id FROM t", &[]).unwrap()[0][0], Value::Int(1));
        drop((first, second));
        cleanup();
    }

    #[test]
    fn open_and_query_roundtrip() {
        let db = Db::open("sqlite::memory:").unwrap();
        db.execute("CREATE TABLE t (id INTEGER, name TEXT, data BLOB)", &[]).unwrap();
        db.execute(
            "INSERT INTO t (id, name, data) VALUES (?1, ?2, ?3)",
            &[Value::Int(1), Value::text("hello"), Value::blob(vec![1, 2, 3])],
        )
        .unwrap();
        let rows = db.query("SELECT id, name, data FROM t", &[]).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0][0], Value::Int(1));
        assert_eq!(rows[0][1], Value::Text("hello".into()));
        assert_eq!(rows[0][2], Value::Blob(vec![1, 2, 3]));
    }
}

impl Db {
    /// Opens (or creates) the database file at `path`, creating its folder.
    pub fn open_file(path: &std::path::Path) -> Result<Self, AppError> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| AppError::Internal(format!("{}: {e}", dir.display())))?;
        }
        let db = Db::open(&path.to_string_lossy())?;
        let _ = db.execute("PRAGMA journal_mode=WAL", &[]);
        let _ = db.execute("PRAGMA synchronous=NORMAL", &[]);
        Ok(db)
    }

    /// Opens another program's database only to read it, creating no file beside
    /// it. While that program runs (its write-ahead log has something in it)
    /// this is an ordinary reader; otherwise the file is opened as immutable,
    /// so SQLite makes no `-wal` or `-shm` there.
    pub fn open_read_only(path: &std::path::Path) -> Result<Self, AppError> {
        if !path.is_file() {
            return Err(AppError::Internal(format!("{}: no such database", path.display())));
        }
        let mut wal = path.as_os_str().to_owned();
        wal.push("-wal");
        let live = std::fs::metadata(&wal).is_ok_and(|m| m.len() > 0);
        // Reserved characters of a URI file name.
        let name = path.to_string_lossy().replace('%', "%25").replace('?', "%3f").replace('#', "%23");
        let uri = CString::new(format!("file:{name}?mode=ro{}", if live { "" } else { "&immutable=1" }))
            .map_err(|_| AppError::Internal("invalid database path".into()))?;
        let flags = libsqlite3_sys::SQLITE_OPEN_READONLY | libsqlite3_sys::SQLITE_OPEN_URI;
        let mut raw: *mut sqlite3 = std::ptr::null_mut();
        let rc = unsafe { libsqlite3_sys::sqlite3_open_v2(uri.as_ptr(), &mut raw, flags, std::ptr::null()) };
        if rc != SQLITE_OK {
            if !raw.is_null() {
                unsafe { libsqlite3_sys::sqlite3_close(raw) };
            }
            return Err(AppError::Internal(format!("{}: cannot be opened", path.display())));
        }
        unsafe { libsqlite3_sys::sqlite3_busy_timeout(raw, 3_000) };
        Ok(Db { raw: Mutex::new(raw) })
    }

    /// Runs every `(name, sql)` migration not run before, in order, each in its
    /// own transaction, and records it in `_lite_migrations`. Returns the names it
    /// ran. A migration that fails is rolled back and reported; later ones are still
    /// tried (LiteAura keeps optional parts, like a full-text index, in their own
    /// file for this).
    pub fn migrate(&self, migrations: &[(&str, &str)]) -> Result<Vec<String>, AppError> {
        self.execute("CREATE TABLE IF NOT EXISTS _lite_migrations (name TEXT PRIMARY KEY, at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')))", &[])?;
        let done: std::collections::HashSet<String> = self
            .query("SELECT name FROM _lite_migrations", &[])?
            .into_iter()
            .filter_map(|r| match r.into_iter().next() {
                Some(Value::Text(t)) => Some(t),
                _ => None,
            })
            .collect();
        let mut ran = Vec::new();
        for (name, sql) in migrations {
            if done.contains(*name) {
                continue;
            }
            self.execute("BEGIN", &[])?;
            let res = statements(sql).try_for_each(|s| self.execute(s, &[]).map(|_| ()));
            match res {
                Ok(()) => {
                    self.execute("INSERT INTO _lite_migrations (name) VALUES (?)", &[Value::text(*name)])?;
                    self.execute("COMMIT", &[])?;
                    ran.push(name.to_string());
                }
                Err(e) => {
                    let _ = self.execute("ROLLBACK", &[]);
                    eprintln!("migration {name} failed: {e}");
                }
            }
        }
        Ok(ran)
    }
}

/// The statements of a SQL file: `--` comment lines dropped, split on `;` outside
/// quotes and `BEGIN ... END` trigger bodies.
pub fn statements(sql: &str) -> impl Iterator<Item = &str> {
    let mut out = Vec::new();
    let (mut start, mut quote, mut depth) = (0usize, None::<u8>, 0i32);
    let b = sql.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None => match c {
                b'\'' | b'"' => quote = Some(c),
                b'-' if b.get(i + 1) == Some(&b'-') => {
                    while i < b.len() && b[i] != b'\n' {
                        i += 1;
                    }
                    continue;
                }
                b';' if depth == 0 => {
                    out.push(&sql[start..i]);
                    start = i + 1;
                }
                _ if c.is_ascii_alphabetic() && (i == 0 || !b[i - 1].is_ascii_alphanumeric() && b[i - 1] != b'_') => {
                    let end = b[i..].iter().position(|x| !x.is_ascii_alphanumeric() && *x != b'_').map_or(b.len(), |n| i + n);
                    let w = &sql[i..end];
                    if w.eq_ignore_ascii_case("BEGIN") && depth == 0 && sql[start..i].to_ascii_uppercase().contains("TRIGGER") {
                        depth += 1;
                    } else if w.eq_ignore_ascii_case("END") && depth > 0 {
                        depth -= 1;
                    }
                    i = end;
                    continue;
                }
                _ => {}
            },
        }
        i += 1;
    }
    out.push(&sql[start..]);
    out.into_iter().map(strip_comment_lines).filter(|s| !s.is_empty())
}

fn strip_comment_lines(s: &str) -> &str {
    let mut s = s.trim();
    while s.starts_with("--") {
        s = s.split_once('\n').map_or("", |(_, rest)| rest).trim();
    }
    s
}

#[cfg(test)]
mod migrate_tests {
    use super::*;

    #[test]
    fn splits_statements_and_skips_comments() {
        let sql = "-- a table\nCREATE TABLE t (a TEXT DEFAULT 'x;y');\n-- end\nCREATE INDEX i ON t(a);\n";
        let v: Vec<&str> = statements(sql).collect();
        assert_eq!(v, ["CREATE TABLE t (a TEXT DEFAULT 'x;y')", "CREATE INDEX i ON t(a)"]);
        let trig = "CREATE TRIGGER g AFTER INSERT ON t BEGIN UPDATE t SET a = 1; END; SELECT 1;";
        assert_eq!(statements(trig).count(), 2);
    }

    #[test]
    fn migrations_run_once_and_a_failing_one_is_skipped() {
        let path = std::env::temp_dir().join(format!("lite-compat-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let db = Db::open_file(&path).unwrap();
        let m = [("001", "CREATE TABLE a (x INTEGER);"), ("002", "CREATE TABLE broken ("), ("003", "INSERT INTO a VALUES (1);")];
        assert_eq!(db.migrate(&m).unwrap(), ["001", "003"]);
        assert!(db.migrate(&m).unwrap().is_empty());
        assert_eq!(db.query("SELECT count(*) FROM a", &[]).unwrap(), vec![vec![Value::Int(1)]]);
        drop(db);
        let _ = std::fs::remove_file(&path);
    }
}
