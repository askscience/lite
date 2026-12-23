//! Slow work off the interface's thread: reading, writing, exporting. A job is a
//! closure on a thread of its own (they are rare and short-lived); its answer comes
//! through a channel plus a byte on a socket the window polls, so nothing waits.

use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{channel, Receiver, Sender};

pub struct Jobs<T> {
    tx: Sender<T>,
    rx: Receiver<T>,
    wake_r: UnixStream,
    wake_w: UnixStream,
    pub running: usize,
}

impl<T: Send + 'static> Jobs<T> {
    pub fn new() -> std::io::Result<Jobs<T>> {
        let (wake_r, wake_w) = UnixStream::pair()?;
        wake_r.set_nonblocking(true)?;
        let (tx, rx) = channel();
        Ok(Jobs { tx, rx, wake_r, wake_w, running: 0 })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.wake_r.as_fd()
    }

    pub fn spawn(&mut self, f: impl FnOnce() -> T + Send + 'static) {
        let tx = self.tx.clone();
        let Ok(mut wake) = self.wake_w.try_clone() else { return };
        self.running += 1;
        // Layout recurses into nested tables: more stack than a thread's default.
        let _ = std::thread::Builder::new().stack_size(8 << 20).spawn(move || {
            let _ = tx.send(f());
            let _ = wake.write(&[1]);
        });
    }

    /// The answers that came.
    pub fn take(&mut self) -> Vec<T> {
        let mut buf = [0u8; 64];
        while matches!(self.wake_r.read(&mut buf), Ok(n) if n > 0) {}
        let out: Vec<T> = self.rx.try_iter().collect();
        self.running = self.running.saturating_sub(out.len());
        out
    }
}
