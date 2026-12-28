//! The mail worker: a small tokio runtime (one worker thread, a few blocking
//! threads for IMAP and SMTP) that runs the core's network calls off the UI
//! thread.
//!
//! The window hands it jobs (`run`: a tag and a future over the core's `api`
//! functions); each answer comes back through a channel with a byte on a
//! socket the window polls, so nothing wakes the window while no job runs.
//! The core's sync (`lite_mail_core::sync`) runs on the same runtime: the
//! account sessions keep INBOX watched with IMAP IDLE (a STATUS poll every two
//! minutes on servers without it) and every change of the cache bumps a
//! version; the listener installed here writes a byte to the same socket, so
//! the window reloads what it shows (LiteAura's window polled `/changes`
//! every 10 s instead).

use std::future::Future;
use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

use lite_compat::errors::AppError;
use lite_compat::Db;
use lite_mail_core::sync;
use serde_json::Value as Json;

/// What a job was for: the window acts on its answer by this.
#[derive(Clone, Debug, PartialEq)]
pub enum Tag {
    /// A manual sync (the Sync button).
    Synced,
    /// A search over the cache (after the backfill), for query `.0`.
    Search(String),
    /// A full message fetched for the reader (`gen` of the open request).
    Message(u64),
    /// The pictures inside the open message are in `Images::own`.
    Inline(u64),
    /// The conversation of the open message.
    Thread(u64),
    /// A reply, reply all or forward prepared for the compose.
    Reply(lite_mail_core::compose::Mode),
    /// A draft opened from the Drafts folder.
    DraftOpen,
    /// The compose's draft saved (its compose generation).
    DraftSaved(u64),
    Sent,
    /// A flag, move, archive or delete (`what` names the toast).
    Action(Action),
    /// An attachment saved; `open` opens it after.
    Attachment { open: bool },
    /// An attachment of the forwarded message, for the compose.
    ForwardFile(u64),
    AccountAdded,
    AccountTested(Option<String>),
    /// Nothing to do with the answer (a background refresh).
    Quiet,
}

/// The message actions the window reports on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Flag,
    Unread,
    Archive,
    Move,
    Delete,
}

pub type Done = (Tag, Result<Json, String>);

pub struct Service {
    rt: tokio::runtime::Runtime,
    tx: Sender<Done>,
    rx: Receiver<Done>,
    wake: UnixStream,
    tell: Arc<Mutex<UnixStream>>,
    /// The sync version last reported by the core (0: none yet).
    version: Arc<AtomicU64>,
    /// New messages the core counted since the window last looked.
    fresh: Arc<AtomicU64>,
}

impl Service {
    /// Starts the runtime, installs the core's sync on it (with `db`, the
    /// worker's connection) and starts the account sessions.
    pub fn new(db: Arc<Db>) -> std::io::Result<Service> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .max_blocking_threads(4)
            .thread_name("mail-worker")
            .enable_all()
            .build()?;
        let (wake, tell) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        tell.set_nonblocking(true)?;
        let tell = Arc::new(Mutex::new(tell));
        let (tx, rx) = channel();
        let version = Arc::new(AtomicU64::new(0));
        let fresh = Arc::new(AtomicU64::new(0));
        sync::install(db.clone(), rt.handle().clone());
        {
            let (tell, version, fresh) = (tell.clone(), version.clone(), fresh.clone());
            sync::set_listener(Box::new(move |v, new| {
                version.store(v, Ordering::SeqCst);
                fresh.fetch_add(new as u64, Ordering::SeqCst);
                if let Ok(mut s) = tell.lock() {
                    let _ = s.write_all(b"v");
                }
            }));
        }
        // The sessions (IDLE on every verified account's INBOX) start on the
        // runtime, so the first frame never waits for them.
        let start_db = db.clone();
        rt.spawn(async move { sync::start_all(&start_db) });
        Ok(Service { rt, tx, rx, wake, tell, version, fresh })
    }

    /// Readable when an answer or a change is waiting.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.wake.as_fd()
    }

    /// Runs `f` on the worker; its answer comes back tagged `tag`.
    pub fn run<F>(&self, tag: Tag, f: F)
    where
        F: Future<Output = Result<Json, AppError>> + Send + 'static,
    {
        let tx = self.tx.clone();
        let tell = self.tell.clone();
        self.rt.spawn(async move {
            let r = f.await.map_err(|e| e.to_string());
            let _ = tx.send((tag, r));
            if let Ok(mut s) = tell.lock() {
                let _ = s.write_all(b"1");
            }
        });
    }

    /// The answers waiting, and whether the cache changed (with the new mail
    /// counted since the last look).
    pub fn take(&self) -> (Vec<Done>, Option<(u64, u64)>) {
        let mut buf = [0u8; 64];
        let mut changed = false;
        loop {
            match (&self.wake).read(&mut buf) {
                Ok(n) if n > 0 => changed |= buf[..n].contains(&b'v'),
                _ => break,
            }
        }
        let mut done = Vec::new();
        while let Ok(d) = self.rx.try_recv() {
            done.push(d);
        }
        let change = changed.then(|| (self.version.load(Ordering::SeqCst), self.fresh.swap(0, Ordering::SeqCst)));
        (done, change)
    }

    /// Runs `f` to the end on the worker and waits for it (the window
    /// closing: the last draft is written before the process leaves).
    pub fn block_on<F: Future>(&self, f: F) -> F::Output {
        self.rt.block_on(f)
    }
}

/// The worker's database (`sync::install` keeps it): the futures handed to
/// [`Service::run`] borrow it for `'static`.
pub fn db() -> &'static Db {
    sync::shared_db().expect("mail worker installed")
}
