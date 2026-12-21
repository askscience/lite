//! An HTTP stream as a seekable byte source for the decoder.
//!
//! A reader thread keeps a bounded buffer filled (`BUFFER` bytes, about 30 s
//! of a 128 kbit/s station), takes the Icecast/Shoutcast titles out of the
//! stream (`icy-metaint`), and reconnects when the connection drops: a live
//! stream from where it is now, a file with a `Range` from the byte it had
//! reached. A file with ranges seeks by reconnecting at the new offset,
//! unless the bytes are still in the buffer or in the last `HISTORY` bytes
//! read.

use std::collections::VecDeque;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::http::{self, Closer};

const BUFFER: usize = 512 * 1024;
const HISTORY: usize = 128 * 1024;
const RETRIES: u32 = 6;

#[derive(Default)]
struct State {
    data: VecDeque<u8>,
    /// Bytes already given to the reader and kept for short seeks back.
    history: VecDeque<u8>,
    /// Stream offset of `data[0]`.
    pos: u64,
    eof: bool,
    error: Option<String>,
    /// Bumped on every seek: a reader thread with an older one stops.
    gen: u64,
    closer: Option<Closer>,
    title: Option<String>,
    title_seq: u64,
    reconnects: u32,
}

struct Shared {
    st: Mutex<State>,
    cv: Condvar,
}

/// What the server said about the stream.
#[derive(Clone, Debug, Default)]
pub struct Info {
    pub content_type: String,
    pub length: Option<u64>,
    pub seekable: bool,
    pub live: bool,
    /// `icy-name`, `icy-br`.
    pub name: Option<String>,
    pub bitrate: Option<u32>,
}

pub struct HttpSource {
    url: String,
    shared: Arc<Shared>,
    pub info: Info,
}

impl HttpSource {
    /// Connects and starts the reader thread. `.pls` and `.m3u` answers are
    /// followed to their first entry.
    pub fn open(url: &str) -> io::Result<HttpSource> {
        let mut url = url.to_string();
        let mut resp = http::get(&url, 0, true)?;
        for _ in 0..2 {
            let ct = resp.content_type();
            let playlist = ct.contains("mpegurl") || ct.contains("scpls") || ct == "audio/x-scpls" || url.ends_with(".pls") || url.ends_with(".m3u") || url.ends_with(".m3u8") && !ct.starts_with("audio/mp");
            if !playlist {
                break;
            }
            let text = String::from_utf8_lossy(&resp.bytes(64 * 1024)?).into_owned();
            if text.contains("#EXT-X-") {
                return Err(io::Error::other("HLS streams are not supported"));
            }
            url = http::playlist_entry(&text).ok_or_else(|| io::Error::other("empty playlist"))?;
            resp = http::get(&url, 0, true)?;
        }
        let length = resp.total_length();
        let info = Info {
            content_type: resp.content_type(),
            length,
            seekable: length.is_some() && resp.accepts_ranges(),
            live: length.is_none() || resp.header("icy-metaint").is_some(),
            name: resp.header("icy-name").map(str::to_string).filter(|s| !s.is_empty()),
            bitrate: resp.header("icy-br").and_then(|b| b.split(',').next()?.trim().parse().ok()),
        };
        let shared = Arc::new(Shared { st: Mutex::new(State::default()), cv: Condvar::new() });
        let src = HttpSource { url: url.clone(), shared, info };
        src.spawn(Some(resp), 0, 0);
        Ok(src)
    }

    /// A handle kept by the engine once the source went into the decoder:
    /// the titles, the buffer, and a stop that unblocks a waiting reader.
    pub fn handle(&self) -> Handle {
        Handle(self.shared.clone())
    }

    fn spawn(&self, first: Option<http::Response>, from: u64, gen: u64) {
        let shared = self.shared.clone();
        let url = self.url.clone();
        let live = self.info.live;
        let seekable = self.info.seekable;
        let _ = std::thread::Builder::new().name("lite-audio-http".into()).spawn(move || fill(shared, url, first, from, gen, live, seekable));
    }
}

#[derive(Clone)]
pub struct Handle(Arc<Shared>);

impl Handle {
    /// The latest in-stream title and a counter that moves when it changes.
    pub fn title(&self) -> (u64, Option<String>) {
        let st = self.0.st.lock().unwrap();
        (st.title_seq, st.title.clone())
    }

    /// Bytes waiting, and whether the stream has ended.
    pub fn buffered(&self) -> (usize, bool) {
        let st = self.0.st.lock().unwrap();
        (st.data.len(), st.eof)
    }

    pub fn stop(&self) {
        let mut st = self.0.st.lock().unwrap();
        st.gen += 1;
        st.eof = true;
        st.error = Some("stopped".into());
        if let Some(c) = st.closer.take() {
            c.close();
        }
        self.0.cv.notify_all();
    }
}

impl Drop for HttpSource {
    fn drop(&mut self) {
        self.handle().stop();
    }
}

/// The reader thread: fills the buffer, reconnects, strips ICY titles.
fn fill(shared: Arc<Shared>, url: String, mut first: Option<http::Response>, mut offset: u64, gen: u64, live: bool, seekable: bool) {
    let mut tries = 0u32;
    loop {
        let resp = match first.take() {
            Some(r) => r,
            None => match http::get(&url, if seekable { offset } else { 0 }, true) {
                Ok(r) => r,
                Err(e) => {
                    tries += 1;
                    if tries > RETRIES || !wait_retry(&shared, gen, tries) {
                        finish(&shared, gen, Some(e.to_string()));
                        return;
                    }
                    continue;
                }
            },
        };
        let metaint: usize = resp.header("icy-metaint").and_then(|v| v.trim().parse().ok()).unwrap_or(0);
        let (mut body, closer) = resp.into_body();
        {
            let mut st = shared.st.lock().unwrap();
            if st.gen != gen {
                closer.close();
                return;
            }
            st.closer = Some(closer);
        }
        let started = Instant::now();
        let mut until_meta = metaint;
        let mut buf = vec![0u8; 16 * 1024];
        let ended: Result<(), String> = loop {
            // Wait for room.
            {
                let mut st = shared.st.lock().unwrap();
                while st.data.len() >= BUFFER && st.gen == gen {
                    st = shared.cv.wait(st).unwrap();
                }
                if st.gen != gen {
                    return;
                }
            }
            let want = if metaint > 0 { buf.len().min(until_meta) } else { buf.len() };
            let n = match body.read(&mut buf[..want]) {
                Ok(0) => break Ok(()),
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => break Err(e.to_string()),
            };
            {
                let mut st = shared.st.lock().unwrap();
                if st.gen != gen {
                    return;
                }
                st.data.extend(&buf[..n]);
                shared.cv.notify_all();
            }
            offset += n as u64;
            if metaint > 0 {
                until_meta -= n;
                if until_meta == 0 {
                    until_meta = metaint;
                    match read_meta(&mut body) {
                        Ok(Some(title)) => {
                            let mut st = shared.st.lock().unwrap();
                            if st.title.as_deref() != Some(title.as_str()) {
                                st.title = Some(title);
                                st.title_seq += 1;
                            }
                        }
                        Ok(None) => {}
                        Err(e) => break Err(e.to_string()),
                    }
                }
            }
        };
        let done_ok = ended.is_ok();
        if done_ok && !live {
            finish(&shared, gen, None);
            return;
        }
        // A dropped connection: a good run resets the count.
        if started.elapsed() > Duration::from_secs(30) {
            tries = 0;
        }
        tries += 1;
        if (!live && !seekable) || tries > RETRIES || !wait_retry(&shared, gen, tries) {
            finish(&shared, gen, ended.err().or(Some("the stream ended".into())));
            return;
        }
        shared.st.lock().unwrap().reconnects += 1;
    }
}

/// Sleeps 1, 2, 4... seconds before a new attempt; false when stopped meanwhile.
fn wait_retry(shared: &Shared, gen: u64, tries: u32) -> bool {
    let wait = Duration::from_millis(500 << tries.min(4));
    let st = shared.st.lock().unwrap();
    let (st, _) = shared.cv.wait_timeout_while(st, wait, |s| s.gen == gen).unwrap();
    st.gen == gen
}

fn finish(shared: &Shared, gen: u64, error: Option<String>) {
    let mut st = shared.st.lock().unwrap();
    if st.gen == gen {
        st.eof = true;
        st.error = error;
        shared.cv.notify_all();
    }
}

/// One ICY metadata block: a length byte (times 16), then
/// `StreamTitle='...';StreamUrl='...';`.
fn read_meta(r: &mut dyn Read) -> io::Result<Option<String>> {
    let mut len = [0u8; 1];
    r.read_exact(&mut len)?;
    let n = len[0] as usize * 16;
    if n == 0 {
        return Ok(None);
    }
    let mut block = vec![0u8; n];
    r.read_exact(&mut block)?;
    Ok(parse_stream_title(&block))
}

pub fn parse_stream_title(block: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(block);
    let start = text.find("StreamTitle='")? + "StreamTitle='".len();
    let rest = &text[start..];
    let end = rest.find("';").unwrap_or_else(|| rest.trim_end_matches('\0').trim_end_matches('\'').len());
    let t = rest[..end].trim();
    (!t.is_empty()).then(|| t.to_string())
}

impl Read for HttpSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut st = self.shared.st.lock().unwrap();
        loop {
            if !st.data.is_empty() {
                let n = buf.len().min(st.data.len());
                let State { data, history, .. } = &mut *st;
                for (i, b) in data.drain(..n).enumerate() {
                    buf[i] = b;
                    history.push_back(b);
                }
                let over = st.history.len().saturating_sub(HISTORY);
                st.history.drain(..over);
                st.pos += n as u64;
                self.shared.cv.notify_all();
                return Ok(n);
            }
            if st.eof {
                return match &st.error {
                    Some(e) if e == "stopped" => Err(io::Error::new(io::ErrorKind::Interrupted, "stopped")),
                    Some(e) if !self.info.live => Err(io::Error::other(e.clone())),
                    _ => Ok(0),
                };
            }
            st = self.shared.cv.wait(st).unwrap();
        }
    }
}

impl Seek for HttpSource {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let mut st = self.shared.st.lock().unwrap();
        let target = match to {
            SeekFrom::Start(n) => n as i64,
            SeekFrom::Current(d) => st.pos as i64 + d,
            SeekFrom::End(d) => match self.info.length {
                Some(len) => len as i64 + d,
                None => return Err(io::Error::new(io::ErrorKind::Unsupported, "no length")),
            },
        };
        if target < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "before the start"));
        }
        let target = target as u64;
        if target == st.pos {
            return Ok(target);
        }
        // Back into what was read lately.
        if target < st.pos && st.pos - target <= st.history.len() as u64 {
            let back = (st.pos - target) as usize;
            let keep = st.history.len() - back;
            let moved: Vec<u8> = st.history.drain(keep..).collect();
            for b in moved.into_iter().rev() {
                st.data.push_front(b);
            }
            st.pos = target;
            return Ok(target);
        }
        // Forward within the buffer.
        if target > st.pos && target - st.pos <= st.data.len() as u64 {
            let skip = (target - st.pos) as usize;
            let skipped: Vec<u8> = st.data.drain(..skip).collect();
            st.history.extend(skipped);
            let over = st.history.len().saturating_sub(HISTORY);
            st.history.drain(..over);
            st.pos = target;
            self.shared.cv.notify_all();
            return Ok(target);
        }
        if !self.info.seekable {
            return Err(io::Error::new(io::ErrorKind::Unsupported, "the stream cannot seek"));
        }
        // Somewhere else: a new connection from there.
        st.gen += 1;
        if let Some(c) = st.closer.take() {
            c.close();
        }
        st.data.clear();
        st.history.clear();
        st.pos = target;
        st.eof = false;
        st.error = None;
        let gen = st.gen;
        self.shared.cv.notify_all();
        drop(st);
        self.spawn(None, target, gen);
        Ok(target)
    }
}

impl symphonia::core::io::MediaSource for HttpSource {
    fn is_seekable(&self) -> bool {
        self.info.seekable
    }

    fn byte_len(&self) -> Option<u64> {
        if self.info.seekable {
            self.info.length
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_titles() {
        assert_eq!(parse_stream_title(b"StreamTitle='Artist - Song';StreamUrl='';\0\0").as_deref(), Some("Artist - Song"));
        assert_eq!(parse_stream_title(b"StreamTitle='';\0"), None);
        assert_eq!(parse_stream_title(b"nothing"), None);
    }
}
