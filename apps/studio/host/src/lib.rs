//! An audio plug-in in a process of its own: a crash in it, or a library it
//! brings along, never reaches Studio. This is Studio's side ([`Guest`]) and
//! what both sides share: a page of memory with one block of sound, handed
//! over by a futex, and lines of JSON on a socket for everything else.
//!
//! Studio is one program for every distribution, with a C library of its own;
//! plug-ins are made for the system's. So the program that loads them,
//! `lite-studio-host`, is the one built against that library.

use std::io::{BufRead, BufReader, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// The most frames of one turn.
pub const BLOCK: usize = 64;
pub const EVENTS: usize = 256;

/// The latest a sound may be: the others wait for it.
pub const MOST_LATE: u32 = 16384;

/// Whose turn it is.
pub const REST: u32 = 0;
pub const WORK: u32 = 1;
pub const DONE: u32 = 2;

pub const NOTE_ON: u32 = 1;
pub const NOTE_OFF: u32 = 2;
pub const PARAM: u32 = 3;
/// Everything that sounds stops: playback jumped.
pub const RESET: u32 = 4;
/// How far a sounding note is from its key, in semitones.
pub const TUNE: u32 = 5;

/// The files the program finds open.
pub const SOCKET: i32 = 3;
pub const MEMORY: i32 = 4;

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Event {
    /// The frame of the block.
    pub time: u32,
    pub what: u32,
    /// A parameter, or the note's own number.
    pub id: u32,
    /// The key of a note.
    pub key: i32,
    /// A value, or the strength of a note.
    pub value: f64,
}

/// The memory both sides see.
#[repr(C)]
pub struct Page {
    pub turn: AtomicU32,
    /// Frames its sound comes late: it may change while it plays.
    pub late: AtomicU32,
    pub block: Block,
}

/// What one side leaves for the other; only who has the turn touches it.
#[repr(C, align(64))]
pub struct Block {
    pub frames: u32,
    pub playing: u32,
    /// Whether `side` holds another track.
    pub keyed: u32,
    /// Beats per minute, and the beat the block starts at.
    pub tempo: f64,
    pub beat: f64,
    pub events: u32,
    pub event: [Event; EVENTS],
    pub input: [[f32; BLOCK]; 2],
    pub side: [[f32; BLOCK]; 2],
    pub output: [[f32; BLOCK]; 2],
}

/// A plug-in's parameter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Param {
    pub id: u32,
    pub name: String,
    /// Where it belongs, `/` between the parts.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub module: String,
    pub min: f64,
    pub max: f64,
    pub default: f64,
    /// Whole values only.
    #[serde(default)]
    pub stepped: bool,
    #[serde(default)]
    pub automatable: bool,
    /// The names of its values, from `min` on, when they are few.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
}

/// What a file has inside: one of its plug-ins.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Plugin {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub vendor: String,
    #[serde(default)]
    pub features: Vec<String>,
    /// Channels of its first input and output; 0: it has none.
    pub ins: u32,
    pub outs: u32,
    /// It can listen to another track.
    #[serde(default)]
    pub side: bool,
    /// It plays notes.
    #[serde(default)]
    pub notes: bool,
    /// It has a window of its own.
    #[serde(default)]
    pub window: bool,
    pub params: Vec<Param>,
}

/// Sleeps while `a` is `was`, up to `t`.
pub fn wait(a: &AtomicU32, was: u32, t: Option<Duration>) {
    // The old futex call: two C longs, whatever the C library calls a time.
    let ts = t.map(|t| [t.as_secs() as libc::c_long, t.subsec_nanos() as libc::c_long]);
    let p = ts.as_ref().map_or(std::ptr::null(), |t| t.as_ptr());
    // SAFETY: a plain system call on memory that outlives it.
    unsafe { libc::syscall(libc::SYS_futex, a.as_ptr(), libc::FUTEX_WAIT, was, p) };
}

pub fn wake(a: &AtomicU32) {
    // SAFETY: as above.
    unsafe { libc::syscall(libc::SYS_futex, a.as_ptr(), libc::FUTEX_WAKE, 1) };
}

/// The shared page, mapped.
pub struct Memory(*mut Page);

// SAFETY: what it points to stays mapped until it is dropped, and the turn
// says who may touch it.
unsafe impl Send for Memory {}
unsafe impl Sync for Memory {}

impl Memory {
    pub fn map(fd: i32) -> std::io::Result<Memory> {
        // SAFETY: a fresh shared mapping of a file of at least this size.
        let p = unsafe { libc::mmap(std::ptr::null_mut(), std::mem::size_of::<Page>(), libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED | libc::MAP_POPULATE, fd, 0) };
        if p == libc::MAP_FAILED {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Memory(p as *mut Page))
    }

    pub fn page(&self) -> *mut Page {
        self.0
    }

    pub fn late(&self) -> &AtomicU32 {
        // SAFETY: mapped, and only ever used as an atomic.
        unsafe { &(*self.0).late }
    }

    pub fn turn(&self) -> &AtomicU32 {
        // SAFETY: mapped, and only ever used as an atomic.
        unsafe { &(*self.0).turn }
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        // SAFETY: mapped by us with this size.
        unsafe { libc::munmap(self.0 as *mut _, std::mem::size_of::<Page>()) };
    }
}

/* ── finding ────────────────────────────────────────────────── */

/// Where plug-ins are kept: the user's own first.
pub fn folders() -> Vec<PathBuf> {
    let mut v = Vec::new();
    for (own, name) in [("CLAP_PATH", "clap"), ("VST3_PATH", "vst3")] {
        v.extend(std::env::var_os(own).iter().flat_map(std::env::split_paths));
        v.extend(std::env::var_os("HOME").map(|h| Path::new(&h).join(format!(".{name}"))));
        v.extend(["/usr/local/lib", "/usr/lib", "/usr/lib64"].map(|d| Path::new(d).join(name)));
    }
    v
}

/// The plug-in files under `dirs`, each once. A VST3 one is a folder.
pub fn files(dirs: &[PathBuf]) -> Vec<PathBuf> {
    fn into(d: &Path, deep: u8, out: &mut Vec<PathBuf>) {
        let Ok(list) = std::fs::read_dir(d) else { return };
        for e in list.flatten() {
            let p = e.path();
            let one = match p.extension().and_then(|x| x.to_str()) {
                Some("clap") => p.is_file(),
                Some("vst3") => true,
                _ => false,
            };
            if one {
                if let Ok(p) = p.canonicalize() {
                    if !out.contains(&p) {
                        out.push(p);
                    }
                }
            } else if deep > 0 && p.is_dir() {
                into(&p, deep - 1, out);
            }
        }
    }
    let mut out = Vec::new();
    dirs.iter().for_each(|d| into(d, 3, &mut out));
    out.sort();
    out
}

/// Looks inside a file, in a process of its own: a plug-in that crashes there
/// is left out, those after it are not. `each`: the longest one may take.
pub fn scan(program: &Path, file: &Path, each: Duration) -> Vec<Plugin> {
    let mut out = Vec::new();
    let mut from = 0;
    // One start per plug-in that failed, and not for ever.
    for _ in 0..32 {
        let Ok(mut child) = Command::new(program).arg("scan").arg(file).arg(from.to_string()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else { return out };
        let (tx, rx) = channel();
        if let Some(o) = child.stdout.take() {
            std::thread::spawn(move || BufReader::new(o).lines().map_while(Result::ok).try_for_each(|l| tx.send(l)));
        }
        let mut done = false;
        while let Ok(l) = rx.recv_timeout(each) {
            let Ok(v) = serde_json::from_str::<Value>(&l) else { continue };
            if v["end"] == true {
                done = true;
                break;
            }
            // Announced before it is opened: it is the one that fails.
            if let Some(n) = v["next"].as_u64() {
                from = n + 1;
            } else if let Ok(p) = serde_json::from_value(v) {
                out.push(p);
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        if done {
            break;
        }
    }
    out
}

/* ── one that plays ─────────────────────────────────────────── */

/// What a plug-in says by itself.
#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    /// A knob of its window turned.
    Param(u32, f64),
    /// Something else changed: its state is worth saving again.
    Changed,
    /// Its window was closed.
    Closed,
}

struct Line {
    to: UnixStream,
    answers: Receiver<Value>,
}

/// A plug-in running in its own process.
pub struct Guest {
    child: Mutex<Child>,
    line: Mutex<Line>,
    said: Mutex<Receiver<Said>>,
    memory: Arc<Memory>,
    pub about: Plugin,
}

/// Starts a program from a thread that never ends: one that goes with its
/// parent goes with the thread it was started from.
fn spawn(cmd: Command) -> std::io::Result<Child> {
    type Ask = (Command, Sender<std::io::Result<Child>>);
    static TO: OnceLock<Mutex<Sender<Ask>>> = OnceLock::new();
    let to = TO.get_or_init(|| {
        let (tx, rx) = channel::<Ask>();
        std::thread::spawn(move || rx.iter().for_each(|(mut c, back)| drop(back.send(c.spawn()))));
        Mutex::new(tx)
    });
    let (tx, rx) = channel();
    let _ = to.lock().unwrap_or_else(|e| e.into_inner()).send((cmd, tx));
    rx.recv().unwrap_or_else(|_| Err(std::io::ErrorKind::Other.into()))
}

impl Guest {
    /// Starts `program` and loads plug-in `id` of `file` in it.
    pub fn start(program: &Path, file: &Path, id: &str, rate: f64) -> Result<Guest, String> {
        let io = |e: std::io::Error| format!("{}: {e}", program.display());
        // SAFETY: a new file descriptor, owned here.
        let fd = unsafe {
            let fd = libc::syscall(libc::SYS_memfd_create, c"lite-studio-host".as_ptr(), 1 as libc::c_uint) as i32;
            if fd < 0 {
                return Err(io(std::io::Error::last_os_error()));
            }
            OwnedFd::from_raw_fd(fd)
        };
        std::fs::File::from(fd.try_clone().map_err(io)?).set_len(std::mem::size_of::<Page>() as u64).map_err(io)?;
        let memory = Arc::new(Memory::map(fd.as_raw_fd()).map_err(io)?);
        let (near, far) = UnixStream::pair().map_err(io)?;
        let (a, b) = (far.as_raw_fd(), fd.as_raw_fd());
        let mut cmd = Command::new(program);
        cmd.arg("run").stdin(Stdio::null()).stdout(Stdio::null());
        // SAFETY: only system calls that may follow a fork. Both are first
        // moved out of the way of the numbers they are to have.
        unsafe {
            cmd.pre_exec(move || {
                let (a, b) = (libc::fcntl(a, libc::F_DUPFD_CLOEXEC, 10), libc::fcntl(b, libc::F_DUPFD_CLOEXEC, 10));
                if a < 0 || b < 0 || libc::dup2(a, SOCKET) < 0 || libc::dup2(b, MEMORY) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                // It goes when Studio does, however that happens (`spawn`).
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                Ok(())
            });
        }
        let child = spawn(cmd).map_err(io)?;
        drop(far);
        let (atx, answers) = channel();
        let (stx, said) = channel();
        let from = near.try_clone().map_err(io)?;
        std::thread::Builder::new()
            .name("studio-plugin".into())
            .spawn(move || {
                for l in BufReader::new(from).lines().map_while(Result::ok) {
                    let Ok(v) = serde_json::from_str::<Value>(&l) else { continue };
                    let _ = match v["said"].as_str() {
                        Some("param") => stx.send(Said::Param(v["id"].as_u64().unwrap_or(0) as u32, v["value"].as_f64().unwrap_or(0.0))).is_ok(),
                        Some("changed") => stx.send(Said::Changed).is_ok(),
                        Some("closed") => stx.send(Said::Closed).is_ok(),
                        _ => atx.send(v).is_ok(),
                    };
                }
            })
            .map_err(io)?;
        let mut g = Guest { child: Mutex::new(child), line: Mutex::new(Line { to: near, answers }), said: Mutex::new(said), memory, about: Plugin::default() };
        let v = g.ask(json!({ "do": "load", "file": file, "id": id, "rate": rate }), Duration::from_secs(20))?;
        g.about = serde_json::from_value(v["plugin"].clone()).map_err(|e| e.to_string())?;
        Ok(g)
    }

    fn ask(&self, v: Value, most: Duration) -> Result<Value, String> {
        let mut l = self.line.lock().unwrap_or_else(|e| e.into_inner());
        while l.answers.try_recv().is_ok() {}
        l.to.write_all(format!("{v}\n").as_bytes()).map_err(|e| e.to_string())?;
        let a = l.answers.recv_timeout(most).map_err(|_| "the plug-in does not answer".to_string())?;
        match a["error"].as_str() {
            Some(e) => Err(e.to_string()),
            None => Ok(a),
        }
    }

    /// Everything the plug-in keeps, as text; `None`: it keeps nothing.
    pub fn state(&self) -> Option<String> {
        self.ask(json!({ "do": "state" }), Duration::from_secs(5)).ok()?["state"].as_str().map(String::from)
    }

    pub fn set_state(&self, s: &str) -> Result<(), String> {
        self.ask(json!({ "do": "set_state", "state": s }), Duration::from_secs(10)).map(|_| ())
    }

    /// The values of all its parameters.
    pub fn values(&self) -> Vec<(u32, f64)> {
        let v = self.ask(json!({ "do": "values" }), Duration::from_secs(5)).unwrap_or_default();
        v["values"].as_array().map(|a| a.iter().filter_map(|x| Some((x[0].as_u64()? as u32, x[1].as_f64()?))).collect()).unwrap_or_default()
    }

    /// How it writes a value.
    pub fn text(&self, id: u32, value: f64) -> Option<String> {
        self.ask(json!({ "do": "text", "id": id, "value": value }), Duration::from_secs(1)).ok()?["text"].as_str().map(String::from)
    }

    /// Opens its window, or closes it.
    pub fn window(&self, open: bool, title: &str) -> Result<(), String> {
        self.ask(json!({ "do": "window", "open": open, "title": title }), Duration::from_secs(10)).map(|_| ())
    }

    pub fn said(&self) -> Vec<Said> {
        self.said.lock().unwrap_or_else(|e| e.into_inner()).try_iter().collect()
    }

    /// Frames its sound comes late.
    pub fn latency(&self) -> u32 {
        self.memory.late().load(Ordering::Relaxed)
    }

    /// Lets it take what was sent to it: a knob may change how late it is,
    /// and that is done apart from its sound.
    pub fn settle(&self, p: &mut Player) {
        let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
        if p.process(&mut l, &mut r, None, Place::default(), Duration::from_secs(1)) {
            // The first answer may come before it is done, not the second.
            for _ in 0..2 {
                let _ = self.ask(json!({ "do": "nothing" }), Duration::from_secs(5));
            }
        }
        p.send(Event { what: RESET, ..Default::default() });
    }

    pub fn is_alive(&self) -> bool {
        matches!(self.child.lock().unwrap_or_else(|e| e.into_inner()).try_wait(), Ok(None))
    }

    /// Its way to the sound: one at a time.
    pub fn player(&self) -> Player {
        Player { memory: self.memory.clone(), pending: Vec::with_capacity(EVENTS), late: false }
    }
}

impl Drop for Guest {
    fn drop(&mut self) {
        let c = self.child.get_mut().unwrap_or_else(|e| e.into_inner());
        let _ = c.kill();
        let _ = c.wait();
    }
}

/// The audio thread's side: it allocates nothing.
pub struct Player {
    memory: Arc<Memory>,
    pending: Vec<Event>,
    /// It did not answer in time: it is left alone until it does.
    late: bool,
}

/// Where a block stands in the song.
#[derive(Clone, Copy, Debug, Default)]
pub struct Place {
    pub playing: bool,
    pub tempo: f64,
    pub beat: f64,
}

impl Player {
    /// Frames its sound comes late.
    pub fn latency(&self) -> u32 {
        self.memory.late().load(Ordering::Relaxed)
    }

    /// Something for the next block.
    pub fn send(&mut self, e: Event) {
        if e.what == PARAM {
            // Only the last value counts.
            if let Some(p) = self.pending.iter_mut().find(|p| p.what == PARAM && p.id == e.id && p.time == e.time) {
                p.value = e.value;
                return;
            }
        }
        if self.pending.len() < EVENTS {
            self.pending.push(e);
        }
    }

    /// One block, in place. `false`: the plug-in is gone or too slow, and the
    /// sound is as it was.
    pub fn process(&mut self, l: &mut [f32], r: &mut [f32], side: Option<(&[f32], &[f32])>, at: Place, patience: Duration) -> bool {
        let n = l.len().min(BLOCK);
        let turn = self.memory.turn();
        if self.late && turn.load(Ordering::Acquire) == WORK {
            return false;
        }
        self.late = false;
        // SAFETY: it is our turn: the other side waits for WORK, and looks only
        // at the turn until then.
        let page = unsafe { &mut (*self.memory.page()).block };
        page.frames = n as u32;
        page.playing = at.playing as u32;
        (page.tempo, page.beat) = (at.tempo, at.beat);
        page.input[0][..n].copy_from_slice(&l[..n]);
        page.input[1][..n].copy_from_slice(&r[..n]);
        page.keyed = side.is_some() as u32;
        if let Some((a, b)) = side {
            page.side[0][..n].copy_from_slice(&a[..n]);
            page.side[1][..n].copy_from_slice(&b[..n]);
        }
        // In order of time, as plug-ins expect them.
        // By hand: they are nearly sorted, those of one moment stay as they
        // were sent, and nothing is allocated.
        for i in 1..self.pending.len() {
            let mut j = i;
            while j > 0 && self.pending[j - 1].time > self.pending[j].time {
                self.pending.swap(j - 1, j);
                j -= 1;
            }
        }
        page.event[..self.pending.len()].copy_from_slice(&self.pending);
        page.events = self.pending.len() as u32;
        self.pending.clear();
        turn.store(WORK, Ordering::Release);
        wake(turn);
        let from = Instant::now();
        while turn.load(Ordering::Acquire) == WORK {
            let Some(left) = patience.checked_sub(from.elapsed()) else {
                self.late = true;
                return false;
            };
            wait(turn, WORK, Some(left));
        }
        // SAFETY: the other side is done.
        let page = unsafe { &(*self.memory.page()).block };
        l[..n].copy_from_slice(&page.output[0][..n]);
        r[..n].copy_from_slice(&page.output[1][..n]);
        true
    }
}
