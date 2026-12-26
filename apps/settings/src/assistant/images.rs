//! Settings › Assistant › Images: who draws the pictures asked for in the chat,
//! with the look of the songs' part. It starts with None and offers every way
//! on every machine; the test asks for nothing that costs. The models of this
//! computer are LiteAura's, in the same four sizes, downloaded here.

use lite_ai::config::Config;
use lite_ai::downloads::jobs::{self, Ask};
use lite_ai::image::{self, local, Images, Kind, KINDS, READ_ON};
use lite_core::theme::{dim, fg};
use lite_ui::button::{tool_button, Button, ButtonKind};
use lite_ui::dialog::Confirm;
use lite_ui::field::{hint, CONTROL_H};
use lite_ui::{i18n, icons, Canvas, Text, R};

use crate::download;

use super::{tr, Action, AiHit, Dialog, Page, Req, Sel, Snap, F, BTN_H, GAP, ICON_BTN};

fn t(key: &str) -> &'static str {
    i18n::tn("lite.settings.images", key)
}

pub enum Change {
    Who(Option<Kind>),
    Model(String),
    Quality(String),
    Texts { kind: Kind, url: String, key: String },
}

impl Change {
    pub fn pick(sel: Sel, v: String) -> Change {
        match sel {
            Sel::ImageWho => Change::Who(Kind::by_id(&v)),
            Sel::ImageQuality => Change::Quality(v),
            _ => Change::Model(v),
        }
    }

    pub fn apply(self, m: &mut Images) {
        match self {
            Change::Who(k) => m.choose(k),
            Change::Model(v) => {
                if let Some(s) = m.current_mut() {
                    s.model = v;
                }
            }
            Change::Quality(v) => {
                if let Some(s) = m.current_mut() {
                    s.quality = v;
                }
            }
            Change::Texts { kind, url, key } => {
                if let Some(s) = m.setups.iter_mut().find(|s| s.kind == kind) {
                    (s.url, s.api_key) = (url, key);
                }
            }
        }
    }
}

/// What was read from the disk about the choice in use.
#[derive(Clone, Default)]
pub struct Seen {
    missing: Option<&'static str>,
    here: local::Here,
    /// Lite downloaded the size in use.
    own: bool,
}

impl Seen {
    pub fn of(cfg: &Config) -> Seen {
        let Some(s) = cfg.images.current().filter(|_| cfg.enabled) else { return Seen::default() };
        if s.kind != Kind::Local {
            return Seen { missing: s.missing(), ..Seen::default() };
        }
        Seen { missing: s.missing(), here: local::Here::of(s.model(), &s.quality), own: local::own(s.model(), &s.quality) }
    }
}

/// Starts the download of what the model in use lacks; the toast to show.
pub fn download() -> Option<(String, bool)> {
    let cfg = Config::load();
    let s = cfg.images.current()?;
    download::ask(&Ask::Add(Box::new(local::job(s.model(), &s.quality)?))).err().map(|e| (e, true))
}

pub fn delete(model: &str, quality: &str) -> Option<(String, bool)> {
    Some(match local::delete(model, quality) {
        Ok(n) => (download::freed(n), false),
        Err(e) => (e.to_string(), true),
    })
}

/// Asks whether the one in use answers: the message, and whether it is bad.
pub fn test(cfg: &Config) -> (String, bool) {
    let Some(s) = cfg.images.current() else { return (String::new(), false) };
    if let Some(k) = s.missing() {
        return (i18n::t(k).to_string(), true);
    }
    match image::test(s) {
        Ok(Some(credit)) => (i18n::tf("lite.settings.music.okCredit", &[("credit", &credit)]), false),
        Ok(None) => (i18n::t("lite.settings.music.ok").to_string(), false),
        Err(e) => {
            let (key, reason) = e.message();
            (i18n::tf(key, &[("reason", reason)]), true)
        }
    }
}

fn kind_label(k: Kind) -> &'static str {
    match k {
        Kind::Local => i18n::t("lite.images.local"),
        Kind::Server => i18n::t("lite.images.server"),
        k => k.name(),
    }
}

pub fn options(sel: Sel, cfg: &Config, values: &mut Vec<String>, labels: &mut Vec<String>) {
    let Some(s) = cfg.images.current().filter(|_| sel != Sel::ImageWho) else {
        values.push(String::new());
        labels.push(i18n::t("lite.settings.music.none").to_string());
        for k in KINDS {
            values.push(k.id().to_string());
            labels.push(kind_label(k).to_string());
        }
        return;
    };
    if sel == Sel::ImageQuality {
        let f = local::family(s.model());
        for (q, w) in local::QUALITIES.into_iter().zip(&f.sizes) {
            values.push(q.to_string());
            labels.push(format!("{} · {}", i18n::tn("settings.images.quality", q), download::size(w.1)));
        }
        return;
    }
    for m in image::models(s.kind) {
        values.push(m.to_string());
        labels.push(if s.kind == Kind::Local { local::family(m).label } else { m }.to_string());
    }
}

pub fn current(sel: Sel, cfg: &Config) -> String {
    let Some(s) = cfg.images.current() else { return String::new() };
    match sel {
        Sel::ImageWho => s.kind.id().to_string(),
        Sel::ImageQuality if s.quality.is_empty() => local::QUALITIES[0].to_string(),
        Sel::ImageQuality => s.quality.clone(),
        _ => s.model().to_string(),
    }
}

impl Page {
    pub(super) fn commit_images(&mut self, cfg: &Config) {
        let Some(s) = cfg.images.current() else { return };
        let (url, key) = (self.text_of(F::ImageUrl), self.text_of(F::ImageKey));
        if url != s.url.trim() || key != s.api_key.trim() {
            self.act(Action::Images(Change::Texts { kind: s.kind, url, key }));
        }
    }

    pub(super) fn click_images(&mut self, hit: AiHit, s: &Snap, text: &Text, win: (f32, f32)) {
        let Some(p) = s.cfg.images.current() else { return };
        match hit {
            AiHit::ImageTest if !self.images_testing => {
                self.images_testing = true;
                self.images_tested = None;
                self.send(Req::ImageTest);
            }
            AiHit::ImageGet => self.act(Action::ImageGet),
            AiHit::ImageDelete => {
                let name = local::family(p.model()).label;
                let mut d = Confirm::new(i18n::tf("settings.models.deleteAsk", &[("model", name)]), i18n::t("settings.models.delete"), i18n::t("common.cancel"), true);
                d.layout(text, win.0, win.1);
                self.dialog = Some(Dialog::ImageDelete(d, p.model().to_string(), p.quality.clone()));
            }
            AiHit::Image(ctl) => {
                if let Some(j) = jobs::of(&s.jobs, local::FAMILY) {
                    self.act(Action::Download(ctl.ask(j)));
                }
            }
            _ => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint_images(&mut self, cv: &mut Canvas, text: &mut Text, x: f32, w: f32, mut y: f32, s: &Snap, hover: &dyn Fn(AiHit) -> f32, hits: &mut Vec<(R, AiHit)>) -> f32 {
        let p = s.cfg.images.current().cloned();
        y = self.label(cv, text, x, y, w, t("who"));
        let label = p.as_ref().map_or(i18n::t("lite.settings.music.none"), |p| kind_label(p.kind));
        self.select(cv, text, (x, y, w, CONTROL_H), Sel::ImageWho, label, hover, hits);
        y += CONTROL_H;
        let Some(p) = p else {
            return y + hint(cv, text, x, y, w, t("hint"), false, &mut self.lines);
        };
        y += GAP;
        let facts = p.kind.facts();
        match p.kind {
            Kind::Local => y = self.images_local(cv, text, x, w, y, s, hover, hits),
            Kind::Server | Kind::WebUi => {
                let usual = if p.kind == Kind::WebUi { "http://192.168.1.10:7860" } else { "http://192.168.1.10:8368" };
                y = self.text_field(cv, text, (x, y, w), w, F::ImageUrl, i18n::t("lite.settings.music.address"), usual, hits) + GAP - 6.0;
                if p.kind == Kind::Server {
                    y = self.text_field(cv, text, (x, y, w), w, F::ImageKey, i18n::t("lite.settings.music.keyOptional"), "", hits) + GAP - 6.0;
                }
            }
            _ => {
                y = self.text_field(cv, text, (x, y, w), w, F::ImageKey, tr("apiKey"), "", hits);
                y += hint(cv, text, x, y, w, &i18n::tf("lite.settings.ai.keyAt", &[("site", facts.key_url.trim_start_matches("https://"))]), false, &mut self.lines) + GAP - 6.0;
                y = self.label(cv, text, x, y, w, tr("model"));
                self.select(cv, text, (x, y, w, CONTROL_H), Sel::ImageModel, p.model(), hover, hits);
                y += CONTROL_H + 4.0;
                let price = match p.price() {
                    Some(usd) => format!("{}. {}", i18n::tf("lite.images.price", &[("price", &format!("{usd:.2}"))]), i18n::tf("lite.settings.music.checked", &[("date", READ_ON)])),
                    None => i18n::tf("lite.music.price.site", &[("site", &lite_ai::url::host_of(facts.price_url))]),
                };
                y += hint(cv, text, x, y, w, &price, false, &mut self.lines);
                if !facts.note.is_empty() {
                    y += hint(cv, text, x, y, w, i18n::t(facts.note), false, &mut self.lines);
                }
            }
        }
        if p.kind != Kind::Local {
            y += hint(cv, text, x, y, w, &i18n::tf("lite.settings.images.sent", &[("name", &p.who())]), false, &mut self.lines);
        }
        y += 8.0;

        let mut buttons = vec![(AiHit::ImageTest, i18n::t("lite.settings.music.test"), icons::check as icons::IconFn, ButtonKind::Secondary)];
        if p.kind.is_service() {
            buttons.push((AiHit::MusicLink(facts.price_url), i18n::t("lite.settings.music.prices"), icons::link, ButtonKind::Ghost));
            buttons.push((AiHit::MusicLink(facts.terms_url), i18n::t("lite.settings.music.terms"), icons::link, ButtonKind::Ghost));
        }
        // On this computer there is nobody to ask: what is missing is said below.
        if p.kind == Kind::Local {
            buttons.clear();
        }
        let widths: Vec<f32> = buttons.iter().map(|b| Button::new(b.1, b.3).icon(b.2).size(12.5).width(&*text)).collect();
        let mut rects = Vec::new();
        let end = if buttons.is_empty() { y - 8.0 } else { lite_ui::data::flow(widths, x, y, w, BTN_H, 6.0, &mut rects) };
        for (r, b) in rects.into_iter().zip(&buttons) {
            let off = b.0 == AiHit::ImageTest && self.images_testing;
            Button::new(b.1, b.3).icon(b.2).size(12.5).disabled(off).paint(cv, text, r, if off { 0.0 } else { hover(b.0) });
            if !off {
                hits.push((r, b.0));
            }
        }
        y = end;
        let line = if self.images_testing { Some((i18n::t("lite.settings.music.testing").to_string(), false)) } else { self.images_tested.clone() };
        if let Some((msg, bad)) = line {
            y += hint(cv, text, x, y, w, &msg, bad, &mut self.lines);
        } else if let Some(k) = s.images.missing.filter(|_| p.kind != Kind::Local) {
            y += hint(cv, text, x, y, w, i18n::t(k), false, &mut self.lines);
        }
        y
    }

    /// The models of this computer: which, its size with the download, the plain facts.
    #[allow(clippy::too_many_arguments)]
    fn images_local(&mut self, cv: &mut Canvas, text: &mut Text, x: f32, w: f32, mut y: f32, s: &Snap, hover: &dyn Fn(AiHit) -> f32, hits: &mut Vec<(R, AiHit)>) -> f32 {
        let Some(p) = s.cfg.images.current() else { return y };
        let f = local::family(p.model());
        let here = &s.images.here;
        let offered = here.engine.is_some() || local::offered();
        let job = jobs::of(&s.jobs, local::FAMILY);
        y = self.label(cv, text, x, y, w, i18n::t("settings.images.model"));
        self.select(cv, text, (x, y, w, CONTROL_H), Sel::ImageModel, f.label, hover, hits);
        y += CONTROL_H;
        let about = if f.id == local::QWEN.id { "settings.images.model.qwenImage.hint" } else { "settings.images.model.zImage.hint" };
        y += hint(cv, text, x, y, w, i18n::t(about), false, &mut self.lines) + GAP - 6.0;

        let button = match job {
            Some(_) => None,
            None if !here.ready() => offered.then_some((AiHit::ImageGet, icons::download as icons::IconFn)),
            None => s.images.own.then_some((AiHit::ImageDelete, icons::trash as icons::IconFn)),
        };
        y = self.label(cv, text, x, y, w, i18n::t("lite.settings.ai.quality"));
        let (_, labels, chosen) = self.options(Sel::ImageQuality);
        let sw = if button.is_some() { w - ICON_BTN - 6.0 } else { w };
        let label = labels.get(chosen.unwrap_or(0)).cloned().unwrap_or_default();
        self.select(cv, text, (x, y, sw, CONTROL_H), Sel::ImageQuality, &label, hover, hits);
        if let Some((hit, ic)) = button {
            let (bx, cy) = (x + w - ICON_BTN / 2.0, y + CONTROL_H / 2.0);
            tool_button(cv, bx, cy, ICON_BTN, ic, if self.acting { dim() } else { fg() }, if self.acting { 0.0 } else { hover(hit) });
            if !self.acting {
                hits.push(((bx - ICON_BTN / 2.0, cy - ICON_BTN / 2.0, ICON_BTN, ICON_BTN), hit));
            }
        }
        y += CONTROL_H;
        if let Some(j) = job {
            y = download::row(cv, text, x, y + 8.0, w, j, AiHit::Image, hover, hits);
        }
        let mut lines = Vec::new();
        if here.ready() {
            lines.push(i18n::t("settings.images.modelReady").to_string());
        } else {
            lines.push(i18n::tf("lite.settings.ai.downloadSize", &[("size", &format!("{:.1}", here.missing_bytes() as f64 / 1e9))]));
            lines.push(if offered { download::from(&format!("{}, github.com", download::HUB)) } else { i18n::tf("lite.settings.download.noEngine", &[("name", "stable-diffusion.cpp")]) });
        }
        lines.push(t("time").into());
        if self.tier != lite_ai::machine::Tier::Gpu {
            // Said, not decided: it stays on offer.
            lines.push(t("small").into());
        }
        if f.id != local::QWEN.id {
            lines.push(t("change").into());
        }
        for l in &lines {
            y += hint(cv, text, x, y, w, l, false, &mut self.lines);
        }
        y
    }
}
