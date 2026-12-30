//! Listening and speaking, whatever the engines: the [`Voice`] a daemon or
//! a command keeps. It chooses engines with [`crate::plan`], records with
//! `lite_audio::capture`, finds the end of speech with [`crate::vad`],
//! plays with `lite_audio::sink`, and reports through [`Event`]s.
//!
//! Nothing is loaded until it is needed: the Vosk model on the first
//! listen (while the microphone already records, so nothing said is lost),
//! eSpeak NG on the first sentence, Piper's helper with its voice on the
//! first sentence Piper speaks. The model and the helper leave memory after
//! an idle time ([`Voice::unload_idle`], by tier: a minute on the netbook).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lite_audio::capture::{self, SourceSpec};
use lite_audio::sink::{self, Spec};
use lite_hw::Tier;

use crate::config::Config;
use crate::lang::{self, Lang, VoskModel};
use crate::offline::{Espeak, Model, Recognizer};
use crate::piper::{self, PiperVoice};
use crate::plan::{self, Facts, Stt, Tts};
use crate::qwen;
use crate::remote::{self, Endpoint};
use crate::whisper::{self, Partials};
use crate::vad::{self, Endpointer, Event as Vad, Preroll};
use crate::wave::Scope;
use crate::{models, text, wake};

/// Speech is recognized at this rate.
pub const RATE: u32 = 16_000;
/// Frames of 30 ms.
const FRAME: usize = 480;
/// Levels for the dots at most this often.
const LEVEL_EVERY: Duration = Duration::from_millis(66);
/// Partial words at most this often.
const PARTIAL_EVERY: Duration = Duration::from_millis(300);
/// Vosk gets the sound in chunks of 250 ms: each call costs a decoder step
/// and an i-vector update, so 30 ms calls would cost several times more.
const VOSK_CHUNK: usize = 4000;

/// A word and when it is said, seconds from the start of the sound.
pub type Word = (String, f64, f64);

/// What a running job reports.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// `loading` (a model), `downloading`, `listening`, `processing`, `speaking`.
    State(&'static str),
    /// A model download: percent.
    Download(u8),
    /// 0..1, for the dots.
    Level(f32),
    /// The shape of the sound ([`crate::wave`]).
    Wave(Vec<i8>),
    /// The wake words were heard.
    Woke,
    /// Words heard so far.
    Partial(String),
}

/// Why a job ended without its result.
#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    /// No engine can listen in this language (or speak).
    NoEngine(String),
    /// The microphone could not be opened.
    Microphone(String),
    /// A model could not be downloaded or loaded.
    Model(String),
    /// The remote engine failed (and nothing local could take over).
    Remote(String),
    /// Playback failed.
    Audio(String),
    Cancelled,
}

impl Error {
    /// A word for messages: `no-engine`, `microphone`, `model`, `remote`, `audio`, `cancelled`.
    pub fn code(&self) -> &'static str {
        match self {
            Error::NoEngine(_) => "no-engine",
            Error::Microphone(_) => "microphone",
            Error::Model(_) => "model",
            Error::Remote(_) => "remote",
            Error::Audio(_) => "audio",
            Error::Cancelled => "cancelled",
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NoEngine(s) | Error::Microphone(s) | Error::Model(s) | Error::Remote(s) | Error::Audio(s) => write!(f, "{s}"),
            Error::Cancelled => write!(f, "cancelled"),
        }
    }
}

struct Loaded {
    name: &'static str,
    model: Arc<Model>,
    used: Instant,
}

/// Piper's helper running with one voice.
struct PiperLoaded {
    key: &'static str,
    process: piper::Process,
    cfg: piper::VoiceConfig,
    used: Instant,
}

/// The voice of one process: settings, machine, the model kept loaded.
pub struct Voice {
    pub cfg: Config,
    pub tier: Tier,
    model: Mutex<Option<Loaded>>,
    piper: Mutex<Option<PiperLoaded>>,
    qwen: Mutex<Option<qwen::Server>>,
    /// Shared with the thread that recognizes while one speaks.
    whisper: Arc<Mutex<Option<whisper::Process>>>,
    stt_ep: Option<Endpoint>,
    tts_ep: Option<Endpoint>,
}

/// Seconds the Vosk model stays loaded unused, by tier.
pub fn unload_after(tier: Tier) -> Duration {
    Duration::from_secs(match tier {
        Tier::Minimal => 60,
        Tier::Mid => 300,
        Tier::Strong | Tier::Gpu => 600,
    })
}

impl Voice {
    /// The settings on disk and this machine's tier.
    pub fn new() -> Voice {
        Voice::with(Config::load(), lite_hw::machine().tier)
    }

    pub fn with(cfg: Config, tier: Tier) -> Voice {
        let (stt_ep, tts_ep) = remote::endpoints(&cfg);
        Voice { cfg, tier, model: Mutex::new(None), piper: Mutex::new(None), qwen: Mutex::new(None), whisper: Default::default(), stt_ep, tts_ep }
    }

    /// Reads the settings again (the model stays loaded).
    pub fn reload(&mut self) {
        self.cfg = Config::load();
        let (s, t) = remote::endpoints(&self.cfg);
        self.stt_ep = s;
        self.tts_ep = t;
    }

    pub fn lang(&self) -> Option<&'static Lang> {
        lang::find(&self.cfg.language())
    }

    pub fn facts(&self, lang: Option<&Lang>) -> Facts {
        Facts {
            tier: self.tier,
            remote_stt: self.stt_ep.is_some(),
            remote_tts: self.tts_ep.is_some(),
            large_installed: lang.and_then(|l| l.large).is_some_and(|m| models::installed(&m)),
            offline: crate::offline::BUILT,
            piper: self.piper_voice(lang),
            // The disk is looked at only when it is asked for.
            whisper: lang.and_then(|l| whisper::pick(&self.cfg.whisper_model, l.code, self.tier)).map(|m| m.id),
            qwen: lang.filter(|_| self.cfg.tts == "qwen").and_then(|l| qwen::ready(&self.cfg.qwen_model, l.code)),
        }
    }

    /// The Piper voice that would speak `lang`: downloaded, its helper there.
    pub fn piper_voice(&self, lang: Option<&Lang>) -> Option<&'static PiperVoice> {
        let v = piper::pick(&self.cfg.piper_voice, lang?.code, self.tier)?;
        piper::speaking_helper().map(|_| v)
    }

    /// Listening engines for the current language, best first.
    pub fn stt_plan(&self) -> Vec<Stt> {
        match self.lang() {
            Some(l) => plan::stt(&self.cfg, l, &self.facts(Some(l))),
            None => self.stt_ep.as_ref().map(|_| vec![Stt::Remote]).unwrap_or_default(),
        }
    }

    pub fn tts_plan(&self) -> Vec<Tts> {
        plan::tts(&self.cfg, &self.facts(self.lang()))
    }

    fn unload_secs(&self) -> Duration {
        if self.cfg.unload_seconds > 0 {
            Duration::from_secs(self.cfg.unload_seconds as u64)
        } else {
            unload_after(self.tier)
        }
    }

    /// Frees the model and stops the helpers of Piper and Whisper and Qwen3-TTS when unused long enough.
    /// True when something was freed.
    pub fn unload_idle(&self) -> bool {
        let after = self.unload_secs();
        let mut freed = false;
        let mut g = self.model.lock().unwrap_or_else(|e| e.into_inner());
        if g.as_ref().is_some_and(|l| l.used.elapsed() >= after) {
            *g = None;
            freed = true;
        }
        drop(g);
        // try_lock: a sentence being synthesized keeps it busy, hence in use.
        if let Ok(mut p) = self.piper.try_lock() {
            if p.as_ref().is_some_and(|l| l.used.elapsed() >= after) {
                *p = None;
                freed = true;
            }
        }
        if let Ok(mut q) = self.qwen.try_lock() {
            if q.as_ref().is_some_and(|s| s.used.elapsed() >= qwen::IDLE) {
                *q = None;
                freed = true;
            }
        }
        if let Ok(mut w) = self.whisper.try_lock() {
            if w.as_ref().is_some_and(|p| p.used.elapsed() >= after) {
                *w = None;
                freed = true;
            }
        }
        freed
    }

    /// When the loaded model, a helper or Qwen3-TTS should be freed (None: nothing loaded).
    pub fn unload_in(&self) -> Option<Duration> {
        let after = self.unload_secs();
        let m = self.model.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|l| after.saturating_sub(l.used.elapsed()));
        let p = match self.piper.try_lock() {
            Ok(g) => g.as_ref().map(|l| after.saturating_sub(l.used.elapsed())),
            Err(_) => Some(after),
        };
        let q = match self.qwen.try_lock() {
            Ok(g) => g.as_ref().map(|s| qwen::IDLE.saturating_sub(s.used.elapsed())),
            Err(_) => Some(qwen::IDLE),
        };
        let w = match self.whisper.try_lock() {
            Ok(g) => g.as_ref().map(|p| after.saturating_sub(p.used.elapsed())),
            Err(_) => Some(after),
        };
        [m, p, q, w].into_iter().flatten().min()
    }

    /// The size of Qwen3-TTS that is loaded now.
    pub fn qwen_loaded(&self) -> Option<&'static str> {
        match self.qwen.try_lock() {
            Ok(g) => g.as_ref().map(|s| s.model),
            // Busy speaking or starting.
            Err(_) => Some(""),
        }
    }

    /// The model of Faster Whisper that is loaded now.
    pub fn whisper_loaded(&self) -> Option<&'static str> {
        match self.whisper.try_lock() {
            Ok(g) => g.as_ref().map(|p| p.model),
            // Busy listening or starting.
            Err(_) => Some(""),
        }
    }

    /// The Piper voice whose helper runs now.
    pub fn piper_loaded(&self) -> Option<&'static str> {
        match self.piper.try_lock() {
            Ok(g) => g.as_ref().map(|l| l.key),
            // Busy synthesizing: something is loaded.
            Err(_) => Some(""),
        }
    }

    pub fn loaded(&self) -> Option<&'static str> {
        self.model.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|l| l.name)
    }

    /// Takes the model `other` holds (settings read again, same model).
    pub fn adopt_model(&self, other: &Voice) {
        let taken = other.model.lock().unwrap_or_else(|e| e.into_inner()).take();
        *self.model.lock().unwrap_or_else(|e| e.into_inner()) = taken;
    }

    /// Takes Piper's helper from `other` when it runs the voice this one would use.
    pub fn adopt_piper(&self, other: &Voice) {
        let want = self.piper_voice(self.lang()).map(|v| v.key);
        let mut g = other.piper.lock().unwrap_or_else(|e| e.into_inner());
        if want.is_some() && g.as_ref().map(|l| l.key) == want {
            *self.piper.lock().unwrap_or_else(|e| e.into_inner()) = g.take();
        }
    }

    /// Takes Qwen3-TTS from `other` when this one would use the same.
    pub fn adopt_qwen(&self, other: &Voice) {
        let mut g = other.qwen.lock().unwrap_or_else(|e| e.into_inner());
        if g.as_ref().is_some_and(|s| self.tts_plan().contains(&Tts::Qwen(s.model))) {
            *self.qwen.lock().unwrap_or_else(|e| e.into_inner()) = g.take();
        }
    }

    /// Takes Faster Whisper from `other` when this one would use the same model.
    pub fn adopt_whisper(&self, other: &Voice) {
        let mut g = other.whisper.lock().unwrap_or_else(|e| e.into_inner());
        if g.as_ref().is_some_and(|p| self.stt_plan().contains(&Stt::Whisper(p.model))) {
            *self.whisper.lock().unwrap_or_else(|e| e.into_inner()) = g.take();
        }
    }

    /// Faster Whisper with the model `id` loaded, started when it is not.
    pub fn whisper_ready(&self, id: &str, ev: &dyn Fn(Event)) -> Result<(), Error> {
        let mut g = self.whisper.lock().unwrap_or_else(|e| e.into_inner());
        if g.as_ref().is_some_and(|p| p.model == id) {
            return Ok(());
        }
        // Two models never sit in memory together.
        *g = None;
        ev(Event::State("loading"));
        let m = whisper::find(id).ok_or_else(|| Error::Model(format!("no Whisper model {id}")))?;
        *g = Some(whisper::Process::start(m).map_err(Error::Model)?);
        Ok(())
    }

    fn whisper_hear(&self, id: &str, iso: &str, samples: &[i16], stop: &AtomicBool, ev: &dyn Fn(Event)) -> Result<String, Error> {
        self.whisper_ready(id, ev)?;
        let mut g = self.whisper.lock().unwrap_or_else(|e| e.into_inner());
        let r = g.as_mut().ok_or(Error::Cancelled)?.transcribe(samples, iso, stop);
        r.map_err(|e| {
            if e.is_empty() {
                return Error::Cancelled;
            }
            // One that failed is not reused.
            *g = None;
            Error::Model(e)
        })
    }

    pub fn unload(&self) {
        *self.whisper.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *self.model.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *self.piper.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *self.qwen.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Piper's helper with `v` loaded: started when it is not running (or
    /// runs another voice: two never sit in memory together).
    fn piper_ready<'a>(&self, g: &'a mut Option<PiperLoaded>, v: &'static PiperVoice) -> Result<&'a mut PiperLoaded, Error> {
        if g.as_ref().is_some_and(|l| l.key != v.key) {
            *g = None;
        }
        if g.is_none() {
            let helper = piper::speaking_helper().ok_or_else(|| Error::Model("the Piper engine is not installed".into()))?;
            let cfg = piper::VoiceConfig::load(v).map_err(Error::Model)?;
            let threads = piper::threads();
            // ONNX Runtime's memory arena: without it the netbook keeps 11 MB
            // less but synthesizes 10 % slower; the process ends when idle anyway.
            let arena = true;
            let path = piper::load_path(v, &helper);
            let onnx = piper::model_path(v);
            let process = match piper::Process::start(&helper, &path, threads, arena) {
                // An optimized graph that does not load is made again.
                Err(e) if path != onnx => {
                    eprintln!("lite-voice: {}: {e}", v.key);
                    piper::unprepare(v);
                    piper::Process::start(&helper, &onnx, threads, arena)
                }
                r => r,
            }
            .map_err(Error::Model)?;
            if piper::load_path(v, &helper) == onnx {
                // Loaded the slow way (a voice from before optimized graphs):
                // optimized now, at the lowest priority, for its next start.
                piper::prepare_in_background(v);
            }
            *g = Some(PiperLoaded { key: v.key, process, cfg, used: Instant::now() });
        }
        Ok(g.as_mut().expect("piper"))
    }

    /// Starts Piper's helper for the voice that would speak now (preload).
    pub fn preload_piper(&self) -> Result<bool, Error> {
        let Some(v) = self.tts_plan().iter().find_map(|t| if let Tts::Piper(v) = t { Some(*v) } else { None }) else { return Ok(false) };
        let mut g = self.piper.lock().unwrap_or_else(|e| e.into_inner());
        self.piper_ready(&mut g, v)?.used = Instant::now();
        Ok(true)
    }

    /// One piece of text in Piper's voice `v`: phonemes from eSpeak NG, a
    /// run of the model per sentence, Piper's scaling and pause after each.
    pub fn piper_synth(&self, v: &'static PiperVoice, text: &str, stop: &AtomicBool) -> Result<(Vec<i16>, u32), Error> {
        let mut g = self.piper.lock().unwrap_or_else(|e| e.into_inner());
        let l = self.piper_ready(&mut g, v)?;
        let clauses = Espeak::ipa(text, &l.cfg.espeak).map_err(Error::Audio)?;
        let rate = l.cfg.rate;
        let silence = (l.cfg.sentence_silence.max(0.0) * rate as f32) as usize;
        let scales = [l.cfg.noise_scale, l.cfg.length_scale / self.cfg.rate.clamp(0.5, 2.0), l.cfg.noise_w];
        let speaker = if l.cfg.speakers > 1 { 0 } else { -1 };
        let mut out = Vec::new();
        let mut failed = None;
        for ids in piper::ids(&clauses, &l.cfg.ids) {
            if stop.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            match l.process.run(&ids, scales, speaker) {
                Ok(sound) => out.extend(piper::to_pcm(&sound, silence)),
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
        }
        if let Some(e) = failed {
            // A helper that failed is not reused.
            *g = None;
            return Err(Error::Audio(e));
        }
        l.used = Instant::now();
        Ok((out, rate))
    }

    /// One piece of text by Qwen3-TTS, started when it is not running.
    fn qwen_synth(&self, model: &'static str, text: &str, stop: &AtomicBool) -> Result<(Vec<i16>, u32), Error> {
        let failed = |e: String| if e.is_empty() { Error::Cancelled } else { Error::Audio(e) };
        let language = self.lang().and_then(|l| lite_ai::qwen_tts::language(l.code)).unwrap_or("English");
        let speaker = if self.cfg.qwen_voice.is_empty() { lite_ai::qwen_tts::SPEAKER } else { &self.cfg.qwen_voice };
        let mut g = self.qwen.lock().unwrap_or_else(|e| e.into_inner());
        if g.as_ref().is_some_and(|s| s.model != model) {
            *g = None;
        }
        if g.is_none() {
            *g = Some(qwen::Server::start(&lite_ai::qwen_tts::Ctx::here(), model, stop).map_err(failed)?);
        }
        let r = g.as_mut().expect("qwen").say(text, language, speaker, stop).map_err(failed);
        if matches!(r, Err(Error::Audio(_))) {
            // One that failed is not reused.
            *g = None;
        }
        r.map(|s| (s, qwen::RATE))
    }

    /// The model `m`, loaded (downloaded first when missing and `download` is on).
    pub fn model(&self, m: &VoskModel, download: bool, stop: &AtomicBool, ev: &dyn Fn(Event)) -> Result<Arc<Model>, Error> {
        {
            let mut g = self.model.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(l) = g.as_mut().filter(|l| l.name == m.name) {
                l.used = Instant::now();
                return Ok(l.model.clone());
            }
            // Another model is dropped first: two never sit in memory together.
            *g = None;
        }
        if !models::installed(m) {
            if !download {
                return Err(Error::Model(format!("{} is not downloaded", m.name)));
            }
            ev(Event::State("downloading"));
            let mut last = 255u8;
            models::download(m, stop, |done, total| {
                let pct = (done * 100 / total.max(1)) as u8;
                if pct != last {
                    last = pct;
                    ev(Event::Download(pct));
                }
            })
            .map_err(|e| if stop.load(Ordering::Relaxed) { Error::Cancelled } else { Error::Model(e) })?;
        }
        ev(Event::State("loading"));
        let model = Arc::new(Model::load(&models::dir_of(m)).map_err(Error::Model)?);
        *self.model.lock().unwrap_or_else(|e| e.into_inner()) = Some(Loaded { name: m.name, model: model.clone(), used: Instant::now() });
        Ok(model)
    }

    /// Listens once: records until the speaker stops, then the words heard.
    /// `Ok(None)`: nothing was said within the wait.
    pub fn listen_once(&self, src: &SourceSpec, stop: &AtomicBool, ev: &dyn Fn(Event)) -> Result<Option<String>, Error> {
        let engines = self.stt_plan();
        let lang = self.lang();
        let Some(first) = engines.first().copied() else {
            return Err(Error::NoEngine(no_stt_reason(&self.cfg.language(), lang)));
        };
        let wait_ms = self.cfg.silence_seconds * 1000;

        // The microphone opens first and records on its own thread while the
        // model loads; frames wait in the channel.
        let mic = Mic::open(src, FRAME)?;

        // Vosk listens as the words come; Whisper hears what was said so far again and
        // again, and like a remote engine gets the utterance at the end.
        let mut partials = None;
        let mut rec = match first {
            Stt::Whisper(m) => {
                match self.whisper_ready(m, ev) {
                    Ok(()) => partials = Some(Partials::new(self.whisper.clone(), lang.map_or("", |l| l.iso))),
                    Err(e) if engines.len() > 1 => eprintln!("lite-voice: {e}; trying {}", engines[1].name()),
                    Err(e) => return Err(e),
                }
                None
            }
            Stt::Vosk(m) => match self.model(&m, true, stop, ev).and_then(|model| Recognizer::new(&model, RATE).map_err(Error::Model)) {
                Ok(r) => Some(r),
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                // The next engine (remote) takes over.
                Err(e) if engines.len() > 1 => {
                    eprintln!("lite-voice: {e}; trying {}", engines[1].name());
                    None
                }
                Err(e) => return Err(e),
            },
            Stt::Remote => None,
        };
        ev(Event::State("listening"));
        let mut ep = Endpointer::new(RATE, wait_ms);
        let mut pre = Preroll::new(RATE);
        let mut scope = Scope::new(RATE);
        let mut utterance: Vec<i16> = Vec::new();
        let mut words = String::new();
        let mut last_level = Instant::now() - LEVEL_EVERY;
        let mut last_partial = Instant::now();
        let mut partial_sent = String::new();
        let mut pending: Vec<i16> = Vec::with_capacity(VOSK_CHUNK + FRAME);
        let outcome = loop {
            if stop.load(Ordering::Relaxed) {
                break Vad::None;
            }
            let frame = match mic.rx.recv_timeout(Duration::from_millis(500)) {
                Ok(f) => f,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                // The source ended (a file): what was heard is the utterance.
                Err(mpsc::RecvTimeoutError::Disconnected) => break if ep.speaking() { Vad::End } else { Vad::Timeout },
            };
            let e = ep.push(&frame);
            ev(Event::Wave(scope.points(&frame)));
            if last_level.elapsed() >= LEVEL_EVERY {
                last_level = Instant::now();
                ev(Event::Level(ep.level()));
            }
            if !ep.speaking() && e != Vad::Start {
                pre.push(&frame);
                if e == Vad::Timeout {
                    break e;
                }
                continue;
            }
            if e == Vad::Start {
                let head = pre.take();
                if rec.is_some() {
                    pending.extend_from_slice(&head);
                }
                utterance.extend_from_slice(&head);
            }
            utterance.extend_from_slice(&frame);
            if let Some(p) = partials.as_mut().and_then(|p| p.follow(&utterance)).filter(|p| *p != partial_sent) {
                partial_sent = p.clone();
                ev(Event::Partial(p));
            }
            if rec.is_some() {
                pending.extend_from_slice(&frame);
            }
            if let Some(r) = rec.as_mut().filter(|_| pending.len() >= VOSK_CHUNK) {
                if r.accept(&pending) {
                    push_words(&mut words, &r.result());
                }
                pending.clear();
                if last_partial.elapsed() >= PARTIAL_EVERY {
                    last_partial = Instant::now();
                    let mut p = words.clone();
                    push_words(&mut p, &r.partial());
                    if p != partial_sent && !p.is_empty() {
                        partial_sent = p.clone();
                        ev(Event::Partial(p));
                    }
                }
            }
            if matches!(e, Vad::End | Vad::Max) {
                break e;
            }
        };
        drop(mic);
        if let Some(p) = partials {
            p.end();
        }
        if stop.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        if outcome == Vad::Timeout {
            return Ok(None);
        }
        ev(Event::Level(0.0));
        ev(Event::State("processing"));
        if let Some(mut r) = rec {
            if !pending.is_empty() && r.accept(&pending) {
                push_words(&mut words, &r.result());
            }
            push_words(&mut words, &r.finish());
            self.touch();
            return Ok(Some(words).filter(|w| !w.is_empty()));
        }
        self.recognize(&engines, &utterance, stop, ev).map(|t| Some(t).filter(|w| !w.is_empty()))
    }

    /// Waits for the wake words, "hey" and `name`, for as long as it takes, then hears
    /// the request that goes with them, in the same breath or after a pause. `Ok(None)`:
    /// woken, and nothing followed.
    ///
    /// Until the wake words are heard nothing leaves this computer and nothing is kept:
    /// silence costs a measure of loudness, and speech goes to the small Vosk model alone
    /// (the English one in a language without). The model leaves memory as always when
    /// nobody speaks, and what is said while it loads again is not lost.
    pub fn wait_for(&self, name: &str, src: &SourceSpec, stop: &AtomicBool, ev: &dyn Fn(Event)) -> Result<Option<String>, Error> {
        let engines = self.stt_plan();
        if engines.is_empty() {
            return Err(Error::NoEngine(no_stt_reason(&self.cfg.language(), self.lang())));
        }
        let small = |l: Option<&Lang>| l.and_then(|l| l.small);
        let model = small(self.lang()).or_else(|| small(lang::find("en"))).ok_or_else(|| Error::NoEngine("no model for the wake words".into()))?;
        // On disk before the microphone opens; in memory when somebody speaks.
        let mut model = model;
        let knows = |m: &VoskModel| Ok(name.split_whitespace().all({
            let m = self.model(m, true, stop, ev)?;
            move |w| m.knows(&w.to_lowercase())
        }));
        if !knows(&model)? {
            // A name of another language may be known to the English one.
            if let Some(en) = small(lang::find("en")).filter(|en| en.name != model.name) {
                if knows(&en)? {
                    model = en;
                }
            }
        }
        let same = matches!(engines[0], Stt::Vosk(m) if m.name == model.name);
        let mic = Mic::open(&beside_bluetooth(src), FRAME * 2)?;
        let mut scope = Scope::new(RATE);
        let mut woken = false;
        let mut room = vad::Room::default();
        loop {
            // After the wake words alone, a while for the request.
            let alone = woken;
            let mut ep = Endpointer::waiting(RATE, if alone { self.cfg.silence_seconds * 1000 } else { u32::MAX }, room);
            let mut pre = Preroll::new(RATE);
            let (mut utterance, mut pending): (Vec<i16>, Vec<i16>) = Default::default();
            let mut rec: Option<Recognizer> = None;
            let mut words: Vec<Word> = Vec::new();
            let mut sent = String::new();
            // Where the wake words end, in seconds.
            let mut ends: Option<f64> = None;
            let mut called = (String::new(), 0);
            // What sounded like the wake words and was not them.
            let mut not = String::new();
            let mut last_level = Instant::now();
            let mut ended = false;
            loop {
                if stop.load(Ordering::Relaxed) {
                    return Err(Error::Cancelled);
                }
                let frame = match mic.rx.recv_timeout(Duration::from_millis(500)) {
                    Ok(f) => f,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    // (A file that ends while somebody speaks.)
                    Err(mpsc::RecvTimeoutError::Disconnected) if ep.speaking() && !ended => {
                        ended = true;
                        Vec::new()
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => return Err(Error::Microphone("the microphone went away".into())),
                };
                let e = ep.push(&frame);
                if woken {
                    ev(Event::Wave(scope.points(&frame)));
                    if last_level.elapsed() >= LEVEL_EVERY {
                        last_level = Instant::now();
                        ev(Event::Level(ep.level()));
                    }
                }
                if e == Vad::Timeout {
                    return Ok(None);
                }
                if !ep.speaking() {
                    pre.push(&frame);
                    continue;
                }
                if e == Vad::Start {
                    if !woken && locked() {
                        // Nobody is heard from the other side of the lock.
                        ep = Endpointer::waiting(RATE, u32::MAX, ep.room());
                        continue;
                    }
                    pending = pre.take();
                    let mut r = Recognizer::new(&*self.model(&model, true, stop, &|_| {})?, RATE).map_err(Error::Model)?;
                    r.time_words();
                    rec = Some(r);
                }
                pending.extend_from_slice(&frame);
                let over = ended || matches!(e, Vad::End | Vad::Max);
                if let Some(r) = rec.as_mut().filter(|_| over || pending.len() >= VOSK_CHUNK) {
                    if r.accept(&pending) {
                        words.extend(r.timed(false));
                    }
                    utterance.append(&mut pending);
                    if over {
                        words.extend(r.timed(true));
                    }
                    let mut p = join(&words);
                    if !over {
                        push_words(&mut p, &r.partial());
                    }
                    if !woken {
                        if let Some(f) = wake::find(&p, name).filter(|f| f.heard != not) {
                            ends = self.sounds_like(&model, name, f.heard, &utterance)?;
                            if f.sure || ends.is_some() {
                                woken = true;
                                called = (f.heard.to_string(), utterance.len());
                                ev(Event::Woke);
                                ev(Event::State("listening"));
                            } else {
                                not = f.heard.to_string();
                            }
                        }
                    }
                    if woken {
                        let q = if alone { p.as_str() } else { wake::find(&p, name).map_or("", |f| f.rest) };
                        if q != sent && !q.is_empty() {
                            sent = q.to_string();
                            ev(Event::Partial(sent.clone()));
                        }
                    }
                }
                if over {
                    break;
                }
            }
            room = ep.room();
            self.touch();
            if std::env::var_os("LITE_VOICE_DEBUG").is_some() {
                eprintln!("lite-voice: heard \"{}\"", join(&words));
            }
            if !woken {
                continue;
            }
            if ends.is_some() && !alone {
                // With what comes after it a name has a clearer end.
                let more = (called.1 + RATE as usize).min(utterance.len());
                ends = self.sounds_like(&model, name, &called.0, &utterance[..more])?.or(ends);
            }
            // Without the wake words: what is left, and the sound it is in.
            let skip = match ends {
                _ if alone => 0,
                Some(t) => words.iter().take_while(|w| w.1 < t - 0.1).count(),
                None => wake::find(&join(&words), name).map_or(0, |f| words.len() - f.rest.split_whitespace().count().min(words.len())),
            };
            let rest = join(&words[skip..]);
            if rest.is_empty() {
                if alone {
                    return Ok(None);
                }
                continue;
            }
            if same {
                return Ok(Some(rest));
            }
            // The engine for requests hears that part again.
            let from = ends.or(skip.checked_sub(1).map(|i| words[i].2)).unwrap_or(0.0);
            let from = ((from * f64::from(RATE)) as usize).min(utterance.len());
            ev(Event::Level(0.0));
            ev(Event::State("processing"));
            return match self.recognize(&engines, &utterance[from..], stop, ev) {
                Ok(t) if !t.trim().is_empty() => Ok(Some(t.trim().to_string())),
                Err(Error::Cancelled) => Err(Error::Cancelled),
                // What was understood here will do.
                _ => Ok(Some(rest)),
            };
        }
    }

    /// Where in `sound` the wake words end, in seconds, when its last part is them rather
    /// than what was `heard`: a model prefers what people usually say, the sound does not.
    fn sounds_like(&self, m: &VoskModel, name: &str, heard: &str, sound: &[i16]) -> Result<Option<f64>, Error> {
        let model = self.model(m, false, &AtomicBool::new(false), &|_| {})?;
        let name = name.to_lowercase();
        let mut all: Vec<String> = wake::CALLS.iter().filter(|c| model.knows(c)).map(|c| format!("{c} {name}")).collect();
        if !wake::find(heard, &name).is_some_and(|f| f.sure) {
            all.push(heard.to_lowercase());
        }
        let mut r = Recognizer::among(&model, RATE, &all).map_err(Error::Model)?;
        r.time_words();
        let from = sound.len().saturating_sub(RATE as usize * 4);
        r.accept(&sound[from..]);
        let words = r.timed(true);
        let said = join(&words);
        if std::env::var_os("LITE_VOICE_DEBUG").is_some() {
            eprintln!("lite-voice: \"{heard}\" sounds like \"{said}\"");
        }
        if !wake::find(&said, &name).is_some_and(|f| f.sure) {
            return Ok(None);
        }
        let last = name.split_whitespace().last().unwrap_or("");
        Ok(words.iter().rfind(|w| w.0 == last).map(|w| w.2 + from as f64 / f64::from(RATE)))
    }

    fn touch(&self) {
        if let Some(l) = self.model.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            l.used = Instant::now();
        }
    }

    /// Recognizes recorded speech with the first engine that works.
    pub fn recognize(&self, engines: &[Stt], samples: &[i16], stop: &AtomicBool, ev: &dyn Fn(Event)) -> Result<String, Error> {
        let iso = self.lang().map(|l| l.iso).unwrap_or("");
        let mut last = Error::NoEngine(no_stt_reason(&self.cfg.language(), self.lang()));
        for e in engines {
            if stop.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            let r = match e {
                Stt::Remote => match &self.stt_ep {
                    Some(ep) => remote::transcribe(ep, &self.cfg.remote_stt_model, iso, samples, RATE).map_err(Error::Remote),
                    None => continue,
                },
                Stt::Whisper(m) => self.whisper_hear(m, iso, samples, stop, ev),
                // Offline fallback after a remote failure: only a model already on disk.
                Stt::Vosk(m) => {
                    let first = std::ptr::eq(e, &engines[0]);
                    self.model(m, first, stop, ev).and_then(|model| {
                        let mut r = Recognizer::new(&model, RATE).map_err(Error::Model)?;
                        let mut words = String::new();
                        for chunk in samples.chunks(VOSK_CHUNK) {
                            if stop.load(Ordering::Relaxed) {
                                return Err(Error::Cancelled);
                            }
                            if r.accept(chunk) {
                                push_words(&mut words, &r.result());
                            }
                        }
                        push_words(&mut words, &r.finish());
                        self.touch();
                        Ok(words)
                    })
                }
            };
            match r {
                Ok(t) => return Ok(t),
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                Err(err) => {
                    eprintln!("lite-voice: {}: {err}", e.name());
                    last = err;
                }
            }
        }
        Err(last)
    }

    /// The words in a sound file (any format lite-audio decodes).
    pub fn transcribe_file(&self, path: &std::path::Path, stop: &AtomicBool, ev: &dyn Fn(Event)) -> Result<String, Error> {
        let engines = self.stt_plan();
        if engines.is_empty() {
            return Err(Error::NoEngine(no_stt_reason(&self.cfg.language(), self.lang())));
        }
        let mut cap = capture::open(&SourceSpec::File(path.to_path_buf(), true), RATE).map_err(Error::Microphone)?;
        let mut samples = Vec::new();
        while cap.read(RATE as usize, &mut samples).map_err(|e| Error::Microphone(e.to_string()))? > 0 {}
        self.recognize(&engines, &samples, stop, ev)
    }

    /// Every word of a sound file with its time, by the model of `language` on
    /// this computer (downloaded the first time), told as it is heard. The
    /// file is read as it goes: an hour costs no more memory than a minute.
    pub fn time_words(&self, path: &std::path::Path, stop: &AtomicBool, ev: &dyn Fn(Event), word: &mut dyn FnMut(&Word)) -> Result<(), Error> {
        let model = self.stt_plan().into_iter().find_map(|e| match e {
            Stt::Vosk(m) => Some(m),
            _ => None,
        });
        let model = model.ok_or_else(|| Error::NoEngine(no_stt_reason(&self.cfg.language(), self.lang())))?;
        let model = self.model(&model, true, stop, ev)?;
        let mut r = Recognizer::new(&model, RATE).map_err(Error::Model)?;
        r.time_words();
        let mut cap = capture::open(&SourceSpec::File(path.to_path_buf(), true), RATE).map_err(Error::Microphone)?;
        let mut samples = Vec::with_capacity(VOSK_CHUNK * 2);
        while cap.read(VOSK_CHUNK, &mut samples).map_err(|e| Error::Microphone(e.to_string()))? > 0 {
            if stop.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            if r.accept(&samples) {
                r.timed(false).iter().for_each(&mut *word);
            }
            samples.clear();
        }
        r.timed(true).iter().for_each(word);
        self.touch();
        Ok(())
    }

    /// Synthesizes `text` with the first engine that works, piece by piece:
    /// `piece(samples, rate)` gets each one as soon as it is ready.
    pub fn synthesize(&self, text: &str, stop: &AtomicBool, piece: &mut dyn FnMut(Vec<i16>, u32) -> Result<(), Error>) -> Result<(), Error> {
        let mut engines = self.tts_plan();
        if engines.is_empty() {
            return Err(Error::NoEngine("no voice can speak (text to speech is off)".into()));
        }
        let voice = self.lang().map(|l| l.espeak).unwrap_or("en-us");
        let words = text::speakable(text);
        for p in text::pieces(&words) {
            if stop.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            let mut last = None;
            let mut sound = None;
            for e in &engines {
                let r = match e {
                    Tts::Espeak => Espeak::synth(&p, voice, self.cfg.rate, self.cfg.pitch).map_err(Error::Audio),
                    Tts::Piper(v) => self.piper_synth(v, &p, stop),
                    Tts::Qwen(m) => self.qwen_synth(m, &p, stop),
                    Tts::Remote => match &self.tts_ep {
                        Some(ep) => remote::speech(ep, &self.cfg.remote_tts_model, &self.cfg.remote_tts_voice, self.cfg.rate, &p).map_err(Error::Remote).and_then(|bytes| decode_mono(bytes).map_err(Error::Remote)),
                        None => continue,
                    },
                };
                match r {
                    Ok(s) => {
                        sound = Some(s);
                        break;
                    }
                    Err(Error::Cancelled) => return Err(Error::Cancelled),
                    Err(err) => {
                        eprintln!("lite-voice: {}: {err}", e.name());
                        last = Some(err);
                    }
                }
            }
            if last.is_some() && engines.len() > 1 && matches!(engines[0], Tts::Qwen(_)) {
                // It can take minutes to fail: not again for this text.
                engines.remove(0);
            }
            match sound {
                Some((s, rate)) => piece(s, rate)?,
                None => return Err(last.unwrap_or(Error::NoEngine("no voice".into()))),
            }
        }
        Ok(())
    }

    /// Speaks `text` on `out`: synthesis runs a sentence ahead of playback.
    pub fn say(&self, text: &str, out: &Spec, stop: &AtomicBool, ev: &dyn Fn(Event)) -> Result<(), Error> {
        let (tx, rx) = mpsc::sync_channel::<(Vec<i16>, u32)>(2);
        std::thread::scope(|s| {
            let producer = s.spawn(move || {
                self.synthesize(text, stop, &mut |samples, rate| tx.send((samples, rate)).map_err(|_| Error::Cancelled))
            });
            let played = play(rx, out, stop, ev);
            let made = producer.join().unwrap_or(Err(Error::Audio("synthesis thread".into())));
            match (made, played) {
                (Err(Error::Cancelled), Err(e)) | (Err(e), _) | (Ok(()), Err(e)) => Err(e),
                (Ok(()), Ok(())) => Ok(()),
            }
        })
    }
}

impl Default for Voice {
    fn default() -> Self {
        Voice::new()
    }
}

/// The microphone, read on a thread of its own: what nobody has taken yet waits.
struct Mic {
    rx: mpsc::Receiver<Vec<i16>>,
    done: Arc<AtomicBool>,
}

impl Mic {
    /// `frame` samples at a time.
    fn open(src: &SourceSpec, frame: usize) -> Result<Mic, Error> {
        let (tx, rx) = mpsc::channel::<Vec<i16>>();
        let done = Arc::new(AtomicBool::new(false));
        let (open_tx, open_rx) = mpsc::channel::<Result<(), String>>();
        let (src, d) = (src.clone(), done.clone());
        std::thread::spawn(move || {
            let mut cap = match capture::open(&src, RATE) {
                Ok(c) => {
                    let _ = open_tx.send(Ok(()));
                    c
                }
                Err(e) => {
                    let _ = open_tx.send(Err(e));
                    return;
                }
            };
            let mut buf = Vec::with_capacity(frame * 2);
            while !d.load(Ordering::Relaxed) {
                match cap.read(frame, &mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        while buf.len() >= frame {
                            let rest = buf.split_off(frame);
                            if tx.send(std::mem::replace(&mut buf, rest)).is_err() {
                                return;
                            }
                        }
                    }
                }
            }
        });
        match open_rx.recv() {
            Ok(Ok(())) => Ok(Mic { rx, done }),
            Ok(Err(e)) => Err(Error::Microphone(e)),
            Err(_) => Err(Error::Microphone("the microphone did not open".into())),
        }
    }
}

impl Drop for Mic {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Relaxed);
        // Closed when this returns: the next to listen may want it.
        while self.rx.recv().is_ok() {}
    }
}

/// Lite's lock is over this session (lite-lock's mark; the same test as its own).
fn locked() -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(mark) = std::fs::read_to_string(crate::paths::runtime_dir().join("locked")) else { return false };
    let session = std::env::var_os("WAYLAND_DISPLAY").zip(std::env::var_os("XDG_RUNTIME_DIR")).and_then(|(w, r)| std::path::Path::new(&r).join(w).metadata().ok());
    // Without a session to compare with, a mark is believed.
    session.is_none_or(|m| mark == format!("{} {}", m.ino(), m.ctime_nsec() ^ m.ctime()))
}

/// A headset's microphone turns its music into a phone call for as long as it is open:
/// waiting is for another microphone, when the usual one is a headset's.
fn beside_bluetooth(src: &SourceSpec) -> SourceSpec {
    if *src != SourceSpec::Auto || !sink::sound_server() {
        return src.clone();
    }
    let dump = std::process::Command::new("pw-dump").stderr(std::process::Stdio::null()).output();
    match dump.ok().and_then(|o| other_microphone(&serde_json::from_slice(&o.stdout).ok()?)) {
        Some(name) => SourceSpec::Pipe(Some(format!("pw-record --target '{name}' --rate {{rate}} --channels 1 --format s16 -"))),
        None => src.clone(),
    }
}

/// From what `pw-dump` says: a microphone with a wire, when the one in use has none.
fn other_microphone(dump: &serde_json::Value) -> Option<String> {
    let all = dump.as_array()?;
    let used = all.iter().flat_map(|o| o["metadata"].as_array().into_iter().flatten()).find(|m| m["key"] == "default.audio.source")?["value"]["name"].as_str()?;
    if !used.starts_with("bluez") {
        return None;
    }
    all.iter()
        .map(|o| &o["info"]["props"])
        .filter(|p| p["media.class"] == "Audio/Source")
        .filter_map(|p| p["node.name"].as_str())
        .find(|n| !n.starts_with("bluez") && n.chars().all(|c| c.is_ascii_alphanumeric() || "._-:+@".contains(c)))
        .map(str::to_string)
}

/// Why nothing can listen in `code`.
fn no_stt_reason(code: &str, lang: Option<&Lang>) -> String {
    match lang {
        Some(l) if l.small.is_none() && l.large.is_none() => format!("Vosk has no model for {code}: download one of Faster Whisper or set up a remote speech engine"),
        Some(_) if !crate::offline::BUILT => "offline engines not built in: set up a remote speech engine".into(),
        Some(_) => format!("speech to text is off or has no engine for {code}"),
        None => format!("no speech engine for {code}"),
    }
}

fn join(words: &[Word]) -> String {
    words.iter().map(|w| w.0.as_str()).collect::<Vec<_>>().join(" ")
}

fn push_words(acc: &mut String, more: &str) {
    let more = more.trim();
    if more.is_empty() {
        return;
    }
    if !acc.is_empty() {
        acc.push(' ');
    }
    acc.push_str(more);
}

/// A sound file from a remote engine as mono samples.
fn decode_mono(bytes: Vec<u8>) -> Result<(Vec<i16>, u32), String> {
    let mut d = lite_audio::decode::Decoder::open(Box::new(std::io::Cursor::new(bytes)), Some("wav"))?;
    let mut stereo = Vec::new();
    while d.next(&mut stereo, 1.0)? {}
    let mono = stereo.as_chunks::<2>().0.iter().map(|f| ((f[0] as i32 + f[1] as i32) / 2) as i16).collect();
    Ok((mono, d.rate))
}

/// The sound of 30 ms and when it comes out of the loudspeakers.
type Due = (Instant, f32, Vec<i8>);

/// Tells what is heard by now.
fn tell(due: &mut VecDeque<Due>, ev: &dyn Fn(Event)) {
    while due.front().is_some_and(|d| d.0 <= Instant::now()) {
        if let Some((_, level, points)) = due.pop_front() {
            ev(Event::Wave(points));
            ev(Event::Level(level));
        }
    }
}

/// Plays mono pieces as they arrive; levels and shape for the dots, in time with
/// what is heard.
fn play(rx: mpsc::Receiver<(Vec<i16>, u32)>, out: &Spec, stop: &AtomicBool, ev: &dyn Fn(Event)) -> Result<(), Error> {
    let mut sink: Option<Box<dyn sink::Sink>> = None;
    let mut res: Option<lite_audio::resample::Resampler> = None;
    let mut started = false;
    let mut stereo = Vec::new();
    let mut conv = Vec::new();
    let mut scope: Option<Scope> = None;
    let mut due: VecDeque<Due> = VecDeque::new();
    loop {
        // What was written is still being heard while the next piece is made.
        let (samples, rate) = match rx.recv_timeout(if due.is_empty() { Duration::from_millis(200) } else { Duration::from_millis(10) }) {
            Ok(p) => p,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                tell(&mut due, ev);
                continue;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if sink.is_none() {
            sink = Some(sink::open(out, rate, 300).map_err(Error::Audio)?);
        }
        let s = sink.as_mut().expect("sink");
        let card = s.format().rate;
        if card != rate && res.as_ref().is_none_or(|r| r.rates() != (rate, card)) {
            res = Some(lite_audio::resample::Resampler::new(rate, card));
        }
        if !started {
            started = true;
            ev(Event::State("speaking"));
        }
        let scope = scope.get_or_insert_with(|| Scope::new(rate));
        // 30 ms at a time: a level and a shape for the dots, and a check for stop.
        for chunk in samples.chunks(rate as usize * 3 / 100) {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            stereo.clear();
            stereo.extend(chunk.iter().flat_map(|&v| [v, v]));
            let data = if card != rate {
                conv.clear();
                res.as_mut().expect("resampler").process(&stereo, &mut conv);
                &conv
            } else {
                &stereo
            };
            let ahead = Duration::from_secs_f64(s.delay() as f64 / f64::from(card.max(1)));
            // (A sink that keeps no time is not waited for.)
            due.push_back((Instant::now() + ahead.min(Duration::from_millis(600)), vad::level_of(vad::rms(chunk)), scope.points(chunk)));
            s.write(data).map_err(|e| Error::Audio(e.to_string()))?;
            tell(&mut due, ev);
        }
    }
    if let Some(mut s) = sink {
        while !stop.load(Ordering::Relaxed) && !due.is_empty() {
            tell(&mut due, ev);
            std::thread::sleep(Duration::from_millis(10));
        }
        if stop.load(Ordering::Relaxed) {
            let _ = s.flush();
            return Err(Error::Cancelled);
        }
        s.drain().map_err(|e| Error::Audio(e.to_string()))?;
        ev(Event::Level(0.0));
    }
    if stop.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_join_with_spaces() {
        let mut w = String::new();
        push_words(&mut w, " apri ");
        push_words(&mut w, "");
        push_words(&mut w, "il calendario");
        assert_eq!(w, "apri il calendario");
    }

    #[test]
    fn a_headset_is_left_to_its_music() {
        let node = |class: &str, name: &str| serde_json::json!({ "info": { "props": { "media.class": class, "node.name": name } } });
        let dump = |used: &str| serde_json::json!([
            node("Audio/Sink", "alsa_output.pci"),
            node("Audio/Source", "bluez_input.AA"),
            node("Audio/Source", "alsa_input.pci-0000_00_1f.3"),
            { "metadata": [{ "key": "default.audio.source", "value": { "name": used } }] },
        ]);
        assert_eq!(other_microphone(&dump("bluez_input.AA")).as_deref(), Some("alsa_input.pci-0000_00_1f.3"));
        assert_eq!(other_microphone(&dump("alsa_input.pci-0000_00_1f.3")), None);
        assert_eq!(other_microphone(&serde_json::json!([])), None);
    }

    #[test]
    fn a_language_without_a_model_says_why() {
        let v = Voice::with(Config { language: "fi".into(), ..Config::default() }, Tier::Mid);
        assert!(v.stt_plan().is_empty());
        let stop = AtomicBool::new(false);
        let e = v.listen_once(&SourceSpec::Null, &stop, &|_| {}).unwrap_err();
        assert_eq!(e.code(), "no-engine");
        assert!(e.to_string().contains("fi"));
    }

    #[test]
    fn tts_off_refuses() {
        let v = Voice::with(Config { tts: "off".into(), ..Config::default() }, Tier::Mid);
        let stop = AtomicBool::new(false);
        let e = v.say("ciao", &Spec::Null, &stop, &|_| {}).unwrap_err();
        assert_eq!(e.code(), "no-engine");
    }

    #[test]
    fn qwen_is_kept_while_it_is_the_one_and_ends_with_the_choice() {
        let d = tempfile::tempdir().unwrap();
        let Some(ctx) = qwen::tests::fake(d.path()) else { return };
        let v = Voice::with(Config { tts: "espeak".into(), language: "it".into(), ..Config::default() }, Tier::Gpu);
        assert_eq!((v.qwen_loaded(), v.unload_in()), (None, None));
        *v.qwen.lock().unwrap() = Some(qwen::Server::start(&ctx, "0.6b", &AtomicBool::new(false)).unwrap());
        assert_eq!(v.qwen_loaded(), Some("0.6b"));
        // Not idle yet; a quarter of an hour later it is.
        assert!(!v.unload_idle() && v.unload_in().is_some_and(|t| t > Duration::from_secs(60)));
        if let Some(early) = Instant::now().checked_sub(qwen::IDLE) {
            v.qwen.lock().unwrap().as_mut().unwrap().used = early;
            assert!(v.unload_idle() && v.qwen_loaded().is_none());
            *v.qwen.lock().unwrap() = Some(qwen::Server::start(&ctx, "0.6b", &AtomicBool::new(false)).unwrap());
        }
        // Settings that speak with another engine leave it behind.
        let other = Voice::with(Config { tts: "espeak".into(), ..Config::default() }, Tier::Gpu);
        other.adopt_qwen(&v);
        assert!(other.qwen_loaded().is_none() && v.qwen_loaded().is_some());
        v.unload();
        assert!(v.qwen_loaded().is_none());
    }

    #[cfg(feature = "offline")]
    #[test]
    fn espeak_speaks_into_a_wav_file() {
        if !Espeak::available() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("say.wav");
        let v = Voice::with(Config { language: "it".into(), ..Config::default() }, Tier::Mid);
        let stop = AtomicBool::new(false);
        let levels = std::sync::Mutex::new(0usize);
        v.say("Buongiorno. Questa è una prova.", &Spec::File(wav.clone(), true), &stop, &|e| {
            if matches!(e, Event::Level(_)) {
                *levels.lock().unwrap() += 1;
            }
        })
        .unwrap();
        let len = std::fs::metadata(&wav).unwrap().len();
        assert!(len > 44_100, "{len}");
        assert!(*levels.lock().unwrap() > 10);
    }
}
