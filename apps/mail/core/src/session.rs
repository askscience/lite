//! One long-lived IMAP session per account, owned by its own thread.
//!
//! Before, every list, read, flag and the window's 60 s poll opened a fresh
//! TLS connection and logged in again. Now each verified account has a
//! session thread that keeps one connection open:
//!
//! - work arrives as jobs (closures over the connection) through
//!   [`with_conn`]; the caller awaits the result on the plugin runtime;
//! - between jobs the thread watches INBOX: IMAP IDLE (RFC 2177) when the
//!   server has it, a cheap STATUS poll otherwise. A change schedules an
//!   incremental sync on the plugin runtime ([`crate::sync::on_inbox_change`]);
//! - a queued job interrupts IDLE (the wake flag is read every 250 ms);
//! - a lost connection is reopened with exponential backoff.
//!
//! The plugin process is not idle-stopped (`process::run`, no `idle_stop`),
//! so the watch keeps running while the window is closed.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use lite_compat::errors::AppError;

use crate::imap::{Conn, IdleEnd, MailboxState};
use crate::mail::Account;

/// Re-issue IDLE this often (well under the RFC's 29-minute ceiling and the
/// idle timeouts of common NAT boxes).
const IDLE_REFRESH: Duration = Duration::from_secs(9 * 60);
/// STATUS poll interval for servers without IDLE.
const POLL_INTERVAL: Duration = Duration::from_secs(120);
/// A connection unused this long is checked with NOOP before a job.
const STALE_AFTER: Duration = Duration::from_secs(60);
const BACKOFF_MIN: Duration = Duration::from_secs(5);
const BACKOFF_MAX: Duration = Duration::from_secs(10 * 60);

type Job = Box<dyn FnOnce(&mut Option<Conn>, &Account) + Send>;

struct Worker {
    tx: Sender<Job>,
    wake: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    /// The credentials the thread connects with; replaced on account edits.
    account: Arc<Mutex<Account>>,
}

fn workers() -> &'static Mutex<HashMap<String, Worker>> {
    static W: OnceLock<Mutex<HashMap<String, Worker>>> = OnceLock::new();
    W.get_or_init(|| Mutex::new(HashMap::new()))
}

fn same_credentials(a: &Account, b: &Account) -> bool {
    a.imap_host == b.imap_host
        && a.imap_port == b.imap_port
        && a.imap_security == b.imap_security
        && a.username == b.username
        && a.password == b.password
}

/// Start (or refresh) the session of `account` for `user_id`.
pub fn ensure(user_id: &str, account: &Account) {
    let mut map = workers().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(w) = map.get(&account.id) {
        if !w.stop.load(Ordering::SeqCst) {
            let mut stored = w.account.lock().unwrap_or_else(|e| e.into_inner());
            if !same_credentials(&stored, account) {
                *stored = account.clone();
                drop(stored);
                // Drop the old connection: the next job reconnects.
                let _ = w.tx.send(Box::new(|conn: &mut Option<Conn>, _| {
                    if let Some(c) = conn.take() {
                        c.logout();
                    }
                }));
                w.wake.store(true, Ordering::SeqCst);
            } else {
                *stored = account.clone();
            }
            return;
        }
    }
    let (tx, rx) = mpsc::channel::<Job>();
    let wake = Arc::new(AtomicBool::new(false));
    let stop = Arc::new(AtomicBool::new(false));
    let shared = Arc::new(Mutex::new(account.clone()));
    let worker = Worker { tx, wake: wake.clone(), stop: stop.clone(), account: shared.clone() };
    let uid = user_id.to_string();
    let id = account.id.clone();
    let spawned = std::thread::Builder::new()
        .name(format!("mail-imap-{}", &id[..id.len().min(8)]))
        .spawn(move || run(uid, id, shared, rx, wake, stop));
    match spawned {
        Ok(_) => {
            map.insert(account.id.clone(), worker);
        }
        Err(e) => tracing::warn!("mail: could not start the session thread: {e}"),
    }
}

/// Stop the session of an account (deleted, or no longer verified).
pub fn stop(account_id: &str) {
    let mut map = workers().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(w) = map.remove(account_id) {
        w.stop.store(true, Ordering::SeqCst);
        w.wake.store(true, Ordering::SeqCst);
    }
}

/// Stop every session (plugin unload).
pub fn stop_all() {
    let mut map = workers().lock().unwrap_or_else(|e| e.into_inner());
    for (_, w) in map.drain() {
        w.stop.store(true, Ordering::SeqCst);
        w.wake.store(true, Ordering::SeqCst);
    }
}

/// Is a session running for this account?
pub fn is_running(account_id: &str) -> bool {
    workers().lock().map(|m| m.contains_key(account_id)).unwrap_or(false)
}

/// Run `f` on the account's long-lived connection (connecting first when
/// needed) and return its result. Starts the session if it is not running.
/// An error that looks like a broken link drops the connection so the next
/// job reconnects.
pub async fn with_conn<T, F>(user_id: &str, account: &Account, f: F) -> Result<T, AppError>
where
    T: Send + 'static,
    F: FnOnce(&mut Conn) -> Result<T, AppError> + Send + 'static,
{
    ensure(user_id, account);
    let (reply_tx, reply_rx) = tokio::sync::oneshot::channel::<Result<T, AppError>>();
    let job: Job = Box::new(move |slot: &mut Option<Conn>, acct: &Account| {
        let result = (|| {
            prepare(slot, acct)?;
            let conn = slot.as_mut().ok_or_else(|| AppError::Internal("no IMAP connection".into()))?;
            let r = f(conn);
            if let Err(e) = &r {
                if looks_broken(e) {
                    if let Some(c) = slot.take() {
                        drop(c);
                    }
                }
            }
            r
        })();
        let _ = reply_tx.send(result);
    });
    {
        let map = workers().lock().unwrap_or_else(|e| e.into_inner());
        let w = map
            .get(&account.id)
            .ok_or_else(|| AppError::Internal("mail session unavailable".into()))?;
        w.tx.send(job).map_err(|_| AppError::Internal("mail session stopped".into()))?;
        w.wake.store(true, Ordering::SeqCst);
    }
    reply_rx
        .await
        .map_err(|_| AppError::Internal("mail session dropped the request".into()))?
}

/// Connect when there is no connection; NOOP-check one unused for a while.
fn prepare(slot: &mut Option<Conn>, a: &Account) -> Result<(), AppError> {
    if let Some(conn) = slot.as_mut() {
        if conn.last_used.elapsed() < STALE_AFTER || conn.noop().is_ok() {
            return Ok(());
        }
        *slot = None;
    }
    *slot = Some(Conn::connect(a)?);
    Ok(())
}

/// I/O and protocol failures poison the connection; a NO for one command
/// (no such folder, bad UID) does not.
fn looks_broken(e: &AppError) -> bool {
    let s = e.to_string().to_ascii_lowercase();
    ["broken pipe", "connection", "timed out", "eof", "reset", "would block", "bye", "decode", "tls", "no answer", "io error"]
        .iter()
        .any(|k| s.contains(k))
}

/// The session thread.
fn run(
    user_id: String,
    account_id: String,
    account: Arc<Mutex<Account>>,
    rx: Receiver<Job>,
    wake: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
) {
    let mut conn: Option<Conn> = None;
    let mut backoff = BACKOFF_MIN;
    let mut retry_at = Instant::now();
    let mut last_inbox: Option<MailboxState> = None;
    // The first successful connection catches up on mail that arrived while
    // the plugin was not running.
    let mut first = true;
    loop {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        // 1. Jobs first: the user is waiting on them.
        match next_job(&rx) {
            Ok(Some(job)) => {
                wake.store(false, Ordering::SeqCst);
                let acct = account.lock().unwrap_or_else(|e| e.into_inner()).clone();
                job(&mut conn, &acct);
                if conn.is_some() {
                    backoff = BACKOFF_MIN;
                }
                continue;
            }
            Err(()) => break,
            Ok(None) => {}
        }
        wake.store(false, Ordering::SeqCst);

        // 2. (Re)connect for the watch, with backoff.
        if conn.is_none() {
            let now = Instant::now();
            if now < retry_at {
                // A job arriving meanwhile connects on its own (`prepare`).
                wait_for_job(&rx, retry_at - now, &stop);
                continue;
            }
            let acct = account.lock().unwrap_or_else(|e| e.into_inner()).clone();
            match Conn::connect(&acct) {
                Ok(c) => {
                    conn = Some(c);
                    backoff = BACKOFF_MIN;
                }
                Err(e) => {
                    tracing::warn!("mail: session for {} could not connect (retry in {}s): {e}", acct.email, backoff.as_secs());
                    retry_at = Instant::now() + backoff;
                    backoff = (backoff * 2).min(BACKOFF_MAX);
                    continue;
                }
            }
        }
        let Some(c) = conn.as_mut() else { continue };

        // 3. Watch INBOX.
        let outcome: Result<bool, AppError> = if c.has("IDLE") {
            (|| {
                let st = c.select("INBOX")?;
                let mut changed = first || last_inbox.map(|p| p != st).unwrap_or(false);
                last_inbox = Some(st);
                if changed {
                    return Ok(true);
                }
                match c.idle(&wake, IDLE_REFRESH)? {
                    IdleEnd::Changed => changed = true,
                    IdleEnd::Woken => {}
                    IdleEnd::Timeout => c.noop()?,
                }
                Ok(changed)
            })()
        } else {
            // No IDLE: wait for a job or the poll interval, then STATUS.
            if wait_for_job(&rx, POLL_INTERVAL, &stop) {
                continue;
            }
            (|| {
                let mut st = c.status("INBOX")?;
                st.unseen = 0;
                let changed = first || last_inbox.map(|p| p != st).unwrap_or(false);
                last_inbox = Some(st);
                Ok(changed)
            })()
        };
        match outcome {
            Ok(true) => {
                first = false;
                crate::sync::on_inbox_change(user_id.clone(), account_id.clone());
            }
            Ok(false) => {}
            Err(e) => {
                tracing::warn!("mail: session watch failed, reconnecting: {e}");
                conn = None;
                retry_at = Instant::now() + backoff;
                backoff = (backoff * 2).min(BACKOFF_MAX);
            }
        }
    }
    if let Some(c) = conn.take() {
        c.logout();
    }
}

/// The next job: one parked by `wait_for_job` first, then the channel.
/// `Err` when every sender is gone.
fn next_job(rx: &Receiver<Job>) -> Result<Option<Job>, ()> {
    if let Some(job) = PENDING.with(|p| p.borrow_mut().pop()) {
        return Ok(Some(job));
    }
    match rx.try_recv() {
        Ok(job) => Ok(Some(job)),
        Err(TryRecvError::Empty) => Ok(None),
        Err(TryRecvError::Disconnected) => Err(()),
    }
}

/// Block until a job arrives (true; it is parked for `next_job`), the
/// session is stopped (true) or `timeout` passes (false).
fn wait_for_job(rx: &Receiver<Job>, timeout: Duration, stop: &AtomicBool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if stop.load(Ordering::SeqCst) {
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        let step = (deadline - now).min(Duration::from_millis(250));
        match rx.recv_timeout(step) {
            Ok(job) => {
                PENDING.with(|p| p.borrow_mut().push(job));
                return true;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return true,
        }
    }
}

thread_local! {
    /// Jobs taken off the channel by `wait_for_job`, run before new ones.
    static PENDING: std::cell::RefCell<Vec<Job>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broken_link_errors_are_told_apart_from_command_errors() {
        assert!(looks_broken(&AppError::BadRequest("fetch failed: Broken pipe (os error 32)".into())));
        assert!(looks_broken(&AppError::BadRequest("IMAP IDLE failed: BYE server shutting down".into())));
        assert!(!looks_broken(&AppError::BadRequest("open folder Nope failed: NO Mailbox doesn't exist".into())));
    }
}
