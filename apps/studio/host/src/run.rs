//! What every format shares: looking inside a file, the audio thread, and the
//! talk with Studio. A format gives a [`File`], its plug-ins as [`Inside`] and
//! their audio side as [`Sound`].

use std::cell::UnsafeCell;
use std::io::{Read, Write};
use std::os::fd::FromRawFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lite_studio_host::{wait, wake, Block, Memory, Plugin, BLOCK, DONE, EVENTS, MEMORY, MOST_LATE, REST, SOCKET, WORK};
use serde_json::{json, Value};

/// An open plug-in file. It stays open until the process ends: some plug-ins
/// do not survive being closed.
pub trait File {
    fn count(&self) -> u32;
    /// The id of the plug-in at place `i`; `None`: something else is there.
    fn id(&self, i: u32) -> Option<String>;
    fn create(&self, id: &str) -> Result<Arc<dyn Inside>, String>;
}

/// A plug-in. Everything here is called on the main thread, `sound` apart.
pub trait Inside: Send + Sync {
    fn about(&self) -> Plugin;
    fn values(&self) -> Vec<(u32, f64)>;
    fn text(&self, id: u32, v: f64) -> Option<String>;
    fn state(&self) -> Option<Vec<u8>>;
    fn set_state(&self, v: &[u8]) -> bool;
    fn activate(&self, rate: f64) -> bool;
    fn deactivate(&self);
    /// Frames its sound comes late, while it is active.
    fn latency(&self) -> u32;
    /// Its audio side, made and used on the audio thread.
    fn sound(&self) -> Box<dyn Sound>;
    /// What it asked to be called for: its files, its timers.
    fn tend(&self, _: &[libc::pollfd]) {}
    /// The files it watches.
    fn watches(&self) -> Vec<libc::pollfd> {
        Vec::new()
    }
    fn destroy(&self);
}

pub trait Sound {
    fn start(&mut self) -> bool;
    fn stop(&mut self);
    /// Plays the first `n` frames of a block; `time`: frames since it started.
    fn block(&mut self, g: &mut Block, n: usize, time: i64) -> bool;
}

fn open(path: &str) -> Result<Box<dyn File>, String> {
    if path.ends_with(".vst3") { crate::vst::open(path) } else { crate::clap::open(path) }
}

/* ── what the plug-in asks of us ────────────────────────────── */

pub struct Asked {
    pub main: AtomicU64,
    pub audio: AtomicU64,
    pub callback: AtomicBool,
    pub restart: AtomicBool,
    pub changed: AtomicBool,
    pub closed: AtomicBool,
    /// Width << 32 | height wanted for the window; 0: none.
    pub size: AtomicU64,
    pub timers: Mutex<Vec<(u32, Duration, Instant)>>,
    pub fds: Mutex<Vec<(i32, u32)>>,
    /// Knobs turned in its window.
    turned: Mutex<Vec<(u32, f64)>>,
    pub next: AtomicU32,
}

pub static ASKED: Asked = Asked {
    main: AtomicU64::new(0),
    audio: AtomicU64::new(0),
    callback: AtomicBool::new(false),
    restart: AtomicBool::new(false),
    changed: AtomicBool::new(false),
    closed: AtomicBool::new(false),
    size: AtomicU64::new(0),
    timers: Mutex::new(Vec::new()),
    fds: Mutex::new(Vec::new()),
    turned: Mutex::new(Vec::new()),
    next: AtomicU32::new(1),
};

impl Asked {
    /// The plug-in moved one of its own values. Never waits.
    pub fn turn(&self, id: u32, value: f64) {
        if let Ok(mut v) = self.turned.try_lock() {
            match v.iter_mut().find(|t| t.0 == id) {
                Some(t) => t.1 = value,
                None => v.push((id, value)),
            }
        }
    }
}

pub fn me() -> u64 {
    // SAFETY: a plain call.
    unsafe { libc::pthread_self() as u64 }
}

pub fn scan(path: &str, from: u32) {
    ASKED.main.store(me(), Ordering::Relaxed);
    if let Ok(f) = open(path) {
        for i in from..f.count() {
            say(&json!({ "next": i }));
            let Some(id) = f.id(i) else { continue };
            if let Ok(p) = f.create(&id) {
                say(&serde_json::to_value(p.about()).unwrap_or_default());
                p.destroy();
            }
        }
    }
    say(&json!({ "end": true }));
    // Not through the plug-in's own farewells, where some crash.
    unsafe { libc::_exit(0) };
}

fn say(v: &Value) {
    let mut o = std::io::stdout().lock();
    let _ = writeln!(o, "{v}").and_then(|_| o.flush());
}

/* ── playing ────────────────────────────────────────────────── */

/// The buffers of all its ports: what we do not use is silent, or thrown away.
pub struct Wires {
    data: Vec<Box<[UnsafeCell<[f32; BLOCK]>]>>,
    /// The channels of each port.
    pub pointers: Vec<Vec<*mut f32>>,
}

impl Wires {
    pub fn new(channels: &[u32]) -> Wires {
        let data: Vec<Box<[UnsafeCell<[f32; BLOCK]>]>> = channels.iter().map(|c| (0..*c).map(|_| UnsafeCell::new([0.0; BLOCK])).collect()).collect();
        let pointers = data.iter().map(|p| p.iter().map(|c| c.get() as *mut f32).collect()).collect();
        Wires { data, pointers }
    }

    /// Writes a stereo sound into port `i`; one channel gets both.
    fn put(&mut self, i: usize, x: &[[f32; BLOCK]; 2], n: usize) {
        let Some(p) = self.data.get_mut(i) else { return };
        if let [one] = &mut p[..] {
            one.get_mut()[..n].iter_mut().zip(x[0].iter().zip(&x[1])).for_each(|(o, (a, b))| *o = (a + b) * 0.5);
            return;
        }
        for (c, x) in p.iter_mut().zip(x) {
            c.get_mut()[..n].copy_from_slice(&x[..n]);
        }
    }

    /// The sound of a block, and of the track it listens to.
    pub fn take(&mut self, g: &Block, n: usize) {
        self.put(0, &g.input, n);
        self.put(1, if g.keyed != 0 { &g.side } else { &[[0.0; BLOCK]; 2] }, n);
    }

    /// The first port, as stereo.
    pub fn give(&mut self, g: &mut Block, n: usize) {
        let Some(p) = self.data.first_mut().filter(|p| !p.is_empty()) else { return };
        let last = p.len() - 1;
        for (c, x) in g.output.iter_mut().enumerate() {
            x[..n].copy_from_slice(&p[c.min(last)].get_mut()[..n]);
        }
    }
}

/// The audio thread: waits for Studio's turn, plays a block, hands it back.
/// While the window is open and nothing plays, the plug-in gets silence now
/// and then, or its knobs would be stuck.
fn play(p: Arc<dyn Inside>, memory: Memory, on: Arc<Running>) {
    ASKED.audio.store(me(), Ordering::Relaxed);
    // SAFETY: failing changes nothing.
    unsafe {
        let s = libc::sched_param { sched_priority: 10, ..std::mem::zeroed() };
        libc::pthread_setschedparam(libc::pthread_self(), libc::SCHED_RR, &s);
    }
    let mut sound = p.sound();
    let mut time = 0i64;
    let turn = memory.turn();
    let mut started = false;
    // SAFETY: numbers, all of them zero.
    let mut idle: Box<Block> = unsafe { Box::new(std::mem::zeroed()) };
    idle.frames = BLOCK as u32;
    idle.tempo = 120.0;
    loop {
        if on.stop.load(Ordering::Acquire) {
            if started {
                sound.stop();
            }
            return;
        }
        if !started {
            started = sound.start();
        }
        let now = turn.load(Ordering::Acquire);
        let work = now == WORK;
        if !work {
            let open = on.open.load(Ordering::Relaxed);
            wait(turn, now, Some(Duration::from_millis(if open { 30 } else { 200 })));
            if turn.load(Ordering::Acquire) == WORK || !open {
                continue;
            }
        }
        // SAFETY: with WORK it is our turn; otherwise the page is our own.
        let g = unsafe { if work { &mut (*memory.page()).block } else { &mut *idle } };
        let n = (g.frames as usize).min(BLOCK);
        g.events = g.events.min(EVENTS as u32);
        let ok = started && n > 0 && sound.block(g, n, time);
        time += n as i64;
        if work {
            if !ok {
                g.output = g.input;
            }
            turn.store(DONE, Ordering::Release);
            wake(turn);
        }
    }
}

struct Running {
    stop: AtomicBool,
    open: AtomicBool,
}

/// The plug-in, active: its audio thread runs.
struct Active {
    p: Arc<dyn Inside>,
    on: Arc<Running>,
    thread: Option<std::thread::JoinHandle<()>>,
    rate: f64,
}

impl Active {
    fn start(&mut self) -> Result<(), String> {
        if !self.p.activate(self.rate) {
            return Err("the plug-in cannot play at this rate".into());
        }
        let memory = Memory::map(MEMORY).map_err(|e| e.to_string())?;
        self.on.stop.store(false, Ordering::Release);
        memory.late().store(self.p.latency().min(MOST_LATE), Ordering::Relaxed);
        let (p, on) = (self.p.clone(), self.on.clone());
        self.thread = Some(std::thread::spawn(move || play(p, memory, on)));
        Ok(())
    }

    fn stop(&mut self) {
        self.on.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
            self.p.deactivate();
        }
    }
}

const HEX: &[u8; 16] = b"0123456789abcdef";

pub fn hex(v: &[u8]) -> String {
    v.iter().flat_map(|b| [HEX[(b >> 4) as usize] as char, HEX[(b & 15) as usize] as char]).collect()
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    s.as_bytes().chunks(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok()).collect()
}

pub fn run() {
    ASKED.main.store(me(), Ordering::Relaxed);
    // SAFETY: the socket Studio left open for us.
    let mut line = unsafe { UnixStream::from_raw_fd(SOCKET) };
    let mut plug: Option<Active> = None;
    let mut got: Vec<u8> = Vec::new();
    let mut buf = [0u8; 65536];
    loop {
        // What the plug-in watches, and us.
        let mut fds = vec![libc::pollfd { fd: SOCKET, events: libc::POLLIN, revents: 0 }];
        fds.extend(plug.iter().flat_map(|a| a.p.watches()));
        let now = Instant::now();
        let next = ASKED.timers.lock().unwrap().iter().map(|t| t.2.saturating_duration_since(now)).min();
        let open = plug.as_ref().is_some_and(|a| a.on.open.load(Ordering::Relaxed));
        let most = next.unwrap_or(Duration::from_secs(1)).min(Duration::from_millis(if open { 30 } else { 250 }));
        // SAFETY: a list of the length we say.
        unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, most.as_millis() as i32) };
        if fds[0].revents != 0 {
            match line.read(&mut buf) {
                Ok(n) if n > 0 => got.extend_from_slice(&buf[..n]),
                // Studio is gone.
                _ => unsafe { libc::_exit(0) },
            }
            while let Some(i) = got.iter().position(|b| *b == b'\n') {
                let l: Vec<u8> = got.drain(..=i).collect();
                let v: Value = serde_json::from_slice(&l).unwrap_or_default();
                let a = answer(&mut plug, &v).unwrap_or_else(|e| json!({ "error": e }));
                let _ = line.write_all(format!("{a}\n").as_bytes());
            }
        }
        let Some(a) = &mut plug else { continue };
        a.p.tend(&fds[1..]);
        if ASKED.restart.swap(false, Ordering::AcqRel) {
            a.stop();
            if a.start().is_err() {
                // SAFETY: Studio goes on without us.
                unsafe { libc::_exit(1) };
            }
        }
        let turned = std::mem::take(&mut *ASKED.turned.lock().unwrap());
        let mut said: Vec<Value> = turned.into_iter().map(|(id, v)| json!({ "said": "param", "id": id, "value": v })).collect();
        if ASKED.changed.swap(false, Ordering::AcqRel) {
            said.push(json!({ "said": "changed" }));
        }
        if ASKED.closed.swap(false, Ordering::AcqRel) {
            a.on.open.store(false, Ordering::Relaxed);
            said.push(json!({ "said": "closed" }));
        }
        for v in said {
            let _ = line.write_all(format!("{v}\n").as_bytes());
        }
    }
}

fn answer(plug: &mut Option<Active>, v: &Value) -> Result<Value, String> {
    let what = v["do"].as_str().unwrap_or("");
    if what == "load" {
        let p = open(v["file"].as_str().unwrap_or(""))?.create(v["id"].as_str().unwrap_or(""))?;
        let about = p.about();
        let mut a = Active { p, on: Arc::new(Running { stop: AtomicBool::new(false), open: AtomicBool::new(false) }), thread: None, rate: v["rate"].as_f64().unwrap_or(48_000.0) };
        a.start()?;
        *plug = Some(a);
        return Ok(json!({ "plugin": about  }));
    }
    let p = &plug.as_ref().ok_or("nothing is loaded")?.p;
    match what {
        "nothing" => Ok(json!({})),
        "state" => Ok(json!({ "state": p.state().map(|s| hex(&s)) })),
        "set_state" => {
            let s = v["state"].as_str().and_then(unhex).ok_or("not a state")?;
            if p.set_state(&s) { Ok(json!({})) } else { Err("the plug-in does not take its state back".into()) }
        }
        "values" => Ok(json!({ "values": p.values() })),
        "text" => Ok(json!({ "text": p.text(v["id"].as_u64().unwrap_or(0) as u32, v["value"].as_f64().unwrap_or(0.0)) })),
        _ => Err(format!("cannot do {what}")),
    }
}

const _: () = assert!(REST != WORK);
