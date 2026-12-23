//! Qwen3-TTS: the engine's process and what it says.
//!
//! `tts-server` ([`lite_ai::qwen_tts`]: found, or Lite's own) keeps the
//! model in memory and in the graphics card's, so it exists only while it is
//! used: started by the first sentence on a private loopback port, ended
//! after [`IDLE`], or with lite-voice.
//!
//! The model sometimes misses its end of speech and goes on until it is
//! stopped (QwenLM/Qwen3-TTS#118). LiteAura's answers to that are here: every
//! request may last only as long as its text could ([`budget`]), a sound that
//! reaches that limit is made again a sentence at a time, and a long silence
//! at the end is cut ([`trim`]).

use std::net::TcpListener;
use std::os::unix::process::CommandExt;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use lite_ai::http::{self, Call};
use lite_ai::qwen_tts::{self, language, Ctx};

/// Unused this long, the engine ends.
pub const IDLE: Duration = Duration::from_secs(15 * 60);
/// It loads this long at the most.
const START: Duration = Duration::from_secs(120);
/// A sentence takes this long at the most, on a processor alone.
const SPEAK: Duration = Duration::from_secs(600);
pub const RATE: u32 = 24_000;
/// The codec's frame: 1920 samples, 12.5 a second.
const FRAME: usize = 1920;

/// The model that would speak `code`: the engine is here and so is it.
pub fn ready(id: &str, code: &str) -> Option<&'static str> {
    language(code)?;
    let c = Ctx::here();
    c.engine()?;
    c.active(id).map(|m| m.id)
}

/// The engine, with one model.
pub struct Server {
    child: Child,
    /// The thread that started it lives until this goes ([`spawn`]).
    _thread: mpsc::Sender<()>,
    url: String,
    pub model: &'static str,
    pub used: Instant,
}

impl Drop for Server {
    fn drop(&mut self) {
        lite_ai::daemon::end(&mut self.child);
    }
}

/// Starts `cmd` so that it ends with this process, however that ends. The
/// kernel ties a child to the thread that started it, so that thread waits
/// until the sender goes.
fn spawn(mut cmd: std::process::Command) -> std::io::Result<(Child, mpsc::Sender<()>)> {
    // SAFETY: both are async-signal-safe system calls.
    unsafe {
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            libc::setpriority(libc::PRIO_PROCESS, 0, 5);
            Ok(())
        });
    }
    let (tx, rx) = mpsc::channel();
    let (keep, gone) = mpsc::channel::<()>();
    std::thread::Builder::new().name("qwen-tts".into()).stack_size(128 * 1024).spawn(move || {
        let _ = tx.send(cmd.spawn());
        let _ = gone.recv();
    })?;
    rx.recv().map_err(std::io::Error::other)?.map(|c| (c, keep))
}

impl Server {
    /// Starts it with the model `id` and waits until it answers. The error is
    /// empty when `stop` ended the wait.
    pub fn start(ctx: &Ctx, id: &str, stop: &AtomicBool) -> Result<Server, String> {
        let m = qwen_tts::model(id);
        let port = TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map_err(|e| e.to_string())?.port();
        let mut cmd = ctx.command(m, port)?;
        // The last start's words, for whoever looks for what went wrong.
        let log = std::fs::File::create(crate::paths::runtime_dir().join("qwen-tts.log")).map_or_else(|_| Stdio::null(), Stdio::from);
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(log);
        let (child, thread) = spawn(cmd).map_err(|e| format!("Qwen3-TTS did not start: {e}"))?;
        let mut s = Server { child, _thread: thread, url: format!("http://127.0.0.1:{port}"), model: m.id, used: Instant::now() };
        let end = Instant::now() + START;
        loop {
            if stop.load(Ordering::Relaxed) {
                return Err(String::new());
            }
            if let Ok(Some(st)) = s.child.try_wait() {
                return Err(format!("Qwen3-TTS stopped while it started ({st})"));
            }
            if http::get_json(&format!("{}/v1/audio/voices", s.url), "", Duration::from_secs(3)).is_ok() {
                s.used = Instant::now();
                return Ok(s);
            }
            if Instant::now() > end {
                return Err("Qwen3-TTS does not answer".into());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// `text` as sound, [`RATE`] samples a second. The error is empty when
    /// `stop` ended it.
    pub fn say(&mut self, text: &str, language: &str, speaker: &str, stop: &AtomicBool) -> Result<Vec<i16>, String> {
        let (sound, ran_on) = self.ask(text, language, speaker, stop)?;
        let parts = sentences(text);
        // One sentence cannot be made shorter: its sound is better than none.
        if !ran_on || parts.len() < 2 {
            return Ok(sound);
        }
        let mut all = Vec::new();
        for p in parts {
            all.extend(self.ask(&p, language, speaker, stop)?.0);
        }
        Ok(all)
    }

    /// One request: the sound, and whether it was cut at its limit.
    fn ask(&mut self, text: &str, language: &str, speaker: &str, stop: &AtomicBool) -> Result<(Vec<i16>, bool), String> {
        let frames = budget(text);
        // `pcm` comes in small pieces: a whole WAV is one huge graph that hangs cards.
        let body = serde_json::json!({
            "input": text,
            "voice": speaker,
            "language": language,
            "response_format": "pcm",
            "max_new_tokens": frames,
            "repetition_penalty": 1.1,
        })
        .to_string();
        let url = format!("{}/v1/audio/speech", self.url);
        let max = (frames + 8) * FRAME * 2 + 64 * 1024;
        let r = http::call(&Call { body: Some(("application/json", body.as_bytes())), timeout: SPEAK, max, stop: Some(stop), ..Call::new("POST", &url) });
        self.used = Instant::now();
        if stop.load(Ordering::Relaxed) {
            return Err(String::new());
        }
        let r = r.map_err(|e| format!("Qwen3-TTS: {e}"))?;
        if !r.ok() {
            let why: String = String::from_utf8_lossy(&r.body).chars().take(160).collect();
            return Err(format!("Qwen3-TTS: HTTP {}: {why}", r.status));
        }
        let mut sound: Vec<i16> = r.body.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
        let ran_on = sound.len() / FRAME + 2 >= frames;
        trim(&mut sound);
        Ok((sound, ran_on))
    }
}

/// Frames a text may take: slow speech is about four a character.
fn budget(text: &str) -> usize {
    (text.chars().count() * 5).max(50)
}

/// Cuts a silence of three seconds or more at the end, but its first quarter
/// of a second.
fn trim(sound: &mut Vec<i16>) {
    const WINDOW: usize = RATE as usize / 4;
    let quiet = |w: &[i16]| w.iter().map(|v| (*v as f64 / 32768.0).powi(2)).sum::<f64>() / (w.len() as f64) <= 0.006f64.powi(2);
    let n = sound.rchunks_exact(WINDOW).take_while(|w| quiet(w)).count();
    if n >= 12 {
        sound.truncate(sound.len() - (n - 1) * WINDOW);
    }
}

fn sentences(text: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    for w in text.split_whitespace() {
        let s = out.last_mut().expect("one");
        if !s.is_empty() {
            s.push(' ');
        }
        s.push_str(w);
        if w.ends_with(['.', '!', '?', '…']) {
            out.push(String::new());
        }
    }
    out.retain(|s| !s.is_empty());
    out
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::path::Path;

    /// The engine's place taken by a script: it answers as `tts-server` does,
    /// with a loud second for a sentence and, for two at once, the sound that
    /// does not end. What it was asked is in `asked`.
    pub fn fake(dir: &Path) -> Option<Ctx> {
        const SCRIPT: &str = r#"#!/usr/bin/env python3
import http.server, json, os, sys
here = os.path.dirname(os.path.abspath(sys.argv[0]))
class H(http.server.BaseHTTPRequestHandler):
    def give(self, body, code=200):
        self.send_response(code)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    def log_message(self, *a):
        pass
    def do_GET(self):
        self.give(b'{"voices":[{"name":"vivian"}]}')
    def do_POST(self):
        q = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        with open(here + "/asked", "a") as f:
            f.write(q["language"] + "|" + q["voice"] + "|" + q["input"] + "\n")
        if "refuse" in q["input"]:
            return self.give(b"no", 500)
        loud, quiet = b"\x00\x40" * 24000, bytes(48000)
        if q["input"].count(".") > 1:
            return self.give(loud + bytes(q["max_new_tokens"] * 3840 - 48000))
        self.give(loud + quiet * 4)
http.server.HTTPServer(("127.0.0.1", int(sys.argv[sys.argv.index("--port") + 1])), H).serve_forever()
"#;
        if !std::process::Command::new("python3").arg("--version").output().is_ok_and(|o| o.status.success()) {
            return None;
        }
        use std::os::unix::fs::PermissionsExt;
        let exe = dir.join("tts-server");
        std::fs::write(&exe, SCRIPT).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        for m in qwen_tts::MODELS.iter().chain([&qwen_tts::CODEC]) {
            std::fs::File::create(dir.join(m.file)).unwrap().set_len(m.size).unwrap();
        }
        Some(Ctx { own: dir.to_path_buf(), places: Vec::new(), engines: vec![exe], archive: None })
    }

    #[test]
    fn the_engine_starts_speaks_and_goes() {
        let d = tempfile::tempdir().unwrap();
        let Some(ctx) = fake(d.path()) else { return };
        let go = AtomicBool::new(false);
        let mut s = Server::start(&ctx, "1.7b", &go).unwrap();
        assert_eq!(s.model, "1.7b");
        // The four quiet seconds after the words are cut to a quarter.
        let one = s.say("Ciao a tutti.", "Italian", "ryan", &go).unwrap();
        assert_eq!(one.len(), 30_000);
        // Two sentences that run on are made again one by one.
        assert_eq!(s.say("Ciao a tutti. Come va oggi.", "Italian", "ryan", &go).unwrap().len(), 60_000);
        let asked = std::fs::read_to_string(d.path().join("asked")).unwrap();
        assert_eq!(asked.lines().collect::<Vec<_>>(), ["Italian|ryan|Ciao a tutti.", "Italian|ryan|Ciao a tutti. Come va oggi.", "Italian|ryan|Ciao a tutti.", "Italian|ryan|Come va oggi."]);
        assert!(s.say("refuse", "Italian", "ryan", &go).unwrap_err().contains("500"));
        assert_eq!(s.say("Ciao.", "Italian", "ryan", &AtomicBool::new(true)).unwrap_err(), "");
        let pid = s.pid() as i32;
        drop(s);
        // SAFETY: signal 0 only asks whether the process is there.
        assert_ne!(unsafe { libc::kill(pid, 0) }, 0);
        // An engine that ends at once says so.
        std::fs::write(d.path().join("tts-server"), "#!/bin/sh\nexit 3\n").unwrap();
        assert!(Server::start(&ctx, "", &go).err().unwrap().contains("stopped"));
    }

    #[test]
    fn only_a_long_silence_is_cut() {
        let tone = |s: usize| vec![9000i16; RATE as usize * s];
        let mut a = [tone(2), vec![0; RATE as usize * 20]].concat();
        trim(&mut a);
        assert_eq!(a.len(), RATE as usize * 9 / 4);
        let pause = [tone(1), vec![0; RATE as usize], tone(1), vec![0; RATE as usize * 2]].concat();
        let mut b = pause.clone();
        trim(&mut b);
        assert_eq!(b, pause);
        assert_eq!((budget("ok"), budget(&"a".repeat(100))), (50, 500));
        assert_eq!(sentences("Uno. Due? E tre"), ["Uno.", "Due?", "E tre"]);
        assert!(language("it").is_some() && language("pl").is_none());
    }
}
