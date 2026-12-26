//! The servers and the services, each through its public documented API
//! ([`Kind::facts`] has the pages).

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::*;
use crate::http::{Call, Response};
use crate::service::{base64, clean, form_of, send, to_base64, Part};

/// A 2K picture as PNG, in base64, with room.
const MAX: usize = 64 << 20;
const SHORT: Duration = Duration::from_secs(30);
/// The services say up to five minutes; one asks for ten.
const LONG: Duration = Duration::from_secs(600);

struct Api<'a> {
    base: String,
    key: &'a str,
    auth: (&'static str, &'static str),
    stop: &'a AtomicBool,
}

impl<'a> Api<'a> {
    fn new(s: &'a Setup, stop: &'a AtomicBool) -> Api<'a> {
        let (own, auth) = match s.kind {
            Kind::OpenAi => ("https://api.openai.com/v1", ("Authorization", "Bearer ")),
            Kind::Google => ("https://generativelanguage.googleapis.com/v1beta", ("x-goog-api-key", "")),
            Kind::Flux => ("https://api.bfl.ai/v1", ("x-key", "")),
            Kind::Recraft => ("https://external.api.recraft.ai/v1", ("Authorization", "Bearer ")),
            Kind::MiniMax => ("https://api.minimax.io/v1", ("Authorization", "Bearer ")),
            _ => ("", ("Authorization", "Bearer ")),
        };
        let mut base = match s.url.trim().trim_end_matches('/') {
            "" => own.to_string(),
            u => u.to_string(),
        };
        // `http://host:port` alone is what people know of their server.
        if s.kind == Kind::Server && crate::url::Url::parse(&base).is_some_and(|u| u.path.trim_matches('/').is_empty()) {
            base.push_str("/v1");
        }
        Api { base, key: s.api_key.trim(), auth, stop }
    }

    fn call(&self, method: &str, url: &str, body: Option<(&str, &[u8])>, timeout: Duration) -> Result<Response, Fail> {
        let full = if url.contains("://") { url.to_string() } else { format!("{}{url}", self.base) };
        let mut c = Call { timeout, max: MAX, body, stop: Some(self.stop), ..Call::new(method, &full) };
        if !self.key.is_empty() {
            c = c.header(self.auth.0, &format!("{}{}", self.auth.1, self.key));
        }
        let r = send(&c, self.key);
        if self.stop.load(Ordering::Relaxed) {
            return Err(Fail::Cancelled);
        }
        r
    }

    fn get(&self, path: &str) -> Result<Value, Fail> {
        self.call("GET", path, None, SHORT)?.json().map_err(Fail::Other)
    }

    fn post(&self, path: &str, body: &Value) -> Result<Value, Fail> {
        self.call("POST", path, Some(("application/json", body.to_string().as_bytes())), LONG)?.json().map_err(Fail::Other)
    }

    /// A finished picture behind an address: without the key, which is not for whoever stores
    /// the files. A service on the internet hands out https addresses only.
    fn download(&self, url: &str) -> Result<Picture, Fail> {
        if !url.starts_with("https://") && !self.base.starts_with("http://") {
            return Err(Fail::Other("the picture's address is not https".into()));
        }
        let c = Call { timeout: LONG, max: MAX, stop: Some(self.stop), ..Call::new("GET", url).header("Accept", "image/*") };
        Picture::new(send(&c, "")?.body)
    }

    /// The first picture of an answer shaped as OpenAI's.
    fn first(&self, v: &Value) -> Result<Picture, Fail> {
        let d = &v["data"][0];
        if let Some(p) = d["b64_json"].as_str().filter(|b| !b.is_empty()) {
            return decoded(p);
        }
        match d["url"].as_str().filter(|u| !u.is_empty()) {
            Some(u) => self.download(u),
            None => Err(refused(d["error"]["message"].as_str().unwrap_or("no picture in the answer"), self.key)),
        }
    }
}

fn decoded(b64: &str) -> Result<Picture, Fail> {
    // Some put `data:image/png;base64,` before it.
    let b = b64.rsplit(',').next().unwrap_or(b64);
    Picture::new(base64(b).ok_or_else(|| Fail::Other("the picture could not be read".into()))?)
}

fn refused(why: &str, key: &str) -> Fail {
    Fail::Refused(clean(why, key))
}

fn mime(b: &[u8]) -> &'static str {
    if ext_of(b) == Some("png") { "image/png" } else { "image/jpeg" }
}

fn data_url(b: &[u8]) -> String {
    format!("data:{};base64,{}", mime(b), to_base64(b))
}

const WIDE: [&str; 10] = ["1:1", "2:3", "3:2", "3:4", "4:3", "4:5", "5:4", "9:16", "16:9", "21:9"];

pub fn draw(s: &Setup, r: &Request, stop: &AtomicBool, step: &mut dyn FnMut(f32)) -> Result<Picture, Fail> {
    let api = Api::new(s, stop);
    let image = r.image.as_deref();
    match s.kind {
        Kind::Server => {
            let (w, h) = r.sized(64, 2048);
            let size = format!("{w}x{h}");
            let mut fields = vec![("prompt", Part::Text(&r.prompt)), ("size", Part::Text(&size)), ("n", Part::Text("1"))];
            // Refused by some, wanted by others: only when the user named one.
            if !s.model().is_empty() {
                fields.push(("model", Part::Text(s.model())));
            }
            let v = match image {
                Some(b) => {
                    fields.push(("image", Part::File(if ext_of(b) == Some("png") { "image.png" } else { "image.jpg" }, mime(b), b)));
                    let (ct, body) = form_of(&fields);
                    api.call("POST", "/images/edits", Some((&ct, &body)), PATIENCE)?.json().map_err(Fail::Other)?
                }
                None => {
                    let mut b = json!({ "prompt": r.prompt, "size": size, "n": 1 });
                    if !s.model().is_empty() {
                        b["model"] = json!(s.model());
                    }
                    api.call("POST", "/images/generations", Some(("application/json", b.to_string().as_bytes())), PATIENCE)?.json().map_err(Fail::Other)?
                }
            };
            api.first(&v)
        }
        Kind::WebUi => webui(&api, r, step),
        Kind::OpenAi => {
            let (w, h) = r.sized(16, 2048);
            // The smallest picture it takes.
            let (w, h) = if w * h < 655_360 { grown(w, h, 16, 655_360) } else { (w, h) };
            let mut b = json!({ "model": s.model(), "prompt": r.prompt, "size": format!("{w}x{h}"), "quality": "high", "output_format": "png" });
            match image {
                Some(p) => {
                    b["images"] = json!([{ "image_url": data_url(p) }]);
                    api.first(&api.post("/images/edits", &b)?)
                }
                None => api.first(&api.post("/images/generations", &b)?),
            }
        }
        Kind::MiniMax => {
            let mut b = json!({ "model": s.model(), "prompt": r.prompt, "aspect_ratio": r.ratio(&WIDE), "area": area(r), "output_format": "png", "response_format": "b64_json" });
            match image {
                Some(p) => {
                    b["images"] = json!([{ "image_url": data_url(p) }]);
                    api.first(&api.post("/images/edits", &b)?)
                }
                None => api.first(&api.post("/images/generations", &b)?),
            }
        }
        Kind::Recraft => {
            let mut b = json!({ "model": s.model(), "prompt": r.prompt, "response_format": "b64_json", "image_format": "png" });
            if let Some(n) = r.seed {
                b["random_seed"] = json!(n);
            }
            let path = match image {
                Some(p) => {
                    b["image_url"] = json!(data_url(p));
                    b["strength"] = json!(0.5);
                    "/images/imageToImage"
                }
                None => {
                    b["size"] = json!(r.ratio(&["1:1", "2:1", "1:2", "3:2", "2:3", "4:3", "3:4", "5:4", "4:5", "16:9", "9:16"]));
                    "/images/generations"
                }
            };
            // No money left is a 400 like any other: only its code tells.
            match api.post(path, &b) {
                Err(Fail::Refused(e)) if e.contains("not_enough_credits") || e.to_lowercase().contains("not enough credits") => Err(Fail::Credit),
                v => api.first(&v?),
            }
        }
        Kind::Google => google(&api, s, r, image),
        Kind::Flux => flux(&api, s, r, image),
        Kind::Local => Err(Fail::Other("not a server".into())),
    }
}

/// The same shape with at least `least` pixels.
fn grown(w: u32, h: u32, step: u32, least: u32) -> (u32, u32) {
    let k = (least as f64 / (w as f64 * h as f64)).sqrt();
    let up = |v: u32| ((v as f64 * k / step as f64).ceil() as u32) * step;
    (up(w), up(h))
}

fn area(r: &Request) -> &'static str {
    if r.width.max(r.height) > 1600 { "2K" } else { "1K" }
}

fn google(api: &Api, s: &Setup, r: &Request, image: Option<&[u8]>) -> Result<Picture, Fail> {
    let mut parts = vec![json!({ "text": r.prompt })];
    if let Some(b) = image {
        parts.push(json!({ "inline_data": { "mime_type": mime(b), "data": to_base64(b) } }));
    }
    let mut shape = json!({ "imageSize": area(r) });
    // Without a shape a changed picture keeps its own.
    if image.is_none() {
        shape["aspectRatio"] = json!(r.ratio(&WIDE));
    }
    let v = api.post(
        &format!("/models/{}:generateContent", s.model()),
        &json!({ "contents": [{ "parts": parts }], "generationConfig": { "responseModalities": ["TEXT", "IMAGE"], "imageConfig": shape } }),
    )?;
    let c = &v["candidates"][0];
    let parts = c["content"]["parts"].as_array().map(Vec::as_slice).unwrap_or_default();
    // Thinking models send their drafts too: the last one is the picture.
    let data = parts.iter().filter(|p| p["thought"] != true).rev().find_map(|p| p["inlineData"]["data"].as_str().or(p["inline_data"]["data"].as_str()));
    match data {
        Some(d) => decoded(d),
        None => {
            let why = v["promptFeedback"]["blockReason"].as_str().or(c["finishMessage"].as_str()).or(c["finishReason"].as_str());
            let said = parts.iter().find_map(|p| p["text"].as_str());
            Err(refused(why.filter(|w| *w != "STOP").or(said).unwrap_or("no picture in the answer"), api.key))
        }
    }
}

fn flux(api: &Api, s: &Setup, r: &Request, image: Option<&[u8]>) -> Result<Picture, Fail> {
    let mut b = json!({ "prompt": r.prompt });
    b["aspect_ratio"] = match image {
        Some(p) => {
            b["images"] = json!([to_base64(p)]);
            json!("match_first_image")
        }
        None => json!(r.ratio(&WIDE)),
    };
    b["resolution"] = json!(if area(r) == "2K" { "2k" } else { "1k" });
    if s.model() == "flux-3.1-image" {
        b["output_format"] = json!("png");
    }
    if let Some(n) = r.seed.filter(|_| s.model() == "flux-3-image-klein") {
        b["seed"] = json!(n);
    }
    let v = api.post(&format!("/{}", s.model()), &b)?;
    let at = v["polling_url"].as_str().unwrap_or_default().to_string();
    // The key goes along: only to the service itself.
    let host = crate::url::host_of(&at);
    if !(host.ends_with(".bfl.ai") && at.starts_with("https://") || host == crate::url::host_of(&api.base)) {
        return Err(Fail::Other("the service's answer names another host".into()));
    }
    let began = Instant::now();
    let mut away = 0;
    loop {
        match api.get(&at) {
            Ok(v) => match v["status"].as_str().unwrap_or("") {
                "Ready" => return api.download(v["result"]["sample"].as_str().unwrap_or_default()),
                "Pending" | "Reasoning" | "Generating" => away = 0,
                bad => {
                    let why = v["details"]["Moderation Reasons"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")).unwrap_or_default();
                    let text = if why.is_empty() { bad.to_string() } else { format!("{bad}: {why}") };
                    return Err(if bad.contains("Moderated") { refused(&text, api.key) } else { Fail::Other(clean(&text, api.key)) });
                }
            },
            // What is paid for is not given up at the first lost packet.
            Err(Fail::Unreachable(_) | Fail::Busy) if away < 20 => away += 1,
            Err(e) => return Err(e),
        }
        if began.elapsed() > PATIENCE {
            return Err(Fail::Other("it took too long".into()));
        }
        let wait = if api.base.starts_with("http://127.") { 5 } else { 1000 };
        std::thread::sleep(Duration::from_millis(wait));
    }
}

/// AUTOMATIC1111 and Forge: the answer comes at the end, how far it is from another address.
fn webui(api: &Api, r: &Request, step: &mut dyn FnMut(f32)) -> Result<Picture, Fail> {
    let (w, h) = r.sized(64, 2048);
    let mut b = json!({ "prompt": r.prompt, "width": w, "height": h, "seed": r.seed.map_or(-1, i64::from) });
    let path = match r.image.as_deref() {
        Some(p) => {
            b["init_images"] = json!([to_base64(p)]);
            "/sdapi/v1/img2img"
        }
        None => "/sdapi/v1/txt2img",
    };
    let body = b.to_string();
    let answer = std::thread::scope(|s| {
        let work = s.spawn(|| api.call("POST", path, Some(("application/json", body.as_bytes())), PATIENCE));
        let mut asked = Instant::now();
        while !work.is_finished() {
            std::thread::sleep(Duration::from_millis(20));
            if asked.elapsed() > Duration::from_secs(1) {
                if let Some(p) = api.get("/sdapi/v1/progress?skip_current_image=true").ok().and_then(|v| v["progress"].as_f64()) {
                    step(p.clamp(0.0, 1.0) as f32);
                }
                asked = Instant::now();
            }
        }
        work.join().unwrap_or(Err(Fail::Cancelled))
    });
    if matches!(answer, Err(Fail::Cancelled)) {
        // It would draw on for nobody.
        let c = Call { timeout: Duration::from_secs(5), body: Some(("application/json", b"{}")), ..Call::new("POST", "") };
        let url = format!("{}/sdapi/v1/interrupt", api.base);
        let _ = crate::http::call(&Call { url: &url, ..c });
    }
    let v = answer?.json().map_err(Fail::Other)?;
    decoded(v["images"][0].as_str().ok_or_else(|| Fail::Other("no picture in the answer".into()))?)
}

pub fn test(s: &Setup) -> Result<Option<String>, Fail> {
    let stop = AtomicBool::new(false);
    let api = Api::new(s, &stop);
    match s.kind {
        Kind::WebUi => api.get("/sdapi/v1/samplers").map(|_| None),
        Kind::Flux => api.get("/credits").map(|v| v["credits"].as_f64().map(|c| format!("${:.2}", c / 100.0))),
        Kind::Recraft => api.get("/users/me").map(|v| v["credits"].as_f64().map(|c| format!("${:.2}", c / 1000.0))),
        _ => api.get("/models").map(|_| None),
    }
}
