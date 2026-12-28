//! `generate_image`: pictures drawn on request ([`lite_ai::image`]) by who the
//! user chose in Settings › Assistant › Images, saved in `Pictures/Generated`
//! and shown whole in the chat.
//!
//! A service that is paid asks first, with the price it publishes; "for this
//! chat" holds until the chat's program closes and never comes from the yes
//! given to other tools. A picture of the user's that was not put in this chat
//! asks each time before it leaves the computer.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use lite_ai::image::{self as images, Fail, Kind, Request, Setup};
use lite_ui::i18n;
use serde_json::{json, Value};

use super::{prompt, tools, AskKind, AskReq, Outcome, Reply, Step, Turn};
use crate::attach;

/// The chats where paid pictures were allowed.
static PAID: Mutex<Option<HashSet<String>>> = Mutex::new(None);

fn paid(chat: &str) -> bool {
    PAID.lock().is_ok_and(|p| p.as_ref().is_some_and(|p| p.contains(chat)))
}

/// The schema of the tool, when somebody draws.
pub fn schema(s: &Setup) -> Value {
    let size = if s.kind == Kind::Local { "512x512, quick; 1024x1024 is finer and takes several times longer" } else { "1024x1024" };
    let mut p = json!({
        "prompt": {"type": "string", "description": "What to draw, in English and in detail: subject, setting, light, style. Text to be written in the picture goes in double quotes, as the user wrote it."},
        "size": {"type": "string", "description": format!("WIDTHxHEIGHT in pixels, from 256 to 1536, in the shape that suits the subject (default {size})")},
        "seed": {"type": "integer", "description": "the seed of an earlier picture, to vary it"},
    });
    if s.edits() {
        p["image"] = json!({"type": "string", "description": "the absolute path of a picture to change as the prompt says: one the user attached, one drawn before, or one an app found. The original stays as it is."});
    }
    json!({"type": "function", "function": {
        "name": tools::GENERATE_IMAGE,
        "description": "Draw a picture, or change one. It takes from seconds to minutes, is saved among the user's pictures and is shown in the chat by itself. Call it once for each picture asked for.",
        "parameters": {"type": "object", "properties": p, "required": ["prompt"]}
    }})
}

/// The line of the system prompt.
pub fn rule(s: Option<&Setup>) -> &'static str {
    match s {
        Some(_) => "- Asked for a picture, call generate_image; it shows the picture in the chat itself, so do not link it, only say in a sentence what you drew.",
        None => "- You cannot draw pictures yet: asked for one, say that the user first chooses who draws in Settings, Assistant, Images.",
    }
}

/// `1024x768`, held to what can be drawn; else the default.
fn size(text: &str, default: (u32, u32)) -> (u32, u32) {
    let two = text.trim().to_ascii_lowercase().replace(['*', '×', ' '], "x");
    match two.split_once('x').map(|(w, h)| (w.trim_matches('x').parse::<u32>(), h.trim_matches('x').parse::<u32>())) {
        Some((Ok(w), Ok(h))) if w > 0 && h > 0 => (w.clamp(256, 1536), h.clamp(256, 1536)),
        _ => default,
    }
}

/// The size for a changed picture: its own shape, about a megapixel.
fn like(w: u32, h: u32) -> (u32, u32) {
    let (w, h) = (w.max(1) as f32, h.max(1) as f32);
    let k = (1024.0 * 1024.0 / (w * h)).sqrt();
    let side = |v: f32| (v * k).round().clamp(256.0, 1536.0) as u32;
    (side(w), side(h))
}

/// A few words of the prompt, for the file's name.
fn slug(prompt: &str) -> String {
    let mut s = String::new();
    for w in prompt.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).take(6) {
        if s.len() + w.len() > 48 {
            break;
        }
        if !s.is_empty() {
            s.push('-');
        }
        s.push_str(&w.to_lowercase());
    }
    if s.is_empty() {
        s.push_str("picture");
    }
    s
}

/// `Pictures/Generated`, in the user's own pictures folder.
fn folder() -> PathBuf {
    let home = lite_ai::paths::home();
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home.join(".config"));
    let dirs = lite_ui::filechooser::model::user_dirs(&home, &config);
    dirs.into_iter().find(|d| d.0 == "pictures").map_or_else(|| home.join("Pictures"), |d| d.1).join("Generated")
}

/// Writes the picture under a name nobody has.
fn save(dir: &Path, prompt: &str, p: &images::Picture) -> std::io::Result<PathBuf> {
    use std::io::Write;
    std::fs::create_dir_all(dir)?;
    let base = format!("{}-{}", chrono::Local::now().format("%Y%m%d-%H%M%S"), slug(prompt));
    let mut n = 1;
    loop {
        let name = if n == 1 { format!("{base}.{}", p.ext) } else { format!("{base}-{n}.{}", p.ext) };
        let path = dir.join(name);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                if let Err(e) = f.write_all(&p.bytes) {
                    let _ = std::fs::remove_file(&path);
                    return Err(e);
                }
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 100 => n += 1,
            Err(e) => return Err(e),
        }
    }
}

/// What a failure is to the user, in their language.
fn said(f: &Fail) -> String {
    let (key, reason) = f.message();
    i18n::tf(key, &[("reason", reason)])
}

impl Turn<'_> {
    /// Reads who draws, when a turn or a request begins.
    pub(super) fn load_drawer(&mut self) {
        self.draws = lite_ai::Config::load().images.current().filter(|s| s.missing().is_none()).cloned();
    }

    pub(super) fn draw(&mut self, args: &Value) -> Outcome {
        let word = |k: &str| args.get(k).and_then(Value::as_str).map(str::trim).unwrap_or("");
        let prompt = word("prompt").to_string();
        let Some(s) = self.draws.clone() else {
            return Outcome::Result("Error: nobody draws yet. Tell the user to choose who draws in Settings, Assistant, Images.".into());
        };
        if prompt.is_empty() {
            return Outcome::Result("Error: say in prompt what to draw.".into());
        }
        let mut r = Request { prompt: prompt.clone(), seed: args.get("seed").and_then(Value::as_u64).map(|v| v as u32 & 0x7fff_ffff), ..Request::default() };
        let from = Some(word("image")).filter(|p| !p.is_empty()).map(PathBuf::from);
        let mut shape = if s.kind == Kind::Local { (512, 512) } else { (1024, 1024) };
        if let Some(p) = &from {
            if !s.edits() {
                return Outcome::Result(format!("Error: {} cannot change a picture, only draw new ones.", s.who()));
            }
            if !p.is_absolute() || !attach::is_picture(p) {
                return Outcome::Result("Error: image is the absolute path of a picture.".into());
            }
            let Some((b, w, h)) = attach::for_change(p) else {
                return Outcome::Result(format!("Error: {} is not a picture that can be read.", p.display()));
            };
            (r.image, shape) = (Some(b), like(w, h));
        }
        (r.width, r.height) = size(word("size"), shape);

        // Whose picture leaves the computer, and who is paid.
        let away = !matches!(s.kind, Kind::Local) && lite_ai::url::local_key(&s.url).is_none();
        let stranger = away && from.as_ref().is_some_and(|p| !self.shown.contains(p));
        let pays = s.kind.is_service() && !paid(&self.inp.conversation);
        if (stranger || pays) && !self.consented {
            if self.inp.voice {
                let (first, params) = self.parked.get_or_insert_with(|| (tools::GENERATE_IMAGE.to_string(), args.clone()));
                self.asked_aloud = true;
                return Outcome::Result(prompt::consent_aloud(first, params));
            }
            let mut code = prompt.clone();
            if let Some(p) = &from {
                code.push_str(&format!("\n{}", p.display()));
            }
            let who = s.who();
            let text = match s.price().filter(|_| s.kind.is_service()) {
                Some(p) => i18n::tf("lite.chat.image.ask_price", &[("who", &who), ("price", &format!("${p:.2}"))]),
                None => i18n::tf("lite.chat.image.ask", &[("who", &who)]),
            };
            let req = AskReq {
                id: 0,
                kind: AskKind::Approval,
                title: String::new(),
                text,
                code: super::ends(&code, super::CODE_CAP),
                app: i18n::t("chat.generatedImage").to_string(),
                icon: "ui/image".into(),
                steps: Vec::new(),
                options: Vec::new(),
                allow_text: false,
                secret: false,
                foreign: false,
            };
            match self.ask_user(req) {
                None => return Outcome::Stopped,
                Some(Reply::Allow) => {}
                Some(Reply::AllowChat) => {
                    if let Ok(mut p) = PAID.lock() {
                        p.get_or_insert_with(HashSet::new).insert(self.inp.conversation.clone());
                    }
                }
                Some(_) => return Outcome::Result(prompt::DENIED.into()),
            }
        }
        self.step(Step::Drawing(0.0));
        let local = s.kind == Kind::Local;
        if local {
            // The model that talks may hold the card the picture needs: it gives it back, and
            // loads again when it speaks next.
            self.busy = None;
            lite_ai::launch::make_room(&lite_ai::Config::load(), &self.inp.ep.base, &images::local::roomy);
        }
        let stop = AtomicBool::new(false);
        let ended = AtomicBool::new(false);
        let (cancel, out) = (self.cancel, self.out);
        let drawn = std::thread::scope(|t| {
            t.spawn(|| {
                while !ended.load(Ordering::Relaxed) {
                    if cancel.is_cancelled() {
                        stop.store(true, Ordering::Relaxed);
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            });
            let r = images::draw(&s, &r, &stop, &mut |p| out.send(super::Ev::Step(Step::Drawing(p))));
            ended.store(true, Ordering::Relaxed);
            r
        });
        self.step(Step::Thinking);
        if drawn == Err(Fail::Cancelled) {
            return Outcome::Stopped;
        }
        let mut record = json!({"action": tools::GENERATE_IMAGE, "app": "lite-photos", "app_label": s.who(), "icon": "ui/image", "params": {"title": prompt}});
        let done = drawn.map_err(|e| (said(&e), e.to_string())).and_then(|p| save(&folder(), &prompt, &p).map_err(|e| (e.to_string(), e.to_string())));
        let result = match done {
            Ok(path) => {
                let (w, h) = ::image::image_dimensions(&path).unwrap_or((r.width, r.height));
                record["ok"] = json!(true);
                record["picture"] = json!(path);
                record["drawn"] = json!([w, h]);
                self.shown.insert(path.clone());
                let mut said = json!({"saved": path, "width": w, "height": h, "note": "The chat already shows it to the user."});
                if let Some(seed) = r.seed {
                    said["seed"] = json!(seed);
                }
                said.to_string()
            }
            Err((shown, told)) => {
                record["ok"] = json!(false);
                record["error"] = json!(shown);
                format!("Error: the picture was not drawn: {told}")
            }
        };
        self.out.send(super::Ev::Tool(record));
        if local {
            if let Err(e) = self.keep_server() {
                eprintln!("lite-chat: {e}");
            }
        }
        Outcome::Result(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_names() {
        assert_eq!(size("1024x768", (512, 512)), (1024, 768));
        assert_eq!(size("800 × 9000", (512, 512)), (800, 1536));
        assert_eq!(size("large", (512, 512)), (512, 512));
        assert_eq!(like(4000, 3000), (1182, 887));
        assert_eq!(slug("A red fox, asleep in ../fresh snow at dawn"), "a-red-fox-asleep-in-fresh");
        assert_eq!(slug("***"), "picture");
    }

    #[test]
    fn a_picture_never_takes_anothers_place() {
        let dir = std::env::temp_dir().join(format!("lite-chat-images-{}", std::process::id()));
        let p = images::Picture { bytes: vec![1, 2, 3], ext: "png" };
        let (a, b) = (save(&dir, "fox", &p).unwrap(), save(&dir, "fox", &p).unwrap());
        assert!(a != b && std::fs::read(b).unwrap() == [1, 2, 3]);
        let _ = std::fs::remove_dir_all(dir);
    }
}
