//! A service Lite does not know, described by a JSON file (the format is in
//! `ai/README.md`, "A music service of your own"; `ai/music-services/` has one).
//!
//! The file says which requests to make, where in the answers the job, its
//! state and the sound are, and what the service can do. It holds no key:
//! `{key}` stands for the one kept in `ai.json`.
//!
//! In a text, `{key}`, `{style}`, `{lyrics}`, `{title}`, `{seconds}`,
//! `{seed}`, `{instrumental}`, `{model}` and `{id}` are replaced; a text that
//! is nothing but one of them becomes its value (a number, a yes or no), and
//! is left out when there is none (no seed, no lyrics). A place in an answer
//! is a JSON pointer (`/data/0/url`).

use std::time::Duration;

use serde::Deserialize;
use serde_json::{Map, Value};

use super::yue2::{escape, id_of};
use super::*;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Descriptor {
    /// The version of the format: 1.
    pub lite_music_service: u32,
    pub name: String,
    pub website: String,
    pub key_url: String,
    pub terms: String,
    /// The price in the service's own words, shown before a song is asked.
    pub price: String,
    /// It costs nothing: no question before each song.
    pub free: bool,
    pub model: String,
    pub auth: Option<Auth>,
    pub capabilities: Abilities,
    pub submit: Submit,
    pub status: Option<Status>,
    pub result: Outcome,
    pub cancel: Option<Ask>,
    pub test: Option<Ask>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Auth {
    pub header: String,
    /// Usually `Bearer {key}`.
    pub value: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Abilities {
    pub lyrics: bool,
    pub instrumental: bool,
    pub seconds: [u32; 2],
    pub seed: bool,
}

impl Default for Abilities {
    fn default() -> Self {
        Abilities { lyrics: false, instrumental: false, seconds: [10, 180], seed: false }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Submit {
    pub method: String,
    pub url: String,
    pub headers: Map<String, Value>,
    pub json: Option<Value>,
    /// Text fields, sent as `multipart/form-data`.
    pub form: Option<Map<String, Value>>,
    /// Where the job's id is; without it the answer is the result.
    pub id: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Status {
    pub url: String,
    pub state: String,
    pub done: Vec<String>,
    pub failed: Vec<String>,
    pub queued: Vec<String>,
    /// Where the progress is, 0 to 1 or 0 to 100.
    pub progress: String,
    pub error: String,
    /// Seconds between two questions.
    pub every: u32,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Outcome {
    /// Asked for once the job is done; empty: the last answer has it.
    pub url: String,
    /// Where the sound is in the answer.
    pub audio: String,
    /// What is there: `url`, `base64`, `hex`, or `body` (the answer is the
    /// sound).
    pub encoding: String,
    pub lyrics: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Ask {
    pub method: String,
    pub url: String,
    /// The answer that means a good key, where it is not a 2xx one.
    pub ok: Vec<u16>,
}

impl Descriptor {
    /// Reads and checks a description (`~/` is the home folder).
    pub fn load(path: &str) -> Result<Descriptor, String> {
        let path = path.trim();
        if path.is_empty() {
            return Err("no file".into());
        }
        let p = match path.strip_prefix("~/") {
            Some(r) => crate::paths::home().join(r),
            None => path.into(),
        };
        if std::fs::metadata(&p).map_err(|e| e.to_string())?.len() > 256 << 10 {
            return Err("the file is too long".into());
        }
        Descriptor::parse(&std::fs::read_to_string(&p).map_err(|e| e.to_string())?)
    }

    pub fn parse(text: &str) -> Result<Descriptor, String> {
        let d: Descriptor = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if d.lite_music_service != 1 {
            return Err("\"lite_music_service\" must be 1".into());
        }
        if d.name.trim().is_empty() || d.name.len() > 80 {
            return Err("\"name\" is missing or too long".into());
        }
        let asks = d.cancel.iter().chain(d.test.iter()).map(|a| a.url.as_str());
        let urls = [d.submit.url.as_str()].into_iter().chain(d.status.iter().map(|s| s.url.as_str())).chain([d.result.url.as_str()].into_iter().filter(|u| !u.is_empty())).chain(asks);
        let mut home = None;
        for u in urls {
            let u = crate::url::Url::parse(u).ok_or_else(|| format!("not an http(s) address: \"{u}\""))?;
            // The key never travels in clear over the internet.
            if u.scheme == "http" && d.needs_key() && !u.is_loopback() {
                return Err(format!("{}: a key needs https", u.host));
            }
            if u.host.contains('{') {
                return Err("an address must name its host".into());
            }
            // Nor to a host other than the service's own.
            let near = home.get_or_insert_with(|| site(&u.host));
            if *near != site(&u.host) {
                return Err(format!("{}: every address must be of the same site as \"submit\"", u.host));
            }
        }
        if !d.submit.id.is_empty() && d.status.is_none() {
            return Err("\"submit.id\" needs a \"status\"".into());
        }
        if !matches!(d.result.encoding.as_str(), "url" | "base64" | "hex" | "body") {
            return Err("\"result.encoding\" must be url, base64, hex or body".into());
        }
        if d.capabilities.seconds[0] > d.capabilities.seconds[1] || d.capabilities.seconds[1] == 0 {
            return Err("\"capabilities.seconds\" must be [shortest, longest]".into());
        }
        Ok(d)
    }

    pub fn needs_key(&self) -> bool {
        self.auth.is_some()
    }

    pub fn caps(&self) -> Caps {
        let a = &self.capabilities;
        let says = |v: &str| {
            let has = |t: &Value| t.to_string().contains(v);
            self.submit.json.as_ref().is_some_and(has) || self.submit.form.as_ref().is_some_and(|f| f.values().any(has))
        };
        Caps { lyrics: a.lyrics, instrumental: a.instrumental, seconds: (a.seconds[0], a.seconds[1]), length: says("{seconds}"), seed: a.seed, cancel: self.cancel.is_some(), formats: &[] }
    }
}

/// The last two names of a host (`queue.fal.run`: `fal.run`), or an address
/// whole.
fn site(host: &str) -> String {
    if host.contains(':') || host.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return host.to_string();
    }
    let n: Vec<&str> = host.split('.').collect();
    n[n.len().saturating_sub(2)..].join(".")
}

pub struct Custom {
    d: Descriptor,
    key: String,
    model: String,
    /// The last answer about the job, which may hold the result.
    last: Value,
}

impl Custom {
    pub fn new(p: &MusicProfile) -> Result<Custom, Fail> {
        let d = Descriptor::load(&p.path).map_err(Fail::Other)?;
        let model = if p.model.trim().is_empty() { d.model.clone() } else { p.model.trim().to_string() };
        Ok(Custom { d, key: p.api_key.trim().to_string(), model, last: Value::Null })
    }

    /// The value of a name between braces; `None` for a name that is none.
    fn value(&self, name: &str, r: &Request, id: &str) -> Option<Value> {
        let text = |s: &str| if s.is_empty() { Value::Null } else { Value::String(s.to_string()) };
        Some(match name {
            "style" => text(&r.style),
            "lyrics" => text(&r.lyrics),
            "title" => text(&r.title),
            "model" => text(&self.model),
            "id" => text(id),
            "seconds" => r.seconds.into(),
            "seed" => r.seed.map_or(Value::Null, Into::into),
            "instrumental" => r.instrumental.into(),
            _ => return None,
        })
    }

    /// `text` with its names replaced, each passed through `with`.
    fn text(&self, text: &str, r: &Request, id: &str, with: fn(&str) -> String) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some(i) = rest.find('{') {
            out.push_str(&rest[..i]);
            rest = &rest[i..];
            match rest.find('}').and_then(|e| Some((e, self.value(&rest[1..e], r, id)?))) {
                Some((e, v)) => {
                    out.push_str(&with(&match v {
                        Value::Null => String::new(),
                        Value::String(s) => s,
                        v => v.to_string(),
                    }));
                    rest = &rest[e + 1..];
                }
                None => {
                    out.push('{');
                    rest = &rest[1..];
                }
            }
        }
        out + rest
    }

    /// A template filled; `None`: there is nothing to say.
    fn fill(&self, t: &Value, r: &Request) -> Option<Value> {
        Some(match t {
            Value::String(s) => match s.strip_prefix('{').and_then(|s| s.strip_suffix('}')).and_then(|n| self.value(n, r, "")) {
                Some(Value::Null) => return None,
                Some(v) => v,
                None => Value::String(self.text(s, r, "", |s| s.to_string())),
            },
            Value::Array(a) => Value::Array(a.iter().filter_map(|v| self.fill(v, r)).collect()),
            Value::Object(m) => Value::Object(m.iter().filter_map(|(k, v)| Some((k.clone(), self.fill(v, r)?))).collect()),
            v => v.clone(),
        })
    }

    fn ask(&self, method: &str, url: &str, headers: &Map<String, Value>, body: Option<(&str, &[u8])>, timeout: Duration, ok: &[u16]) -> Result<Response, Fail> {
        let method = if method.is_empty() { "GET" } else { method };
        let mut c = Call { timeout, max: MAX_AUDIO, body, ..Call::new(method, url) }.header("Accept", "*/*");
        for (n, v) in headers {
            c = c.header(n, v.as_str().unwrap_or_default());
        }
        if let Some(a) = &self.d.auth {
            c = c.header(&a.header, &a.value.replace("{key}", &self.key));
        }
        if !ok.is_empty() {
            let r = http::call(&c).map_err(|e| Fail::Unreachable(clean(&e, &self.key)))?;
            if ok.contains(&r.status) {
                return Ok(r);
            }
        }
        send(&c, &self.key)
    }

    fn sound(&self, a: Response) -> Result<Audio, Fail> {
        let o = &self.d.result;
        if o.encoding == "body" {
            return Audio::new(a.body, String::new());
        }
        let v = a.json().map_err(Fail::Other)?;
        self.sound_in(&v)
    }

    fn sound_in(&self, v: &Value) -> Result<Audio, Fail> {
        let o = &self.d.result;
        // A file is often an object with its address inside.
        let there = v.pointer(&o.audio).and_then(|x| x.as_str().or(x["url"].as_str())).ok_or_else(|| Fail::Other(format!("no sound at {} in the answer", o.audio)))?;
        let bytes = match o.encoding.as_str() {
            "url" => download(there, &self.d.submit.url)?,
            "hex" => hex(there).unwrap_or_default(),
            // Also `data:audio/wav;base64,...`
            _ => base64(there.rsplit(',').next().unwrap_or("")).unwrap_or_default(),
        };
        Audio::new(bytes, v.pointer(&o.lyrics).filter(|_| !o.lyrics.is_empty()).and_then(Value::as_str).unwrap_or("").to_string())
    }
}

impl Service for Custom {
    fn test(&mut self) -> Result<Tested, Fail> {
        match &self.d.test {
            Some(t) => self.ask(&t.method, &self.text(&t.url, &Request::default(), "", escape), &Map::new(), None, SHORT, &t.ok).map(|_| Tested::default()),
            // It has no free request: only that the file is a good one.
            None => Ok(Tested::default()),
        }
    }

    fn submit(&mut self, r: &Request) -> Result<Submitted, Fail> {
        let s = &self.d.submit;
        let url = self.text(&s.url, r, "", escape);
        let method = if s.method.is_empty() { "POST" } else { &s.method };
        let a = if let Some(f) = &s.form {
            let fields: Vec<(&str, String)> = f
                .iter()
                .filter_map(|(k, v)| {
                    Some((k.as_str(), match self.fill(v, r)? {
                        Value::String(s) => s,
                        v => v.to_string(),
                    }))
                })
                .collect();
            let (kind, b) = super::services::form(&fields);
            self.ask(method, &url, &s.headers, Some((&kind, &b)), LONG, &[])?
        } else {
            let b = s.json.as_ref().and_then(|j| self.fill(j, r)).map(|v| v.to_string());
            self.ask(method, &url, &s.headers, b.as_ref().map(|b| ("application/json", b.as_bytes())), LONG, &[])?
        };
        if s.id.is_empty() {
            return self.sound(a).map(Submitted::Done);
        }
        let v = a.json().map_err(Fail::Other)?;
        let id = v.pointer(&s.id).and_then(id_of).ok_or_else(|| Fail::Other(format!("no job at {} in the answer", s.id)))?;
        Ok(Submitted::Waiting(Ticket { id, queue: String::new() }))
    }

    fn progress(&mut self, t: &Ticket) -> Result<Progress, Fail> {
        let s = self.d.status.clone().unwrap_or_default();
        let v = self.ask("GET", &self.text(&s.url, &Request::default(), &t.id, escape), &Map::new(), None, SHORT, &[])?.json().map_err(Fail::Other)?;
        let state = v.pointer(&s.state).map(|x| x.as_str().map_or_else(|| x.to_string(), str::to_string)).unwrap_or_default();
        let is = |l: &[String]| l.iter().any(|x| x.eq_ignore_ascii_case(&state));
        let out = if is(&s.done) {
            Ok(Progress::Ready)
        } else if is(&s.failed) {
            let why = v.pointer(&s.error).filter(|_| !s.error.is_empty()).map(|x| x.as_str().map_or_else(|| x.to_string(), str::to_string)).unwrap_or(state);
            Err(Fail::Refused(clean(&why, &self.key)))
        } else if is(&s.queued) {
            Ok(Progress::Queued)
        } else {
            let at = v.pointer(&s.progress).filter(|_| !s.progress.is_empty()).and_then(Value::as_f64).map(|f| if f > 1.0 { f / 100.0 } else { f }.clamp(0.0, 1.0) as f32);
            Ok(Progress::Running(at))
        };
        self.last = v;
        out
    }

    fn fetch(&mut self, t: &Ticket) -> Result<Audio, Fail> {
        if self.d.result.url.is_empty() {
            return self.sound_in(&self.last);
        }
        self.sound(self.ask("GET", &self.text(&self.d.result.url, &Request::default(), &t.id, escape), &Map::new(), None, LONG, &[])?)
    }

    fn cancel(&mut self, t: &Ticket) -> Result<(), Fail> {
        match &self.d.cancel {
            Some(c) => self.ask(if c.method.is_empty() { "POST" } else { &c.method }, &self.text(&c.url, &Request::default(), &t.id, escape), &Map::new(), None, SHORT, &c.ok).map(|_| ()),
            None => Err(Fail::Other("this service cannot stop a song".into())),
        }
    }

    fn pace(&self) -> Duration {
        Duration::from_secs(self.d.status.as_ref().map_or(5, |s| if s.every == 0 { 5 } else { s.every.clamp(1, 60) }) as u64)
    }
}
