//! Faster Whisper: speech to text by Whisper's models, the more exact ear
//! LiteAura offers beside Vosk, and the only one on this computer for the
//! languages Vosk has no model for.
//!
//! - **The engine in a helper.** `lite-voice-whisper` (voice/native/whisper.sh)
//!   is CTranslate2, the engine of faster-whisper, and a page of C++: a static
//!   musl binary, the same file on every distribution, for the processor. As
//!   Piper's ([`crate::piper`]) it is found installed by a package or
//!   downloaded with the first model, pinned by size and SHA-256.
//! - **The models** are faster-whisper's own (Systran on Hugging Face, MIT) at
//!   a pinned revision, in the two sizes LiteAura has, into
//!   `~/.local/share/lite/voice/whisper/<model>/`.
//! - **Words while one speaks.** Whisper hears whole windows, not a stream, so
//!   what was said so far is recognized again and again while the microphone
//!   records ([`Partials`]), one request at a time: a slow machine shows fewer
//!   of them and none that would delay the end. The words that count come from
//!   the whole utterance, with a wider search.
//! - **What was not said.** On silence and noise Whisper invents the credits
//!   of films. [`heard`] drops what the model itself holds for no speech, and
//!   the few phrases everybody gets.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use lite_hw::Tier;

use crate::models;
use crate::piper::Suit;

/// A window of Whisper: thirty seconds.
pub const WINDOW: usize = crate::engine::RATE as usize * 30;

#[derive(Debug, PartialEq, Eq)]
pub struct WhisperModel {
    /// In the settings: `tiny`, `small`.
    pub id: &'static str,
    revision: &'static str,
    /// Name, bytes, SHA-256.
    files: [(&'static str, u64, &'static str); 3],
    /// About what the helper takes with it loaded, in MiB.
    pub ram_mib: u32,
}

const VOCABULARY: (&str, u64, &str) = ("vocabulary.txt", 459_861, "34ce3fe1c5041027b3f8d42912270993f986dbc4bb34cf27f951e34a1e453913");

/// The first one listens when none is chosen, as in LiteAura.
pub static MODELS: [WhisperModel; 2] = [
    WhisperModel {
        id: "tiny",
        revision: "d90ca5fe260221311c53c58e660288d3deb8d356",
        files: [
            ("config.json", 2249, "a73a28cdfe1c43ccc7202fa333d1f89c202477271407ae9a7f19afa52039cac8"),
            VOCABULARY,
            ("model.bin", 75_538_270, "dcb76c6586fc06cbdac6dd21f14cfd129cc4cdd9dce19bf4ffa62e59cbe6e6d1"),
        ],
        ram_mib: 170,
    },
    WhisperModel {
        id: "small",
        revision: "536b0662742c02347bc0e980a01041f333bce120",
        files: [
            ("config.json", 2370, "b55496ac7940a7ae47d2c01eab40edfd8701feec1229d9cce3b40014383fb828"),
            VOCABULARY,
            ("model.bin", 483_546_902, "3e305921506d8872816023e4c273e75d2419fb89b24da97b4fe7bce14170d671"),
        ],
        ram_mib: 550,
    },
];

impl WhisperModel {
    pub fn size(&self) -> u64 {
        self.files.iter().map(|f| f.1).sum()
    }
    fn url(&self, file: &str) -> String {
        format!("https://huggingface.co/Systran/faster-whisper-{}/resolve/{}/{file}", self.id, self.revision)
    }
}

pub fn find(id: &str) -> Option<&'static WhisperModel> {
    MODELS.iter().find(|m| m.id == id)
}

/// Whether Whisper knows Lite's language `code`: all of them but Irish.
pub fn speaks(code: &str) -> bool {
    code != "ga"
}

/// How well a model runs on a tier: each request costs a whole window.
pub fn suits(m: &WhisperModel, tier: Tier) -> Suit {
    match (tier, m.id) {
        (Tier::Minimal, "tiny") => Suit::Slow,
        (Tier::Minimal, _) => Suit::No,
        (Tier::Mid, "small") => Suit::Slow,
        _ => Suit::Good,
    }
}

// ---------- on disk ----------

const COMPLETE: &str = ".complete";
const HELPER_NAME: &str = "lite-voice-whisper";

/// The build of the helper, served beside Piper's (publish.yml).
const HELPER_VERSION: u32 = 1;
#[cfg(target_arch = "x86_64")]
const HELPER_URL: Option<&str> = Some("https://askscience.github.io/lite-packages/voice/lite-voice-whisper-1-x86_64-musl.zip");
#[cfg(not(target_arch = "x86_64"))]
const HELPER_URL: Option<&str> = None;
const HELPER_ZIP_SIZE: u64 = 7_986_706;
/// publish.yml reads this line.
const HELPER_ZIP_SHA256: &str = "ae9ad454fd0480a34b627c2b185e4b8755d5bc05e30c04146a0235d75f74d3c6";

pub fn root() -> PathBuf {
    crate::paths::data_dir().join("whisper")
}

pub fn dir_of(m: &WhisperModel) -> PathBuf {
    root().join(m.id)
}

pub fn installed(m: &WhisperModel) -> bool {
    dir_of(m).join(COMPLETE).is_file()
}

fn downloaded_helper() -> PathBuf {
    crate::paths::data_dir().join("bin").join(format!("{HELPER_NAME}-{HELPER_VERSION}"))
}

/// The helper: `LITE_VOICE_WHISPER`, a packaged one, else the downloaded one.
pub fn helper_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("LITE_VOICE_WHISPER") {
        return Some(PathBuf::from(p)).filter(|p| p.is_file());
    }
    let beside = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.parent()?.join("lib/lite")));
    let packaged = beside.into_iter().chain(["/usr/lib/lite".into(), "/usr/local/lib/lite".into()]);
    let own = Some(downloaded_helper()).filter(|d| d.join(COMPLETE).is_file());
    packaged.chain(own).map(|d| d.join(HELPER_NAME)).find(|p| p.is_file())
}

/// Faster Whisper can run here: its helper is installed or can be downloaded.
pub fn available() -> bool {
    helper_path().is_some() || HELPER_URL.is_some()
}

/// The model that listens: the chosen one when it is on disk, else one that is
/// and runs well here, else any.
pub fn pick(chosen: &str, code: &str, tier: Tier) -> Option<&'static WhisperModel> {
    if !speaks(code) || helper_path().is_none() {
        return None;
    }
    pick_with(chosen, tier, installed)
}

fn pick_with(chosen: &str, tier: Tier, on_disk: impl Fn(&WhisperModel) -> bool) -> Option<&'static WhisperModel> {
    if let Some(m) = find(chosen).filter(|m| on_disk(m)) {
        return Some(m);
    }
    let there = || MODELS.iter().filter(|m| on_disk(m));
    there().rfind(|m| suits(m, tier) == Suit::Good).or_else(|| there().next())
}

/// Bytes still to download for `m`: the model and, the first time, the helper.
pub fn download_size(m: &WhisperModel) -> u64 {
    let helper = if helper_path().is_some() { 0 } else { HELPER_ZIP_SIZE };
    helper + if installed(m) { 0 } else { m.size() }
}

fn fetch_helper(stop: &AtomicBool, mut progress: impl FnMut(u64)) -> Result<(), String> {
    let url = HELPER_URL.ok_or("no Faster Whisper engine for this machine")?;
    let dir = downloaded_helper();
    let parent = dir.parent().expect("bin dir");
    std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    let name = format!("{HELPER_NAME}-{HELPER_VERSION}");
    let zip = parent.join(format!(".{name}.zip.part"));
    let r = models::fetch(url, HELPER_ZIP_SIZE, HELPER_ZIP_SHA256, &zip, stop, |d, _| progress(d)).and_then(|_| models::unpack(&zip, parent, &name, stop));
    let _ = std::fs::remove_file(&zip);
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(r?.join(HELPER_NAME), std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())
}

/// Downloads `m` (and the helper when none is there), checked against the pins.
pub fn download(m: &WhisperModel, stop: &AtomicBool, mut progress: impl FnMut(u64, u64)) -> Result<PathBuf, String> {
    let total = download_size(m);
    let root = root();
    std::fs::create_dir_all(&root).map_err(|e| format!("{}: {e}", root.display()))?;
    if let Some(free) = models::free_space(&root).filter(|f| *f < total + (32 << 20)) {
        return Err(format!("not enough space: {} MB needed, {} MB free", (total >> 20) + 32, free >> 20));
    }
    let mut base = 0;
    if helper_path().is_none() {
        fetch_helper(stop, |d| progress(d, total))?;
        base = HELPER_ZIP_SIZE;
    }
    if !installed(m) {
        let tmp = root.join(format!(".{}.part", m.id));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
        let r = (|| {
            for (name, size, sha256) in m.files {
                models::fetch(&m.url(name), size, sha256, &tmp.join(name), stop, |d, _| progress(base + d, total))?;
                base += size;
            }
            std::fs::write(tmp.join(COMPLETE), b"").map_err(|e| e.to_string())?;
            let _ = std::fs::remove_dir_all(dir_of(m));
            std::fs::rename(&tmp, dir_of(m)).map_err(|e| e.to_string())
        })();
        let _ = std::fs::remove_dir_all(&tmp);
        r?;
    }
    progress(total, total);
    Ok(dir_of(m))
}

/// Removes a model; the downloaded helper goes with the last one.
pub fn remove(m: &WhisperModel) -> std::io::Result<()> {
    let gone = |d: PathBuf| if d.exists() { std::fs::remove_dir_all(d) } else { Ok(()) };
    gone(dir_of(m))?;
    if !MODELS.iter().any(installed) {
        gone(downloaded_helper())?;
    }
    Ok(())
}

// ---------- the helper process ----------

/// What the helper heard in one window.
#[derive(Clone, Debug, PartialEq)]
struct Answer {
    text: String,
    /// How sure the model is that nobody spoke, 0 to 1, and how sure it is of
    /// its words (a mean logarithm: 0 is certain).
    no_speech: f32,
    sure: f32,
}

/// The helper with one model loaded.
pub struct Process {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    pub model: &'static str,
    pub used: Instant,
}

/// Threads for the helper: the cores, not their second threads, eight at the most.
fn threads() -> usize {
    lite_hw::machine().cpu.physical_cores.clamp(1, 8)
}

impl Process {
    pub fn start(m: &'static WhisperModel) -> Result<Process, String> {
        let helper = helper_path().ok_or("the Faster Whisper engine is not installed")?;
        let mut cmd = Command::new(helper);
        cmd.arg(dir_of(m)).arg("--threads").arg(threads().to_string());
        Process::spawn(cmd, m.id)
    }

    /// Starts `cmd` (the helper, or a stand-in in tests) and waits for `ready`.
    fn spawn(mut cmd: Command, model: &'static str) -> Result<Process, String> {
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().map_err(|e| format!("Faster Whisper: {e}"))?;
        let stdin = child.stdin.take().expect("stdin");
        let stdout = BufReader::new(child.stdout.take().expect("stdout"));
        let mut p = Process { child, stdin, stdout, model, used: Instant::now() };
        match p.line() {
            Ok(l) if l == "ready" => Ok(p),
            _ => Err("Faster Whisper did not start".into()),
        }
    }

    fn line(&mut self) -> Result<String, String> {
        let mut l = String::new();
        match self.stdout.read_line(&mut l) {
            Ok(n) if n > 0 => Ok(l.trim_end().to_string()),
            _ => Err("Faster Whisper stopped".into()),
        }
    }

    /// One window at the most, in the language `iso` (empty: found out), with a
    /// search `beam` wide.
    fn ask(&mut self, samples: &[i16], iso: &str, beam: usize) -> Result<Answer, String> {
        let samples = &samples[..samples.len().min(WINDOW)];
        let mut req = format!("{} {beam} {}\n", if iso.is_empty() { "-" } else { iso }, samples.len()).into_bytes();
        req.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
        self.stdin.write_all(&req).and_then(|_| self.stdin.flush()).map_err(|e| format!("Faster Whisper: {e}"))?;
        let l = self.line()?;
        self.used = Instant::now();
        let mut it = l.strip_prefix("ok ").ok_or_else(|| format!("Faster Whisper: {}", l.trim_start_matches("error ")))?.split(' ');
        let mut num = || it.next().and_then(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite()).ok_or("Faster Whisper: an answer that is none");
        let (bytes, no_speech, sure) = (num()? as usize, num()?, num()?);
        let mut text = vec![0; bytes.min(1 << 20)];
        self.stdout.read_exact(&mut text).map_err(|e| format!("Faster Whisper: {e}"))?;
        Ok(Answer { text: String::from_utf8_lossy(&text).into_owned(), no_speech, sure })
    }

    /// The words in `samples`, however long: cut at the quietest moments.
    /// The error is empty when `stop` ended it.
    pub fn transcribe(&mut self, samples: &[i16], iso: &str, stop: &AtomicBool) -> Result<String, String> {
        let mut out = String::new();
        for w in windows(samples) {
            if stop.load(Ordering::Relaxed) {
                return Err(String::new());
            }
            let t = heard(&self.ask(w, iso, 5)?);
            if !t.is_empty() {
                if !out.is_empty() {
                    out.push(' ');
                }
                out.push_str(&t);
            }
        }
        Ok(out)
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `samples` in windows, each but the last ending where its last ten seconds
/// are quietest.
fn windows(samples: &[i16]) -> Vec<&[i16]> {
    const STEP: usize = crate::engine::RATE as usize / 5;
    let mut out = Vec::new();
    let mut rest = samples;
    while rest.len() > WINDOW {
        let loud = |i: &usize| rest[*i..*i + STEP].iter().map(|s| (*s as i64).pow(2)).sum::<i64>();
        let cut = (WINDOW * 2 / 3..=WINDOW - STEP).step_by(STEP).min_by_key(loud).expect("ten seconds") + STEP / 2;
        let (a, b) = rest.split_at(cut);
        out.push(a);
        rest = b;
    }
    if !rest.is_empty() {
        out.push(rest);
    }
    out
}

/// What a film's subtitles end with, in the languages they are invented in.
const CREDITS: [&str; 18] = [
    "sottotitoli e revisione", "sottotitoli a cura", "sottotitoli creati", "amara.org", "qtss", "subtitles by", "subtitled by", "captions by", "thanks for watching", "thank you for watching",
    "untertitel von", "untertitel der", "untertitelung", "sous-titres réalisés", "sous-titrage", "subtítulos realizados", "legendas pela", "продолжение следует",
];

/// The words of an answer, unless they are none.
fn heard(a: &Answer) -> String {
    let t = a.text.trim();
    let low = t.to_lowercase();
    // The thresholds of openai/whisper: no speech, and unsure of the words.
    let silence = a.no_speech > 0.6 && a.sure < -1.0;
    // A credit is a whole answer: one who talks of subtitles says more.
    let credit = t.split_whitespace().count() <= 12 && CREDITS.iter().any(|c| low.contains(c));
    if silence || credit || !t.chars().any(char::is_alphanumeric) { String::new() } else { t.to_string() }
}

// ---------- while one speaks ----------

/// The words so far, from a thread of its own: the microphone never waits.
pub struct Partials {
    ask: mpsc::Sender<Vec<i16>>,
    words: mpsc::Receiver<String>,
    thread: std::thread::JoinHandle<()>,
    /// Samples of the last request, and whether it is being answered.
    sent: usize,
    busy: bool,
    /// How long the last one took.
    took: Arc<Mutex<Duration>>,
}

/// The first request after a second of speech, the next ones after each half.
const FIRST: usize = crate::engine::RATE as usize;
const MORE: usize = FIRST / 2;
/// Slower than this, the utterance at the end would wait too long behind one.
const TOO_SLOW: Duration = Duration::from_millis(1500);

impl Partials {
    pub fn new(p: Arc<Mutex<Option<Process>>>, iso: &'static str) -> Partials {
        let (ask, asked) = mpsc::channel::<Vec<i16>>();
        let (tell, words) = mpsc::channel();
        let took = Arc::new(Mutex::new(Duration::ZERO));
        let t = took.clone();
        let thread = std::thread::spawn(move || {
            for samples in asked {
                let start = Instant::now();
                let mut g = p.lock().unwrap_or_else(|e| e.into_inner());
                let text = g.as_mut().and_then(|p| p.ask(&samples, iso, 1).ok()).map(|a| heard(&a)).unwrap_or_default();
                drop(g);
                *t.lock().unwrap_or_else(|e| e.into_inner()) = start.elapsed();
                if tell.send(text).is_err() {
                    break;
                }
            }
        });
        Partials { ask, words, thread, sent: 0, busy: false, took }
    }

    /// Called at each frame with the utterance so far; the new words, if any came.
    pub fn follow(&mut self, utterance: &[i16]) -> Option<String> {
        let came = self.words.try_recv().ok();
        self.busy &= came.is_none();
        let due = utterance.len() >= if self.sent == 0 { FIRST } else { self.sent + MORE };
        if due && !self.busy && *self.took.lock().unwrap_or_else(|e| e.into_inner()) < TOO_SLOW {
            self.busy = self.ask.send(utterance.to_vec()).is_ok();
            self.sent = utterance.len();
        }
        came.filter(|t| !t.is_empty())
    }

    /// Waits for the one being answered.
    pub fn end(self) {
        drop(self.ask);
        let _ = self.thread.join();
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// The helper's place taken by a script: it answers every request with what
    /// it was asked (`it 5 48000`), as the helper would.
    pub const STAND_IN: &str = r#"#!/usr/bin/env python3
import sys
i, o = sys.stdin.buffer, sys.stdout.buffer
o.write(b"ready\n"); o.flush()
while True:
    l = i.readline()
    if not l: break
    lang, beam, n = l.decode().split()
    d = i.read(int(n) * 2)
    if lang == "xx": o.write(b"error no such language\n")
    else:
        t = (" %s %s %s" % (lang, beam, n)).encode()
        quiet = 0.9 if not any(d) else 0.1
        o.write(b"ok %d %.3f %.3f %s\n" % (len(t), quiet, -1.5 if quiet > 0.5 else -0.2, lang.encode()) + t)
    o.flush()
"#;

    fn stand_in() -> Option<Process> {
        let mut cmd = Command::new("python3");
        cmd.arg("-c").arg(STAND_IN);
        Process::spawn(cmd, "tiny").ok()
    }

    #[test]
    fn every_file_is_pinned() {
        for m in &MODELS {
            assert!(m.files.iter().all(|f| f.2.len() == 64 && f.1 > 1000));
            assert!(m.url("model.bin").starts_with("https://huggingface.co/Systran/faster-whisper-") && m.revision.len() == 40);
        }
        assert_eq!(MODELS[0].size() >> 20, 72);
        assert!(HELPER_ZIP_SIZE > 1_000_000 && HELPER_ZIP_SHA256.len() == 64);
        assert!(HELPER_URL.is_none_or(|u| u.contains(&format!("{HELPER_NAME}-{HELPER_VERSION}-"))));
        assert!(crate::lang::LANGS.iter().filter(|l| speaks(l.code)).count() == 25);
    }

    #[test]
    fn the_model_picked() {
        let tiny_only = |m: &WhisperModel| m.id == "tiny";
        assert_eq!(pick_with("", Tier::Strong, |_| false), None);
        assert_eq!(pick_with("small", Tier::Mid, |_| true).unwrap().id, "small");
        // The chosen one is not there yet: the other listens.
        assert_eq!(pick_with("small", Tier::Mid, tiny_only).unwrap().id, "tiny");
        assert_eq!(pick_with("", Tier::Mid, |_| true).unwrap().id, "tiny");
        assert_eq!(pick_with("", Tier::Strong, |_| true).unwrap().id, "small");
    }

    #[test]
    fn the_helper_is_asked_and_answers() {
        let Some(mut p) = stand_in() else { return };
        let go = AtomicBool::new(false);
        let loud = vec![900i16; 48_000];
        assert_eq!(p.transcribe(&loud, "it", &go).unwrap(), "it 5 48000");
        assert_eq!(p.transcribe(&loud, "", &go).unwrap(), "- 5 48000");
        // Silence has no words, whatever the model says.
        assert_eq!(p.transcribe(&[0; 16_000], "it", &go).unwrap(), "");
        assert!(p.transcribe(&loud, "xx", &go).unwrap_err().contains("no such language"));
        assert_eq!(p.transcribe(&loud, "it", &AtomicBool::new(true)).unwrap_err(), "");
        // One that ended says so, and does not hang.
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg("echo ready");
        let mut gone = Process::spawn(cmd, "tiny").unwrap();
        assert!(gone.transcribe(&loud, "it", &go).is_err());
        assert!(Process::spawn(Command::new("true"), "tiny").is_err());
    }

    #[test]
    fn a_long_sound_is_cut_where_it_is_quiet() {
        let mut s = vec![5000i16; WINDOW + WINDOW / 2];
        let quiet = WINDOW - 32_000;
        s[quiet - 4000..quiet + 4000].fill(0);
        let w = windows(&s);
        assert_eq!(w.len(), 2);
        assert!(w[0].len().abs_diff(quiet) < 4000 && w.iter().map(|w| w.len()).sum::<usize>() == s.len());
        assert!(windows(&vec![1; WINDOW * 5]).iter().all(|w| w.len() <= WINDOW));
        assert!(windows(&[]).is_empty() && windows(&s[..WINDOW]).len() == 1);
    }

    #[test]
    fn invented_words_are_dropped() {
        let a = |text: &str, no_speech, sure| heard(&Answer { text: text.into(), no_speech, sure });
        assert_eq!(a(" Apri il calendario.", 0.1, -0.3), "Apri il calendario.");
        assert_eq!(a(" Sottotitoli e revisione a cura di QTSS", 0.2, -0.3), "");
        assert_eq!(a(" Cerca un film con i sottotitoli", 0.1, -0.3), "Cerca un film con i sottotitoli");
        assert_eq!(a(" Grazie.", 0.8, -1.4), "");
        // Quiet but sure: it was said.
        assert_eq!(a(" Grazie.", 0.8, -0.3), "Grazie.");
        assert_eq!(a(" ...", 0.1, -0.3), "");
    }

    #[test]
    fn words_come_while_one_speaks() {
        let Some(p) = stand_in() else { return };
        let mut f = Partials::new(Arc::new(Mutex::new(Some(p))), "it");
        let said = vec![900i16; 40_000];
        assert_eq!(f.follow(&said[..FIRST - 1]), None);
        assert!(!f.busy);
        f.follow(&said[..FIRST]);
        let end = Instant::now() + Duration::from_secs(10);
        let words = loop {
            if let Some(w) = f.follow(&said[..FIRST]) {
                break w;
            }
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(words, "it 1 16000");
        // Nothing new was said: nothing is asked.
        assert!(!f.busy);
        f.follow(&said[..FIRST + MORE]);
        assert!(f.busy);
        f.end();
    }
}
