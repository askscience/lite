//! Settings › Assistant: LiteAura's Settings › Assistant (`assistant.js`,
//! `localModel.js`), drawn natively on [`lite_ai`].
//!
//! The same fields in the same order: AI on or off ("No slop"), the
//! assistant's name, saved setups (save, apply, delete; the chosen one's
//! context window and, for a server on this machine, its start and stop
//! commands and the idle time), the model for summaries, the thinking level,
//! the provider (Ollama: its state, the model picker with delete; an
//! OpenAI-compatible endpoint: base URL, API key, model, whether it answers),
//! and the local model card where the hardware can run it. Under them, who
//! writes songs for Studio ([`music`]).
//!
//! Every decision is lite-ai's; this page draws and calls. The calls block
//! (files, loopback and network requests), so they run on a worker thread
//! made the first time the page shows; answers come through a channel and a
//! byte on a socket the window polls. The page asks only while it is on
//! screen: the model lists when it opens and after a change, the state of
//! Ollama and of the local model every 8 seconds (every second while a
//! download runs), nothing while Settings is closed.

mod images;
mod music;
pub mod web;

use std::io::Read;
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use lite_ai::config::{Config, IDLE, THINK_LEVELS};
use lite_ai::downloads::jobs;
use lite_ai::machine::{Tier, Unfit};
use lite_ai::presets::{self, Kind};
use lite_ai::models::{Choice, ModelList};
use lite_ai::ollama::install::{Failure, Installer, Job, Phase, Source};
use lite_ai::ollama::{self, NoDownload};
use lite_ai::profiles::{self, ProfileSummary};
use lite_ai::{context, neutrino, strata, strata_install};
use lite_ai::music::yue2;
use lite_core::theme::{accent, c, dim, fg};

use crate::cols::Cols;
use crate::download::{self, Ctl};
use lite_ui::anim::{Anim, Ease};
use lite_ui::button::{tool_button, Button, ButtonKind};
use lite_ui::access::{self, Info, Role};
use lite_ui::canvas::{fill_circle, fill_rrect};
use lite_ui::clipboard::Clipboard;
use lite_ui::dialog::{Confirm, DialogEvent, Prompt};
use lite_ui::feedback::{progress, Toast};
use lite_ui::field::{self, hint, FieldEvent, TextField, CONTROL_H, LABEL_GAP, LABEL_H};
use lite_ui::icons::{self, IconFn};
use lite_ui::layout::{Tiles, GROUP_GAP, PAD_X};
use lite_ui::text::baseline;
use lite_ui::menu::{Menu, Select};
use lite_ui::widgets::{SWITCH_H, SWITCH_W};
use lite_ui::{anim, data, i18n, icon, inside, keys, parts, theme, widgets, Canvas, Key, Text, Weight, R};

/// Where something starts and how wide it may be: x, y, width.
type R3 = (f32, f32, f32);

/// A text field of the page.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum F {
    Name,
    Base,
    Key,
    Model,
    Ctx,
    Start,
    Stop,
    /// The music part: a server's address, the key, the engine or the file
    /// that describes a service, the folder with the models.
    MusicUrl,
    MusicKey,
    MusicPath,
    MusicModels,
    /// The images part: a server's address, the key.
    ImageUrl,
    ImageKey,
    /// The key of Brave Search.
    WebKey,
}

const FIELDS: [F; 14] = [F::Name, F::Base, F::Key, F::Model, F::Ctx, F::Start, F::Stop, F::MusicUrl, F::MusicKey, F::MusicPath, F::MusicModels, F::ImageUrl, F::ImageKey, F::WebKey];

impl F {
    fn index(self) -> usize {
        self as usize
    }
}

/// A select of the page.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Sel {
    Saved,
    Summary,
    /// Shown as tiles, not as a menu.
    Provider,
    OllamaModel,
    /// The idle time, in a saved local setup's details.
    Idle,
    /// The idle time, in the local model's card.
    StrataIdle,
    /// A model the endpoint lists.
    OpenAiModel,
    /// Who writes songs, its saved setups, its model.
    MusicWho,
    MusicSaved,
    MusicModel,
    /// Which model the local model's card is about.
    LocalModel,
    /// Which of Strata's quantizations.
    StrataModel,
    /// Who draws pictures, with which model, in which size.
    ImageWho,
    ImageModel,
    ImageQuality,
}

const SELECTS: usize = 15;

/// The model select's last row: type a model by hand.
const OTHER_MODEL: &str = "\u{1}other";

/// A point of the page that does something.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum AiHit {
    Enabled,
    Field(F),
    Select(Sel),
    /// A thinking level, by its place in the list.
    Think(usize),
    /// Who answers, by its place in the options.
    Provider(usize),
    SaveSetup,
    DeleteSetup,
    DeleteModel,
    OllamaInstall,
    OllamaCancel,
    OllamaStart,
    OllamaStop,
    /// The local model's card, for the model it shows.
    LocalUse,
    LocalStart,
    LocalStop,
    /// The local model's card: run models through Ollama instead.
    UseOllama,
    MusicSave,
    MusicDelete,
    MusicTest,
    /// A page of the service's own.
    MusicLink(&'static str),
    /// YuE2: download the chosen size, delete it, its download.
    SongGet,
    SongDelete,
    Song(Ctl),
    ImageTest,
    /// The image models: download the chosen one, delete it, its download.
    ImageGet,
    ImageDelete,
    Image(Ctl),
    LocalGet,
    /// Its download's buttons.
    LocalJob(Ctl),
    /// Its licence, on its maker's page.
    LocalLicense,
    /// A row of the open menu.
    Item(usize),
}

/// The local models with a card.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Local {
    Qwen,
    Neutrino,
}

impl Local {
    fn name(self) -> &'static str {
        match self {
            Local::Qwen => "Qwen4 35B",
            Local::Neutrino => "Neutrino 2",
        }
    }

    /// Of its download.
    fn family(self) -> &'static str {
        match self {
            Local::Qwen => strata_install::FAMILY,
            Local::Neutrino => neutrino::install::FAMILY,
        }
    }
}

enum Action {
    Enabled(bool),
    Name(String),
    Provider(&'static str),
    /// A preset's endpoint (or `""`: a custom one), keeping every key.
    UseEndpoint { base: String, model: String },
    OllamaModel(String),
    OpenAi { base: String, key: String, model: String },
    Think(&'static str),
    Summary(String, String),
    Idle(u32),
    SaveSetup(String),
    ApplySetup(String),
    DeleteSetup(String),
    Extras { id: String, ctx: i64, start: Option<String>, stop: Option<String> },
    DeleteModel(String),
    OllamaInstall,
    OllamaCancel,
    OllamaStart,
    OllamaStop,
    /// With this one of its models.
    LocalUse(Local, String),
    LocalStart(Local, String),
    LocalStop(Local),
    Music(music::Change),
    SongGet(String),
    SongDelete(String),
    Images(images::Change),
    ImageGet,
    ImageDelete(String, String),
    WebKey(String),
    Download(jobs::Ask),
}

enum Req {
    /// Everything, the model lists too when `lists`.
    Refresh { lists: bool },
    /// The state of Ollama and of the local model only.
    Local,
    Act(Action),
    /// Whether the one who writes songs answers: free.
    MusicTest,
    /// The same of the one who draws.
    ImageTest,
}

/// What the worker read.
#[derive(Clone, Default)]
pub struct Snap {
    pub cfg: Config,
    pub profiles: Vec<ProfileSummary>,
    pub suggested: String,
    pub models: Option<ModelList>,
    pub choices: Option<Vec<Choice>>,
    pub ollama: Option<ollama::Status>,
    pub job: Job,
    pub strata: Option<strata::Status>,
    pub neutrino: Option<neutrino::Status>,
    pub music: music::Seen,
    pub images: images::Seen,
    pub web_key: String,
    /// What is being downloaded.
    pub jobs: Vec<jobs::Job>,
}

enum Reply {
    Snap(Box<Snap>),
    Toast(String, bool),
    /// What the test of the music part said.
    Tested(String, bool),
    ImagesTested(String, bool),
}

struct Worker {
    tx: Sender<Req>,
    rx: Receiver<Reply>,
    wake: UnixStream,
    pending: usize,
}

impl Worker {
    fn spawn(slow: bool) -> Option<Worker> {
        let (wake_r, wake_w) = UnixStream::pair().ok()?;
        wake_r.set_nonblocking(true).ok()?;
        let (tx, req_rx) = channel::<Req>();
        let (reply_tx, rx) = channel::<Reply>();
        std::thread::Builder::new()
            .name("assistant".into())
            .spawn(move || {
                // The messages are per thread, and this one writes toasts.
                i18n::load(crate::APP, include_str!("../i18n/en.json"));
                let installer = Installer::default();
                let unfit = lite_ai::machine::unfit_here(slow);
                let send = |r: Reply| {
                    let _ = reply_tx.send(r);
                    use std::io::Write;
                    let _ = (&wake_w).write(&[1]);
                };
                while let Ok(req) = req_rx.recv() {
                    let lists = match req {
                        Req::Refresh { lists } => Some(lists),
                        Req::Local => None,
                        Req::MusicTest => {
                            let (m, err) = music::test(&Config::load());
                            send(Reply::Tested(m, err));
                            None
                        }
                        Req::ImageTest => {
                            let (m, err) = images::test(&Config::load());
                            send(Reply::ImagesTested(m, err));
                            None
                        }
                        Req::Act(a) => {
                            let (lists, toast) = act(a, &installer);
                            // A running chat reads the shared settings again.
                            lite_core::bus::send(lite_core::bus::CHAT, "reload");
                            // An open Studio reads who writes songs.
                            lite_core::bus::send("lite-studio", "provider");
                            if let Some((m, err)) = toast {
                                send(Reply::Toast(m, err));
                            }
                            Some(lists)
                        }
                    };
                    send(Reply::Snap(Box::new(snapshot(lists, &installer, unfit))));
                }
            })
            .ok()?;
        Some(Worker { tx, rx, wake: wake_r, pending: 0 })
    }

    fn send(&mut self, r: Req) {
        if self.tx.send(r).is_ok() {
            self.pending += 1;
        }
    }
}

/// Reads the state: the settings, Ollama, the local model, and the model
/// lists when `lists` is `Some(true)` (`None`: the cheap local state only).
fn snapshot(lists: Option<bool>, installer: &Installer, unfit: Option<Unfit>) -> Snap {
    let cfg = Config::load();
    let (profiles, suggested) = profiles::list(&cfg);
    let all = lists == Some(true) && cfg.enabled;
    let models = all.then(|| lite_ai::models::list(&cfg));
    let choices = all.then(|| lite_ai::models::choices(&cfg));
    let ollama = (cfg.enabled && !cfg.is_openai()).then(|| ollama::status(&cfg.ollama_url, &ollama::Layout::here(), unfit));
    let strata = cfg.enabled.then(|| strata::status(&strata::Ctx::from_env()));
    let neutrino = cfg.enabled.then(|| neutrino::status(&neutrino::Ctx::from_env()));
    let music = music::Seen::of(&cfg);
    let images = images::Seen::of(&cfg);
    Snap { cfg, profiles, suggested, models, choices, ollama, job: installer.job(), strata, neutrino, music, images, web_key: web::key(), jobs: jobs::list() }
}

fn save(f: impl FnOnce(&mut Config)) -> Option<(String, bool)> {
    match lite_ai::config::update(f) {
        Ok(_) => None,
        Err(e) => Some((e.to_string(), true)),
    }
}

/// Runs an action; whether the model lists must be read again, and a toast.
fn act(a: Action, installer: &Installer) -> (bool, Option<(String, bool)>) {
    let err = |key: &str| Some((i18n::t(key).to_string(), true));
    match a {
        Action::Enabled(on) => (on, save(|c| c.enabled = on)),
        Action::Name(n) => (false, save(|c| c.name = n.trim().chars().take(32).collect())),
        Action::Provider(p) => (true, save(|c| c.provider = p.into())),
        Action::UseEndpoint { base, model } => (
            true,
            save(|c| {
                presets::use_endpoint(c, &base, &model);
            }),
        ),
        Action::OllamaModel(m) => (false, save(|c| c.ollama_model = m)),
        Action::OpenAi { base, key, model } => {
            let old = Config::load();
            let moved = old.openai_base_url.trim() != base.trim() || old.openai_api_key.trim() != key.trim();
            (
                moved,
                save(|c| {
                    c.openai_base_url = base.trim().to_string();
                    c.openai_api_key = key.trim().to_string();
                    c.openai_model = model.trim().to_string();
                }),
            )
        }
        Action::Think(l) => (false, save(|c| c.set_think_level(l))),
        Action::Summary(p, m) => (
            false,
            save(|c| {
                c.summary_profile = p;
                c.summary_model = m;
            }),
        ),
        Action::Idle(m) => (false, save(|c| c.idle_minutes = m)),
        Action::SaveSetup(name) => match lite_ai::config::update(|c| profiles::save_current(c, &name)) {
            Ok((_, Ok(_))) => (true, None),
            // lite-ai's own reason (LiteAura shows the server's), e.g. no base URL yet.
            Ok((_, Err(e))) => (false, Some((e, true))),
            _ => (false, err("settings.assistant.setupSaveFailed")),
        },
        Action::ApplySetup(id) => match lite_ai::config::update(|c| profiles::apply(c, &id)) {
            Ok((_, Ok(()))) => (true, None),
            _ => (false, err("settings.assistant.setupApplyFailed")),
        },
        Action::DeleteSetup(id) => {
            let _ = lite_ai::config::update(|c| profiles::delete(c, &id));
            (true, None)
        }
        Action::Extras { id, ctx, start, stop } => match lite_ai::config::update(|c| profiles::update_extras(c, &id, Some(ctx), start.as_deref(), stop.as_deref())) {
            Ok((_, Ok(()))) => (true, None),
            _ => (false, err("settings.assistant.setupSaveFailed")),
        },
        Action::DeleteModel(name) => {
            let cfg = Config::load();
            match ollama::delete(&cfg.ollama_base(), &name) {
                Ok(()) => {
                    let _ = lite_ai::config::update(|c| {
                        if c.ollama_model == name {
                            c.ollama_model.clear();
                        }
                    });
                    (true, Some((i18n::t("settings.models.deleted").to_string(), false)))
                }
                Err(_) => (true, err("settings.models.deleteFailed")),
            }
        }
        Action::OllamaInstall => {
            installer.start(ollama::Layout::here(), Source::official());
            (false, None)
        }
        Action::OllamaCancel => {
            installer.cancel();
            (false, None)
        }
        Action::OllamaStart => {
            let cfg = Config::load();
            if !ollama::daemon::start() || !ollama::daemon::wait_answers(&cfg.ollama_base(), Duration::from_secs(30)) {
                return (true, err("settings.remote.ts.problem.daemon_exited"));
            }
            (true, None)
        }
        Action::OllamaStop => {
            ollama::daemon::stop();
            (true, None)
        }
        Action::LocalUse(which, model) => {
            let r = lite_ai::config::update(|c| {
                let (name, base) = match which {
                    Local::Qwen => (strata::PROFILE_NAME, strata::base_url()),
                    Local::Neutrino => (neutrino::PROFILE_NAME, neutrino::base_url()),
                };
                profiles::save_endpoint_and_apply(c, name, &base, &model);
            });
            (true, r.err().map(|e| (e.to_string(), true)))
        }
        Action::LocalStart(which, model) => {
            let cfg = Config::load();
            let started = match which {
                Local::Qwen => strata::start(&strata::Ctx::from_env(), cfg.idle_minutes, &model),
                Local::Neutrino => neutrino::start(&neutrino::Ctx::from_env(), cfg.idle_minutes),
            };
            match started {
                Ok(()) => (false, None),
                Err(e) => (false, Some((e, true))),
            }
        }
        Action::SongGet(m) => (false, music::download(&m)),
        Action::SongDelete(m) => (false, music::delete(&m)),
        Action::Images(ch) => (false, save(|c| ch.apply(&mut c.images))),
        Action::WebKey(k) => (false, web::keep(&k)),
        Action::ImageGet => (false, images::download()),
        Action::ImageDelete(m, q) => (false, images::delete(&m, &q)),
        Action::Download(a) => (false, download::ask(&a).err().map(|e| (e, true))),
        Action::Music(ch) => (false, save(|c| ch.apply(&mut c.music))),
        Action::LocalStop(which) => {
            match which {
                Local::Qwen => strata::stop(&strata::Ctx::from_env()),
                Local::Neutrino => neutrino::stop(&neutrino::Ctx::from_env()),
            }
            (false, None)
        }
    }
}

/// A dialog over the panel.
pub enum Dialog {
    SaveName(Prompt),
    DeleteSetup(Confirm, String),
    DeleteModel(Confirm, String),
    MusicName(Prompt),
    MusicDelete(Confirm, String),
    SongDelete(Confirm, String),
    ImageDelete(Confirm, String, String),
}

/// How often the local state is asked while the page shows.
const SLOW: Duration = Duration::from_secs(8);
const FAST: Duration = Duration::from_secs(1);

const GAP: f32 = 14.0;
const PAD: f32 = 14.0;
/// Where the words of a card of the page with an icon start.
const CARD_LEAD: f32 = 52.0;
const TEXT: f32 = 13.5;
const BTN_H: f32 = 30.0;
const ICON_BTN: f32 = 32.0;

fn tr(key: &str) -> &'static str {
    i18n::tn("settings.assistant", key)
}

/// The save glyph (LiteAura's `ui/save`), as a lite-ui icon function.
fn save_icon(cv: &mut Canvas, x: f32, y: f32, s: f32, c: lite_ui::tiny_skia::Color) {
    icon::draw(cv, "ui/save", x, y, s, c);
}

/// The page.
pub struct Page {
    worker: Option<Worker>,
    pub snap: Option<Snap>,
    acting: bool,
    next_poll: Option<Instant>,
    fields: Vec<TextField>,
    focus: Option<F>,
    field_rects: [Option<R>; FIELDS.len()],
    select_rects: [Option<R>; SELECTS],
    menu: Option<(Menu, Sel, Vec<String>)>,
    /// The cards of the page.
    pub tiles: Tiles,
    enabled_anim: Anim,
    lines: Vec<(usize, usize)>,
    pub dialog: Option<Dialog>,
    pub toast: Toast,
    clip: Option<Clipboard>,
    /// Waiting for a paste into this field.
    paste_into: Option<F>,
    /// The machine is of the netbook class (`lite_ai::machine::slow`: lite-hw's minimal tier).
    slow: bool,
    /// The page was made narrow (`chrome::NARROW`): icon-only buttons.
    compact: bool,
    /// lite-hw's tier: which providers and local engines are offered.
    tier: Tier,
    /// The model is typed by hand although the endpoint lists models.
    typed_model: bool,
    /// What the test of the music part said, until something changes.
    tested: Option<(String, bool)>,
    /// It is being asked.
    testing: bool,
    /// The same of the images part.
    images_tested: Option<(String, bool)>,
    images_testing: bool,
    /// The one of Strata's models picked before it is in use.
    strata: String,
    /// The model picked in the local model's card.
    local: Option<Local>,
}

impl Default for Page {
    fn default() -> Self {
        let mut fields: Vec<TextField> = FIELDS.iter().map(|_| TextField::default()).collect();
        fields[F::Name.index()].max_len = 32;
        fields[F::Key.index()].secret = true;
        fields[F::MusicKey.index()].secret = true;
        fields[F::ImageKey.index()].secret = true;
        fields[F::WebKey.index()].secret = true;
        fields[F::Ctx.index()].allow = Some(|c| c.is_ascii_digit());
        fields[F::Ctx.index()].max_len = 8;
        for f in [F::Start, F::Stop] {
            fields[f.index()].max_len = 1000;
        }
        Page {
            worker: None,
            snap: None,
            acting: false,
            next_poll: None,
            fields,
            focus: None,
            field_rects: [None; FIELDS.len()],
            select_rects: [None; SELECTS],
            menu: None,
            tiles: Tiles::default(),
            enabled_anim: Anim::new(0.0),
            lines: Vec::new(),
            dialog: None,
            toast: Toast::default(),
            clip: None,
            paste_into: None,
            // Probed when the page first shows (lite-hw reads /proc and /sys).
            slow: false,
            compact: false,
            tier: Tier::Mid,
            typed_model: false,
            tested: None,
            testing: false,
            images_tested: None,
            images_testing: false,
            strata: String::new(),
            local: None,
        }
    }
}

/// Who answers now: the model, and whose it is.
pub fn in_use(cfg: &Config) -> (String, String) {
    let local = presets::find(&cfg.openai_base_url).filter(|p| cfg.is_openai() && p.kind == Kind::Local);
    let who = local.map_or_else(|| provider_label(cfg), |p| i18n::tf("lite.settings.ai.localServer", &[("name", p.name)]));
    let model = if cfg.is_openai() { cfg.openai_model.trim() } else { cfg.ollama_model.trim() };
    if model.is_empty() { (who, String::new()) } else { (model.to_string(), who) }
}

/// The assistant on or off, from another page.
pub fn set_enabled(on: bool) {
    if let Some((e, _)) = save(|c| c.enabled = on) {
        eprintln!("lite-settings: {e}");
    }
    lite_core::bus::send(lite_core::bus::CHAT, "reload");
}

impl Page {
    // ---------- the worker ----------

    /// The page comes on screen: read everything, the lists too.
    pub fn show(&mut self) {
        if self.worker.is_none() {
            self.slow = lite_ai::machine::slow();
            self.tier = lite_ai::machine::tier();
            self.worker = Worker::spawn(self.slow);
        }
        self.send(Req::Refresh { lists: true });
        self.next_poll = None;
    }

    /// The page went off screen: what is typed is kept, nothing more is asked.
    pub fn hidden(&mut self) {
        self.blur();
        self.menu = None;
        self.next_poll = None;
    }

    fn send(&mut self, r: Req) {
        if let Some(w) = &mut self.worker {
            w.send(r);
        }
    }

    fn act(&mut self, a: Action) {
        self.acting = true;
        self.tested = None;
        self.images_tested = None;
        self.send(Req::Act(a));
    }

    fn job_running(&self) -> bool {
        self.snap.as_ref().is_some_and(|s| s.job.running() || [yue2::FAMILY, lite_ai::image::local::FAMILY].iter().any(|f| jobs::of(&s.jobs, f).is_some_and(|j| j.active())))
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.next_poll
    }

    /// Called on every tick while the page shows.
    pub fn tick(&mut self, now: Instant) {
        if self.next_poll.is_some_and(|t| now >= t) && self.worker.as_ref().is_some_and(|w| w.pending == 0) {
            self.next_poll = None;
            self.send(Req::Local);
        }
    }

    pub fn fds(&self) -> Vec<BorrowedFd<'_>> {
        let mut v = Vec::new();
        if let Some(w) = &self.worker {
            v.push(w.wake.as_fd());
        }
        if let Some(c) = &self.clip {
            v.push(c.paste_fd().unwrap_or(c.fd()));
        }
        v
    }

    /// A descriptor of [`Page::fds`] is readable; true when the page changed.
    pub fn fd_ready(&mut self, index: usize, visible: bool) -> bool {
        if index == 1 || self.worker.is_none() {
            return self.clip_ready();
        }
        let Some(w) = self.worker.as_mut() else { return false };
        let mut buf = [0u8; 64];
        while matches!((&w.wake).read(&mut buf), Ok(n) if n > 0) {}
        let mut changed = false;
        let mut snapped = false;
        while let Ok(r) = w.rx.try_recv() {
            match r {
                Reply::Snap(s) => {
                    w.pending = w.pending.saturating_sub(1);
                    snapped = true;
                    let mut s = *s;
                    if let Some(old) = &self.snap {
                        // The lists are kept until they are read again.
                        if s.models.is_none() && old.cfg.is_openai() == s.cfg.is_openai() {
                            s.models = old.models.clone();
                        }
                        if s.choices.is_none() {
                            s.choices = old.choices.clone();
                        }
                    }
                    self.snap = Some(s);
                    changed = true;
                }
                Reply::Tested(m, err) => {
                    self.testing = false;
                    self.tested = Some((m, err));
                    changed = true;
                }
                Reply::ImagesTested(m, err) => {
                    self.images_testing = false;
                    self.images_tested = Some((m, err));
                    changed = true;
                }
                Reply::Toast(m, err) => {
                    self.toast.show(m, err);
                    changed = true;
                }
            }
        }
        if snapped && w.pending == 0 {
            self.acting = false;
            self.sync_fields();
            if visible {
                let fast = self.job_running();
                self.next_poll = Some(Instant::now() + if fast { FAST } else { SLOW });
            }
        }
        changed
    }

    fn clip_ready(&mut self) -> bool {
        let Some(c) = self.clip.as_mut() else { return false };
        if c.paste_fd().is_none() {
            c.dispatch();
            return false;
        }
        match c.paste_ready() {
            Some(t) => {
                if let Some(f) = self.paste_into.take() {
                    self.fields[f.index()].insert(t.trim());
                }
                true
            }
            None => false,
        }
    }

    /// The fields show the settings, except the one being typed in.
    fn sync_fields(&mut self) {
        let Some(s) = &self.snap else { return };
        let active = s.profiles.iter().find(|p| p.active).cloned();
        let ctx = active.as_ref().map(|p| if p.context_tokens > 0 { p.context_tokens.to_string() } else { String::new() }).unwrap_or_default();
        let m = s.cfg.music.current().cloned().unwrap_or_default();
        let i = s.cfg.images.current().cloned().unwrap_or_default();
        let values = [
            s.cfg.name.clone(),
            s.cfg.openai_base_url.clone(),
            s.cfg.openai_api_key.clone(),
            s.cfg.openai_model.clone(),
            ctx,
            active.as_ref().map(|p| p.start_command.clone()).unwrap_or_default(),
            active.as_ref().map(|p| p.stop_command.clone()).unwrap_or_default(),
            m.url,
            m.api_key,
            m.path,
            m.models,
            i.url,
            i.api_key,
            s.web_key.clone(),
        ];
        for (f, v) in FIELDS.iter().zip(values) {
            if self.focus != Some(*f) && self.fields[f.index()].text() != v {
                self.fields[f.index()].set(&v);
            }
        }
        let on = if s.cfg.enabled { 1.0 } else { 0.0 };
        if self.enabled_anim.value() != on && !self.enabled_anim.running() {
            self.enabled_anim.set(on);
        }
    }

    // ---------- fields ----------

    /// Leaves the field being typed in, saving what changed.
    fn blur(&mut self) {
        let Some(f) = self.focus.take() else { return };
        self.fields[f.index()].focused = false;
        self.commit(f);
    }

    fn focus_field(&mut self, f: F) {
        if self.focus == Some(f) {
            return;
        }
        self.blur();
        self.focus = Some(f);
        self.fields[f.index()].focused = true;
    }

    fn text_of(&self, f: F) -> String {
        self.fields[f.index()].text().trim().to_string()
    }

    fn commit(&mut self, f: F) {
        let Some(s) = self.snap.clone() else { return };
        match f {
            F::Name => {
                let n = self.text_of(F::Name);
                if n != s.cfg.name {
                    self.act(Action::Name(n));
                }
            }
            F::Base | F::Key | F::Model => {
                let (base, key, model) = (self.text_of(F::Base), self.text_of(F::Key), self.text_of(F::Model));
                if base != s.cfg.openai_base_url.trim() || key != s.cfg.openai_api_key.trim() || model != s.cfg.openai_model.trim() {
                    self.act(Action::OpenAi { base, key, model });
                }
            }
            F::ImageUrl | F::ImageKey => self.commit_images(&s.cfg),
            F::WebKey => {
                let key = self.text_of(F::WebKey);
                if key != s.web_key {
                    self.act(Action::WebKey(key));
                }
            }
            F::MusicUrl | F::MusicKey | F::MusicPath | F::MusicModels => self.commit_music(&s.cfg),
            F::Ctx | F::Start | F::Stop => {
                let Some(p) = s.profiles.iter().find(|p| p.active) else { return };
                let Some(ctx) = context::parse_tokens(&self.text_of(F::Ctx)).filter(|n| context::check_tokens(*n).is_ok()) else {
                    self.toast.show(i18n::t("settings.assistant.setupSaveFailed").into(), true);
                    let v = if p.context_tokens > 0 { p.context_tokens.to_string() } else { String::new() };
                    self.fields[F::Ctx.index()].set(&v);
                    return;
                };
                let (start, stop) = (self.text_of(F::Start), self.text_of(F::Stop));
                let changed = ctx != p.context_tokens || (p.local && (start != p.start_command || stop != p.stop_command));
                if changed {
                    let local = p.local;
                    self.act(Action::Extras { id: p.id.clone(), ctx, start: local.then_some(start), stop: local.then_some(stop) });
                }
            }
        }
    }

    /// A key; true when the page took it.
    pub fn key(&mut self, k: Key) -> bool {
        if self.dialog.is_some() {
            let ev = match &mut self.dialog {
                Some(Dialog::SaveName(p) | Dialog::MusicName(p)) => p.key(k),
                Some(_) if k.code == keys::code::ESC => DialogEvent::Cancel,
                Some(_) if k.code == keys::code::ENTER => DialogEvent::Submit,
                _ => DialogEvent::None,
            };
            self.dialog_event(ev);
            return true;
        }
        if self.menu.is_some() && k.code == keys::code::ESC {
            self.menu = None;
            return true;
        }
        let Some(f) = self.focus else { return false };
        if k.ctrl && k.letter == Some('v') {
            if self.clip.is_none() {
                self.clip = Clipboard::connect();
            }
            if let Some(c) = self.clip.as_mut() {
                match c.request() {
                    Some(t) => {
                        self.fields[f.index()].insert(t.trim());
                    }
                    None => self.paste_into = Some(f),
                }
            }
            return true;
        }
        if k.code == keys::code::TAB {
            let i = FIELDS.iter().position(|x| *x == f).unwrap_or(0);
            let next = (1..FIELDS.len()).map(|d| FIELDS[(i + if k.shift { FIELDS.len() - d } else { d }) % FIELDS.len()]).find(|x| self.field_rects[x.index()].is_some());
            match next {
                Some(n) => self.focus_field(n),
                None => self.blur(),
            }
            return true;
        }
        if k.code == keys::code::ESC {
            self.blur();
            return true;
        }
        match self.fields[f.index()].key(k) {
            FieldEvent::Submit => self.blur(),
            FieldEvent::Ignored => return false,
            _ => {}
        }
        true
    }

    // ---------- clicks ----------

    /// A press on `hit` at (x, y); true when the page changed.
    pub fn click(&mut self, hit: AiHit, text: &Text, x: f32, win: (f32, f32)) -> bool {
        if let AiHit::Item(i) = hit {
            return self.pick(i);
        }
        self.menu = None;
        if let AiHit::Field(f) = hit {
            self.focus_field(f);
            if let Some(r) = self.field_rects[f.index()] {
                self.fields[f.index()].click(text, r, x, TEXT);
            }
            return true;
        }
        self.blur();
        let Some(s) = self.snap.clone() else { return true };
        match hit {
            AiHit::Enabled => {
                let on = !s.cfg.enabled;
                self.enabled_anim.to(if on { 1.0 } else { 0.0 }, anim::NORMAL, Ease::OutCubic);
                self.act(Action::Enabled(on));
                if let Some(snap) = self.snap.as_mut() {
                    snap.cfg.enabled = on;
                }
            }
            AiHit::Select(sel) => self.open_menu(sel, text, win),
            AiHit::Think(i) => self.act(Action::Think(THINK_LEVELS[i])),
            AiHit::Provider(i) => {
                let (values, _, chosen) = self.options(Sel::Provider);
                if let Some(v) = values.get(i).filter(|_| chosen != Some(i)) {
                    self.choose_provider(v);
                }
            }
            AiHit::SaveSetup => {
                let mut p = Prompt::new(tr("setupName").into(), &s.suggested, i18n::t("common.ok"), i18n::t("common.cancel"));
                p.layout(text, win.0, win.1);
                self.dialog = Some(Dialog::SaveName(p));
            }
            AiHit::DeleteSetup => {
                if let Some(p) = s.profiles.iter().find(|p| p.active) {
                    let msg = i18n::tf("settings.assistant.deleteSetupConfirm", &[("name", &p.name)]);
                    let mut c = Confirm::new(msg, tr("deleteSetup"), i18n::t("common.cancel"), true);
                    c.layout(text, win.0, win.1);
                    self.dialog = Some(Dialog::DeleteSetup(c, p.id.clone()));
                }
            }
            AiHit::DeleteModel => {
                let m = s.cfg.ollama_model.clone();
                if !m.is_empty() {
                    let mut c = Confirm::new(i18n::tf("settings.models.deleteAsk", &[("model", &m)]), i18n::t("settings.models.delete"), i18n::t("common.cancel"), true);
                    c.layout(text, win.0, win.1);
                    self.dialog = Some(Dialog::DeleteModel(c, m));
                }
            }
            AiHit::OllamaInstall => self.act(Action::OllamaInstall),
            AiHit::OllamaCancel => self.act(Action::OllamaCancel),
            AiHit::OllamaStart => self.act(Action::OllamaStart),
            AiHit::OllamaStop => self.act(Action::OllamaStop),
            AiHit::LocalUse | AiHit::LocalStart => {
                let which = self.local_shown(&s);
                let model = match (which, &s.strata) {
                    (Local::Qwen, Some(st)) => self.strata_model(&s.cfg, st).to_string(),
                    _ => neutrino::MODEL_NAME.to_string(),
                };
                self.act(if hit == AiHit::LocalUse { Action::LocalUse(which, model) } else { Action::LocalStart(which, model) });
            }
            AiHit::LocalStop => self.act(Action::LocalStop(self.local_shown(&s))),
            AiHit::LocalGet => {
                let job = match self.local_shown(&s) {
                    Local::Qwen => strata_install::job(),
                    Local::Neutrino => neutrino::install::job(),
                };
                self.act(Action::Download(jobs::Ask::Add(Box::new(job))));
            }
            AiHit::LocalLicense => {
                crate::tailscale::open_url(neutrino::LICENSE_URL);
            }
            AiHit::LocalJob(ctl) => {
                if let Some(j) = jobs::of(&s.jobs, self.local_shown(&s).family()) {
                    self.act(Action::Download(ctl.ask(j)));
                }
            }
            AiHit::UseOllama => self.act(Action::Provider("ollama")),
            AiHit::ImageTest | AiHit::ImageGet | AiHit::ImageDelete | AiHit::Image(_) => self.click_images(hit, &s, text, win),
            AiHit::MusicLink(url) => {
                crate::tailscale::open_url(url);
            }
            AiHit::MusicSave | AiHit::MusicDelete | AiHit::MusicTest | AiHit::SongGet | AiHit::SongDelete | AiHit::Song(_) => self.click_music(hit, &s, text, win),
            AiHit::Field(_) | AiHit::Item(_) => {}
        }
        true
    }

    /// A press outside the page's controls: the field loses the focus.
    pub fn click_elsewhere(&mut self) -> bool {
        let had = self.focus.is_some() || self.menu.is_some();
        self.menu = None;
        self.blur();
        had
    }

    /// The options of a select, their labels and which one is chosen.
    fn options(&self, sel: Sel) -> (Vec<String>, Vec<String>, Option<usize>) {
        let Some(s) = &self.snap else { return (Vec::new(), Vec::new(), None) };
        let cfg = &s.cfg;
        let mut values = Vec::new();
        let mut labels = Vec::new();
        match sel {
            Sel::Saved => {
                values.push(String::new());
                labels.push(if s.profiles.is_empty() { tr("noSavedSetups") } else { tr("unsavedSetup") }.to_string());
                for p in &s.profiles {
                    values.push(p.id.clone());
                    labels.push(p.name.clone());
                }
            }
            Sel::Summary => {
                values.push(String::new());
                labels.push(tr("summarySame").to_string());
                for p in s.choices.iter().flatten() {
                    for m in &p.models {
                        values.push(format!("{}\u{1}{m}", p.id));
                        labels.push(format!("{} · {m}", p.name));
                    }
                }
            }
            Sel::Provider => {
                if presets::ollama_offered(self.tier, !cfg.is_openai()) {
                    values.push("ollama".to_string());
                    labels.push(tr("providerOllama").to_string());
                }
                for p in presets::offered(self.tier) {
                    values.push(format!("preset:{}", p.id));
                    labels.push(match p.kind {
                        Kind::Remote => p.name.to_string(),
                        Kind::Local => i18n::tf("lite.settings.ai.localServer", &[("name", p.name)]),
                    });
                }
                values.push("custom".to_string());
                labels.push(i18n::t("lite.settings.ai.customEndpoint").to_string());
            }
            Sel::OpenAiModel => {
                for m in s.models.iter().filter(|l| l.provider == "openai").flat_map(|l| l.models.iter()) {
                    values.push(m.clone());
                    labels.push(m.clone());
                }
                values.push(OTHER_MODEL.to_string());
                labels.push(i18n::t("lite.settings.ai.otherModel").to_string());
            }
            Sel::OllamaModel => {
                for m in s.models.iter().filter(|l| l.provider == "ollama").flat_map(|l| l.models.iter()) {
                    values.push(m.clone());
                    labels.push(m.clone());
                }
            }
            Sel::ImageWho | Sel::ImageModel | Sel::ImageQuality => images::options(sel, cfg, &mut values, &mut labels),
            Sel::MusicWho | Sel::MusicSaved | Sel::MusicModel => music::options(sel, cfg, &mut values, &mut labels),
            Sel::LocalModel => {
                for m in locals(s) {
                    values.push(m.name().to_string());
                    labels.push(m.name().to_string());
                }
            }
            Sel::StrataModel => {
                for v in s.strata.iter().flat_map(|st| &st.variants) {
                    values.push(v.name.clone());
                    labels.push(v.quant.clone());
                }
            }
            Sel::Idle | Sel::StrataIdle => {
                for m in IDLE {
                    values.push(m.to_string());
                    labels.push(idle_label(m));
                }
            }
        }
        let current = match sel {
            Sel::ImageWho | Sel::ImageModel | Sel::ImageQuality => images::current(sel, cfg),
            Sel::MusicWho | Sel::MusicSaved | Sel::MusicModel => music::current(sel, cfg),
            Sel::Saved => s.profiles.iter().find(|p| p.active).map(|p| p.id.clone()).unwrap_or_default(),
            Sel::Summary => {
                let v = if cfg.summary_profile.is_empty() { String::new() } else { format!("{}\u{1}{}", cfg.summary_profile, cfg.summary_model) };
                if values.contains(&v) {
                    v
                } else {
                    String::new()
                }
            }
            Sel::Provider => provider_value(cfg),
            Sel::OpenAiModel => if self.typed_model { OTHER_MODEL.to_string() } else { cfg.openai_model.clone() },
            Sel::OllamaModel => cfg.ollama_model.clone(),
            Sel::LocalModel => self.local_shown(s).name().to_string(),
            Sel::StrataModel => s.strata.as_ref().map_or("", |st| self.strata_model(cfg, st)).to_string(),
            Sel::Idle | Sel::StrataIdle => cfg.idle_minutes.to_string(),
        };
        let chosen = values.iter().position(|v| *v == current);
        (values, labels, chosen)
    }

    fn open_menu(&mut self, sel: Sel, text: &Text, win: (f32, f32)) {
        let Some(anchor) = self.select_rects[sel as usize] else { return };
        let (values, labels, chosen) = self.options(sel);
        if values.is_empty() {
            return;
        }
        self.menu = Some((Menu::open(text, &labels, chosen, anchor, win), sel, values));
    }

    fn choose_provider(&mut self, v: &str) {
        self.typed_model = false;
        if v == "ollama" {
            self.act(Action::Provider("ollama"));
        } else if let Some(p) = v.strip_prefix("preset:").and_then(presets::by_id) {
            self.act(Action::UseEndpoint { base: p.base_url.into(), model: p.model.into() });
        } else {
            self.act(Action::UseEndpoint { base: String::new(), model: String::new() });
        }
    }

    fn pick(&mut self, i: usize) -> bool {
        let Some((_, sel, values)) = self.menu.take() else { return false };
        let Some(v) = values.get(i).cloned() else { return true };
        match sel {
            Sel::Saved if !v.is_empty() => self.act(Action::ApplySetup(v)),
            Sel::Saved => {}
            Sel::Summary => {
                let (p, m) = v.split_once('\u{1}').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or_default();
                self.act(Action::Summary(p, m));
            }
            Sel::Provider => self.choose_provider(&v),
            Sel::OpenAiModel if v == OTHER_MODEL => {
                self.typed_model = true;
                self.focus_field(F::Model);
            }
            Sel::OpenAiModel => {
                self.typed_model = false;
                let (base, key) = (self.text_of(F::Base), self.text_of(F::Key));
                self.act(Action::OpenAi { base, key, model: v });
            }
            Sel::OllamaModel => self.act(Action::OllamaModel(v)),
            Sel::LocalModel => self.local = [Local::Qwen, Local::Neutrino].into_iter().find(|m| m.name() == v),
            Sel::StrataModel => {
                // The one in use changes at once, else it waits for "Use it" or "Start".
                let used = self.snap.as_ref().is_some_and(|s| s.strata.as_ref().is_some_and(|st| strata_used(&s.cfg, st)));
                self.strata.clone_from(&v);
                if used {
                    self.act(Action::LocalUse(Local::Qwen, v));
                }
            }
            Sel::ImageWho | Sel::ImageModel | Sel::ImageQuality => self.act(Action::Images(images::Change::pick(sel, v))),
            Sel::MusicWho | Sel::MusicSaved | Sel::MusicModel => self.act(Action::Music(music::Change::pick(sel, v))),
            Sel::Idle | Sel::StrataIdle => {
                if let Ok(m) = v.parse() {
                    self.act(Action::Idle(m));
                }
            }
        }
        true
    }

    /// Whether a menu is open (it takes the pointer first).
    pub fn menu_open(&self) -> bool {
        self.menu.is_some()
    }

    /// The open menu's rows (screen coordinates), for the panel's hit list.
    pub fn menu_rows(&self) -> Option<Vec<(R, usize)>> {
        let (m, _, _) = self.menu.as_ref()?;
        Some((0..m.items.len()).filter_map(|i| m.row_rect(i).map(|r| (r, i))).collect())
    }

    pub fn close_menu(&mut self) {
        self.menu = None;
    }

    pub fn scroll_menu(&mut self, dy: f32) -> bool {
        self.menu.as_mut().is_some_and(|(m, _, _)| m.scroll(dy))
    }

    /// The menu over everything (screen coordinates).
    pub fn paint_menu(&self, cv: &mut Canvas, text: &mut Text, hover: &dyn Fn(AiHit) -> f32) {
        if let Some((m, _, _)) = &self.menu {
            m.paint(cv, text, |i| hover(AiHit::Item(i)));
        }
    }

    // ---------- dialogs ----------

    pub fn dialog_press(&mut self, text: &Text, x: f32, y: f32) {
        let ev = match &mut self.dialog {
            Some(Dialog::SaveName(p) | Dialog::MusicName(p)) => p.press(text, x, y),
            Some(Dialog::DeleteSetup(c, _) | Dialog::DeleteModel(c, _) | Dialog::MusicDelete(c, _) | Dialog::SongDelete(c, _) | Dialog::ImageDelete(c, ..)) if inside(c.ok_r, x, y) => DialogEvent::Submit,
            Some(Dialog::DeleteSetup(c, _) | Dialog::DeleteModel(c, _) | Dialog::MusicDelete(c, _) | Dialog::SongDelete(c, _) | Dialog::ImageDelete(c, ..)) if inside(c.cancel_r, x, y) || !inside(c.card, x, y) => DialogEvent::Cancel,
            _ => DialogEvent::None,
        };
        self.dialog_event(ev);
    }

    fn dialog_event(&mut self, ev: DialogEvent) {
        match ev {
            DialogEvent::Cancel => self.dialog = None,
            DialogEvent::Submit => match self.dialog.take() {
                Some(Dialog::SaveName(p)) => self.act(Action::SaveSetup(p.value().to_string())),
                Some(Dialog::DeleteSetup(_, id)) => self.act(Action::DeleteSetup(id)),
                Some(Dialog::DeleteModel(_, m)) => self.act(Action::DeleteModel(m)),
                Some(Dialog::MusicName(p)) => self.act(Action::Music(music::Change::SaveAs(p.value().to_string()))),
                Some(Dialog::ImageDelete(_, m, q)) => self.act(Action::ImageDelete(m, q)),
                Some(Dialog::SongDelete(_, m)) => self.act(Action::SongDelete(m)),
                Some(Dialog::MusicDelete(_, id)) => self.act(Action::Music(music::Change::Delete(id))),
                None => {}
            },
            _ => {}
        }
    }

    pub fn paint_dialog(&self, cv: &mut Canvas, text: &mut Text, w: f32, h: f32, hover: [f32; 2]) {
        match &self.dialog {
            Some(Dialog::SaveName(p) | Dialog::MusicName(p)) => p.paint(cv, text, (0.0, 0.0, w, h), hover),
            Some(Dialog::DeleteSetup(c, _) | Dialog::DeleteModel(c, _) | Dialog::MusicDelete(c, _) | Dialog::SongDelete(c, _) | Dialog::ImageDelete(c, ..)) => c.paint(cv, text, (0.0, 0.0, w, h), hover),
            None => {}
        }
    }

    pub fn dialog_buttons(&self) -> Option<[R; 2]> {
        match &self.dialog {
            Some(Dialog::SaveName(p) | Dialog::MusicName(p)) => Some([p.cancel_r, p.ok_r]),
            Some(Dialog::DeleteSetup(c, _) | Dialog::DeleteModel(c, _) | Dialog::MusicDelete(c, _) | Dialog::SongDelete(c, _) | Dialog::ImageDelete(c, ..)) => Some([c.cancel_r, c.ok_r]),
            None => None,
        }
    }

    /// The switch is sliding.
    pub fn animating(&self) -> bool {
        self.enabled_anim.running()
    }

    // ---------- painting ----------

    /// Paints the page from `y` in a column `w` wide at `x`; returns where it
    /// ends. `compact`: the window is narrow (icon-only buttons). `marks`
    /// gets where each field's label is (its i18n key, y, height), for the
    /// search.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(&mut self, cv: &mut Canvas, text: &mut Text, cols: &mut Cols, compact: bool, hover: &dyn Fn(AiHit) -> f32, hits: &mut Vec<(R, AiHit)>, marks: &mut Vec<(&'static str, f32, f32)>) {
        self.compact = compact;
        self.field_rects = [None; FIELDS.len()];
        self.select_rects = [None; SELECTS];
        self.tiles.begin();
        let Some(s) = self.snap.clone() else {
            let (x, _, y) = cols.at(0);
            text.draw(cv, i18n::t("settings.remote.reading"), x, y + 18.0, 13.0, Weight::Regular, dim());
            return cols.put(0, y + 30.0);
        };
        let cfg = &s.cfg;

        // Who answers now, with the switch of it all.
        let (ox, ow, mut y) = cols.at(0);
        // What is on the cards.
        let (x, w) = (ox + PAD_X, ow - 2.0 * PAD_X);
        let top = y;
        y = self.tiles.open(cv, text, ox, y, ow, i18n::t("settings.section.assistant"));
        marks.push(("settings.assistant.enabled", top, y - top));
        let sw = (ox + ow - PAD_X - SWITCH_W, top + 15.0);
        {
            access::add(cv, (sw.0, sw.1, SWITCH_W, SWITCH_H), || Info::new(Role::Switch, tr("enabled")).on(cfg.enabled));
            let _q = access::quiet(cv);
            widgets::switch(cv, sw.0, sw.1, self.enabled_anim.value());
        }
        hits.push(((ox, top, ow, y - top), AiHit::Enabled));
        if !cfg.enabled {
            y += hint(cv, text, x, y - 6.0, w, tr("enabledHint"), false, &mut self.lines);
            y = self.tiles.close(y - 6.0);
            return cols.next(0, y);
        }
        let (model, who) = in_use(cfg);
        text.draw_fit(cv, &model, x, baseline(y - 4.0, 36.0, 28.0), 28.0, Weight::Light, fg(), w);
        y += 36.0;
        if !who.is_empty() {
            let there = s.models.as_ref().is_some_and(|m| m.available);
            fill_circle(cv, x + 4.0, y + 8.0, 4.0, if there { accent() } else { dim() });
            text.draw_fit(cv, &who, x + 16.0, baseline(y, 18.0, 13.0), 13.0, Weight::Regular, dim(), w - 16.0);
            y += 18.0;
        }
        y += GAP;

        // Thinking.
        let from = y;
        y = self.label(cv, text, x, y, w, i18n::t("chat.thinking"));
        let mut rects = Vec::with_capacity(THINK_LEVELS.len());
        let widths: Vec<f32> = THINK_LEVELS.iter().map(|l| data::chip_width(text, think_label(l), false, false)).collect();
        let end = data::flow(widths, x, y, w, data::CHIP_H, 6.0, &mut rects);
        for (i, (r, l)) in rects.into_iter().zip(THINK_LEVELS).enumerate() {
            data::chip(cv, text, r, think_label(l), None, cfg.think_level == l, hover(AiHit::Think(i)), None);
            hits.push((r, AiHit::Think(i)));
        }
        y = end;
        marks.push(("chat.thinking", from, y - from));
        y += GAP;

        // The model for summaries.
        marks.push(("settings.assistant.summaryModel", y, LABEL_H + LABEL_GAP + CONTROL_H));
        y = self.label(cv, text, x, y, w, tr("summaryModel"));
        let (_, labels, chosen) = self.options(Sel::Summary);
        let label = chosen.and_then(|i| labels.get(i).cloned()).unwrap_or_else(|| tr("summarySame").to_string());
        self.select(cv, text, (x, y, w, CONTROL_H), Sel::Summary, &label, hover, hits);
        y += CONTROL_H;
        y += hint(cv, text, x, y, w, tr("summaryHint"), false, &mut self.lines);
        y = self.tiles.close(y);

        y = self.tiles.open(cv, text, ox, y, ow, "");
        // The assistant's name.
        marks.push(("settings.assistant.name", y, LABEL_H + LABEL_GAP + CONTROL_H));
        y = self.text_field(cv, text, (x, y, w.min(360.0)), w, F::Name, tr("name"), "", hits);
        // LiteAura's hint under the name speaks of the voice command: Lite has no voice yet.
        y += GAP;

        // Saved setups.
        marks.push(("settings.assistant.savedSetups", y, LABEL_H + LABEL_GAP + CONTROL_H));
        y = self.label(cv, text, x, y, w, tr("savedSetups"));
        let active = s.profiles.iter().find(|p| p.active).cloned();
        let sw = w - 2.0 * (ICON_BTN + 6.0);
        let label = match &active {
            Some(p) => p.name.clone(),
            None if s.profiles.is_empty() => tr("noSavedSetups").to_string(),
            None => tr("unsavedSetup").to_string(),
        };
        self.select(cv, text, (x, y, sw, CONTROL_H), Sel::Saved, &label, hover, hits);
        let cy = y + CONTROL_H / 2.0;
        let bx = x + sw + 6.0 + ICON_BTN / 2.0;
        tool_button(cv, bx, cy, ICON_BTN, save_icon, fg(), hover(AiHit::SaveSetup));
        hits.push(((bx - ICON_BTN / 2.0, cy - ICON_BTN / 2.0, ICON_BTN, ICON_BTN), AiHit::SaveSetup));
        let bx = bx + ICON_BTN + 6.0;
        let del = active.is_some();
        tool_button(cv, bx, cy, ICON_BTN, icons::trash, if del { fg() } else { dim() }, if del { hover(AiHit::DeleteSetup) } else { 0.0 });
        if del {
            hits.push(((bx - ICON_BTN / 2.0, cy - ICON_BTN / 2.0, ICON_BTN, ICON_BTN), AiHit::DeleteSetup));
        }
        y += CONTROL_H;
        if let Some(p) = &active {
            // The chosen setup's window and, for a local server, its commands.
            y += GAP - 4.0;
            let ix = x + 12.0;
            let iw = w - 12.0;
            y = self.text_field(cv, text, (ix, y, iw.min(220.0)), iw, F::Ctx, tr("contextWindow"), tr("contextAuto"), hits);
            let n = context::parse_tokens(self.fields[F::Ctx.index()].text()).unwrap_or(0);
            let msg = if n > 0 { i18n::tf("settings.assistant.contextPages", &[("pages", &context::pages_of(n).to_string())]) } else { tr("contextAutoHint").to_string() };
            y += hint(cv, text, ix, y, iw, &msg, false, &mut self.lines);
            if p.local {
                y += GAP - 4.0;
                y = self.text_field(cv, text, (ix, y, iw), iw, F::Start, tr("startCommand"), "~/strata/terminal/start.sh", hits);
                y += GAP - 6.0;
                y = self.text_field(cv, text, (ix, y, iw), iw, F::Stop, tr("stopCommand"), "pkill -f strata", hits);
                y += GAP - 6.0;
                y = self.label(cv, text, ix, y, iw, i18n::t("settings.assistant.local.idle"));
                self.select(cv, text, (ix, y, iw.min(220.0), CONTROL_H), Sel::Idle, &idle_label(cfg.idle_minutes), hover, hits);
                y += CONTROL_H;
                y += hint(cv, text, ix, y, iw, tr("startStopHint"), false, &mut self.lines);
            }
        }
        y = self.tiles.close(y);

        cols.next(0, y);

        // The provider and its details.
        let (ox, ow, mut y) = cols.at(1);
        let (x, w) = (ox + PAD_X, ow - 2.0 * PAD_X);
        let from = y;
        y = self.tiles.open(cv, text, ox, y, ow, tr("provider"));
        y = self.providers(cv, text, (x, y, w), hover, hits);
        marks.push(("settings.assistant.provider", from, y - from));
        let msg = if self.tier == Tier::Minimal { i18n::t("lite.settings.ai.remoteOnly") } else { tr("providerHint") };
        y += hint(cv, text, x, y, w, msg, false, &mut self.lines) + GAP - 2.0;
        if cfg.is_openai() {
            y = self.openai_fields(cv, text, x, w, y, &s, hover, hits, marks);
        } else {
            marks.push(("settings.assistant.aiModel", y, LABEL_H + LABEL_GAP + CONTROL_H));
            y = self.ollama_fields(cv, text, x, w, y, &s, hover, hits);
        }
        y = self.tiles.close(y);

        // The local model, where the hardware can run it.
        // Local engines only where the hardware class offers them.
        if self.tier == Tier::Gpu && !locals(&s).is_empty() {
            marks.push(("settings.assistant.local.title", y, 60.0));
            y = self.local_card(cv, text, (ox, y, ow), &s, hover, hits) + GROUP_GAP;
        }
        cols.next(1, y);
        let (ox, ow, mut y) = cols.at(0);
        let (x, w) = (ox + PAD_X, ow - 2.0 * PAD_X);
        marks.push(("lite.settings.music.title", y, 110.0));
        y = self.tiles.open(cv, text, ox, y, ow, i18n::t("lite.settings.music.title"));
        y = self.paint_music(cv, text, x, w, y, &s, hover, hits, marks);
        y = self.tiles.close(y);
        cols.next(0, y);
        let (ox, ow, mut y) = cols.at(1);
        let (x, w) = (ox + PAD_X, ow - 2.0 * PAD_X);
        marks.push(("settings.section.images", y, 110.0));
        y = self.tiles.open(cv, text, ox, y, ow, i18n::t("settings.section.images"));
        y = self.paint_images(cv, text, x, w, y, &s, hover, hits);
        y = self.tiles.close(y);
        cols.next(1, y);
        if web::here() {
            let (ox, ow, mut y) = cols.at(0);
            let (x, w) = (ox + PAD_X, ow - 2.0 * PAD_X);
            marks.push((web::TITLE, y, 110.0));
            y = self.tiles.open(cv, text, ox, y, ow, i18n::t(web::TITLE));
            y = self.text_field(cv, text, (x, y, w), w, F::WebKey, &format!("Brave Search · {}", tr("apiKey")), "", hits);
            y += hint(cv, text, x, y, w, i18n::t("lite.settings.search.hint"), false, &mut self.lines);
            y += hint(cv, text, x, y, w, &i18n::tf("lite.settings.ai.keyAt", &[("site", "brave.com/search/api")]), false, &mut self.lines);
            y = self.tiles.close(y);
            cols.next(0, y);
        }
    }

    /// Who can answer, one tile each; returns where they end.
    fn providers(&mut self, cv: &mut Canvas, text: &mut Text, (x, y, w): R3, hover: &dyn Fn(AiHit) -> f32, hits: &mut Vec<(R, AiHit)>) -> f32 {
        const H: f32 = 50.0;
        const GAP: f32 = 8.0;
        let (values, labels, chosen) = self.options(Sel::Provider);
        let n = (((w + GAP) / (128.0 + GAP)).floor() as usize).max(2);
        let tw = (w - (n - 1) as f32 * GAP) / n as f32;
        for (i, v) in values.iter().enumerate() {
            let r = ((x + (i % n) as f32 * (tw + GAP)).round(), y + (i / n) as f32 * (H + GAP), tw.floor(), H);
            // A service by its name, and where it is.
            let preset = v.strip_prefix("preset:").and_then(presets::by_id);
            let name = preset.map_or(labels[i].as_str(), |p| p.name);
            // The last one takes the row's rest for a long name.
            let long = i + 1 == values.len() && text.width(name, 13.0, Weight::Medium) > r.2 - 20.0;
            let r = if long { (r.0, r.1, (x + w - r.0).floor(), H) } else { r };
            hits.push((r, AiHit::Provider(i)));
            if !cv.visible(r.0, r.1, r.2, r.3) {
                continue;
            }
            let place = match preset {
                Some(p) if p.kind == Kind::Remote => p.base_url.split('/').nth(2).unwrap_or_default(),
                Some(_) => i18n::t("lite.images.local"),
                None => "",
            };
            let on = chosen == Some(i);
            access::add(cv, r, || Info::new(Role::Choice, name).on(on));
            let _q = access::quiet(cv);
            let th = theme::current();
            let rad = th.round(12.0);
            let (ink, small) = if on { (th.color("palette.on_accent"), th.color("palette.on_accent")) } else { (fg(), dim()) };
            fill_rrect(cv, r.0, r.1, r.2, r.3, rad, if on { accent() } else { c("panel.tile") });
            if !on {
                widgets::highlight(cv, r, rad, 0.06, hover(AiHit::Provider(i)));
            }
            let room = r.2 - 20.0;
            let ty = if place.is_empty() { r.1 + 15.0 } else { r.1 + 6.0 };
            text.draw_fit(cv, name, r.0 + 10.0, baseline(ty, 20.0, 13.0), 13.0, Weight::Medium, ink, room);
            text.draw_fit(cv, place, r.0 + 10.0, baseline(r.1 + 25.0, 17.0, 11.0), 11.0, Weight::Regular, small, room);
        }
        y + values.len().div_ceil(n) as f32 * (H + GAP) - GAP
    }

    fn label(&self, cv: &mut Canvas, text: &mut Text, x: f32, y: f32, w: f32, label: &str) -> f32 {
        field::label(cv, text, x, y, w, label);
        y + LABEL_H + LABEL_GAP
    }

    /// A field `w` wide under its label (which has `room`), its top left at
    /// `(x, y)`; returns where it ends.
    #[allow(clippy::too_many_arguments)]
    fn text_field(&mut self, cv: &mut Canvas, text: &mut Text, (x, y, w): (f32, f32, f32), room: f32, f: F, label: &str, placeholder: &str, hits: &mut Vec<(R, AiHit)>) -> f32 {
        let r = self.fields[f.index()].paint_labelled(cv, text, (x, y, w, CONTROL_H), label, room, TEXT, placeholder);
        self.field_rects[f.index()] = Some(r);
        hits.push((r, AiHit::Field(f)));
        r.1 + r.3
    }

    /// A closed select in `r` showing `label`.
    #[allow(clippy::too_many_arguments)]
    fn select(&mut self, cv: &mut Canvas, text: &mut Text, r: R, sel: Sel, label: &str, hover: &dyn Fn(AiHit) -> f32, hits: &mut Vec<(R, AiHit)>) {
        let open = self.menu.as_ref().is_some_and(|(_, s, _)| *s == sel);
        Select::new(label).open(open).paint(cv, text, r, hover(AiHit::Select(sel)));
        self.select_rects[sel as usize] = Some(r);
        hits.push((r, AiHit::Select(sel)));
    }

    /// An OpenAI-compatible endpoint: a preset shows its key and model only
    /// (the URL is the preset's), a custom one its URL too. The model is a
    /// select of what the endpoint lists, or typed when it lists nothing.
    #[allow(clippy::too_many_arguments)]
    fn openai_fields(&mut self, cv: &mut Canvas, text: &mut Text, x: f32, w: f32, mut y: f32, s: &Snap, hover: &dyn Fn(AiHit) -> f32, hits: &mut Vec<(R, AiHit)>, marks: &mut Vec<(&'static str, f32, f32)>) -> f32 {
        let preset = presets::find(&s.cfg.openai_base_url);
        if preset.is_none() {
            marks.push(("settings.assistant.baseUrl", y, LABEL_H + LABEL_GAP + CONTROL_H));
            y = self.text_field(cv, text, (x, y, w), w, F::Base, tr("baseUrl"), "https://api.openai.com/v1", hits) + GAP - 6.0;
        }
        if preset.is_none_or(|p| p.kind == Kind::Remote) {
            marks.push(("settings.assistant.apiKey", y, LABEL_H + LABEL_GAP + CONTROL_H));
            y = self.text_field(cv, text, (x, y, w), w, F::Key, tr("apiKey"), "sk-…", hits);
            if let Some(p) = preset {
                let site = p.key_url.trim_start_matches("https://");
                y += hint(cv, text, x, y, w, &i18n::tf("lite.settings.ai.keyAt", &[("site", site)]), false, &mut self.lines);
            }
            y += GAP - 6.0;
        }
        marks.push(("settings.assistant.model", y, LABEL_H + LABEL_GAP + CONTROL_H));
        let list = s.models.as_ref().filter(|m| m.provider == "openai");
        let listed = list.is_some_and(|m| m.available && !m.models.is_empty());
        let current = s.cfg.openai_model.trim();
        let known = list.is_some_and(|m| m.models.iter().any(|x| x == current));
        if listed && !self.typed_model && (current.is_empty() || known) {
            let label = if current.is_empty() { "…".to_string() } else { current.to_string() };
            y = self.label(cv, text, x, y, w, tr("model"));
            self.select(cv, text, (x, y, w, CONTROL_H), Sel::OpenAiModel, &label, hover, hits);
            y += CONTROL_H;
        } else {
            let placeholder = preset.map(|p| p.model).filter(|m| !m.is_empty()).unwrap_or("gpt-4o-mini");
            y = self.text_field(cv, text, (x, y, w), w, F::Model, tr("model"), placeholder, hits);
        }
        // A service still waiting for its key is not "unreachable".
        let keyless = preset.is_some_and(|p| p.kind == Kind::Remote) && s.cfg.openai_api_key.trim().is_empty();
        let msg = match list {
            _ if keyless => tr("openaiModelHint").to_string(),
            None => tr("openaiModelHint").to_string(),
            Some(m) if m.available && !m.models.is_empty() => i18n::tp("settings.assistant.modelsFound", m.models.len() as i64, &[]),
            Some(m) if m.available => tr("endpointReachable").to_string(),
            Some(_) => tr("endpointUnreachable").to_string(),
        };
        y + hint(cv, text, x, y, w, &msg, false, &mut self.lines)
    }

    #[allow(clippy::too_many_arguments)]
    fn ollama_fields(&mut self, cv: &mut Canvas, text: &mut Text, x: f32, w: f32, mut y: f32, s: &Snap, hover: &dyn Fn(AiHit) -> f32, hits: &mut Vec<(R, AiHit)>) -> f32 {
        if let Some(st) = &s.ollama {
            y = self.ollama_card(cv, text, x, w, y, st, &s.job, hover, hits) + GAP;
        }
        let list = s.models.as_ref().filter(|m| m.provider == "ollama");
        y = self.label(cv, text, x, y, w, tr("aiModel"));
        let has = !s.cfg.ollama_model.is_empty();
        let sw = w - ICON_BTN - 6.0;
        let label = if has { s.cfg.ollama_model.clone() } else { "…".to_string() };
        self.select(cv, text, (x, y, sw, CONTROL_H), Sel::OllamaModel, &label, hover, hits);
        let (bx, cy) = (x + sw + 6.0 + ICON_BTN / 2.0, y + CONTROL_H / 2.0);
        if has {
            tool_button(cv, bx, cy, ICON_BTN, icons::trash, fg(), hover(AiHit::DeleteModel));
            hits.push(((bx - ICON_BTN / 2.0, cy - ICON_BTN / 2.0, ICON_BTN, ICON_BTN), AiHit::DeleteModel));
        }
        y += CONTROL_H;
        let msg = match list {
            None => String::new(),
            Some(l) if !l.available => {
                if s.ollama.as_ref().is_some_and(|o| o.local) {
                    String::new()
                } else {
                    tr("ollamaOffline").to_string()
                }
            }
            Some(l) if l.models.is_empty() => tr("noModels").to_string(),
            Some(_) => tr("modelsHint").to_string(),
        };
        y + hint(cv, text, x, y, w, &msg, false, &mut self.lines)
    }

    /// Ollama itself: the machine's, Lite's private copy, or none yet.
    #[allow(clippy::too_many_arguments)]
    fn ollama_card(&mut self, cv: &mut Canvas, text: &mut Text, x: f32, w: f32, y: f32, st: &ollama::Status, job: &Job, hover: &dyn Fn(AiHit) -> f32, hits: &mut Vec<(R, AiHit)>) -> f32 {
        let ts = |k: &str| i18n::tn("settings.remote.ts", k);
        let version = |v: &Option<String>| format!("Ollama {}", v.as_deref().unwrap_or(""));
        let mut lines: Vec<(String, bool)> = Vec::new();
        let mut buttons: Vec<(AiHit, &'static str, IconFn, ButtonKind)> = Vec::new();
        let mut bar = None;
        if st.answering {
            let line = if st.ours {
                i18n::tf("settings.remote.ts.privateCopy", &[("version", &version(&st.version))])
            } else {
                i18n::tf("settings.remote.ts.systemCopy", &[("version", &version(&st.version))])
            };
            lines.push((line.trim().to_string(), false));
            if st.ours {
                lines.push((ts("running").into(), false));
                buttons.push((AiHit::OllamaStop, ts("stop"), icons::stop, ButtonKind::Ghost));
            }
        } else if job.running() {
            let line = match job.phase {
                Phase::Download => i18n::tf("settings.remote.ts.downloading", &[("percent", &((job.fraction() * 100.0) as u32).to_string())]),
                Phase::Verify => i18n::tf("settings.assistant.local.phaseChecking", &[("file", &format!("Ollama {}", ollama::VERSION))]),
                _ => i18n::t("lite.settings.ai.unpacking").to_string(),
            };
            lines.push((line, false));
            bar = Some(job.fraction());
            buttons.push((AiHit::OllamaCancel, i18n::t("common.cancel"), icons::close, ButtonKind::Ghost));
        } else if let Some(u) = st.unfit {
            lines.push((unfit_line(u), false));
        } else if st.program.is_some() {
            let v = st.private_version.clone();
            let line = if v.is_some() {
                i18n::tf("settings.remote.ts.privateCopy", &[("version", &version(&v))])
            } else {
                i18n::tf("settings.remote.ts.systemCopy", &[("version", "Ollama")])
            };
            lines.push((line, false));
            lines.push((ts("stopped").into(), false));
            buttons.push((AiHit::OllamaStart, ts("start"), icons::play, ButtonKind::Secondary));
        } else if st.local {
            match st.no_download {
                Some(NoDownload::Glibc) => lines.push((i18n::t("lite.settings.ai.noGlibc").into(), false)),
                Some(NoDownload::Arch) => lines.push((i18n::t("lite.settings.ai.noArch").into(), false)),
                None => {
                    lines.push((ts("notInstalled").into(), false));
                    let gb = lite_ai::ollama::asset().map_or(0.0, |a| a.size as f64 / 1e9);
                    lines.push((i18n::tf("lite.settings.ai.downloadSize", &[("size", &format!("{gb:.1}"))]), false));
                    buttons.push((AiHit::OllamaInstall, ts("install"), icons::download, ButtonKind::Secondary));
                }
            }
        } else {
            lines.push((tr("ollamaOffline").into(), false));
        }
        if !st.answering && !job.running() {
            match (job.phase, job.failure) {
                (Phase::Failed, Some(Failure::Checksum)) => lines.push((ts("problem.checksum").into(), true)),
                (Phase::Failed, Some(Failure::Download)) => lines.push((ts("problem.download").into(), true)),
                (Phase::Failed, _) => lines.push((i18n::t("common.downloadFailed").into(), true)),
                (Phase::Cancelled, _) => lines.push((i18n::t("settings.assistant.local.resume").into(), false)),
                _ => {}
            }
        }
        let title = "Ollama";
        self.card(cv, text, (x, y, w), "ui/download", st.answering, title, &lines, bar, &buttons, None, hover, hits)
    }

    /// The local model the card is about: the one picked, in use, being downloaded, there, one
    /// that can be, or the first.
    fn local_shown(&self, s: &Snap) -> Local {
        let all = locals(s);
        let used = |m: &Local| match m {
            Local::Qwen => s.strata.as_ref().is_some_and(|st| strata_used(&s.cfg, st)),
            Local::Neutrino => neutrino_used(&s.cfg),
        };
        let there = |m: &Local| match m {
            Local::Qwen => s.strata.as_ref().is_some_and(strata::Status::ready),
            Local::Neutrino => s.neutrino.as_ref().is_some_and(neutrino::Status::ready),
        };
        let fits = |m: &Local| match m {
            Local::Qwen => s.strata.as_ref().is_some_and(|st| st.hardware.problems.is_empty()),
            Local::Neutrino => s.neutrino.as_ref().is_some_and(|st| st.hardware.problems.is_empty()),
        };
        let find = |f: &dyn Fn(&Local) -> bool| all.iter().copied().find(|m| f(m));
        self.local
            .filter(|m| all.contains(m))
            .or_else(|| find(&used))
            .or_else(|| find(&|m| jobs::of(&s.jobs, m.family()).is_some()))
            .or_else(|| find(&there))
            .or_else(|| find(&fits))
            .or(all.first().copied())
            .unwrap_or(Local::Qwen)
    }

    /// The local model's card (LiteAura's `localModel.js`), for Qwen4 or Neutrino.
    fn local_card(&mut self, cv: &mut Canvas, text: &mut Text, (x, y, w): R3, s: &Snap, hover: &dyn Fn(AiHit) -> f32, hits: &mut Vec<(R, AiHit)>) -> f32 {
        let l = |k: &str| i18n::tn("settings.assistant.local", k);
        let cfg = &s.cfg;
        let which = self.local_shown(s);
        let job = jobs::of(&s.jobs, which.family());
        let (hw, head, ready, server, used, offered, bytes, engine) = match (which, &s.strata, &s.neutrino) {
            (Local::Qwen, Some(st), _) => (&st.hardware, strata::head_line(&st.hardware), st.ready(), st.server, strata_used(cfg, st), st.portable, strata_install::DOWNLOAD, "Strata"),
            (Local::Neutrino, _, Some(st)) => (&st.hardware, st.head_line(), st.ready(), st.server, neutrino_used(cfg), neutrino::install::offered(), neutrino::install::DOWNLOAD, "Neutrino"),
            _ => return y,
        };
        let mut lines: Vec<(String, bool)> = vec![(head, false)];
        let mut buttons: Vec<(AiHit, &'static str, IconFn, ButtonKind)> = Vec::new();
        if !ready {
            if hw.problems.is_empty() {
                lines.extend(hw.warnings.iter().map(|w| (w.clone(), false)));
                if offered {
                    lines.push((i18n::tf("settings.assistant.local.about", &[("gb", &(bytes / 1_000_000_000).to_string())]), false));
                    if job.is_none() {
                        buttons.push((AiHit::LocalGet, l("install"), icons::download, ButtonKind::Secondary));
                    }
                } else {
                    lines.push((i18n::tf("lite.settings.download.noEngine", &[("name", engine)]), false));
                }
                // What runs on this computer today: Ollama.
                if !offered && cfg.is_openai() && presets::ollama_offered(self.tier, false) {
                    buttons.push((AiHit::UseOllama, i18n::t("lite.settings.ai.useOllama"), icons::check, ButtonKind::Secondary));
                }
            } else {
                lines.extend(hw.problems.iter().map(|p| (p.clone(), true)));
            }
        } else {
            let state = match server {
                "loaded" => l("loaded"),
                "unloaded" | "loading" | "asleep" => l("unloaded"),
                _ => l("stopped"),
            };
            lines.push((state.into(), false));
            if !used {
                buttons.push((AiHit::LocalUse, l("use"), icons::check, ButtonKind::Secondary));
            }
            if server == "stopped" {
                buttons.push((AiHit::LocalStart, l("start"), icons::power, ButtonKind::Ghost));
            } else {
                buttons.push((AiHit::LocalStop, l("stop"), icons::stop, ButtonKind::Ghost));
            }
        }
        if which == Local::Neutrino {
            // Its licence asks for the first; who downloads it accepts the rest.
            lines.push((format!("{}. {}", neutrino::CREDIT, i18n::t("lite.settings.ai.neutrinoLicense")), false));
            buttons.push((AiHit::LocalLicense, i18n::t("lite.settings.ai.license"), icons::chevron_right, ButtonKind::Ghost));
        }
        // Under the card's text: which model when there are two, the quantization when there
        // are several, and the idle time (one for every local model).
        let mut rows = Vec::new();
        if locals(s).len() > 1 {
            rows.push((i18n::t("settings.assistant.model"), Sel::LocalModel, which.name().to_string()));
        }
        if let Some(st) = s.strata.as_ref().filter(|st| ready && which == Local::Qwen && st.variants.len() > 1) {
            let quant = st.variants.iter().find(|v| v.name == self.strata_model(cfg, st)).map_or("", |v| v.quant.as_str());
            rows.push((i18n::t("lite.settings.ai.quality"), Sel::StrataModel, quant.to_string()));
        }
        if ready {
            rows.push((l("idle"), Sel::StrataIdle, idle_label(cfg.idle_minutes)));
        }
        let step = CONTROL_H + 8.0;
        let extra = if rows.is_empty() { 0.0 } else { rows.len() as f32 * step + PAD - 4.0 };
        let mut y = self.card(cv, text, (x, y, w), "ui/brain", ready && server != "stopped", l("title"), &lines, None, &buttons, Some(extra), hover, hits);
        let tx = x + CARD_LEAD;
        let lw = rows.iter().map(|r| text.width(r.0, TEXT, Weight::Regular)).fold(0.0, f32::max).min(w - CARD_LEAD - 12.0 - 110.0);
        let sx = tx + lw + 12.0;
        for (name, sel, value) in &rows {
            y += 8.0;
            text.draw_fit(cv, name, tx, y + CONTROL_H / 2.0 + TEXT * 0.36, TEXT, Weight::Regular, c("panel.label"), lw + 1.0);
            self.select(cv, text, (sx, y, 140.0f32.min(x + w - 8.0 - sx), CONTROL_H), *sel, value, hover, hits);
            y += CONTROL_H;
        }
        if !rows.is_empty() {
            y += PAD - 4.0;
        }
        match job.filter(|_| !ready) {
            Some(j) => download::row(cv, text, x, y + 8.0, w, j, AiHit::LocalJob, hover, hits),
            None => y,
        }
    }

    /// The one of Strata's models that is in use, or picked, or the first.
    fn strata_model<'a>(&self, cfg: &Config, st: &'a strata::Status) -> &'a str {
        let want = if strata_used(cfg, st) { cfg.openai_model.trim() } else { &self.strata };
        st.variants.iter().find(|v| v.name == want).or(st.variants.first()).map_or(strata::MODEL_NAME, |v| v.name.as_str())
    }

    /// A card: icon (a check when `done`), title, lines (error ones in the
    /// danger color), an optional progress bar and a row of buttons. It is a card of the
    /// page when `extra` says how much lower its ground reaches (controls under it), else
    /// one inside another. Returns where its text ends.
    #[allow(clippy::too_many_arguments)]
    fn card(&mut self, cv: &mut Canvas, text: &mut Text, r: (f32, f32, f32), lead: &str, done: bool, title: &str, lines: &[(String, bool)], bar: Option<f32>, buttons: &[(AiHit, &'static str, IconFn, ButtonKind)], extra: Option<f32>, hover: &dyn Fn(AiHit) -> f32, hits: &mut Vec<(R, AiHit)>) -> f32 {
        let (x, y, w) = r;
        let lead_w = if extra.is_some() { CARD_LEAD } else { 46.0 };
        let tx = x + lead_w;
        let tw = w - lead_w - PAD;
        let mut h = PAD + 20.0;
        let mut scratch = Vec::new();
        for (l, _) in lines {
            h += field::hint_height(&*text, l, tw, &mut scratch) - field::HINT_GAP + 2.0;
        }
        if bar.is_some() {
            h += 14.0;
        }
        let compact = self.compact;
        let label_of = |l: &'static str| if compact { "" } else { l };
        let widths: Vec<f32> = buttons.iter().map(|b| Button::new(label_of(b.1), b.3).icon(b.2).size(12.5).width(&*text)).collect();
        let mut rects = Vec::new();
        let bh = if buttons.is_empty() { 0.0 } else { lite_ui::data::flow(widths, tx, 0.0, tw, BTN_H, 6.0, &mut rects) + 8.0 };
        h += bh + PAD - 4.0;
        if cv.visible(x, y, w, h + 60.0) {
            match extra {
                Some(e) => parts::tile(cv, (x, y, w, h + e)),
                None => fill_rrect(cv, x, y, w, h, 12.0, c("panel.tile")),
            }
            let (name, color) = if done { ("ui/check", accent()) } else { (lead, fg()) };
            icon::draw(cv, name, tx - 22.0 - (lead_w - 46.0) / 3.0, y + PAD + 9.0, 20.0, color);
            text.draw_fit(cv, title, tx, y + PAD + 14.0, 14.0, Weight::Medium, c("panel.label"), tw);
        }
        let mut cy = y + PAD + 20.0;
        for (l, err) in lines {
            cy += hint(cv, text, tx, cy - field::HINT_GAP + 2.0, tw, l, *err, &mut self.lines) - field::HINT_GAP + 2.0;
        }
        if let Some(f) = bar {
            progress(cv, (tx, cy + 6.0, tw, 6.0), f, false);
            cy += 14.0;
        }
        if !buttons.is_empty() {
            let by = cy + 8.0;
            for (rr, b) in rects.iter().zip(buttons) {
                let rr = (rr.0, rr.1 + by, rr.2, rr.3);
                let off = self.acting && !matches!(b.0, AiHit::OllamaCancel);
                Button::new(label_of(b.1), b.3).icon(b.2).size(12.5).disabled(off).paint(cv, text, rr, if off { 0.0 } else { hover(b.0) });
                if !off {
                    hits.push((rr, b.0));
                }
            }
        }
        y + h
    }
}

/// The local models this computer can matter for, or has.
fn locals(s: &Snap) -> Vec<Local> {
    let mut v = Vec::new();
    if s.strata.as_ref().is_some_and(strata::Status::relevant) {
        v.push(Local::Qwen);
    }
    if s.neutrino.as_ref().is_some_and(neutrino::Status::relevant) {
        v.push(Local::Neutrino);
    }
    v
}

fn neutrino_used(cfg: &Config) -> bool {
    cfg.is_openai() && lite_ai::config::trim_base(&cfg.openai_base_url) == neutrino::base_url()
}

/// The chat answers through Strata.
fn strata_used(cfg: &Config, st: &strata::Status) -> bool {
    cfg.is_openai() && lite_ai::config::trim_base(&cfg.openai_base_url) == st.base_url
}

/// The provider select's value for the setup in use.
fn provider_value(cfg: &Config) -> String {
    match presets::choice_of(cfg) {
        "ollama" => "ollama".into(),
        "custom" => "custom".into(),
        id => format!("preset:{id}"),
    }
}

/// The provider's name when the select has no row for it.
fn provider_label(cfg: &Config) -> String {
    match presets::find(&cfg.openai_base_url).filter(|_| cfg.is_openai()) {
        Some(p) => p.name.to_string(),
        None if cfg.is_openai() => i18n::t("lite.settings.ai.customEndpoint").to_string(),
        None => tr("providerOllama").to_string(),
    }
}

fn think_label(level: &str) -> &'static str {
    match level {
        "off" => tr("thinkOff"),
        "low" => tr("thinkLow"),
        "high" => tr("thinkHigh"),
        _ => tr("thinkMedium"),
    }
}

fn idle_label(m: u32) -> String {
    if m == 0 {
        i18n::t("settings.assistant.local.idleNever").to_string()
    } else {
        i18n::tf("settings.assistant.local.idleMin", &[("n", &m.to_string())])
    }
}

fn unfit_line(u: Unfit) -> String {
    match u {
        Unfit::Slow => i18n::t("lite.settings.ai.unfitSlow").to_string(),
        Unfit::Ram { bytes } => i18n::tf("lite.settings.ai.unfitRam", &[("gb", &format!("{:.0}", bytes as f64 / (1u64 << 30) as f64))]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_label_has_a_message() {
        let en: serde_json::Value = serde_json::from_str(include_str!("../i18n/en.json")).unwrap();
        for k in [
            "enabled", "enabledHint", "name", "nameHint", "savedSetups", "saveSetup", "deleteSetup", "deleteSetupConfirm", "unsavedSetup", "noSavedSetups", "setupName",
            "setupSaveFailed", "setupApplyFailed", "contextWindow", "contextAuto", "contextAutoHint", "contextPages", "startCommand", "stopCommand", "startStopHint",
            "summaryModel", "summarySame", "summaryHint", "thinkOff", "thinkLow", "thinkMedium", "thinkHigh", "provider", "providerHint", "providerOllama",
            "providerOpenai", "aiModel", "modelsHint", "noModels", "ollamaOffline", "baseUrl", "apiKey", "model", "openaiModelHint", "endpointReachable",
            "endpointUnreachable", "modelsFound.one", "modelsFound.other", "local.title", "local.idle", "local.idleMin", "local.idleNever", "local.use",
            "local.start", "local.stop", "local.stopped", "local.unloaded", "local.loaded", "local.phaseChecking", "local.resume",
            "local.about", "local.install", "local.phaseConvert",
        ] {
            assert!(en.get(format!("settings.assistant.{k}")).is_some(), "{k}");
        }
        for k in [
            "lite.settings.ai.downloadSize", "lite.settings.ai.noGlibc", "lite.settings.ai.noArch", "lite.settings.ai.unfitSlow", "lite.settings.ai.unfitRam",
            "lite.settings.ai.quality", "lite.settings.ai.license", "lite.settings.ai.neutrinoLicense", "lite.settings.download.noEngine", "lite.settings.music.nonCommercial", "settings.music.hint", "settings.music.modelReady",
            "settings.music.quality.q4", "settings.music.quality.q8", "common.downloadStartFailed", "lite.settings.ai.unpacking", "settings.models.delete", "settings.models.deleteAsk", "settings.models.deleted",
            "settings.models.deleteFailed", "chat.thinking", "common.downloadFailed", "settings.section.assistant", "settings.section.assistant.desc",
            "lite.settings.images.who", "lite.settings.images.hint", "lite.settings.images.sent", "lite.settings.images.time", "lite.settings.images.change",
            "lite.images.local", "lite.images.server", "lite.images.need.engine", "lite.images.need.model", "lite.images.price", "lite.images.note.openai", "lite.images.note.google",
            web::TITLE, "lite.settings.search.hint", "lite.settings.search.away",
            "settings.section.images", "settings.images.model", "settings.images.model.qwenImage.hint", "settings.images.modelReady",
            "settings.images.quality.fast", "settings.images.quality.balanced", "settings.images.quality.high", "settings.images.quality.max",
            "lite.settings.music.title", "lite.settings.music.hint", "lite.settings.music.who", "lite.settings.music.none", "lite.settings.music.address", "lite.settings.music.keyOptional",
            "lite.settings.music.engine", "lite.settings.music.models", "lite.settings.music.size", "lite.settings.music.time", "lite.settings.music.small",
            "lite.settings.music.file", "lite.settings.music.test", "lite.settings.music.testing", "lite.settings.music.ok", "lite.settings.music.okCredit", "lite.settings.music.checked", "lite.settings.music.terms",
            "lite.settings.music.prices", "lite.settings.music.sent", "lite.music.local", "lite.music.server", "lite.music.custom", "lite.music.need.engine", "lite.music.need.models",
            "lite.music.need.address", "lite.music.need.key", "lite.music.need.file", "lite.music.fail.key", "lite.music.fail.credit", "lite.music.fail.busy", "lite.music.fail.refused",
            "lite.music.fail.unreachable", "lite.music.fail.other", "lite.music.price.song", "lite.music.price.minute", "lite.music.price.site",
            "lite.music.note.elevenlabs", "lite.music.note.google", "lite.music.note.stability", "lite.music.note.mureka", "lite.music.note.minimax",
            "settings.remote.ts.privateCopy", "settings.remote.ts.systemCopy", "settings.remote.ts.notInstalled", "settings.remote.ts.downloading",
        ] {
            assert!(en.get(k).is_some(), "{k}");
        }
    }

    #[test]
    fn songs_have_their_own_provider_and_start_with_none() {
        let mut p = Page { snap: Some(Snap::default()), ..Page::default() };
        for t in [Tier::Minimal, Tier::Gpu] {
            // Every way is offered on every machine: the user decides.
            p.tier = t;
            let (values, _, chosen) = p.options(Sel::MusicWho);
            assert_eq!((values.len(), chosen), (1 + lite_ai::music::KINDS.len(), Some(0)));
        }
        let cfg = &mut p.snap.as_mut().unwrap().cfg;
        music::Change::pick(Sel::MusicWho, "google".into()).apply(&mut cfg.music);
        assert_eq!(p.options(Sel::MusicWho).2, Some(4));
        assert_eq!(p.options(Sel::MusicSaved).0.len(), 1);
        assert_eq!(p.options(Sel::MusicModel), (vec!["lyria-4".into(), "lyria-3.5".into(), "lyria-3-clip-preview".into()], vec!["lyria-4".into(), "lyria-3.5".into(), "lyria-3-clip-preview".into()], Some(0)));
        // YuE2's sizes, as LiteAura calls them.
        i18n::load(crate::APP, include_str!("../i18n/en.json"));
        let cfg = &mut p.snap.as_mut().unwrap().cfg;
        music::Change::pick(Sel::MusicWho, "local".into()).apply(&mut cfg.music);
        let (values, labels, chosen) = p.options(Sel::MusicModel);
        assert_eq!((values, chosen), (vec!["Q4_K_M-imat".to_string(), "q8_0".into()], Some(0)));
        assert_eq!(labels, ["Compact (recommended) · 2.4 GB", "Studio · 3.9 GB"]);
        let cfg = &mut p.snap.as_mut().unwrap().cfg;
        music::Change::pick(Sel::MusicWho, String::new()).apply(&mut cfg.music);
        assert!(cfg.music.current().is_none() && cfg.music.profiles.len() == 2, "None keeps what was typed for later");
    }

    #[test]
    fn pictures_have_their_own_provider_and_start_with_none() {
        i18n::load(crate::APP, include_str!("../i18n/en.json"));
        let mut p = Page { snap: Some(Snap::default()), ..Page::default() };
        assert_eq!((p.options(Sel::ImageWho).0.len(), p.options(Sel::ImageWho).2), (1 + lite_ai::image::KINDS.len(), Some(0)));
        let cfg = &mut p.snap.as_mut().unwrap().cfg;
        images::Change::pick(Sel::ImageWho, "local".into()).apply(&mut cfg.images);
        assert_eq!(p.options(Sel::ImageModel).1, ["Z-Image Turbo", "Qwen-Image 2.1 Turbo"]);
        let (_, labels, chosen) = p.options(Sel::ImageQuality);
        assert_eq!((labels[0].as_str(), labels.len(), chosen), ("Fast (recommended) · 3.1 GB", 4, Some(0)));
        let cfg = &mut p.snap.as_mut().unwrap().cfg;
        images::Change::pick(Sel::ImageQuality, "high".into()).apply(&mut cfg.images);
        images::Change::pick(Sel::ImageWho, "flux".into()).apply(&mut cfg.images);
        images::Change::Texts { kind: lite_ai::image::Kind::Flux, url: String::new(), key: "k".into() }.apply(&mut cfg.images);
        images::Change::pick(Sel::ImageWho, "local".into()).apply(&mut cfg.images);
        assert_eq!(p.options(Sel::ImageQuality).2, Some(2), "each keeps its own");
    }

    #[test]
    fn stratas_quantizations_are_a_choice() {
        let v = |q: &str, n: &str| strata::Variant { name: n.into(), quant: q.into(), dir: "/m".into(), shard2: "/m".into(), profile: "/m".into() };
        let none = strata::Ctx { engines: Vec::new(), python: "/none".into(), data: "/none".into(), models: Vec::new(), sys_root: "/none".into(), shard2_size: 0, trunk_size: 0 };
        let st = strata::Status { variants: vec![v("Q4", strata::MODEL_NAME), v("Q3", "q3"), v("Q2", "q2")], ..strata::status(&none) };
        let mut p = Page { snap: Some(Snap { strata: Some(st), ..Snap::default() }), ..Page::default() };
        assert_eq!(p.options(Sel::StrataModel).1, ["Q4", "Q3", "Q2"]);
        assert_eq!(p.options(Sel::StrataModel).2, Some(0));
        p.strata = "q3".into();
        assert_eq!(p.options(Sel::StrataModel).2, Some(1));
        // In use, the setup says which.
        let cfg = &mut p.snap.as_mut().unwrap().cfg;
        profiles::save_endpoint_and_apply(cfg, strata::PROFILE_NAME, &strata::base_url(), "q2");
        assert_eq!(p.options(Sel::StrataModel).2, Some(2));
    }

    #[test]
    fn the_local_model_is_a_choice() {
        let hardware = strata::Hardware { ram: 32 << 30, ..Default::default() };
        let n = neutrino::Status { hardware, card: Some(("Radeon".into(), 8_573_157_376)), engine: false, model: false, server: "stopped" };
        let none = strata::Ctx { engines: Vec::new(), python: "/none".into(), data: "/none".into(), models: Vec::new(), sys_root: "/none".into(), shard2_size: 0, trunk_size: 0 };
        let mut q = strata::Status { package: true, ..strata::status(&none) };
        q.hardware.problems.clear();
        // A card Strata cannot use: Neutrino alone.
        let mut p = Page { snap: Some(Snap { strata: Some(strata::status(&none)), neutrino: Some(n), ..Snap::default() }), ..Page::default() };
        assert_eq!((p.options(Sel::LocalModel).1, p.options(Sel::LocalModel).2), (vec!["Neutrino 2".to_string()], Some(0)));
        p.snap.as_mut().unwrap().strata = Some(q);
        assert_eq!((p.options(Sel::LocalModel).1.len(), p.options(Sel::LocalModel).2), (2, Some(0)));
        // No room for the first: the other is shown.
        p.snap.as_mut().unwrap().strata.as_mut().unwrap().hardware.problems.push("full".into());
        assert_eq!(p.options(Sel::LocalModel).2, Some(1));
        p.snap.as_mut().unwrap().strata.as_mut().unwrap().hardware.problems.clear();
        // The one in use is shown, then the one picked.
        profiles::save_endpoint_and_apply(&mut p.snap.as_mut().unwrap().cfg, neutrino::PROFILE_NAME, &neutrino::base_url(), neutrino::MODEL_NAME);
        assert_eq!(p.options(Sel::LocalModel).2, Some(1));
        p.local = Some(Local::Qwen);
        assert_eq!(p.options(Sel::LocalModel).2, Some(0));
    }

    #[test]
    fn selects_offer_liteauras_choices() {
        let mut p = Page::default();
        let mut cfg = Config { provider: "openai".into(), openai_base_url: "https://api.deepseek.com/v1".into(), openai_model: "deepseek-chat".into(), ..Config::default() };
        let id = profiles::save_current(&mut cfg, "DeepSeek").unwrap();
        cfg.summary_profile = id.clone();
        cfg.summary_model = "deepseek-chat".into();
        let (list, suggested) = profiles::list(&cfg);
        let choices = vec![Choice { id: id.clone(), name: "DeepSeek".into(), provider: "openai".into(), host: "api.deepseek.com".into(), model: "deepseek-chat".into(), active: true, local: false, models: vec!["deepseek-chat".into(), "deepseek-reasoner".into()], reachable: true }];
        p.snap = Some(Snap { cfg, profiles: list, suggested, choices: Some(choices), ..Snap::default() });
        let (values, labels, chosen) = p.options(Sel::Saved);
        assert_eq!((values.len(), chosen), (2, Some(1)));
        assert_eq!(labels[1], "DeepSeek");
        let (values, labels, chosen) = p.options(Sel::Summary);
        assert_eq!(values.len(), 3);
        assert_eq!(chosen, Some(1));
        assert_eq!(labels[2], "DeepSeek · deepseek-reasoner");
        let (values, _, chosen) = p.options(Sel::Idle);
        assert_eq!((values.len(), chosen), (IDLE.len(), Some(2)));
        let (values, _, chosen) = p.options(Sel::Provider);
        assert_eq!(chosen.map(|i| values[i].as_str()), Some("preset:deepseek"));
        // The netbook: remote services only, Ollama not offered.
        p.tier = Tier::Minimal;
        let (values, _, _) = p.options(Sel::Provider);
        assert!(!values.contains(&"ollama".to_string()) && !values.contains(&"preset:lmstudio".to_string()));
        assert!(values.contains(&"preset:groq".to_string()) && values.last().map(String::as_str) == Some("custom"));
        p.tier = Tier::Gpu;
        assert!(p.options(Sel::Provider).0.contains(&"preset:lmstudio".to_string()));
    }
}
