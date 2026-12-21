//! A background thread with a queue the window can reorder or thin out, and
//! a socket the window polls: answers come through a channel and a byte on
//! the socket, so nothing waits and an idle window sleeps.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};

type Queue<Q> = Arc<(Mutex<VecDeque<Q>>, Condvar)>;

pub struct Worker<Q: Send + 'static, A: Send + 'static> {
    queue: Queue<Q>,
    rx: Receiver<A>,
    wake: UnixStream,
    /// Requests queued or running.
    load: Arc<AtomicUsize>,
}

/// What a job uses to answer (it may answer several times: progress).
pub struct Reply<A> {
    tx: Sender<A>,
    wake: UnixStream,
}

impl<A> Reply<A> {
    pub fn send(&self, a: A) {
        let _ = self.tx.send(a);
        let _ = (&self.wake).write(&[1]);
    }
}

impl<Q: Send + 'static, A: Send + 'static> Worker<Q, A> {
    /// Starts the thread; `work` runs each request with its own state.
    pub fn spawn<S: 'static>(name: &str, make: impl FnOnce() -> S + Send + 'static, work: impl Fn(&mut S, Q, &Reply<A>) + Send + 'static) -> Worker<Q, A> {
        let (wake_r, wake_w) = UnixStream::pair().expect("a socket pair");
        wake_r.set_nonblocking(true).expect("a non-blocking socket");
        let (tx, rx) = channel();
        let queue: Queue<Q> = Arc::new((Mutex::new(VecDeque::new()), Condvar::new()));
        let load = Arc::new(AtomicUsize::new(0));
        let (q2, l2) = (queue.clone(), load.clone());
        let reply = Reply { tx, wake: wake_w };
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let mut state = make();
                loop {
                    let job = {
                        let (m, cv) = &*q2;
                        let mut q = m.lock().unwrap_or_else(|e| e.into_inner());
                        loop {
                            if let Some(j) = q.pop_front() {
                                break j;
                            }
                            q = cv.wait(q).unwrap_or_else(|e| e.into_inner());
                        }
                    };
                    work(&mut state, job, &reply);
                    l2.fetch_sub(1, Ordering::SeqCst);
                    // The window counts on a byte after each job (busy() turns false).
                    let _ = (&reply.wake).write(&[1]);
                }
            })
            .expect("a worker thread");
        Worker { queue, rx, wake: wake_r, load }
    }

    fn with(&self, f: impl FnOnce(&mut VecDeque<Q>)) {
        let (m, cv) = &*self.queue;
        let mut q = m.lock().unwrap_or_else(|e| e.into_inner());
        let before = q.len();
        f(&mut q);
        let after = q.len();
        if after >= before {
            self.load.fetch_add(after - before, Ordering::SeqCst);
        } else {
            self.load.fetch_sub(before - after, Ordering::SeqCst);
        }
        cv.notify_one();
    }

    /// Queues a request after the others.
    pub fn send(&self, q: Q) {
        self.with(|v| v.push_back(q));
    }

    /// Queues a request before the others.
    pub fn urgent(&self, q: Q) {
        self.with(|v| v.push_front(q));
    }

    /// Drops the queued requests `keep` says no to (not the running one).
    pub fn retain(&self, keep: impl FnMut(&Q) -> bool) {
        self.with(|v| v.retain(keep));
    }

    /// Whether a queued request matches.
    pub fn queued(&self, mut f: impl FnMut(&Q) -> bool) -> bool {
        let (m, _) = &*self.queue;
        let q = m.lock().unwrap_or_else(|e| e.into_inner());
        q.iter().any(&mut f)
    }

    pub fn busy(&self) -> bool {
        self.load.load(Ordering::SeqCst) > 0
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.wake.as_fd()
    }

    /// The answers that came.
    pub fn take(&self) -> Vec<A> {
        let mut buf = [0u8; 256];
        while matches!((&self.wake).read(&mut buf), Ok(n) if n > 0) {}
        self.rx.try_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn answers_come_in_order_and_queues_thin_out() {
        let w: Worker<u32, u32> = Worker::spawn("t", || 0u32, |n, q, r| {
            *n += 1;
            std::thread::sleep(Duration::from_millis(5));
            r.send(q * 10);
        });
        for i in 0..5 {
            w.send(i);
        }
        w.retain(|q| *q != 3);
        let mut got = Vec::new();
        let t = Instant::now();
        while (w.busy() || got.len() < 4) && t.elapsed() < Duration::from_secs(5) {
            got.extend(w.take());
            std::thread::sleep(Duration::from_millis(2));
        }
        got.extend(w.take());
        assert!(!got.contains(&30), "{got:?}");
        assert_eq!(got.len(), 4);
        assert!(!w.busy());
    }
}
