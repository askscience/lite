//! Writing songs: a purpose of its own beside the chat and its summaries, with
//! its own saved profiles ([`Music`] in `ai.json`). Nothing is chosen until
//! the user chooses.
//!
//! | Kind | Who writes the song |
//! |---|---|
//! | [`Kind::Local`] | a YuE2 engine on this computer, started for the song ([`yue2`]) |
//! | [`Kind::Server`] | a YuE2 server of the user's own |
//! | [`Kind::ElevenLabs`], [`Kind::Google`], [`Kind::Stability`], [`Kind::Mureka`], [`Kind::MiniMax`] | a service, through its public documented API |
//! | [`Kind::Custom`] | any other, described by a JSON file ([`custom`]) |
//!
//! All of them stand behind one trait, [`Service`]: submit, progress, fetch,
//! cancel, and a test that costs nothing. [`write`] drives any of them from
//! the request to the sound and can take up a job again after a restart.
//!
//! Every call blocks: use a thread or, for a job that must outlive its
//! window, a process. The API key goes in a header, never into an error, a
//! ticket or a log.

pub mod custom;
mod services;
pub mod yue2;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::http::{self, Call, Response};

/* ── the setup ──────────────────────────────────────────────── */

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Local,
    Server,
    ElevenLabs,
    Google,
    Stability,
    Mureka,
    MiniMax,
    Custom,
}

/// In the order Settings offers them.
pub const KINDS: [Kind; 8] = [Kind::Local, Kind::Server, Kind::ElevenLabs, Kind::Google, Kind::Stability, Kind::Mureka, Kind::MiniMax, Kind::Custom];

/// A saved way of writing songs.
#[derive(Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MusicProfile {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    /// A server's address; for a service, empty (its own).
    pub url: String,
    pub api_key: String,
    /// Empty: the first of [`models`].
    pub model: String,
    /// [`Kind::Local`]: the engine's program. [`Kind::Custom`]: the file that
    /// describes the service.
    pub path: String,
    /// [`Kind::Local`]: the folder with the models.
    pub models: String,
}

impl std::fmt::Debug for MusicProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MusicProfile")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("kind", &self.kind)
            .field("url", &self.url)
            .field("api_key", &crate::config::redact(&self.api_key))
            .field("model", &self.model)
            .field("path", &self.path)
            .field("models", &self.models)
            .finish()
    }
}

/// The music part of `ai.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Music {
    /// The profile in use; empty: none.
    pub active: String,
    pub profiles: Vec<MusicProfile>,
}

impl Music {
    /// The profile in use.
    pub fn current(&self) -> Option<&MusicProfile> {
        self.profiles.iter().find(|p| p.id == self.active)
    }

    pub fn get(&self, id: &str) -> Option<&MusicProfile> {
        self.profiles.iter().find(|p| p.id == id)
    }

    /// Uses `kind`: its profile if there is one already, else a new empty
    /// one. Returns its id.
    pub fn choose(&mut self, kind: Kind) -> String {
        if self.current().is_some_and(|p| p.kind == kind) {
            return self.active.clone();
        }
        let id = match self.profiles.iter().find(|p| p.kind == kind) {
            Some(p) => p.id.clone(),
            None => {
                let p = MusicProfile { id: crate::profiles::new_id(), name: kind.name().to_string(), kind, ..Default::default() };
                let id = p.id.clone();
                self.profiles.push(p);
                id
            }
        };
        self.active = id.clone();
        id
    }

    /// Keeps a copy of the profile in use under another name and uses that.
    pub fn save_as(&mut self, name: &str) -> Option<String> {
        let name = crate::profiles::clean_name(name);
        let mut p = self.current()?.clone();
        if name.is_empty() || p.name == name {
            return Some(p.id);
        }
        p.name = name;
        if let Some(old) = self.profiles.iter_mut().find(|o| o.name == p.name) {
            p.id = old.id.clone();
            *old = p.clone();
        } else {
            p.id = crate::profiles::new_id();
            self.profiles.push(p.clone());
        }
        self.active = p.id.clone();
        Some(p.id)
    }

    /// Forgets a profile; when it was in use, nobody writes songs.
    pub fn delete(&mut self, id: &str) {
        self.profiles.retain(|p| p.id != id);
        if self.active == id {
            self.active.clear();
        }
    }

    pub fn current_mut(&mut self) -> Option<&mut MusicProfile> {
        let id = self.active.clone();
        self.profiles.iter_mut().find(|p| p.id == id)
    }
}

/* ── what is known of each ──────────────────────────────────── */

/// What a price is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Per {
    Song,
    Minute,
}

/// What a service says of itself in its documentation, read on [`READ_ON`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Facts {
    /// Where a key is made.
    pub key_url: &'static str,
    pub docs_url: &'static str,
    /// Prices, and what may be done with the songs.
    pub price_url: &'static str,
    pub terms_url: &'static str,
    /// Something a user must know before choosing it: a message key.
    pub note: &'static str,
}

/// When the facts and prices here were read.
pub const READ_ON: &str = "2026-12-22";

impl Kind {
    /// Its own name, never translated (empty for the ones that have none).
    pub fn name(self) -> &'static str {
        match self {
            Kind::Local => "YuE2",
            Kind::Server => "YuE2 server",
            Kind::ElevenLabs => "ElevenLabs Music",
            Kind::Google => "Google Lyria",
            Kind::Stability => "Stable Audio",
            Kind::Mureka => "Mureka",
            Kind::MiniMax => "MiniMax Music",
            Kind::Custom => "",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Kind::Local => "local",
            Kind::Server => "server",
            Kind::ElevenLabs => "elevenlabs",
            Kind::Google => "google",
            Kind::Stability => "stability",
            Kind::Mureka => "mureka",
            Kind::MiniMax => "minimax",
            Kind::Custom => "custom",
        }
    }

    pub fn by_id(id: &str) -> Option<Kind> {
        KINDS.into_iter().find(|k| k.id() == id)
    }

    /// A service on the internet that asks to be paid.
    pub fn is_service(self) -> bool {
        !matches!(self, Kind::Local | Kind::Server | Kind::Custom)
    }

    pub fn facts(self) -> Facts {
        match self {
            Kind::ElevenLabs => Facts {
                key_url: "https://elevenlabs.io/app/settings/api-keys",
                docs_url: "https://elevenlabs.io/docs/api-reference/music/compose",
                price_url: "https://elevenlabs.io/pricing/api",
                terms_url: "https://elevenlabs.io/music-terms",
                note: "lite.music.note.elevenlabs",
            },
            Kind::Google => Facts {
                key_url: "https://aistudio.google.com/apikey",
                docs_url: "https://ai.google.dev/gemini-api/docs/music-generation",
                price_url: "https://ai.google.dev/gemini-api/docs/pricing",
                terms_url: "https://ai.google.dev/gemini-api/terms",
                note: "lite.music.note.google",
            },
            Kind::Stability => Facts {
                key_url: "https://platform.stability.ai/dashboard/api-keys",
                docs_url: "https://docs.stability.ai/api-reference/stable-audio/text-to-audio",
                price_url: "https://docs.stability.ai/pricing",
                terms_url: "https://stability.ai/terms-of-service",
                note: "lite.music.note.stability",
            },
            Kind::Mureka => Facts {
                key_url: "https://platform.mureka.ai",
                docs_url: "https://platform.mureka.ai/docs/",
                price_url: "https://platform.mureka.ai/pricing",
                terms_url: "https://platform.mureka.ai/docs/en/faq.html",
                note: "lite.music.note.mureka",
            },
            Kind::MiniMax => Facts {
                key_url: "https://platform.minimax.io",
                docs_url: "https://platform.minimax.io/docs/api-reference/music-generation",
                price_url: "https://platform.minimax.io/docs/guides/pricing-paygo",
                terms_url: "https://platform.minimax.io",
                note: "lite.music.note.minimax",
            },
            Kind::Local | Kind::Server => Facts { docs_url: "https://github.com/scragnog/HOT-Step-CPP", ..Facts::default() },
            Kind::Custom => Facts::default(),
        }
    }
}

/// The models to choose from, the first the one used unless another is asked
/// for. Empty: there is nothing to choose.
pub fn models(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::Local | Kind::Server => &["Q4_K_M-imat", "q8_0"],
        Kind::ElevenLabs => &["music_v2_5", "music_v2"],
        Kind::Google => &["lyria-4", "lyria-3.5", "lyria-3-clip-preview"],
        Kind::Stability => &["stable-audio-3"],
        Kind::Mureka => &["mureka-9.6", "mureka-9.5", "mureka-9", "mureka-8", "mureka-7.6", "mureka-o2", "auto"],
        Kind::MiniMax => &["music-3.0", "music-2.6"],
        Kind::Custom => &[],
    }
}

impl MusicProfile {
    /// The model asked for, or the first one.
    pub fn model(&self) -> &str {
        match self.model.trim() {
            "" => models(self.kind).first().copied().unwrap_or(""),
            m => m,
        }
    }

    /// What to call who writes the songs: the service's own name.
    pub fn who(&self) -> String {
        match self.kind {
            Kind::Custom => custom::Descriptor::load(&self.path).map(|d| d.name).unwrap_or_else(|_| self.name.clone()),
            k => k.name().to_string(),
        }
    }

    /// The price in US dollars and what for, where the service publishes one.
    pub fn price(&self) -> Option<(f64, Per)> {
        Some(match (self.kind, self.model()) {
            (Kind::ElevenLabs, _) => (0.15, Per::Minute),
            (Kind::Google, "lyria-4") => (0.10, Per::Song),
            (Kind::Google, "lyria-3.5") => (0.08, Per::Song),
            (Kind::Stability, _) => (0.08, Per::Song),
            (Kind::MiniMax, _) => (0.15, Per::Song),
            _ => return None,
        })
    }

    /// About what `seconds` of music cost, US dollars.
    pub fn cost(&self, seconds: u32) -> Option<f64> {
        self.price().map(|(usd, per)| if per == Per::Minute { usd * seconds as f64 / 60.0 } else { usd })
    }

    /// Whether a song may cost money: then it is asked first.
    pub fn is_paid(&self) -> bool {
        match self.kind {
            Kind::Local | Kind::Server => false,
            Kind::Custom => custom::Descriptor::load(&self.path).is_ok_and(|d| !d.free),
            _ => true,
        }
    }

    /// What is still missing before a song can be asked for: a message key.
    pub fn missing(&self) -> Option<&'static str> {
        let key = self.api_key.trim().is_empty();
        match self.kind {
            Kind::Local => {
                let here = yue2::Here::of(self);
                if here.engine.is_none() {
                    Some("lite.music.need.engine")
                } else if !here.missing.is_empty() {
                    Some("lite.music.need.models")
                } else {
                    None
                }
            }
            Kind::Server => (crate::url::Url::parse(&self.url).is_none()).then_some("lite.music.need.address"),
            Kind::Custom => match custom::Descriptor::load(&self.path) {
                Err(_) => Some("lite.music.need.file"),
                Ok(d) => (d.needs_key() && key).then_some("lite.music.need.key"),
            },
            _ => key.then_some("lite.music.need.key"),
        }
    }

    /// What it can do.
    pub fn caps(&self) -> Caps {
        match self.kind {
            Kind::Local | Kind::Server => Caps { lyrics: true, instrumental: true, seconds: (30, 300), length: true, seed: true, cancel: true, formats: &["wav"] },
            Kind::ElevenLabs => Caps { lyrics: true, instrumental: true, seconds: (3, 600), length: true, seed: false, cancel: false, formats: &["mp3"] },
            Kind::Google => match self.model() {
                "lyria-4" => Caps { lyrics: true, instrumental: true, seconds: (45, 300), length: true, seed: false, cancel: false, formats: &["wav", "mp3"] },
                "lyria-3.5" => Caps { lyrics: true, instrumental: true, seconds: (30, 180), length: true, seed: false, cancel: false, formats: &["wav", "mp3"] },
                _ => Caps { lyrics: true, instrumental: true, seconds: (30, 30), length: false, seed: false, cancel: false, formats: &["mp3"] },
            },
            Kind::Stability => Caps { lyrics: false, instrumental: true, seconds: (1, 380), length: true, seed: true, cancel: false, formats: &["wav", "mp3"] },
            Kind::Mureka => {
                let timed = matches!(self.model(), "mureka-9.6" | "mureka-9.5");
                Caps { lyrics: true, instrumental: self.model() != "mureka-o2", seconds: (120, 300), length: timed, seed: false, cancel: false, formats: &["wav", "flac", "mp3"] }
            }
            Kind::MiniMax => Caps { lyrics: true, instrumental: true, seconds: (30, 300), length: false, seed: false, cancel: false, formats: &["wav", "mp3"] },
            Kind::Custom => custom::Descriptor::load(&self.path).map(|d| d.caps()).unwrap_or_default(),
        }
    }
}

/// What a way of writing songs can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caps {
    /// It sings words it is given.
    pub lyrics: bool,
    /// It can be told not to sing.
    pub instrumental: bool,
    /// The shortest and longest song, seconds.
    pub seconds: (u32, u32),
    /// It takes a length (else it chooses one).
    pub length: bool,
    pub seed: bool,
    /// A song under way can be stopped there, not only here.
    pub cancel: bool,
    pub formats: &'static [&'static str],
}

impl Default for Caps {
    fn default() -> Caps {
        Caps { lyrics: false, instrumental: false, seconds: (1, 600), length: false, seed: false, cancel: false, formats: &[] }
    }
}

/* ── a song ─────────────────────────────────────────────────── */

/// What to write.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Request {
    pub title: String,
    pub style: String,
    /// Sections marked `[Verse]`, `[Chorus]`...
    pub lyrics: String,
    pub instrumental: bool,
    pub seconds: u32,
    pub seed: Option<u32>,
}

impl Request {
    /// The request as this way of writing can take it.
    pub fn fitted(&self, c: &Caps) -> Request {
        let mut r = self.clone();
        r.style = r.style.trim().to_string();
        r.lyrics = if c.lyrics && !r.instrumental { r.lyrics.trim().to_string() } else { String::new() };
        r.instrumental &= c.instrumental;
        r.seconds = r.seconds.clamp(c.seconds.0, c.seconds.1.max(c.seconds.0));
        r.seed = r.seed.filter(|_| c.seed);
        r
    }
}

/// A song under way at the service, to ask about it again: also after a
/// restart. Holds no key.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Ticket {
    pub id: String,
    /// Which of a service's queues it is in, where there are several.
    #[serde(default)]
    pub queue: String,
}

#[derive(Clone, Default)]
pub struct Audio {
    pub bytes: Vec<u8>,
    /// `wav`, `mp3`, `flac`, `ogg`: from its first bytes.
    pub ext: &'static str,
    /// The words sung, when the service wrote or returned them.
    pub lyrics: String,
}

impl std::fmt::Debug for Audio {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Audio({} bytes, {})", self.bytes.len(), self.ext)
    }
}

impl Audio {
    /// `Err` when the bytes are no sound file.
    pub fn new(bytes: Vec<u8>, lyrics: String) -> Result<Audio, Fail> {
        let ext = match &bytes {
            b if b.len() > 44 && b.starts_with(b"RIFF") && &b[8..12] == b"WAVE" => "wav",
            b if b.starts_with(b"fLaC") => "flac",
            b if b.starts_with(b"OggS") => "ogg",
            b if b.starts_with(b"ID3") || b.len() > 2 && b[0] == 0xff && b[1] & 0xe0 == 0xe0 => "mp3",
            b if b.len() > 12 && &b[4..8] == b"ftyp" => "m4a",
            _ => return Err(Fail::Other("the answer is not a sound file".into())),
        };
        Ok(Audio { bytes, ext, lyrics })
    }
}

/// Why there is no song. The texts never hold a key.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "why", content = "text", rename_all = "lowercase")]
pub enum Fail {
    /// The key is missing, wrong or may not do this.
    Key,
    /// No money or credits left.
    Credit,
    /// Too many requests: later.
    Busy,
    /// It will not write this (the service's words).
    Refused(String),
    Unreachable(String),
    Other(String),
    Cancelled,
}

impl Fail {
    /// The message key that says it, and the service's words for `{reason}`.
    pub fn message(&self) -> (&'static str, &str) {
        match self {
            Fail::Key => ("lite.music.fail.key", ""),
            Fail::Credit => ("lite.music.fail.credit", ""),
            Fail::Busy => ("lite.music.fail.busy", ""),
            Fail::Refused(s) => ("lite.music.fail.refused", s),
            Fail::Unreachable(s) => ("lite.music.fail.unreachable", s),
            Fail::Other(s) => ("lite.music.fail.other", s),
            Fail::Cancelled => ("common.cancelled", ""),
        }
    }
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Fail::Key => write!(f, "the key was not accepted"),
            Fail::Credit => write!(f, "no credit left"),
            Fail::Busy => write!(f, "too many requests, try again later"),
            Fail::Refused(s) | Fail::Unreachable(s) | Fail::Other(s) => write!(f, "{s}"),
            Fail::Cancelled => write!(f, "cancelled"),
        }
    }
}

pub enum Submitted {
    /// Under way: ask [`Service::progress`].
    Waiting(Ticket),
    /// The answer to the request was the song itself.
    Done(Audio),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Progress {
    Queued,
    /// How far, 0..1, where the service says.
    Running(Option<f32>),
    Ready,
}

/// What a test found: the account's credit in the service's own words.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tested {
    pub credit: Option<String>,
}

/// One way of writing songs.
pub trait Service: Send {
    /// Whether it answers and takes the key, with a request that costs
    /// nothing.
    fn test(&mut self) -> Result<Tested, Fail>;
    fn submit(&mut self, r: &Request) -> Result<Submitted, Fail>;
    fn progress(&mut self, t: &Ticket) -> Result<Progress, Fail>;
    fn fetch(&mut self, t: &Ticket) -> Result<Audio, Fail>;
    fn cancel(&mut self, t: &Ticket) -> Result<(), Fail>;
    /// How often to ask for progress.
    fn pace(&self) -> Duration {
        Duration::from_secs(5)
    }
}

/// The service of a profile.
pub fn open(p: &MusicProfile) -> Result<Box<dyn Service>, Fail> {
    if let Some(m) = p.missing() {
        return Err(if m == "lite.music.need.key" { Fail::Key } else { Fail::Other(m.trim_start_matches("lite.music.").replace("need.", "missing: ")) });
    }
    Ok(match p.kind {
        Kind::Local => Box::new(yue2::Local::new(p)?),
        Kind::Server => Box::new(yue2::Yue2::new(p)),
        Kind::ElevenLabs => Box::new(services::ElevenLabs::new(p)),
        Kind::Google => Box::new(services::Google::new(p)),
        Kind::Stability => Box::new(services::Stability::new(p)),
        Kind::Mureka => Box::new(services::Mureka::new(p)),
        Kind::MiniMax => Box::new(services::MiniMax::new(p)),
        Kind::Custom => Box::new(custom::Custom::new(p)?),
    })
}

/// What happens to a song on its way.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// The service took it: keep the ticket.
    Taken(Ticket),
    At(Progress),
}

/// A song takes this long at the most.
const PATIENCE: Duration = Duration::from_secs(3 * 3600);
/// The network may be away this long while a song is under way.
const OFFLINE: Duration = Duration::from_secs(600);

/// Writes a song from the request to its sound, telling `step` on the way.
/// `ticket`: one already under way (nothing is submitted, nothing is paid
/// again). `stop`: give up; the service is told where it can be.
pub fn write(s: &mut dyn Service, r: &Request, ticket: Option<Ticket>, stop: &AtomicBool, step: &mut dyn FnMut(Step)) -> Result<Audio, Fail> {
    let ticket = match ticket {
        Some(t) => t,
        None => match s.submit(r)? {
            Submitted::Done(a) => return Ok(a),
            Submitted::Waiting(t) => {
                step(Step::Taken(t.clone()));
                t
            }
        },
    };
    let began = Instant::now();
    let mut away: Option<Instant> = None;
    loop {
        if stop.load(Ordering::Relaxed) {
            let _ = s.cancel(&ticket);
            return Err(Fail::Cancelled);
        }
        match s.progress(&ticket) {
            Ok(Progress::Ready) => break,
            Ok(p) => {
                away = None;
                step(Step::At(p));
            }
            // A song under way is not lost because the network was.
            Err(Fail::Unreachable(e)) if away.get_or_insert_with(Instant::now).elapsed() < OFFLINE => {
                let _ = e;
            }
            Err(Fail::Busy) => {}
            Err(e) => return Err(e),
        }
        if began.elapsed() > PATIENCE {
            return Err(Fail::Other("it took too long".into()));
        }
        let wake = Instant::now() + s.pace();
        while Instant::now() < wake && !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(50).min(s.pace()));
        }
    }
    let mut last = Fail::Cancelled;
    for i in 0..5 {
        match s.fetch(&ticket) {
            Err(Fail::Unreachable(e)) => last = Fail::Unreachable(e),
            r => return r,
        }
        std::thread::sleep(s.pace().mul_f64(1.0 + i as f64));
    }
    Err(last)
}

/* ── shared by the services ─────────────────────────────────── */

/// The largest sound file taken: five minutes of 48 kHz stereo, twice over
/// as base64.
const MAX_AUDIO: usize = 160 << 20;
/// A request that only asks.
const SHORT: Duration = Duration::from_secs(30);
/// A request answered with the song itself.
const LONG: Duration = Duration::from_secs(1200);

/// Sends `c`, sorting out what went wrong. `key`: cut from any text that
/// comes back.
fn send(c: &Call, key: &str) -> Result<Response, Fail> {
    let r = http::call(c).map_err(|e| Fail::Unreachable(clean(&e, key)))?;
    if r.ok() {
        return Ok(r);
    }
    let text = said(&r, key);
    Err(match r.status {
        401 => Fail::Key,
        402 => Fail::Credit,
        403 if text.to_lowercase().contains("key") || text.to_lowercase().contains("permission") => Fail::Key,
        429 => Fail::Busy,
        400 | 403 | 422 => Fail::Refused(text),
        500..=599 => Fail::Unreachable(text),
        _ => Fail::Other(text),
    })
}

/// A service's own words about an error, short and without the key.
fn said(r: &Response, key: &str) -> String {
    fn find(v: &Value) -> Option<String> {
        match v {
            Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
            Value::Object(m) => ["message", "msg", "detail", "error", "errors", "status_msg", "failed_reason", "reason"].iter().find_map(|k| m.get(*k).and_then(find)),
            Value::Array(a) => a.iter().find_map(find),
            _ => None,
        }
    }
    let text = r.json().ok().as_ref().and_then(find).unwrap_or_default();
    let text = clean(&text, key);
    if text.is_empty() {
        format!("HTTP {}", r.status)
    } else {
        format!("{text} (HTTP {})", r.status)
    }
}

fn clean(text: &str, key: &str) -> String {
    let key = key.trim();
    let t = if key.len() >= 4 { text.replace(key, "***") } else { text.to_string() };
    t.chars().map(|c| if c.is_control() { ' ' } else { c }).take(300).collect::<String>().trim().to_string()
}

/// Downloads a finished song: without the key, which is not for whoever
/// stores the files.
fn download(url: &str, base: &str) -> Result<Vec<u8>, Fail> {
    // A service on the internet hands out https addresses, nothing on this
    // machine or in the house.
    if !url.starts_with("https://") && !base.starts_with("http://") {
        return Err(Fail::Other("the song's address is not https".into()));
    }
    Ok(send(&Call { timeout: LONG, max: MAX_AUDIO, ..Call::new("GET", url).header("Accept", "*/*") }, "")?.body)
}

/// Standard base64, blanks ignored.
fn base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0);
    for b in s.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' => continue,
            _ => return None,
        };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

fn hex(s: &str) -> Option<Vec<u8>> {
    let b = s.trim().as_bytes();
    let n = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    (b.len() % 2 == 0).then(|| b.chunks(2).map(|p| Some(n(p[0])? << 4 | n(p[1])?)).collect::<Option<Vec<u8>>>()).flatten()
}

/// The words of a request as `[Section]` blocks: name and lines.
fn sections(lyrics: &str) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for line in lyrics.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            out.push((name.trim().to_string(), Vec::new()));
        } else {
            if out.is_empty() {
                out.push(("Verse".into(), Vec::new()));
            }
            out.last_mut().expect("one was just made").1.push(line.to_string());
        }
    }
    out
}

#[cfg(test)]
mod tests;
