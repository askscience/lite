//! Lets the engine's threads wake the window's loop: a byte on a socket the
//! loop watches. Many wakes before the loop turns cost one byte.

use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub struct Wake {
    near: UnixStream,
    far: Waker,
}

#[derive(Clone)]
pub struct Waker {
    far: Arc<UnixStream>,
    rung: Arc<AtomicBool>,
}

impl Wake {
    pub fn new() -> std::io::Result<Wake> {
        let (near, far) = UnixStream::pair()?;
        near.set_nonblocking(true)?;
        far.set_nonblocking(true)?;
        Ok(Wake { near, far: Waker { far: Arc::new(far), rung: Arc::new(AtomicBool::new(false)) } })
    }

    pub fn waker(&self) -> Waker {
        self.far.clone()
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.near.as_fd()
    }

    /// The loop woke up: later wakes write again.
    pub fn clear(&self) {
        self.far.rung.store(false, Ordering::Release);
        let mut buf = [0u8; 16];
        while matches!((&self.near).read(&mut buf), Ok(n) if n > 0) {}
    }
}

impl Waker {
    pub fn wake(&self) {
        if !self.rung.swap(true, Ordering::AcqRel) {
            let _ = (&*self.far).write(&[1]);
        }
    }
}
