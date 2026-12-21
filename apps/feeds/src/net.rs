//! Network work off the UI thread: refreshing feeds, subscribing (with
//! discovery from a site's address) and loading an article's full text.
//!
//! Jobs queue up for one worker thread, started when a job comes and gone
//! when the queue is empty; it has its own database connection and a small
//! async runtime for the HTTP client, and answers through a channel and a
//! byte on a socket the window polls, so the window never blocks nor polls.
//!
//! A refresh fetches up to four feeds at a time with their validators
//! (`ETag`, `Last-Modified`: an unchanged feed answers 304 and costs nothing),
//! stores the new items and backs off feeds that fail (the core's rules).
//! Only one process refreshes at a time (`refresh.lock` in the data folder):
//! the window and the Headlines widget both run the schedule, whichever comes
//! first does the work and tells the other to read the database again.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use futures::StreamExt;
use lite_compat::Db;
use lite_feeds_core::service::{self, Subscribed};
use lite_feeds_core::store::{self, Feed};

use crate::USER;

/// Feeds fetched at once.
const PARALLEL: usize = 4;
/// Most feeds one scheduled run takes (the rest come on the next).
const DUE_BATCH: i64 = 64;

pub enum Job {
    /// The feeds whose time has come (the schedule).
    Due,
    /// Every feed, or one, now (the Refresh button, `r`).
    Now(Option<String>),
    Subscribe { url: String, folder_id: Option<String>, title: Option<String> },
    /// The full article of item `id`.
    Extract(String),
}

#[derive(Debug)]
pub enum Done {
    Refreshed { manual: bool, feed: Option<String>, feeds: usize, new_items: usize, errors: Vec<(String, String)>, busy: bool },
    Subscribed(Result<SubResult, String>),
    Extracted { id: String, result: Result<(), String> },
    /// An episode download ended (`ok`: the file is complete).
    Downloaded { id: String, ok: bool },
}

#[derive(Debug)]
pub enum SubResult {
    Feed { id: String, title: String, existed: bool },
    Choices(Vec<(String, String)>),
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    running: bool,
}

pub struct Net {
    db_path: PathBuf,
    queue: Arc<Mutex<Queue>>,
    tx: Sender<Done>,
    rx: Receiver<Done>,
    wake: UnixStream,
    tell: Arc<Mutex<UnixStream>>,
    /// Episode downloads running, each on a thread of its own.
    downloads: Arc<std::sync::atomic::AtomicUsize>,
}

impl Net {
    pub fn new(db_path: PathBuf) -> std::io::Result<Net> {
        let (wake, tell) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        let (tx, rx) = channel();
        Ok(Net { db_path, queue: Arc::default(), tx, rx, wake, tell: Arc::new(Mutex::new(tell)), downloads: Arc::default() })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.wake.as_fd()
    }

    /// Whether a job is queued or running.
    pub fn busy(&self) -> bool {
        self.queue.lock().map(|q| q.running).unwrap_or(false)
    }

    /// Whether a refresh is queued (so the schedule does not add another).
    pub fn refreshing(&self) -> bool {
        self.queue.lock().map(|q| q.running && q.jobs.iter().any(|j| matches!(j, Job::Due | Job::Now(_)))).unwrap_or(false)
    }

    pub fn start(&self, job: Job) {
        let start = {
            let Ok(mut q) = self.queue.lock() else { return };
            // One scheduled run waiting is enough.
            if matches!(job, Job::Due) && q.jobs.iter().any(|j| matches!(j, Job::Due)) {
                return;
            }
            q.jobs.push_back(job);
            let s = !q.running;
            q.running = true;
            s
        };
        if !start {
            return;
        }
        let (queue, tx, tell, path) = (self.queue.clone(), self.tx.clone(), self.tell.clone(), self.db_path.clone());
        let spawned = std::thread::Builder::new().name("feeds-net".into()).spawn(move || {
            let db = Db::open_file(&path).ok();
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().ok();
            loop {
                let job = {
                    let Ok(mut q) = queue.lock() else { return };
                    match q.jobs.pop_front() {
                        Some(j) => j,
                        None => {
                            q.running = false;
                            return;
                        }
                    }
                };
                let done = match (&db, &rt) {
                    (Some(db), Some(rt)) => run(db, rt, &path, job),
                    _ => fail(job, "the database could not be opened".into()),
                };
                let _ = tx.send(done);
                if let Ok(mut s) = tell.lock() {
                    let _ = s.write_all(b"1");
                }
            }
        });
        if spawned.is_err() {
            if let Ok(mut q) = self.queue.lock() {
                q.running = false;
                q.jobs.clear();
            }
        }
    }

    /// Episode downloads running.
    pub fn downloading(&self) -> usize {
        self.downloads.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Downloads item `id`'s episode to `path` on a thread of its own (an
    /// episode takes minutes: refreshes go on meanwhile). The progress is in
    /// the database; the end comes back as [`Done::Downloaded`].
    pub fn download(&self, id: String, path: PathBuf) {
        use std::sync::atomic::Ordering;
        let (tx, tell, db_path, count) = (self.tx.clone(), self.tell.clone(), self.db_path.clone(), self.downloads.clone());
        count.fetch_add(1, Ordering::Relaxed);
        let spawned = std::thread::Builder::new().name("feeds-download".into()).spawn(move || {
            let db = Db::open_file(&db_path).ok();
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().ok();
            let ok = match (&db, &rt) {
                (Some(db), Some(rt)) => rt.block_on(service::run_download(db, USER, &id, &path)),
                _ => false,
            };
            count.fetch_sub(1, Ordering::Relaxed);
            let _ = tx.send(Done::Downloaded { id, ok });
            if let Ok(mut s) = tell.lock() {
                let _ = s.write_all(b"1");
            }
        });
        if spawned.is_err() {
            self.downloads.fetch_sub(1, Ordering::Relaxed);
        }
    }

    /// The finished jobs.
    pub fn take(&mut self) -> Vec<Done> {
        let mut buf = [0u8; 64];
        while matches!(self.wake.read(&mut buf), Ok(n) if n > 0) {}
        self.rx.try_iter().collect()
    }
}

fn fail(job: Job, e: String) -> Done {
    match job {
        Job::Due => Done::Refreshed { manual: false, feed: None, feeds: 0, new_items: 0, errors: Vec::new(), busy: false },
        Job::Now(feed) => Done::Refreshed { manual: true, feed, feeds: 0, new_items: 0, errors: vec![(String::new(), e)], busy: false },
        Job::Subscribe { .. } => Done::Subscribed(Err(e)),
        Job::Extract(id) => Done::Extracted { id, result: Err(e) },
    }
}

fn run(db: &Db, rt: &tokio::runtime::Runtime, path: &Path, job: Job) -> Done {
    match job {
        Job::Due => {
            let r = refresh(db, rt, path, None, false);
            Done::Refreshed { manual: false, feed: None, feeds: r.0, new_items: r.1, errors: r.2, busy: r.3 }
        }
        Job::Now(feed) => {
            let r = refresh(db, rt, path, feed.as_deref(), true);
            Done::Refreshed { manual: true, feed, feeds: r.0, new_items: r.1, errors: r.2, busy: r.3 }
        }
        Job::Subscribe { url, folder_id, title } => {
            let res = rt.block_on(async {
                let folder_name = folder_id.as_ref().and_then(|id| store::folders(db, USER).ok()?.into_iter().find(|f| &f.id == id)).map(|f| f.name);
                service::subscribe(db, USER, &url, folder_name.as_deref(), title, false).await
            });
            Done::Subscribed(match res {
                Ok(Subscribed::Feed { feed, existed }) => Ok(SubResult::Feed { id: feed.id.clone(), title: feed.display_title(), existed }),
                Ok(Subscribed::Choices(list)) => Ok(SubResult::Choices(list.into_iter().map(|c| (c.url, c.title)).collect())),
                Err(e) => Err(e.to_string()),
            })
        }
        Job::Extract(id) => {
            let result = rt.block_on(service::extract_item(db, USER, &id)).map(|_| ()).map_err(|e| e.to_string());
            Done::Extracted { id, result }
        }
    }
}

/// An exclusive, non-blocking lock on `refresh.lock` next to the database:
/// held while one process refreshes. None: another one is at it.
pub struct RefreshLock {
    /// Held open: closing it lets the lock go.
    _file: std::fs::File,
}

impl RefreshLock {
    pub fn try_take(db_path: &Path) -> Option<RefreshLock> {
        let p = db_path.with_file_name("refresh.lock");
        let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(p).ok()?;
        let r = unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        (r == 0).then_some(RefreshLock { _file: f })
    }
}

/// Fetches the due feeds (or all, or one when `manual`). Returns (feeds,
/// new items, errors as (title, message), whether another process held the lock).
pub fn refresh(db: &Db, rt: &tokio::runtime::Runtime, path: &Path, feed: Option<&str>, manual: bool) -> (usize, usize, Vec<(String, String)>, bool) {
    let Some(_lock) = RefreshLock::try_take(path) else { return (0, 0, Vec::new(), true) };
    let list: Vec<Feed> = match (manual, feed) {
        (true, Some(id)) => store::feed(db, USER, id).map(|f| vec![f]).unwrap_or_default(),
        (true, None) => store::feeds(db, USER).unwrap_or_default(),
        (false, _) => store::due_feeds(db, DUE_BATCH).unwrap_or_default(),
    };
    if list.is_empty() {
        return (0, 0, Vec::new(), false);
    }
    let results: Vec<Result<usize, String>> = rt.block_on(async {
        futures::stream::iter(list.iter().map(|f| async move { service::refresh_feed(db, f).await })).buffered(PARALLEL).collect().await
    });
    let new_items = results.iter().filter_map(|r| r.as_ref().ok()).sum();
    let errors = list.iter().zip(&results).filter_map(|(f, r)| r.as_ref().err().map(|e| (f.display_title(), e.clone()))).collect();
    (list.len(), new_items, errors, false)
}

/// When the next scheduled refresh is due (None: no feeds).
pub fn next_due(db: &Db) -> Option<DateTime<Utc>> {
    store::next_due(db)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_refresher_at_a_time() {
        let dir = std::env::temp_dir().join(format!("lite-feeds-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("feeds.db");
        let a = RefreshLock::try_take(&db);
        assert!(a.is_some());
        // flock is per open file: a second open in the same process is refused too.
        assert!(RefreshLock::try_take(&db).is_none());
        drop(a);
        assert!(RefreshLock::try_take(&db).is_some());
        let _ = std::fs::remove_dir_all(dir);
    }
}
