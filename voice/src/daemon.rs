//! `lite-voice --daemon`: the voice process the dock and the chat talk to
//! (messages in [`lite_voice::client`]). One job at a time (listening,
//! speaking or a download) on a worker thread; the main thread waits in
//! `poll` on the socket and wakes only for a message, the end of a job, the
//! model's unload time or its own exit.
//!
//! Idle it holds no model and no audio device: a few MB. The Vosk model
//! leaves memory after the tier's idle time; the process leaves after ten
//! minutes without a request (three on the netbook).
//!
//! A program may ask it to wait for the wake words (`wake`): the microphone is then open
//! whenever nothing else runs, and the process stays. Any other job goes first.

use std::os::fd::AsRawFd;
use std::os::unix::net::UnixDatagram;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lite_audio::capture::SourceSpec;
use lite_audio::sink::Spec;
use lite_hw::Tier;
use lite_voice::client::{Reply, DAEMON};
use lite_voice::engine::{Error, Event};
use lite_voice::{lang, models, paths, piper, whisper, Voice};

/// The worker tells the main loop it finished (sent to our own socket), with
/// its job's number: one that gave way to a newer job must not end that one.
const DONE: &str = "\u{1}done ";

/// The job that gives way to every other: the microphone waits for the wake words.
const WAITING: &str = "waiting";

struct Job {
    number: u64,
    kind: &'static str,
    stop: Arc<AtomicBool>,
    handle: std::thread::JoinHandle<()>,
}

struct Daemon {
    /// Jobs started so far.
    jobs: u64,
    sock: UnixDatagram,
    voice: Arc<Voice>,
    job: Option<Job>,
    last_request: Instant,
    exit_after: Duration,
    /// Settings changed while a job ran: read them when it ends.
    reload: bool,
    quit: bool,
    /// Who asked for the wake words, and the name that goes in them.
    wake: Option<(String, String)>,
    /// The microphone or its model were not there: when to try again, and how often it went so.
    again: Option<Instant>,
    failed: Arc<AtomicU32>,
}

/// Runs until `quit` or the idle exit. `first`: a request given on the command line.
pub fn run(first: Option<String>) -> i32 {
    if let Some(m) = &first {
        if lite_voice::client::send(m) {
            return 0;
        }
    } else if lite_voice::client::send("ping") {
        eprintln!("lite-voice: the daemon is already running");
        return 0;
    }
    let path = paths::socket(DAEMON);
    let _ = std::fs::create_dir_all(path.parent().expect("runtime dir"));
    let _ = std::fs::remove_file(&path);
    let sock = match UnixDatagram::bind(&path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("lite-voice: {}: {e}", path.display());
            return 1;
        }
    };
    let _ = sock.set_nonblocking(true);
    let voice = Voice::new();
    let exit_after = Duration::from_secs(if voice.tier == Tier::Minimal { 180 } else { 600 });
    let mut d = Daemon { jobs: 0, sock, voice: Arc::new(voice), job: None, last_request: Instant::now(), exit_after, reload: false, quit: false, wake: None, again: None, failed: Arc::default() };
    if let Some(m) = first {
        d.command(&m);
    }
    d.write_state();
    d.run_loop();
    if let Some(j) = d.job.take() {
        j.stop.store(true, Ordering::Relaxed);
        let _ = j.handle.join();
    }
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(paths::runtime_dir().join("voice.json"));
    0
}

fn reply(app: &str, r: &Reply) {
    if app.is_empty() || app == "-" {
        return;
    }
    let _ = UnixDatagram::unbound().and_then(|s| s.send_to(r.to_message().as_bytes(), paths::socket(app)));
}

fn event_reply(e: &Event) -> Reply {
    match e {
        Event::State(s) => Reply::State((*s).to_string()),
        Event::Download(p) => Reply::Download(*p),
        Event::Level(l) => Reply::Level(*l),
        Event::Wave(p) => Reply::Wave(p.clone()),
        Event::Woke => Reply::Woke,
        Event::Partial(t) => Reply::Partial(t.clone()),
    }
}

/// Tells `app` how a job goes; the shape of the sound only to who asked for it.
fn events(app: &str, shape: bool) -> impl Fn(Event) + '_ {
    move |e| {
        if shape || !matches!(e, Event::Wave(_)) {
            reply(app, &event_reply(&e));
        }
    }
}

fn error_reply(e: &Error) -> Reply {
    Reply::Error { code: e.code().to_string(), message: e.to_string() }
}

impl Daemon {
    fn run_loop(&mut self) {
        let mut buf = vec![0u8; 256 * 1024];
        while !self.quit {
            self.wait_for_name();
            let timeout = self.timeout();
            let mut fds = [libc::pollfd { fd: self.sock.as_raw_fd(), events: libc::POLLIN, revents: 0 }];
            // SAFETY: one pollfd we own.
            unsafe { libc::poll(fds.as_mut_ptr(), 1, timeout) };
            while let Ok(n) = self.sock.recv(&mut buf) {
                let msg = String::from_utf8_lossy(&buf[..n]).into_owned();
                self.command(msg.trim_end_matches('\n'));
            }
            if self.voice.unload_idle() {
                self.write_state();
            }
            if self.job.is_none() && self.wake.is_none() && self.voice.loaded().is_none() && self.voice.piper_loaded().is_none() && self.voice.qwen_loaded().is_none() && self.voice.whisper_loaded().is_none() && self.last_request.elapsed() >= self.exit_after {
                self.quit = true;
            }
        }
    }

    /// Milliseconds until something is due: the model's unload or the exit.
    fn timeout(&self) -> i32 {
        let mut due = if self.wake.is_some() { Duration::from_secs(3600) } else { self.exit_after.saturating_sub(self.last_request.elapsed()) };
        if let Some(a) = self.again.filter(|_| self.job.is_none()) {
            due = due.min(a.saturating_duration_since(Instant::now()));
        }
        if let Some(u) = self.voice.unload_in() {
            due = due.min(u);
        }
        if self.job.is_some() {
            // A job's end arrives as a message; the unload clock waits for it.
            due = due.max(Duration::from_secs(1));
        }
        (due.as_millis().min(i32::MAX as u128) as i32).saturating_add(5)
    }

    fn command(&mut self, msg: &str) {
        if let Some(number) = msg.strip_prefix(DONE) {
            let Some(j) = self.job.take_if(|j| number.parse() == Ok(j.number)) else { return };
            let _ = j.handle.join();
            if self.reload {
                self.reload = false;
                self.reload_voice();
            }
            self.last_request = Instant::now();
            self.write_state();
            return;
        }
        self.last_request = Instant::now();
        let (verb, rest) = msg.split_once(' ').unwrap_or((msg, ""));
        match verb {
            "wake" => {
                let (app, name) = rest.split_once(' ').unwrap_or((rest, ""));
                let want = Some((app.trim().to_string(), name.trim().to_string())).filter(|w| !w.1.is_empty() && self.voice.cfg.wake_word);
                self.again = None;
                if self.wake != want {
                    self.wake = want;
                    self.stop_waiting();
                }
            }
            "listen" | "hear" => {
                let shape = verb == "hear";
                let app = rest.trim().to_string();
                self.start("listening", &app, move |v, stop, app| {
                    let ev = events(app, shape);
                    match v.listen_once(&SourceSpec::from_env(), stop, &ev) {
                        Ok(Some(t)) => reply(app, &Reply::Text(t)),
                        Ok(None) => reply(app, &Reply::Nothing),
                        Err(e) => reply(app, &error_reply(&e)),
                    }
                });
            }
            "speak" | "say" => {
                let shape = verb == "say";
                let (app, text) = rest.split_once(' ').unwrap_or((rest, ""));
                let text = match text.strip_prefix('@') {
                    // A long text in a file of the runtime folder, read and removed.
                    Some(p) if std::path::Path::new(p).starts_with(paths::runtime_dir()) => {
                        let t = std::fs::read_to_string(p).unwrap_or_default();
                        let _ = std::fs::remove_file(p);
                        t
                    }
                    _ => text.to_string(),
                };
                self.start("speaking", app, move |v, stop, app| {
                    let ev = events(app, shape);
                    match v.say(&text, &Spec::from_env(), stop, &ev) {
                        Ok(()) => reply(app, &Reply::Spoken),
                        Err(e) => reply(app, &error_reply(&e)),
                    }
                });
            }
            // `download APP piper VOICE`, `download APP whisper MODEL`: with its engine the first time.
            "download" if matches!(rest.split_whitespace().nth(1), Some("piper" | "whisper")) => {
                let mut it = rest.split_whitespace();
                let app = it.next().unwrap_or("-").to_string();
                let of_piper = it.next() == Some("piper");
                let key = it.next().unwrap_or("").to_string();
                self.start("downloading", &app, move |_v, stop, app| {
                    reply(app, &Reply::State("downloading".into()));
                    let mut last = 255;
                    let progress = |done: u64, total: u64| {
                        let p = (done * 100 / total.max(1)) as u8;
                        if p != last {
                            last = p;
                            reply(app, &Reply::Download(p));
                        }
                    };
                    let r = if of_piper {
                        piper::find(&key).ok_or(format!("no Piper voice {key}")).and_then(|v| piper::download(v, stop, progress))
                    } else {
                        whisper::find(&key).ok_or(format!("no Whisper model {key}")).and_then(|m| whisper::download(m, stop, progress))
                    };
                    match r {
                        Ok(_) => reply(app, &Reply::State("idle".into())),
                        Err(e) => reply(app, &Reply::Error { code: if stop.load(Ordering::Relaxed) { "cancelled" } else { "model" }.into(), message: e }),
                    }
                });
                // The voice may now be the one that speaks.
                self.reload = true;
            }
            "remove" if rest.split_whitespace().nth(1) == Some("whisper") => {
                let mut it = rest.split_whitespace();
                let app = it.next().unwrap_or("-").to_string();
                let r = match it.nth(1).and_then(whisper::find) {
                    _ if self.busy() => Err(("busy", "a job runs".to_string())),
                    None => Err(("model", "no such Whisper model".to_string())),
                    Some(m) => {
                        if self.voice.whisper_loaded() == Some(m.id) {
                            self.voice.unload();
                        }
                        whisper::remove(m).map_err(|e| ("model", e.to_string()))
                    }
                };
                match r {
                    Ok(()) => {
                        self.reload_voice();
                        self.command(&format!("status {app}"));
                    }
                    Err((code, message)) => reply(&app, &Reply::Error { code: code.into(), message }),
                }
            }
            "remove" if rest.split_whitespace().nth(1) == Some("piper") => {
                let mut it = rest.split_whitespace();
                let app = it.next().unwrap_or("-").to_string();
                let key = it.nth(1).unwrap_or("");
                match piper::find(key) {
                    Some(_) if self.busy() => reply(&app, &Reply::Error { code: "busy".into(), message: "a job runs".into() }),
                    Some(pv) => {
                        if self.voice.piper_loaded() == Some(pv.key) {
                            self.voice.unload();
                        }
                        match piper::remove(pv) {
                            Ok(()) => {
                                self.reload_voice();
                                self.command(&format!("status {app}"));
                            }
                            Err(e) => reply(&app, &Reply::Error { code: "model".into(), message: e.to_string() }),
                        }
                    }
                    None => reply(&app, &Reply::Error { code: "model".into(), message: format!("no Piper voice {key}") }),
                }
            }
            "download" => {
                let mut it = rest.split_whitespace();
                let app = it.next().unwrap_or("-").to_string();
                let code = it.next().unwrap_or("").to_string();
                let size = it.next().unwrap_or("small").to_string();
                self.start("downloading", &app, move |_v, stop, app| {
                    let m = lang::find(&code).and_then(|l| if size == "large" { l.large } else { l.small });
                    let Some(m) = m else {
                        reply(app, &Reply::Error { code: "model".into(), message: format!("no {size} model for {code}") });
                        return;
                    };
                    reply(app, &Reply::State("downloading".into()));
                    let mut last = 255;
                    match models::download(&m, stop, |done, total| {
                        let p = (done * 100 / total.max(1)) as u8;
                        if p != last {
                            last = p;
                            reply(app, &Reply::Download(p));
                        }
                    }) {
                        Ok(_) => reply(app, &Reply::State("idle".into())),
                        Err(e) => reply(app, &Reply::Error { code: if stop.load(Ordering::Relaxed) { "cancelled" } else { "model" }.into(), message: e }),
                    }
                });
            }
            "remove" => {
                let mut it = rest.split_whitespace();
                let app = it.next().unwrap_or("-").to_string();
                let code = it.next().unwrap_or("");
                let size = it.next().unwrap_or("small");
                let m = lang::find(code).and_then(|l| if size == "large" { l.large } else { l.small });
                match m {
                    Some(_) if self.busy() => reply(&app, &Reply::Error { code: "busy".into(), message: "a job runs".into() }),
                    Some(m) => {
                        if self.voice.loaded() == Some(m.name) {
                            self.voice.unload();
                        }
                        match models::remove(&m) {
                            Ok(()) => self.command(&format!("status {app}")),
                            Err(e) => reply(&app, &Reply::Error { code: "model".into(), message: e.to_string() }),
                        }
                    }
                    None => reply(&app, &Reply::Error { code: "model".into(), message: format!("no {size} model for {code}") }),
                }
            }
            "preload" => {
                self.start("loading", "-", |v, stop, _| {
                    let _ = match v.stt_plan().first().copied() {
                        Some(lite_voice::plan::Stt::Vosk(m)) => v.model(&m, false, stop, &|_| {}).map(|_| ()),
                        Some(lite_voice::plan::Stt::Whisper(m)) => v.whisper_ready(m, &|_| {}),
                        _ => Ok(()),
                    };
                    // Piper's helper too, when it speaks first (its voice takes seconds to load).
                    if let Err(e) = v.preload_piper() {
                        eprintln!("lite-voice: {e}");
                    }
                });
            }
            "stop" => {
                if let Some(j) = &self.job {
                    j.stop.store(true, Ordering::Relaxed);
                }
            }
            "unload" => {
                self.voice.unload();
                self.write_state();
            }
            "reload" => {
                if self.job.as_ref().is_some_and(|j| j.kind != WAITING) {
                    self.reload = true;
                } else {
                    self.reload_voice();
                    self.write_state();
                }
            }
            "state" => self.write_state(),
            // Settings › Voice: the status in a file, then `voice status` to the page.
            "status" => {
                let st = lite_voice::status::status(&self.voice);
                let p = lite_voice::status::path();
                let tmp = p.with_extension("json.tmp");
                if serde_json::to_vec(&st).is_ok_and(|b| std::fs::write(&tmp, b).is_ok()) && std::fs::rename(&tmp, &p).is_ok() {
                    reply(rest.trim(), &Reply::Status);
                }
            }
            "ping" => {}
            "quit" => {
                if let Some(j) = &self.job {
                    j.stop.store(true, Ordering::Relaxed);
                }
                self.quit = true;
            }
            _ => eprintln!("lite-voice: unknown request {verb}"),
        }
    }

    /// Ends the wait for the wake words, when that is what runs.
    fn stop_waiting(&mut self) {
        if let Some(j) = self.job.take_if(|j| j.kind == WAITING) {
            j.stop.store(true, Ordering::Relaxed);
            let _ = j.handle.join();
        }
    }

    /// Waits for the wake words when somebody wants them and nothing else runs.
    fn wait_for_name(&mut self) {
        let Some((app, name)) = self.wake.clone().filter(|_| self.job.is_none() && !self.quit && self.again.is_none_or(|a| a <= Instant::now())) else { return };
        // Unless it goes well: a microphone may be plugged in, a model may come later.
        let failed = self.failed.clone();
        self.again = Some(Instant::now() + Duration::from_secs(match failed.load(Ordering::Relaxed) {
            0 => 0,
            n => (15 << n.min(5)).min(300),
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let (voice, s) = (self.voice.clone(), stop.clone());
        self.jobs += 1;
        let number = self.jobs;
        let handle = std::thread::spawn(move || {
            let woke = AtomicBool::new(false);
            let tell = events(&app, true);
            // Before the wake words nobody hears of it.
            let ev = |e: Event| {
                if e == Event::Woke {
                    woke.store(true, Ordering::Relaxed);
                }
                if woke.load(Ordering::Relaxed) {
                    tell(e);
                }
            };
            let r = voice.wait_for(&name, &SourceSpec::from_env(), &s, &ev);
            match &r {
                Err(Error::Cancelled) | Ok(_) => failed.store(0, Ordering::Relaxed),
                Err(e) => {
                    if failed.fetch_add(1, Ordering::Relaxed) == 0 {
                        eprintln!("lite-voice: waiting for \"{name}\": {e}");
                    }
                }
            }
            if woke.load(Ordering::Relaxed) {
                reply(&app, &match r {
                    Ok(Some(t)) => Reply::Text(t),
                    Ok(None) => Reply::Nothing,
                    Err(e) => error_reply(&e),
                });
                reply(&app, &Reply::State("idle".into()));
            }
            lite_voice::client::send(&format!("{DONE}{number}"));
        });
        self.job = Some(Job { number, kind: WAITING, stop, handle });
        self.write_state();
    }

    fn reload_voice(&mut self) {
        let fresh = Voice::new();
        // The loaded model stays when the language did not change.
        if let Some(name) = self.voice.loaded() {
            if fresh.stt_plan().iter().any(|s| matches!(s, lite_voice::plan::Stt::Vosk(m) if m.name == name)) {
                fresh.adopt_model(&self.voice);
            }
        }
        // Piper's helper stays when it runs the voice that still speaks.
        fresh.adopt_piper(&self.voice);
        fresh.adopt_whisper(&self.voice);
        fresh.adopt_qwen(&self.voice);
        self.voice = Arc::new(fresh);
        if !self.voice.cfg.wake_word {
            self.wake = None;
        }
        // It waits with the settings of before.
        self.stop_waiting();
    }

    /// A job somebody asked for runs.
    fn busy(&self) -> bool {
        self.job.as_ref().is_some_and(|j| j.kind != WAITING)
    }

    /// Runs `work` on the worker thread unless a job runs; `app` gets `busy` then.
    fn start(&mut self, kind: &'static str, app: &str, work: impl FnOnce(&Voice, &AtomicBool, &str) + Send + 'static) {
        self.stop_waiting();
        if let Some(j) = &self.job {
            // Speaking gives way to listening (the user wants to talk now).
            if kind == "listening" && j.kind == "speaking" {
                j.stop.store(true, Ordering::Relaxed);
                if let Some(j) = self.job.take() {
                    let _ = j.handle.join();
                }
            } else {
                reply(app, &Reply::Error { code: "busy".into(), message: format!("already {}", j.kind) });
                return;
            }
        }
        let stop = Arc::new(AtomicBool::new(false));
        let voice = self.voice.clone();
        let app = app.to_string();
        let s = stop.clone();
        self.jobs += 1;
        let number = self.jobs;
        let handle = std::thread::spawn(move || {
            work(&voice, &s, &app);
            reply(&app, &Reply::State("idle".into()));
            lite_voice::client::send(&format!("{DONE}{number}"));
        });
        self.job = Some(Job { number, kind, stop, handle });
        self.write_state();
    }

    /// `$XDG_RUNTIME_DIR/lite/voice.json`: what the daemon does and holds.
    fn write_state(&self) {
        let v = &self.voice;
        let state = serde_json::json!({
            "job": self.job.as_ref().map(|j| j.kind).unwrap_or("idle"),
            "model": v.loaded(),
            "piper": v.piper_loaded(),
            "whisper": v.whisper_loaded(),
            "qwen": v.qwen_loaded(),
            "tier": v.tier.name(),
            "language": v.cfg.language(),
            "stt": v.stt_plan().iter().map(|s| s.name()).collect::<Vec<_>>(),
            "tts": v.tts_plan().iter().map(|t| t.name()).collect::<Vec<_>>(),
            "pid": std::process::id(),
        });
        let _ = std::fs::write(paths::runtime_dir().join("voice.json"), state.to_string());
    }
}
