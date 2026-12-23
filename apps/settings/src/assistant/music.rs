//! Settings › Assistant › Music: who writes songs for Studio, with the look
//! of the chat's provider above it. It starts with None, offers every way on
//! every machine and says the plain facts of each (size, memory, time, price,
//! terms); the test asks for nothing that costs. YuE2 is downloaded here, as
//! in LiteAura: Compact or Studio, with what they need.

use lite_ai::config::Config;
use lite_ai::downloads::jobs::{self, Ask, Job};
use lite_ai::music::custom::Descriptor;
use lite_ai::music::{self, yue2, Kind, Music, MusicProfile, Per, KINDS, READ_ON};
use lite_core::theme::{c, dim, fg};
use lite_ui::button::{tool_button, Button, ButtonKind};
use lite_ui::dialog::{Confirm, Prompt};
use lite_ui::field::{hint, CONTROL_H, LABEL_GAP, LABEL_H};
use lite_ui::{i18n, icon, icons, Canvas, Text, Weight, R};

use crate::download;

use super::{save_icon, tr, Action, AiHit, Dialog, Page, Req, Sel, Snap, F, BTN_H, GAP, ICON_BTN};

fn t(key: &str) -> &'static str {
    i18n::tn("lite.settings.music", key)
}

/// A change of the music part.
pub enum Change {
    Who(Option<Kind>),
    Apply(String),
    SaveAs(String),
    Delete(String),
    Model(String),
    Texts { id: String, url: String, key: String, path: String, models: String },
}

impl Change {
    /// The change a row of a select stands for.
    pub fn pick(sel: Sel, v: String) -> Change {
        match sel {
            Sel::MusicWho => Change::Who(Kind::by_id(&v)),
            Sel::MusicSaved => Change::Apply(v),
            _ => Change::Model(v),
        }
    }

    pub fn apply(self, m: &mut Music) {
        match self {
            Change::Who(None) => m.active.clear(),
            Change::Who(Some(k)) => {
                m.choose(k);
            }
            Change::Apply(id) => {
                if m.get(&id).is_some() {
                    m.active = id;
                }
            }
            Change::SaveAs(name) => {
                m.save_as(&name);
            }
            Change::Delete(id) => m.delete(&id),
            Change::Model(v) => {
                if let Some(p) = m.current_mut() {
                    p.model = v;
                }
            }
            Change::Texts { id, url, key, path, models } => {
                if let Some(p) = m.profiles.iter_mut().find(|p| p.id == id) {
                    (p.url, p.api_key, p.path, p.models) = (url, key, path, models);
                }
            }
        }
    }
}

/// What was read from the disk about the choice in use.
#[derive(Clone, Default)]
pub struct Seen {
    missing: Option<&'static str>,
    here: Option<yue2::Here>,
    /// Lite downloaded the size in use.
    own: bool,
    file: Option<Result<Descriptor, String>>,
}

impl Seen {
    pub fn of(cfg: &Config) -> Seen {
        let Some(p) = cfg.music.current().filter(|_| cfg.enabled) else { return Seen::default() };
        Seen {
            missing: p.missing(),
            here: (p.kind == Kind::Local).then(|| yue2::Here::of(p)),
            own: p.kind == Kind::Local && yue2::downloaded().contains(&p.model()),
            file: (p.kind == Kind::Custom && !p.path.trim().is_empty()).then(|| Descriptor::load(&p.path)),
        }
    }
}

/// The engine of this computer, as it is set up.
fn yue(cfg: &Config) -> MusicProfile {
    cfg.music.profiles.iter().find(|p| p.kind == Kind::Local).cloned().unwrap_or(MusicProfile { kind: Kind::Local, ..MusicProfile::default() })
}

/// Starts the download of a size of YuE2; the toast to show.
pub fn download(model: &str) -> Option<(String, bool)> {
    let mut p = yue(&Config::load());
    // A folder written by hand that lacks something would hide what is downloaded.
    let here = yue2::Here::with(&p, model);
    let (path, models) = (here.engine.is_none() && !p.path.is_empty(), !here.missing.is_empty() && !p.models.is_empty());
    if path || models {
        let _ = lite_ai::config::update(|c| {
            for q in c.music.profiles.iter_mut().filter(|q| q.kind == Kind::Local) {
                if path {
                    q.path.clear();
                }
                if models {
                    q.models.clear();
                }
            }
        });
        p = yue(&Config::load());
    }
    let job: Job = yue2::job(&p, model)?;
    download::ask(&Ask::Add(Box::new(job))).err().map(|e| (e, true))
}

/// Deletes a size Lite downloaded.
pub fn delete(model: &str) -> Option<(String, bool)> {
    Some(match yue2::delete(model) {
        Ok(n) => (download::freed(n), false),
        Err(e) => (e.to_string(), true),
    })
}

/// Asks whether the one in use answers: the message, and whether it is bad.
pub fn test(cfg: &Config) -> (String, bool) {
    let Some(p) = cfg.music.current() else { return (String::new(), false) };
    if let Some(k) = p.missing() {
        return (i18n::t(k).to_string(), true);
    }
    match music::open(p).and_then(|mut s| s.test()) {
        Ok(music::Tested { credit: Some(c) }) => (i18n::tf("lite.settings.music.okCredit", &[("credit", &c)]), false),
        Ok(_) => (t("ok").to_string(), false),
        Err(e) => {
            let (key, reason) = e.message();
            (i18n::tf(key, &[("reason", reason)]), true)
        }
    }
}

fn kind_label(k: Kind) -> &'static str {
    match k {
        Kind::Local => i18n::t("lite.music.local"),
        Kind::Server => i18n::t("lite.music.server"),
        Kind::Custom => i18n::t("lite.music.custom"),
        k => k.name(),
    }
}

fn setup_label(p: &MusicProfile) -> String {
    if p.name.is_empty() || p.name == p.kind.name() {
        kind_label(p.kind).to_string()
    } else {
        p.name.clone()
    }
}

pub fn options(sel: Sel, cfg: &Config, values: &mut Vec<String>, labels: &mut Vec<String>) {
    match sel {
        Sel::MusicWho => {
            values.push(String::new());
            labels.push(t("none").to_string());
            for k in KINDS {
                values.push(k.id().to_string());
                labels.push(kind_label(k).to_string());
            }
        }
        Sel::MusicSaved => {
            for p in &cfg.music.profiles {
                values.push(p.id.clone());
                labels.push(setup_label(p));
            }
        }
        _ if cfg.music.current().is_some_and(|p| p.kind == Kind::Local) => {
            for ((m, bytes), k) in yue2::LANGUAGE_MODELS.into_iter().zip(["settings.music.quality.q4", "settings.music.quality.q8"]) {
                values.push(m.to_string());
                labels.push(format!("{} · {}", i18n::t(k), download::size(bytes)));
            }
        }
        _ => {
            for m in cfg.music.current().map_or(&[][..], |p| music::models(p.kind)) {
                values.push(m.to_string());
                labels.push(m.to_string());
            }
        }
    }
}

pub fn current(sel: Sel, cfg: &Config) -> String {
    let p = cfg.music.current();
    match sel {
        Sel::MusicWho => p.map_or("", |p| p.kind.id()).to_string(),
        Sel::MusicSaved => cfg.music.active.clone(),
        _ => p.map_or("", |p| p.model()).to_string(),
    }
}

/// Bytes as gigabytes with one figure after the point.
fn gb(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / 1e9)
}

fn short(url: &str) -> String {
    lite_ai::url::host_of(url)
}

impl Page {
    pub(super) fn commit_music(&mut self, cfg: &Config) {
        let Some(p) = cfg.music.current() else { return };
        let v = [F::MusicUrl, F::MusicKey, F::MusicPath, F::MusicModels].map(|f| self.text_of(f));
        if v != [&p.url, &p.api_key, &p.path, &p.models].map(|s| s.trim().to_string()) {
            let id = p.id.clone();
            let [url, key, path, models] = v;
            self.act(Action::Music(Change::Texts { id, url, key, path, models }));
        }
    }

    pub(super) fn click_music(&mut self, hit: AiHit, s: &Snap, text: &Text, win: (f32, f32)) {
        let Some(p) = s.cfg.music.current() else { return };
        match hit {
            AiHit::MusicSave => {
                let mut d = Prompt::new(tr("setupName").into(), &setup_label(p), i18n::t("common.ok"), i18n::t("common.cancel"));
                d.layout(text, win.0, win.1);
                self.dialog = Some(Dialog::MusicName(d));
            }
            AiHit::MusicDelete => {
                let msg = i18n::tf("settings.assistant.deleteSetupConfirm", &[("name", &setup_label(p))]);
                let mut d = Confirm::new(msg, tr("deleteSetup"), i18n::t("common.cancel"), true);
                d.layout(text, win.0, win.1);
                self.dialog = Some(Dialog::MusicDelete(d, p.id.clone()));
            }
            AiHit::MusicTest if !self.testing => {
                self.testing = true;
                self.tested = None;
                self.send(Req::MusicTest);
            }
            AiHit::SongGet => self.act(Action::SongGet(p.model().to_string())),
            AiHit::SongDelete => {
                let mut d = Confirm::new(i18n::tf("settings.models.deleteAsk", &[("model", "YuE2")]), i18n::t("settings.models.delete"), i18n::t("common.cancel"), true);
                d.layout(text, win.0, win.1);
                self.dialog = Some(Dialog::SongDelete(d, p.model().to_string()));
            }
            AiHit::Song(ctl) => {
                if let Some(j) = jobs::of(&s.jobs, yue2::FAMILY) {
                    self.act(Action::Download(ctl.ask(j)));
                }
            }
            AiHit::MusicLink(url) => {
                crate::tailscale::open_url(url);
            }
            _ => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint_music(&mut self, cv: &mut Canvas, text: &mut Text, x: f32, w: f32, mut y: f32, s: &Snap, hover: &dyn Fn(AiHit) -> f32, hits: &mut Vec<(R, AiHit)>, marks: &mut Vec<(&'static str, f32, f32)>) -> f32 {
        const ROW: f32 = LABEL_H + LABEL_GAP + CONTROL_H;
        marks.push(("lite.settings.music.title", y, 24.0 + ROW));
        icon::draw(cv, "ui/music", x + 9.0, y + 9.0, 18.0, fg());
        text.draw_fit(cv, t("title"), x + 26.0, y + 14.0, 15.0, Weight::Medium, c("panel.label"), w - 26.0);
        y += 24.0 + GAP - 4.0;

        let m = &s.cfg.music;
        let p = m.current().cloned();
        marks.push(("lite.settings.music.who", y, ROW));
        y = self.label(cv, text, x, y, w, t("who"));
        let label = p.as_ref().map_or(t("none"), |p| kind_label(p.kind));
        self.select(cv, text, (x, y, w, CONTROL_H), Sel::MusicWho, label, hover, hits);
        y += CONTROL_H;
        let Some(p) = p else {
            return y + hint(cv, text, x, y, w, t("hint"), false, &mut self.lines) + GAP;
        };
        y += GAP;

        // Its saved setups, as the chat's.
        y = self.label(cv, text, x, y, w, tr("savedSetups"));
        let sw = w - 2.0 * (ICON_BTN + 6.0);
        self.select(cv, text, (x, y, sw, CONTROL_H), Sel::MusicSaved, &setup_label(&p), hover, hits);
        let cy = y + CONTROL_H / 2.0;
        let mut bx = x + sw + 6.0 + ICON_BTN / 2.0;
        for (hit, ic) in [(AiHit::MusicSave, save_icon as icons::IconFn), (AiHit::MusicDelete, icons::trash)] {
            tool_button(cv, bx, cy, ICON_BTN, ic, fg(), hover(hit));
            hits.push(((bx - ICON_BTN / 2.0, cy - ICON_BTN / 2.0, ICON_BTN, ICON_BTN), hit));
            bx += ICON_BTN + 6.0;
        }
        y += CONTROL_H + GAP;

        let facts = p.kind.facts();
        match p.kind {
            Kind::Local => y = self.music_local(cv, text, x, w, y, &p, s, hover, hits),
            Kind::Server => {
                y = self.text_field(cv, text, (x, y, w), w, F::MusicUrl, t("address"), "http://192.168.1.10:8085", hits) + GAP - 6.0;
                y = self.text_field(cv, text, (x, y, w), w, F::MusicKey, t("keyOptional"), "", hits) + GAP - 6.0;
            }
            Kind::Custom => y = self.music_file(cv, text, x, w, y, &s.music, hits),
            _ => {
                y = self.text_field(cv, text, (x, y, w), w, F::MusicKey, tr("apiKey"), "", hits);
                y += hint(cv, text, x, y, w, &i18n::tf("lite.settings.ai.keyAt", &[("site", facts.key_url.trim_start_matches("https://"))]), false, &mut self.lines) + GAP - 6.0;
            }
        }
        if p.kind != Kind::Local && music::models(p.kind).len() > 1 {
            y = self.label(cv, text, x, y, w, tr("model"));
            self.select(cv, text, (x, y, w, CONTROL_H), Sel::MusicModel, p.model(), hover, hits);
            y += CONTROL_H + 4.0;
        }
        if p.kind.is_service() {
            let price = match p.price() {
                Some((usd, per)) => {
                    let key = if per == Per::Minute { "lite.music.price.minute" } else { "lite.music.price.song" };
                    format!("{}. {}", i18n::tf(key, &[("price", &format!("{usd:.2}"))]), i18n::tf("lite.settings.music.checked", &[("date", READ_ON)]))
                }
                None => i18n::tf("lite.music.price.site", &[("site", &short(facts.price_url))]),
            };
            y += hint(cv, text, x, y, w, &price, false, &mut self.lines);
            // An account nobody new can open is no small print.
            y += hint(cv, text, x, y, w, i18n::t(facts.note), p.kind == Kind::MiniMax, &mut self.lines);
        }
        if p.kind != Kind::Local {
            y += hint(cv, text, x, y, w, &i18n::tf("lite.settings.music.sent", &[("name", &p.who())]), false, &mut self.lines);
        }
        y += 8.0;

        // The free test and the service's own pages.
        let mut buttons = vec![(AiHit::MusicTest, t("test"), icons::check as icons::IconFn, ButtonKind::Secondary)];
        if p.kind.is_service() {
            buttons.push((AiHit::MusicLink(facts.price_url), t("prices"), icons::link, ButtonKind::Ghost));
            buttons.push((AiHit::MusicLink(facts.terms_url), t("terms"), icons::link, ButtonKind::Ghost));
        } else if p.kind == Kind::Local && s.music.here.as_ref().is_some_and(|h| h.engine.is_none()) {
            buttons.push((AiHit::MusicLink(facts.docs_url), "HOT-Step-CPP", icons::link, ButtonKind::Ghost));
        }
        let widths: Vec<f32> = buttons.iter().map(|b| Button::new(b.1, b.3).icon(b.2).size(12.5).width(&*text)).collect();
        let mut rects = Vec::new();
        let end = lite_ui::data::flow(widths, x, y, w, BTN_H, 6.0, &mut rects);
        for (r, b) in rects.into_iter().zip(&buttons) {
            let off = b.0 == AiHit::MusicTest && self.testing;
            Button::new(b.1, b.3).icon(b.2).size(12.5).disabled(off).paint(cv, text, r, if off { 0.0 } else { hover(b.0) });
            if !off {
                hits.push((r, b.0));
            }
        }
        y = end;
        let line = if self.testing { Some((t("testing").to_string(), false)) } else { self.tested.clone() };
        if let Some((msg, bad)) = line {
            y += hint(cv, text, x, y, w, &msg, bad, &mut self.lines);
        } else if let Some(k) = s.music.missing.filter(|_| p.kind != Kind::Local || jobs::of(&s.jobs, yue2::FAMILY).is_none()) {
            y += hint(cv, text, x, y, w, i18n::t(k), false, &mut self.lines);
        }
        y + GAP
    }

    /// The engine on this computer: its size with the download, the plain
    /// facts, and where it is.
    #[allow(clippy::too_many_arguments)]
    fn music_local(&mut self, cv: &mut Canvas, text: &mut Text, x: f32, w: f32, mut y: f32, p: &MusicProfile, s: &Snap, hover: &dyn Fn(AiHit) -> f32, hits: &mut Vec<(R, AiHit)>) -> f32 {
        let here = s.music.here.clone().unwrap_or_default();
        let ready = here.engine.is_some() && here.missing.is_empty();
        let offered = here.engine.is_some() || yue2::portable();
        let job = jobs::of(&s.jobs, yue2::FAMILY);
        let button = match job {
            Some(_) => None,
            None if !ready => offered.then_some((AiHit::SongGet, icons::download as icons::IconFn)),
            None => s.music.own.then_some((AiHit::SongDelete, icons::trash as icons::IconFn)),
        };
        y = self.label(cv, text, x, y, w, tr("model"));
        let (_, labels, chosen) = self.options(Sel::MusicModel);
        let sw = if button.is_some() { w - ICON_BTN - 6.0 } else { w };
        self.select(cv, text, (x, y, sw, CONTROL_H), Sel::MusicModel, &labels[chosen.unwrap_or(0)], hover, hits);
        if let Some((hit, ic)) = button {
            let (bx, cy) = (x + w - ICON_BTN / 2.0, y + CONTROL_H / 2.0);
            tool_button(cv, bx, cy, ICON_BTN, ic, if self.acting { dim() } else { fg() }, if self.acting { 0.0 } else { hover(hit) });
            if !self.acting {
                hits.push(((bx - ICON_BTN / 2.0, cy - ICON_BTN / 2.0, ICON_BTN, ICON_BTN), hit));
            }
        }
        y += CONTROL_H;
        if let Some(j) = job {
            y = download::row(cv, text, x, y + 8.0, w, j, AiHit::Song, hover, hits);
        }

        let mut lines = vec![i18n::t("settings.music.hint").to_string()];
        if ready {
            lines.push(i18n::t("settings.music.modelReady").into());
        } else {
            let model = yue2::LANGUAGE_MODELS[chosen.unwrap_or(0)].1;
            let all = yue2::ENGINE_BYTES + model + yue2::SHARED.iter().map(|f| f.1).sum::<u64>();
            lines.push(i18n::tf("lite.settings.music.size", &[("size", &gb(all))]));
            lines.push(if offered { download::from(&format!("{}, github.com", download::HUB)) } else { i18n::tf("lite.settings.download.noEngine", &[("name", "HOT-Step-CPP")]) });
        }
        lines.push(t("time").into());
        if self.tier != lite_ai::machine::Tier::Gpu {
            // Said, not decided: it stays on offer.
            lines.push(t("small").into());
        }
        lines.push(t("nonCommercial").into());
        for l in &lines {
            y += hint(cv, text, x, y, w, l, false, &mut self.lines);
        }
        y += GAP - 6.0;

        // Where it was found, else where it would be looked for first.
        let place = |p: &Option<std::path::PathBuf>, usual: &str| p.as_ref().map_or_else(|| usual.to_string(), |p| p.display().to_string());
        y = self.text_field(cv, text, (x, y, w), w, F::MusicPath, t("engine"), &place(&here.engine, "~/.local/share/lite/yue2/engine/ace-server"), hits) + GAP - 6.0;
        self.text_field(cv, text, (x, y, w), w, F::MusicModels, t("models"), &place(&here.models, "~/.local/share/lite/yue2/models"), hits) + GAP - 6.0
    }

    /// A service described by a file.
    #[allow(clippy::too_many_arguments)]
    fn music_file(&mut self, cv: &mut Canvas, text: &mut Text, x: f32, w: f32, mut y: f32, seen: &Seen, hits: &mut Vec<(R, AiHit)>) -> f32 {
        y = self.text_field(cv, text, (x, y, w), w, F::MusicPath, t("file"), "~/fal.json", hits);
        match &seen.file {
            Some(Ok(d)) => {
                let line = [d.name.as_str(), d.price.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
                y += hint(cv, text, x, y, w, &line, false, &mut self.lines);
                if d.needs_key() {
                    y += GAP - 6.0;
                    y = self.text_field(cv, text, (x, y, w), w, F::MusicKey, tr("apiKey"), "", hits);
                    if !d.key_url.is_empty() {
                        y += hint(cv, text, x, y, w, &i18n::tf("lite.settings.ai.keyAt", &[("site", d.key_url.trim_start_matches("https://"))]), false, &mut self.lines);
                    }
                }
            }
            Some(Err(e)) => y += hint(cv, text, x, y, w, &format!("{} {e}", i18n::t("lite.music.need.file")), true, &mut self.lines),
            None => {}
        }
        y + GAP - 6.0
    }
}
