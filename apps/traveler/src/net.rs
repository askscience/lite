//! The questions asked of the network off the UI thread: places, addresses,
//! points of interest and routes. The same shape as the other apps' workers:
//! jobs in a queue, a thread that comes with the first one and goes after a
//! minute with none, answers through a channel and a byte on a socket.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use lite_traveler_core::osm::{Directions, DirectionsRequest, OsmClient};

use crate::state::Place;

const IDLE: Duration = Duration::from_secs(60);

/// Who asked for an address.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum For {
    /// Show the place there.
    Show,
    /// "You are here".
    Here,
    From,
    To,
    /// Set the position by hand there.
    Manual,
}

#[derive(Debug)]
pub enum Job {
    Search(String, usize),
    /// An address field of the directions: which one, the words.
    Fill(For, String),
    Reverse(For, f64, f64),
    /// A category near a point.
    Near(&'static str, f64, f64),
    Route(DirectionsRequest),
    /// The route after a detour.
    Reroute(DirectionsRequest),
}

pub enum Done {
    Search(Result<Vec<Place>, ()>),
    Fill(For, Result<Vec<Place>, ()>),
    Reverse(For, Place),
    Near(Result<Vec<Place>, ()>),
    Route(Result<Directions, ()>),
    Reroute(Option<Directions>),
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<(u64, Job)>,
    running: bool,
}

type Shared = Arc<(Mutex<Queue>, Condvar)>;

pub struct Net {
    shared: Shared,
    tx: Sender<(u64, Done)>,
    rx: Receiver<(u64, Done)>,
    wake: UnixStream,
    tell: Arc<UnixStream>,
    ticket: u64,
}

impl Net {
    pub fn new() -> std::io::Result<Net> {
        let (wake, tell) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        tell.set_nonblocking(true)?;
        let (tx, rx) = channel();
        Ok(Net { shared: Arc::default(), tx, rx, wake, tell: Arc::new(tell), ticket: 0 })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.wake.as_fd()
    }

    /// Queues a job: its ticket comes back with the answer. A newer question
    /// of the same kind takes the place of one still waiting.
    pub fn send(&mut self, job: Job) -> u64 {
        self.ticket += 1;
        let mut q = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
        let same = |a: &Job, b: &Job| match (a, b) {
            (Job::Fill(x, _), Job::Fill(y, _)) | (Job::Reverse(x, ..), Job::Reverse(y, ..)) => x == y,
            _ => std::mem::discriminant(a) == std::mem::discriminant(b),
        };
        q.jobs.retain(|(_, j)| !same(j, &job));
        q.jobs.push_back((self.ticket, job));
        if !q.running {
            let (sh, tx, tell) = (self.shared.clone(), self.tx.clone(), self.tell.clone());
            q.running = std::thread::Builder::new().name("net".into()).spawn(move || worker(&sh, &tx, &tell)).is_ok();
        }
        self.shared.1.notify_one();
        self.ticket
    }

    pub fn take(&mut self) -> Vec<(u64, Done)> {
        let mut buf = [0u8; 64];
        while matches!(self.wake.read(&mut buf), Ok(n) if n > 0) {}
        self.rx.try_iter().collect()
    }
}

pub fn place(p: &lite_traveler_core::osm::GeoPlace) -> Place {
    Place::new(p.lat, p.lon, p.name.as_deref(), &p.display_name)
}

async fn run(osm: &OsmClient, job: Job) -> Done {
    let list = |r: Result<Vec<_>, _>| r.map(|v: Vec<_>| v.iter().map(place).collect()).map_err(|e: lite_compat::AppError| eprintln!("{}: {e}", crate::APP));
    match job {
        Job::Search(q, n) => Done::Search(list(osm.geocode(&q, Some(n)).await)),
        Job::Fill(f, q) => Done::Fill(f, list(osm.geocode(&q, Some(6)).await)),
        Job::Reverse(f, lat, lon) => Done::Reverse(f, osm.reverse_geocode(lat, lon).await.map(|p| place(&p)).unwrap_or_else(|_| Place::at(lat, lon))),
        Job::Near(kind, lat, lon) => Done::Near(list(osm.nearby_poi(lat, lon, 1500.0, Some(kind)).await)),
        Job::Route(r) => Done::Route(osm.directions(&r).await.map_err(|e| eprintln!("{}: {e}", crate::APP))),
        Job::Reroute(r) => Done::Reroute(osm.directions(&r).await.ok()),
    }
}

fn worker(shared: &Shared, tx: &Sender<(u64, Done)>, tell: &UnixStream) {
    let quit = || shared.0.lock().unwrap_or_else(|e| e.into_inner()).running = false;
    let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return quit() };
    let osm = OsmClient::new();
    loop {
        let (ticket, job) = {
            let (lock, cv) = &**shared;
            let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(j) = q.jobs.pop_front() {
                    break j;
                }
                let (g, t) = cv.wait_timeout(q, IDLE).unwrap_or_else(|e| e.into_inner());
                q = g;
                if t.timed_out() && q.jobs.is_empty() {
                    q.running = false;
                    return;
                }
            }
        };
        let done = rt.block_on(run(&osm, job));
        let _ = tx.send((ticket, done));
        let mut t = tell;
        let _ = t.write_all(b"1");
    }
}
