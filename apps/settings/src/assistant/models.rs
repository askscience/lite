//! Settings › Assistant › Local models: a page inside the Assistant page. The
//! models of this computer (used where they are, whoever put them there),
//! what is being downloaded, Hugging Face's models with their quantizations,
//! the engine that runs them, and YuE2 for songs. Everything it shows and
//! does is [`lite_ai::local`]'s.

use lite_ai::config::Config;
use lite_ai::local::fit::{self, Fit, Place, Room, Verdict};
use lite_ai::local::jobs::{self, Ask, Job, Phase, State};
use lite_ai::local::library::{self, Found, Owner};
use lite_ai::local::{engine, hub, server, Failure};
use lite_ai::machine::Tier;
use lite_ai::music::{yue2, Kind as MusicKind, MusicProfile};
use lite_ai::{launch, ollama, presets, profiles, strata};
use lite_core::theme::{accent, c, dim, fg};
use lite_ui::button::{tool_button, Button, ButtonKind};
use lite_ui::canvas::fill_rrect;
use lite_ui::dialog::Confirm;
use lite_ui::feedback::progress;
use lite_ui::field::{hint, CONTROL_H};
use lite_ui::icons::{self, IconFn};
use lite_ui::{i18n, icon, Canvas, Text, Weight, R};

use super::{idle_label, Action, AiHit, Dialog, Page, Req, Sel, Snap, BTN_H, F, GAP, ICON_BTN, PAD, TEXT};

const ROW: f32 = 48.0;

fn t(key: &str) -> &'static str {
    i18n::tn("lite.settings.models", key)
}

/// A point of the page.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum L {
    Open,
    Back,
    /// A model of this computer: chat with it, delete it.
    Use(u16),
    Delete(u16),
    /// A download.
    Pause(u16),
    Resume(u16),
    Cancel(u16),
    /// A model of the search.
    Repo(u16),
    /// Its page on the site.
    Site,
    Get,
    Engine,
    EngineDelete,
    /// Frees the memory of the model that is loaded.
    Stop,
    TokenForget,
    Song,
    SongDelete,
}

/// What a click asks of the worker (it may hold the token: never printed).
#[derive(Clone)]
pub enum Do {
    Ask(Ask),
    /// This quantization of this model, and the engine when there is none.
    Get(Box<hub::Model>, usize),
    Engine,
    EngineDelete,
    Stop,
    Use(Run, String),
    Delete(Run, String),
    Token(String),
    Song(String),
    SongDelete(String),
}

/// What runs a model of the list.
#[derive(Clone, Debug, PartialEq)]
pub enum Run {
    Llama,
    Ollama,
    Strata,
    /// A saved setup whose start command names several models: its id.
    Setup(String),
}

/// A model of this computer.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: String,
    pub detail: String,
    pub run: Run,
    pub in_use: bool,
    /// What runs it is there.
    pub ready: bool,
    pub deletable: bool,
}

/// What the worker read, only while the page shows.
#[derive(Clone, Default)]
pub struct Look {
    pub rows: Vec<Row>,
    pub found: Vec<Found>,
    pub engine: Option<engine::Engine>,
    pub room: Room,
    /// The model llama.cpp has open.
    pub running: Option<String>,
    pub token: bool,
    /// YuE2: the sizes Lite downloaded, whether each of the two is complete here.
    pub songs: Vec<&'static str>,
    pub song_ready: [bool; 2],
}

/// What the page itself remembers.
#[derive(Default)]
pub struct Models {
    pub open: bool,
    /// The words last searched.
    asked: String,
    asking: bool,
    list: Option<Result<Vec<hub::Repo>, Failure>>,
    model: Option<Result<hub::Model, Failure>>,
    /// The quantization chosen by hand.
    chosen: Option<usize>,
    song: usize,
}

impl Models {
    /// What the search answered.
    pub fn found_list(&mut self, r: Result<Vec<hub::Repo>, Failure>) {
        self.asking = false;
        self.list = Some(r);
    }

    /// The model that was opened.
    pub fn found_model(&mut self, r: Result<hub::Model, Failure>) {
        self.asking = false;
        self.chosen = None;
        self.model = Some(r);
    }
}

/// Bytes, short: `4.7 GB`, `29 MB`.
pub fn size(b: u64) -> String {
    match b {
        0..=999_999_999 => format!("{} MB", b.div_ceil(1_000_000)),
        _ => format!("{:.1} GB", b as f64 / 1e9),
    }
}

/// The profile of the engine on this computer, saved or not.
fn yue(cfg: &Config) -> MusicProfile {
    cfg.music.profiles.iter().find(|p| p.kind == MusicKind::Local).cloned().unwrap_or(MusicProfile { kind: MusicKind::Local, ..MusicProfile::default() })
}

/// Reads the page's state. `kept`: the models found before, when nothing
/// can have changed.
pub fn look(cfg: &Config, kept: Option<Vec<Found>>) -> Look {
    let found = kept.unwrap_or_else(library::scan);
    let engine = engine::find();
    // What a download could still get: the engine's own card use.
    let card = engine.as_ref().map_or_else(|| !engine::needs_runtime(), |e| e.card);
    let served = ollama::models(&cfg.ollama_base()).unwrap_or_default();
    let p = yue(cfg);
    Look {
        rows: rows(cfg, &found, engine.is_some(), &served, &strata::status(&strata::Ctx::from_env())),
        room: Room::here(card, &jobs::root()),
        running: server::model(),
        token: !hub::token().is_empty(),
        songs: yue2::downloaded(),
        song_ready: yue2::LANGUAGE_MODELS.map(|m| {
            let h = yue2::Here::with(&p, m.0);
            h.engine.is_some() && h.missing.is_empty()
        }),
        engine,
        found,
    }
}

fn rows(cfg: &Config, found: &[Found], engine: bool, served: &[String], st: &strata::Status) -> Vec<Row> {
    let ep = cfg.endpoint();
    let used = |base: &str, id: &str| cfg.is_openai() && ep.base == lite_ai::config::trim_base(base) && ep.model == id;
    let mut out: Vec<Row> = found
        .iter()
        .map(|f| {
            let olla = f.owner == Owner::Ollama;
            let place = match f.owner {
                Owner::Ollama => "Ollama".to_string(),
                Owner::Lite => String::new(),
                _ => f.files.first().and_then(|p| p.parent()).map(short).unwrap_or_default(),
            };
            Row {
                id: f.id.clone(),
                detail: [f.quant.clone(), if f.size > 0 { size(f.size) } else { String::new() }, place].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · "),
                run: if olla { Run::Ollama } else { Run::Llama },
                in_use: if olla { !cfg.is_openai() && cfg.ollama_model.trim() == f.id } else { used(&server::base_url(), &f.id) },
                ready: olla || engine,
                deletable: if olla { served.contains(&f.id) } else { f.deletable() },
            }
        })
        .collect();
    // An Ollama whose folder cannot be read still says what it has.
    for m in served.iter().filter(|m| !found.iter().any(|f| f.owner == Owner::Ollama && f.id == **m)) {
        out.push(Row { id: m.clone(), detail: "Ollama".into(), run: Run::Ollama, in_use: !cfg.is_openai() && cfg.ollama_model.trim() == m, ready: true, deletable: true });
    }
    if st.ready() {
        for v in &st.variants {
            out.push(Row { id: v.name.clone(), detail: format!("{} · Strata", v.quant), run: Run::Strata, in_use: used(&st.base_url, &v.name), ready: true, deletable: false });
        }
    }
    for p in &cfg.profiles {
        for m in launch::placeholder_models(&p.start_command) {
            out.push(Row { in_use: used(&p.base_url, &m), id: m, detail: p.name.clone(), run: Run::Setup(p.id.clone()), ready: true, deletable: false });
        }
    }
    out
}

/// A folder, from home.
fn short(p: &std::path::Path) -> String {
    match p.strip_prefix(lite_ai::paths::home()) {
        Ok(r) => format!("~/{}", r.display()),
        Err(_) => p.display().to_string(),
    }
}

/// Does it, on the worker; the toast to show.
pub fn act(d: Do) -> Option<(String, bool)> {
    let failed = |key: &str| Some((i18n::t(key).to_string(), true));
    let add = |j: Job| jobs::ask(&Ask::Add(Box::new(j)));
    let began = |r: Result<(), String>| if r.is_err() { failed("common.downloadStartFailed") } else { None };
    let freed = |n: u64| Some((i18n::tf("lite.settings.models.freed", &[("size", &size(n))]), false));
    match d {
        Do::Ask(a) => {
            let r = jobs::ask(&a);
            // The page is read again right after: by then the process has listened.
            std::thread::sleep(std::time::Duration::from_millis(300));
            began(r)
        }
        Do::Engine => began(engine::job().map_or(Err(String::new()), add)),
        Do::Get(m, i) => {
            let v = m.variants.get(i)?;
            if engine::find().is_none() {
                if let Some(j) = engine::job() {
                    let _ = add(j);
                }
            }
            let files: Vec<std::path::PathBuf> = library::scan().into_iter().flat_map(|f| f.files).collect();
            let copies = |n: u64| files.iter().filter(|f| std::fs::metadata(f).is_ok_and(|m| m.len() == n)).cloned().collect();
            began(add(hub::job(&m, v, &jobs::root(), &copies)))
        }
        Do::EngineDelete => {
            server::stop();
            engine::remove().err().map(|e| (e.to_string(), true))
        }
        Do::Stop => {
            server::stop();
            None
        }
        Do::Use(run, id) => lite_ai::config::update(|c| choose(c, &run, &id)).err().map(|e| (e.to_string(), true)),
        Do::Delete(Run::Llama, id) => {
            if server::model().as_deref() == Some(&id) {
                server::stop();
            }
            match library::scan().iter().find(|f| f.id == id && f.owner != Owner::Ollama).map(library::delete) {
                Some(Ok(n)) => freed(n),
                _ => failed("settings.models.deleteFailed"),
            }
        }
        Do::Delete(_, id) => super::delete_ollama(&id).1,
        Do::Token(v) => hub::set_token(&v).err().map(|e| (e.to_string(), true)),
        Do::Song(m) => {
            let mut p = yue(&Config::load());
            // A folder written by hand that lacks something would hide what is downloaded.
            let here = yue2::Here::with(&p, &m);
            let (path, models) = (here.engine.is_none() && !p.path.is_empty(), !here.missing.is_empty() && !p.models.is_empty());
            if path || models {
                let _ = lite_ai::config::update(|c| {
                    for q in c.music.profiles.iter_mut().filter(|q| q.kind == MusicKind::Local) {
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
            began(yue2::job(&p, &m).map_or(Err(String::new()), add))
        }
        Do::SongDelete(m) => match yue2::delete(&m) {
            Ok(n) => freed(n),
            Err(e) => Some((e.to_string(), true)),
        },
    }
}

/// Makes a model of this computer the chat's.
fn choose(c: &mut Config, run: &Run, id: &str) {
    match run {
        Run::Ollama => {
            c.provider = "ollama".into();
            c.ollama_model = id.into();
        }
        Run::Llama => {
            presets::use_endpoint(c, &server::base_url(), id);
            c.openai_model = id.into();
        }
        Run::Strata => {
            profiles::save_endpoint_and_apply(c, strata::PROFILE_NAME, &strata::base_url(), id);
        }
        Run::Setup(p) => {
            if let Some(q) = c.profiles.iter_mut().find(|q| q.id == *p) {
                q.model = id.into();
            }
            let _ = profiles::apply(c, p);
        }
    }
}

/// Why a download or a search ended, as the page says it.
fn why(f: Failure) -> &'static str {
    match f {
        Failure::Denied => t("denied"),
        Failure::Gone => t("gone"),
        Failure::Checksum => i18n::t("settings.remote.ts.problem.checksum"),
        Failure::Disk => t("noDisk"),
        Failure::Engine => t("noRun"),
        Failure::Host => t("noHost"),
        _ => i18n::t("common.downloadFailed"),
    }
}

/// Where a job is: `1.2 / 5.0 GB · 34 MB/s · 2 min`.
fn progress_line(j: &Job) -> (String, bool) {
    let left = |secs: u64| i18n::tf("settings.assistant.local.idleMin", &[("n", &secs.div_ceil(60).to_string())]);
    let amount = format!("{} / {}", size(j.done), size(j.total()));
    match (j.state, j.phase) {
        (State::Failed, _) => (why(j.failure.unwrap_or(Failure::Network)).to_string(), true),
        (State::Paused, _) => (format!("{} · {amount}", t("paused")), false),
        (State::Queued, _) => (format!("{} · {}", t("queued"), size(j.total())), false),
        (State::Done, _) => (size(j.total()), false),
        (_, Phase::Check) => (i18n::tf("settings.assistant.local.phaseChecking", &[("file", &j.file)]), false),
        (_, Phase::Unpack) => (i18n::t("lite.settings.ai.unpacking").to_string(), false),
        _ => {
            let mut s = amount;
            if j.speed > 0 {
                s += &format!(" · {:.1} MB/s", j.speed as f64 / 1e6);
            }
            if let Some(n) = j.left() {
                s += &format!(" · {}", left(n));
            }
            (s, false)
        }
    }
}

fn fits(v: &Verdict) -> &'static str {
    match (v.fit, v.place) {
        _ if v.disk => t("noDisk"),
        (Fit::Yes, Place::Card) => t("fitsCard"),
        (Fit::Yes, Place::Memory) => t("fits"),
        (Fit::Tight, _) => t("tight"),
        (Fit::No, _) => t("noFit"),
    }
}

/// Each quantization's verdict, and the one recommended.
fn verdicts(m: &hub::Model, look: &Look) -> (Vec<Verdict>, Option<usize>) {
    let v: Vec<Verdict> = m.variants.iter().map(|v| look.room.judge(v.size(), if library::have(&look.found, v).is_some() { 0 } else { v.size() })).collect();
    let named: Vec<_> = m.variants.iter().zip(&v).map(|(q, v)| (q.quant.clone(), *v)).collect();
    let best = fit::recommended(&named);
    (v, best)
}

impl Page {
    /// The page of the local models is on screen.
    pub fn inside_models(&self) -> bool {
        self.models.open
    }

    fn chosen(&self, m: &hub::Model, look: &Look) -> usize {
        // Nothing fits: the smallest is shown, and says so.
        self.models.chosen.or(verdicts(m, look).1).unwrap_or(0).min(m.variants.len().saturating_sub(1))
    }

    pub(super) fn model_options(&self, sel: Sel, values: &mut Vec<String>, labels: &mut Vec<String>) -> usize {
        let star = |n: String| i18n::tf("settings.music.steps.recommended", &[("n", &n)]);
        if sel == Sel::Song {
            for (m, k) in yue2::LANGUAGE_MODELS.iter().zip(["settings.music.quality.q4", "settings.music.quality.q8"]) {
                values.push(m.0.to_string());
                labels.push(format!("{} · {}", i18n::t(k), size(m.1)));
            }
            return self.models.song;
        }
        let (Some(Ok(m)), Some(look)) = (&self.models.model, self.snap.as_ref().and_then(|s| s.look.as_ref())) else { return 0 };
        let best = verdicts(m, look).1;
        for (i, v) in m.variants.iter().enumerate() {
            values.push(i.to_string());
            let l = format!("{} · {}", v.quant, size(v.size()));
            labels.push(if best == Some(i) { star(l) } else { l });
        }
        self.chosen(m, look)
    }

    pub(super) fn pick_model(&mut self, sel: Sel, i: usize) {
        match sel {
            Sel::Song => self.models.song = i.min(1),
            _ => self.models.chosen = Some(i),
        }
    }

    /// The words of the search changed: a name or a link opens the model.
    pub(super) fn find_models(&mut self) {
        let words = self.text_of(F::Find);
        if words == self.models.asked && !matches!(self.models.list, Some(Err(_))) {
            return;
        }
        self.models.asked.clone_from(&words);
        (self.models.list, self.models.model, self.models.chosen) = (None, None, None);
        if words.is_empty() {
            return;
        }
        self.models.asking = true;
        self.send(match hub::repo_of(&words) {
            Some(id) => Req::Model(id),
            None => Req::Search(words),
        });
    }

    pub(super) fn close_models(&mut self) {
        self.models.open = false;
        self.send(Req::Look(false));
    }

    pub(super) fn click_models(&mut self, l: L, s: &Snap, text: &Text, win: (f32, f32)) {
        let look = s.look.clone().unwrap_or_default();
        let id = |i: u16| s.jobs.get(i as usize).map(|j| j.id.clone());
        let row = |i: u16| look.rows.get(i as usize).cloned();
        let d = match l {
            L::Open => {
                self.models.open = true;
                return self.send(Req::Look(true));
            }
            L::Back => return self.close_models(),
            L::Pause(i) => id(i).map(|i| Do::Ask(Ask::Pause(i))),
            L::Resume(i) => id(i).map(|i| Do::Ask(Ask::Resume(i))),
            L::Cancel(i) => id(i).map(|i| Do::Ask(Ask::Cancel(i))),
            L::Use(i) => row(i).map(|r| Do::Use(r.run, r.id)),
            L::Delete(i) => {
                let Some(r) = row(i) else { return };
                return self.confirm(i18n::tf("settings.models.deleteAsk", &[("model", &r.id)]), Do::Delete(r.run, r.id), text, win);
            }
            L::Repo(i) => {
                let Some(Ok(v)) = &self.models.list else { return };
                let Some(r) = v.get(i as usize) else { return };
                let id = r.id.clone();
                let same = matches!(&self.models.model, Some(Ok(m)) if m.repo.id == id);
                self.models.model = None;
                if !same {
                    self.models.asking = true;
                    self.send(Req::Model(id));
                }
                return;
            }
            L::Site => {
                if let Some(Ok(m)) = &self.models.model {
                    crate::tailscale::open_url(&format!("{}/{}", hub::HOME, m.repo.id));
                }
                return;
            }
            L::Get => {
                let Some(Ok(m)) = &self.models.model else { return };
                Some(Do::Get(Box::new(m.clone()), self.chosen(m, &look)))
            }
            L::Engine => Some(Do::Engine),
            L::EngineDelete => return self.confirm(i18n::tf("settings.models.deleteAsk", &[("model", "llama.cpp")]), Do::EngineDelete, text, win),
            L::Stop => Some(Do::Stop),
            L::TokenForget => Some(Do::Token(String::new())),
            L::Song => Some(Do::Song(yue2::LANGUAGE_MODELS[self.models.song].0.into())),
            L::SongDelete => return self.confirm(i18n::tf("settings.models.deleteAsk", &[("model", "YuE2")]), Do::SongDelete(yue2::LANGUAGE_MODELS[self.models.song].0.into()), text, win),
        };
        if let Some(d) = d {
            self.act(Action::Local(d));
        }
    }

    fn confirm(&mut self, msg: String, d: Do, text: &Text, win: (f32, f32)) {
        let mut q = Confirm::new(msg, i18n::t("settings.models.delete"), i18n::t("common.cancel"), true);
        q.layout(text, win.0, win.1);
        self.dialog = Some(Dialog::Local(q, d));
    }

    // ---------- painting ----------

    /// The row of the Assistant page that opens this one.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint_models_row(&mut self, cv: &mut Canvas, text: &mut Text, x: f32, w: f32, y: f32, s: &Snap, hover: &dyn Fn(AiHit) -> f32, hits: &mut Vec<(R, AiHit)>, marks: &mut Vec<(&'static str, f32, f32)>) -> f32 {
        let hit = AiHit::Local(L::Open);
        marks.push(("lite.settings.models.title", y, ROW + 4.0));
        let r = (x, y, w, ROW + 4.0);
        fill_rrect(cv, x, y, w, r.3, 12.0, c("panel.tile"));
        lite_ui::data::row_hover(cv, r, hover(hit));
        icon::draw(cv, "ui/brain", x + 24.0, y + r.3 / 2.0, 20.0, fg());
        icons::chevron_right(cv, x + w - 20.0, y + r.3 / 2.0, 16.0, dim());
        let busy = s.jobs.iter().find(|j| j.state == State::Running).or_else(|| s.jobs.iter().find(|j| j.state != State::Done));
        let line = busy.map_or_else(|| t("desc").to_string(), |j| format!("{} · {:.0}%", j.title, j.fraction() * 100.0));
        two_lines(cv, text, x + 46.0, r, w - 46.0 - 40.0, t("title"), &line, false);
        hits.push((r, hit));
        y + r.3
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint_models(&mut self, cv: &mut Canvas, text: &mut Text, x: f32, w: f32, mut y: f32, s: &Snap, hover: &dyn Fn(AiHit) -> f32, hits: &mut Vec<(R, AiHit)>) -> f32 {
        let icon_at = |cv: &mut Canvas, hits: &mut Vec<(R, AiHit)>, cx: f32, cy: f32, ic: IconFn, l: L| {
            let h = AiHit::Local(l);
            tool_button(cv, cx, cy, ICON_BTN, ic, fg(), hover(h));
            hits.push(((cx - ICON_BTN / 2.0, cy - ICON_BTN / 2.0, ICON_BTN, ICON_BTN), h));
        };
        icon_at(cv, hits, x + ICON_BTN / 2.0, y + 14.0, icons::arrow_left, L::Back);
        text.draw_fit(cv, t("title"), x + ICON_BTN + 8.0, y + 19.0, 15.0, Weight::Medium, c("panel.label"), w - 50.0);
        y += 28.0 + GAP;
        let Some(look) = &s.look else {
            text.draw(cv, i18n::t("settings.remote.reading"), x, y + 18.0, 13.0, Weight::Regular, dim());
            return y + 30.0;
        };
        if self.tier == Tier::Minimal {
            // Said, not decided: everything stays on offer.
            y += hint(cv, text, x, y - 8.0, w, t("heavy"), false, &mut self.lines) + 4.0;
        }

        // What is being downloaded.
        for (i, j) in s.jobs.iter().enumerate() {
            let i = i as u16;
            let r = (x, y, w, ROW + 14.0);
            fill_rrect(cv, r.0, r.1, r.2, r.3, 12.0, c("panel.tile"));
            let mut bx = x + w - 8.0 - ICON_BTN / 2.0;
            let cy = y + ROW / 2.0;
            if j.state != State::Done {
                icon_at(cv, hits, bx, cy, icons::close, L::Cancel(i));
                bx -= ICON_BTN + 2.0;
            }
            match j.state {
                State::Queued | State::Running => icon_at(cv, hits, bx, cy, icons::pause, L::Pause(i)),
                State::Paused => icon_at(cv, hits, bx, cy, icons::play, L::Resume(i)),
                State::Failed => icon_at(cv, hits, bx, cy, icons::refresh, L::Resume(i)),
                State::Done => icons::check(cv, x + w - 8.0 - ICON_BTN / 2.0, cy, 16.0, accent()),
            }
            let (line, bad) = progress_line(j);
            two_lines(cv, text, x + PAD, (x, y, w, ROW), bx - ICON_BTN / 2.0 - 8.0 - x - PAD, &j.title, &line, bad);
            progress(cv, (x + PAD, y + ROW + 1.0, w - 2.0 * PAD, 5.0), j.fraction(), !j.active());
            y += r.3 + 8.0;
        }
        if !s.jobs.is_empty() {
            y += 6.0;
        }

        // The models of this computer.
        y = self.label(cv, text, x, y, w, t("here"));
        if look.rows.is_empty() {
            y += hint(cv, text, x, y - 8.0, w, t("none"), false, &mut self.lines);
        } else {
            fill_rrect(cv, x, y, w, ROW * look.rows.len() as f32, 12.0, c("panel.tile"));
        }
        for (i, row) in look.rows.iter().enumerate() {
            let r = (x, y, w, ROW);
            if i > 0 {
                lite_ui::card::divider(cv, x + PAD, y, w - 2.0 * PAD);
            }
            let (mut bx, cy) = (x + w - 8.0 - ICON_BTN / 2.0, y + ROW / 2.0);
            if row.deletable {
                icon_at(cv, hits, bx, cy, icons::trash, L::Delete(i as u16));
                bx -= ICON_BTN + 2.0;
            }
            if row.in_use {
                icons::check(cv, bx, cy, 16.0, accent());
            } else if row.ready {
                icon_at(cv, hits, bx, cy, icons::message, L::Use(i as u16));
            }
            two_lines(cv, text, x + PAD, r, bx - ICON_BTN / 2.0 - 8.0 - x - PAD, &row.id, &row.detail, false);
            y += ROW;
        }
        y += GAP + 2.0;

        // Hugging Face.
        y = self.text_field(cv, text, (x, y, w), w, F::Find, t("find"), "Qwen3 8B", hits) + 6.0;
        if self.models.asking {
            text.draw(cv, i18n::t("settings.remote.reading"), x, y + 18.0, 13.0, Weight::Regular, dim());
            y += 30.0;
        }
        match self.models.list.clone() {
            Some(Err(f)) => y += hint(cv, text, x, y - 6.0, w, search_failed(f), true, &mut self.lines),
            Some(Ok(v)) if v.is_empty() => y += hint(cv, text, x, y - 6.0, w, t("noMatch"), false, &mut self.lines),
            Some(Ok(v)) => {
                let open = match &self.models.model {
                    Some(Ok(m)) => Some(m.repo.id.clone()),
                    _ => None,
                };
                for (i, repo) in v.iter().enumerate().filter(|(_, r)| open.as_ref().is_none_or(|o| *o == r.id)) {
                    let r = (x, y, w, 34.0);
                    let hit = AiHit::Local(L::Repo(i as u16));
                    lite_ui::data::row_ground(cv, r, open.is_some(), hover(hit));
                    let count = if repo.downloads >= 1_000_000 { format!("{:.1}M", repo.downloads as f64 / 1e6) } else { format!("{}k", repo.downloads.div_ceil(1000)) };
                    let cw = text.width(&count, 12.0, Weight::Regular);
                    text.draw(cv, &count, x + w - 12.0 - cw, y + 21.0, 12.0, Weight::Regular, dim());
                    icons::download(cv, x + w - 24.0 - cw, y + 17.0, 12.0, dim());
                    let mut room = w - 24.0 - cw - 30.0;
                    if repo.gated {
                        icons::lock(cv, x + w - 44.0 - cw, y + 17.0, 13.0, dim());
                        room -= 20.0;
                    }
                    text.draw_fit(cv, &repo.id, x + 12.0, y + 21.5, TEXT, Weight::Regular, c("panel.label"), room);
                    hits.push((r, hit));
                    y += 34.0;
                }
                y += 6.0;
            }
            None => {}
        }
        match self.models.model.clone() {
            Some(Err(f)) => {
                y += hint(cv, text, x, y - 6.0, w, search_failed(f), true, &mut self.lines);
                if f == Failure::Denied {
                    y = self.token_field(cv, text, x, w, y + 6.0, look, hover, hits);
                }
            }
            Some(Ok(m)) => y = self.paint_choice(cv, text, x, w, y, &m, look, s, hover, hits),
            None => {}
        }
        y += GAP;

        // What runs them.
        y = self.engine_card(cv, text, x, w, y, look, s, hover, hits) + GAP;
        if let Some(st) = s.strata.as_ref().filter(|st| st.relevant() && self.tier == Tier::Gpu) {
            y = self.strata_card(cv, text, x, w, y, &s.cfg, st, hover, hits) + GAP;
        }
        self.song_part(cv, text, x, w, y, look, s, hover, hits) + GAP
    }

    /// The chosen model: its quantizations and the plain facts of one.
    #[allow(clippy::too_many_arguments)]
    fn paint_choice(&mut self, cv: &mut Canvas, text: &mut Text, x: f32, w: f32, mut y: f32, m: &hub::Model, look: &Look, s: &Snap, hover: &dyn Fn(AiHit) -> f32, hits: &mut Vec<(R, AiHit)>) -> f32 {
        if m.variants.is_empty() {
            return y + hint(cv, text, x, y - 6.0, w, t("noFiles"), false, &mut self.lines);
        }
        let i = self.chosen(m, look);
        let v = &m.variants[i];
        let verdict = verdicts(m, look).0[i];
        let (_, labels, chosen) = self.options(Sel::Quant);
        y = self.label(cv, text, x, y, w, t("quality"));
        let bw = ICON_BTN + 6.0;
        self.select(cv, text, (x, y, w - bw, CONTROL_H), Sel::Quant, chosen.and_then(|i| labels.get(i)).map_or("", String::as_str), hover, hits);
        let (bx, cy) = (x + w - ICON_BTN / 2.0, y + CONTROL_H / 2.0);
        tool_button(cv, bx, cy, ICON_BTN, icons::link, fg(), hover(AiHit::Local(L::Site)));
        hits.push(((bx - ICON_BTN / 2.0, cy - ICON_BTN / 2.0, ICON_BTN, ICON_BTN), AiHit::Local(L::Site)));
        y += CONTROL_H;

        let have = library::have(&look.found, v);
        y += hint(cv, text, x, y, w, &format!("{} · {}", i18n::tf("lite.settings.models.memory", &[("size", &size(verdict.need))]), fits(&verdict)), verdict.fit == Fit::No, &mut self.lines);
        let mut facts = Vec::new();
        if !m.license.is_empty() {
            facts.push(i18n::tf("lite.settings.models.license", &[("name", &m.license)]));
        }
        if have.is_none() {
            // The engine comes along when there is none.
            let engine = look.engine.is_none().then(engine::plan).flatten();
            if let Some((pins, _)) = &engine {
                facts.push(i18n::tf("lite.settings.models.withEngine", &[("size", &size(pins.iter().map(|p| p.size).sum()))]));
            }
            facts.push(i18n::tf("lite.settings.models.from", &[("hosts", &hosts(engine.map(|e| e.0).unwrap_or_default().iter().map(|p| p.url), true))]));
        }
        y += hint(cv, text, x, y, w, &facts.join(" · "), false, &mut self.lines);
        if m.repo.gated && have.is_none() {
            y += hint(cv, text, x, y, w, t("denied"), false, &mut self.lines) + 8.0;
            y = self.token_field(cv, text, x, w, y, look, hover, hits);
        }
        y += 8.0;
        if let Some(f) = have {
            y += hint(cv, text, x, y - 8.0, w, &format!("{}: {}", t("have"), f.id), false, &mut self.lines);
            return y;
        }
        let id = format!("{}/{}", m.repo.id, v.stem);
        let busy = self.acting || verdict.disk || s.jobs.iter().any(|j| j.id == id && j.state != State::Failed);
        self.get_button(cv, text, x, y, L::Get, busy, hover, hits)
    }

    #[allow(clippy::too_many_arguments)]
    fn get_button(&mut self, cv: &mut Canvas, text: &mut Text, x: f32, y: f32, l: L, off: bool, hover: &dyn Fn(AiHit) -> f32, hits: &mut Vec<(R, AiHit)>) -> f32 {
        let h = AiHit::Local(l);
        let b = Button::new(i18n::t("common.download"), ButtonKind::Secondary).icon(icons::download).size(12.5).disabled(off);
        let r = (x, y, b.width(&*text), BTN_H);
        b.paint(cv, text, r, if off { 0.0 } else { hover(h) });
        if !off {
            hits.push((r, h));
        }
        y + BTN_H
    }

    /// The token, for the models that ask for one: typed once, never shown.
    #[allow(clippy::too_many_arguments)]
    fn token_field(&mut self, cv: &mut Canvas, text: &mut Text, x: f32, w: f32, y: f32, look: &Look, hover: &dyn Fn(AiHit) -> f32, hits: &mut Vec<(R, AiHit)>) -> f32 {
        let fw = if look.token { w - ICON_BTN - 6.0 } else { w };
        let end = self.text_field(cv, text, (x, y, fw), w, F::Token, t("token"), if look.token { t("tokenSaved") } else { "hf_…" }, hits);
        if look.token {
            let (bx, cy) = (x + w - ICON_BTN / 2.0, end - CONTROL_H / 2.0);
            let h = AiHit::Local(L::TokenForget);
            tool_button(cv, bx, cy, ICON_BTN, icons::trash, fg(), hover(h));
            hits.push(((bx - ICON_BTN / 2.0, cy - ICON_BTN / 2.0, ICON_BTN, ICON_BTN), h));
        }
        end
    }

    /// llama.cpp: Lite's copy, the user's, or none yet.
    #[allow(clippy::too_many_arguments)]
    fn engine_card(&mut self, cv: &mut Canvas, text: &mut Text, x: f32, w: f32, y: f32, look: &Look, s: &Snap, hover: &dyn Fn(AiHit) -> f32, hits: &mut Vec<(R, AiHit)>) -> f32 {
        let ts = |k: &str| i18n::tn("settings.remote.ts", k);
        let mut lines: Vec<(String, bool)> = Vec::new();
        let mut buttons: Vec<(AiHit, &'static str, IconFn, ButtonKind)> = Vec::new();
        let busy = s.jobs.iter().any(|j| j.id == "llama.cpp" && j.state != State::Failed);
        match &look.engine {
            Some(e) => {
                let key = if e.ours { "settings.remote.ts.privateCopy" } else { "settings.remote.ts.systemCopy" };
                lines.push((i18n::tf(key, &[("version", &if e.ours { format!("llama.cpp {}", engine::BUILD) } else { "llama.cpp".to_string() })]), false));
                if !e.card {
                    lines.push((t("cpuOnly").into(), false));
                }
                match &look.running {
                    Some(m) => {
                        lines.push((format!("{} · {m}", ts("running")), false));
                        buttons.push((AiHit::Local(L::Stop), i18n::t("settings.assistant.local.stop"), icons::stop, ButtonKind::Ghost));
                    }
                    None if e.ours => buttons.push((AiHit::Local(L::EngineDelete), i18n::t("settings.models.delete"), icons::trash, ButtonKind::Ghost)),
                    None => {}
                }
            }
            None => match engine::plan() {
                None => lines.push((t("noEngine").into(), false)),
                Some((pins, card)) => {
                    lines.push((t("engine").into(), false));
                    if !card {
                        lines.push((t("cpuOnly").into(), false));
                    }
                    lines.push((format!("{} · {}", size(pins.iter().map(|p| p.size).sum()), i18n::tf("lite.settings.models.from", &[("hosts", &hosts(pins.iter().map(|p| p.url), false))])), false));
                    if !busy {
                        buttons.push((AiHit::Local(L::Engine), i18n::t("common.download"), icons::download, ButtonKind::Secondary));
                    }
                }
            },
        }
        let idle = look.engine.is_some();
        let end = self.card(cv, text, (x, y, w), "ui/settings", idle, "llama.cpp", &lines, None, &buttons, if idle { CONTROL_H + 18.0 } else { 0.0 }, hover, hits);
        if !idle {
            return end;
        }
        // The idle time, one for every local model.
        let (tx, iy) = (x + 46.0, end + 8.0);
        let l = i18n::t("settings.assistant.local.idle");
        let lw = text.width(l, TEXT, Weight::Regular).min(w - 46.0 - 110.0);
        text.draw_fit(cv, l, tx, iy + CONTROL_H / 2.0 + TEXT * 0.36, TEXT, Weight::Regular, c("panel.label"), lw + 1.0);
        let sx = tx + lw + 12.0;
        self.select(cv, text, (sx, iy, 140.0f32.min(x + w - 8.0 - sx), CONTROL_H), Sel::Idle, &idle_label(s.cfg.idle_minutes), hover, hits);
        iy + CONTROL_H + 10.0
    }

    /// YuE2, for Studio's songs: its size, what it takes, the download.
    #[allow(clippy::too_many_arguments)]
    fn song_part(&mut self, cv: &mut Canvas, text: &mut Text, x: f32, w: f32, mut y: f32, look: &Look, s: &Snap, hover: &dyn Fn(AiHit) -> f32, hits: &mut Vec<(R, AiHit)>) -> f32 {
        let i = self.models.song;
        let (name, bytes) = (yue2::LANGUAGE_MODELS[i].0, yue2::LANGUAGE_MODELS[i].1);
        let ready = look.song_ready[i];
        let here = look.songs.contains(&name);
        let (_, labels, chosen) = self.options(Sel::Song);
        y = self.label(cv, text, x, y, w, "YuE2");
        let sw = if here { w - ICON_BTN - 6.0 } else { w };
        self.select(cv, text, (x, y, sw, CONTROL_H), Sel::Song, chosen.and_then(|i| labels.get(i)).map_or("", String::as_str), hover, hits);
        if here {
            let (bx, cy) = (x + w - ICON_BTN / 2.0, y + CONTROL_H / 2.0);
            let h = AiHit::Local(L::SongDelete);
            tool_button(cv, bx, cy, ICON_BTN, icons::trash, fg(), hover(h));
            hits.push(((bx - ICON_BTN / 2.0, cy - ICON_BTN / 2.0, ICON_BTN, ICON_BTN), h));
        }
        y += CONTROL_H;

        let mut lines = vec![i18n::t("settings.music.hint").to_string()];
        if ready {
            lines.push(i18n::t("settings.music.modelReady").into());
        } else if !yue2::portable() {
            lines.push(t("noSongs").into());
        } else {
            let all = yue2::ENGINE_BYTES + bytes + yue2::SHARED.iter().map(|f| f.1).sum::<u64>();
            lines.push(i18n::tf("lite.settings.music.size", &[("size", &format!("{:.1}", all as f64 / 1e9))]));
            lines.push(i18n::t("lite.settings.music.time").into());
            if engine::needs_runtime() {
                lines.push(t("cpuOnly").into());
            }
            lines.push(i18n::tf("lite.settings.models.from", &[("hosts", &hosts(["https://github.com/"].into_iter(), true))]));
        }
        lines.push(t("nonCommercial").into());
        for l in &lines {
            y += hint(cv, text, x, y, w, l, false, &mut self.lines);
        }
        if ready || !yue2::portable() {
            return y;
        }
        let busy = self.acting || s.jobs.iter().any(|j| j.kind == jobs::Kind::Song && j.state != State::Failed);
        self.get_button(cv, text, x, y + 8.0, L::Song, busy, hover, hits)
    }
}

/// The hosts of some addresses, and Hugging Face with its storage.
fn hosts<'a>(urls: impl Iterator<Item = &'a str>, hub: bool) -> String {
    let mut v: Vec<String> = if hub { vec!["huggingface.co".into(), "hf.co".into()] } else { Vec::new() };
    for u in urls {
        let h = lite_ai::url::host_of(u);
        if !v.contains(&h) {
            v.push(h);
        }
    }
    v.join(", ")
}

fn search_failed(f: Failure) -> &'static str {
    if f == Failure::Network {
        t("offline")
    } else {
        why(f)
    }
}

/// A name over a dimmer line, in a row.
#[allow(clippy::too_many_arguments)]
fn two_lines(cv: &mut Canvas, text: &mut Text, x: f32, r: R, w: f32, name: &str, line: &str, bad: bool) {
    let mid = r.1 + r.3 / 2.0;
    text.draw_fit(cv, name, x, mid - 3.0, TEXT, Weight::Medium, c("panel.label"), w);
    text.draw_fit(cv, line, x, mid + 14.0, 12.0, Weight::Regular, if bad { c("danger") } else { dim() }, w);
}

#[cfg(test)]
mod tests {
    use super::*;
    use lite_ai::config::Profile;

    fn empty() -> strata::Status {
        let none = strata::Ctx { engines: Vec::new(), python: "/none".into(), data: "/none".into(), models: Vec::new(), sys_root: "/none".into(), shard2_size: 0, trunk_size: 0 };
        strata::status(&none)
    }

    fn row<'a>(v: &'a [Row], id: &str) -> &'a Row {
        v.iter().find(|r| r.id == id).unwrap()
    }

    #[test]
    fn every_model_of_the_computer_can_be_the_chats() {
        let mut cfg = Config { openai_api_key: "k".into(), openai_base_url: "https://api.deepseek.com/v1".into(), openai_model: "deepseek-chat".into(), provider: "openai".into(), ..Config::default() };
        cfg.profiles.push(Profile { id: "p".into(), name: "Mine".into(), provider: "openai".into(), base_url: "http://127.0.0.1:8090/v1".into(), model: "q4".into(), start_command: "serve {model:q4,q3,q2}".into(), ..Profile::default() });
        let found = [
            Found { id: "A-Q4_K_M".into(), quant: "Q4_K_M".into(), size: 5_000_000_000, ..Found::default() },
            Found { id: "qwen3:8b".into(), owner: Owner::Ollama, ..Found::default() },
        ];
        let served = ["qwen3:8b".to_string(), "other:1b".into()];
        let all = |c: &Config, engine| rows(c, &found, engine, &served, &empty());
        let v = all(&cfg, false);
        assert_eq!(v.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["A-Q4_K_M", "qwen3:8b", "other:1b", "q4", "q3", "q2"]);
        assert_eq!((row(&v, "A-Q4_K_M").detail.as_str(), row(&v, "A-Q4_K_M").ready), ("Q4_K_M · 5.0 GB", false));
        assert!(v.iter().all(|r| !r.in_use));
        for id in ["A-Q4_K_M", "q3", "other:1b", "q2", "A-Q4_K_M"] {
            let r = row(&all(&cfg, true), id).clone();
            choose(&mut cfg, &r.run, id);
            let now = all(&cfg, true);
            assert_eq!(now.iter().filter(|r| r.in_use).map(|r| r.id.as_str()).collect::<Vec<_>>(), [id]);
        }
        // The service's key is in a saved setup.
        assert!(cfg.profiles.iter().any(|p| p.api_key == "k" && p.base_url.contains("deepseek")));
        assert_eq!(cfg.openai_base_url, server::base_url());
    }

    #[test]
    fn a_download_says_where_it_is() {
        i18n::load(crate::APP, include_str!("../../i18n/en.json"));
        let mut j = Job { items: vec![jobs::Item { want: jobs::Want { size: 5_000_000_000, ..Default::default() }, ..Default::default() }], state: State::Running, done: 1_200_000_000, speed: 34_000_000, ..Job::default() };
        assert_eq!(progress_line(&j), ("1.2 GB / 5.0 GB · 34.0 MB/s · 2 min".into(), false));
        j.state = State::Paused;
        assert_eq!(progress_line(&j).0, "Paused · 1.2 GB / 5.0 GB");
        for f in [Failure::Network, Failure::Host, Failure::Denied, Failure::Gone, Failure::Checksum, Failure::Disk, Failure::Engine] {
            (j.state, j.failure) = (State::Failed, Some(f));
            let (line, bad) = progress_line(&j);
            assert!(bad && line.len() > 10 && !line.starts_with("lite."), "{line}");
        }
    }

    #[test]
    fn the_recommended_quantization_is_chosen_until_the_user_picks() {
        i18n::load(crate::APP, include_str!("../../i18n/en.json"));
        let gib = 1u64 << 30;
        let v = |q: &str, s: u64| hub::Variant { quant: q.into(), stem: format!("M-{q}"), files: vec![(format!("M-{q}.gguf"), s * gib, "0".repeat(64))] };
        let m = hub::Model { repo: hub::Repo { id: "o/M".into(), ..Default::default() }, variants: vec![v("Q2_K", 3), v("Q4_K_M", 5), v("Q8_0", 9), v("BF16", 60)], ..Default::default() };
        let look = Look { room: Room { ram: 16 * gib, vram: 0, disk_free: 40 * gib }, ..Look::default() };
        let mut p = Page { snap: Some(Snap { look: Some(look), ..Snap::default() }), ..Page::default() };
        p.models.found_model(Ok(m));
        let (_, labels, chosen) = p.options(Sel::Quant);
        assert_eq!((labels.len(), chosen), (4, Some(1)));
        assert!(labels[1].contains("Q4_K_M") && labels[1].contains("recommended") && !labels[2].contains("recommended"));
        p.pick_model(Sel::Quant, 3);
        assert_eq!(p.options(Sel::Quant).2, Some(3));
        let Some(Ok(m)) = &p.models.model else { unreachable!() };
        let v = verdicts(m, p.snap.as_ref().unwrap().look.as_ref().unwrap()).0;
        assert!(v[3].disk && v[3].fit == Fit::No && v[1].fit == Fit::Yes);
    }

    #[test]
    fn every_string_is_in_the_catalog() {
        let en: serde_json::Value = serde_json::from_str(include_str!("../../i18n/en.json")).unwrap();
        let src = include_str!("models.rs");
        let src = &src[..src.find("mod tests").unwrap()];
        for (at, call) in src.match_indices("t(\"").chain(src.match_indices("tf(\"")) {
            // A call of `t` or `tf`, not the end of another name.
            if src[..at].chars().last().is_some_and(|c| c.is_alphanumeric() || c == '_') {
                continue;
            }
            let key = src[at + call.len()..].split('"').next().unwrap();
            assert!(en.get(key).or_else(|| en.get(format!("lite.settings.models.{key}"))).is_some(), "{key}");
        }
    }
}
