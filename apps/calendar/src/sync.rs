//! CalDAV sync off the UI thread. The core's sync is async (reqwest): each job
//! runs on a small current-thread runtime in a thread of its own, with its own
//! database connection, and tells the app it is done with a `synced` message on
//! its own socket. Accounts are also synced on their interval (LiteAura's
//! background loop), checked once a minute while any account exists.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lite_calendar_core::caldav;
use lite_compat::Db;
use lite_ui::i18n;

use crate::{APP, USER};

const CHECK: Duration = Duration::from_secs(60);

/// What a sync thread does.
pub enum Job {
    /// Connect a new account: add it, then sync it (removed again when that fails).
    Add { name: String, url: String, username: String, password: String, minutes: i64 },
    /// Sync these accounts; `quiet` for the interval's syncs (no toast).
    Sync { accounts: Vec<String>, quiet: bool },
}

/// What a finished job has to say. Translated on the app's thread (the
/// catalogs are per thread).
enum Said {
    Connected(usize),
    Synced,
    /// The server's or the store's error; the key says it when that is empty.
    Error(String, &'static str),
}

impl Said {
    fn text(self) -> (String, bool) {
        match self {
            Said::Connected(n) => (i18n::tf("plugin.calendar.accounts.connected", &[("count", &n.to_string())]), false),
            Said::Synced => (i18n::t("plugin.calendar.accounts.synced").to_string(), false),
            Said::Error(m, key) if m.trim().is_empty() => (i18n::t(key).to_string(), true),
            Said::Error(m, _) => (m, true),
        }
    }
}

#[derive(Default)]
pub struct Syncer {
    running: Arc<AtomicUsize>,
    done: Arc<Mutex<Vec<Said>>>,
    next_check: Option<Instant>,
}

fn db_path() -> std::path::PathBuf {
    lite_core::paths::data_dir("calendar").join("calendar.db")
}

impl Syncer {
    pub fn busy(&self) -> bool {
        self.running.load(Ordering::SeqCst) > 0
    }

    /// Starts a job in its own thread.
    pub fn start(&self, job: Job) {
        let running = self.running.clone();
        let done = self.done.clone();
        running.fetch_add(1, Ordering::SeqCst);
        let spawned = std::thread::Builder::new().name("caldav".into()).spawn(move || {
            let said = run(job);
            if let Ok(mut d) = done.lock() {
                d.extend(said);
            }
            running.fetch_sub(1, Ordering::SeqCst);
            lite_core::bus::send(APP, "synced");
        });
        if spawned.is_err() {
            self.running.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// Syncs the accounts whose interval is up (quietly).
    pub fn start_due(&mut self, db: &Db) {
        let any = caldav::list_accounts(db, USER).map(|a| !a.is_empty()).unwrap_or(false);
        self.next_check = any.then(|| Instant::now() + CHECK);
        let due: Vec<String> = caldav::due_accounts(db).into_iter().filter(|(u, _)| u == USER).map(|(_, id)| id).collect();
        if !due.is_empty() {
            self.start(Job::Sync { accounts: due, quiet: true });
        }
    }

    /// Checks the intervals when it is time. Returns whether something started.
    pub fn tick(&mut self, db: &Db) -> bool {
        if self.next_check.is_some_and(|t| Instant::now() >= t) {
            let was = self.busy();
            self.start_due(db);
            return self.busy() && !was;
        }
        false
    }

    pub fn wake(&self) -> Option<Instant> {
        self.next_check
    }

    /// The messages of the finished jobs.
    pub fn collect(&self) -> Vec<(String, bool)> {
        let said = self.done.lock().map(|mut d| std::mem::take(&mut *d)).unwrap_or_default();
        said.into_iter().map(Said::text).collect()
    }
}

fn run(job: Job) -> Vec<Said> {
    const FAILED: &str = "plugin.calendar.accounts.syncFailed";
    let db = match Db::open_file(&db_path()) {
        Ok(db) => db,
        Err(e) => return vec![Said::Error(e.to_string(), FAILED)],
    };
    let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => return vec![Said::Error(e.to_string(), FAILED)],
    };
    match job {
        Job::Add { name, url, username, password, minutes } => {
            let new = caldav::NewAccount { name: &name, url: &url, username: &username, password: &password, sync_minutes: Some(minutes) };
            let acc = match caldav::add_account(&db, USER, &new) {
                Ok(a) => a,
                Err(e) => return vec![Said::Error(e.to_string(), "plugin.calendar.accounts.failed")],
            };
            match rt.block_on(caldav::sync_account(&db, USER, &acc.id)) {
                Ok(rep) => vec![Said::Connected(rep.calendars)],
                Err(e) => {
                    let _ = caldav::remove_account(&db, USER, &acc.id);
                    vec![Said::Error(e.to_string(), "plugin.calendar.accounts.failed")]
                }
            }
        }
        Job::Sync { accounts, quiet } => {
            let mut first_error = None;
            for id in &accounts {
                match rt.block_on(caldav::sync_account(&db, USER, id)) {
                    Ok(rep) => {
                        if let Some(e) = rep.errors.first() {
                            first_error.get_or_insert_with(|| e.clone());
                        }
                    }
                    Err(e) => {
                        first_error.get_or_insert_with(|| e.to_string());
                    }
                }
            }
            match (quiet, first_error) {
                (true, _) => Vec::new(),
                (false, Some(e)) => vec![Said::Error(e, FAILED)],
                (false, None) => vec![Said::Synced],
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_idle_syncer_has_nothing_to_say() {
        let s = Syncer::default();
        assert!(!s.busy());
        assert!(s.collect().is_empty());
        assert!(s.wake().is_none());
    }
}
