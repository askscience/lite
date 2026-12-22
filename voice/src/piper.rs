//! Piper: neural text to speech (VITS voices in ONNX format), offered beside
//! eSpeak NG on machines where it runs well.
//!
//! How it is put together, so `lite-voice` stays light when Piper is unused:
//!
//! - **Phonemes here.** Piper's voices are trained on eSpeak NG's IPA
//!   phonemes; lite-voice already links eSpeak NG, so [`crate::espeak`]
//!   phonemizes and [`ids`] maps the phonemes to the voice's ids (the rules
//!   of piper-phonemize: NFD, `^` and `$` around each sentence, the pad id
//!   between phonemes, punctuation from the clause terminator).
//! - **The model in a helper.** `lite-voice-piper` (voice/native/piper.sh)
//!   is ONNX Runtime and a page of C, a static musl binary: the same file on
//!   every distribution. It is found installed by a package, or downloaded
//!   once (pinned by size and SHA-256, [`HELPER`]) into the user's data
//!   folder the first time a voice is downloaded. lite-voice starts it with
//!   the voice's model on the first sentence and stops it after the idle time
//!   (its whole memory goes back to the system with it).
//! - **A load in about a second.** Right after a voice is downloaded the
//!   helper optimizes its graph once, for this machine, into ONNX Runtime's
//!   own format beside the model ([`prepare`]); later starts load that file
//!   with the optimizer off and the weights read from the mapped file. On the
//!   netbook a voice loads in 1.0 s instead of 20 s (the rest of those 20 s
//!   was ONNX Runtime's memory planner, patched in voice/native/piper).
//! - **Voices on demand.** From the official source (rhasspy/piper-voices on
//!   Hugging Face) at a pinned revision, checked against the pinned size and
//!   SHA-256 while they arrive ([`crate::piper_voices`]), into
//!   `~/.local/share/lite/voice/piper/<voice>/`. Never in a package.
//!
//! Which tiers: x_low and low voices run at about real time on the netbook
//! (offered there with a "slow on this machine" note, eSpeak NG stays the
//! default); every quality but high suits mid machines; strong and GPU
//! machines get all of them. See `docs/voice.md`.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use lite_hw::Tier;
use unicode_normalization::UnicodeNormalization;

use crate::models;
pub use crate::piper_voices::{REVISION, VOICES};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Quality {
    /// 16 kHz, about 20 MB.
    XLow,
    /// 16 kHz, about 60 MB.
    Low,
    /// 22 kHz, about 60 MB.
    Medium,
    /// 22 kHz, about 110 MB.
    High,
}

impl Quality {
    pub fn name(self) -> &'static str {
        match self {
            Quality::XLow => "x_low",
            Quality::Low => "low",
            Quality::Medium => "medium",
            Quality::High => "high",
        }
    }
}

/// One voice of the official source, pinned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PiperVoice {
    /// Lite's language code, `it`.
    pub lang: &'static str,
    /// `it_IT-paola-medium`.
    pub key: &'static str,
    /// The model's path in the repository.
    pub path: &'static str,
    pub quality: Quality,
    /// Samples per second of its sound.
    pub rate: u32,
    pub speakers: u32,
    pub size: u64,
    pub sha256: &'static str,
    /// The `.onnx.json` beside it.
    pub json_size: u64,
    pub json_sha256: &'static str,
}

#[allow(clippy::too_many_arguments)]
pub(crate) const fn v(lang: &'static str, key: &'static str, path: &'static str, quality: Quality, rate: u32, speakers: u32, size: u64, sha256: &'static str, json_size: u64, json_sha256: &'static str) -> PiperVoice {
    PiperVoice { lang, key, path, quality, rate, speakers, size, sha256, json_size, json_sha256 }
}

impl PiperVoice {
    pub fn url(&self) -> String {
        format!("https://huggingface.co/rhasspy/piper-voices/resolve/{REVISION}/{}", self.path)
    }
    pub fn json_url(&self) -> String {
        format!("{}.json", self.url())
    }
    /// The speaker's name, `paola`.
    pub fn speaker(&self) -> &'static str {
        self.key.split('-').nth(1).unwrap_or(self.key)
    }
    /// The language and region, `it_IT`.
    pub fn region(&self) -> &'static str {
        self.key.split('-').next().unwrap_or("")
    }
    /// About how much RAM the helper takes with it loaded, in MiB
    /// (measured: the x_low Italian voice about 217 MB on the netbook).
    pub fn ram_mib(&self) -> u32 {
        (self.size >> 20) as u32 * 2 + 160
    }
}

/// How well a quality runs on a tier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Suit {
    Good,
    /// Offered with a note: about real time or slower (the netbook).
    Slow,
    /// Not offered.
    No,
}

impl Suit {
    pub fn name(self) -> &'static str {
        match self {
            Suit::Good => "good",
            Suit::Slow => "slow",
            Suit::No => "no",
        }
    }
}

pub fn suits(q: Quality, tier: Tier) -> Suit {
    match tier {
        // Measured on the Atom N2600: x_low 1.1-1.45 times real time, medium 1.9.
        Tier::Minimal if q <= Quality::Low => Suit::Slow,
        Tier::Minimal => Suit::No,
        Tier::Mid if q <= Quality::Medium => Suit::Good,
        Tier::Mid => Suit::No,
        Tier::Strong | Tier::Gpu => Suit::Good,
    }
}

/// The voices of a language, in the catalogue's order.
pub fn voices_for(lang: &str) -> impl Iterator<Item = &'static PiperVoice> + '_ {
    VOICES.iter().filter(move |v| v.lang == lang)
}

pub fn find(key: &str) -> Option<&'static PiperVoice> {
    VOICES.iter().find(|v| v.key == key)
}

// ---------- on disk ----------

const COMPLETE: &str = ".complete";

pub fn root() -> PathBuf {
    crate::paths::data_dir().join("piper")
}

pub fn dir_of(v: &PiperVoice) -> PathBuf {
    root().join(v.key)
}

pub fn model_path(v: &PiperVoice) -> PathBuf {
    dir_of(v).join(format!("{}.onnx", v.key))
}

pub fn config_path(v: &PiperVoice) -> PathBuf {
    dir_of(v).join(format!("{}.onnx.json", v.key))
}

pub fn installed(v: &PiperVoice) -> bool {
    dir_of(v).join(COMPLETE).is_file()
}

/// The voice's graph as the helper optimized it for this machine.
pub fn optimized_path(v: &PiperVoice) -> PathBuf {
    dir_of(v).join(format!("{}.ort", v.key))
}

/// What the optimized graph holds to: the helper that wrote it and this CPU
/// (at the "all" level ONNX Runtime fits the graph's layout to the CPU).
fn stamp_path(v: &PiperVoice) -> PathBuf {
    dir_of(v).join(".ort-stamp")
}

/// The helper's identity (size and time of its file) and the CPU's.
pub fn stamp(helper: &Path) -> String {
    let (size, mtime) = std::fs::metadata(helper)
        .map(|m| (m.len(), m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0)))
        .unwrap_or((0, 0));
    let cpu = &lite_hw::machine().cpu;
    format!("helper {size} {mtime}\ncpu {} {:?}\n", cpu.model, cpu.flags)
}

/// The model the helper should load: the optimized graph when it was made
/// by this helper on this machine, else the voice's `.onnx`.
pub fn load_path(v: &PiperVoice, helper: &Path) -> PathBuf {
    if is_prepared(v, helper) { optimized_path(v) } else { model_path(v) }
}

pub fn is_prepared(v: &PiperVoice, helper: &Path) -> bool {
    optimized_path(v).is_file() && std::fs::read_to_string(stamp_path(v)).is_ok_and(|s| s == stamp(helper))
}

/// Drops the optimized graph (stale, or it failed to load).
pub fn unprepare(v: &PiperVoice) {
    let _ = std::fs::remove_file(stamp_path(v));
    let _ = std::fs::remove_file(optimized_path(v));
}

/// Seconds the helper takes to optimize a voice, roughly, by tier (3.4 to
/// 3.7 s for an x_low voice on the netbook, the minimal tier): for the progress.
fn prepare_secs(tier: Tier) -> f32 {
    match tier {
        Tier::Minimal => 4.0,
        Tier::Mid => 3.0,
        Tier::Strong | Tier::Gpu => 1.5,
    }
}

/// Optimizes `v`'s graph for this machine (`lite-voice-piper --optimize`)
/// into [`optimized_path`]; `progress(0..=1)` estimated from the time it
/// takes. `nice` runs it at the lowest priority (in the background).
pub fn prepare(v: &PiperVoice, helper: &Path, stop: &AtomicBool, nice: bool, progress: impl FnMut(f32)) -> Result<(), String> {
    let tmp = dir_of(v).join(format!(".{}.ort.part", v.key));
    unprepare(v);
    let _ = std::fs::remove_file(&tmp);
    optimize(helper, &model_path(v), &tmp, prepare_secs(lite_hw::machine().tier), stop, nice, progress)?;
    std::fs::rename(&tmp, optimized_path(v)).map_err(|e| e.to_string())?;
    std::fs::write(stamp_path(v), stamp(helper)).map_err(|e| e.to_string())?;
    Ok(())
}

/// `helper --optimize model out`, its progress guessed from `expect` seconds.
fn optimize(helper: &Path, model: &Path, tmp: &Path, expect: f32, stop: &AtomicBool, nice: bool, mut progress: impl FnMut(f32)) -> Result<(), String> {
    let mut cmd = Command::new(helper);
    cmd.arg("--optimize").arg(model).arg(tmp).arg("--threads").arg(threads().to_string());
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::inherit());
    use std::os::unix::process::CommandExt;
    // SAFETY: prctl and setpriority are async-signal-safe and only change
    // the child: it ends with the thread that waits for it (a command line
    // that exits leaves no helper behind), and in the background it runs
    // at the lowest priority.
    unsafe {
        cmd.pre_exec(move || {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            if nice {
                libc::setpriority(libc::PRIO_PROCESS, 0, 19);
            }
            Ok(())
        });
    }
    let mut child = cmd.spawn().map_err(|e| format!("Piper engine: {e}"))?;
    let start = Instant::now();
    let status = loop {
        if stop.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_file(tmp);
            return Err("cancelled".into());
        }
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                // 63 % at the expected time, toward the end without reaching it.
                let t = start.elapsed().as_secs_f32() / expect;
                progress((1.0 - (-t).exp()).min(0.95));
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => return Err(format!("Piper engine: {e}")),
        }
    };
    let mut said = String::new();
    if let Some(mut o) = child.stdout.take() {
        let _ = o.read_to_string(&mut said);
    }
    if !status.success() || !tmp.is_file() {
        let _ = std::fs::remove_file(tmp);
        let why = said.lines().next().unwrap_or("").strip_prefix("error ").unwrap_or("could not optimize the voice").to_string();
        return Err(format!("Piper engine: {why}"));
    }
    progress(1.0);
    Ok(())
}

/// The helper's threads: every logical processor up to four (on the
/// netbook's two hyper-threaded cores four threads synthesize 1.4 times
/// faster than two).
pub fn threads() -> usize {
    lite_hw::machine().cpu.threads.clamp(1, 4)
}

/// The helper download for this machine's architecture.
#[derive(Clone, Copy, Debug)]
pub struct Helper {
    pub version: u32,
    pub url: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

/// lite-voice-piper as voice/native/piper.sh builds it (kept as the asset of
/// the `piper-helper-<version>` release), published beside Lite's packages.
/// x86-64 only for now:
/// elsewhere Piper is offered only when a package installed the helper.
#[cfg(target_arch = "x86_64")]
pub const HELPER: Option<Helper> = Some(Helper {
    version: 2,
    url: "https://askscience.github.io/lite-packages/voice/lite-voice-piper-2-x86_64-musl.zip",
    size: HELPER_ZIP_SIZE,
    sha256: HELPER_ZIP_SHA256,
});
#[cfg(not(target_arch = "x86_64"))]
pub const HELPER: Option<Helper> = None;

// The pins of the build in voice/native/piper.sh's output (its .sha256).
#[cfg(target_arch = "x86_64")]
const HELPER_ZIP_SIZE: u64 = 6_749_412;
#[cfg(target_arch = "x86_64")]
const HELPER_ZIP_SHA256: &str = "85466f0406122f8ad99a6bab1736916a3896c1a439957b6fd69997685b2f544f";

const HELPER_NAME: &str = "lite-voice-piper";

/// Where a downloaded helper goes: `<data>/bin/lite-voice-piper-<version>/`.
fn downloaded_dir(version: u32) -> PathBuf {
    crate::paths::data_dir().join("bin").join(format!("{HELPER_NAME}-{version}"))
}

/// The helper: `LITE_VOICE_PIPER`, else a packaged one next to this binary
/// (`<prefix>/lib/lite/lite-voice-piper`) or in the usual prefixes, else
/// the one downloaded into the data folder.
pub fn helper_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("LITE_VOICE_PIPER") {
        return Some(PathBuf::from(p)).filter(|p| p.is_file());
    }
    let mut c: Vec<PathBuf> = Vec::new();
    if let Some(prefix) = std::env::current_exe().ok().and_then(|e| e.parent()?.parent().map(|p| p.to_path_buf())) {
        c.push(prefix.join("lib/lite").join(HELPER_NAME));
    }
    c.push(PathBuf::from("/usr/lib/lite").join(HELPER_NAME));
    c.push(PathBuf::from("/usr/local/lib/lite").join(HELPER_NAME));
    if let Some(h) = HELPER {
        let d = downloaded_dir(h.version);
        if d.join(COMPLETE).is_file() {
            c.push(d.join(HELPER_NAME));
        }
    }
    c.into_iter().find(|p| p.is_file())
}

/// A helper an earlier lite-voice downloaded: it still speaks (its voices
/// load slowly) until the current one replaces it.
fn old_helpers() -> Vec<PathBuf> {
    let Some(h) = HELPER else { return Vec::new() };
    (1..h.version).rev().map(downloaded_dir).filter(|d| d.join(COMPLETE).is_file()).collect()
}

/// The helper to speak with: the current one, else an older download.
pub fn speaking_helper() -> Option<PathBuf> {
    helper_path().or_else(|| old_helpers().first().map(|d| d.join(HELPER_NAME)))
}

/// Piper can run here: a helper is installed or can be downloaded.
pub fn available() -> bool {
    speaking_helper().is_some() || HELPER.is_some_and(|h| h.size > 0)
}

/// Bytes still to download for `v`: the voice and, the first time, the helper.
pub fn download_size(v: &PiperVoice) -> u64 {
    let helper = if helper_path().is_some() { 0 } else { HELPER.map(|h| h.size).unwrap_or(0) };
    let voice = if installed(v) { 0 } else { v.size + v.json_size };
    voice + helper
}

/// Downloads the current helper (checked against its pins); the older
/// downloads go.
fn fetch_helper(stop: &AtomicBool, mut progress: impl FnMut(u64)) -> Result<PathBuf, String> {
    let h = HELPER.filter(|h| h.size > 0).ok_or("no Piper engine for this machine")?;
    let dir = downloaded_dir(h.version);
    let parent = dir.parent().expect("bin dir").to_path_buf();
    std::fs::create_dir_all(&parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    let zip = parent.join(format!(".{HELPER_NAME}-{}.zip.part", h.version));
    let r = models::fetch(h.url, h.size, h.sha256, &zip, stop, |d, _| progress(d))
        .and_then(|_| models::unpack(&zip, &parent, &format!("{HELPER_NAME}-{}", h.version), stop));
    let _ = std::fs::remove_file(&zip);
    let dir = r?;
    let bin = dir.join(HELPER_NAME);
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    for old in old_helpers() {
        let _ = std::fs::remove_dir_all(old);
    }
    Ok(bin)
}

/// Downloads `v` (and the helper when none is installed), checked against
/// the pins, then optimizes its graph for this machine ([`prepare`]);
/// `progress(done, total)` over all of it (the optimization counts as a
/// tenth of the voice's bytes).
pub fn download(v: &PiperVoice, stop: &AtomicBool, mut progress: impl FnMut(u64, u64)) -> Result<PathBuf, String> {
    let prep = (v.size / 9).max(1);
    let total = download_size(v) + prep;
    let mut base = 0u64;
    let helper = match helper_path() {
        Some(p) => p,
        None => {
            let p = fetch_helper(stop, |d| progress(base + d, total))?;
            base += HELPER.map(|h| h.size).unwrap_or(0);
            p
        }
    };
    if !installed(v) {
        let root = root();
        let tmp = root.join(format!(".{}.part", v.key));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
        if let Some(free) = models::free_space(&root) {
            // The optimized graph takes about as much again as the model.
            if free < 2 * v.size + v.json_size + (16 << 20) {
                let _ = std::fs::remove_dir_all(&tmp);
                return Err(format!("not enough space: {} MB needed, {} MB free", ((2 * v.size) >> 20) + 16, free >> 20));
            }
        }
        let r = (|| {
            let json = tmp.join(format!("{}.onnx.json", v.key));
            models::fetch(&v.json_url(), v.json_size, v.json_sha256, &json, stop, |d, _| progress(base + d, total))?;
            base += v.json_size;
            let onnx = tmp.join(format!("{}.onnx", v.key));
            models::fetch(&v.url(), v.size, v.sha256, &onnx, stop, |d, _| progress(base + d, total))?;
            std::fs::write(tmp.join(COMPLETE), b"").map_err(|e| e.to_string())?;
            let dest = dir_of(v);
            let _ = std::fs::remove_dir_all(&dest);
            std::fs::rename(&tmp, &dest).map_err(|e| e.to_string())?;
            Ok::<(), String>(())
        })();
        let _ = std::fs::remove_dir_all(&tmp);
        r?;
    }
    let base = total - prep;
    if !is_prepared(v, &helper) {
        // Without it the voice still speaks, only slower to load: it is
        // tried again in the background on its first use.
        if let Err(e) = prepare(v, &helper, stop, false, |f| progress(base + (f * prep as f32) as u64, total)) {
            if stop.load(Ordering::Relaxed) {
                return Err(e);
            }
            eprintln!("lite-voice: {}: {e}", v.key);
        }
    }
    progress(total, total);
    Ok(dir_of(v))
}

static PREPARING: AtomicBool = AtomicBool::new(false);

/// Optimizes `v` at the lowest priority on a thread of its own (a voice
/// downloaded before optimized graphs, or whose graph went stale): its next
/// start loads fast. The current helper is fetched first when only an
/// older one is on disk (that one cannot optimize). One at a time.
pub fn prepare_in_background(v: &'static PiperVoice) {
    if PREPARING.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        let never = AtomicBool::new(false);
        let helper = match helper_path() {
            Some(p) => Ok(p),
            None if HELPER.is_some_and(|h| h.size > 0) => fetch_helper(&never, |_| {}),
            None => Err("no Piper engine".into()),
        };
        match helper.and_then(|h| if is_prepared(v, &h) { Ok(()) } else { prepare(v, &h, &never, true, |_| {}) }) {
            Ok(()) => {}
            Err(e) => eprintln!("lite-voice: {}: {e}", v.key),
        }
        PREPARING.store(false, Ordering::SeqCst);
    });
}

/// Removes a voice; the downloaded helper goes with the last one.
pub fn remove(v: &PiperVoice) -> std::io::Result<()> {
    let d = dir_of(v);
    if d.exists() {
        std::fs::remove_dir_all(d)?;
    }
    if !VOICES.iter().any(installed) {
        if let Some(h) = HELPER {
            for version in 1..=h.version {
                let d = downloaded_dir(version);
                if d.exists() {
                    std::fs::remove_dir_all(d)?;
                }
            }
        }
    }
    Ok(())
}

/// The voice to speak `lang` with: the chosen one when it is downloaded and
/// of this language, else the best downloaded one this tier runs well, else
/// any downloaded one the tier allows.
pub fn pick(chosen: &str, lang: &str, tier: Tier) -> Option<&'static PiperVoice> {
    pick_with(chosen, lang, tier, installed)
}

pub fn pick_with(chosen: &str, lang: &str, tier: Tier, on_disk: impl Fn(&PiperVoice) -> bool) -> Option<&'static PiperVoice> {
    if let Some(v) = find(chosen).filter(|v| v.lang == lang && on_disk(v)) {
        return Some(v);
    }
    let mut ok: Vec<&'static PiperVoice> = voices_for(lang).filter(|v| on_disk(v) && suits(v.quality, tier) != Suit::No).collect();
    ok.sort_by_key(|v| (suits(v.quality, tier) == Suit::Good, v.quality));
    ok.last().copied()
}

// ---------- a voice's settings ----------

/// What the `.onnx.json` beside a model says.
#[derive(Clone, Debug, PartialEq)]
pub struct VoiceConfig {
    pub rate: u32,
    /// The eSpeak NG voice that phonemizes for it (`it`, `en-us`).
    pub espeak: String,
    pub ids: HashMap<String, Vec<i64>>,
    pub noise_scale: f32,
    pub length_scale: f32,
    pub noise_w: f32,
    /// Seconds of silence after each sentence.
    pub sentence_silence: f32,
    pub speakers: u32,
}

impl VoiceConfig {
    pub fn parse(json: &[u8]) -> Result<VoiceConfig, String> {
        let j: serde_json::Value = serde_json::from_slice(json).map_err(|e| format!("voice settings: {e}"))?;
        let ids: HashMap<String, Vec<i64>> = serde_json::from_value(j["phoneme_id_map"].clone()).map_err(|e| format!("phoneme_id_map: {e}"))?;
        for k in ["^", "$", "_"] {
            if !ids.contains_key(k) {
                return Err(format!("phoneme_id_map has no {k}"));
            }
        }
        let inf = &j["inference"];
        let f = |v: &serde_json::Value, d: f32| v.as_f64().map(|x| x as f32).unwrap_or(d);
        Ok(VoiceConfig {
            rate: j["audio"]["sample_rate"].as_u64().unwrap_or(22_050) as u32,
            espeak: j["espeak"]["voice"].as_str().unwrap_or("en-us").to_string(),
            ids,
            noise_scale: f(&inf["noise_scale"], 0.667),
            length_scale: f(&inf["length_scale"], 1.0),
            noise_w: f(&inf["noise_w"], 0.8),
            sentence_silence: f(&inf["sentence_silence"], 0.2),
            speakers: j["num_speakers"].as_u64().unwrap_or(1) as u32,
        })
    }

    pub fn load(v: &PiperVoice) -> Result<VoiceConfig, String> {
        VoiceConfig::parse(&std::fs::read(config_path(v)).map_err(|e| format!("{}: {e}", v.key))?)
    }
}

// ---------- phonemes to ids ----------

/// One clause from eSpeak NG: its IPA phonemes and the punctuation that
/// ended it (`.`, `?`, `!`, `,`, `:`, `;`, or none at the end of the text).
#[derive(Clone, Debug, PartialEq)]
pub struct Clause {
    pub phonemes: String,
    pub end: Option<char>,
}

/// Is this clause the end of a sentence?
fn ends_sentence(end: Option<char>) -> bool {
    matches!(end, None | Some('.') | Some('?') | Some('!'))
}

/// The ids of each sentence in `clauses` (piper-phonemize's rules): the
/// phonemes decomposed (NFD) one code point each, `^` first and `$` last,
/// the pad `_` after every symbol; a sentence ends at `.`, `?`, `!` or the
/// end, and `,`, `:` and `;` are spoken as themselves and a space.
/// Phonemes the voice does not know are skipped.
pub fn ids(clauses: &[Clause], map: &HashMap<String, Vec<i64>>) -> Vec<Vec<i64>> {
    let pad = map.get("_").cloned().unwrap_or_default();
    let mut out = Vec::new();
    let mut cur: Vec<i64> = Vec::new();
    let mut buf = [0u8; 4];
    let push = |cur: &mut Vec<i64>, s: &str| {
        if let Some(id) = map.get(s) {
            if cur.is_empty() {
                cur.extend_from_slice(&map["^"]);
                cur.extend_from_slice(&pad);
            }
            cur.extend_from_slice(id);
            cur.extend_from_slice(&pad);
        }
    };
    for c in clauses {
        for ch in c.phonemes.nfd() {
            push(&mut cur, ch.encode_utf8(&mut buf));
        }
        match c.end {
            Some(p @ ('.' | '?' | '!')) => push(&mut cur, p.encode_utf8(&mut buf)),
            Some(p @ (',' | ':' | ';')) => {
                push(&mut cur, p.encode_utf8(&mut buf));
                push(&mut cur, " ");
            }
            _ => {}
        }
        if ends_sentence(c.end) && !cur.is_empty() {
            cur.extend_from_slice(&map["$"]);
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        cur.extend_from_slice(&map["$"]);
        out.push(cur);
    }
    out
}

/// The model's sound as 16-bit samples (Piper's scaling: the loudest sample
/// at full scale, at most 100 times louder), then `silence` samples of quiet.
pub fn to_pcm(samples: &[f32], silence: usize) -> Vec<i16> {
    let peak = samples.iter().fold(0f32, |m, s| m.max(s.abs())).max(0.01);
    let k = 32_767.0 / peak;
    let mut out: Vec<i16> = Vec::with_capacity(samples.len() + silence);
    out.extend(samples.iter().map(|s| (s * k).clamp(-32_768.0, 32_767.0) as i16));
    out.resize(out.len() + silence, 0);
    out
}

// ---------- the helper process ----------

/// A request to the helper (the format in voice/native/piper/lite-voice-piper.c).
pub fn encode(ids: &[i64], scales: [f32; 3], speaker: i64, out: &mut Vec<u8>) {
    out.clear();
    out.extend_from_slice(&(ids.len() as u32).to_le_bytes());
    for s in scales {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out.extend_from_slice(&speaker.to_le_bytes());
    for i in ids {
        out.extend_from_slice(&i.to_le_bytes());
    }
}

/// The helper's answer: samples, or its error.
pub fn decode(r: &mut impl Read) -> Result<Vec<f32>, String> {
    let mut b4 = [0u8; 4];
    r.read_exact(&mut b4).map_err(|e| format!("Piper engine: {e}"))?;
    let n = i32::from_le_bytes(b4);
    if n < 0 {
        r.read_exact(&mut b4).map_err(|e| format!("Piper engine: {e}"))?;
        let len = u32::from_le_bytes(b4).min(4096) as usize;
        let mut msg = vec![0u8; len];
        r.read_exact(&mut msg).map_err(|e| format!("Piper engine: {e}"))?;
        return Err(format!("Piper engine: {}", String::from_utf8_lossy(&msg)));
    }
    let mut bytes = vec![0u8; n as usize * 4];
    r.read_exact(&mut bytes).map_err(|e| format!("Piper engine: {e}"))?;
    Ok(bytes.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect())
}

/// A running helper with one voice loaded.
pub struct Process {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    req: Vec<u8>,
}

impl Process {
    /// Starts `helper` with `model` and waits until the model is loaded.
    pub fn start(helper: &Path, model: &Path, threads: usize, arena: bool) -> Result<Process, String> {
        let mut cmd = Command::new(helper);
        cmd.arg(model).arg("--threads").arg(threads.max(1).to_string());
        if !arena {
            cmd.arg("--no-arena");
        }
        Process::spawn(cmd)
    }

    /// Starts `cmd` (a helper, or a stand-in in tests) and waits for `ready`.
    pub fn spawn(mut cmd: Command) -> Result<Process, String> {
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().map_err(|e| format!("Piper engine: {e}"))?;
        let stdin = child.stdin.take().expect("stdin");
        let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));
        let mut line = String::new();
        let r = stdout.read_line(&mut line);
        let line = line.trim_end();
        if r.is_err() || line != "ready" {
            let _ = child.kill();
            let _ = child.wait();
            let why = line.strip_prefix("error ").unwrap_or(if line.is_empty() { "did not start" } else { line });
            return Err(format!("Piper engine: {why}"));
        }
        Ok(Process { child, stdin, stdout, req: Vec::new() })
    }

    /// The model's sound for one sentence's ids.
    pub fn run(&mut self, ids: &[i64], scales: [f32; 3], speaker: i64) -> Result<Vec<f32>, String> {
        encode(ids, scales, speaker, &mut self.req);
        self.stdin.write_all(&self.req).and_then(|_| self.stdin.flush()).map_err(|e| format!("Piper engine: {e}"))?;
        decode(&mut self.stdout)
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // Closing its input ends it; a helper stuck in a long sentence is killed.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map() -> HashMap<String, Vec<i64>> {
        let mut m = HashMap::new();
        for (k, v) in [("_", 0), ("^", 1), ("$", 2), (" ", 3), (".", 10), (",", 11), ("?", 12), ("a", 20), ("b", 21), ("c", 22), ("\u{327}", 23), ("ˈ", 24)] {
            m.insert(k.to_string(), vec![v]);
        }
        m
    }

    #[test]
    fn every_voice_is_pinned() {
        assert!(VOICES.len() > 40);
        for v in VOICES.iter() {
            assert_eq!(v.sha256.len(), 64, "{}", v.key);
            assert!(v.sha256.bytes().all(|b| b.is_ascii_hexdigit()));
            assert_eq!(v.json_sha256.len(), 64);
            assert!(v.size > 10_000_000 && v.json_size > 1000, "{}", v.key);
            assert!(crate::lang::find(v.lang).is_some(), "{}", v.key);
            assert!(v.path.ends_with(&format!("{}.onnx", v.key)));
            assert!(v.url().starts_with("https://huggingface.co/rhasspy/piper-voices/resolve/"));
            assert!(v.key.contains(v.quality.name()));
        }
        let it: Vec<_> = voices_for("it").map(|v| v.key).collect();
        assert!(it.contains(&"it_IT-paola-medium") && it.contains(&"it_IT-riccardo-x_low"));
        assert_eq!(find("it_IT-riccardo-x_low").unwrap().speaker(), "riccardo");
        assert_eq!(find("it_IT-riccardo-x_low").unwrap().region(), "it_IT");
    }

    /// `--optimize` through a stand-in helper (sh): the file, the progress, the errors.
    #[test]
    fn a_voice_is_optimized_by_the_helper() {
        let dir = std::env::temp_dir().join(format!("lite-voice-optimize-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let helper = dir.join("helper");
        std::fs::write(&helper, "#!/bin/sh\n[ \"$1\" = --optimize ] || exit 2\nsleep 0.3\ncp \"$2\" \"$3\" && echo ready\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
        let model = dir.join("v.onnx");
        std::fs::write(&model, b"graph").unwrap();
        let out = dir.join("v.ort.part");
        let mut seen = Vec::new();
        optimize(&helper, &model, &out, 0.2, &AtomicBool::new(false), true, |f| seen.push(f)).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), b"graph");
        assert!(seen.len() >= 2 && seen.windows(2).all(|w| w[0] <= w[1]) && seen.last() == Some(&1.0), "{seen:?}");
        assert!(seen[..seen.len() - 1].iter().all(|f| *f <= 0.95));
        // A helper that fails leaves nothing behind.
        std::fs::write(&helper, "#!/bin/sh\necho 'error model: broken'\nexit 1\n").unwrap();
        let _ = std::fs::remove_file(&out);
        assert!(optimize(&helper, &model, &out, 1.0, &AtomicBool::new(false), false, |_| {}).unwrap_err().contains("broken"));
        assert!(!out.exists());
        // Stopped: killed, nothing left.
        std::fs::write(&helper, "#!/bin/sh\nsleep 5\ncp \"$2\" \"$3\"\n").unwrap();
        assert_eq!(optimize(&helper, &model, &out, 1.0, &AtomicBool::new(true), false, |_| {}).unwrap_err(), "cancelled");
        assert!(!out.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tiers() {
        assert_eq!(suits(Quality::XLow, Tier::Minimal), Suit::Slow);
        assert_eq!(suits(Quality::Medium, Tier::Minimal), Suit::No);
        assert_eq!(suits(Quality::Medium, Tier::Mid), Suit::Good);
        assert_eq!(suits(Quality::High, Tier::Mid), Suit::No);
        assert_eq!(suits(Quality::High, Tier::Strong), Suit::Good);
    }

    #[test]
    fn the_voice_picked() {
        let all = |_: &PiperVoice| true;
        let none = |_: &PiperVoice| false;
        assert!(pick_with("", "it", Tier::Mid, none).is_none());
        // Mid: the best quality that runs well; strong: high too; minimal: x_low or low only.
        assert_eq!(pick_with("", "it", Tier::Mid, all).unwrap().quality, Quality::Medium);
        assert_eq!(pick_with("", "it", Tier::Strong, all).unwrap().key, "it_IT-serena-high");
        assert_eq!(pick_with("", "it", Tier::Minimal, all).unwrap().key, "it_IT-riccardo-x_low");
        // The chosen one wins when it is on disk and of the language.
        assert_eq!(pick_with("it_IT-paola-medium", "it", Tier::Strong, all).unwrap().key, "it_IT-paola-medium");
        assert_eq!(pick_with("de_DE-thorsten-medium", "it", Tier::Mid, all).unwrap().lang, "it");
        assert!(pick_with("", "ga", Tier::Strong, all).is_none());
    }

    #[test]
    fn phonemes_become_ids() {
        let m = map();
        let c = |p: &str, e: Option<char>| Clause { phonemes: p.into(), end: e };
        // "ab, c." then "ç?" (decomposed into c and the cedilla): two sentences.
        let s = ids(&[c("ˈab", Some(',')), c("c", Some('.')), c("ç", Some('?'))], &m);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0], vec![1, 0, 24, 0, 20, 0, 21, 0, 11, 0, 3, 0, 22, 0, 10, 0, 2]);
        assert_eq!(s[1], vec![1, 0, 22, 0, 23, 0, 12, 0, 2]);
        // Unknown phonemes are skipped; the end of the text ends the sentence.
        assert_eq!(ids(&[c("axb", None)], &m), vec![vec![1, 0, 20, 0, 21, 0, 2]]);
        assert!(ids(&[c("xyz", None)], &m).is_empty());
    }

    #[test]
    fn sound_is_scaled_like_piper() {
        let pcm = to_pcm(&[0.5, -0.25, 0.0], 2);
        assert_eq!(pcm, vec![32_767, -16_383, 0, 0, 0]);
        // Near silence is not blown up past 100 times.
        assert_eq!(to_pcm(&[0.001], 0), vec![3276]);
    }

    #[test]
    fn a_voice_config_is_read() {
        let j = br#"{"audio":{"sample_rate":16000},"espeak":{"voice":"it"},"inference":{"noise_scale":0.667,"length_scale":1.1,"noise_w":0.8},
            "num_speakers":1,"phoneme_id_map":{"_":[0],"^":[1],"$":[2],"a":[14]}}"#;
        let c = VoiceConfig::parse(j).unwrap();
        assert_eq!((c.rate, c.espeak.as_str(), c.speakers), (16000, "it", 1));
        assert!((c.length_scale - 1.1).abs() < 1e-6 && (c.sentence_silence - 0.2).abs() < 1e-6);
        assert_eq!(c.ids["a"], vec![14]);
        assert!(VoiceConfig::parse(br#"{"phoneme_id_map":{"a":[1]}}"#).is_err());
    }

    #[test]
    fn requests_and_answers() {
        let mut req = Vec::new();
        encode(&[1, 2], [0.5, 1.0, 0.8], -1, &mut req);
        assert_eq!(req.len(), 4 + 12 + 8 + 16);
        assert_eq!(&req[..4], &2u32.to_le_bytes());
        assert_eq!(&req[16..24], &(-1i64).to_le_bytes());
        let mut ok = Vec::new();
        ok.extend_from_slice(&2i32.to_le_bytes());
        ok.extend_from_slice(&1.0f32.to_le_bytes());
        ok.extend_from_slice(&(-0.5f32).to_le_bytes());
        assert_eq!(decode(&mut &ok[..]).unwrap(), vec![1.0, -0.5]);
        let mut err = Vec::new();
        err.extend_from_slice(&(-1i32).to_le_bytes());
        err.extend_from_slice(&4u32.to_le_bytes());
        err.extend_from_slice(b"oops");
        assert!(decode(&mut &err[..]).unwrap_err().contains("oops"));
        assert!(decode(&mut &[0u8, 1][..]).is_err());
    }

    /// eSpeak NG's clauses and their ends, as Piper needs them.
    #[cfg(feature = "offline")]
    #[test]
    fn espeak_gives_clauses_with_their_punctuation() {
        if !crate::offline::Espeak::available() {
            return;
        }
        let c = crate::offline::Espeak::ipa("Ciao, come stai? Bene. Grazie", "it").unwrap();
        let ends: Vec<Option<char>> = c.iter().map(|c| c.end).collect();
        assert_eq!(ends, vec![Some(','), Some('?'), Some('.'), None], "{c:?}");
        assert!(c.iter().all(|c| !c.phonemes.is_empty()), "{c:?}");
        assert!(c[0].phonemes.contains('ˈ') || c[0].phonemes.contains('a'), "{c:?}");
    }

    /// A stand-in helper (sh): ready, reads one request of two ids (40 bytes),
    /// answers two samples, then waits for its input to close.
    #[test]
    fn a_helper_process_round_trip() {
        let script = r"echo ready; head -c 40 >/dev/null; printf '\002\000\000\000\000\000\200\077\000\000\000\277'; cat >/dev/null";
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(script);
        let mut p = Process::spawn(cmd).unwrap();
        assert_eq!(p.run(&[5, 6], [0.667, 1.0, 0.8], -1).unwrap(), vec![1.0, -0.5]);
        drop(p);
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg("echo 'error model: no such file'");
        assert!(Process::spawn(cmd).err().unwrap().contains("no such file"));
    }
}
