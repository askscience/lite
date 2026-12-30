//! Settings › Voice: LiteAura's Settings › Voice for Lite's engines
//! ([`lite_voice`], `docs/voice.md`).
//!
//! The language, then speech recognition (the engine, the offline model of
//! the language with its download, the remote service and model, how long to
//! wait for speech) and speech output (the engine, Piper's voices of the
//! language with their download and the one in use, Qwen3-TTS's model with its
//! download and its voice, the service, model and voice, the speed, when the chat reads its replies aloud).
//!
//! The settings are `voice.json`, written here at each change and announced
//! to the daemon (`reload`). What the machine and the daemon have (the tier,
//! the engines chosen, the models on disk, the saved setups to pick from) is
//! the daemon's status: asked with `status lite-settings` when the page shows
//! and after each change, read from its file when `voice status` arrives on
//! the panel's socket. Downloads run in the daemon, their progress arrives
//! as `voice download <percent>`; Qwen3-TTS's in the process of
//! [`lite_ai::downloads`], which says `downloads`. The page asks nothing while it is hidden.

use lite_ai::downloads::jobs::{self, Ask, Job};
use lite_ai::qwen_tts;
use lite_core::theme::{accent, c, dim, fg};
use lite_ui::button::tool_button;
use lite_ui::canvas::fill_rrect;
use lite_ui::dialog::{Confirm, DialogEvent};
use lite_ui::feedback::{progress, Toast};
use lite_ui::field::{self, hint, FieldEvent, TextField, ToggleRow, CONTROL_H, LABEL_GAP, LABEL_H};
use lite_ui::icons;
use lite_ui::layout::{Tiles, PAD_X};
use lite_ui::menu::{Menu, Select};
use lite_ui::{i18n, icon, inside, keys, Canvas, Key, Text, Weight, R};
use lite_voice::client::{self, Reply};
use lite_voice::config::{Config, SPEAK_REPLIES, STT, TTS};
use lite_voice::lang;
use lite_voice::status::{ModelRow, Status, VoiceRow, WhisperRow};

use crate::cols::Cols;
use crate::download::{self, Ctl};

/// The panel's name on the bus: the daemon answers here.
const ME: &str = "lite-settings";

/// A text field of the page.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum F {
    SttModel,
    TtsModel,
    TtsVoice,
}

const FIELDS: [F; 3] = [F::SttModel, F::TtsModel, F::TtsVoice];

/// A select of the page.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Sel {
    Language,
    Stt,
    SttSetup,
    Silence,
    Tts,
    TtsSetup,
    Speed,
    Replies,
    QwenModel,
    QwenVoice,
}

const SELECTS: usize = 10;

/// A point of the page that does something.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum VHit {
    Field(F),
    Select(Sel),
    /// Download the model of the language's row `i`.
    Download(usize),
    /// Delete it.
    Remove(usize),
    /// Stop the download.
    Cancel,
    /// Download Piper's voice of row `i`.
    DownloadVoice(usize),
    /// Delete it.
    RemoveVoice(usize),
    /// Speak with it (a downloaded voice's row).
    UseVoice(usize),
    /// Faster Whisper's model of row `i`: download it, delete it, listen with it.
    WhisperGet(usize),
    WhisperDelete(usize),
    WhisperUse(usize),
    /// Qwen3-TTS: download the chosen model, delete it, its download.
    QwenGet,
    QwenDelete,
    Qwen(Ctl),
    /// The microphone waits for the assistant's name.
    Wake,
    /// A row of the open menu.
    Item(usize),
}

const GAP: f32 = 14.0;
const PAD: f32 = 14.0;
const TEXT: f32 = 13.5;
const ICON_BTN: f32 = 32.0;
const SPEEDS: [f32; 5] = [0.75, 1.0, 1.25, 1.5, 1.75];
const SILENCE: [u32; 5] = [5, 8, 12, 20, 30];

fn tr(key: &str) -> &'static str {
    i18n::tn("lite.settings.voice", key)
}

/// Qwen3-TTS as it is on this computer.
#[derive(Default)]
struct Qwen {
    /// What is missing before each model speaks can be had; `None`: nothing
    /// is missing, or there is no engine for this system.
    lacks: [Option<Lack>; 2],
    engine: bool,
    /// Each model: whole, and Lite's own to delete.
    ready: [bool; 2],
    own: [bool; 2],
    /// The model of the empty setting: the first one there is.
    first: usize,
    job: Option<Job>,
}

/// What a download would bring: bytes, and from where.
#[derive(Clone)]
struct Lack {
    bytes: u64,
    hosts: String,
}

impl Lack {
    fn of(j: &Job) -> Lack {
        let hosts = j.items.iter().map(|i| if i.want.url.starts_with(lite_ai::downloads::HUB) { download::HUB } else { i.want.url.split('/').nth(2).unwrap_or("") });
        let mut all: Vec<&str> = hosts.collect();
        all.dedup();
        Lack { bytes: j.total(), hosts: all.join(", ") }
    }
}

impl Qwen {
    fn read() -> Qwen {
        let c = qwen_tts::Ctx::here();
        let ready = [0, 1].map(|i| c.folder(&qwen_tts::MODELS[i]).is_some());
        Qwen {
            lacks: [0, 1].map(|i| c.job(&qwen_tts::MODELS[i]).map(|j| Lack::of(&j))),
            engine: c.engine().is_some(),
            ready,
            own: [0, 1].map(|i| c.downloaded(&qwen_tts::MODELS[i])),
            first: ready.iter().position(|r| *r).unwrap_or(0),
            job: jobs::of(&jobs::list(), qwen_tts::FAMILY).cloned(),
        }
    }

    /// The model the settings ask for.
    fn chosen(&self, id: &str) -> usize {
        qwen_tts::MODELS.iter().position(|m| m.id == id).unwrap_or(self.first)
    }
}

/// The page.
pub struct Page {
    pub cfg: Config,
    pub status: Option<Status>,
    /// The daemon is installed.
    installed: bool,
    /// A download: the model's name and how far.
    download: Option<(String, u8)>,
    qwen: Qwen,
    fields: Vec<TextField>,
    focus: Option<F>,
    field_rects: [Option<R>; 3],
    select_rects: [Option<R>; SELECTS],
    menu: Option<(Menu, Sel, Vec<String>)>,
    /// The cards of the page.
    pub tiles: Tiles,
    lines: Vec<(usize, usize)>,
    /// Deleting a model: the confirmation, the language and the size (for a
    /// Piper voice: `piper` and its key; for Qwen3-TTS: `qwen` and the model).
    pub dialog: Option<(Confirm, String, String)>,
    pub toast: Toast,
}

impl Default for Page {
    fn default() -> Self {
        let mut fields: Vec<TextField> = FIELDS.iter().map(|_| TextField::default()).collect();
        for f in &mut fields {
            f.max_len = 80;
        }
        Page {
            cfg: Config::load(),
            status: None,
            installed: false,
            download: None,
            qwen: Qwen::default(),
            fields,
            focus: None,
            field_rects: [None; 3],
            select_rects: [None; SELECTS],
            menu: None,
            tiles: Tiles::default(),
            lines: Vec::new(),
            dialog: None,
            toast: Toast::default(),
        }
    }
}

/// The line the main page shows beside the Voice row: the voice language.
pub fn summary_of(cfg: &Config) -> String {
    lang::endonym(&cfg.language()).to_string()
}

impl Page {
    /// The page comes on screen: the settings from the file, the status from the daemon.
    pub fn show(&mut self) {
        self.cfg = Config::load();
        self.sync_fields();
        self.installed = client::installed();
        if self.installed {
            client::status(ME);
            self.qwen = Qwen::read();
        }
    }

    /// A download moved, began or ended.
    pub fn downloads(&mut self) {
        let was = self.qwen.job.is_some();
        self.qwen = Qwen::read();
        if was && self.qwen.job.is_none() {
            // It is there: the daemon says who speaks now.
            client::status(ME);
        }
    }

    /// Asks the process that downloads, away from the page's thread; what goes
    /// wrong comes back as a message.
    fn ask(&self, a: Ask) {
        std::thread::spawn(move || {
            let msg = match download::ask(&a) {
                Ok(()) => jobs::CHANGED.to_string(),
                Err(message) => Reply::Error { code: "model".into(), message }.to_message(),
            };
            lite_core::bus::send(ME, &msg);
        });
    }

    /// The page went off screen.
    pub fn hidden(&mut self) {
        self.blur();
        self.menu = None;
    }

    /// A `voice ...` message from the daemon; true when the page changed.
    pub fn message(&mut self, msg: &str, visible: bool) -> bool {
        let Some(r) = Reply::parse(msg) else { return false };
        match r {
            Reply::Status => {
                self.status = lite_voice::status::read();
                true
            }
            Reply::Download(p) => {
                if let Some(d) = self.download.as_mut() {
                    d.1 = p;
                }
                visible
            }
            // A download ended (the daemon is idle again): what is on disk now.
            Reply::State(s) if s == "idle" && self.download.is_some() => {
                self.download = None;
                client::status(ME);
                true
            }
            Reply::Error { code, message } => {
                let was = self.download.take().is_some();
                if code != "cancelled" {
                    let msg = if was { i18n::t("common.downloadFailed").to_string() } else { message };
                    self.toast.show(msg, true);
                }
                client::status(ME);
                true
            }
            _ => false,
        }
    }

    /// Writes the settings and tells the daemon, then asks what it chose.
    fn save(&mut self) {
        self.cfg.tidy();
        if let Err(e) = self.cfg.save() {
            self.toast.show(e.to_string(), true);
            return;
        }
        client::reload();
        if self.installed {
            client::status(ME);
        }
    }

    fn sync_fields(&mut self) {
        let values = [self.cfg.remote_stt_model.clone(), self.cfg.remote_tts_model.clone(), self.cfg.remote_tts_voice.clone()];
        for (f, v) in FIELDS.iter().zip(values) {
            let i = *f as usize;
            if self.focus != Some(*f) && self.fields[i].text() != v {
                self.fields[i].set(&v);
            }
        }
    }

    // ---------- fields ----------

    fn blur(&mut self) {
        let Some(f) = self.focus.take() else { return };
        self.fields[f as usize].focused = false;
        let v = self.fields[f as usize].text().trim().to_string();
        let slot = match f {
            F::SttModel => &mut self.cfg.remote_stt_model,
            F::TtsModel => &mut self.cfg.remote_tts_model,
            F::TtsVoice => &mut self.cfg.remote_tts_voice,
        };
        if *slot != v {
            *slot = v;
            self.save();
            self.sync_fields();
        }
    }

    fn focus_field(&mut self, f: F) {
        if self.focus == Some(f) {
            return;
        }
        self.blur();
        self.focus = Some(f);
        self.fields[f as usize].focused = true;
    }

    /// A key; true when the page took it.
    pub fn key(&mut self, k: Key) -> bool {
        if self.dialog.is_some() {
            let ev = match k.code {
                keys::code::ESC => DialogEvent::Cancel,
                keys::code::ENTER => DialogEvent::Submit,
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
        if k.code == keys::code::ESC || k.code == keys::code::TAB {
            self.blur();
            return true;
        }
        match self.fields[f as usize].key(k) {
            FieldEvent::Submit => self.blur(),
            FieldEvent::Ignored => return false,
            _ => {}
        }
        true
    }

    // ---------- clicks ----------

    /// A press on `hit` at x; true when the page changed.
    pub fn click(&mut self, hit: VHit, text: &Text, x: f32, win: (f32, f32)) -> bool {
        if let VHit::Item(i) = hit {
            return self.pick(i);
        }
        self.menu = None;
        if let VHit::Field(f) = hit {
            self.focus_field(f);
            if let Some(r) = self.field_rects[f as usize] {
                self.fields[f as usize].click(text, r, x, TEXT);
            }
            return true;
        }
        self.blur();
        let code = self.cfg.language();
        let rows = self.model_rows();
        let voices = self.voice_rows();
        match hit {
            VHit::DownloadVoice(i) => {
                if let Some(v) = voices.get(i) {
                    client::download_voice(ME, &v.key);
                    self.download = Some((v.key.clone(), 0));
                    // The voice downloaded is the one wanted.
                    self.cfg.piper_voice = v.key.clone();
                    self.save();
                }
            }
            VHit::RemoveVoice(i) => {
                if let Some(v) = voices.get(i) {
                    let mut c = Confirm::new(i18n::tf("settings.models.deleteAsk", &[("model", &v.key)]), i18n::t("settings.models.delete"), i18n::t("common.cancel"), true);
                    c.layout(text, win.0, win.1);
                    self.dialog = Some((c, "piper".into(), v.key.clone()));
                }
            }
            VHit::UseVoice(i) => {
                if let Some(v) = voices.get(i) {
                    self.cfg.piper_voice = v.key.clone();
                    if self.cfg.tts != "auto" {
                        self.cfg.tts = "piper".into();
                    }
                    self.save();
                }
            }
            VHit::WhisperGet(i) => {
                if let Some(m) = self.whisper_rows().get(i) {
                    client::download_whisper(ME, &m.id);
                    self.download = Some((whisper_name(&m.id), 0));
                    // The model downloaded is the one wanted.
                    self.cfg.whisper_model = m.id.clone();
                    self.save();
                }
            }
            VHit::WhisperDelete(i) => {
                if let Some(m) = self.whisper_rows().get(i) {
                    let mut c = Confirm::new(i18n::tf("settings.models.deleteAsk", &[("model", &whisper_name(&m.id))]), i18n::t("settings.models.delete"), i18n::t("common.cancel"), true);
                    c.layout(text, win.0, win.1);
                    self.dialog = Some((c, "whisper".into(), m.id.clone()));
                }
            }
            VHit::WhisperUse(i) => {
                if let Some(m) = self.whisper_rows().get(i) {
                    self.cfg.whisper_model = m.id.clone();
                    self.save();
                }
            }
            VHit::Select(sel) => self.open_menu(sel, text, win),
            VHit::Download(i) => {
                if let Some(m) = rows.get(i) {
                    client::download(ME, &code, &m.size);
                    self.download = Some((m.name.clone(), 0));
                }
            }
            VHit::Remove(i) => {
                if let Some(m) = rows.get(i) {
                    let mut c = Confirm::new(i18n::tf("settings.models.deleteAsk", &[("model", &m.name)]), i18n::t("settings.models.delete"), i18n::t("common.cancel"), true);
                    c.layout(text, win.0, win.1);
                    self.dialog = Some((c, code, m.size.clone()));
                }
            }
            VHit::Cancel => client::stop(),
            VHit::QwenGet => {
                let m = &qwen_tts::MODELS[self.qwen.chosen(&self.cfg.qwen_model)];
                if let Some(j) = qwen_tts::Ctx::here().job(m) {
                    self.ask(Ask::Add(Box::new(j)));
                }
            }
            VHit::QwenDelete => {
                let m = &qwen_tts::MODELS[self.qwen.chosen(&self.cfg.qwen_model)];
                let name = format!("Qwen3-TTS {}", m.id.to_uppercase());
                let mut c = Confirm::new(i18n::tf("settings.models.deleteAsk", &[("model", &name)]), i18n::t("settings.models.delete"), i18n::t("common.cancel"), true);
                c.layout(text, win.0, win.1);
                self.dialog = Some((c, "qwen".into(), m.id.into()));
            }
            VHit::Qwen(ctl) => {
                if let Some(j) = &self.qwen.job {
                    self.ask(ctl.ask(j));
                }
            }
            VHit::Wake => {
                self.cfg.wake_word = !self.cfg.wake_word;
                self.save();
                lite_core::bus::send("lite-thread", "wake");
            }
            VHit::Field(_) | VHit::Item(_) => {}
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

    /// The models of the voice language this machine can use (and any on disk).
    fn model_rows(&self) -> Vec<ModelRow> {
        let code = self.cfg.language();
        let Some(st) = &self.status else { return Vec::new() };
        st.lang(&code).map(|l| l.models.iter().filter(|m| m.suits || m.downloaded).cloned().collect()).unwrap_or_default()
    }

    /// Piper's voices of the voice language this machine can run (and any on disk).
    fn voice_rows(&self) -> Vec<VoiceRow> {
        let code = self.cfg.language();
        let Some(st) = &self.status else { return Vec::new() };
        st.lang(&code).map(|l| l.voices.iter().filter(|v| v.suit != "no" || v.downloaded).cloned().collect()).unwrap_or_default()
    }

    /// Faster Whisper's models this machine can run (and any on disk), for a language it knows.
    fn whisper_rows(&self) -> Vec<WhisperRow> {
        let Some(st) = &self.status else { return Vec::new() };
        let knows = st.lang(&self.cfg.language()).is_some_and(|l| l.whisper);
        st.whisper.iter().filter(|m| m.downloaded || (knows && m.suit != "no")).cloned().collect()
    }

    /// Piper's voices are shown: asked for, or chosen automatically on this tier.
    fn shows_voices(&self, st: &Status) -> bool {
        st.piper && (self.cfg.tts == "piper" || (self.cfg.tts == "auto" && st.tier != "minimal"))
    }

    /// The saved setups to pick a service from: none, the chat's, the others.
    fn setups(&self) -> (Vec<String>, Vec<String>) {
        let mut values = vec![String::new()];
        let mut labels = vec![i18n::t("settings.assistant.thinkOff").to_string()];
        for s in self.status.iter().flat_map(|s| s.setups.iter()) {
            values.push(s.id.clone());
            labels.push(if s.id == lite_voice::config::CHAT_PROFILE { format!("{} ({})", s.name, i18n::t("settings.section.assistant")) } else { s.name.clone() });
        }
        (values, labels)
    }

    /// The options of a select, their labels and which one is chosen.
    fn options(&self, sel: Sel) -> (Vec<String>, Vec<String>, Option<usize>) {
        let cfg = &self.cfg;
        let (values, labels, current): (Vec<String>, Vec<String>, String) = match sel {
            Sel::Language => {
                let mut v = vec![String::new()];
                let mut l = vec![i18n::t("settings.voice.language.auto").to_string()];
                for x in lang::LANGS.iter() {
                    v.push(x.code.to_string());
                    l.push(lang::endonym(x.code).to_string());
                }
                (v, l, cfg.language.clone())
            }
            Sel::Stt => {
                // Faster Whisper only where it can run (or when already chosen).
                let whisper = self.status.as_ref().is_some_and(|s| !s.whisper.is_empty()) || cfg.stt == "whisper";
                let t: Vec<&str> = STT.iter().copied().filter(|t| *t != "whisper" || whisper).collect();
                (t.iter().map(|s| s.to_string()).collect(), t.iter().map(|s| engine_label(s).to_string()).collect(), cfg.stt.clone())
            }
            Sel::Tts => {
                // Piper only where it can run (or when already chosen).
                let piper = self.status.as_ref().is_some_and(|s| s.piper) || cfg.tts == "piper";
                let t: Vec<&str> = TTS.iter().copied().filter(|t| *t != "piper" || piper).collect();
                (t.iter().map(|s| s.to_string()).collect(), t.iter().map(|s| engine_label(s).to_string()).collect(), cfg.tts.clone())
            }
            Sel::SttSetup | Sel::TtsSetup => {
                let (v, l) = self.setups();
                (v, l, if sel == Sel::SttSetup { cfg.remote_stt_profile.clone() } else { cfg.remote_tts_profile.clone() })
            }
            Sel::Silence => (SILENCE.iter().map(|s| s.to_string()).collect(), SILENCE.iter().map(|s| seconds(*s)).collect(), cfg.silence_seconds.to_string()),
            Sel::Speed => (SPEEDS.iter().map(|s| s.to_string()).collect(), SPEEDS.iter().map(|s| speed(*s)).collect(), cfg.rate.to_string()),
            Sel::Replies => (SPEAK_REPLIES.iter().map(|s| s.to_string()).collect(), SPEAK_REPLIES.iter().map(|s| replies_label(s).to_string()).collect(), cfg.speak_replies.clone()),
            Sel::QwenModel => (
                qwen_tts::MODELS.iter().map(|m| m.id.to_string()).collect(),
                ["settings.voice.qwen.option.06b", "settings.voice.qwen.option.17b"].map(|k| i18n::t(k).to_string()).into(),
                qwen_tts::MODELS[self.qwen.chosen(&cfg.qwen_model)].id.to_string(),
            ),
            Sel::QwenVoice => (
                qwen_tts::SPEAKERS.map(String::from).into(),
                qwen_tts::SPEAKERS.map(speaker).into(),
                if cfg.qwen_voice.is_empty() { qwen_tts::SPEAKER.to_string() } else { cfg.qwen_voice.clone() },
            ),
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

    fn pick(&mut self, i: usize) -> bool {
        let Some((_, sel, values)) = self.menu.take() else { return false };
        if let Some(v) = values.get(i).cloned() {
            self.apply(sel, v);
        }
        true
    }

    /// A select's new value, saved.
    fn apply(&mut self, sel: Sel, v: String) {
        let cfg = &mut self.cfg;
        match sel {
            Sel::Language => cfg.language = v,
            Sel::Stt => cfg.stt = v,
            Sel::Tts => cfg.tts = v,
            Sel::SttSetup => cfg.remote_stt_profile = v,
            Sel::TtsSetup => cfg.remote_tts_profile = v,
            Sel::Silence => cfg.silence_seconds = v.parse().unwrap_or(8),
            Sel::Speed => cfg.rate = v.parse().unwrap_or(1.0),
            Sel::Replies => cfg.speak_replies = v,
            Sel::QwenModel => cfg.qwen_model = v,
            Sel::QwenVoice => cfg.qwen_voice = v,
        }
        self.save();
    }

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

    pub fn paint_menu(&self, cv: &mut Canvas, text: &mut Text, hover: &dyn Fn(VHit) -> f32) {
        if let Some((m, _, _)) = &self.menu {
            m.paint(cv, text, |i| hover(VHit::Item(i)));
        }
    }

    // ---------- the dialog ----------

    pub fn dialog_press(&mut self, x: f32, y: f32) {
        let ev = match &self.dialog {
            Some((c, _, _)) if inside(c.ok_r, x, y) => DialogEvent::Submit,
            Some((c, _, _)) if inside(c.cancel_r, x, y) || !inside(c.card, x, y) => DialogEvent::Cancel,
            _ => DialogEvent::None,
        };
        self.dialog_event(ev);
    }

    fn dialog_event(&mut self, ev: DialogEvent) {
        match ev {
            DialogEvent::Cancel => self.dialog = None,
            DialogEvent::Submit => {
                if let Some((_, code, size)) = self.dialog.take() {
                    if code == "piper" {
                        client::remove_voice(ME, &size);
                    } else if code == "whisper" {
                        client::remove_whisper(ME, &size);
                    } else if code == "qwen" {
                        match qwen_tts::Ctx::here().delete(qwen_tts::model(&size)) {
                            Ok(n) => self.toast.show(download::freed(n), false),
                            Err(e) => self.toast.show(e.to_string(), true),
                        }
                        // An engine that has it loaded ends.
                        client::reload();
                        client::status(ME);
                        self.qwen = Qwen::read();
                    } else {
                        client::remove(ME, &code, &size);
                    }
                }
            }
            _ => {}
        }
    }

    pub fn paint_dialog(&self, cv: &mut Canvas, text: &mut Text, w: f32, h: f32, hover: [f32; 2]) {
        if let Some((c, _, _)) = &self.dialog {
            c.paint(cv, text, (0.0, 0.0, w, h), hover);
        }
    }

    pub fn dialog_buttons(&self) -> Option<[R; 2]> {
        self.dialog.as_ref().map(|(c, _, _)| [c.cancel_r, c.ok_r])
    }

    // ---------- painting ----------

    /// Paints the page from `y` in a column `w` wide at `x`; returns where it
    /// ends. The buttons are icons only, at every width.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(&mut self, cv: &mut Canvas, text: &mut Text, cols: &mut Cols, hover: &dyn Fn(VHit) -> f32, hits: &mut Vec<(R, VHit)>) {
        let (ox, ow, mut y) = cols.at(0);
        self.field_rects = [None; 3];
        self.select_rects = [None; SELECTS];
        self.tiles.begin();
        if !self.installed {
            y += hint(cv, text, ox, y + 4.0, ow, tr("missing"), false, &mut self.lines) + 8.0;
            return cols.put(0, y);
        }
        let Some(st) = self.status.clone() else {
            text.draw(cv, i18n::t("settings.remote.reading"), ox, y + 18.0, 13.0, Weight::Regular, dim());
            return cols.put(0, y + 30.0);
        };
        // What is on the cards.
        let (x, w) = (ox + PAD_X, ow - 2.0 * PAD_X);
        let cfg = self.cfg.clone();
        let narrow = w.min(360.0);

        // The language.
        y = self.tiles.open(cv, text, ox, y, ow, "");
        y = label(cv, text, x, y, w, i18n::t("settings.voice.language"));
        let (_, labels, chosen) = self.options(Sel::Language);
        let l = chosen.and_then(|i| labels.get(i).cloned()).unwrap_or_default();
        self.select(cv, text, (x, y, narrow, CONTROL_H), Sel::Language, &l, hover, hits);
        y += CONTROL_H;
        y += hint(cv, text, x, y, w, &st.machine, false, &mut self.lines);
        if !st.offline_built {
            y += hint(cv, text, x, y, w, tr("noOffline"), true, &mut self.lines);
        }
        y = self.tiles.close(y);

        // Speech recognition.
        y = self.tiles.open(cv, text, ox, y, ow, i18n::t("settings.voice.sttHeading"));
        y = label(cv, text, x, y, w, i18n::t("settings.voice.sttEngine"));
        self.select(cv, text, (x, y, narrow, CONTROL_H), Sel::Stt, engine_label(&cfg.stt), hover, hits);
        y += CONTROL_H;
        let msg = if st.stt.is_empty() {
            if cfg.stt == "off" {
                String::new()
            } else {
                tr("noStt").to_string()
            }
        } else {
            i18n::tf("lite.settings.voice.inUse", &[("engines", &engines(&st.stt, &st, &cfg.remote_stt_profile))])
        };
        y += hint(cv, text, x, y, w, &msg, st.stt.is_empty() && cfg.stt != "off", &mut self.lines);
        if cfg.stt == "whisper" || (cfg.stt == "auto" && st.tier != "minimal") {
            y = self.whisper_card(cv, text, x, w, y + 6.0, &st, hover, hits);
        }
        if cfg.stt == "auto" || cfg.stt == "vosk" {
            y = self.models_card(cv, text, x, w, y + 6.0, &st, hover, hits);
        }
        if cfg.stt == "auto" || cfg.stt == "remote" {
            y += GAP - 4.0;
            y = label(cv, text, x, y, w, i18n::t("settings.remote.ts.service"));
            let (_, labels, chosen) = self.options(Sel::SttSetup);
            let l = chosen.and_then(|i| labels.get(i).cloned()).unwrap_or_default();
            self.select(cv, text, (x, y, narrow, CONTROL_H), Sel::SttSetup, &l, hover, hits);
            y += CONTROL_H;
            if !cfg.remote_stt_profile.is_empty() {
                y += GAP - 6.0;
                y = self.text_field(cv, text, (x, y, narrow), w, F::SttModel, i18n::t("settings.assistant.model"), "whisper-1", hits);
            }
        }
        if cfg.stt != "off" {
            y += GAP - 4.0;
            y = label(cv, text, x, y, w, i18n::t("settings.voice.stopListening"));
            self.select(cv, text, (x, y, narrow.min(220.0), CONTROL_H), Sel::Silence, &seconds(cfg.silence_seconds), hover, hits);
            y += CONTROL_H;
            y += hint(cv, text, x, y, w, i18n::t("settings.voice.stopListeningHint"), false, &mut self.lines);
            // Only the thread waits for its name.
            if crate::assistant::web::here() {
                y += GAP - 8.0;
                let mut row = ToggleRow::new(i18n::t("settings.voice.wakeWord"), "");
                let r = (x, y, w, row.layout(&*text, w));
                row.paint(cv, text, r, if cfg.wake_word { 1.0 } else { 0.0 }, hover(VHit::Wake));
                hits.push((r, VHit::Wake));
                y += r.3;
            }
        }
        y = self.tiles.close(y);

        // Speech output.
        cols.next(0, y);
        let (ox, ow, mut y) = cols.at(1);
        let (x, w) = (ox + PAD_X, ow - 2.0 * PAD_X);
        y = self.tiles.open(cv, text, ox, y, ow, i18n::t("settings.voice.ttsHeading"));
        y = label(cv, text, x, y, w, i18n::t("settings.voice.ttsEngine"));
        self.select(cv, text, (x, y, narrow, CONTROL_H), Sel::Tts, engine_label(&cfg.tts), hover, hits);
        y += CONTROL_H;
        if !st.tts.is_empty() {
            let msg = i18n::tf("lite.settings.voice.inUse", &[("engines", &engines(&st.tts, &st, &cfg.remote_tts_profile))]);
            y += hint(cv, text, x, y, w, &msg, false, &mut self.lines);
        }
        if self.shows_voices(&st) {
            y = self.voices_card(cv, text, x, w, y + 6.0, &st, hover, hits);
        }
        if cfg.tts == "qwen" {
            y = self.qwen_part(cv, text, x, w, y + GAP - 4.0, &st, hover, hits);
        }
        if cfg.tts == "auto" || cfg.tts == "remote" {
            y += GAP - 4.0;
            y = label(cv, text, x, y, w, i18n::t("settings.remote.ts.service"));
            let (_, labels, chosen) = self.options(Sel::TtsSetup);
            let l = chosen.and_then(|i| labels.get(i).cloned()).unwrap_or_default();
            self.select(cv, text, (x, y, narrow, CONTROL_H), Sel::TtsSetup, &l, hover, hits);
            y += CONTROL_H;
            if !cfg.remote_tts_profile.is_empty() {
                y += GAP - 6.0;
                y = self.text_field(cv, text, (x, y, narrow), w, F::TtsModel, i18n::t("settings.assistant.model"), "tts-1", hits);
                y += GAP - 6.0;
                y = self.text_field(cv, text, (x, y, narrow), w, F::TtsVoice, i18n::t("settings.voice.voice"), "alloy", hits);
            }
        }
        if cfg.tts != "off" {
            y += GAP - 4.0;
            // Qwen3-TTS has one speed.
            if cfg.tts != "qwen" {
                y = label(cv, text, x, y, w, i18n::t("settings.voice.speechSpeed"));
                self.select(cv, text, (x, y, narrow.min(220.0), CONTROL_H), Sel::Speed, &speed(cfg.rate), hover, hits);
                y += CONTROL_H + GAP - 4.0;
            }
            y = label(cv, text, x, y, w, tr("replies"));
            self.select(cv, text, (x, y, narrow, CONTROL_H), Sel::Replies, replies_label(&cfg.speak_replies), hover, hits);
            y += CONTROL_H;
        }
        y = self.tiles.close(y);
        cols.next(1, y);
    }

    /// Qwen3-TTS: the model with its download, what state it is in, who speaks.
    #[allow(clippy::too_many_arguments)]
    fn qwen_part(&mut self, cv: &mut Canvas, text: &mut Text, x: f32, w: f32, mut y: f32, st: &Status, hover: &dyn Fn(VHit) -> f32, hits: &mut Vec<(R, VHit)>) -> f32 {
        let i = self.qwen.chosen(&self.cfg.qwen_model);
        let (engine, ready, own, lacks) = (self.qwen.engine, self.qwen.ready[i], self.qwen.own[i], self.qwen.lacks[i].clone());
        let narrow = w.min(360.0);
        y = label(cv, text, x, y, w, i18n::t("settings.voice.qwenModel"));
        let (_, labels, chosen) = self.options(Sel::QwenModel);
        self.select(cv, text, (x, y, narrow, CONTROL_H), Sel::QwenModel, &labels[chosen.unwrap_or(0)], hover, hits);
        let button: Option<(VHit, lite_ui::icons::IconFn)> = if self.qwen.job.is_some() {
            None
        } else if lacks.is_some() {
            Some((VHit::QwenGet, icons::download))
        } else {
            own.then_some((VHit::QwenDelete, icons::trash))
        };
        if let Some((hit, glyph)) = button {
            let (bx, cy) = ((x + narrow + 6.0 + ICON_BTN / 2.0).min(x + w - ICON_BTN / 2.0), y + CONTROL_H / 2.0);
            tool_button(cv, bx, cy, ICON_BTN, glyph, fg(), hover(hit));
            hits.push(((bx - ICON_BTN / 2.0, cy - ICON_BTN / 2.0, ICON_BTN, ICON_BTN), hit));
        }
        y += CONTROL_H;
        if let Some(j) = &self.qwen.job {
            y = download::row(cv, text, x, y + 8.0, w, j, VHit::Qwen, hover, hits);
        }

        let name = i18n::t(["settings.voice.qwen.model.06b", "settings.voice.qwen.model.17b"][i]);
        let mut lines = Vec::new();
        if !engine && lacks.is_none() {
            lines.push(i18n::tf("lite.settings.download.noEngine", &[("name", "qwentts.cpp")]));
        }
        if qwen_tts::language(&self.cfg.language()).is_none() {
            lines.push(tr("qwenLanguage").to_string());
        }
        if let Some(l) = &lacks {
            // Its row says the rest while it comes.
            if self.qwen.job.is_none() && !ready {
                lines.push(i18n::tf("settings.voice.qwen.notDownloaded", &[("model", name)]));
            }
            lines.push(format!("{} · {}", download::size(l.bytes), download::from(&l.hosts)));
        } else if engine {
            lines.push(if st.qwen_loaded { format!("{} {}.", i18n::tf("settings.voice.qwen.ready", &[("model", name), ("note", "")]), i18n::t("settings.remote.ts.running")) } else { i18n::t("settings.assistant.local.stopped").to_string() });
        }
        if st.tier == "minimal" {
            // Said, not decided: it stays on offer.
            lines.push(i18n::t("lite.settings.download.heavy").to_string());
        }
        for l in &lines {
            y += hint(cv, text, x, y, w, l, false, &mut self.lines);
        }

        y += GAP - 4.0;
        y = label(cv, text, x, y, w, i18n::t("settings.voice.voice"));
        let (_, labels, chosen) = self.options(Sel::QwenVoice);
        self.select(cv, text, (x, y, narrow, CONTROL_H), Sel::QwenVoice, chosen.and_then(|i| labels.get(i)).map_or("", String::as_str), hover, hits);
        y + CONTROL_H
    }

    /// The offline models of the voice language: download, progress, delete.
    #[allow(clippy::too_many_arguments)]
    fn models_card(&mut self, cv: &mut Canvas, text: &mut Text, x: f32, w: f32, y: f32, st: &Status, hover: &dyn Fn(VHit) -> f32, hits: &mut Vec<(R, VHit)>) -> f32 {
        let code = self.cfg.language();
        let rows = self.model_rows();
        if st.lang(&code).is_some_and(|l| l.remote_only) || rows.is_empty() {
            let known = !self.whisper_rows().is_empty();
            if known && self.cfg.stt == "auto" && st.tier != "minimal" {
                // Its models are right above.
                return y - 6.0;
            }
            return y + hint(cv, text, x, y, w, tr(if known { "noVosk" } else { "remoteOnly" }), false, &mut self.lines);
        }
        let row_h = 46.0;
        let h = PAD + rows.len() as f32 * row_h + PAD - 8.0;
        if cv.visible(x, y, w, h) {
            fill_rrect(cv, x, y, w, h, 12.0, c("panel.tile"));
        }
        let tx = x + 46.0;
        let tw = w - 46.0 - PAD - ICON_BTN - 8.0;
        for (i, m) in rows.iter().enumerate() {
            let ry = y + PAD + i as f32 * row_h;
            let downloading = self.download.as_ref().filter(|d| d.0 == m.name).map(|d| d.1);
            let (lead, color) = if m.downloaded { ("ui/check", accent()) } else { ("ui/mic", dim()) };
            icon::draw(cv, lead, x + 24.0, ry + 12.0, 18.0, color);
            text.draw_fit(cv, &m.name, tx, ry + 13.0, 13.5, Weight::Medium, c("panel.label"), tw);
            match downloading {
                Some(p) => {
                    let line = i18n::tf("common.downloadingModel", &[("model", &m.name), ("percent", &p.to_string())]);
                    text.draw_fit(cv, &line, tx, ry + 31.0, 12.0, Weight::Regular, dim(), tw);
                    progress(cv, (tx, ry + 37.0, tw, 4.0), p as f32 / 100.0, false);
                }
                None => {
                    let line = format!("{} MB · RAM ~{} MB", m.mib, m.ram_mib);
                    text.draw_fit(cv, &line, tx, ry + 31.0, 12.0, Weight::Regular, dim(), tw);
                }
            }
            let (bx, cy) = (x + w - PAD - ICON_BTN / 2.0, ry + 16.0);
            let rr = (bx - ICON_BTN / 2.0, cy - ICON_BTN / 2.0, ICON_BTN, ICON_BTN);
            let busy = self.download.is_some();
            let (hit, glyph): (VHit, lite_ui::icons::IconFn) = if downloading.is_some() {
                (VHit::Cancel, icons::close)
            } else if m.downloaded {
                (VHit::Remove(i), icons::trash)
            } else {
                (VHit::Download(i), icons::download)
            };
            let off = busy && downloading.is_none();
            tool_button(cv, bx, cy, ICON_BTN, glyph, if off { dim() } else { fg() }, if off { 0.0 } else { hover(hit) });
            if !off {
                hits.push((rr, hit));
            }
        }
        y + h
    }

    /// Faster Whisper's models: the one in use, download, progress, delete.
    #[allow(clippy::too_many_arguments)]
    fn whisper_card(&mut self, cv: &mut Canvas, text: &mut Text, x: f32, w: f32, y: f32, st: &Status, hover: &dyn Fn(VHit) -> f32, hits: &mut Vec<(R, VHit)>) -> f32 {
        let rows = self.whisper_rows();
        if rows.is_empty() {
            return if self.cfg.stt == "whisper" { y + hint(cv, text, x, y, w, tr("remoteOnly"), false, &mut self.lines) } else { y - 6.0 };
        }
        let in_use = st.stt.first().and_then(|t| t.strip_prefix("whisper ")).unwrap_or("");
        let row_h = 46.0;
        let h = PAD + rows.len() as f32 * row_h + PAD - 8.0;
        if cv.visible(x, y, w, h) {
            fill_rrect(cv, x, y, w, h, 12.0, c("panel.tile"));
        }
        let tx = x + 46.0;
        let tw = w - 46.0 - PAD - ICON_BTN - 8.0;
        for (i, m) in rows.iter().enumerate() {
            let ry = y + PAD + i as f32 * row_h;
            let name = whisper_name(&m.id);
            let downloading = self.download.as_ref().filter(|d| d.0 == name).map(|d| d.1);
            let (lead, color) = if m.id == in_use { ("ui/check", accent()) } else { ("ui/mic", if m.downloaded { fg() } else { dim() }) };
            icon::draw(cv, lead, x + 24.0, ry + 12.0, 18.0, color);
            text.draw_fit(cv, &name, tx, ry + 13.0, 13.5, Weight::Medium, c("panel.label"), tw);
            let line = match downloading {
                Some(p) => {
                    progress(cv, (tx, ry + 37.0, tw, 4.0), p as f32 / 100.0, false);
                    i18n::tf("common.downloadingModel", &[("model", &name), ("percent", &p.to_string())])
                }
                None if m.suit == "slow" => format!("{} MB · RAM ~{} MB · {}", m.mib, m.ram_mib, tr("piperSlow")),
                None => format!("{} MB · RAM ~{} MB", m.mib, m.ram_mib),
            };
            text.draw_fit(cv, &line, tx, ry + 31.0, 12.0, Weight::Regular, dim(), tw);
            // A downloaded model's row chooses it.
            if m.downloaded && m.id != in_use && downloading.is_none() {
                hits.push(((x, ry - 4.0, w - PAD - ICON_BTN - 8.0, row_h - 4.0), VHit::WhisperUse(i)));
            }
            let (bx, cy) = (x + w - PAD - ICON_BTN / 2.0, ry + 16.0);
            let (hit, glyph): (VHit, lite_ui::icons::IconFn) = if downloading.is_some() {
                (VHit::Cancel, icons::close)
            } else if m.downloaded {
                (VHit::WhisperDelete(i), icons::trash)
            } else {
                (VHit::WhisperGet(i), icons::download)
            };
            let off = self.download.is_some() && downloading.is_none();
            tool_button(cv, bx, cy, ICON_BTN, glyph, if off { dim() } else { fg() }, if off { 0.0 } else { hover(hit) });
            if !off {
                hits.push(((bx - ICON_BTN / 2.0, cy - ICON_BTN / 2.0, ICON_BTN, ICON_BTN), hit));
            }
        }
        y + h
    }

    /// Piper's voices of the language: the one in use, download, progress, delete.
    #[allow(clippy::too_many_arguments)]
    fn voices_card(&mut self, cv: &mut Canvas, text: &mut Text, x: f32, w: f32, y: f32, st: &Status, hover: &dyn Fn(VHit) -> f32, hits: &mut Vec<(R, VHit)>) -> f32 {
        let rows = self.voice_rows();
        if rows.is_empty() {
            return y + hint(cv, text, x, y, w, tr("noPiper"), false, &mut self.lines);
        }
        let in_use = st.tts.first().and_then(|t| t.strip_prefix("piper ")).unwrap_or("");
        let row_h = 46.0;
        let h = PAD + rows.len() as f32 * row_h + PAD - 8.0;
        if cv.visible(x, y, w, h) {
            fill_rrect(cv, x, y, w, h, 12.0, c("panel.tile"));
        }
        let tx = x + 46.0;
        let tw = w - 46.0 - PAD - ICON_BTN - 8.0;
        let busy = self.download.is_some();
        for (i, v) in rows.iter().enumerate() {
            let ry = y + PAD + i as f32 * row_h;
            let downloading = self.download.as_ref().filter(|d| d.0 == v.key).map(|d| d.1);
            let (lead, color) = if v.key == in_use {
                ("ui/check", accent())
            } else if v.downloaded {
                ("ui/volume", fg())
            } else {
                ("ui/volume", dim())
            };
            icon::draw(cv, lead, x + 24.0, ry + 12.0, 18.0, color);
            let name = format!("{} · {}", capitalized(&v.speaker), v.region.replace('_', "-"));
            text.draw_fit(cv, &name, tx, ry + 13.0, 13.5, Weight::Medium, c("panel.label"), tw);
            match downloading {
                Some(p) => {
                    let line = i18n::tf("common.downloadingModel", &[("model", &v.key), ("percent", &p.to_string())]);
                    text.draw_fit(cv, &line, tx, ry + 31.0, 12.0, Weight::Regular, dim(), tw);
                    progress(cv, (tx, ry + 37.0, tw, 4.0), p as f32 / 100.0, false);
                }
                None => {
                    let mut line = format!("{} · {} MB · RAM ~{} MB", quality_label(&v.quality), v.mib, v.ram_mib);
                    if v.suit == "slow" {
                        line = format!("{line} · {}", tr("piperSlow"));
                    }
                    text.draw_fit(cv, &line, tx, ry + 31.0, 12.0, Weight::Regular, dim(), tw);
                }
            }
            // A downloaded voice's row chooses it.
            if v.downloaded && v.key != in_use && downloading.is_none() {
                hits.push(((x, ry - 4.0, w - PAD - ICON_BTN - 8.0, row_h - 4.0), VHit::UseVoice(i)));
            }
            let (bx, cy) = (x + w - PAD - ICON_BTN / 2.0, ry + 16.0);
            let rr = (bx - ICON_BTN / 2.0, cy - ICON_BTN / 2.0, ICON_BTN, ICON_BTN);
            let (hit, glyph): (VHit, lite_ui::icons::IconFn) = if downloading.is_some() {
                (VHit::Cancel, icons::close)
            } else if v.downloaded {
                (VHit::RemoveVoice(i), icons::trash)
            } else {
                (VHit::DownloadVoice(i), icons::download)
            };
            let off = busy && downloading.is_none();
            tool_button(cv, bx, cy, ICON_BTN, glyph, if off { dim() } else { fg() }, if off { 0.0 } else { hover(hit) });
            if !off {
                hits.push((rr, hit));
            }
        }
        y + h
    }

    /// A field `w` wide under its label (which has `room`), its top left at
    /// `(x, y)`; returns where it ends.
    #[allow(clippy::too_many_arguments)]
    fn text_field(&mut self, cv: &mut Canvas, text: &mut Text, (x, y, w): (f32, f32, f32), room: f32, f: F, label: &str, placeholder: &str, hits: &mut Vec<(R, VHit)>) -> f32 {
        let r = self.fields[f as usize].paint_labelled(cv, text, (x, y, w, CONTROL_H), label, room, TEXT, placeholder);
        self.field_rects[f as usize] = Some(r);
        hits.push((r, VHit::Field(f)));
        r.1 + r.3
    }

    /// A closed select in `r` showing `label`.
    #[allow(clippy::too_many_arguments)]
    fn select(&mut self, cv: &mut Canvas, text: &mut Text, r: R, sel: Sel, label: &str, hover: &dyn Fn(VHit) -> f32, hits: &mut Vec<(R, VHit)>) {
        let open = self.menu.as_ref().is_some_and(|(_, s, _)| *s == sel);
        Select::new(label).open(open).paint(cv, text, r, hover(VHit::Select(sel)));
        self.select_rects[sel as usize] = Some(r);
        hits.push((r, VHit::Select(sel)));
    }
}

fn label(cv: &mut Canvas, text: &mut Text, x: f32, y: f32, w: f32, label: &str) -> f32 {
    field::label(cv, text, x, y, w, label);
    y + LABEL_H + LABEL_GAP
}

/// A model of Faster Whisper as it is called: `Whisper Tiny`.
fn whisper_name(id: &str) -> String {
    format!("Whisper {}", capitalized(id))
}

/// An engine of the selects: automatic, off, or by its name.
fn engine_label(v: &str) -> &'static str {
    match v {
        "auto" => tr("auto"),
        "off" => i18n::t("settings.assistant.thinkOff"),
        "vosk" => "Vosk",
        "whisper" => "Faster Whisper",
        "espeak" => "eSpeak NG",
        "piper" => "Piper",
        "qwen" => i18n::t("settings.voice.ttsEngine.qwen"),
        _ => i18n::t("settings.assistant.providerOpenai"),
    }
}

/// The engines in use, in order: `Vosk (vosk-model-small-it-0.22) → DeepSeek`.
fn engines(plan: &[String], st: &Status, profile: &str) -> String {
    plan.iter()
        .map(|e| {
            if let Some(model) = e.strip_prefix("vosk ") {
                format!("Vosk ({model})")
            } else if let Some(model) = e.strip_prefix("whisper ") {
                format!("Faster Whisper ({})", capitalized(model))
            } else if e.starts_with("vosk") {
                "Vosk".to_string()
            } else if e == "espeak" {
                "eSpeak NG".to_string()
            } else if let Some(voice) = e.strip_prefix("piper ") {
                format!("Piper ({voice})")
            } else if let Some(model) = e.strip_prefix("qwen ") {
                format!("Qwen3-TTS ({})", model.to_uppercase())
            } else {
                st.setups.iter().find(|s| s.id == profile).map(|s| s.name.clone()).unwrap_or_else(|| i18n::t("settings.assistant.providerOpenai").to_string())
            }
        })
        .collect::<Vec<_>>()
        .join(" → ")
}

/// A Piper voice's quality, in words.
fn quality_label(q: &str) -> &'static str {
    match q {
        "x_low" => tr("quality.x_low"),
        "low" => tr("quality.low"),
        "high" => tr("quality.high"),
        _ => tr("quality.medium"),
    }
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// A speaker of Qwen3-TTS: `Uncle Fu`.
fn speaker(id: &str) -> String {
    let name = id.split('_').map(capitalized).collect::<Vec<_>>().join(" ");
    if id == qwen_tts::SPEAKER {
        name + i18n::t("settings.voice.defaultNote")
    } else {
        name
    }
}

fn replies_label(v: &str) -> &'static str {
    match v {
        "always" => tr("always"),
        "never" => tr("never"),
        _ => tr("replies.voice"),
    }
}

fn seconds(n: u32) -> String {
    i18n::tf("settings.voice.seconds", &[("count", &n.to_string())])
}

fn speed(r: f32) -> String {
    format!("{r}×")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_label_has_a_message() {
        let en: serde_json::Value = serde_json::from_str(include_str!("../i18n/en.json")).unwrap();
        for k in [
            "lite.settings.voice.auto", "lite.settings.voice.always", "lite.settings.voice.never", "lite.settings.voice.inUse", "lite.settings.voice.noStt",
            "lite.settings.voice.remoteOnly", "lite.settings.voice.replies", "lite.settings.voice.replies.voice", "lite.settings.voice.noOffline",
            "lite.settings.voice.noVosk", "lite.settings.voice.missing", "lite.settings.voice.piperSlow", "lite.settings.voice.noPiper", "lite.settings.voice.quality.x_low",
            "lite.settings.voice.quality.low", "lite.settings.voice.quality.medium", "lite.settings.voice.quality.high", "settings.section.voice", "settings.section.voice.desc", "settings.voice.language", "settings.voice.language.auto",
            "settings.voice.sttHeading", "settings.voice.ttsHeading", "settings.voice.sttEngine", "settings.voice.ttsEngine", "settings.voice.speechSpeed",
            "settings.voice.stopListening", "settings.voice.stopListeningHint", "settings.voice.seconds", "settings.voice.voice", "settings.remote.ts.service",
            "settings.assistant.model", "settings.assistant.providerOpenai", "settings.assistant.thinkOff", "common.downloadingModel", "common.downloadFailed",
            "settings.models.delete", "settings.models.deleteAsk", "settings.voice.ttsEngine.qwen", "settings.voice.qwenModel", "settings.voice.qwen.option.06b",
            "settings.voice.qwen.option.17b", "settings.voice.qwen.model.06b", "settings.voice.qwen.model.17b", "settings.voice.qwen.notDownloaded", "settings.voice.qwen.ready",
            "settings.voice.defaultNote", "lite.settings.voice.qwenLanguage", "lite.settings.download.noEngine", "lite.settings.download.heavy", "settings.assistant.local.stopped", "settings.remote.ts.running",
        ] {
            assert!(en.get(k).is_some(), "{k}");
        }
    }

    #[test]
    fn selects_write_the_settings() {
        let dir = std::env::temp_dir().join(format!("lite-settings-voice-{}", std::process::id()));
        std::env::set_var("LITE_VOICE_CONFIG", dir.join("voice.json"));
        // No daemon in a test: its messages go nowhere.
        std::env::set_var("XDG_RUNTIME_DIR", &dir);
        let mut p = Page::default();
        let (values, labels, chosen) = p.options(Sel::Language);
        assert_eq!((values.len(), chosen), (27, Some(0)));
        assert_eq!(labels[14], "Italiano");
        p.apply(Sel::Language, values[14].clone());
        assert_eq!(Config::load().language, "it");
        let (values, _, chosen) = p.options(Sel::Replies);
        assert_eq!((values, chosen), (SPEAK_REPLIES.iter().map(|s| s.to_string()).collect::<Vec<_>>(), Some(0)));
        let (_, _, chosen) = p.options(Sel::Speed);
        assert_eq!(chosen, Some(1));
        // So is Faster Whisper; its models are for the languages it knows.
        let whisper = |p: &Page| p.options(Sel::Stt).0.iter().any(|v| v == "whisper");
        assert!(!whisper(&p) && p.whisper_rows().is_empty());
        let row = |id: &str, suit: &str, downloaded| WhisperRow { id: id.into(), suit: suit.into(), downloaded, ..Default::default() };
        let lang = |code: &str, whisper| lite_voice::status::LangRow { code: code.into(), whisper, ..Default::default() };
        p.status = Some(Status { whisper: vec![row("tiny", "slow", false), row("small", "no", false)], languages: vec![lang("it", true), lang("ga", false)], ..Status::default() });
        assert!(whisper(&p));
        assert_eq!(p.whisper_rows().iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["tiny"]);
        p.cfg.language = "ga".into();
        assert!(p.whisper_rows().is_empty());
        p.cfg.language = "it".into();
        assert_eq!(engines(&["whisper tiny".into(), "vosk m".into()], &Status::default(), ""), "Faster Whisper (Tiny) → Vosk (m)");
        // Piper is offered only where the daemon says it can run.
        let (values, _, _) = p.options(Sel::Tts);
        assert!(!values.iter().any(|v| v == "piper"));
        p.status = Some(Status { piper: true, ..Status::default() });
        let (values, labels, _) = p.options(Sel::Tts);
        assert_eq!(labels[values.iter().position(|v| v == "piper").unwrap()], "Piper");
        // Qwen3-TTS is offered everywhere; what it lacks is said under it.
        i18n::load(crate::APP, include_str!("../i18n/en.json"));
        assert!(values.iter().any(|v| v == "qwen"));
        p.qwen = Qwen { ready: [false, true], first: 1, ..Qwen::default() };
        assert_eq!(p.options(Sel::QwenModel).2, Some(1), "the one that is there");
        p.apply(Sel::QwenModel, "0.6b".into());
        assert_eq!((p.options(Sel::QwenModel).2, Config::load().qwen_model.as_str()), (Some(0), "0.6b"));
        let (values, labels, chosen) = p.options(Sel::QwenVoice);
        assert_eq!((values.len(), chosen), (9, Some(1)));
        assert_eq!((labels[1].as_str(), labels[2].as_str()), ("Vivian (default)", "Uncle Fu"));
        p.apply(Sel::QwenVoice, "ryan".into());
        assert_eq!(p.options(Sel::QwenVoice).2, Some(3));
        let item = |url: String, size| jobs::Item { want: jobs::Want { url, size, ..Default::default() }, ..Default::default() };
        let hub = lite_ai::downloads::HUB;
        let l = Lack::of(&Job { items: vec![item("https://example.org/a.tar.gz".into(), 1), item(format!("{hub}/b"), 2), item(format!("{hub}/c"), 3)], ..Job::default() });
        assert_eq!((l.bytes, l.hosts.as_str()), (6, "example.org, huggingface.co, hf.co"));
        let said = engines(&["qwen 1.7b".into(), "espeak".into()], &Status::default(), "");
        assert_eq!(said, "Qwen3-TTS (1.7B) → eSpeak NG");
        let _ = std::fs::remove_dir_all(dir);
    }
}
