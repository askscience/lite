//! Drawing pictures: a purpose of its own beside the chat, its summaries and
//! the songs, with its own setups ([`Images`] in `ai.json`). Nobody draws until
//! the user chooses who.
//!
//! | Kind | Who draws |
//! |---|---|
//! | [`Kind::Local`] | stable-diffusion.cpp on this computer, one process per picture ([`local`]) |
//! | [`Kind::Server`] | a server that speaks OpenAI's image API: stable-diffusion.cpp's, LocalAI, a service not listed |
//! | [`Kind::WebUi`] | AUTOMATIC1111 or Forge |
//! | [`Kind::OpenAi`], [`Kind::Google`], [`Kind::Flux`], [`Kind::Recraft`], [`Kind::MiniMax`] | a service, through its public documented API |
//!
//! [`draw`] is the whole of it: it blocks until the picture is there, tells how
//! far it is and gives up when asked to. A request with a picture in it changes
//! that picture. The key goes in a header, never into an error or a log.

pub mod local;
mod services;

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub use crate::service::Fail;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Local,
    Server,
    WebUi,
    OpenAi,
    Google,
    Flux,
    Recraft,
    MiniMax,
}

/// In the order Settings offers them.
pub const KINDS: [Kind; 8] = [Kind::Local, Kind::Server, Kind::WebUi, Kind::OpenAi, Kind::Google, Kind::Flux, Kind::Recraft, Kind::MiniMax];

/// What is kept of one way of drawing: one for each kind.
#[derive(Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Setup {
    pub kind: Kind,
    /// A server's address; for a service, empty (its own).
    pub url: String,
    pub api_key: String,
    /// Empty: the first of [`models`].
    pub model: String,
    /// [`Kind::Local`]: one of [`local::QUALITIES`]; empty: the first.
    pub quality: String,
}

impl std::fmt::Debug for Setup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Setup")
            .field("kind", &self.kind)
            .field("url", &self.url)
            .field("api_key", &crate::config::redact(&self.api_key))
            .field("model", &self.model)
            .field("quality", &self.quality)
            .finish()
    }
}

/// The pictures' part of `ai.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Images {
    /// Who draws; `None`: nobody.
    pub active: Option<Kind>,
    pub setups: Vec<Setup>,
}

impl Images {
    /// The one in use.
    pub fn current(&self) -> Option<&Setup> {
        self.setups.iter().find(|s| Some(s.kind) == self.active)
    }

    pub fn current_mut(&mut self) -> Option<&mut Setup> {
        let k = self.active;
        self.setups.iter_mut().find(|s| Some(s.kind) == k)
    }

    /// Uses `kind`, with what was kept of it. `None`: nobody draws; the rest stays for later.
    pub fn choose(&mut self, kind: Option<Kind>) {
        self.active = kind;
        if let Some(kind) = kind.filter(|k| !self.setups.iter().any(|s| s.kind == *k)) {
            self.setups.push(Setup { kind, ..Setup::default() });
        }
    }
}

/// What a service says of itself in its documentation, read on [`READ_ON`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Facts {
    pub key_url: &'static str,
    pub price_url: &'static str,
    pub terms_url: &'static str,
    /// Something a user must know before choosing it: a message key.
    pub note: &'static str,
}

/// When the facts and prices here were read.
pub const READ_ON: &str = "2026-12-26";

impl Kind {
    /// Its own name, never translated (empty for the ones that have none).
    pub fn name(self) -> &'static str {
        match self {
            Kind::Local | Kind::Server => "",
            Kind::WebUi => "Stable Diffusion WebUI / Forge",
            Kind::OpenAi => "OpenAI",
            Kind::Google => "Google Gemini",
            Kind::Flux => "FLUX (Black Forest Labs)",
            Kind::Recraft => "Recraft",
            Kind::MiniMax => "MiniMax",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Kind::Local => "local",
            Kind::Server => "server",
            Kind::WebUi => "webui",
            Kind::OpenAi => "openai",
            Kind::Google => "google",
            Kind::Flux => "flux",
            Kind::Recraft => "recraft",
            Kind::MiniMax => "minimax",
        }
    }

    pub fn by_id(id: &str) -> Option<Kind> {
        KINDS.into_iter().find(|k| k.id() == id)
    }

    /// A service on the internet that asks to be paid.
    pub fn is_service(self) -> bool {
        !matches!(self, Kind::Local | Kind::Server | Kind::WebUi)
    }

    pub fn facts(self) -> Facts {
        match self {
            Kind::OpenAi => Facts {
                key_url: "https://platform.openai.com/api-keys",
                price_url: "https://developers.openai.com/api/docs/pricing",
                terms_url: "https://openai.com/policies/services-agreement/",
                note: "lite.images.note.openai",
            },
            Kind::Google => Facts {
                key_url: "https://aistudio.google.com/apikey",
                price_url: "https://ai.google.dev/gemini-api/docs/pricing",
                terms_url: "https://ai.google.dev/gemini-api/terms",
                note: "lite.images.note.google",
            },
            Kind::Flux => Facts {
                key_url: "https://dashboard.bfl.ai",
                price_url: "https://bfl.ai/pricing",
                terms_url: "https://bfl.ai/legal/developer-terms-of-service",
                note: "",
            },
            Kind::Recraft => Facts {
                key_url: "https://www.recraft.ai/app/api/api-keys",
                price_url: "https://www.recraft.ai/docs/api-reference/pricing",
                terms_url: "https://www.recraft.ai/legal/developer-terms",
                note: "",
            },
            Kind::MiniMax => Facts {
                key_url: "https://platform.minimax.io/user-center/basic-information/interface-key",
                price_url: "https://platform.minimax.io/docs/pricing/overview",
                terms_url: "https://platform.minimax.io/protocol/terms-of-service",
                note: "",
            },
            _ => Facts::default(),
        }
    }
}

/// The models to choose from, the first the one used unless another is asked
/// for. Empty: there is nothing to choose.
pub fn models(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::Local => &["z-image", "qwen-image-2.1"],
        Kind::Server | Kind::WebUi => &[],
        Kind::OpenAi => &["gpt-image-2.6-flare", "gpt-image-2.6-sunburst", "gpt-image-2.5-flare", "gpt-image-2.5-sunburst"],
        Kind::Google => &["gemini-nano-banana-3", "gemini-nano-banana-2.1", "gemini-3-pro-image", "gemini-3.1-flash-lite-image"],
        Kind::Flux => &["flux-3.1-image", "flux-3-image", "flux-3-image-klein"],
        Kind::Recraft => &["recraftv4_1", "recraftv4_1_flash_v2", "recraftv4_1_pro"],
        Kind::MiniMax => &["MiniMax-H3-Image", "MiniMax-H3-Image-Highspeed"],
    }
}

impl Setup {
    /// The model asked for, or the first one.
    pub fn model(&self) -> &str {
        match self.model.trim() {
            "" => models(self.kind).first().copied().unwrap_or(""),
            m => m,
        }
    }

    /// About what one picture costs, US dollars, where the service publishes it: at the size
    /// and quality asked for here (about one megapixel).
    pub fn price(&self) -> Option<f64> {
        Some(match (self.kind, self.model()) {
            (Kind::OpenAi, "gpt-image-2.6-flare" | "gpt-image-2.6-sunburst") => 0.05,
            (Kind::Google, "gemini-nano-banana-3") => 0.04,
            (Kind::Flux, "flux-3.1-image") => 0.03,
            (Kind::Flux, "flux-3-image-klein") => 0.01,
            (Kind::Recraft, "recraftv4_1") => 0.04,
            (Kind::Recraft, "recraftv4_1_flash_v2") => 0.01,
            (Kind::Recraft, "recraftv4_1_pro") => 0.21,
            (Kind::MiniMax, "MiniMax-H3-Image") => 0.02,
            _ => return None,
        })
    }

    /// Who draws, in words of its own: the service's name, the model here.
    pub fn who(&self) -> String {
        match self.kind {
            Kind::Local => local::family(self.model()).label.to_string(),
            Kind::Server => crate::url::host_of(&self.url),
            k => k.name().to_string(),
        }
    }

    /// Whether it can change a picture it is given.
    pub fn edits(&self) -> bool {
        match self.kind {
            Kind::Local => local::Here::of(local::QWEN.id, &self.quality).ready(),
            Kind::Recraft => self.model() != "recraftv4_1_flash_v2",
            _ => true,
        }
    }

    /// What is still missing before a picture can be asked for: a message key.
    pub fn missing(&self) -> Option<&'static str> {
        match self.kind {
            Kind::Local => {
                let here = local::Here::of(self.model(), &self.quality);
                if here.engine.is_none() {
                    Some("lite.images.need.engine")
                } else {
                    (!here.missing.is_empty()).then_some("lite.images.need.model")
                }
            }
            Kind::Server | Kind::WebUi => crate::url::Url::parse(&self.url).is_none().then_some("lite.music.need.address"),
            _ => self.api_key.trim().is_empty().then_some("lite.music.need.key"),
        }
    }
}

/// What to draw.
#[derive(Clone, Debug, Default)]
pub struct Request {
    pub prompt: String,
    pub width: u32,
    pub height: u32,
    /// The same seed draws the same picture, where there are seeds.
    pub seed: Option<u32>,
    /// A PNG or JPEG file to change as the prompt says.
    pub image: Option<Vec<u8>>,
}

/// The sides a picture may have, and their total.
pub const SIDES: (u32, u32) = (256, 2048);

impl Request {
    /// The size, both sides a multiple of `step`, within what every one can take.
    pub fn sized(&self, step: u32, max: u32) -> (u32, u32) {
        let fit = |v: u32| (v.clamp(SIDES.0, max) / step).max(1) * step;
        (fit(self.width), fit(self.height))
    }

    /// The nearest of the shapes a service offers (`16:9`).
    pub fn ratio(&self, of: &[&'static str]) -> &'static str {
        let want = (self.width.max(1) as f32 / self.height.max(1) as f32).ln();
        let far = |r: &str| {
            let (w, h) = r.split_once(':').unwrap_or(("1", "1"));
            (w.parse::<f32>().unwrap_or(1.0) / h.parse::<f32>().unwrap_or(1.0)).ln() - want
        };
        of.iter().copied().min_by(|a, b| far(a).abs().total_cmp(&far(b).abs())).unwrap_or("1:1")
    }
}

#[derive(Clone, Default, PartialEq)]
pub struct Picture {
    pub bytes: Vec<u8>,
    /// `png`, `jpg`, `webp`: from its first bytes.
    pub ext: &'static str,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({} bytes, {})", self.bytes.len(), self.ext)
    }
}

/// The kind of a picture file by its first bytes.
pub fn ext_of(b: &[u8]) -> Option<&'static str> {
    match b {
        b if b.starts_with(b"\x89PNG\r\n\x1a\n") => Some("png"),
        b if b.starts_with(&[0xff, 0xd8, 0xff]) => Some("jpg"),
        b if b.len() > 12 && b.starts_with(b"RIFF") && &b[8..12] == b"WEBP" => Some("webp"),
        _ => None,
    }
}

impl Picture {
    /// `Err` when the bytes are no picture.
    pub fn new(bytes: Vec<u8>) -> Result<Picture, Fail> {
        let ext = ext_of(&bytes).ok_or_else(|| Fail::Other("the answer is not a picture".into()))?;
        Ok(Picture { bytes, ext })
    }
}

/// Draws a picture. `step` hears how far it is, 0 to 1, where that is known; `stop` gives up.
pub fn draw(s: &Setup, r: &Request, stop: &AtomicBool, step: &mut dyn FnMut(f32)) -> Result<Picture, Fail> {
    match s.missing() {
        Some("lite.music.need.key") => return Err(Fail::Key),
        Some(m) => return Err(Fail::Other(m.rsplit('.').next().unwrap_or(m).to_string() + " missing")),
        None => {}
    }
    match s.kind {
        Kind::Local => local::draw(s, r, stop, step),
        _ => services::draw(s, r, stop, step),
    }
}

/// Whether it answers and takes the key, with a request that costs nothing: the credit left
/// in the service's own words, where it says.
pub fn test(s: &Setup) -> Result<Option<String>, Fail> {
    match (s.kind, s.missing()) {
        (_, Some("lite.music.need.key")) => Err(Fail::Key),
        (_, Some(m)) => Err(Fail::Other(m.into())),
        // The files are there; trying them would load gigabytes.
        (Kind::Local, None) => Ok(None),
        _ => services::test(s),
    }
}

/// A picture takes this long at the most.
const PATIENCE: Duration = Duration::from_secs(1200);

#[cfg(test)]
mod tests;
