//! Everything that reads or writes files, on one thread of its own: the window never
//! waits for a disk. Answers carry the number of their question, so a late one is
//! dropped.

use std::io::Write;
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};

use lite_thread_core::board::Point;
use lite_thread_core::group::{self, gather, LINES};
use lite_thread_core::level::{far, Level};
use lite_thread_core::moment::{bounds, day_of};
use lite_thread_core::sources::Sources;
use lite_thread_core::store::{apply, Later, Store, Subject};
use lite_thread_core::{files, words, Moment, Open, When};

pub enum Job {
    /// The things of a level; `home`: this is home, for what waits for it.
    View(u64, Level, bool),
    /// What a search finds; the numbers of a subject's own things come with it.
    Find(u64, Vec<String>),
    Do(Box<dyn FnOnce(&Store) + Send>),
    /// The index of files is read again.
    Index,
    /// Every chat, by its title.
    Chats(u64),
    /// The things an answer speaks of.
    Named(u64, String),
    /// All that the first screen shows.
    Day(bool),
    /// The thread of boards a point is on (0: the last one), and whether to go there.
    Points(i64, bool),
}

pub enum News {
    View { ask: u64, rows: Vec<Moment>, later: Vec<Later>, pocket: Vec<Moment>, subjects: Vec<Subject>, home: Option<String> },
    Found { ask: u64, rows: Vec<Moment> },
    Day(Box<crate::day::Raw>),
    /// Files came or went.
    Files,
    Named { ask: u64, rows: Vec<Moment> },
    Points { points: Vec<Point>, at: i64, go: bool, look: String },
}

pub struct Data {
    jobs: Sender<Job>,
    news: Receiver<News>,
    bell: UnixStream,
}

impl Data {
    pub fn start(sources: Sources, own: PathBuf) -> std::io::Result<Data> {
        let (bell, ring) = UnixStream::pair()?;
        bell.set_nonblocking(true)?;
        ring.set_nonblocking(true)?;
        let (jobs, todo) = channel();
        let (tell, news) = channel();
        std::thread::Builder::new().name("data".into()).spawn(move || work(&sources, &own, &todo, &tell, ring))?;
        Ok(Data { jobs, news, bell })
    }

    pub fn ask(&self, job: Job) {
        let _ = self.jobs.send(job);
    }

    /// Changes the thread's own store.
    pub fn write(&self, f: impl FnOnce(&Store) + Send + 'static) {
        self.ask(Job::Do(Box::new(f)));
    }

    /// Readable when there is news.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.bell.as_fd()
    }

    pub fn take(&self) -> Vec<News> {
        let mut buf = [0u8; 64];
        while matches!(std::io::Read::read(&mut &self.bell, &mut buf), Ok(n) if n > 0) {}
        self.news.try_iter().collect()
    }
}

fn work(sources: &Sources, own: &std::path::Path, todo: &Receiver<Job>, tell: &Sender<News>, mut ring: UnixStream) {
    let store = Store::open(own).map_err(|e| eprintln!("lite-thread: {}: {e:?}", own.display())).ok();
    let mut settings: Option<Vec<Moment>> = None;
    let mut first = true;
    let mut wait: Vec<Job> = Vec::new();
    loop {
        if wait.is_empty() {
            let Ok(j) = todo.recv() else { return };
            wait.push(j);
        }
        wait.extend(todo.try_iter());
        // Of several views or searches only the last one is still wanted.
        let job = wait.remove(0);
        let stale = match &job {
            Job::View(..) => wait.iter().any(|j| matches!(j, Job::View(..))),
            Job::Find(..) => wait.iter().any(|j| matches!(j, Job::Find(..))),
            Job::Chats(_) => wait.iter().any(|j| matches!(j, Job::Chats(_))),
            Job::Day(_) => wait.iter().any(|j| matches!(j, Job::Day(_))),
            Job::Index => wait.iter().any(|j| matches!(j, Job::Index)),
            _ => false,
        };
        if stale {
            continue;
        }
        let now = chrono::Local::now().timestamp();
        let news = match job {
            Job::View(ask, level, home) => Some(view(sources, store.as_ref(), ask, level, home, now)),
            Job::Find(ask, query) => {
                let mut rows = sources.search(store.as_ref().map(|s| &s.db), &query, now);
                if let Some(s) = &store {
                    rows = apply(rows, &s.hidden().unwrap_or_default(), &[], now, false);
                }
                rows.extend(boards(store.as_ref(), 0, i64::MAX, now).into_iter().filter(|m| words::matches(&query, &format!("{} {} {}", m.title, m.sub, m.words))).take(20));
                let known = settings.get_or_insert_with(settings_index);
                rows.extend(known.iter().filter(|m| words::matches(&query, &format!("{} {} {}", m.title, m.sub, m.words))).take(4).cloned());
                Some(News::Found { ask, rows })
            }
            Job::Do(f) => {
                if let Some(s) = &store {
                    f(s);
                }
                None
            }
            Job::Index => {
                let all = std::mem::take(&mut first);
                let changed = store.as_ref().is_some_and(|s| files::refresh(&s.db, &files::roots(), all).unwrap_or(false));
                changed.then_some(News::Files)
            }
            Job::Chats(ask) => {
                let hidden = store.as_ref().and_then(|s| s.hidden().ok()).unwrap_or_default();
                Some(News::Found { ask, rows: apply(sources.all_chats(), &hidden, &[], now, false) })
            }
            Job::Day(home) => {
                let from = bounds(day_of(now - 86_400)).0;
                let hidden = store.as_ref().and_then(|s| s.hidden().ok()).unwrap_or_default();
                let later = store.as_ref().and_then(|s| s.later().ok()).unwrap_or_default();
                let rows = apply(between(sources, store.as_ref(), from, from + 16 * 86_400, now), &hidden, &later, now, home);
                let mut raw = crate::day::Raw::read(sources, rows, now);
                raw.sure = store.as_ref().and_then(|s| serde_json::from_str(&s.get("sure")?).ok()).unwrap_or_default();
                forecast(raw.weather.as_ref());
                Some(News::Day(Box::new(raw)))
            }
            Job::Points(at, go) => Some(News::Points { points: store.as_ref().and_then(|s| s.points(at).ok()).unwrap_or_default(), at, go, look: store.as_ref().and_then(|s| s.get("board-look")).unwrap_or_default() }),
            Job::Named(ask, text) => {
                const DAYS: i64 = 60 * 86_400;
                let all = sources.between(store.as_ref().map(|s| &s.db), now - DAYS, now + DAYS, now);
                Some(News::Named { ask, rows: named(&text, all) })
            }
        };
        if let Some(n) = news {
            if tell.send(n).is_err() {
                return;
            }
            let _ = ring.write(&[1]);
        }
    }
}

/// A fresh forecast when the one there is old; not again and again without a network.
fn forecast(w: Option<&lite_sys::weather::Weather>) {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static TRIED: Mutex<Option<Instant>> = Mutex::new(None);
    let Ok(mut tried) = TRIED.lock() else { return };
    if !lite_sys::weather::stale(w) || tried.is_some_and(|t| t.elapsed() < Duration::from_secs(600)) {
        return;
    }
    *tried = Some(Instant::now());
    let _ = std::thread::Builder::new().name("forecast".into()).spawn(|| match lite_sys::weather::fetch() {
        Ok(_) => {
            lite_core::bus::send(crate::NAME, "look");
        }
        Err(e) => eprintln!("lite-thread: weather: {e}"),
    });
}

/// The threads of boards, each as one thing at the time of its last point.
fn boards(store: Option<&Store>, from: i64, to: i64, now: i64) -> Vec<Moment> {
    let all = store.and_then(|s| s.threads(from, to).ok()).unwrap_or_default();
    all.into_iter()
        .map(|p| Moment {
            id: format!("board:{}", p.root),
            app: format!("board:{}", p.board.show.first().map_or("", |w| w.kind.name())),
            title: p.board.title.clone(),
            sub: p.name.clone(),
            at: p.at.min(now),
            open: Open::Nothing,
            words: p.board.show.iter().map(|w| w.title.as_str()).collect::<Vec<_>>().join(" "),
            ..Default::default()
        })
        .collect()
}

/// What the apps have between two times, with the boards; the chat that built one is there
/// as its board.
fn between(sources: &Sources, store: Option<&Store>, from: i64, to: i64, now: i64) -> Vec<Moment> {
    let mut v = sources.between(store.map(|s| &s.db), from, to, now);
    let own = boards(store, from, to, now);
    if !own.is_empty() {
        let chats = store.and_then(|s| s.board_chats().ok()).unwrap_or_default();
        v.retain(|m| m.id.strip_prefix("chat:").is_none_or(|c| !chats.contains(c)));
        v.extend(own);
        v.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id)));
    }
    v
}

fn view(sources: &Sources, store: Option<&Store>, ask: u64, level: Level, home: bool, now: i64) -> News {
    let hidden = store.and_then(|s| s.hidden().ok()).unwrap_or_default();
    let later = store.and_then(|s| s.later().ok()).unwrap_or_default();
    let today = day_of(now);
    let rows = match level {
        Level::Day(None) => {
            let v = |a, b| between(sources, store, a, b, now);
            // Today and what comes in two weeks. A quiet morning has the days before it.
            let start = bounds(today).0;
            let mut v1 = apply(v(start, start + 15 * 86_400), &hidden, &later, now, home);
            let (next, day): (Vec<Moment>, Vec<Moment>) = v1.drain(..).partition(|m| m.when == When::Next);
            let (live, past): (Vec<Moment>, Vec<Moment>) = day.into_iter().partition(|m| m.when == When::Now);
            let mut rows = gather(past, LINES - 2);
            let mut before = today;
            for _ in 0..4 {
                if rows.len() >= 5 {
                    break;
                }
                before = before.pred_opt().unwrap_or(before);
                let (a, b) = bounds(before);
                let mut old = gather(apply(v(a, b), &hidden, &[], now, false).into_iter().filter(|m| !later.iter().any(|l| l.moment.id == m.id)).collect(), 5);
                old.append(&mut rows);
                rows = old;
            }
            rows.extend(live);
            let mut next = next;
            next.sort_by_key(|m| m.at);
            next.truncate(8);
            rows.extend(next);
            rows
        }
        Level::Day(Some(d)) => {
            let (a, b) = bounds(d);
            gather(apply(between(sources, store, a, b, now), &hidden, &[], now, false), LINES + 2)
        }
        Level::Month(..) | Level::Year(_) => {
            let (a, b) = level.span(today);
            far(apply(between(sources, store, a, b, now), &hidden, &[], now, false), level, now)
        }
    };
    News::View { ask, rows, later, pocket: store.and_then(|s| s.pocketed().ok()).unwrap_or_default(), subjects: store.and_then(|s| s.subjects().ok()).unwrap_or_default(), home: store.and_then(|s| s.get("home")).filter(|h| !h.is_empty()) }
}

/// What `m` holds, as lines.
pub fn inside(m: &Moment) -> Vec<Moment> {
    group::open(&m.inside)
}

/// The settings by name (`category TAB key TAB title TAB category's name TAB words`).
fn settings_index() -> Vec<Moment> {
    let out = Command::new(crate::talks::program("lite-settings")).arg("index").stdin(Stdio::null()).stderr(Stdio::null()).output();
    parse_settings(&out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default())
}

fn parse_settings(text: &str) -> Vec<Moment> {
    text.lines()
        .filter_map(|l| {
            let mut f = l.split('\t');
            let (cat, key, title, group) = (f.next()?, f.next()?, f.next()?, f.next()?);
            Some(Moment { id: format!("settings:{cat}:{key}"), app: "settings".into(), title: title.into(), sub: group.into(), words: f.next().unwrap_or("").into(), at: i64::MAX / 8, when: When::Next, open: Open::App { app: "lite-settings".into(), message: format!("open {cat} {key}") }, ..Default::default() })
        })
        .collect()
}

/// The things whose whole name stands in `text`, the nearest ones if there are many.
fn named(text: &str, all: Vec<Moment>) -> Vec<Moment> {
    let text = format!(" {} ", words::split(text).join(" "));
    let mut v: Vec<Moment> = all
        .into_iter()
        .filter(|m| !matches!(m.app.as_str(), "chat" | "settings") && !matches!(m.open, Open::Window(_) | Open::Program(_)))
        .filter(|m| {
            let name = words::split(m.title.trim_end_matches(".md").trim_end_matches(".txt")).join(" ");
            name.chars().count() >= 4 && text.contains(&format!(" {name} "))
        })
        .collect();
    if v.len() > 8 {
        v.drain(..v.len() - 8);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_an_answer_speaks_of() {
        let m = |app: &str, title: &str| Moment { id: title.into(), app: app.into(), title: title.into(), ..Default::default() };
        let all = vec![m("notes", "Città da vedere"), m("tasks", "Call"), m("calendar", "Dentist"), m("chat", "Dentist"), m("notes", "It")];
        let got: Vec<(String, String)> = named("The **dentist** is at 9; it is in «citta da vedere». Recall it.", all).into_iter().map(|m| (m.app, m.title)).collect();
        assert_eq!(got, [("notes".into(), "Città da vedere".into()), ("calendar".to_string(), "Dentist".to_string())]);
    }

    #[test]
    fn settings_by_name() {
        let s = parse_settings("display\tk\tScale\tDisplay\tzoom\nbroken\n");
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].open, Open::App { app: "lite-settings".into(), message: "open display k".into() });
    }
}
