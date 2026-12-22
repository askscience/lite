//! The services on the internet, each through its public documented API
//! ([`Kind::facts`] has the pages). One small adapter each.

use std::time::Duration;

use serde_json::{json, Value};

use super::yue2::{escape, id_of};
use super::*;

/// What the adapters share: where, with which key, which model.
struct Api {
    base: String,
    key: String,
    model: String,
    /// The header the key goes in, and what goes before it.
    auth: (&'static str, &'static str),
}

impl Api {
    fn new(p: &MusicProfile, base: &str, auth: (&'static str, &'static str)) -> Api {
        let own = p.url.trim().trim_end_matches('/');
        Api { base: if own.is_empty() { base } else { own }.to_string(), key: p.api_key.trim().to_string(), model: p.model().to_string(), auth }
    }

    fn call(&self, method: &str, path: &str, extra: &[(&str, &str)], body: Option<(&str, &[u8])>, timeout: Duration) -> Result<Response, Fail> {
        let url = format!("{}{path}", self.base);
        let mut c = Call { timeout, max: MAX_AUDIO, body, ..Call::new(method, &url) }.header(self.auth.0, &format!("{}{}", self.auth.1, self.key));
        for (n, v) in extra {
            c = c.header(n, v);
        }
        send(&c, &self.key)
    }

    fn get(&self, path: &str) -> Result<Value, Fail> {
        self.call("GET", path, &[], None, SHORT)?.json().map_err(Fail::Other)
    }

    fn post(&self, path: &str, body: &Value, timeout: Duration) -> Result<Response, Fail> {
        self.call("POST", path, &[], Some(("application/json", body.to_string().as_bytes())), timeout)
    }

    fn sound(&self, url: &str) -> Result<Audio, Fail> {
        Audio::new(download(url, &self.base)?, String::new())
    }
}

const BEARER: (&str, &str) = ("Authorization", "Bearer ");

/// `text` cut to `max` characters, at a word where there is one.
fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let t: String = text.chars().take(max).collect();
    match t.rfind(char::is_whitespace) {
        Some(i) if i > max / 2 => t[..i].to_string(),
        _ => t,
    }
}

/// The answer was the song: there is nothing to ask about later.
fn no_ticket<T>() -> Result<T, Fail> {
    Err(Fail::Other("this service answers with the song itself".into()))
}

/* ── ElevenLabs ─────────────────────────────────────────────── */

pub struct ElevenLabs(Api);

impl ElevenLabs {
    pub fn new(p: &MusicProfile) -> ElevenLabs {
        ElevenLabs(Api::new(p, "https://api.elevenlabs.io", ("xi-api-key", "")))
    }

    /// With words: the song in chunks, each as long as its share of lines.
    fn plan(r: &Request) -> Value {
        let mut parts: Vec<(String, Vec<String>)> = Vec::new();
        for (name, lines) in sections(&r.lyrics) {
            if lines.is_empty() {
                parts.push((name, lines));
            } else {
                parts.extend(lines.chunks(30).map(|c| (name.clone(), c.iter().map(|l| cut(l, 200)).collect())));
            }
        }
        parts.truncate(30);
        // A section without words is worth two lines of playing.
        let weight = |l: &Vec<String>| l.len().max(2) as u64;
        let total: u64 = parts.iter().map(|p| weight(&p.1)).sum::<u64>().max(1);
        let ms = r.seconds as u64 * 1000;
        let chunks: Vec<Value> = parts
            .iter()
            .map(|(name, lines)| {
                let text = std::iter::once(format!("[{name}]")).chain(lines.iter().cloned()).collect::<Vec<_>>().join("\n");
                json!({ "text": text, "duration_ms": (ms * weight(lines) / total).clamp(3000, 120_000), "positive_styles": [cut(&r.style, 1000)] })
            })
            .collect();
        json!({ "chunks": chunks })
    }
}

impl Service for ElevenLabs {
    fn test(&mut self) -> Result<Tested, Fail> {
        let v = self.0.get("/v1/user/subscription")?;
        let credit = match (v["character_count"].as_i64(), v["character_limit"].as_i64()) {
            (Some(used), Some(of)) => Some(format!("{} / {of}", (of - used).max(0))),
            _ => None,
        };
        Ok(Tested { credit })
    }

    fn submit(&mut self, r: &Request) -> Result<Submitted, Fail> {
        let mut body = json!({ "model_id": self.0.model });
        if r.lyrics.is_empty() {
            body["prompt"] = json!(cut(&r.style, 4100));
            body["music_length_ms"] = json!(r.seconds as u64 * 1000);
            body["force_instrumental"] = json!(r.instrumental);
        } else {
            body["composition_plan"] = ElevenLabs::plan(r);
        }
        let b = body.to_string();
        let a = self.0.call("POST", "/v1/music?output_format=auto", &[("Accept", "audio/*")], Some(("application/json", b.as_bytes())), LONG)?;
        Audio::new(a.body, String::new()).map(Submitted::Done)
    }

    fn progress(&mut self, _: &Ticket) -> Result<Progress, Fail> {
        no_ticket()
    }

    fn fetch(&mut self, _: &Ticket) -> Result<Audio, Fail> {
        no_ticket()
    }

    fn cancel(&mut self, _: &Ticket) -> Result<(), Fail> {
        no_ticket()
    }
}

/* ── Google Lyria ───────────────────────────────────────────── */

pub struct Google(Api);

impl Google {
    pub fn new(p: &MusicProfile) -> Google {
        Google(Api::new(p, "https://generativelanguage.googleapis.com", ("x-goog-api-key", "")))
    }

    /// Length, singing and words are asked for in the text itself.
    fn text(&self, r: &Request) -> String {
        let mut t = r.style.clone();
        if self.0.model != "lyria-3-clip-preview" {
            t.push_str(&format!("\n\nLength: about {} seconds.", r.seconds));
        }
        if r.instrumental {
            t.push_str("\n\nInstrumental only, no vocals.");
        } else if !r.lyrics.is_empty() {
            t.push_str(&format!("\n\nSing exactly these lyrics:\n{}", r.lyrics));
        }
        t
    }
}

impl Service for Google {
    fn test(&mut self) -> Result<Tested, Fail> {
        self.0.get(&format!("/v1beta/models/{}", escape(&self.0.model)))?;
        Ok(Tested::default())
    }

    fn submit(&mut self, r: &Request) -> Result<Submitted, Fail> {
        let mime = if self.0.model == "lyria-3-clip-preview" { "audio/mpeg" } else { "audio/wav" };
        let body = json!({ "model": self.0.model, "input": self.text(r), "response_format": { "type": "audio", "mime_type": mime } }).to_string();
        let v = self
            .0
            .call("POST", "/v1beta/interactions", &[("Api-Revision", "2026-05-20")], Some(("application/json", body.as_bytes())), LONG)?
            .json()
            .map_err(Fail::Other)?;
        let (mut sound, mut words) = (None, Vec::new());
        for step in v["steps"].as_array().into_iter().flatten().filter(|s| s["type"] == "model_output") {
            for c in step["content"].as_array().into_iter().flatten() {
                match c["type"].as_str() {
                    Some("audio") => sound = c["data"].as_str().and_then(base64).or(sound),
                    Some("text") => words.extend(c["text"].as_str().map(str::to_string)),
                    _ => {}
                }
            }
        }
        let Some(sound) = sound else {
            // Its filters answer with words instead of music.
            let why = clean(&words.join(" "), &self.0.key);
            return Err(Fail::Refused(if why.is_empty() { "no music in the answer".into() } else { why }));
        };
        Audio::new(sound, words.join("\n")).map(Submitted::Done)
    }

    fn progress(&mut self, _: &Ticket) -> Result<Progress, Fail> {
        no_ticket()
    }

    fn fetch(&mut self, _: &Ticket) -> Result<Audio, Fail> {
        no_ticket()
    }

    fn cancel(&mut self, _: &Ticket) -> Result<(), Fail> {
        no_ticket()
    }
}

/* ── Stability ──────────────────────────────────────────────── */

pub struct Stability(Api);

impl Stability {
    pub fn new(p: &MusicProfile) -> Stability {
        Stability(Api::new(p, "https://api.stability.ai", BEARER))
    }

    fn result(&self, t: &Ticket) -> Result<Response, Fail> {
        self.0.call("GET", &format!("/v2beta/audio/results/{}", escape(&t.id)), &[("Accept", "audio/*")], None, LONG)
    }
}

/// A `multipart/form-data` body of text fields, and its content type.
pub(super) fn form(fields: &[(&str, String)]) -> (String, Vec<u8>) {
    let mut edge = String::from("lite-form-boundary");
    while fields.iter().any(|f| f.1.contains(&edge)) {
        edge.push('x');
    }
    let mut b = String::new();
    for (n, v) in fields {
        b.push_str(&format!("--{edge}\r\nContent-Disposition: form-data; name=\"{n}\"\r\n\r\n{v}\r\n"));
    }
    b.push_str(&format!("--{edge}--\r\n"));
    (format!("multipart/form-data; boundary={edge}"), b.into_bytes())
}

impl Service for Stability {
    fn test(&mut self) -> Result<Tested, Fail> {
        let v = self.0.get("/v1/user/balance")?;
        Ok(Tested { credit: v["credits"].as_f64().map(|c| format!("{c:.0}")) })
    }

    fn submit(&mut self, r: &Request) -> Result<Submitted, Fail> {
        let mut f = vec![("prompt", cut(&r.style, 10_000)), ("model", self.0.model.clone()), ("duration", r.seconds.to_string()), ("output_format", "wav".into())];
        if let Some(s) = r.seed {
            f.push(("seed", s.to_string()));
        }
        let (kind, body) = form(&f);
        let a = self.0.call("POST", "/v2beta/audio/stable-audio/text-to-audio", &[("Accept", "audio/*")], Some((&kind, &body)), LONG)?;
        if let Some(id) = a.json().ok().and_then(|v| id_of(&v["id"])) {
            return Ok(Submitted::Waiting(Ticket { id, queue: String::new() }));
        }
        Audio::new(a.body, String::new()).map(Submitted::Done)
    }

    fn progress(&mut self, t: &Ticket) -> Result<Progress, Fail> {
        Ok(if self.result(t)?.status == 202 { Progress::Running(None) } else { Progress::Ready })
    }

    fn fetch(&mut self, t: &Ticket) -> Result<Audio, Fail> {
        Audio::new(self.result(t)?.body, String::new())
    }

    fn cancel(&mut self, _: &Ticket) -> Result<(), Fail> {
        Err(Fail::Other("this service cannot stop a song".into()))
    }

    fn pace(&self) -> Duration {
        Duration::from_secs(10)
    }
}

/* ── Mureka ─────────────────────────────────────────────────── */

pub struct Mureka(Api);

impl Mureka {
    pub fn new(p: &MusicProfile) -> Mureka {
        Mureka(Api::new(p, "https://api.mureka.ai", BEARER))
    }

    fn query(&self, t: &Ticket) -> Result<Value, Fail> {
        let queue = if t.queue == "instrumental" { "instrumental" } else { "song" };
        self.0.get(&format!("/v1/{queue}/query/{}", escape(&t.id)))
    }
}

impl Service for Mureka {
    fn test(&mut self) -> Result<Tested, Fail> {
        let v = self.0.get("/v1/account/billing")?;
        Ok(Tested { credit: v["balance"].as_f64().map(|c| format!("${:.2}", c / 100.0)) })
    }

    fn submit(&mut self, r: &Request) -> Result<Submitted, Fail> {
        let mut body = json!({ "model": self.0.model, "n": 1 });
        if matches!(self.0.model.as_str(), "mureka-9.6" | "mureka-9.5") {
            body["duration"] = json!(r.seconds.clamp(120, 300));
        }
        let (path, queue) = if r.instrumental {
            body["prompt"] = json!(cut(&r.style, 1024));
            ("/v1/instrumental/generate", "instrumental")
        } else if r.lyrics.is_empty() {
            body["prompt"] = json!(cut(&r.style, 2000));
            ("/v1/song/easy-generate", "song")
        } else {
            body["prompt"] = json!(cut(&r.style, 1024));
            body["lyrics"] = json!(cut(&r.lyrics, 5000));
            ("/v1/song/generate", "song")
        };
        let v = self.0.post(path, &body, LONG)?.json().map_err(Fail::Other)?;
        let id = id_of(&v["id"]).ok_or_else(|| Fail::Other("no job in the answer".into()))?;
        Ok(Submitted::Waiting(Ticket { id, queue: queue.into() }))
    }

    fn progress(&mut self, t: &Ticket) -> Result<Progress, Fail> {
        let v = self.query(t)?;
        match v["status"].as_str().unwrap_or("") {
            "succeeded" => Ok(Progress::Ready),
            "cancelled" => Err(Fail::Cancelled),
            s @ ("failed" | "timeouted") => {
                let why = clean(v["failed_reason"].as_str().unwrap_or(""), &self.0.key);
                Err(Fail::Refused(if why.is_empty() { s.to_string() } else { why }))
            }
            "preparing" | "queued" => Ok(Progress::Queued),
            _ => Ok(Progress::Running(None)),
        }
    }

    fn fetch(&mut self, t: &Ticket) -> Result<Audio, Fail> {
        let v = self.query(t)?;
        let c = &v["choices"][0];
        let url = ["wav_url", "flac_url", "url"].iter().find_map(|k| c[*k].as_str().filter(|u| !u.is_empty())).ok_or_else(|| Fail::Other("no song in the answer".into()))?;
        self.0.sound(url)
    }

    fn cancel(&mut self, _: &Ticket) -> Result<(), Fail> {
        Err(Fail::Other("this service cannot stop a song".into()))
    }
}

/* ── MiniMax ────────────────────────────────────────────────── */

pub struct MiniMax(Api);

impl MiniMax {
    pub fn new(p: &MusicProfile) -> MiniMax {
        MiniMax(Api::new(p, "https://api.minimax.io", BEARER))
    }

    /// Its errors come with status 200 and a code of their own.
    fn code(&self, v: &Value) -> Result<(), Fail> {
        let why = || clean(v["base_resp"]["status_msg"].as_str().unwrap_or("it did not say why"), &self.0.key);
        match v["base_resp"]["status_code"].as_i64().unwrap_or(0) {
            0 => Ok(()),
            1002 => Err(Fail::Busy),
            1004 | 2049 => Err(Fail::Key),
            1008 => Err(Fail::Credit),
            1026 | 2013 => Err(Fail::Refused(why())),
            _ => Err(Fail::Other(why())),
        }
    }
}

impl Service for MiniMax {
    fn test(&mut self) -> Result<Tested, Fail> {
        let v = self.0.get("/v1/models")?;
        self.code(&v)?;
        Ok(Tested::default())
    }

    fn submit(&mut self, r: &Request) -> Result<Submitted, Fail> {
        let mut body = json!({
            "model": self.0.model,
            "prompt": cut(&r.style, 2000),
            "is_instrumental": r.instrumental,
            "audio_setting": { "sample_rate": 44100, "bitrate": 256000, "format": "wav" },
            "output_format": "hex",
        });
        if !r.lyrics.is_empty() {
            body["lyrics"] = json!(cut(&r.lyrics, 3500));
        } else if !r.instrumental {
            // It writes the words itself.
            body["lyrics_optimizer"] = json!(true);
        }
        let v = self.0.post("/v1/music_generation", &body, LONG)?.json().map_err(Fail::Other)?;
        self.code(&v)?;
        let a = v["data"]["audio"].as_str().unwrap_or("");
        let bytes = if a.starts_with("http") { download(a, &self.0.base)? } else { hex(a).unwrap_or_default() };
        Audio::new(bytes, String::new()).map(Submitted::Done)
    }

    fn progress(&mut self, _: &Ticket) -> Result<Progress, Fail> {
        no_ticket()
    }

    fn fetch(&mut self, _: &Ticket) -> Result<Audio, Fail> {
        no_ticket()
    }

    fn cancel(&mut self, _: &Ticket) -> Result<(), Fail> {
        no_ticket()
    }
}
