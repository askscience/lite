//! Network work off the UI thread: Radio Browser searches and the Discover
//! sources (Audius, the Internet Archive, Jamendo).
//!
//! Jobs queue up for one worker thread, started when a job comes and gone
//! after a minute with nothing to do; it has its own database connection
//! and a small single-threaded async runtime for the core's HTTP client, and
//! answers through a channel and a byte on a socket the window polls, so the
//! window never blocks nor polls. Each answer carries the job's ticket: the
//! window drops answers to questions it no longer asks.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use lite_compat::Db;
use lite_music_core::discover::{self, DCollection, DTrack, Page, Query, Source};
use lite_music_core::radio_browser::{self, RadioBrowserClient, StationQuery};
use lite_music_core::store::StationInfo;

use crate::USER;

const IDLE: Duration = Duration::from_secs(60);

/// A Radio Browser search.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RadioQ {
    pub name: String,
    pub tag: String,
    pub countrycode: String,
    pub limit: u32,
    pub offset: u32,
}

/// What to do with Discover tracks once stored as library rows.
#[derive(Clone, Debug)]
pub enum Then {
    Load { start: usize, shuffle: bool },
    Enqueue(&'static str),
    Favorite(bool),
}

pub enum Job {
    Radio(RadioQ),
    Click(String),
    Discover(Source, Query),
    Collection(String),
    /// Discover ids to store (`discover::resolve`, then `store_tracks`).
    Resolve(Vec<String>, Then),
    Download(String),
}

pub enum Done {
    Radio(Result<Vec<StationInfo>, String>),
    Discover(Result<Page, String>),
    Collection(Result<(DCollection, Vec<DTrack>), String>),
    /// The stored rows' ids.
    Resolved(Result<Vec<String>, String>, Then),
    Downloaded(Result<String, String>),
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<(u64, Job)>,
    running: bool,
}

pub struct Net {
    shared: Arc<(Mutex<Queue>, Condvar)>,
    tx: Sender<(u64, Done)>,
    rx: Receiver<(u64, Done)>,
    wake: UnixStream,
    tell: Arc<Mutex<UnixStream>>,
    db_path: PathBuf,
    home: PathBuf,
    ticket: u64,
}

impl Net {
    pub fn new(db_path: PathBuf, home: PathBuf) -> Option<Net> {
        let (wake, tell) = UnixStream::pair().ok()?;
        wake.set_nonblocking(true).ok()?;
        let (tx, rx) = channel();
        Some(Net { shared: Arc::new((Mutex::new(Queue::default()), Condvar::new())), tx, rx, wake, tell: Arc::new(Mutex::new(tell)), db_path, home, ticket: 0 })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.wake.as_fd()
    }

    /// Queues a job: its ticket comes back with the answer.
    pub fn send(&mut self, job: Job) -> u64 {
        self.ticket += 1;
        let t = self.ticket;
        let (lock, cv) = &*self.shared;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        q.jobs.push_back((t, job));
        if !q.running {
            q.running = true;
            let (sh, tx, tell, db, home) = (self.shared.clone(), self.tx.clone(), self.tell.clone(), self.db_path.clone(), self.home.clone());
            if std::thread::Builder::new().name("net".into()).spawn(move || worker(sh, tx, tell, db, home)).is_err() {
                q.running = false;
            }
        }
        cv.notify_one();
        t
    }

    pub fn take(&mut self) -> Vec<(u64, Done)> {
        let mut buf = [0u8; 64];
        while matches!(self.wake.read(&mut buf), Ok(n) if n > 0) {}
        self.rx.try_iter().collect()
    }
}

pub fn station_info(s: &radio_browser::Station) -> StationInfo {
    StationInfo {
        stationuuid: s.stationuuid.clone(),
        name: s.name.trim().to_string(),
        stream_url: s.url_resolved.clone(),
        favicon: s.favicon.clone(),
        tags: s.tags.clone(),
        country: s.country.clone(),
        codec: s.codec.clone(),
        bitrate: s.bitrate as i64,
    }
}

fn worker(shared: Arc<(Mutex<Queue>, Condvar)>, tx: Sender<(u64, Done)>, tell: Arc<Mutex<UnixStream>>, db_path: PathBuf, home: PathBuf) {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else {
        shared.0.lock().unwrap_or_else(|e| e.into_inner()).running = false;
        return;
    };
    let db = Db::open_file(&db_path).ok();
    let radio = RadioBrowserClient::new();
    loop {
        let (ticket, job) = {
            let (lock, cv) = &*shared;
            let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(j) = q.jobs.pop_front() {
                    break j;
                }
                let (g, timeout) = match cv.wait_timeout(q, IDLE) {
                    Ok(r) => r,
                    Err(_) => return,
                };
                q = g;
                if timeout.timed_out() && q.jobs.is_empty() {
                    q.running = false;
                    return;
                }
            }
        };
        let done = match job {
            Job::Radio(q) => {
                let sq = StationQuery {
                    name: Some(q.name.as_str()).filter(|s| !s.is_empty()),
                    tag: Some(q.tag.as_str()).filter(|s| !s.is_empty()),
                    countrycode: Some(q.countrycode.as_str()).filter(|s| !s.is_empty()),
                    limit: q.limit.max(1),
                    offset: q.offset,
                    ..Default::default()
                };
                let r = rt.block_on(radio.search(&sq)).map(|v| v.iter().filter(|s| !radio_browser::is_adult(s) && !s.url_resolved.is_empty()).map(station_info).collect()).map_err(|e| e.to_string());
                Some(Done::Radio(r))
            }
            Job::Click(uuid) => {
                let _ = rt.block_on(radio.register_click(&uuid));
                None
            }
            Job::Discover(src, q) => Some(Done::Discover(match &db {
                Some(db) => rt.block_on(discover::browse(db, USER, src, &q)).map_err(|e| e.to_string()),
                None => Err("database".into()),
            })),
            Job::Collection(id) => Some(Done::Collection(match &db {
                Some(db) => rt.block_on(discover::collection(db, USER, &id)).map_err(|e| e.to_string()),
                None => Err("database".into()),
            })),
            Job::Resolve(ids, then) => {
                let r = match &db {
                    Some(db) => rt
                        .block_on(discover::resolve(db, USER, &ids))
                        .and_then(|list| discover::store_tracks(db, USER, &list))
                        .map(|rows| rows.into_iter().map(|t| t.id).collect())
                        .map_err(|e| e.to_string()),
                    None => Err("database".into()),
                };
                Some(Done::Resolved(r, then))
            }
            Job::Download(id) => Some(Done::Downloaded(match &db {
                Some(db) => rt.block_on(discover::download(db, USER, &home, &id)).map(|d| d.path.to_string_lossy().into_owned()).map_err(|e| e.to_string()),
                None => Err("database".into()),
            })),
        };
        if let Some(d) = done {
            let _ = tx.send((ticket, d));
            if let Ok(mut s) = tell.lock() {
                let _ = s.write_all(b"1");
            }
        }
    }
}
