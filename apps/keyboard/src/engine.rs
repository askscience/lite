//! The words, on a thread of their own: loading a dictionary and ranking
//! suggestions never hold a key back. The thread sleeps on its channel; an
//! answer is left in a slot and the app is woken through a socket it polls.

use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use lite_keyboard_core::languages;
use lite_keyboard_core::learned::Learned;
use lite_keyboard_core::store::{start_download, store};
use lite_keyboard_core::typist::Suggested;

/// Learned words are written this long after the last one (and when the
/// keyboard hides or leaves); a dictionary (a few MB in memory) is dropped this
/// long after the keyboard hid.
const REST_AFTER: Duration = Duration::from_secs(20);
/// The longest word asked about.
const MAX_WORD: usize = 40;

enum Ask {
    /// Read this language's dictionary now, so the first word finds it ready.
    Load(String),
    Suggest { lang: String, word: String },
    Learn { lang: String, word: String },
    Forget,
    /// The keyboard hid.
    Rest,
}

pub struct Engine {
    ask: Option<Sender<Ask>>,
    slot: Arc<Mutex<Option<Suggested>>>,
    wake: UnixStream,
    wake_tx: UnixStream,
    thread: Option<JoinHandle<()>>,
}

impl Engine {
    pub fn start() -> std::io::Result<Engine> {
        let (wake, wake_tx) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        wake_tx.set_nonblocking(true)?;
        let (ask, rx) = channel();
        let slot = Arc::new(Mutex::new(None));
        let (out, tx) = (slot.clone(), wake_tx.try_clone()?);
        let thread = std::thread::Builder::new().name("words".into()).spawn(move || work(rx, out, tx))?;
        Ok(Engine { ask: Some(ask), slot, wake, wake_tx, thread: Some(thread) })
    }

    fn send(&self, a: Ask) {
        if let Some(tx) = &self.ask {
            let _ = tx.send(a);
        }
    }

    pub fn load(&self, lang: &str) {
        self.send(Ask::Load(lang.into()));
    }

    pub fn suggest(&self, lang: &str, word: &str) {
        self.send(Ask::Suggest { lang: lang.into(), word: word.into() });
    }

    pub fn learn(&self, lang: &str, word: String) {
        self.send(Ask::Learn { lang: lang.into(), word });
    }

    pub fn forget(&self) {
        self.send(Ask::Forget);
    }

    /// The keyboard hid: saves what was learned, and lets the dictionary go if
    /// it stays hidden.
    pub fn rest(&self) {
        self.send(Ask::Rest);
    }

    /// Downloads `lang`'s dictionary in the background; the app is woken when
    /// it is over.
    pub fn download(&self, lang: &str) {
        let (Some(lang), Ok(mut tx)) = (languages::find(lang), self.wake_tx.try_clone()) else { return };
        start_download(lang, move || {
            let _ = tx.write_all(b"d");
        });
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.wake.as_fd()
    }

    /// The app was woken: the newest answer, and whether a download ended.
    pub fn ready(&mut self) -> (Option<Suggested>, bool) {
        let mut buf = [0u8; 64];
        let mut downloaded = false;
        while let Ok(n @ 1..) = self.wake.read(&mut buf) {
            downloaded |= buf[..n].contains(&b'd');
        }
        (self.slot.lock().ok().and_then(|mut s| s.take()), downloaded)
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // The channel closes: the thread saves what it learned and ends.
        self.ask = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn work(rx: Receiver<Ask>, slot: Arc<Mutex<Option<Suggested>>>, mut wake: UnixStream) {
    let mut learned = Learned::new(lite_keyboard_core::data_dir().join("learned"));
    let save = |l: &mut Learned| {
        if let Err(e) = l.save() {
            eprintln!("lite-keyboard: cannot save the learned words: {e}");
        }
    };
    let mut next = None;
    let mut resting = false;
    loop {
        let ask = match next.take() {
            Some(a) => a,
            None if learned.dirty() || resting => match rx.recv_timeout(REST_AFTER) {
                Ok(a) => a,
                Err(RecvTimeoutError::Timeout) => {
                    save(&mut learned);
                    if std::mem::take(&mut resting) {
                        store().keep_only("");
                    }
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            },
            None => match rx.recv() {
                Ok(a) => a,
                Err(_) => break,
            },
        };
        match ask {
            Ask::Load(lang) => {
                resting = false;
                store().keep_only(&lang);
                store().lexicon(&lang);
            }
            Ask::Suggest { lang, word } => {
                // Typed faster than answered: only the last word matters.
                if let Ok(a) = rx.try_recv() {
                    let newer = matches!(a, Ask::Suggest { .. });
                    next = Some(a);
                    if newer {
                        continue;
                    }
                }
                let Some(lx) = store().lexicon(&lang) else { continue };
                let asked: String = word.chars().take(MAX_WORD).collect();
                let s = lx.suggest(&asked, &learned.like(&lang, &asked));
                if let Ok(mut out) = slot.lock() {
                    *out = Some(Suggested { word, items: s.items, autocorrect: s.autocorrect });
                }
                let _ = wake.write_all(b"s");
            }
            Ask::Learn { lang, word } => {
                learned.learn(&lang, &word);
            }
            Ask::Forget => learned.forget(),
            Ask::Rest => {
                save(&mut learned);
                resting = true;
            }
        }
    }
    save(&mut learned);
}
