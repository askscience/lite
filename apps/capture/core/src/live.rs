//! The live side of a session: one encoded stream, sent to every destination.
//!
//! Each destination has a thread and a short queue of its own. One that cannot
//! keep up skips to a later key frame, one that fails reconnects by itself: the
//! others and the recording never wait for it.

use std::collections::VecDeque;
use std::io::Read;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::flv::{Tag, Tags, AUDIO, DATA, VIDEO};
use crate::rtmp::{Address, Publisher};

/// How much of the stream a slow connection may lag behind.
const LAG_S: usize = 4;
/// The wait before another try: twice as long each time, up to this.
const RETRY: (Duration, Duration) = (Duration::from_secs(2), Duration::from_secs(15));
/// How long the end waits for what is still queued.
const GOODBYE: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkState {
    #[default]
    Connecting,
    Live,
    /// It failed and tries again soon.
    Waiting,
}

/// How a destination is doing.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Link {
    pub name: String,
    pub state: LinkState,
    pub error: Option<String>,
    /// Bytes sent and frames skipped.
    pub sent: u64,
    pub dropped: u64,
}

#[derive(Default)]
struct Queue {
    tags: VecDeque<Arc<Tag>>,
    bytes: usize,
    /// Its connection is up: before that nothing is kept.
    open: bool,
    /// Waits for a key frame.
    skip: bool,
    /// The stream's description and the decoders' headers: every connection
    /// starts with them.
    heads: [Option<Arc<Tag>>; 3],
    end: bool,
    done: bool,
    link: Link,
}

struct Feed {
    q: Mutex<Queue>,
    more: Condvar,
    most: usize,
}

impl Feed {
    fn push(&self, tag: &Arc<Tag>) {
        let mut q = self.q.lock().unwrap();
        let head = tag.kind == DATA || tag.is_header();
        if head {
            q.heads[match tag.kind {
                DATA => 0,
                VIDEO => 1,
                _ => 2,
            }] = Some(tag.clone());
        }
        if !q.open {
            return;
        }
        if q.bytes + tag.data.len() > self.most {
            q.link.dropped += q.tags.iter().filter(|t| t.kind == VIDEO).count() as u64;
            q.tags.clear();
            (q.bytes, q.skip) = (0, true);
        }
        if q.skip && !head {
            if !tag.is_key() {
                // A connection's first frames wait for a key frame: nothing is lost.
                q.link.dropped += (tag.kind == VIDEO && q.link.sent > 0) as u64;
                return;
            }
            q.skip = false;
        }
        q.bytes += tag.data.len();
        q.tags.push_back(tag.clone());
        drop(q);
        self.more.notify_all();
    }

    /// The next tag; `None` once the stream ended and all of it went out.
    fn next(&self) -> Option<Arc<Tag>> {
        let mut q = self.q.lock().unwrap();
        loop {
            if let Some(t) = q.tags.pop_front() {
                q.bytes -= t.data.len();
                return Some(t);
            }
            if q.end {
                return None;
            }
            q = self.more.wait(q).unwrap();
        }
    }

    fn run(&self, to: &Address) {
        let mut wait = RETRY.0;
        loop {
            if self.q.lock().unwrap().end {
                break;
            }
            let Err(e) = Publisher::connect(to).and_then(|p| self.publish(p, to, &mut wait)) else { break };
            let mut q = self.q.lock().unwrap();
            q.tags.clear();
            (q.open, q.bytes) = (false, 0);
            (q.link.state, q.link.error) = (LinkState::Waiting, Some(e.to_string()));
            let (q, _) = self.more.wait_timeout_while(q, wait, |q| !q.end).unwrap();
            drop(q);
            wait = (wait * 2).min(RETRY.1);
        }
        self.q.lock().unwrap().done = true;
        self.more.notify_all();
    }

    /// Sends until the stream ends (`Ok`) or the connection does.
    fn publish(&self, mut p: Publisher, to: &Address, wait: &mut Duration) -> std::io::Result<()> {
        let heads = {
            let mut q = self.q.lock().unwrap();
            // The heads that come later go through the queue.
            (q.open, q.skip) = (true, true);
            (q.link.state, q.link.error) = (LinkState::Live, None);
            q.heads.clone()
        };
        for t in heads.iter().flatten() {
            p.send(t, 0)?;
        }
        // Times start with the first picture this connection sends.
        let mut first = None;
        let begun = Instant::now();
        while let Some(t) = self.next() {
            if first.is_none() && t.is_key() {
                first = Some(t.ms);
            }
            let ms = first.map_or(0, |f| t.ms.saturating_sub(f));
            if first.is_some() || t.kind == DATA || t.is_header() {
                p.send(&t, ms)?;
                self.q.lock().unwrap().link.sent += t.data.len() as u64;
            }
            p.listen()?;
            if begun.elapsed() > RETRY.1 {
                *wait = RETRY.0;
            }
        }
        p.close(to);
        Ok(())
    }
}

pub struct Relay {
    feeds: Vec<Arc<Feed>>,
}

impl Relay {
    /// Connects to every destination; `kbps` is the stream's rate.
    pub fn start(to: &[(String, Address)], kbps: u32) -> Relay {
        let most = (kbps as usize + 200) * 1000 / 8 * LAG_S;
        let feeds = to
            .iter()
            .map(|(name, address)| {
                let q = Queue { link: Link { name: name.clone(), ..Link::default() }, ..Queue::default() };
                let feed = Arc::new(Feed { q: Mutex::new(q), more: Condvar::new(), most });
                let (f, address) = (feed.clone(), address.clone());
                if std::thread::Builder::new().name("capture-live".into()).spawn(move || f.run(&address)).is_err() {
                    feed.q.lock().unwrap().done = true;
                }
                feed
            })
            .collect();
        Relay { feeds }
    }

    /// Sends the FLV stream `from` until it ends, on a thread of its own.
    pub fn feed(&self, from: impl Read + Send + 'static) {
        let feeds = self.feeds.clone();
        let _ = std::thread::Builder::new().name("capture-flv".into()).spawn(move || {
            let mut tags = Tags::new(std::io::BufReader::with_capacity(64 << 10, from));
            loop {
                match tags.read() {
                    Ok(Some(t)) if matches!(t.kind, AUDIO | VIDEO | DATA) => {
                        let t = Arc::new(t);
                        feeds.iter().for_each(|f| f.push(&t));
                    }
                    Ok(Some(_)) => {}
                    Ok(None) | Err(_) => break,
                }
            }
            for f in &feeds {
                f.q.lock().unwrap().end = true;
                f.more.notify_all();
            }
        });
    }

    pub fn links(&self) -> Vec<Link> {
        self.feeds.iter().map(|f| f.q.lock().unwrap().link.clone()).collect()
    }

    /// Ends the streams: what is queued still goes out, for a moment.
    pub fn stop(&self) {
        let end = Instant::now() + GOODBYE;
        for f in &self.feeds {
            let mut q = f.q.lock().unwrap();
            q.end = true;
            f.more.notify_all();
            let left = end.saturating_duration_since(Instant::now());
            let _ = f.more.wait_timeout_while(q, left, |q| !q.done);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(kind: u8, ms: u32, data: &[u8]) -> Arc<Tag> {
        Arc::new(Tag { kind, ms, data: data.to_vec() })
    }

    #[test]
    fn a_slow_destination_skips_to_a_key_frame() {
        let f = Feed { q: Mutex::default(), more: Condvar::new(), most: 30 };
        let head = tag(VIDEO, 0, &[0x17, 0, 1]);
        f.push(&head);
        assert!(f.q.lock().unwrap().tags.is_empty() && f.q.lock().unwrap().heads[1].is_some());
        {
            let mut q = f.q.lock().unwrap();
            (q.open, q.link.sent) = (true, 1);
        }
        let (key, delta) = ([[0x17u8, 1], [0; 2]].concat(), [[0x27u8, 1], [0; 2]].concat());
        for ms in 0..7 {
            f.push(&tag(VIDEO, ms, if ms == 0 { &key } else { &delta }));
        }
        assert_eq!(f.q.lock().unwrap().tags.len(), 7);
        // Too much: all of it goes, and what depends on it.
        f.push(&tag(VIDEO, 7, &delta));
        f.push(&tag(VIDEO, 8, &delta));
        let q = f.q.lock().unwrap();
        assert_eq!((q.tags.len(), q.link.dropped, q.skip), (0, 9, true));
        drop(q);
        f.push(&tag(VIDEO, 9, &key));
        f.push(&tag(VIDEO, 10, &delta));
        assert_eq!(f.q.lock().unwrap().tags.len(), 2);
    }
}
