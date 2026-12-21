//! Slow work off the UI thread: reading a file, the document's structure
//! (bookmarks, links, labels), its comments, edits and saves. Each job runs on
//! a thread of its own (they are rare and short-lived) and answers through a
//! channel plus a byte on a socket the window polls, so nothing waits.

use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Instant;

use lite_pdf_core::craft::{self, Comment};
use pdfcraft_render::{Link, PageInfo};

use crate::doc::{self, OutlineRow};
use crate::edit::Op;

/// An edit's answer: the new bytes, their pages and (Replace) how many spots changed.
pub type EditResult = Result<(Arc<Vec<u8>>, Vec<PageInfo>, usize), String>;

pub enum Answer {
    Opened { path: PathBuf, result: Result<(Arc<Vec<u8>>, Vec<PageInfo>), String>, millis: u128 },
    Info { gen: u64, outline: Vec<OutlineRow>, links: Vec<Link>, labels: Vec<String> },
    Comments { gen: u64, comments: Vec<Comment>, marks: Vec<String> },
    Edited { gen: u64, op: Op, result: EditResult },
    Saved { path: PathBuf, bytes: Arc<Vec<u8>>, copy: bool, result: Result<(), String> },
    /// Another file's bytes (to append to the open one).
    Other { result: Result<Arc<Vec<u8>>, String> },
}

pub struct Jobs {
    tx: Sender<Answer>,
    rx: Receiver<Answer>,
    wake_r: UnixStream,
    wake_w: UnixStream,
    pub running: usize,
}

impl Jobs {
    pub fn new() -> Option<Jobs> {
        let (wake_r, wake_w) = UnixStream::pair().ok()?;
        wake_r.set_nonblocking(true).ok()?;
        let (tx, rx) = channel();
        Some(Jobs { tx, rx, wake_r, wake_w, running: 0 })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.wake_r.as_fd()
    }

    fn spawn(&mut self, f: impl FnOnce() -> Answer + Send + 'static) {
        let tx = self.tx.clone();
        let Ok(mut wake) = self.wake_w.try_clone() else { return };
        self.running += 1;
        std::thread::spawn(move || {
            let a = f();
            let _ = tx.send(a);
            let _ = wake.write(&[1]);
        });
    }

    /// The answers that came.
    pub fn take(&mut self) -> Vec<Answer> {
        let mut buf = [0u8; 64];
        while matches!(self.wake_r.read(&mut buf), Ok(n) if n > 0) {}
        let out: Vec<Answer> = self.rx.try_iter().collect();
        self.running = self.running.saturating_sub(out.len());
        out
    }

    /// Reads a PDF and its page geometry.
    pub fn open(&mut self, path: PathBuf) {
        self.spawn(move || {
            let start = Instant::now();
            let result = std::fs::read(&path).map_err(|e| e.to_string()).and_then(|b| {
                let b = Arc::new(b);
                doc::scan(&b).map(|p| (b, p))
            });
            Answer::Opened { path, result, millis: start.elapsed().as_millis() }
        });
    }

    /// Bookmarks, links and page labels.
    pub fn info(&mut self, gen: u64, bytes: Arc<Vec<u8>>) {
        self.spawn(move || match pdfcraft_render::inspect(bytes, None) {
            Ok(info) => {
                let mut outline = Vec::new();
                doc::flatten(&info.outline, &info.pages, 0, &mut outline);
                Answer::Info { gen, outline, links: info.links, labels: info.pages.into_iter().map(|p| p.label).collect() }
            }
            Err(_) => Answer::Info { gen, outline: Vec::new(), links: Vec::new(), labels: Vec::new() },
        });
    }

    /// The comments list and the page marks.
    pub fn comments(&mut self, gen: u64, bytes: Arc<Vec<u8>>) {
        self.spawn(move || {
            let comments = craft::comments(&bytes).unwrap_or_default();
            let marks = craft::marks(&bytes).unwrap_or_default();
            Answer::Comments { gen, comments, marks }
        });
    }

    pub fn edit(&mut self, gen: u64, bytes: Arc<Vec<u8>>, op: Op, author: String) {
        self.spawn(move || {
            let result = op.apply(&bytes, &author).map_err(|e| e.to_string()).and_then(|a| {
                let b = Arc::new(a.bytes);
                doc::scan(&b).map(|p| (b, p, a.replaced))
            });
            Answer::Edited { gen, op, result }
        });
    }

    /// Writes the bytes to `path` (atomically); `copy`: a saved copy, the
    /// document keeps its own file.
    pub fn save(&mut self, path: PathBuf, bytes: Arc<Vec<u8>>, copy: bool) {
        self.spawn(move || {
            let result = crate::store::write_pdf(&path, &bytes).map_err(|e| e.to_string());
            Answer::Saved { path, bytes, copy, result }
        });
    }

    /// Page `page` as a new PDF at `path` (LiteAura's Extract to new PDF).
    pub fn extract(&mut self, bytes: Arc<Vec<u8>>, page: usize, path: PathBuf) {
        self.spawn(move || {
            let result = lite_pdf_core::ops::extract_pages(&bytes, &[page]).map_err(|e| e.to_string()).map(Arc::new);
            match result {
                Ok(b) => {
                    let result = crate::store::write_pdf(&path, &b).map_err(|e| e.to_string());
                    Answer::Saved { path, bytes: b, copy: true, result }
                }
                Err(e) => Answer::Saved { path, bytes, copy: true, result: Err(e) },
            }
        });
    }

    pub fn read_other(&mut self, path: PathBuf) {
        self.spawn(move || Answer::Other { result: std::fs::read(&path).map(Arc::new).map_err(|e| e.to_string()) });
    }
}
