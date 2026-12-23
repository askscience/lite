//! Who listens and who speaks for the editor: the user's choice among the
//! desktop's own voice (`lite-voice`: Vosk, Piper, eSpeak NG), any service
//! saved in Settings › Assistant that speaks OpenAI's audio protocol, a
//! server given by its address, and LiteAura's two sidecars (Whisper,
//! Supertonic). Until the user chooses, it is the desktop's own voice.
//!
//! A key is read from the assistant's settings when a request starts and
//! travels in its header only.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use lite_ai::http::{self, Call};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{voice, Work};
use crate::Result;

/// The desktop's own voice.
pub const LOCAL: &str = "local";
/// The assistant's service in use.
pub const CHAT: &str = "chat";
/// A server of the user's own that speaks OpenAI's audio protocol.
pub const SERVER: &str = "server";
/// LiteAura's Whisper sidecar (`/stt/transcribe`).
pub const WHISPER: &str = "whisper";
/// LiteAura's Supertonic sidecar (`/v1/tts`).
pub const SUPERTONIC: &str = "supertonic";

/// 16 kHz mono: what every recognizer eats.
pub const RATE: u32 = 16_000;
const LARGEST: usize = 256 << 20;

/// A word and when it is said, seconds.
pub type Word = (String, f64, f64);

/// One chosen service.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Service {
    /// `""` (not chosen), one of the names above, or the id of a saved setup
    /// of Settings › Assistant.
    pub id: String,
    /// The address, for a server of the user's own.
    pub url: String,
    pub model: String,
    /// The voice of a lone narrator.
    pub voice: String,
}

/// The editor's two choices, in a small file the window and the assistant's
/// tools share.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub transcribe: Service,
    pub speak: Service,
}

impl Settings {
    /// Until the user chooses here, the desktop's own voice listens and speaks:
    /// the one of Settings > Voice.
    pub fn load(file: &Path) -> Settings {
        let desktop = || Service { id: LOCAL.into(), ..Service::default() };
        std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_else(|| Settings { transcribe: desktop(), speak: desktop() })
    }

    pub fn save(&self, file: &Path) -> std::io::Result<()> {
        if let Some(d) = file.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = file.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, file)
    }
}

impl Service {
    pub fn chosen(&self) -> bool {
        !self.id.is_empty()
    }

    /// Whether requests could be sent as it is written; no choice is fine.
    pub fn check(&self) -> Result<()> {
        if self.chosen() {
            target(self)?;
        }
        Ok(())
    }
}

/// Where the requests of a [`Service`] go.
#[derive(Clone)]
enum Target {
    Local,
    OpenAi { base: String, key: String },
    Whisper(String),
    Supertonic(String),
}

fn target(s: &Service) -> Result<Target> {
    let own = || -> Result<String> {
        let u = lite_ai::config::trim_base(&s.url);
        if !(u.starts_with("http://") || u.starts_with("https://")) {
            return Err("the server's address must start with http:// or https://".into());
        }
        Ok(u)
    };
    Ok(match s.id.as_str() {
        "" => return Err("no service chosen: the user picks one in the Capture editor (Text and AI panels)".into()),
        LOCAL => Target::Local,
        SERVER => Target::OpenAi { base: own()?, key: String::new() },
        WHISPER => Target::Whisper(own()?),
        SUPERTONIC => Target::Supertonic(own()?),
        CHAT => {
            let ep = lite_ai::Config::load().endpoint();
            Target::OpenAi { base: ep.base, key: ep.key }
        }
        id => {
            let ai = lite_ai::Config::load();
            let p = ai.profiles.iter().find(|p| p.id == id).ok_or("that saved service is no longer in Settings › Assistant")?;
            let base = lite_ai::config::trim_base(&p.base_url);
            Target::OpenAi { base: if p.provider == "ollama" { format!("{base}/v1") } else { base }, key: p.api_key.trim().to_string() }
        }
    })
}

/// A request; the service's own message when it refuses.
fn send(method: &str, url: &str, key: &str, body: Option<(&str, &[u8])>, secs: u64) -> std::result::Result<Vec<u8>, (u16, String)> {
    let mut c = Call { body, timeout: Duration::from_secs(secs), max: LARGEST, ..Call::new(method, url) };
    if !key.is_empty() {
        c = c.header("Authorization", &format!("Bearer {key}"));
    }
    let r = http::call(&c).map_err(|e| (0, e))?;
    if r.ok() {
        return Ok(r.body);
    }
    let said = r.json().ok().and_then(|v| v.pointer("/error/message").or(v.get("error")).or(v.get("detail")).and_then(Value::as_str).map(|m| m.chars().take(160).collect::<String>()));
    // A message that repeats the key is not shown.
    let said = said.filter(|m| key.is_empty() || !m.contains(key)).map(|m| format!(": {m}")).unwrap_or_default();
    Err((r.status, format!("the service answered HTTP {}{said}", r.status)))
}

fn json_of(b: &[u8]) -> Result<Value> {
    serde_json::from_slice(b).map_err(|_| "the service's answer is not JSON".into())
}

/* ── listening ──────────────────────────────────────────────── */

/// How many seconds of sound a request holds.
fn block_s(t: &Target) -> usize {
    match t {
        // The sidecar's own window.
        Target::Whisper(_) => 30,
        _ => 120,
    }
}
pub(crate) const OVERLAP_S: usize = 1;

/// The words of 16 kHz mono sound (s16le bytes). `progress` hears 0..1.
pub fn words(s: &Service, pcm: &[u8], lang: Option<&str>, progress: &mut dyn FnMut(f32)) -> Result<Vec<Word>> {
    let t = target(s)?;
    let lang = lang.map(|l| l.split(['-', '_']).next().unwrap_or("").to_ascii_lowercase()).filter(|l| (2..=3).contains(&l.len()) && l.bytes().all(|b| b.is_ascii_lowercase()));
    let lang = lang.as_deref();
    if let Target::Local = t {
        return local_words(pcm, lang, progress);
    }
    let rate = RATE as usize;
    let (total, step) = (pcm.len() / 2, block_s(&t) * rate);
    let mut words = Vec::new();
    let mut at = 0;
    while at < total {
        let end = (at + step + OVERLAP_S * rate).min(total);
        let block = &pcm[at * 2..end * 2];
        let heard = match &t {
            Target::Whisper(base) => sidecar_words(base, block, lang)?,
            Target::OpenAi { base, key } => openai_words(base, key, &s.model, block, lang)?,
            _ => return Err("this service speaks, it does not listen".into()),
        };
        super::transcribe::merge_block(&mut words, heard, at as f64 / RATE as f64);
        at += step;
        progress(at.min(total) as f32 / total.max(1) as f32);
    }
    Ok(words)
}

fn sidecar_words(base: &str, block: &[u8], lang: Option<&str>) -> Result<Vec<Word>> {
    let url = format!("{base}/stt/transcribe{}", lang.map(|l| format!("?lang={l}")).unwrap_or_default());
    let v = json_of(&send("POST", &url, "", Some(("application/octet-stream", block)), 600).map_err(|e| e.1)?)?;
    let words = v["words"].as_array().into_iter().flatten();
    Ok(words.filter_map(|w| Some((w.get(0)?.as_str()?.to_string(), w.get(1)?.as_f64()?, w.get(2)?.as_f64()?))).collect())
}

/// `POST /audio/transcriptions` with word times; services that know none
/// get asked for the text alone.
fn openai_words(base: &str, key: &str, model: &str, block: &[u8], lang: Option<&str>) -> Result<Vec<Word>> {
    let url = format!("{base}/audio/transcriptions");
    let wav = voice::wav(block, RATE);
    let model = if model.trim().is_empty() { "whisper-1" } else { model.trim() };
    let ask = |timed: bool| {
        let (kind, body) = form(&wav, model, lang, timed);
        send("POST", &url, key, Some((&kind, &body)), 600)
    };
    let reply = match ask(true) {
        Err((400 | 422, _)) => ask(false),
        r => r,
    };
    let v = json_of(&reply.map_err(|e| e.1)?)?;
    Ok(timed_words(&v, block.len() as f64 / 2.0 / RATE as f64))
}

/// The multipart body of a transcription request, and its type.
fn form(wav: &[u8], model: &str, lang: Option<&str>, timed: bool) -> (String, Vec<u8>) {
    let edge = format!("lite-{}", uuid::Uuid::new_v4().simple());
    let mut fields = vec![("model", model), ("response_format", if timed { "verbose_json" } else { "json" })];
    if timed {
        fields.extend([("timestamp_granularities[]", "word"), ("timestamp_granularities[]", "segment")]);
    }
    fields.extend(lang.map(|l| ("language", l)));
    let mut b = Vec::with_capacity(wav.len() + 1024);
    for (name, value) in fields {
        b.extend_from_slice(format!("--{edge}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes());
    }
    b.extend_from_slice(format!("--{edge}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"speech.wav\"\r\nContent-Type: audio/wav\r\n\r\n").as_bytes());
    b.extend_from_slice(wav);
    b.extend_from_slice(format!("\r\n--{edge}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={edge}"), b)
}

/// The words of an answer: with their own times, or the segments' (or the
/// whole block's) time shared out by length.
fn timed_words(v: &Value, secs: f64) -> Vec<Word> {
    let one = |w: &Value| {
        let text = w["word"].as_str().or(w["text"].as_str())?.trim();
        (!text.is_empty()).then(|| Some((format!(" {text}"), w["start"].as_f64()?, w["end"].as_f64()?)))?
    };
    let list = |v: &Value| v.as_array().into_iter().flatten().filter_map(one).collect::<Vec<Word>>();
    let words = list(&v["words"]);
    if !words.is_empty() {
        return words;
    }
    let mut out = Vec::new();
    for s in v["segments"].as_array().into_iter().flatten() {
        let own = list(&s["words"]);
        if own.is_empty() {
            let (a, b) = (s["start"].as_f64().unwrap_or(0.0), s["end"].as_f64().unwrap_or(secs));
            share(s["text"].as_str().unwrap_or(""), a, b, &mut out);
        } else {
            out.extend(own);
        }
    }
    if out.is_empty() {
        share(v["text"].as_str().unwrap_or(""), 0.0, secs, &mut out);
    }
    out
}

fn share(text: &str, a: f64, b: f64, out: &mut Vec<Word>) {
    let total: usize = text.split_whitespace().map(|w| w.chars().count() + 1).sum();
    let mut at = a;
    for w in text.split_whitespace() {
        let end = at + (b - a).max(0.0) * (w.chars().count() + 1) as f64 / total as f64;
        out.push((format!(" {w}"), at, end));
        at = end;
    }
}

/// `lite-voice transcribe FILE --words`: a line `["word", start, end]` for
/// each word as it is heard.
fn local_words(pcm: &[u8], lang: Option<&str>, progress: &mut dyn FnMut(f32)) -> Result<Vec<Word>> {
    use std::io::BufRead;
    let work = Work::new("hear")?;
    let file = work.0.join("speech.wav");
    std::fs::write(&file, voice::wav(pcm, RATE))?;
    let mut cmd = Command::new("lite-voice");
    cmd.arg("transcribe").arg(&file).arg("--words");
    if let Some(l) = lang {
        cmd.args(["--lang", l]);
    }
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|_| "lite-voice is not installed")?;
    let mut err = child.stderr.take().ok_or("no errors")?;
    let err = std::thread::spawn(move || {
        let mut v = String::new();
        let _ = std::io::Read::read_to_string(&mut err, &mut v);
        v
    });
    let secs = (pcm.len() as f64 / 2.0 / RATE as f64).max(0.01);
    let mut words = Vec::new();
    for line in std::io::BufReader::new(child.stdout.take().ok_or("no output")?).lines().map_while(|l| l.ok()) {
        if let Ok((w, a, b)) = serde_json::from_str::<Word>(&line) {
            progress((b / secs).clamp(0.0, 1.0) as f32);
            words.push((format!(" {}", w.trim()), a, b));
        }
    }
    let ok = child.wait()?.success();
    let err = err.join().unwrap_or_default();
    if !ok {
        return Err(last_line(&err, "the speech could not be recognized"));
    }
    Ok(words)
}

fn last_line(err: &str, or: &str) -> crate::Error {
    err.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or(or).trim_start_matches("lite-voice: ").to_string().into()
}

/* ── speaking ───────────────────────────────────────────────── */

/// Supertonic's built-in styles.
const SUPERTONIC_VOICES: [&str; 10] = ["M1", "F1", "M2", "F2", "M3", "F3", "M4", "F4", "M5", "F5"];
/// eSpeak NG speaks every language in one voice, here at three pitches.
const ESPEAK_VOICES: [(&str, u32); 3] = [("espeak", 50), ("espeak-low", 25), ("espeak-high", 75)];
/// OpenAI's own voices (it lists none).
const OPENAI_VOICES: [&str; 9] = ["alloy", "onyx", "nova", "echo", "shimmer", "ash", "coral", "sage", "fable"];

/// The voices of a service; empty when it does not say.
pub fn voices(s: &Service, lang: &str) -> Result<Vec<String>> {
    Ok(match target(s)? {
        Target::Supertonic(_) => SUPERTONIC_VOICES.map(String::from).to_vec(),
        Target::Whisper(_) => return Err("this service listens, it does not speak".into()),
        Target::Local => {
            let out = Command::new("lite-voice").args(["voices", lang]).stdin(Stdio::null()).stderr(Stdio::null()).output().map_err(|_| "lite-voice is not installed")?;
            let mut v = installed(&String::from_utf8_lossy(&out.stdout));
            v.extend(ESPEAK_VOICES.map(|e| e.0.to_string()));
            v
        }
        Target::OpenAi { base, key } => match send("GET", &format!("{base}/audio/voices"), &key, None, 8) {
            Ok(b) => json_of(&b).map(|v| named(&v)).unwrap_or_default(),
            Err((0, e)) => return Err(e.into()),
            Err(_) if lite_ai::url::host_of(&base).ends_with("openai.com") => OPENAI_VOICES.map(String::from).to_vec(),
            Err(_) => Vec::new(),
        },
    })
}

/// Piper's downloaded voices in `lite-voice voices`' list.
fn installed(list: &str) -> Vec<String> {
    list.lines().filter(|l| l.contains(", downloaded")).filter_map(|l| l.split_whitespace().nth(1)).filter(|k| k.contains('-')).map(String::from).collect()
}

/// `{"voices": […]}` or a bare list, of names or of objects with one.
fn named(v: &Value) -> Vec<String> {
    let list = v.get("voices").or(v.get("data")).unwrap_or(v).as_array();
    list.into_iter().flatten().filter_map(|x| x.as_str().or(x["id"].as_str()).or(x["voice_id"].as_str()).or(x["name"].as_str())).map(String::from).take(200).collect()
}

/// One line of speech, 48 kHz mono.
pub fn say(s: &Service, text: &str, voice: &str, lang: &str, speed: f32) -> Result<Vec<i16>> {
    let sound = match target(s)? {
        Target::Whisper(_) => return Err("this service listens, it does not speak".into()),
        Target::Local => return local_say(text, voice, lang, speed),
        Target::Supertonic(base) => {
            let body = json!({ "text": text, "voice": voice, "lang": lang, "speed": speed.clamp(0.7, 2.0) }).to_string();
            send("POST", &format!("{base}/v1/tts"), "", Some(("application/json", body.as_bytes())), 180)
        }
        Target::OpenAi { base, key } => {
            let model = if s.model.trim().is_empty() { "tts-1" } else { s.model.trim() };
            let body = json!({ "model": model, "voice": voice, "input": text, "response_format": "wav", "speed": speed.clamp(0.25, 4.0) }).to_string();
            send("POST", &format!("{base}/audio/speech"), &key, Some(("application/json", body.as_bytes())), 180)
        }
    };
    voice::decode(&sound.map_err(|e| e.1)?)
}

/// `lite-voice say`, with settings of its own: the voice asked for, the
/// video's language, no remote engine, no sound card.
fn local_say(text: &str, voice: &str, lang: &str, speed: f32) -> Result<Vec<i16>> {
    let work = Work::new("say")?;
    let (cfg, out) = (work.0.join("voice.json"), work.0.join("line.wav"));
    let espeak = ESPEAK_VOICES.iter().find(|e| e.0 == voice);
    let settings = json!({
        "tts": if espeak.is_some() { "espeak" } else { "piper" },
        "piper_voice": if espeak.is_some() { "" } else { voice },
        "pitch": espeak.map_or(50, |e| e.1),
        "language": lang, "rate": speed.clamp(0.5, 2.0),
    });
    std::fs::write(&cfg, settings.to_string())?;
    let done = Command::new("lite-voice")
        .args(["say", text, "--out", &format!("file-fast:{}", out.display())])
        .env("LITE_VOICE_CONFIG", &cfg)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|_| "lite-voice is not installed")?;
    if !done.status.success() {
        return Err(last_line(&String::from_utf8_lossy(&done.stderr), "the line could not be spoken"));
    }
    voice::decode(&std::fs::read(&out)?)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// What a [`Stub`] was asked: the request line and headers, the body.
    pub type Seen = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

    /// A service of our own on loopback: `answer` gets the request line and
    /// the body, and gives a status and the reply.
    pub fn stub(answer: impl Fn(&str, &[u8]) -> (u16, Vec<u8>) + Send + 'static) -> (String, Seen) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let seen = Seen::default();
        let s = seen.clone();
        std::thread::spawn(move || {
            for c in l.incoming() {
                let Ok(mut c) = c else { continue };
                let mut raw = Vec::new();
                let mut buf = [0u8; 65536];
                let (head, body) = loop {
                    let n = c.read(&mut buf).unwrap_or(0);
                    raw.extend_from_slice(&buf[..n]);
                    if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&raw[..i]).to_string();
                        let len = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length: ").and_then(|v| v.trim().parse::<usize>().ok())).unwrap_or(0);
                        if raw.len() >= i + 4 + len || n == 0 {
                            break (head, raw[i + 4..].to_vec());
                        }
                    } else if n == 0 {
                        break (String::new(), Vec::new());
                    }
                };
                let (status, reply) = answer(head.lines().next().unwrap_or(""), &body);
                s.lock().unwrap().push((head, body));
                let _ = write!(c, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", reply.len());
                let _ = c.write_all(&reply);
            }
        });
        (url, seen)
    }

    fn at(id: &str, url: &str) -> Service {
        Service { id: id.into(), url: url.into(), ..Service::default() }
    }

    #[test]
    fn the_desktops_voice_serves_until_the_user_chooses() {
        let d = std::env::temp_dir().join(format!("lite-speech-{}", std::process::id()));
        let f = d.join("speech.json");
        let s = Settings::load(&f);
        assert!(s.transcribe.id == LOCAL && s.speak.id == LOCAL);
        Settings::default().save(&f).unwrap();
        assert!(!Settings::load(&f).transcribe.chosen(), "a choice of none is kept");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn no_choice_is_an_error() {
        let s = Settings::default();
        assert!(!s.transcribe.chosen() && !s.speak.chosen());
        assert!(words(&s.transcribe, &[0; 64], None, &mut |_| {}).unwrap_err().to_string().contains("no service chosen"));
        assert!(target(&at(SERVER, "ftp://x")).is_err());
    }

    #[test]
    fn a_service_that_knows_no_word_times_is_asked_again() {
        let (url, seen) = stub(|_, body| {
            let text = String::from_utf8_lossy(body);
            if text.contains("verbose_json") {
                (400, br#"{"error":{"message":"no such format"}}"#.to_vec())
            } else {
                (200, br#"{"text":"hello big world"}"#.to_vec())
            }
        });
        let w = words(&at(SERVER, &format!("{url}/v1/")), &vec![0; 32_000 * 2], Some("it-IT"), &mut |_| {}).unwrap();
        assert_eq!(w.iter().map(|w| w.0.as_str()).collect::<Vec<_>>(), [" hello", " big", " world"]);
        assert!(w[0].1 == 0.0 && (w[2].2 - 2.0).abs() < 0.01 && w[1].1 == w[0].2);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert!(seen[1].0.starts_with("POST /v1/audio/transcriptions"));
        let body = String::from_utf8_lossy(&seen[0].1);
        assert!(body.contains("name=\"language\"\r\n\r\nit\r\n") && body.contains("whisper-1") && body.contains("RIFF"));
    }

    #[test]
    fn long_sound_goes_in_blocks_and_keeps_one_clock() {
        let (url, seen) = stub(|_, _| (200, br#"{"words":[{"word":"one","start":3.5,"end":3.9},{"word":"two","start":5.0,"end":5.5}]}"#.to_vec()));
        let mut heard = Vec::new();
        let w = words(&at(SERVER, &url), &vec![0; RATE as usize * 2 * 130], None, &mut |p| heard.push(p)).unwrap();
        assert_eq!(seen.lock().unwrap().len(), 2);
        let times: Vec<f64> = w.iter().map(|w| w.1).collect();
        assert_eq!(times, [3.5, 5.0, 123.5, 125.0]);
        assert_eq!(heard.last(), Some(&1.0));
    }

    #[test]
    fn word_times_come_in_three_shapes() {
        let v = json!({"segments": [{"start": 0, "end": 2, "text": "ab cd"}, {"start": 2, "end": 3, "words": [{"word": "ef", "start": 2.1, "end": 2.5}]}]});
        let w = timed_words(&v, 9.0);
        assert_eq!(w, [(" ab".into(), 0.0, 1.0), (" cd".into(), 1.0, 2.0), (" ef".into(), 2.1, 2.5)]);
        assert!(timed_words(&json!({"text": ""}), 2.0).is_empty());
    }

    #[test]
    fn a_refusal_never_repeats_the_key() {
        let (url, _) = stub(|_, _| (401, br#"{"error":{"message":"bad key SECRET-1"}}"#.to_vec()));
        let e = send("GET", &url, "SECRET-1", None, 5).unwrap_err();
        assert_eq!(e, (401, "the service answered HTTP 401".into()));
        let e = send("GET", &url, "", None, 5).unwrap_err();
        assert!(e.1.ends_with("bad key SECRET-1"));
    }

    #[test]
    fn voices_are_read_from_what_a_service_lists() {
        assert_eq!(named(&json!({"voices": ["a", {"id": "b"}, {"name": "c"}, 3]})), ["a", "b", "c"]);
        assert_eq!(installed("engine: /usr/lib/x\nit  it_IT-paola-medium (60 MB, 22050 Hz, downloaded)\nit  it_IT-riccardo-x_low (20 MB, 16000 Hz)\n"), ["it_IT-paola-medium"]);
        let (url, _) = stub(|_, _| (404, Vec::new()));
        assert!(voices(&at(SERVER, &url), "it").unwrap().is_empty());
    }
}
