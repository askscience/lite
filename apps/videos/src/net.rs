//! Network and slow work off the UI thread: the Discover sources, YouTube
//! (search, the home's topics and "up next", the ranker), the library scan,
//! files opened from outside, yt-dlp's install and update.
//!
//! The same shape as lite-music's worker: jobs queue up for one thread,
//! started when a job comes and gone after a minute with nothing to do, with
//! its own database connection and a small single-threaded async runtime for
//! the core's HTTP client; answers come back through a channel and a byte on
//! a socket the window polls. Each answer carries the job's ticket.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use futures::StreamExt;
use lite_compat::Db;
use lite_videos_core::discover::youtube::{self, VideoResult};
use lite_videos_core::discover::youtube_suggest as suggest;
use lite_videos_core::discover::{self, Page, Query, Source};
use lite_videos_core::library::{self, Item};
use lite_videos_core::ytdlp;

use crate::USER;

const IDLE: Duration = Duration::from_secs(60);

pub enum Job {
    Discover(Source, Query),
    /// Discover ids stored as rows (then played or listed).
    Resolve(Vec<String>, Then),
    YtSearch(String),
    YtHome,
    YtTopic(String),
    /// "Up next" for a YouTube video.
    YtSuggest(suggest::Seed),
    Scan(bool),
    Open(Vec<String>),
    YtInstall,
    YtUpdate,
}

/// What to do with Discover videos once they are rows.
#[derive(Clone, Debug)]
pub enum Then {
    Play,
    Later,
    AddTo(String),
}

/// One YouTube shelf of the home: its title and kind (`because`, `topic`,
/// `trending`).
#[derive(Clone, Debug)]
pub struct YtShelf {
    pub topic: String,
    pub kind: &'static str,
    pub videos: Vec<VideoResult>,
}

pub enum Done {
    Discover(Source, Result<Page, String>),
    Resolved(Result<Vec<Item>, String>, Then),
    YtSearch(String, Result<Vec<VideoResult>, String>),
    YtHome { chips: Vec<String>, shelves: Vec<YtShelf> },
    YtTopic(String, Result<Vec<VideoResult>, String>),
    YtSuggest(Vec<VideoResult>),
    Scanned(Result<library::ScanReport, String>),
    Opened(Result<Vec<Item>, String>),
    Tool(Result<String, String>),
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
        Some(Net {
            shared: Arc::new((Mutex::new(Queue::default()), Condvar::new())),
            tx,
            rx,
            wake,
            tell: Arc::new(Mutex::new(tell)),
            db_path,
            home,
            ticket: 0,
        })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.wake.as_fd()
    }

    /// Queues a job: its ticket comes back with the answer.
    pub fn send(&mut self, job: Job) -> u64 {
        self.ticket += 1;
        let t = self.ticket;
        // Opening files (the user waits for the picture) and scanning (long,
        // at idle priority) run on threads of their own: never behind the
        // network jobs of the home, nor holding them up.
        if matches!(job, Job::Open(_) | Job::Scan(_)) {
            let (tx, tell, db_path, home) = (self.tx.clone(), self.tell.clone(), self.db_path.clone(), self.home.clone());
            let _ = std::thread::Builder::new().name("open".into()).spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
                let db = Db::open_file(&db_path).ok();
                let done = run(&rt, db.as_ref(), &home, job);
                let _ = tx.send((t, done));
                if let Ok(mut s) = tell.lock() {
                    let _ = s.write_all(b"1");
                }
            });
            return t;
        }
        let (lock, cv) = &*self.shared;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        // A video to play goes before the shelves still loading.
        if matches!(job, Job::Resolve(..)) {
            q.jobs.push_front((t, job));
        } else {
            q.jobs.push_back((t, job));
        }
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

/// The YouTube home (LiteAura's `youtube_home`): a shelf per topic chip,
/// five searches at a time, led by "up next" for the last watch; trending
/// for a user the ranker knows nothing about.
async fn yt_home(db: Option<&Db>) -> (Vec<String>, Vec<YtShelf>) {
    if let Some(db) = db {
        suggest::ensure_loaded(db, USER);
    }
    let chips: Vec<String> = suggest::categories(USER, 20).into_iter().map(|c| c.name).collect();
    let per = 12;
    let fetches = chips.iter().take(8).cloned().enumerate().map(|(i, name)| async move {
        let v = suggest::videos_for(USER, &name, per).await.unwrap_or_default();
        (i, name, v)
    });
    let mut got: Vec<(usize, String, Vec<VideoResult>)> = futures::stream::iter(fetches).buffer_unordered(5).collect().await;
    got.sort_by_key(|g| g.0);
    let mut shelves: Vec<YtShelf> = got.into_iter().filter(|g| !g.2.is_empty()).map(|(_, topic, videos)| YtShelf { topic, kind: "topic", videos }).collect();
    if let Some(last) = suggest::recent(USER, 1).into_iter().next() {
        let history = suggest::recent(USER, 12);
        let mut candidates = Vec::new();
        for q in suggest::queries_for(&last) {
            if let Ok(mut hits) = youtube::search(&q, 12).await {
                candidates.append(&mut hits);
            }
        }
        let ranked = suggest::rank(&last, &history, candidates, per);
        if !ranked.is_empty() {
            shelves.insert(
                0,
                YtShelf {
                    topic: last.title,
                    kind: "because",
                    videos: ranked,
                },
            );
        }
    }
    if shelves.is_empty() {
        if let Ok((videos, seed)) = suggest::trending(per).await {
            shelves.push(YtShelf {
                topic: seed.title,
                kind: "trending",
                videos,
            });
        }
    }
    (chips, shelves)
}

fn worker(shared: Arc<(Mutex<Queue>, Condvar)>, tx: Sender<(u64, Done)>, tell: Arc<Mutex<UnixStream>>, db_path: PathBuf, home: PathBuf) {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else {
        shared.0.lock().unwrap_or_else(|e| e.into_inner()).running = false;
        return;
    };
    let db = Db::open_file(&db_path).ok();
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
        let done = run(&rt, db.as_ref(), &home, job);
        let _ = tx.send((ticket, done));
        if let Ok(mut s) = tell.lock() {
            let _ = s.write_all(b"1");
        }
    }
}

/// Does one job (blocking, on the calling thread).
fn run(rt: &tokio::runtime::Runtime, db: Option<&Db>, home: &Path, job: Job) -> Done {
    let no_db = || "database".to_string();
    match job {
        Job::Discover(src, q) => Done::Discover(src, rt.block_on(discover::browse(src, &q)).map_err(|e| e.to_string())),
        Job::Resolve(ids, then) => Done::Resolved(
            match db {
                Some(db) => rt.block_on(discover::resolve(db, USER, &ids)).map(|(items, _)| items).map_err(|e| e.to_string()),
                None => Err(no_db()),
            },
            then,
        ),
        Job::YtSearch(q) => {
            if let Some(db) = db {
                suggest::ensure_loaded(db, USER);
                suggest::record_query(db, USER, &q);
            }
            let r = rt.block_on(youtube::search(&q, 24)).map_err(|e| e.to_string());
            Done::YtSearch(q, r)
        }
        Job::YtHome => {
            let (chips, shelves) = rt.block_on(yt_home(db));
            Done::YtHome { chips, shelves }
        }
        Job::YtTopic(name) => {
            let r = rt.block_on(suggest::videos_for(USER, &name, 24)).map_err(|e| e.to_string());
            Done::YtTopic(name, r)
        }
        Job::YtSuggest(seed) => Done::YtSuggest(match db {
            Some(db) => rt.block_on(suggest::suggest(db, USER, Some(seed), 12)).map(|(v, _)| v).unwrap_or_default(),
            None => Vec::new(),
        }),
        Job::Scan(full) => Done::Scanned(match db {
            Some(db) => {
                crate::low_priority();
                library::begin_scan(USER);
                rt.block_on(library::scan(db, USER, &home, full)).map_err(|e| e.to_string())
            }
            None => Err(no_db()),
        }),
        Job::Open(paths) => Done::Opened(match db {
            Some(db) => rt.block_on(library::open_paths(db, USER, &home, &paths)).map(|(items, _)| items).map_err(|e| e.to_string()),
            None => Err(no_db()),
        }),
        Job::YtInstall => Done::Tool(rt.block_on(ytdlp::install()).map(|p| p.display().to_string())),
        Job::YtUpdate => Done::Tool(ytdlp::update()),
    }
}
