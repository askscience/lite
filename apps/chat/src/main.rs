//! lite-chat: the Lite assistant. It talks to any OpenAI-compatible service and
//! acts through the Lite apps' MCP servers (see agent/), for the lite session.
//!
//! It lives docked on the left edge (a layer surface that pushes windows aside)
//! or detached as a window, a rounded card either way, drawn on the CPU by the
//! lite-ui runtime. A turn runs on a worker thread; the UI only reads its events
//! (a channel and a wake pipe) and never waits on the network.
//!
//! `lite-chat` runs it hidden; `lite-chat toggle|show|hide|new|history|ask <text>`
//! drives the running one (and starts it when none runs).
//!
//! Voice goes through the voice daemon (lite-voice, [`voice`]): `listen`
//! asks it to listen once, the words heard become the question, and the
//! reply is read aloud after a spoken question (or always, or never:
//! `speak_replies` in `voice.json`). The dock's dots follow the levels the
//! daemon sends, relayed as `ai level`.

mod agent;
mod ai;
mod conf;
mod math;
mod md;
mod net;
mod store;
mod view;
mod voice;

use std::collections::{HashSet, VecDeque};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lite_core::theme::c;
use lite_ui::anim::{self, Anim, Ease, Fades};
use lite_ui::app::{self, Anchor, App, Cx, Id, KeyboardInteractivity, Layer, LayerSpec, Pointer, WindowSpec, BTN_LEFT, BTN_RIGHT};
use lite_ui::button::{self, Button, ButtonKind, IconButton};
use lite_ui::canvas::{clipped, fill_rect};
use lite_ui::chart::Tone;
use lite_ui::clipboard::Clipboard;
use lite_ui::dialog::{Confirm, DialogEvent, Form};
use lite_ui::feedback::{self, Empty, Toast};
use lite_ui::field::TextField;
use lite_ui::geom::inflate;
use lite_ui::keys::code;
use lite_ui::menu::Menu;
use lite_ui::overlay::Modal;
use lite_ui::panes::{self, Frame, PaneStack};
use lite_ui::scroll::Scroll;
use lite_ui::textarea::{TaEvent, TaStyle, TextArea};
use lite_ui::{chat, i18n, icons, inside, Canvas, Key, Text, Weight, R};
use serde_json::json;

use agent::{context, AskKind, AskReq, Ctl, Ev, Outbox, Reply, SharedPool, Step, TurnEnd, TurnInput};
use conf::Conf;
use net::Cancel;
use store::{Conversation, Entry, Kind, Row};
use view::{Hit, Md, Open, PaintCx, Thread, BPAD, GAP};

const APP: &str = "lite-chat";
const PANEL_W: u32 = 360;
/// A question asked aloud waits this long for its yes (LiteAura's `VOICE_ASK_TTL`).
const CONSENT_TTL: Duration = Duration::from_secs(120);
const FRAME: u32 = app::FRAME;
/// Width of the docked surface: the card and the room for its shadow.
const DOCK_W: u32 = PANEL_W + 2 * FRAME;
const WIN_SIZE: (u32, u32) = (460, 580);
const HEADER: f32 = 46.0;
const PAD: f32 = 12.0;
/// The composer grows up to this many lines.
const INPUT_LINES: u32 = 6;
const MODEL_LINE: f32 = 22.0;
const SEND: f32 = 36.0;
/// While an answer streams, it is laid out and painted at most this often.
const STREAM_FRAME: Duration = Duration::from_millis(50);
/// The spinner's pace (about 15 frames a second).
const SPIN_FRAME: Duration = Duration::from_millis(66);
const HIST_ROW: f32 = 58.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Place {
    Hidden,
    Docked,
    Window,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum HPane {
    List,
    View,
}

/// What to do once a running turn has ended (it was stopped for it).
#[derive(Clone, Debug)]
enum After {
    New,
    Open(String),
}

/// The turn that runs: what streams in, and the way to talk to its thread.
struct Live {
    step: Step,
    action: Option<String>,
    thinking: String,
    fold_open: bool,
    fold_lines: Vec<(usize, usize)>,
    text: String,
    /// The answer up to its last finished paragraph, laid out once, and the rest.
    stable_at: usize,
    stable: Md,
    tail: Md,
    /// The text changed since it was laid out.
    dirty: bool,
    laid_at: Instant,
    /// What the user wrote meanwhile, not yet read by the model.
    queued: Vec<String>,
    ctl: Sender<Ctl>,
    cancel: Cancel,
    stopping: bool,
    /// The card that waits for the user: its row and its id.
    ask: Option<(usize, u64)>,
    spin_at: Instant,
}

/// Where the live parts sit, from the thread's top.
#[derive(Default, Clone, Copy)]
struct LiveGeom {
    queued: f32,
    fold: f32,
    answer: f32,
    pending: f32,
    /// The current step shows in the thread's last line of steps.
    merged: bool,
    end: f32,
}

/// The history modal.
struct History {
    entries: Vec<Entry>,
    nav: PaneStack<HPane>,
    scroll: Scroll,
    /// A chat opened read-only.
    view: Option<(Conversation, Thread, Open)>,
    view_scroll: Scroll,
    confirm: Option<(usize, Confirm)>,
    modal: Modal,
}

struct Chat {
    id: Option<Id>,
    place: Place,
    /// The card's size.
    w: f32,
    h: f32,
    slide: Anim,
    margin: i32,
    hiding: bool,
    card_buf: Vec<u8>,
    text: Text,
    conf: Conf,
    conv: Conversation,
    thread: Thread,
    open: Open,
    live: Option<Live>,
    geom: LiveGeom,
    after: Option<After>,
    /// A summary that came while a turn ran: applied when it ends.
    summary: Option<(String, usize)>,
    scroll: Scroll,
    /// The view follows the newest message.
    follow: bool,
    composer: TextArea,
    composer_h: f32,
    ask_field: TextField,
    ask_focus: bool,
    has_keyboard: bool,
    /// The docked panel holds the keyboard (exclusive), until sway reports the
    /// focus moving to a window ([`Chat::take_keyboard`]).
    kb_held: bool,
    /// sway's events, from the first time the panel takes the keyboard on (kept,
    /// so the descriptors' order stays the same; read without parsing while the
    /// keyboard is not held).
    kb_watch: Option<lite_core::sway::Ipc>,
    dragging: bool,
    fx: Fades<Hit>,
    fx_running: bool,
    hits: Vec<(R, Hit)>,
    /// The hits of the frame before, for the parts a partial repaint skips.
    prev_hits: Vec<(R, Hit)>,
    pointer: (f32, f32),
    hover_row: Option<usize>,
    toast: Toast,
    /// The words of a new chat.
    empty: Empty,
    clip: Option<Clipboard>,
    form: Option<Form>,
    menu: Option<Menu>,
    menu_wanted: bool,
    models: Vec<String>,
    models_note: Option<String>,
    models_cancel: Option<Cancel>,
    history: Option<History>,
    link: ai::Link,
    failed: bool,
    /// The voice daemon's side: listening, speaking, the spoken question.
    voice: voice::Voice,
    /// A call that waits for a spoken yes: its conversation and when it was asked.
    parked: Option<(String, Instant, (String, serde_json::Value))>,
    /// Services that refused the optional fields (thinking, usage), by base and model.
    no_extras: HashSet<String>,
    used: usize,
    // The worker side.
    tx: Sender<Ev>,
    rx: Receiver<Ev>,
    wake_rd: OwnedFd,
    wake_wr: Arc<OwnedFd>,
    steer: Arc<Mutex<VecDeque<String>>>,
    pool: SharedPool,
    reap_at: Option<Instant>,
    last_spin: Instant,
}

fn t(key: &str) -> &str {
    i18n::t(key)
}

impl Chat {
    // ---------- geometry ----------

    fn margin_off(&self) -> f32 {
        if self.place == Place::Docked {
            FRAME as f32
        } else {
            0.0
        }
    }

    /// Repaints `r` of the card.
    fn damage(&self, cx: &mut Cx<Self>, r: R) {
        let Some(id) = self.id else { return };
        let m = self.margin_off();
        cx.mark_area(id, (r.0 + m, r.1 + m, r.2, r.3));
    }

    fn damage_all(&self, cx: &mut Cx<Self>) {
        if let Some(id) = self.id {
            cx.mark(id);
        }
    }

    fn content_w(&self) -> f32 {
        (self.w - 2.0 * PAD).max(100.0)
    }

    fn composer_rect(&self) -> R {
        let y = self.h - PAD - MODEL_LINE - 6.0 - self.composer_h;
        (PAD, y, self.w - 2.0 * PAD - SEND - 8.0, self.composer_h)
    }

    fn send_rect(&self) -> R {
        let c = self.composer_rect();
        (self.w - PAD - SEND, c.1 + c.3 - SEND, SEND, SEND)
    }

    fn model_rect(&self) -> R {
        (PAD - 4.0, self.h - PAD - MODEL_LINE, (self.w - 2.0 * PAD - 30.0).min(240.0), MODEL_LINE)
    }

    fn gauge_center(&self) -> (f32, f32) {
        (self.w - PAD - 9.0, self.h - PAD - MODEL_LINE / 2.0)
    }

    /// The conversation's viewport.
    fn area(&self) -> R {
        let bottom = self.composer_rect().1 - 8.0;
        (0.0, HEADER, self.w, (bottom - HEADER).max(0.0))
    }

    /// The screen y of the thread's top.
    fn top(&self) -> f32 {
        let a = self.area();
        let content = self.content_height();
        if content <= a.3 {
            a.1
        } else {
            a.1 - self.scroll.offset()
        }
    }

    fn content_height(&self) -> f32 {
        self.geom.end.max(self.thread.height)
    }

    /// Lays everything out for the card's size.
    fn layout(&mut self) {
        let w = self.content_w();
        let cw = (self.w - 2.0 * PAD - SEND - 8.0).max(60.0);
        self.composer.set_rect((PAD, 0.0, cw, 400.0), &self.text);
        let max_h = INPUT_LINES as f32 * self.composer.style.row_h() + 2.0 * self.composer.style.pad.1;
        self.composer_h = self.composer.height(1).min(max_h);
        let r = self.composer_rect();
        self.composer.set_rect(r, &self.text);
        self.thread.update(&self.text, &self.conv.rows, w, &self.open, 0);
        self.relayout_live(true);
        self.fit_scroll(true);
    }

    /// The composer grew or shrank: everything under the header moves.
    fn check_composer(&mut self, cx: &mut Cx<Self>) {
        let max_h = INPUT_LINES as f32 * self.composer.style.row_h() + 2.0 * self.composer.style.pad.1;
        let h = self.composer.height(1).min(max_h);
        if (h - self.composer_h).abs() > 0.5 {
            self.composer_h = h;
            let r = self.composer_rect();
            self.composer.set_rect(r, &self.text);
            self.fit_scroll(true);
            self.damage_all(cx);
        } else if let Some(r) = self.composer.take_damage() {
            self.damage(cx, r);
        }
    }

    /// The live parts' layout. `full`: the stable part too.
    fn relayout_live(&mut self, full: bool) {
        let w = self.content_w();
        let mut y = self.thread.height;
        let mut g = LiveGeom { queued: y, ..Default::default() };
        let Some(live) = self.live.as_mut() else {
            self.geom = LiveGeom { end: y, queued: y, fold: y, answer: y, pending: y, merged: false };
            return;
        };
        for q in &live.queued {
            let lines = view::wrap(&self.text, q, view::SIZE, w * 0.82 - 2.0 * BPAD);
            y += lines.len() as f32 * lite_ui::theme::line(view::LH) + 2.0 * BPAD + GAP;
        }
        g.fold = y;
        if !live.thinking.trim().is_empty() {
            y += chat::FOLD_H + 4.0;
            if live.fold_open {
                live.fold_lines = view::wrap(&self.text, &live.thinking, chat::FOLD_TEXT, w - 10.0);
                y += chat::fold_body_height(live.fold_lines.len());
            }
            y += GAP;
        }
        g.answer = y;
        // The answer: what is finished is laid out once, the rest every frame.
        let cut = stable_cut(&live.text);
        if full || cut != live.stable_at {
            live.stable_at = cut;
            live.stable = if cut > 0 { view::md_layout(&self.text, &live.text[..cut], w - 2.0 * BPAD) } else { Md::default() };
        }
        let tail = &live.text[live.stable_at..];
        live.tail = if tail.trim().is_empty() { Md::default() } else { view::md_layout(&self.text, tail, w - 2.0 * BPAD) };
        if !live.text.trim().is_empty() {
            y += live_answer_h(live) + GAP;
        }
        g.pending = y;
        let line = self.thread.last_line().filter(|_| live.text.trim().is_empty() && live.ask.is_none());
        if let Some(r) = line {
            // The line of steps works on: nothing is added, nothing moves.
            g.pending = r.1;
            g.merged = true;
        } else if live.ask.is_none() {
            y += chat::PENDING_H + GAP;
        }
        g.end = y;
        live.dirty = false;
        live.laid_at = Instant::now();
        self.geom = g;
    }

    /// Keeps the scroll inside the content; following the newest message, the
    /// view moves to it (in big steps while an answer streams, so a frame
    /// repaints only the growing part).
    fn fit_scroll(&mut self, jump: bool) -> bool {
        let a = self.area();
        let content = self.content_height();
        let streaming = self.live.is_some();
        // Room under the answer while it streams: the view moves less often.
        let runway = if streaming && content > a.3 { (a.3 * 0.4).round() } else { 0.0 };
        let old = self.scroll.offset();
        self.scroll.layout(content + runway, a.3);
        if self.follow {
            let max = (content - a.3).max(0.0);
            if jump || !streaming {
                self.scroll.jump(max + runway.min(GAP));
            } else if content - old > a.3 {
                self.scroll.jump(max + runway);
            }
        }
        (self.scroll.offset() - old).abs() > 0.5
    }

    // ---------- show, hide, detach ----------

    /// Shows the chat with the keyboard in it, as LiteAura's panel opens; an open
    /// chat is given the keyboard again.
    fn show(&mut self, cx: &mut Cx<Self>) {
        if self.hiding {
            self.hiding = false;
            self.slide.to(0.0, anim::SLOW, Ease::OutCubic);
        }
        match (self.place, self.id) {
            (Place::Docked, Some(_)) => return self.take_keyboard(cx),
            // sway focuses a new window by itself; one already open is asked to.
            (Place::Window, Some(_)) => {
                if !self.has_keyboard {
                    if let Some(mut s) = lite_core::sway::Ipc::connect() {
                        s.command(&format!("[app_id=\"^{APP}$\"] focus"));
                    }
                }
                return;
            }
            _ => {}
        }
        self.create(cx, if self.conf.detached { Place::Window } else { Place::Docked });
    }

    fn create(&mut self, cx: &mut Cx<Self>, place: Place) {
        if let Some(id) = self.id.take() {
            cx.destroy(id);
        }
        self.hiding = false;
        self.fx.reset();
        let id = match place {
            Place::Window => {
                let id = cx.open_window(WindowSpec { app_id: APP, title: t("lite.chat.title").to_string(), size: WIN_SIZE, min_size: (300, 360) });
                // Close and Full screen at the left of the header (lite-ui's chrome).
                cx.set_window_controls(id, Some(HEADER / 2.0));
                id
            }
            _ => {
                self.slide.set(1.0);
                self.slide.to(0.0, anim::SLOW, Ease::OutCubic);
                self.margin = -(DOCK_W as i32);
                cx.create(LayerSpec {
                    layer: Layer::Top,
                    namespace: APP,
                    anchor: Anchor::Top | Anchor::Bottom | Anchor::Left,
                    size: (DOCK_W, 0),
                    exclusive: DOCK_W as i32,
                    margin: (0, 0, 0, -(DOCK_W as i32)),
                    keyboard: KeyboardInteractivity::Exclusive,
                })
            }
        };
        self.id = Some(id);
        self.place = place;
        if place == Place::Docked {
            self.take_keyboard(cx);
        }
        self.update_link();
    }

    /// The docked panel takes the keyboard, as LiteAura's does when it opens.
    /// sway 1.10 and 1.11 keep no keyboard on an on-demand layer surface (see
    /// `Cx::set_keyboard`), so the panel is exclusive while it holds it, and lets
    /// it go when sway reports the focus moving (a click on a window, even the one
    /// that had it, a new window, another workspace). A click on the panel takes it again.
    fn take_keyboard(&mut self, cx: &mut Cx<Self>) {
        let Some(id) = self.id.filter(|_| self.place == Place::Docked) else { return };
        cx.set_keyboard(id, KeyboardInteractivity::Exclusive);
        if self.kb_watch.is_none() {
            self.kb_watch = lite_core::sway::Ipc::connect();
        }
        // Moves from before do not count.
        if let Some(w) = self.kb_watch.as_mut() {
            let _ = w.drain_focus();
        }
        self.kb_held = true;
    }

    fn let_keyboard_go(&mut self, cx: &mut Cx<Self>, mode: KeyboardInteractivity) {
        if let Some(id) = self.id.filter(|_| self.place == Place::Docked) {
            cx.set_keyboard(id, mode);
        }
        self.kb_held = false;
    }

    fn hide(&mut self, cx: &mut Cx<Self>) {
        if self.place == Place::Docked && self.id.is_some() && !self.hiding {
            // The keyboard goes back at once, not after the slide.
            self.let_keyboard_go(cx, KeyboardInteractivity::None);
            self.hiding = true;
            self.slide.to(1.0, anim::NORMAL, Ease::InCubic);
            self.update_link();
            return;
        }
        self.hide_now(cx);
    }

    fn hide_now(&mut self, cx: &mut Cx<Self>) {
        if let Some(id) = self.id.take() {
            cx.destroy(id);
        }
        self.place = Place::Hidden;
        self.hiding = false;
        self.has_keyboard = false;
        self.kb_held = false;
        self.menu = None;
        self.update_link();
    }

    fn toggle(&mut self, cx: &mut Cx<Self>) {
        if self.place == Place::Hidden || self.hiding {
            self.show(cx)
        } else {
            self.hide(cx)
        }
    }

    fn detach_toggle(&mut self, cx: &mut Cx<Self>) {
        let to = if self.place == Place::Docked { Place::Window } else { Place::Docked };
        self.conf.detached = to == Place::Window;
        self.conf.save();
        self.create(cx, to);
    }

    fn shown(&self) -> bool {
        self.place != Place::Hidden && !self.hiding
    }

    // ---------- the dock ----------

    fn update_link(&mut self) {
        let step = match &self.live {
            Some(l) => match &l.step {
                Step::Tool { .. } => l.action.clone().unwrap_or_default(),
                Step::Writing(_) => l.action.clone().unwrap_or_default(),
                _ => String::new(),
            },
            None => String::new(),
        };
        let st = ai::Status {
            open: self.shown(),
            busy: self.live.is_some(),
            failed: self.failed,
            step,
            asks: !self.shown() && self.live.as_ref().is_some_and(|l| l.ask.is_some()),
            think: self.think_ok().then_some(self.conf.think),
            name: self.conf.name.clone(),
            voice: self.voice.phase(),
        };
        self.link.update(&st);
    }

    fn extras_key(&self) -> String {
        format!("{} {}", self.conf.base(), self.conf.model.trim())
    }

    /// Whether the service takes the thinking fields.
    fn think_ok(&self) -> bool {
        self.conf.ready() && !self.no_extras.contains(&self.extras_key())
    }

    // ---------- turns ----------

    fn outbox(&self) -> Outbox {
        Outbox::new(self.tx.clone(), self.wake_wr.clone())
    }

    fn send(&mut self, cx: &mut Cx<Self>) {
        let text = self.composer.text().trim().to_string();
        if text.is_empty() {
            return;
        }
        if self.live.is_none() {
            self.conf.reload();
        }
        if !self.conf.ready() {
            self.open_settings(cx);
            return;
        }
        self.composer.set_text("", &self.text);
        self.check_composer(cx);
        self.ask_text(cx, text);
    }

    /// Sends `text`: a new turn, or a message for the running one.
    fn ask_text(&mut self, cx: &mut Cx<Self>, text: String) {
        // Settings › Assistant may have changed the service since.
        if self.live.is_none() && self.conf.reload() {
            self.update_link();
        }
        if !self.conf.ready() {
            self.open_settings(cx);
            return;
        }
        self.follow = true;
        if let Some(live) = self.live.as_mut() {
            // Steering: the model reads it before its next step.
            live.queued.push(text.clone());
            if let Ok(mut q) = self.steer.lock() {
                q.push_back(text);
            }
            self.relayout_live(false);
            self.fit_scroll(true);
            self.damage_all(cx);
            return;
        }
        self.conv.rows.push(Row::new(Kind::User, text.clone()));
        self.conv.save();
        self.remember_current();
        self.start_turn(text);
        let from = self.conv.rows.len() - 1;
        self.thread.update(&self.text, &self.conv.rows, self.content_w(), &self.open, from);
        self.relayout_live(true);
        self.fit_scroll(true);
        self.damage_all(cx);
        self.update_link();
    }

    fn start_turn(&mut self, text: String) {
        let (ctl_tx, ctl_rx) = mpsc::channel();
        let cancel = Cancel::new();
        let voice = self.voice.by_voice();
        // Only speech answers a question asked aloud, and only a plain yes runs
        // the call; any other spoken answer drops it.
        let consent = if voice { self.parked.take() } else { None }
            .filter(|(chat, at, _)| *chat == self.conv.id && at.elapsed() < CONSENT_TTL)
            .filter(|_| agent::prompt::spoken_answer(&text) == agent::prompt::SpokenAnswer::Yes)
            .map(|(_, _, call)| call);
        let inp = TurnInput {
            ep: self.conf.endpoint(),
            think: self.conf.think_mode(),
            extras: !self.no_extras.contains(&self.extras_key()),
            limit: self.conf.limit(),
            name: self.conf.name.clone(),
            lang: i18n::language().to_string(),
            log: self.conv.log.clone(),
            summary: self.conv.summary.clone(),
            apps: self.conv.apps.clone(),
            allow_all: self.conv.allow_all,
            text,
            context: context_block(),
            voice,
            consent,
            conversation: self.conv.id.clone(),
            catalog: None,
        };
        let (out, c2, steer, pool) = (self.outbox(), cancel.clone(), self.steer.clone(), self.pool.clone());
        if let Ok(mut q) = self.steer.lock() {
            q.clear();
        }
        std::thread::Builder::new()
            .name("lite-chat-turn".into())
            .spawn(move || agent::run(inp, out, ctl_rx, c2, steer, pool))
            .expect("thread");
        self.failed = false;
        self.live = Some(Live {
            step: Step::Thinking,
            action: None,
            thinking: String::new(),
            fold_open: false,
            fold_lines: Vec::new(),
            text: String::new(),
            stable_at: 0,
            stable: Md::default(),
            tail: Md::default(),
            dirty: false,
            laid_at: Instant::now(),
            queued: Vec::new(),
            ctl: ctl_tx,
            cancel,
            stopping: false,
            ask: None,
            spin_at: Instant::now(),
        });
    }

    fn stop(&mut self, cx: &mut Cx<Self>) {
        if let Some(l) = self.live.as_mut() {
            l.stopping = true;
            l.cancel.cancel();
            let _ = l.ctl.send(Ctl::Stop);
            self.damage_all(cx);
        }
    }

    fn finish(&mut self, cx: &mut Cx<Self>, end: TurnEnd) {
        let Some(live) = self.live.take() else { return };
        let first_new = self.conv.rows.len();
        // A card left waiting is over.
        if let Some((row, _)) = live.ask {
            self.set_outcome(row, t("lite.chat.approval.expired"), false);
        }
        // What the user wrote too late for this turn is the next question.
        let late: Vec<String> = self.steer.lock().map(|mut q| q.drain(..).collect()).unwrap_or_default();
        // A turn stopped before it wrote anything still says it stopped.
        if !end.reply.trim().is_empty() || (end.stopped && end.error.is_none()) {
            let mut r = Row::new(Kind::Assistant, end.reply.trim());
            r.thinking = end.thinking.trim().to_string();
            r.stopped = end.stopped;
            self.conv.rows.push(r);
        }
        if let Some(e) = &end.error {
            self.conv.rows.push(Row::new(Kind::Error, friendly_error(e)));
        } else if !end.stopped && end.reply.trim().is_empty() {
            self.conv.rows.push(Row::new(Kind::Error, t("lite.chat.empty_answer")));
        }
        self.failed = end.error.is_some();
        // A spoken question gets a spoken answer (voice.json's `speak_replies`).
        let spoken = self.voice.take_spoken();
        if end.error.is_none() && !end.stopped && !end.reply.trim().is_empty() && self.voice.speak_reply(spoken, end.asked_aloud, end.reply.trim()) {
            // Heard, not read: the panel stays as it was.
        } else if spoken && !self.shown() {
            self.show(cx);
        }
        if let Some(call) = end.parked {
            self.parked = Some((self.conv.id.clone(), Instant::now(), call));
        }
        self.conv.log = end.log;
        self.conv.apps = end.apps;
        self.conv.allow_all = end.allow_all;
        self.used = end.used;
        if let Some((notes, k)) = self.summary.take() {
            apply_summary(&mut self.conv, notes, k);
        }
        self.conv.save();
        self.remember_current();
        if std::env::var_os("LITE_CHAT_DEBUG").is_some() {
            let chars: usize = end.stats.iter().map(|s| s.chars).sum();
            eprintln!("lite-chat: turn: {} requests, {chars} chars sent, ~{} tokens in the last", end.stats.len(), end.used);
        }
        let from = first_new.min(live.ask.map(|a| a.0).unwrap_or(usize::MAX));
        self.thread.update(&self.text, &self.conv.rows, self.content_w(), &self.open, from);
        self.relayout_live(true);
        self.fit_scroll(true);
        self.damage_all(cx);
        if let Some(after) = self.after.take() {
            match after {
                After::New => self.new_chat(cx),
                After::Open(id) => self.open_chat(cx, &id),
            }
        } else if !late.is_empty() {
            for q in &late {
                self.conv.rows.push(Row::new(Kind::User, q.clone()));
            }
            self.conv.save();
            self.start_turn(late.join("\n\n"));
            self.thread.update(&self.text, &self.conv.rows, self.content_w(), &self.open, self.conv.rows.len() - late.len());
            self.relayout_live(true);
            self.fit_scroll(true);
        }
        self.update_link();
    }

    fn remember_current(&mut self) {
        if self.conf.current != self.conv.id {
            self.conf.current = self.conv.id.clone();
            self.conf.save();
        }
    }

    /// Marks card `row` answered.
    fn set_outcome(&mut self, row: usize, label: &str, ok: bool) {
        if let Some(r) = self.conv.rows.get_mut(row) {
            r.data["outcome"] = json!({"label": label, "ok": ok});
        }
    }

    fn event(&mut self, cx: &mut Cx<Self>, ev: Ev) {
        match ev {
            Ev::Step(s, action) => {
                if let Some(l) = self.live.as_mut() {
                    if l.step != s || l.action != action {
                        l.step = s;
                        l.action = action;
                        let r = self.pending_rect();
                        self.damage(cx, r);
                    }
                }
                self.update_link();
            }
            Ev::Thinking(s) => {
                if let Some(l) = self.live.as_mut() {
                    let was_empty = l.thinking.trim().is_empty();
                    l.thinking.push_str(&s);
                    if was_empty || l.fold_open {
                        l.dirty = true;
                    }
                }
            }
            Ev::Delta(s) => {
                if let Some(l) = self.live.as_mut() {
                    l.text.push_str(&s);
                    l.dirty = true;
                }
            }
            Ev::LiveReset => {
                if let Some(l) = self.live.as_mut() {
                    if !l.text.is_empty() {
                        l.text.clear();
                        self.relayout_live(true);
                        self.fit_scroll(false);
                        let a = self.area();
                        self.damage(cx, a);
                    }
                }
            }
            Ev::Tool(rec) => {
                // Bookkeeping tools are not shown.
                let action = rec["action"].as_str().unwrap_or("");
                if agent::tools::BUILTINS.contains(&action) {
                    return;
                }
                let from = self.conv.rows.len();
                self.conv.rows.push(Row::with_data(Kind::Tool, rec));
                self.rows_changed(cx, from);
            }
            Ev::Ask(req) => self.show_ask(cx, req),
            Ev::Steered(n) => {
                if let Some(l) = self.live.as_mut() {
                    let n = n.min(l.queued.len());
                    let taken: Vec<String> = l.queued.drain(..n).collect();
                    let from = self.conv.rows.len();
                    for q in taken {
                        self.conv.rows.push(Row::new(Kind::User, q));
                    }
                    self.rows_changed(cx, from);
                }
            }
            Ev::ThinkUnsupported => {
                self.no_extras.insert(self.extras_key());
                self.damage(cx, (0.0, 0.0, self.w, HEADER));
                self.update_link();
            }
            Ev::Done(end) => self.finish(cx, *end),
            Ev::Title(id, title) => {
                if self.conv.id == id {
                    self.conv.title = title;
                    self.conv.save();
                    self.damage(cx, (0.0, 0.0, self.w, HEADER));
                } else if let Some(mut c) = store::load(&id) {
                    c.title = title;
                    c.save();
                }
            }
            Ev::Summary(id, notes, k) => {
                if self.conv.id == id {
                    if self.live.is_some() {
                        self.summary = Some((notes, k));
                    } else {
                        apply_summary(&mut self.conv, notes, k);
                        self.conv.save();
                    }
                } else if let Some(mut c) = store::load(&id) {
                    apply_summary(&mut c, notes, k);
                    c.save();
                }
            }
            Ev::Models(r) => {
                self.models_cancel = None;
                match r {
                    Ok(list) => {
                        self.models_note = list.is_empty().then(|| t("lite.chat.no_models").to_string());
                        self.models = list;
                    }
                    Err(e) => {
                        self.models_note = Some(e);
                    }
                }
                if std::mem::take(&mut self.menu_wanted) && self.shown() {
                    self.open_model_menu(cx);
                }
            }
            Ev::Reap(at) => self.reap_at = at,
        }
    }

    /// Rows from `from` on are new or changed.
    fn rows_changed(&mut self, cx: &mut Cx<Self>, from: usize) {
        self.thread.update(&self.text, &self.conv.rows, self.content_w(), &self.open, from);
        self.relayout_live(true);
        self.fit_scroll(true);
        let a = self.area();
        self.damage(cx, a);
    }

    fn show_ask(&mut self, cx: &mut Cx<Self>, req: AskReq) {
        let kind = match req.kind {
            AskKind::Approval => "approval",
            AskKind::Question => "question",
            AskKind::Plan => "plan",
            AskKind::Choice => "choice",
        };
        let data = json!({
            "kind": kind,
            "id": req.id,
            "title": req.title,
            "text": req.text,
            "code": req.code,
            "app": req.app,
            "steps": req.steps,
            "options": req.options.iter().map(|o| json!({"label": o.label, "hint": o.hint, "available": o.available})).collect::<Vec<_>>(),
            "allow_text": req.allow_text,
            "secret": req.secret,
            "foreign": req.foreign,
        });
        let row = self.conv.rows.len();
        self.conv.rows.push(Row::with_data(if req.kind == AskKind::Approval { Kind::Approval } else { Kind::Ask }, data));
        self.ask_field = TextField::default();
        self.ask_field.secret = req.secret;
        self.ask_focus = false;
        if let Some(l) = self.live.as_mut() {
            l.ask = Some((row, req.id));
        }
        self.follow = true;
        self.rows_changed(cx, row);
        // Closed: the dock's button breathes; the panel does not open by itself.
        self.update_link();
    }

    /// The user answered card `row` with button or option `i`.
    fn answer(&mut self, cx: &mut Cx<Self>, row: usize, option: bool, i: usize) {
        let Some(live) = self.live.as_ref() else { return };
        let Some((arow, id)) = live.ask.filter(|a| a.0 == row) else { return };
        let look = view::ask_look(&self.conv.rows[arow].data);
        let field = self.ask_field.text().to_string();
        let opt_label = |i: usize| look.options.get(i).map(|o| o.0.clone()).unwrap_or_default();
        let (reply, label, ok): (Reply, String, bool) = match (look.kind.as_str(), option, i) {
            ("approval", false, 0) => (Reply::Deny, t("lite.chat.approval.denied").into(), false),
            ("approval", false, 1) if look.foreign => (Reply::AllowTool, t("lite.chat.approval.allowed_tool").into(), true),
            ("approval", false, 1) => (Reply::AllowChat, t("lite.chat.approval.allowed_chat").into(), true),
            ("approval", false, _) => (Reply::Allow, t("lite.chat.approval.allowed").into(), true),
            ("plan", false, 0) => (Reply::Cancel, t("lite.chat.plan.cancelled").into(), false),
            ("plan", false, 1) => (Reply::Changes(field), t("lite.chat.plan.changes_asked").into(), true),
            ("plan", false, _) => (Reply::Approve, t("lite.chat.plan.approved").into(), true),
            (_, true, i) => (Reply::Option(i), opt_label(i), true),
            (_, false, _) => {
                if field.trim().is_empty() {
                    return;
                }
                let shown = if look.secret { t("lite.chat.ask.answered").to_string() } else { field.trim().to_string() };
                (Reply::Text(field), shown, true)
            }
        };
        let _ = live.ctl.send(Ctl::Reply(id, reply));
        if let Some(l) = self.live.as_mut() {
            l.ask = None;
        }
        self.set_outcome(arow, &label, ok);
        self.ask_field = TextField::default();
        self.ask_focus = false;
        self.rows_changed(cx, arow);
        self.update_link();
    }

    // ---------- chats ----------

    fn new_chat(&mut self, cx: &mut Cx<Self>) {
        if self.live.is_some() {
            self.after = Some(After::New);
            return self.stop(cx);
        }
        self.conv = Conversation::default();
        self.used = 0;
        self.open.clear();
        self.follow = true;
        self.scroll.reset();
        self.remember_current();
        self.layout();
        self.damage_all(cx);
    }

    fn open_chat(&mut self, cx: &mut Cx<Self>, id: &str) {
        if self.live.is_some() {
            self.after = Some(After::Open(id.to_string()));
            return self.stop(cx);
        }
        let Some(c) = store::load(id) else { return };
        self.used = context::estimate_messages(&c.log);
        self.conv = c;
        self.open.clear();
        self.follow = true;
        self.remember_current();
        self.layout();
        self.damage_all(cx);
    }

    // ---------- settings, models ----------

    /// The service and model are Settings › Assistant's: it opens there. The
    /// chat's own small form stays for a system without lite-settings.
    fn open_settings(&mut self, cx: &mut Cx<Self>) {
        self.menu = None;
        if lite_core::bus::send(lite_core::bus::SETTINGS, "assistant") || spawn_settings() {
            self.damage_all(cx);
            return;
        }
        let key_hint = if self.conf.api_key.is_empty() { "" } else { t("lite.chat.key_keep") };
        let mut f = Form::new(t("lite.chat.settings"), t("lite.chat.save"), t("lite.chat.cancel"))
            .text(t("lite.chat.base"), &self.conf.base_url, "")
            .password(t("lite.chat.key"), key_hint)
            .text(t("lite.chat.model"), &self.conf.model, "")
            .text(t("lite.chat.name"), &self.conf.name, "");
        f.set_focus(Some(if self.conf.base_url.is_empty() { 0 } else if self.conf.api_key.is_empty() { 1 } else { 2 }));
        f.layout(&self.text, self.w, self.h);
        self.form = Some(f);
        self.fx.reset();
        self.damage_all(cx);
    }

    fn close_form(&mut self, cx: &mut Cx<Self>, save: bool) {
        let Some(f) = self.form.take() else { return };
        if save {
            let old = self.conf.clone();
            let key = Some(f.value(1).trim()).filter(|k| !k.is_empty());
            self.conf.set_service(f.value(0), key, f.value(2), f.value(3));
            if self.conf != old {
                if old.base() != self.conf.base() || old.api_key != self.conf.api_key {
                    self.models.clear();
                    self.fetch_models();
                }
            }
            self.update_link();
        }
        self.fx.reset();
        self.damage_all(cx);
    }

    fn fetch_models(&mut self) {
        if let Some(c) = self.models_cancel.take() {
            c.cancel();
        }
        if self.conf.base().is_empty() {
            return;
        }
        let cancel = Cancel::new();
        let (ep, out, c2) = (self.conf.endpoint(), self.outbox(), cancel.clone());
        std::thread::spawn(move || out.send(Ev::Models(net::models(&ep, &c2))));
        self.models_cancel = Some(cancel);
        self.models_note = Some(t("lite.chat.loading").to_string());
    }

    fn open_model_menu(&mut self, cx: &mut Cx<Self>) {
        if self.models.is_empty() {
            self.menu_wanted = true;
            if self.models_cancel.is_none() {
                self.fetch_models();
            }
            if let Some(n) = self.models_note.clone() {
                self.toast.show(n, false);
                let r = self.toast.place(&self.text, self.w, self.h);
                self.damage(cx, inflate(r, 14.0));
            }
            return;
        }
        // "Loading…" is over.
        self.toast.hide();
        let cur = self.models.iter().position(|m| m == self.conf.model.trim());
        let m = Menu::open(&self.text, &self.models, cur, self.model_rect(), (self.w, self.h));
        self.menu = Some(m);
        self.fx.reset();
        self.damage_all(cx);
    }

    // ---------- history ----------

    fn open_history(&mut self, cx: &mut Cx<Self>) {
        self.menu = None;
        self.form = None;
        let entries = store::list();
        let mut h = History {
            entries,
            nav: PaneStack::new(&[HPane::List, HPane::View]).max_width(f32::MAX),
            scroll: Scroll::default(),
            view: None,
            view_scroll: Scroll::default(),
            confirm: None,
            modal: Modal::place((self.w, self.h), false, 0.0),
        };
        h.nav.resize(self.w);
        self.history = Some(h);
        self.layout_history();
        self.fx.reset();
        self.damage_all(cx);
    }

    fn layout_history(&mut self) {
        let (w, h) = (self.w, self.h);
        let Some(hist) = self.history.as_mut() else { return };
        let list_h = 40.0 + hist.entries.len().max(1) as f32 * HIST_ROW;
        let view_h = hist.view.as_ref().map(|(_, t, _)| t.height + 48.0 + 36.0).unwrap_or(0.0);
        hist.modal = Modal::place((w, h), false, list_h.max(view_h).max(h));
        let body = hist.modal.body;
        if let Some((c, th, open)) = hist.view.as_mut() {
            th.update(&self.text, &c.rows, body.2, open, 0);
            hist.view_scroll.layout(th.height, body.3 - 40.0 - 44.0);
        }
        hist.scroll.layout(list_h, body.3);
        if let Some((_, c)) = hist.confirm.as_mut() {
            c.layout(&self.text, w, h);
        }
    }

    fn history_open_row(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some(hist) = self.history.as_mut() else { return };
        let Some(e) = hist.entries.get(i) else { return };
        let Some(c) = store::load(&e.id) else { return };
        hist.view = Some((c, Thread::default(), Open::default()));
        hist.view_scroll.reset();
        hist.nav.show(HPane::View);
        self.layout_history();
        self.fx.reset();
        self.damage_all(cx);
    }

    fn history_delete(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some(hist) = self.history.as_mut() else { return };
        let Some(e) = hist.entries.get(i).cloned() else { return };
        store::delete(&e.id);
        hist.entries.remove(i);
        hist.confirm = None;
        if self.conv.id == e.id {
            if self.live.is_some() {
                self.after = Some(After::New);
                self.stop(cx);
            } else {
                self.new_chat(cx);
            }
        }
        self.toast.show(t("lite.chat.deleted").to_string(), false);
        self.layout_history();
        self.damage_all(cx);
    }

    fn close_history(&mut self, cx: &mut Cx<Self>) {
        self.history = None;
        self.fx.reset();
        self.damage_all(cx);
    }

    // ---------- misc actions ----------

    fn copy(&mut self, cx: &mut Cx<Self>, text: String) {
        if let Some(c) = self.clip.as_mut() {
            c.set(text);
            self.notice(cx, t("lite.chat.copied"));
        }
    }

    /// A `voice ...` message from the voice daemon.
    fn voice_reply(&mut self, cx: &mut Cx<Self>, r: lite_voice::client::Reply) {
        let out = self.voice.reply(r);
        // The dock's state first: an error below then shows for its two seconds.
        self.update_link();
        match out {
            voice::Outcome::None => {}
            voice::Outcome::Listen => {
                if self.live.is_none() && self.voice.listen() {
                    self.update_link();
                }
            }
            voice::Outcome::Level(l) => {
                lite_ui::app::send("lite-dock", &format!("ai level {l:.2}"));
            }
            voice::Outcome::Ask(text) => {
                // An answer that will not be heard is read in the panel.
                if !voice::will_speak(&lite_voice::Config::load(), true) {
                    self.show(cx);
                }
                self.ask_text(cx, text);
                if self.live.is_none() {
                    // No service yet (its setup opened): no turn to answer aloud.
                    self.voice.take_spoken();
                }
            }
            voice::Outcome::Notice(key) => {
                if self.shown() {
                    self.notice(cx, t(key));
                }
            }
            voice::Outcome::Error(key) => {
                self.show(cx);
                self.notice(cx, t(key));
                lite_ui::app::send("lite-dock", "ai state error");
            }
            voice::Outcome::Download(p) => {
                if self.shown() {
                    let msg = i18n::tf("common.downloadingModel", &[("model", "Vosk"), ("percent", &p.to_string())]);
                    self.notice(cx, &msg);
                }
            }
        }
    }

    fn notice(&mut self, cx: &mut Cx<Self>, msg: &str) {
        self.toast.show(msg.to_string(), false);
        let r = self.toast.place(&self.text, self.w, self.h);
        self.damage(cx, inflate(r, 14.0));
    }

    fn set_think(&mut self, cx: &mut Cx<Self>, on: bool) {
        if !self.think_ok() {
            self.notice(cx, t("lite.chat.cannot_think"));
            self.update_link();
            return;
        }
        if self.conf.think != on {
            self.conf.set_thinking(on);
        }
        self.damage(cx, (0.0, 0.0, self.w, HEADER));
        self.update_link();
    }

    fn press(&mut self, cx: &mut Cx<Self>, hit: Hit) {
        match hit {
            Hit::Close => self.hide(cx),
            Hit::Detach => self.detach_toggle(cx),
            Hit::History => self.open_history(cx),
            Hit::Think => {
                let on = !self.conf.think;
                self.set_think(cx, on);
            }
            Hit::New => self.new_chat(cx),
            Hit::Settings | Hit::Configure => self.open_settings(cx),
            Hit::Send => self.send(cx),
            Hit::Stop => self.stop(cx),
            Hit::Model => self.open_model_menu(cx),
            Hit::Copy(row) => {
                if let Some(r) = self.conv.rows.get(row as usize) {
                    let t = r.text.clone();
                    self.copy(cx, t);
                }
            }
            Hit::Link(row, li) => {
                let url = if row == u32::MAX {
                    self.live.as_ref().and_then(|l| l.stable.links.get(li as usize).cloned())
                } else {
                    match self.thread.block_of(row as usize).map(|b| &b.body) {
                        Some(view::Body::Answer { md, .. }) => md.links.get(li as usize).cloned(),
                        _ => None,
                    }
                };
                if let Some(u) = url {
                    self.open_link(cx, u);
                }
            }
            Hit::Fold(row) => {
                if row == u32::MAX {
                    if let Some(l) = self.live.as_mut() {
                        l.fold_open = !l.fold_open;
                    }
                    self.relayout_live(false);
                } else {
                    let row = row as usize;
                    self.open.toggle(false, row);
                    self.thread.update(&self.text, &self.conv.rows, self.content_w(), &self.open, row);
                    self.relayout_live(false);
                }
                self.follow = false;
                self.fit_scroll(false);
                let a = self.area();
                self.damage(cx, a);
            }
            Hit::StepOf(row) => {
                let row = row as usize;
                self.open.toggle(true, row);
                self.thread.update(&self.text, &self.conv.rows, self.content_w(), &self.open, row);
                self.relayout_live(false);
                self.follow = false;
                self.fit_scroll(false);
                let a = self.area();
                self.damage(cx, a);
            }
            Hit::HistoryFold(row) | Hit::HistoryStepOf(row) => {
                if let Some((_, _, open)) = self.history.as_mut().and_then(|h| h.view.as_mut()) {
                    open.toggle(matches!(hit, Hit::HistoryStepOf(_)), row as usize);
                }
                self.layout_history();
                self.damage_all(cx);
            }
            Hit::Open(row) => {
                if let Some(app) = self.conv.rows.get(row as usize).and_then(|r| r.data["app"].as_str()) {
                    open_app(app);
                }
            }
            Hit::AskButton(row, i) => self.answer(cx, row as usize, false, i as usize),
            Hit::AskOption(row, i) => self.answer(cx, row as usize, true, i as usize),
            Hit::AskField(_) => {
                self.ask_focus = true;
                self.composer.focused = false;
                let a = self.area();
                self.damage(cx, a);
                let r = self.composer_rect();
                self.damage(cx, r);
            }
            Hit::MenuRow(i) => {
                if let Some(m) = self.models.get(i as usize).cloned() {
                    self.conf.set_model(&m);
                    self.update_link();
                }
                self.menu = None;
                self.damage_all(cx);
            }
            Hit::Form(_) | Hit::Block => {}
            Hit::HistoryClose => self.close_history(cx),
            Hit::HistoryBack => {
                if let Some(h) = self.history.as_mut() {
                    h.nav.back();
                }
                self.fx.reset();
                self.damage_all(cx);
            }
            Hit::HistoryRow(i) => self.history_open_row(cx, i as usize),
            Hit::HistoryTrash(i) => {
                if let Some(h) = self.history.as_mut() {
                    let mut c = Confirm::new(t("lite.chat.delete_confirm").to_string(), t("lite.chat.delete"), t("lite.chat.cancel"), true);
                    c.layout(&self.text, self.w, self.h);
                    h.confirm = Some((i as usize, c));
                }
                self.fx.reset();
                self.damage_all(cx);
            }
            Hit::ConfirmOk => {
                if let Some(i) = self.history.as_ref().and_then(|h| h.confirm.as_ref().map(|c| c.0)) {
                    self.history_delete(cx, i);
                }
            }
            Hit::ConfirmCancel => {
                if let Some(h) = self.history.as_mut() {
                    h.confirm = None;
                }
                self.damage_all(cx);
            }
            Hit::HistoryNew => {
                self.close_history(cx);
                self.new_chat(cx);
            }
            Hit::HistoryContinue => {
                let id = self.history.as_ref().and_then(|h| h.view.as_ref().map(|v| v.0.id.clone()));
                self.close_history(cx);
                if let Some(id) = id {
                    if id != self.conv.id {
                        self.open_chat(cx, &id);
                    }
                    self.notice(cx, t("lite.chat.resumed"));
                }
            }
        }
    }

    /// Opens a link with xdg-open, or copies it when nothing can open it.
    fn open_link(&mut self, cx: &mut Cx<Self>, url: String) {
        let scheme = url.split(':').next().unwrap_or("").to_ascii_lowercase();
        let handler = ["http", "https", "mailto"].contains(&scheme.as_str())
            && std::process::Command::new("xdg-mime")
                .args(["query", "default", &format!("x-scheme-handler/{scheme}")])
                .stderr(std::process::Stdio::null())
                .output()
                .is_ok_and(|o| o.status.success() && !String::from_utf8_lossy(&o.stdout).trim().is_empty());
        if handler {
            spawn_quiet("xdg-open", &[&url]);
        } else {
            if let Some(c) = self.clip.as_mut() {
                c.set(url);
            }
            self.notice(cx, t("lite.chat.link_copied"));
        }
    }

    // ---------- commands ----------

    fn command(&mut self, cx: &mut Cx<Self>, cmd: ai::Cmd) {
        use ai::Cmd;
        match cmd {
            Cmd::Show => self.show(cx),
            Cmd::Toggle => self.toggle(cx),
            Cmd::Hide => self.hide(cx),
            Cmd::New => {
                self.show(cx);
                self.new_chat(cx);
                self.notice(cx, t("lite.chat.chat_started"));
            }
            Cmd::History => {
                self.show(cx);
                self.open_history(cx);
            }
            Cmd::Think(on) => self.set_think(cx, on),
            Cmd::Stop => {
                self.voice.stop_speaking();
                self.update_link();
                self.stop(cx);
            }
            Cmd::Listen => {
                if !self.voice.listen() {
                    // No voice daemon installed: say so where the user can type instead.
                    self.show(cx);
                    self.notice(cx, t("lite.chat.voice_unavailable"));
                    lite_ui::app::send("lite-dock", "ai state error");
                }
                self.update_link();
            }
            Cmd::Ask(text) => {
                self.show(cx);
                self.ask_text(cx, text);
            }
            Cmd::StopListening => {
                self.voice.stop_listening();
                self.update_link();
            }
            // The wake word comes with the next step of the voice work.
            Cmd::WakeWord(_) => {}
            Cmd::Reload => {
                // Settings › Assistant saved: the service, model, name or thinking,
                // or which servers are on: one turned off stops now.
                self.reap();
                if self.conf.reload() {
                    // The model menu asks the service again when it opens.
                    self.models.clear();
                    self.update_link();
                    self.damage_all(cx);
                }
            }
            Cmd::Sync => {
                self.link.forget();
                self.update_link();
            }
        }
    }

    // ---------- painting ----------

    fn pending_rect(&self) -> R {
        let h = if self.geom.merged { chat::STEP_H } else { chat::PENDING_H };
        // The highlight of a line of steps reaches a little outside.
        (PAD - 2.0, self.top() + self.geom.pending, self.content_w() + 4.0, h)
    }

    fn step_label(&self) -> String {
        let Some(l) = &self.live else { return String::new() };
        if l.stopping {
            return t("lite.chat.stopping").to_string();
        }
        match &l.step {
            // The answer is coming: say how much of it.
            Step::Thinking if !l.text.is_empty() => i18n::tf("lite.chat.step.writing", &[("size", &size_label(l.text.len()))]),
            Step::Thinking => t("lite.chat.step.thinking").to_string(),
            Step::Writing(n) => i18n::tf("lite.chat.step.writing", &[("size", &size_label(*n))]),
            Step::Tool { app, .. } => {
                if app.is_empty() {
                    t("lite.chat.step.working").to_string()
                } else {
                    format!("{app} · {}", t("lite.chat.step.working"))
                }
            }
            Step::Waiting => t("lite.chat.step.waiting").to_string(),
        }
    }

    fn paint_card(&mut self, cv: &mut Canvas) {
        let (w, h) = (self.w, self.h);
        fill_rect(cv, 0.0, 0.0, w, h, c("chat.background"));
        std::mem::swap(&mut self.hits, &mut self.prev_hits);
        self.hits.clear();
        self.paint_conversation(cv);
        self.paint_header(cv);
        self.paint_composer(cv);
        if self.toast.shown() {
            self.toast.place(&self.text, w, h);
            self.toast.paint(cv, &mut self.text);
        }
        if let Some(m) = &self.menu {
            let fx = &self.fx;
            m.paint(cv, &mut self.text, |i| fx.get(Hit::MenuRow(i as u16)));
            for i in 0..m.items.len() {
                if let Some(r) = m.row_rect(i) {
                    self.hits.push((r, Hit::MenuRow(i as u16)));
                }
            }
        }
        if self.history.is_some() {
            self.paint_history(cv);
        }
        if let Some(f) = &self.form {
            let fx = &self.fx;
            f.paint(cv, &mut self.text, (0.0, 0.0, w, h), |p| fx.get(Hit::Form(p)));
            for (r, p) in f.parts() {
                self.hits.push((r, Hit::Form(p)));
            }
        }
    }

    /// A button of the header, and its hit.
    fn head_button(&mut self, cv: &mut Canvas, x: f32, hit: Hit, b: IconButton) {
        let r = (x, 7.0, 32.0, 32.0);
        b.size(18.0).paint(cv, r, self.fx.get(hit));
        self.hits.push((r, hit));
    }

    fn paint_header(&mut self, cv: &mut Canvas) {
        let w = self.w;
        if !cv.visible(0.0, 0.0, w, HEADER) {
            return self.keep_hits((0.0, 0.0, w, HEADER));
        }
        fill_rect(cv, 0.0, 0.0, w, HEADER, c("chat.background"));
        fill_rect(cv, 0.0, HEADER - 1.0, w, 1.0, c("chat.header_line"));
        let fg = c("chat.text");
        let step = 32.0;
        let window = self.place == Place::Window;
        let mut x = w - 6.0 - 32.0;
        // Docked, the panel closes with its own X; a window has the runtime's
        // controls at the left instead.
        if !window {
            self.head_button(cv, x, Hit::Close, IconButton::new("ui/close").color(fg));
            x -= step;
        }
        let r = (x, 7.0, 32.0, 32.0);
        button::icon_button(cv, r.0 + 16.0, r.1 + 16.0, 32.0, self.fx.get(Hit::Detach));
        icons::detach(cv, r.0 + 16.0, r.1 + 16.0, 18.0, fg, self.place == Place::Docked);
        self.hits.push((r, Hit::Detach));
        x -= step;
        self.head_button(cv, x, Hit::History, IconButton::new("ui/history").color(fg));
        x -= step;
        let on = self.think_ok() && self.conf.think;
        let think = IconButton::new(if on { "ui/brain" } else { "ui/brain-off" }).color(fg).active(on).disabled(!self.think_ok());
        self.head_button(cv, x, Hit::Think, think);
        x -= step;
        self.head_button(cv, x, Hit::New, IconButton::new("ui/plus").color(fg));
        x -= step;
        self.head_button(cv, x, Hit::Settings, IconButton::new("ui/settings").color(fg));
        let title = if self.conv.title.trim().is_empty() { t("lite.chat.title").to_string() } else { self.conv.title.clone() };
        let left = if window { lite_ui::chrome::INSET } else { PAD };
        self.text.draw_fit(cv, &title, left, 28.0, 15.0, Weight::Medium, fg, x - left - 4.0);
    }

    fn paint_composer(&mut self, cv: &mut Canvas) {
        let (w, h) = (self.w, self.h);
        let top = self.composer_rect().1 - 8.0;
        if !cv.visible(0.0, top, w, h - top) {
            return self.keep_hits((0.0, top, w, h - top));
        }
        fill_rect(cv, 0.0, top, w, h - top, c("chat.background"));
        self.composer.paint(cv, &mut self.text, t("lite.chat.placeholder"));
        // Send, or Stop while a turn runs.
        let sr = self.send_rect();
        let busy = self.live.is_some();
        let hit = if busy { Hit::Stop } else { Hit::Send };
        let on = busy || !self.composer.is_blank();
        let hov = self.fx.get(hit);
        let b = IconButton::new(if busy { "ui/stop" } else { "ui/send" }).size(18.0);
        if on {
            b.accent().paint(cv, sr, hov);
        } else {
            b.fill(c("chat.send_off")).color(c("palette.muted")).paint(cv, sr, 0.0);
        }
        self.hits.push((sr, hit));
        // The model line and the context gauge.
        let mr = self.model_rect();
        let label = if self.conf.model.trim().is_empty() { t("lite.chat.configure").to_string() } else { i18n::tf("lite.chat.model_pick", &[("model", self.conf.model.trim())]) };
        let muted = c("palette.muted");
        lite_ui::widgets::highlight(cv, mr, 6.0, 0.06, self.fx.get(Hit::Model));
        let end = self.text.draw_fit(cv, &label, mr.0 + 4.0, (mr.1 + mr.3 / 2.0 + 12.0 * 0.36).round(), 12.0, Weight::Regular, muted, mr.2 - 22.0);
        icons::chevron_down(cv, end + 8.0, mr.1 + mr.3 / 2.0, 12.0, muted);
        self.hits.push((mr, Hit::Model));
        let limit = self.conf.limit();
        let frac = self.used as f32 / context::gauge_scale(limit).max(1) as f32;
        let tone = if frac >= 0.85 {
            Tone::Hot
        } else if self.used >= context::summary_threshold(limit) {
            Tone::Warn
        } else {
            Tone::Normal
        };
        let (gx, gy) = self.gauge_center();
        chat::gauge(cv, gx, gy, 18.0, frac, tone);
    }

    fn paint_conversation(&mut self, cv: &mut Canvas) {
        let a = self.area();
        if !cv.visible(a.0, a.1, a.2, a.3) {
            return self.keep_hits(a);
        }
        let top = self.top();
        let x = PAD;
        let w = self.content_w();
        let mut hits = std::mem::take(&mut self.hits);
        let label = self.step_label();
        clipped(cv, a, |cv| {
            if self.conv.rows.iter().all(|r| r.kind == Kind::Note) && self.live.is_none() {
                let cy = a.1 + a.3 / 2.0;
                if self.conf.ready() {
                    self.empty.paint_in(cv, &mut self.text, a, "ui/message-circle", t("lite.chat.empty"), "");
                } else {
                    let label = t("lite.chat.configure");
                    let b = Button::new(label, ButtonKind::Primary);
                    let bw = b.width(&self.text);
                    let r = (((self.w - bw) / 2.0).round(), cy - 18.0, bw, 36.0);
                    b.paint(cv, &mut self.text, r, self.fx.get(Hit::Configure));
                    hits.push((r, Hit::Configure));
                }
                return;
            }
            let fx = &self.fx;
            let hover = |h: Hit| fx.get(h);
            let field = self.live.as_ref().and_then(|l| l.ask).map(|(row, _)| (row, &self.ask_field, self.ask_focus && self.has_keyboard));
            let live = self.live.as_ref().filter(|_| self.geom.merged).map(|l| (label.as_str(), feedback::spinner_angle(l.spin_at.elapsed())));
            let p = PaintCx { rows: &self.conv.rows, x, top, clip: a, hover: &hover, hover_row: self.hover_row, field, live, inert: false };
            self.thread.paint(cv, &mut self.text, &p, &mut hits);
            let Some(l) = &self.live else { return };
            let g = self.geom;
            // Messages typed while it works, waiting for the model.
            let mut y = top + g.queued;
            for q in &l.queued {
                let lines = view::wrap(&self.text, q, view::SIZE, w * 0.82 - 2.0 * BPAD);
                let widest = lines.iter().map(|&(s, e)| self.text.width(q[s..e].trim_end(), view::SIZE, Weight::Regular)).fold(0.0f32, f32::max);
                let bw = (widest + 2.0 * BPAD).clamp(40.0, w * 0.82);
                let bh = lines.len() as f32 * lite_ui::theme::line(view::LH) + 2.0 * BPAD;
                lite_ui::canvas::fill_rrect(cv, x + w - bw, y, bw, bh, 12.0, c("chat.user_bubble"));
                let mut ly = y + BPAD;
                for &(s, e) in &lines {
                    self.text.draw(cv, q[s..e].trim_end_matches('\n'), x + w - bw + BPAD, ly + 15.0, view::SIZE, Weight::Regular, c("chat.user_text"));
                    ly += lite_ui::theme::line(view::LH);
                }
                y += bh + GAP;
            }
            if !l.thinking.trim().is_empty() {
                let r = (x + 2.0, top + g.fold, w - 4.0, chat::FOLD_H);
                chat::fold_head(cv, &mut self.text, r, t("lite.chat.thinking"), l.fold_open, fx.get(Hit::Fold(u32::MAX)));
                hits.push((r, Hit::Fold(u32::MAX)));
                if l.fold_open {
                    let fh = chat::fold_body_height(l.fold_lines.len());
                    chat::fold_body(cv, &mut self.text, (x + 2.0, r.1 + chat::FOLD_H + 4.0, w - 4.0, fh), &l.thinking, &l.fold_lines);
                }
            }
            if !l.text.trim().is_empty() {
                let by = top + g.answer;
                let bh = live_answer_h(l);
                lite_ui::canvas::fill_rrect(cv, x, by, w, bh, 12.0, c("chat.assistant_bubble"));
                let clip = (a.1, a.1 + a.3);
                view::md_paint(cv, &mut self.text, &l.stable, x + BPAD, by + BPAD, w - 2.0 * BPAD, clip, |r, li| hits.push((r, Hit::Link(u32::MAX, li))));
                let ty = by + BPAD + if l.stable.lines.is_empty() { 0.0 } else { l.stable.height + 8.0 };
                view::md_paint(cv, &mut self.text, &l.tail, x + BPAD, ty, w - 2.0 * BPAD, clip, |_, _| {});
                if l.stopping {
                    // Stopping: what came stays, dimmed.
                    let veil = c("chat.background");
                    lite_ui::canvas::fill_rrect(cv, x, by, w, bh, 12.0, lite_ui::tiny_skia::Color::from_rgba(veil.red(), veil.green(), veil.blue(), 0.45).unwrap_or(veil));
                }
            }
            if l.ask.is_none() && !g.merged {
                let cy = top + g.pending + chat::PENDING_H / 2.0;
                let angle = feedback::spinner_angle(l.spin_at.elapsed());
                chat::pending(cv, &mut self.text, x + 2.0, cy, w - 4.0, &label, angle);
            }
        });
        self.hits = hits;
        if self.scroll.scrolls() {
            self.scroll.paint_bar(cv, a);
        }
    }

    fn paint_history(&mut self, cv: &mut Canvas) {
        let (w, h) = (self.w, self.h);
        let Some(hist) = self.history.as_ref() else { return };
        let modal = hist.modal;
        let fx = &self.fx;
        let title = match hist.nav.top() {
            HPane::View => hist.view.as_ref().map(|v| v.0.shown_title()).unwrap_or_default(),
            HPane::List => t("lite.chat.history").to_string(),
        };
        modal.paint(cv, &mut self.text, (w, h), &title, fx.get(Hit::HistoryClose));
        let mut hits = std::mem::take(&mut self.hits);
        hits.push((modal.card, Hit::Block));
        hits.push((modal.close, Hit::HistoryClose));
        let body = modal.body;
        let frame = hist.nav.frame(body.2);
        let text = &mut self.text;
        let mut paint_pane = |cv: &mut Canvas, p: HPane, hits: &mut Vec<(R, Hit)>| match p {
            HPane::List => paint_history_list(cv, text, hist, body, fx, hits),
            HPane::View => paint_history_view(cv, text, hist, body, fx, hits),
        };
        // A repaint of another part skips the body: its rows stay clickable.
        let mut ran = false;
        clipped(cv, body, |cv| {
            ran = true;
            match frame {
                Frame::Still(p) => paint_pane(cv, p, &mut hits),
                Frame::Slide { under, over, dx } => {
                    paint_pane(cv, under, &mut Vec::new());
                    panes::edge(cv, body, dx);
                    cv.shifted(dx, 0.0, |cv| {
                        fill_rect(cv, body.0, body.1, body.2, body.3, c("palette.panel"));
                        paint_pane(cv, over, &mut Vec::new());
                    });
                }
            }
        });
        if !ran {
            lite_ui::geom::keep_hits(&mut hits, &self.prev_hits, body);
        }
        if let Some((_, conf)) = &hist.confirm {
            conf.paint(cv, &mut self.text, (0.0, 0.0, w, h), [fx.get(Hit::ConfirmCancel), fx.get(Hit::ConfirmOk)]);
            hits.push((conf.card, Hit::Block));
            hits.push((conf.cancel_r, Hit::ConfirmCancel));
            hits.push((conf.ok_r, Hit::ConfirmOk));
        }
        self.hits = hits;
    }

    /// Keeps the last frame's hits inside `region`, a part this repaint skips.
    fn keep_hits(&mut self, region: R) {
        lite_ui::geom::keep_hits(&mut self.hits, &self.prev_hits, region);
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.iter().rev().find(|(r, _)| r.2 > 0.0 && inside(*r, x, y)).map(|(_, h)| *h)
    }

    fn rect_of(&self, h: Hit) -> Option<R> {
        self.hits.iter().rev().find(|(_, x)| *x == h).map(|(r, _)| *r)
    }

    fn hover(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        self.pointer = (x, y);
        let h = self.hit_at(x, y);
        for k in self.fx.hover(h) {
            if let Some(r) = self.rect_of(k) {
                self.damage(cx, inflate(r, 2.0));
            }
        }
        // The answer under the pointer shows its copy button.
        let row = if self.history.is_none() && self.form.is_none() && inside(self.area(), x, y) {
            let ty = y - self.top();
            self.thread.blocks.iter().find(|b| matches!(b.body, view::Body::Answer { .. }) && ty >= b.y && ty < b.y + b.h).map(|b| b.row)
        } else {
            None
        };
        if row != self.hover_row {
            for r in [self.hover_row, row].into_iter().flatten() {
                if let Some(b) = self.thread.block_of(r) {
                    let top = self.top();
                    self.damage(cx, (0.0, top + b.y + b.h - 30.0, self.w, 32.0));
                }
            }
            self.hover_row = row;
        }
    }

    fn take_paste(&mut self, cx: &mut Cx<Self>, s: &str) {
        if self.ask_focus && self.live.as_ref().is_some_and(|l| l.ask.is_some()) {
            if self.ask_field.insert(s) {
                let a = self.area();
                self.damage(cx, a);
            }
        } else if self.form.is_none() {
            self.composer.insert(s, &self.text);
            self.check_composer(cx);
        }
    }

    fn reap(&mut self) {
        self.reap_at = None;
        let (pool, out) = (self.pool.clone(), self.outbox());
        // Stopping a server waits for it a little: never on the UI thread.
        std::thread::spawn(move || {
            if let Ok(mut g) = pool.try_lock() {
                if let Some(p) = g.as_mut() {
                    p.reap();
                    // The local AI servers Lite started, idle past their time.
                    let ai = lite_ai::Config::load();
                    lite_ai::launch::reap(&ai);
                    out.send(Ev::Reap([p.next_reap(), lite_ai::launch::next_stop(&ai)].into_iter().flatten().min()));
                }
            }
            // Busy: a turn runs, and says when the next one is due as it ends.
        });
    }
}

fn paint_history_list(cv: &mut Canvas, text: &mut Text, hist: &History, body: R, fx: &Fades<Hit>, hits: &mut Vec<(R, Hit)>) {
    let off = hist.scroll.offset();
    let mut y = body.1 - off;
    // New chat, first.
    let nb = Button::new(t("lite.chat.new_chat"), ButtonKind::Secondary).icon(icons::plus).size(13.0);
    let r = (body.0, y, body.2, 32.0);
    nb.paint(cv, text, r, fx.get(Hit::HistoryNew));
    hits.push((r, Hit::HistoryNew));
    y += 40.0;
    if hist.entries.is_empty() {
        text.draw_center(cv, t("lite.chat.no_chats"), body.0 + body.2 / 2.0, y + 30.0, 13.5, Weight::Regular, c("palette.muted"));
        return;
    }
    let now = store::now();
    for (i, e) in hist.entries.iter().enumerate() {
        let r = (body.0, y, body.2, HIST_ROW - 4.0);
        if y + HIST_ROW >= body.1 && y <= body.1 + body.3 {
            lite_ui::widgets::highlight(cv, r, 10.0, 0.06, fx.get(Hit::HistoryRow(i as u16)));
            let trash = (r.0 + r.2 - 34.0, r.1 + (r.3 - 30.0) / 2.0, 30.0, 30.0);
            let when = when_label(e.updated, now);
            let tw = text.width(&when, 11.5, Weight::Regular);
            let fg = c("palette.text");
            let muted = c("palette.muted");
            text.draw_fit(cv, &e.title, r.0 + 10.0, r.1 + 21.0, 13.5, Weight::Medium, fg, trash.0 - r.0 - 20.0 - tw);
            text.draw_right(cv, &when, trash.0 - 6.0, r.1 + 21.0, 11.5, Weight::Regular, muted);
            text.draw_fit(cv, &e.preview, r.0 + 10.0, r.1 + 40.0, 12.0, Weight::Regular, muted, trash.0 - r.0 - 16.0);
            IconButton::new("ui/trash").size(16.0).color(muted).paint(cv, trash, fx.get(Hit::HistoryTrash(i as u16)));
            hits.push((r, Hit::HistoryRow(i as u16)));
            hits.push((trash, Hit::HistoryTrash(i as u16)));
        }
        y += HIST_ROW;
    }
}

fn paint_history_view(cv: &mut Canvas, text: &mut Text, hist: &History, body: R, fx: &Fades<Hit>, hits: &mut Vec<(R, Hit)>) {
    let Some((conv, th, _)) = &hist.view else { return };
    // Back, then the chat, inert, then Continue.
    panes::back_button(cv, body.0 + 16.0, body.1 + 16.0, fx.get(Hit::HistoryBack));
    hits.push(((body.0, body.1, 32.0, 32.0), Hit::HistoryBack));
    let area = (body.0, body.1 + 40.0, body.2, body.3 - 40.0 - 44.0);
    if conv.rows.iter().all(|r| r.kind == Kind::Note) {
        text.draw_center(cv, t("lite.chat.no_messages"), body.0 + body.2 / 2.0, area.1 + 30.0, 13.5, Weight::Regular, c("palette.muted"));
    } else {
        clipped(cv, area, |cv| {
            // Only what opens and closes is live here, under names of its own.
            let own = |h: Hit| match h {
                Hit::Fold(r) => Some(Hit::HistoryFold(r)),
                Hit::StepOf(r) => Some(Hit::HistoryStepOf(r)),
                _ => None,
            };
            let hover = |h: Hit| own(h).map_or(0.0, |h| fx.get(h));
            let p = PaintCx { rows: &conv.rows, x: body.0, top: area.1 - hist.view_scroll.offset(), clip: area, hover: &hover, hover_row: None, field: None, live: None, inert: true };
            let mut found = Vec::new();
            th.paint(cv, text, &p, &mut found);
            for (r, h) in found {
                let (top, end) = (r.1.max(area.1), (r.1 + r.3).min(area.1 + area.3));
                if let Some(h) = own(h).filter(|_| end > top) {
                    hits.push(((r.0, top, r.2, end - top), h));
                }
            }
        });
        hist.view_scroll.paint_bar(cv, area);
    }
    let b = Button::new(t("lite.chat.continue"), ButtonKind::Primary).size(13.0);
    let bw = b.width(text);
    let r = (body.0 + body.2 - bw, body.1 + body.3 - 36.0, bw, 36.0);
    b.paint(cv, text, r, fx.get(Hit::HistoryContinue));
    hits.push((r, Hit::HistoryContinue));
}

/// "14:05" today, else the date.
fn when_label(at: u64, now: u64) -> String {
    use chrono::{Local, TimeZone};
    let (Some(d), Some(n)) = (Local.timestamp_opt(at as i64, 0).single(), Local.timestamp_opt(now as i64, 0).single()) else { return String::new() };
    if d.date_naive() == n.date_naive() {
        d.format("%H:%M").to_string()
    } else {
        d.format("%Y-%m-%d").to_string()
    }
}

/// "850", "1.2k", "12k": the size of what is being written.
fn size_label(n: usize) -> String {
    if n < 1000 {
        n.to_string()
    } else if n < 10_000 {
        format!("{:.1}k", n as f32 / 1000.0)
    } else {
        format!("{}k", n / 1000)
    }
}

/// The height of the live answer's bubble.
fn live_answer_h(l: &Live) -> f32 {
    let stable = if l.stable.lines.is_empty() { 0.0 } else { l.stable.height + 8.0 };
    let tail = if l.tail.lines.is_empty() { 0.0 } else { l.tail.height };
    (stable + tail).max(lite_ui::theme::line(view::LH)) + 2.0 * BPAD
}

/// Where the finished part of a streaming answer ends: after its last blank
/// line outside a code block.
fn stable_cut(s: &str) -> usize {
    let mut fence = false;
    let mut cut = 0;
    let mut at = 0;
    for line in s.split_inclusive('\n') {
        let tl = line.trim_start();
        if tl.starts_with("```") || tl.starts_with("~~~") {
            fence = !fence;
        }
        at += line.len();
        if !fence && line.trim().is_empty() && line.ends_with('\n') && at < s.len() {
            cut = at;
        }
    }
    cut
}

fn apply_summary(c: &mut Conversation, notes: String, k: usize) {
    if k <= c.log.len() {
        c.summary = notes;
        c.log.drain(..k);
    }
}

/// An error as the user reads it.
fn friendly_error(e: &str) -> String {
    if e.contains("curl is missing") {
        t("lite.chat.no_curl").to_string()
    } else {
        e.to_string()
    }
}

/// The per-turn context: the time, the open windows, the language.
fn context_block() -> String {
    let now = chrono::Local::now();
    let zone = std::fs::read_to_string("/etc/timezone")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| std::fs::read_link("/etc/localtime").ok().and_then(|p| p.to_str().and_then(|s| s.split("zoneinfo/").nth(1)).map(str::to_string)))
        .unwrap_or_default();
    let when = format!("{} {}{}", now.format("%A %Y-%m-%d %H:%M"), now.format("%:z"), if zone.is_empty() { String::new() } else { format!(" ({zone})") });
    let windows: Vec<String> = lite_core::sway::Ipc::connect()
        .map(|mut s| {
            s.windows()
                .into_iter()
                .filter(|w| !w.app_id.is_empty() && w.app_id != APP)
                .map(|w| if w.focused { format!("{} (focused)", w.app_id) } else { w.app_id })
                .collect()
        })
        .unwrap_or_default();
    agent::prompt::context_lines(&when, &windows, agent::prompt::language_name(i18n::language()))
}

/// Starts Settings on its Assistant page when it is installed (beside this
/// program or on the PATH); false when it is not.
fn spawn_settings() -> bool {
    let beside = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join(lite_core::bus::SETTINGS))).filter(|p| p.is_file());
    let on_path = || std::env::var_os("PATH").and_then(|path| std::env::split_paths(&path).map(|d| d.join(lite_core::bus::SETTINGS)).find(|p| p.is_file()));
    let Some(program) = beside.or_else(on_path) else { return false };
    spawn_quiet(&program.to_string_lossy(), &["assistant"]);
    true
}

fn spawn_quiet(cmd: &str, args: &[&str]) {
    let _ = std::process::Command::new("setsid")
        .arg(cmd)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

/// Brings app `id`'s window forward, or starts it.
fn open_app(id: &str) {
    if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return;
    }
    if let Some(mut s) = lite_core::sway::Ipc::connect() {
        if s.windows().iter().any(|w| w.app_id == id) {
            s.command(&format!("[app_id=\"{id}\"] focus"));
            return;
        }
    }
    spawn_quiet(id, &[]);
}

impl App for Chat {
    fn targets(&self, id: Id, out: &mut lite_ui::nav::Targets) {
        if Some(id) == self.id {
            let m = self.margin_off();
            for (r, _) in &self.hits {
                out.one((r.0 + m, r.1 + m, r.2, r.3), lite_ui::access::Role::Item);
            }
        }
    }

    fn paint(&mut self, id: Id, cv: &mut Canvas) {
        if Some(id) != self.id {
            return;
        }
        if self.place == Place::Docked {
            let mut buf = std::mem::take(&mut self.card_buf);
            app::paint_window(cv, (self.w as u32, self.h as u32), &mut buf, |inner| self.paint_card(inner));
            self.card_buf = buf;
        } else {
            self.paint_card(cv);
        }
    }

    fn configured(&mut self, cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {
        if Some(id) != self.id {
            return;
        }
        let (cw, ch) = if self.place == Place::Docked {
            cx.set_input_region(id, Some((FRAME as f32, FRAME as f32, PANEL_W as f32, h.saturating_sub(2 * FRAME) as f32)));
            (w.saturating_sub(2 * FRAME), h.saturating_sub(2 * FRAME))
        } else {
            (w, h)
        };
        self.w = cw as f32;
        self.h = ch as f32;
        self.layout();
        if let Some(f) = self.form.as_mut() {
            f.layout(&self.text, self.w, self.h);
        }
        if self.history.is_some() {
            if let Some(h) = self.history.as_mut() {
                h.nav.resize(self.w);
            }
            self.layout_history();
        }
        self.menu = None;
    }

    fn closed(&mut self, cx: &mut Cx<Self>, id: Id) {
        if Some(id) == self.id {
            self.id = None;
            self.hide_now(cx);
        }
    }

    /// The top bar's menu for the detached window: the header's actions.
    fn window_menu(&self, _id: Id) -> Vec<lite_ui::chrome::MenuEntry> {
        use lite_ui::chrome::{MenuEntry, Spot, Title};
        vec![
            MenuEntry::action(1, t("lite.chat.new_chat"), Some("ui/plus")).at(Spot::new(Title::File).keys("Ctrl+N")),
            MenuEntry::action(2, t("lite.chat.history"), Some("ui/history")).at(Spot::new(Title::View)),
            MenuEntry::action(3, t("lite.chat.thinking"), Some("ui/brain")).on(self.think_ok() && self.conf.think).at(Spot::new(Title::View)),
            MenuEntry::action(4, t("lite.chat.settings"), Some("ui/settings")).at(Spot::new(Title::App)),
        ]
    }

    fn window_menu_run(&mut self, cx: &mut Cx<Self>, _id: Id, action: u32) {
        let hit = match action {
            1 => Hit::New,
            2 => Hit::History,
            3 => Hit::Think,
            4 => Hit::Settings,
            _ => return,
        };
        self.press(cx, hit);
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, _id: Id) {
        // The window's close hides the chat; it keeps running for the dock.
        self.hide_now(cx);
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if Some(id) != self.id {
            return;
        }
        let m = self.margin_off();
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                let (x, y) = (x - m, y - m);
                if self.dragging {
                    if self.composer.drag(x, y, &self.text) {
                        if let Some(r) = self.composer.take_damage() {
                            self.damage(cx, r);
                        }
                    }
                    return;
                }
                self.hover(cx, x, y);
            }
            Pointer::Leave => {
                for k in self.fx.hover(None) {
                    if let Some(r) = self.rect_of(k) {
                        self.damage(cx, inflate(r, 2.0));
                    }
                }
                if self.hover_row.take().is_some() {
                    let a = self.area();
                    self.damage(cx, a);
                }
            }
            Pointer::Release { button: BTN_LEFT, .. } => {
                if self.dragging {
                    self.dragging = false;
                    self.composer.release();
                }
            }
            Pointer::Press { button, x, y } => {
                if self.place == Place::Docked && !self.kb_held && !self.hiding {
                    self.take_keyboard(cx);
                }
                let (x, y) = (x - m, y - m);
                self.pointer = (x, y);
                if button == BTN_RIGHT {
                    // Right click copies a whole answer.
                    if let Some(r) = self.hover_row {
                        let t = self.conv.rows[r].text.clone();
                        self.copy(cx, t);
                    }
                    return;
                }
                if button != BTN_LEFT {
                    return;
                }
                if let Some(h) = self.history.as_mut() {
                    if h.nav.running() {
                        h.nav.settle();
                    }
                }
                let hit = self.hit_at(x, y);
                if self.menu.is_some() {
                    match hit {
                        Some(h @ Hit::MenuRow(_)) => self.press(cx, h),
                        _ => {
                            self.menu = None;
                            self.damage_all(cx);
                        }
                    }
                    return;
                }
                if let Some(f) = self.form.as_mut() {
                    match f.press(&self.text, x, y) {
                        DialogEvent::Submit => self.close_form(cx, true),
                        DialogEvent::Cancel => self.close_form(cx, false),
                        _ => self.damage_all(cx),
                    }
                    return;
                }
                if self.history.is_some() {
                    let confirm = self.history.as_ref().is_some_and(|h| h.confirm.is_some());
                    match hit {
                        Some(h @ (Hit::ConfirmOk | Hit::ConfirmCancel)) => self.press(cx, h),
                        _ if confirm => {
                            if let Some(h) = self.history.as_mut() {
                                h.confirm = None;
                            }
                            self.damage_all(cx);
                        }
                        Some(Hit::Block) => {}
                        Some(h @ (Hit::HistoryClose | Hit::HistoryBack | Hit::HistoryRow(_) | Hit::HistoryTrash(_) | Hit::HistoryNew | Hit::HistoryContinue | Hit::HistoryFold(_) | Hit::HistoryStepOf(_))) => self.press(cx, h),
                        _ => self.close_history(cx),
                    }
                    return;
                }
                match hit {
                    Some(h) => {
                        if !matches!(h, Hit::AskField(_)) && self.ask_focus {
                            self.ask_focus = false;
                        }
                        self.press(cx, h);
                    }
                    None if inside(self.composer_rect(), x, y) => {
                        if self.ask_focus {
                            self.ask_focus = false;
                            let a = self.area();
                            self.damage(cx, a);
                        }
                        self.composer.focused = self.has_keyboard;
                        self.composer.press(x, y, false, &self.text);
                        self.dragging = true;
                        if let Some(r) = self.composer.take_damage() {
                            self.damage(cx, r);
                        }
                    }
                    None if y < HEADER && self.place == Place::Window => cx.begin_move(id),
                    None => {}
                }
            }
            Pointer::Scroll { dy } => {
                let (x, y) = self.pointer;
                if let Some(m) = self.menu.as_mut() {
                    if m.scroll(dy) {
                        self.damage_all(cx);
                    }
                    return;
                }
                if let Some(h) = self.history.as_mut() {
                    let moved = match h.nav.top() {
                        HPane::List => h.scroll.by(dy),
                        HPane::View => h.view_scroll.by(dy),
                    };
                    if moved {
                        self.damage_all(cx);
                    }
                    return;
                }
                if inside(self.composer_rect(), x, y) {
                    if self.composer.scroll_by(dy) {
                        if let Some(r) = self.composer.take_damage() {
                            self.damage(cx, r);
                        }
                    }
                    return;
                }
                if self.scroll.by(dy) {
                    let a = self.area();
                    // Back at the bottom: follow again.
                    let max = (self.content_height() - a.3).max(0.0);
                    self.follow = dy > 0.0 && self.scroll.offset() + dy >= max - 2.0;
                    self.damage(cx, a);
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if k.code == code::ESC {
            if self.menu.take().is_some() {
                return self.damage_all(cx);
            }
            if self.form.is_some() {
                return self.close_form(cx, false);
            }
            if let Some(h) = self.history.as_mut() {
                if h.confirm.take().is_some() {
                    return self.damage_all(cx);
                }
                if h.nav.top() == HPane::View {
                    h.nav.back();
                    return self.damage_all(cx);
                }
                return self.close_history(cx);
            }
            if self.live.as_ref().is_some_and(|l| !l.stopping) {
                return self.stop(cx);
            }
            return self.hide(cx);
        }
        if let Some(f) = self.form.as_mut() {
            match f.key(k) {
                DialogEvent::Submit => self.close_form(cx, true),
                DialogEvent::Cancel => self.close_form(cx, false),
                _ => self.damage_all(cx),
            }
            return;
        }
        if self.history.is_some() {
            if k.code == code::ENTER {
                if let Some(i) = self.history.as_ref().and_then(|h| h.confirm.as_ref().map(|c| c.0)) {
                    self.history_delete(cx, i);
                }
            }
            return;
        }
        let letter = k.letter.map(|c| c.to_ascii_lowercase());
        if k.ctrl && !k.alt && !k.shift && letter == Some('n') {
            return self.new_chat(cx);
        }
        match k.code {
            code::PAGE_UP | code::PAGE_DOWN => {
                let a = self.area();
                let dy = if k.code == code::PAGE_UP { -a.3 * 0.8 } else { a.3 * 0.8 };
                if self.scroll.by(dy) {
                    self.follow = false;
                    self.damage(cx, a);
                }
                return;
            }
            _ => {}
        }
        if self.ask_focus && self.live.as_ref().is_some_and(|l| l.ask.is_some()) {
            let row = self.live.as_ref().and_then(|l| l.ask).map(|a| a.0).unwrap_or(0);
            if k.ctrl && letter == Some('v') {
                if let Some(s) = self.clip.as_mut().and_then(|c| c.request()) {
                    self.take_paste(cx, &s);
                }
                return;
            }
            match self.ask_field.key(k) {
                lite_ui::field::FieldEvent::Submit => {
                    // Enter sends the answer (a plan's remark asks for changes).
                    let kind = view::ask_look(&self.conv.rows[row].data).kind;
                    let i = if kind == "plan" { 1 } else { 0 };
                    self.answer(cx, row, false, i);
                }
                lite_ui::field::FieldEvent::Ignored => {}
                _ => {
                    let a = self.area();
                    self.damage(cx, a);
                }
            }
            return;
        }
        if k.code == code::ENTER && !k.shift && !k.ctrl {
            return self.send(cx);
        }
        self.composer.focused = true;
        match self.composer.key(k, &self.text) {
            TaEvent::Copy(s) => {
                if let Some(c) = self.clip.as_mut() {
                    c.set(s);
                }
            }
            TaEvent::Cut(s) => {
                if let Some(c) = self.clip.as_mut() {
                    c.set(s);
                }
            }
            TaEvent::Paste => {
                if let Some(s) = self.clip.as_mut().and_then(|c| c.request()) {
                    self.take_paste(cx, &s);
                }
            }
            _ => {}
        }
        self.check_composer(cx);
        // The send button turns on and off with the text.
        let r = self.send_rect();
        self.damage(cx, r);
    }

    fn key_repeat(&self) -> bool {
        true
    }

    fn focus(&mut self, cx: &mut Cx<Self>, id: Id, on: bool) {
        if Some(id) != self.id {
            return;
        }
        self.has_keyboard = on;
        self.composer.focused = on && !self.ask_focus;
        let r = self.composer_rect();
        self.damage(cx, inflate(r, 2.0));
        if self.ask_focus {
            let a = self.area();
            self.damage(cx, a);
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        if let Some(r) = lite_voice::client::Reply::parse(msg) {
            return self.voice_reply(cx, r);
        }
        if let Some(cmd) = ai::parse(msg) {
            self.command(cx, cmd);
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let now = Instant::now();
        // The docked panel slides by its left margin.
        if self.place == Place::Docked {
            if let Some(id) = self.id {
                let m = -((DOCK_W as f32) * self.slide.value()).round() as i32;
                if m != self.margin {
                    let qh = cx.qh.clone();
                    if let Some(d) = cx.win(id) {
                        if d.configured {
                            d.layer().set_margin(0, 0, 0, m);
                            if d.ui.frame_pending() {
                                d.ui.wl.commit();
                            } else {
                                d.ui.commit_frame(&qh);
                            }
                            self.margin = m;
                        }
                    }
                }
            }
            if self.hiding && !self.slide.running() {
                self.hide_now(cx);
                return;
            }
        }
        if self.id.is_none() {
            return;
        }
        // The streaming answer, at most every STREAM_FRAME.
        let due = self.live.as_ref().is_some_and(|l| l.dirty && l.laid_at.elapsed() >= STREAM_FRAME);
        if due {
            let stable_before = self.live.as_ref().map(|l| l.stable_at).unwrap_or(0);
            let old_tail = self.live.as_mut().map(|l| std::mem::take(&mut l.tail)).unwrap_or_default();
            let old_geom = self.geom;
            self.relayout_live(false);
            let moved = self.fit_scroll(false);
            let a = self.area();
            let top = self.top();
            let restable = self.live.as_ref().is_some_and(|l| l.stable_at != stable_before);
            if moved || restable || old_geom.answer != self.geom.answer {
                self.damage(cx, a);
            } else if let Some(l) = &self.live {
                // Only from the first line that changed down to the pending row.
                let k = view::first_change(&old_tail, &l.tail);
                let answer_top = top + self.geom.answer;
                let base = answer_top + BPAD + if l.stable.lines.is_empty() { 0.0 } else { l.stable.height + 8.0 };
                let from = if k == 0 { answer_top } else { l.tail.lines.get(k).map(|ln| base + ln.y).unwrap_or(base + l.tail.height) - 2.0 };
                let from = from.max(a.1);
                let to = (top + self.geom.end.max(old_geom.end)).min(a.1 + a.3);
                if to > from {
                    self.damage(cx, (0.0, from, self.w, to - from));
                }
            }
        }
        // The spinner turns, on its own pace.
        if self.live.as_ref().is_some_and(|l| l.ask.is_none()) && self.spin_due(now) {
            let r = self.pending_rect();
            let a = self.area();
            if r.1 + r.3 > a.1 && r.1 < a.1 + a.3 {
                self.damage(cx, (r.0, r.1, 20.0, r.3));
            }
            self.last_spin = now;
        }
        if self.reap_at.is_some_and(|t| now >= t) {
            self.reap();
        }
        if self.toast.expire(now) {
            let r = self.toast.place(&self.text, self.w, self.h);
            self.damage(cx, inflate(r, 14.0));
        }
        let running = self.fx.running();
        self.fx_running = !running.is_empty();
        for h in running {
            if let Some(r) = self.rect_of(h) {
                self.damage(cx, inflate(r, 2.0));
            }
        }
        if self.scroll.running() {
            let a = self.area();
            self.damage(cx, a);
        }
        if let Some(h) = self.history.as_mut() {
            let moving = h.nav.tick() || h.scroll.running() || h.view_scroll.running();
            if moving {
                self.damage_all(cx);
            }
        }
        if let Some(r) = self.composer.take_damage() {
            self.damage(cx, r);
        }
    }

    fn animating(&self, _id: Id) -> bool {
        self.slide.running() || self.hiding || self.fx_running || self.scroll.running() || self.history.as_ref().is_some_and(|h| h.nav.running() || h.scroll.running() || h.view_scroll.running())
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        let mut at: Vec<Instant> = Vec::with_capacity(4);
        if let Some(t) = self.toast.deadline() {
            at.push(t);
        }
        if let Some(t) = self.reap_at {
            at.push(t);
        }
        if let Some(l) = &self.live {
            if l.dirty {
                at.push(l.laid_at + STREAM_FRAME);
            }
            if l.ask.is_none() && self.shown() {
                at.push(self.last_spin + SPIN_FRAME);
            }
        }
        at.into_iter().map(|t| t.saturating_duration_since(now)).min()
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        let mut v = vec![self.wake_rd.as_fd()];
        v.extend(self.kb_watch.as_ref().map(|w| w.events.as_fd()));
        if let Some(c) = &self.clip {
            v.push(c.fd());
            v.extend(c.paste_fd());
        }
        v
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, index: usize) {
        match index {
            0 => {
                let mut buf = [0u8; 256];
                while matches!(rustix::io::read(&self.wake_rd, &mut buf), Ok(n) if n == buf.len()) {}
                while let Ok(ev) = self.rx.try_recv() {
                    self.event(cx, ev);
                }
            }
            1 if self.kb_watch.is_some() => {
                let held = self.kb_held;
                if let Some(w) = self.kb_watch.as_mut() {
                    let (moved, alive) = if held { w.drain_focus() } else { w.drain_events() };
                    if !alive {
                        self.kb_watch = None;
                    }
                    if moved && held {
                        self.let_keyboard_go(cx, KeyboardInteractivity::OnDemand);
                    }
                }
            }
            i if i == 1 + self.kb_watch.is_some() as usize => {
                if let Some(c) = self.clip.as_mut() {
                    c.dispatch();
                }
            }
            _ => {
                if let Some(s) = self.clip.as_mut().and_then(|c| c.paste_ready()) {
                    self.take_paste(cx, &s);
                }
            }
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.composer.relayout(&self.text);
        self.thread = Thread::default();
        self.layout();
        cx.mark_all();
    }
}

impl Chat {
    fn spin_due(&self, now: Instant) -> bool {
        self.shown() && now.duration_since(self.last_spin) >= SPIN_FRAME
    }
}

fn main() {
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    let args: Vec<String> = std::env::args().skip(1).collect();
    // A command (`show`, `ask <text>`, or one of the AI button's): sent to the
    // running chat, else carried out by this one once it is up.
    let mut start_cmd = None;
    if !args.is_empty() {
        let line = args.join(" ");
        let Some(cmd) = ai::parse(&line) else {
            eprintln!("usage: {APP} [toggle|show|hide|new|history|ask <text>|stop|listen single|think on|off|...]");
            std::process::exit(2);
        };
        if app::send(APP, &line) || !ai::starts_chat(&cmd) {
            return;
        }
        start_cmd = Some(cmd);
    }
    let pool: SharedPool = Arc::new(Mutex::new(None));
    let pool_end = pool.clone();
    app::run(APP, |cx: &mut Cx<Chat>| {
        let (tx, rx) = mpsc::channel();
        let (wake_rd, wake_wr) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC | rustix::pipe::PipeFlags::NONBLOCK).expect("pipe");
        let mut conf = Conf::load();
        // The chat that was open, else the one kept before there was a history.
        let conv = store::load(&conf.current).or_else(store::migrate).unwrap_or_default();
        if conf.current != conv.id {
            conf.current = conv.id.clone();
            conf.save();
        }
        let mut composer = TextArea::new(TaStyle::field(13.5));
        composer.max_len = 20_000;
        let used = context::estimate_messages(&conv.log);
        let mut me = Chat {
            id: None,
            place: Place::Hidden,
            w: PANEL_W as f32,
            h: 600.0,
            slide: Anim::new(1.0),
            margin: 0,
            hiding: false,
            card_buf: Vec::new(),
            text: Text::rich(),
            conf,
            conv,
            thread: Thread::default(),
            open: Open::default(),
            live: None,
            geom: LiveGeom::default(),
            after: None,
            summary: None,
            scroll: Scroll::default(),
            follow: true,
            composer,
            composer_h: 36.0,
            ask_field: TextField::default(),
            ask_focus: false,
            has_keyboard: false,
            kb_held: false,
            kb_watch: None,
            dragging: false,
            fx: Fades::default(),
            fx_running: false,
            hits: Vec::new(),
            prev_hits: Vec::new(),
            pointer: (0.0, 0.0),
            hover_row: None,
            toast: Toast::default(),
            empty: Empty::default(),
            clip: Clipboard::connect(),
            form: None,
            menu: None,
            menu_wanted: false,
            models: Vec::new(),
            models_note: None,
            models_cancel: None,
            history: None,
            link: ai::Link::default(),
            failed: false,
            voice: voice::Voice::default(),
            parked: None,
            no_extras: HashSet::new(),
            used,
            tx,
            rx,
            wake_rd,
            wake_wr: Arc::new(wake_wr),
            steer: Arc::new(Mutex::new(VecDeque::new())),
            pool,
            reap_at: None,
            last_spin: Instant::now(),
        };
        me.update_link();
        if let Some(cmd) = start_cmd {
            me.command(cx, cmd);
        }
        me
    });
    // The servers end with the chat.
    if let Ok(mut g) = pool_end.lock() {
        if let Some(p) = g.as_mut() {
            p.stop_all();
        }
    };
}
