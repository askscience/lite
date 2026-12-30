//! lite-chat: the Lite assistant. It talks to any OpenAI-compatible service and
//! acts through the Lite apps' MCP servers (see agent/), for the lite session.
//!
//! It lives docked on the left edge (a layer surface that pushes windows aside)
//! or detached as a window, a rounded card either way, drawn on the CPU by the
//! lite-ui runtime. A window with room shows the list of chats beside the open
//! one; in a narrow one, and at the side, the list slides over it. A turn runs on a worker thread; the UI only reads its events
//! (a channel and a wake pipe) and never waits on the network.
//!
//! `lite-chat` runs it hidden; `lite-chat toggle|show|hide|new|history|ask <text>`
//! drives the running one (and starts it when none runs).
//!
//! Voice goes through the voice daemon (lite-voice, [`voice`]): `listen`
//! asks it to listen once, the words heard become the question, and the
//! reply is read aloud after a spoken question (or always, or never:
//! `speak_replies` in `voice.json`). The dock's dots move while it listens
//! and speaks.

mod agent;
mod ai;
mod attach;
mod conf;
mod far;
mod files;
mod math;
mod md;
mod net;
mod store;
mod view;
mod voice;

use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lite_core::theme::c;
use lite_ui::backdrop::{Backdrops, Spec};
use lite_ui::anim::{self, Anim, Ease, Fades};
use lite_ui::attachments;
use lite_ui::app::{self, Anchor, App, Cx, Id, KeyboardInteractivity, Layer, LayerSpec, Pointer, WindowSpec, BTN_LEFT, BTN_RIGHT};
use lite_ui::button::{Button, ButtonKind, IconButton, KEY_SMALL, PILL_H};
use lite_ui::canvas::fill_rect;
use lite_ui::chart::Tone;
use lite_ui::clipboard::Clipboard;
use lite_ui::compact::Action;
use lite_ui::dialog::{Confirm, DialogEvent, Form};
use lite_ui::feedback::{self, Empty, Toast};
use lite_ui::field::{self, TextField};
use lite_ui::filechooser::{Event as ChooserEvent, FileChooser, Options};
use lite_ui::thumbs::{Thumb, Thumbs, Want};
use lite_ui::geom::inflate;
use lite_ui::keys::code;
use lite_ui::menu::Menu;
use lite_ui::panes::{self, Frame, PaneStack};
use lite_ui::parts;
use lite_ui::scroll::Scroll;
use lite_ui::sidecolumn::SideColumn;
use lite_ui::textarea::{TaEvent, TaStyle, TextArea};
use lite_ui::tint::Tint;
use lite_ui::top::{self, Fill, Mini, Top};
use lite_ui::{chat, chrome, data, head, i18n, icons, inside, Canvas, Key, Text, Weight, R};
use serde_json::json;

use agent::{context, AskKind, AskReq, Ctl, Ev, Outbox, Reply, SharedPool, Steer, Step, TurnEnd, TurnInput};
use files::Files;
use conf::Conf;
use net::Cancel;
use store::{Conversation, Entry, Kind, Row};
use view::{Hit, Md, Open, PaintCx, Thread, Zone, ANSWER_FOOT, BUBBLE, FOLD_GAP, GAP};

const APP: &str = "lite-chat";
/// The hue of the assistant.
const OWN: Tint = Tint::new(285.0, 0.07);
const PANEL_W: u32 = 400;
/// A question asked aloud waits this long for its yes (LiteAura's `VOICE_ASK_TTL`).
const CONSENT_TTL: Duration = Duration::from_secs(120);
const FRAME: u32 = app::FRAME;
/// Width of the docked surface: the card and the room for its shadow.
const DOCK_W: u32 = PANEL_W + 2 * FRAME;
const WIN_SIZE: (u32, u32) = (980, 700);
/// The list of chats beside the open one, and its parts: the search, a day's name, a row.
const SIDE: f32 = 264.0;
const FIND: R = (16.0, parts::SIDE_TOP, SIDE - 32.0, 40.0);
const LIST_TOP: f32 = 116.0;
const DAY_H: f32 = 33.8;
/// The conversation: from the edges of its page, where it starts, how wide it gets.
const PAD: f32 = 20.0;
const TALK_TOP: f32 = 74.0;
const TALK_W: f32 = 640.0;
/// The box one writes in: from the edges, how wide it gets, the text in it, and how far
/// over it the conversation fades.
const BOX_PAD: f32 = 16.0;
const BOX_W: f32 = 672.0;
const BOX_R: f32 = 22.0;
const BOX_TEXT: (f32, f32) = (18.0, 13.0);
const BOX_FADE: f32 = 41.0;
/// How far its shadow reaches.
const BOX_REACH: f32 = 26.0;
/// It grows up to this many lines.
const INPUT_LINES: u32 = 6;
/// While an answer streams, it is laid out and painted at most this often.
const STREAM_FRAME: Duration = Duration::from_millis(50);
/// The spinner's pace (about 15 frames a second).
const SPIN_FRAME: Duration = Duration::from_millis(66);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Place {
    Hidden,
    Docked,
    Window,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Pane {
    Chat,
    List,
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
    queued: Vec<Steer>,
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

/// A chat that is only read, while the assistant works in the open one.
struct Peek {
    conv: Conversation,
    thread: Thread,
    open: Open,
    scroll: Scroll,
}

/// The list of chats: beside the open one, or over it.
struct Chats {
    entries: Vec<Entry>,
    find: TextField,
    nav: PaneStack<Pane>,
    column: SideColumn,
    /// The days' names and, in `rows`, the chats of `entries`, by their top.
    days: Vec<(f32, &'static str)>,
    rows: Vec<(f32, usize)>,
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
    /// The files that go with the next message, and how they are laid out
    /// over the box.
    attached: Vec<PathBuf>,
    strip: Files,
    /// Their pictures, and those of the messages.
    thumbs: Option<Thumbs>,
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
    chats: Chats,
    peek: Option<Peek>,
    /// The chat to delete, once the user says so.
    confirm: Option<(String, Confirm)>,
    top: Top<Hit>,
    /// The top stands on a bar: something is under it.
    barred: bool,
    chooser: Option<FileChooser>,
    /// The pictures of the results.
    pictures: Option<Backdrops>,
    link: ai::Link,
    /// The phones that show the chat.
    far: far::Screens,
    /// What a screen adds, for the assistant alone, to the question being asked from it.
    note: String,
    /// The rules of the screen the last question came from.
    rules: String,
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
    steer: Arc<Mutex<VecDeque<Steer>>>,
    pool: SharedPool,
    reap_at: Option<Instant>,
    last_spin: Instant,
}

/// A message of the user's, with its files.
fn user_row(text: &str, files: &[PathBuf]) -> Row {
    let mut r = Row::with_data(Kind::User, json!({ "at": store::now() }));
    r.text = text.into();
    if !files.is_empty() {
        r.data[attach::KEY] = attach::to_json(files);
    }
    r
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

    /// Whether the list stands beside the open chat.
    fn split(&self) -> bool {
        self.place == Place::Window && self.w > chrome::NARROW
    }

    /// Whether the list covers the chat.
    fn listing(&self) -> bool {
        !self.split() && self.chats.nav.top() == Pane::List
    }

    /// The page of the conversation: beside the list, or all there is.
    fn area(&self) -> R {
        let x = if self.split() { SIDE } else { 0.0 };
        (x, 0.0, self.w - x, self.h)
    }

    /// The conversation's column: its left edge and its width.
    fn column(&self) -> (f32, f32) {
        let a = self.area();
        let room = (a.2 - 2.0 * PAD).max(100.0);
        let w = room.min(TALK_W);
        (a.0 + PAD + ((room - w) / 2.0).floor(), w)
    }

    fn content_w(&self) -> f32 {
        self.column().1
    }

    /// The box one writes in.
    fn box_rect(&self) -> R {
        let a = self.area();
        let w = (a.2 - 2.0 * BOX_PAD).min(BOX_W);
        let h = self.strip_h() + BOX_TEXT.1 + self.composer_h + 9.0 + KEY_SMALL + 9.0;
        (a.0 + ((a.2 - w) / 2.0).floor(), self.h - BOX_PAD - h, w, h)
    }

    fn composer_rect(&self) -> R {
        let b = self.box_rect();
        (b.0 + BOX_TEXT.0, b.1 + self.strip_h() + BOX_TEXT.1, b.2 - 2.0 * BOX_TEXT.0, self.composer_h)
    }

    /// The room of the attached files in the box.
    fn strip_h(&self) -> f32 {
        if self.strip.is_empty() {
            0.0
        } else {
            self.strip.height + BOX_TEXT.1
        }
    }

    /// Lays the attached files out, as wide as the box's words.
    fn layout_strip(&mut self) {
        let w = (self.area().2 - 2.0 * BOX_PAD).min(BOX_W) - 2.0 * BOX_TEXT.0;
        self.strip = Files::composer(&self.attached, w.max(1.0));
    }

    fn send_rect(&self) -> R {
        let b = self.box_rect();
        (b.0 + b.2 - 10.0 - KEY_SMALL, b.1 + b.3 - 9.0 - KEY_SMALL, KEY_SMALL, KEY_SMALL)
    }

    fn attach_rect(&self) -> R {
        let (b, s) = (self.box_rect(), self.send_rect());
        (b.0 + 10.0, s.1 + 4.0, 34.0, 34.0)
    }

    fn model_label(&self) -> &str {
        match self.conf.model.trim() {
            "" => t("lite.chat.configure"),
            m => m,
        }
    }

    fn model_rect(&self) -> R {
        let (a, s) = (self.attach_rect(), self.send_rect());
        let w = self.text.width(self.model_label(), 12.5, Weight::Regular).ceil() + 34.0;
        let x = a.0 + a.2;
        (x, s.1 + 6.0, w.min(s.0 - 44.0 - x), 30.0)
    }

    fn gauge_center(&self) -> (f32, f32) {
        let s = self.send_rect();
        (s.0 - 21.0, s.1 + s.3 / 2.0)
    }

    /// What the window keeps free under the conversation.
    fn foot(&self) -> f32 {
        self.h - self.box_rect().1 + BOX_FADE
    }

    /// The screen y of the thread's top.
    fn top(&self) -> f32 {
        TALK_TOP - if self.scroll.scrolls() { self.scroll.offset() } else { 0.0 }
    }

    /// The conversation with the room over and under it.
    fn content_height(&self) -> f32 {
        TALK_TOP + self.geom.end.max(self.thread.height) - GAP + self.foot()
    }

    /// Repaints the conversation's page, and the top when a bar comes or goes there.
    fn damage_page(&mut self, cx: &mut Cx<Self>) {
        self.check_bar(cx);
        let a = self.area();
        self.damage(cx, a);
    }

    /// The conversation shown.
    fn talk_scroll(&self) -> &Scroll {
        self.peek.as_ref().map_or(&self.scroll, |p| &p.scroll)
    }

    /// The conversation scrolled, or is on its way: what is there moves. Docked, the chat
    /// is no window and is painted again.
    fn damage_scrolled(&mut self, cx: &mut Cx<Self>) {
        let Some(id) = self.id else { return };
        if self.under_top() != self.barred || self.place == Place::Docked {
            return self.damage_page(cx);
        }
        cx.mark_scroll(id, self.area(), self.talk_scroll());
    }

    /// Whether the conversation is under the top.
    fn under_top(&self) -> bool {
        !self.listing() && self.talk_scroll().offset() > TALK_TOP - top::H
    }

    fn check_bar(&mut self, cx: &mut Cx<Self>) {
        let on = self.under_top();
        if on != self.barred {
            self.barred = on;
            self.damage(cx, (0.0, 0.0, self.w, top::H));
        }
    }

    /// Lays everything out for the card's size.
    fn layout(&mut self) {
        let w = self.content_w();
        self.layout_strip();
        self.composer_h = self.composer.style.row_h();
        let c = self.composer_rect();
        self.composer.set_rect((c.0, 0.0, c.2, 400.0), &self.text);
        self.composer_h = self.composer.height(1).min(self.most_input());
        let r = self.composer_rect();
        self.composer.set_rect(r, &self.text);
        self.thread.update(&self.text, &self.conv.rows, w, &self.open, 0);
        self.relayout_live(true);
        self.fit_scroll(true);
    }

    fn most_input(&self) -> f32 {
        INPUT_LINES as f32 * self.composer.style.row_h()
    }

    /// The composer grew or shrank: the conversation moves.
    fn check_composer(&mut self, cx: &mut Cx<Self>) {
        let h = self.composer.height(1).min(self.most_input());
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
            if !q.files.is_empty() {
                y += Files::message(&q.files, w * 0.82, true).height + if q.text.is_empty() { GAP } else { attachments::GAP };
            }
            if !q.text.is_empty() {
                let lines = view::wrap(&self.text, &q.text, view::SIZE, w * 0.82 - 2.0 * BUBBLE.0);
                y += lines.len() as f32 * lite_ui::theme::line(view::LH) + 2.0 * BUBBLE.1 + GAP;
            }
        }
        g.fold = y;
        if !live.thinking.trim().is_empty() {
            y += chat::FOLD_H;
            if live.fold_open {
                live.fold_lines = view::wrap(&self.text, &live.thinking, chat::FOLD_TEXT, chat::fold_text_w(w));
                y += chat::fold_body_height(live.fold_lines.len());
            }
            y += FOLD_GAP;
        }
        g.answer = y;
        // The answer: what is finished is laid out once, the rest every frame.
        let cut = stable_cut(&live.text);
        if full || cut != live.stable_at {
            live.stable_at = cut;
            live.stable = if cut > 0 { view::md_layout(&self.text, &live.text[..cut], w) } else { Md::default() };
        }
        let tail = &live.text[live.stable_at..];
        live.tail = if tail.trim().is_empty() { Md::default() } else { view::md_layout(&self.text, tail, w) };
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
                // Close and Full screen at the left of the top (lite-ui's chrome).
                cx.set_window_controls(id, Some(top::CY));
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
        // At the side as in a window: the assistant's own tones.
        cx.set_tint(id, Some(OWN));
        self.id = Some(id);
        self.place = place;
        self.chats.nav.reset();
        self.chats.nav.settle();
        self.load_chats();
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
        self.top.bar.close_menu();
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
        let st = ai::Status {
            open: self.shown(),
            busy: self.live.is_some(),
            failed: self.failed,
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
        if text.is_empty() && self.attached.is_empty() {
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
        let files = std::mem::take(&mut self.attached);
        self.layout_strip();
        self.check_composer(cx);
        self.ask_with(cx, text, files);
    }

    /// Sends `text`: a new turn, or a message for the running one.
    fn ask_text(&mut self, cx: &mut Cx<Self>, text: String) {
        self.ask_with(cx, text, Vec::new());
    }

    /// [`Chat::ask_text`] with files.
    fn ask_with(&mut self, cx: &mut Cx<Self>, text: String, files: Vec<PathBuf>) {
        // Settings › Assistant may have changed the service since.
        if self.live.is_none() && self.conf.reload() {
            self.update_link();
        }
        if !self.conf.ready() {
            self.open_settings(cx);
            return;
        }
        self.follow = true;
        self.far.changed();
        if let Some(live) = self.live.as_mut() {
            // Steering: the model reads it before its next step.
            let steer = Steer { text, files };
            live.queued.push(steer.clone());
            if let Ok(mut q) = self.steer.lock() {
                q.push_back(steer);
            }
            self.relayout_live(false);
            self.fit_scroll(true);
            self.damage_all(cx);
            return;
        }
        self.conv.rows.push(user_row(&text, &files));
        self.conv.save();
        self.remember_current();
        self.start_turn(text, files);
        let from = self.conv.rows.len() - 1;
        self.thread.update(&self.text, &self.conv.rows, self.content_w(), &self.open, from);
        self.relayout_live(true);
        self.fit_scroll(true);
        self.damage_all(cx);
        self.update_link();
    }

    fn start_turn(&mut self, text: String, files: Vec<PathBuf>) {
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
            allowed: self.conv.allowed.clone(),
            text,
            files,
            context: match std::mem::take(&mut self.note) {
                n if n.is_empty() => context_block(),
                n => format!("{}\n\n{n}", context_block()),
            },
            screen: self.rules.clone(),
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
            self.far.flows();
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
        let late: Vec<Steer> = self.steer.lock().map(|mut q| q.drain(..).collect()).unwrap_or_default();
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
        // (Where the thread is the chat's face, the thread says it.)
        let mine = std::env::var_os("LITE_CHAT_ON").is_none_or(|h| h.is_empty());
        if mine && end.error.is_none() && !end.stopped && !end.reply.trim().is_empty() && self.voice.speak_reply(spoken, end.asked_aloud, end.reply.trim()) {
            // Heard, not read: the panel stays as it was.
        } else if spoken && !self.shown() {
            self.show(cx);
        }
        if let Some(call) = end.parked {
            self.parked = Some((self.conv.id.clone(), Instant::now(), call));
        }
        self.conv.log = end.log;
        self.conv.apps = end.apps;
        self.conv.allowed = end.allowed.clone();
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
                self.conv.rows.push(user_row(&q.text, &q.files));
            }
            self.conv.save();
            let text = late.iter().map(|q| q.text.as_str()).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n\n");
            self.start_turn(text, late.iter().flat_map(|q| q.files.clone()).collect());
            self.thread.update(&self.text, &self.conv.rows, self.content_w(), &self.open, self.conv.rows.len() - late.len());
            self.relayout_live(true);
            self.fit_scroll(true);
        }
        self.update_link();
    }

    fn remember_current(&mut self) {
        self.load_chats();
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
        match &ev {
            Ev::Step(_) | Ev::Delta(_) | Ev::LiveReset => self.far.flows(),
            Ev::Thinking(_) | Ev::Reap(_) | Ev::Models(_) => {}
            _ => self.far.changed(),
        }
        match ev {
            Ev::Far(far) => self.far_event(cx, far),
            Ev::Step(s) => {
                if let Some(l) = self.live.as_mut() {
                    if l.step != s {
                        l.step = s;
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
                // Bookkeeping tools are not shown; a picture is what was asked for.
                let action = rec["action"].as_str().unwrap_or("");
                if agent::tools::BUILTINS.contains(&action) && action != agent::tools::GENERATE_IMAGE {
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
                    let taken: Vec<Steer> = l.queued.drain(..n).collect();
                    let from = self.conv.rows.len();
                    for q in taken {
                        self.conv.rows.push(user_row(&q.text, &q.files));
                    }
                    self.rows_changed(cx, from);
                }
            }
            Ev::ThinkUnsupported => {
                self.no_extras.insert(self.extras_key());
                self.relayout_top(cx);
                self.update_link();
            }
            Ev::Done(end) => self.finish(cx, *end),
            Ev::Title(id, title) => {
                if self.conv.id == id {
                    self.conv.title = title;
                    self.conv.save();
                } else if let Some(mut c) = store::load(&id) {
                    c.title = title;
                    c.save();
                }
                self.load_chats();
                self.damage_all(cx);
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
                self.far.changed();
                if std::mem::take(&mut self.menu_wanted) && self.shown() {
                    self.open_model_menu(cx);
                }
            }
            Ev::Reap(at) => self.reap_at = at,
        }
    }

    /// Rows from `from` on are new or changed.
    fn rows_changed(&mut self, cx: &mut Cx<Self>, from: usize) {
        self.far.changed();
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
        let field = self.ask_field.text().to_string();
        self.answer_with(cx, row, option, i, field);
    }

    /// [`Chat::answer`] with what was written in the card's field.
    fn answer_with(&mut self, cx: &mut Cx<Self>, row: usize, option: bool, i: usize, field: String) {
        let Some(live) = self.live.as_ref() else { return };
        let Some((arow, id)) = live.ask.filter(|a| a.0 == row) else { return };
        let look = view::ask_look(&self.conv.rows[arow].data);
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

    // ---------- the chat on a phone ----------

    fn far_event(&mut self, cx: &mut Cx<Self>, ev: far::Far) {
        let (id, v) = match ev {
            far::Far::Here(id, s) => return self.far.come(id, s),
            far::Far::Gone(id) => return self.far.go(id),
            far::Far::Says(id, v) => (id, v),
        };
        let word = |k: &str| v[k].as_str().unwrap_or("");
        let view = self.far.view(id).map(str::to_string);
        let here = view.as_deref() == Some(self.conv.id.as_str());
        match word("do") {
            "chats" => {
                if self.live.is_none() {
                    self.conf.reload();
                }
                self.load_chats();
                self.far.forget_chats(id);
            }
            "open" => self.far.look(id, word("id")),
            "ask" => {
                let files: Vec<PathBuf> = v["files"].as_array().into_iter().flatten().filter_map(|f| f.as_str()).map(PathBuf::from).filter(|p| p.is_absolute() && p.is_file()).collect();
                let text = word("text").trim().to_string();
                if text.is_empty() && files.is_empty() {
                    return;
                }
                if self.live.is_none() {
                    self.conf.reload();
                }
                if !self.conf.ready() {
                    return self.far.no(id, "setup");
                }
                let blank = view.as_deref().unwrap_or("").is_empty();
                if !here || (blank && !self.conv.is_empty()) {
                    // The turn that runs is not stopped for a question from far.
                    if self.live.is_some() {
                        return self.far.no(id, "busy");
                    }
                    match view.as_deref() {
                        Some(chat) if !blank => self.open_chat(cx, chat),
                        _ => self.new_chat(cx),
                    }
                    if !blank && view.as_deref() != Some(self.conv.id.as_str()) {
                        return self.far.no(id, "gone");
                    }
                }
                self.note = word("note").trim().to_string();
                self.rules = word("rules").trim().to_string();
                self.ask_with(cx, text, files);
                self.note.clear();
                self.far.look(id, &self.conv.id);
            }
            "stop" if here => self.stop(cx),
            "answer" if here => self.far_answer(cx, &v),
            // The chat at work is not deleted from far.
            "delete" if self.live.is_some() && self.conv.id == word("id") => self.far.no(id, "busy"),
            "delete" => self.delete_chat(cx, word("id")),
            "rename" if !word("title").trim().is_empty() => {
                let title: String = word("title").trim().chars().take(120).collect();
                store::rename(word("id"), &title);
                if self.conv.id == word("id") {
                    self.conv.title = title;
                }
                self.load_chats();
                self.far.changed();
                self.damage_all(cx);
            }
            "models" if self.models.is_empty() && self.models_cancel.is_none() => self.fetch_models(),
            "models" => self.far.forget_chats(id),
            "model" if !word("name").is_empty() => {
                self.conf.set_model(word("name"));
                self.update_link();
                self.far.changed();
            }
            _ => {}
        }
    }

    /// A card answered on a phone. (lite-phone checked that who holds it said so.)
    fn far_answer(&mut self, cx: &mut Cx<Self>, v: &serde_json::Value) {
        let Some((row, _)) = self.live.as_ref().and_then(|l| l.ask).filter(|a| v["ask"].as_u64() == Some(a.1)) else { return };
        let look = view::ask_look(&self.conv.rows[row].data);
        let i = v["i"].as_u64().unwrap_or(u64::MAX) as usize;
        let (option, i) = match (look.kind.as_str(), v["choice"].as_str().unwrap_or("")) {
            ("approval" | "plan", "no") => (false, 0),
            // (A yes is for what was read there: the numbers start again with every turn.)
            ("approval", "yes") if v["code"].as_str() != Some(look.code.as_str()) => return,
            ("approval" | "plan", "yes") => (false, 2),
            ("plan", "changes") => (false, 1),
            ("question" | "choice", "option") if look.options.get(i).is_some_and(|o| o.2) => (true, i),
            ("choice", "text") => (false, 0),
            ("question", "text") if look.field => (false, 0),
            _ => return,
        };
        self.answer_with(cx, row, option, i, v["text"].as_str().unwrap_or("").to_string());
    }

    fn tell_far(&mut self) {
        if self.far.due().is_none_or(|t| t > Instant::now()) {
            return;
        }
        let step = self.step_label();
        let now = self.live.as_ref().map(|l| far::Now { step, text: &l.text, queued: l.queued.iter().map(|q| q.text.clone()).collect() });
        self.far.tell(&self.conv, now, &self.chats.entries, far::Who { name: &self.conf.name, ready: self.conf.ready(), model: self.conf.model.trim(), models: &self.models, note: self.models_note.as_deref().filter(|_| self.models.is_empty() && self.models_cancel.is_none()).unwrap_or("") });
    }

    // ---------- chats ----------

    fn new_chat(&mut self, cx: &mut Cx<Self>) {
        self.peek = None;
        self.chats.nav.reset();
        if self.live.is_some() {
            self.after = Some(After::New);
            return self.stop(cx);
        }
        self.conv = Conversation::default();
        self.forget_pictures();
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
        self.peek = None;
        self.forget_pictures();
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
        self.top.bar.close_menu();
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
                let r = self.place_toast();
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

    // ---------- the list of chats ----------

    /// Reads the list again and lays it out.
    fn load_chats(&mut self) {
        self.far.changed();
        self.chats.entries = store::list();
        self.layout_chats();
    }

    /// Places the days and the chats the search leaves.
    fn layout_chats(&mut self) {
        use chrono::{Duration as Days, Local, TimeZone};
        let words = self.chats.find.text().trim().to_lowercase();
        let today = Local::now().date_naive();
        let day = |at: u64| match Local.timestamp_opt(at as i64, 0).single().map(|d| d.date_naive()) {
            Some(d) if d >= today => "lite.chat.day.today",
            Some(d) if d >= today - Days::days(1) => "lite.chat.day.yesterday",
            Some(d) if d > today - Days::days(7) => "lite.chat.day.week",
            _ => "lite.chat.day.earlier",
        };
        let row = lite_ui::theme::line(parts::ROW_TWO);
        let l = &mut self.chats;
        l.days.clear();
        l.rows.clear();
        let mut y = 0.0;
        for (i, e) in l.entries.iter().enumerate() {
            let hit = |s: &str| s.to_lowercase().contains(&words);
            if !words.is_empty() && !hit(&e.title) && !hit(&e.preview) && !e.apps.iter().any(|a| hit(a)) {
                continue;
            }
            let d = day(e.updated);
            if l.days.last().is_none_or(|(_, last)| *last != d) {
                l.days.push((y, d));
                y += DAY_H;
            }
            l.rows.push((y, i));
            y += row;
        }
        let shown = self.peek.as_ref().map_or(&self.conv.id, |p| &p.conv.id);
        let l = &mut self.chats;
        let chosen = l.rows.iter().find(|(_, i)| l.entries[*i].id == *shown).map(|(y, _)| (*y, *y + row));
        let w = if self.place == Place::Window && self.w > chrome::NARROW { SIDE } else { self.w };
        l.column.place((0.0, LIST_TOP, w, (self.h - LIST_TOP).max(0.0)), y + 12.0, chosen);
    }

    fn find_rect(&self) -> R {
        if self.split() {
            FIND
        } else {
            (FIND.0, FIND.1, self.w - 2.0 * FIND.0, FIND.3)
        }
    }

    /// The list: over the chat where it does not stand beside it, the keys in its search.
    fn open_history(&mut self, cx: &mut Cx<Self>) {
        self.menu = None;
        self.form = None;
        self.load_chats();
        if self.split() {
            self.focus_find(cx, true);
        } else {
            self.chats.nav.show(Pane::List);
        }
        self.fx.reset();
        self.relayout_top(cx);
        self.damage_all(cx);
    }

    fn close_list(&mut self, cx: &mut Cx<Self>) {
        self.chats.nav.back();
        self.focus_find(cx, false);
        if !self.chats.find.is_empty() {
            self.chats.find.set("");
            self.layout_chats();
        }
        self.fx.reset();
        self.relayout_top(cx);
        self.damage_all(cx);
    }

    fn focus_find(&mut self, cx: &mut Cx<Self>, on: bool) {
        self.chats.find.focused = on;
        self.composer.focused = !on && !self.ask_focus && self.has_keyboard;
        let (f, c) = (self.find_rect(), self.box_rect());
        self.damage(cx, inflate(f, 2.0));
        self.damage(cx, c);
    }

    fn searched(&mut self, cx: &mut Cx<Self>) {
        self.chats.column.reset();
        self.layout_chats();
        self.damage_list(cx);
    }

    fn list_scrolled(&self, cx: &mut Cx<Self>) {
        match self.id {
            Some(id) if self.place == Place::Window => self.chats.column.mark(cx, id),
            _ => self.damage_list(cx),
        }
    }

    fn damage_list(&self, cx: &mut Cx<Self>) {
        let a = self.chats.column.area();
        self.damage(cx, (0.0, 0.0, a.2, self.h));
    }

    /// Opens chat `i` of the list. While the assistant works in the open one, the other
    /// is only read, with a button that goes on with it.
    fn choose(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some(id) = self.chats.entries.get(i).map(|e| e.id.clone()) else { return };
        self.chats.nav.back();
        self.chats.find.focused = false;
        self.fx.reset();
        if id == self.conv.id {
            self.peek = None;
        } else if self.live.is_some() {
            let Some(conv) = store::load(&id) else { return };
            self.peek = Some(Peek { conv, thread: Thread::default(), open: Open::default(), scroll: Scroll::default() });
            self.layout_peek();
        } else {
            self.open_chat(cx, &id);
        }
        self.composer.focused = self.has_keyboard;
        self.layout_chats();
        self.relayout_top(cx);
        self.check_bar(cx);
        self.damage_all(cx);
    }

    fn layout_peek(&mut self) {
        let (w, h) = (self.content_w(), self.h);
        let foot = 2.0 * BOX_PAD + PILL_H + BOX_FADE;
        if let Some(p) = self.peek.as_mut() {
            p.thread.update(&self.text, &p.conv.rows, w, &p.open, 0);
            p.scroll.layout(TALK_TOP + p.thread.height - GAP + foot, h);
        }
    }

    fn ask_delete(&mut self, cx: &mut Cx<Self>, id: String) {
        let mut c = Confirm::new(t("lite.chat.delete_confirm").to_string(), t("lite.chat.delete"), t("lite.chat.cancel"), true);
        c.layout(&self.text, self.w, self.h);
        self.confirm = Some((id, c));
        self.fx.reset();
        self.damage_all(cx);
    }

    fn delete_chat(&mut self, cx: &mut Cx<Self>, id: &str) {
        store::delete(id);
        self.confirm = None;
        if self.peek.as_ref().is_some_and(|p| p.conv.id == id) {
            self.peek = None;
        }
        if self.conv.id == id {
            if self.live.is_some() {
                self.after = Some(After::New);
                self.stop(cx);
            } else {
                let listing = self.listing();
                self.new_chat(cx);
                if listing {
                    self.chats.nav.show(Pane::List);
                    self.chats.nav.settle();
                }
            }
        }
        self.load_chats();
        self.notice(cx, t("lite.chat.deleted"));
        self.relayout_top(cx);
        self.damage_all(cx);
    }

    /// The pictures of the chat that was open go.
    fn forget_pictures(&mut self) {
        if self.pictures.is_some() {
            self.pictures = Backdrops::new().ok();
        }
    }

    // ---------- the top ----------

    /// What the top has. At the side it has no window controls of the runtime: Close and
    /// the button that takes it out into a window are its own, at their places.
    fn fill(&self) -> Fill<'static, Hit> {
        let window = self.place == Place::Window;
        let new = Some((Hit::New, "ui/plus", t("lite.chat.new_chat")));
        if self.listing() {
            return Fill { back: Some((Hit::Back, t("lite.chat.back"))), new, ..Fill::default() };
        }
        let on = self.think_ok() && self.conf.think;
        let think = Action::named(Hit::Think, if on { "ui/brain" } else { "ui/brain-off" }, t("lite.chat.thinking")).active(on).disabled(!self.think_ok());
        let history = Action::named(Hit::History, "ui/history", t("lite.chat.history"));
        let mut actions = Vec::with_capacity(5);
        if window {
            actions.push(think);
            if !self.split() {
                actions.push(history.in_menu());
            }
            actions.push(Action::named(Hit::Detach, "ui/window", t("lite.chat.dock")).in_menu());
        } else {
            actions.push(history);
            actions.push(think.in_menu());
            actions.push(Action::named(Hit::Settings, "ui/settings", t("lite.chat.settings")).in_menu());
        }
        if !self.conv.id.is_empty() {
            actions.push(Action::named(Hit::DeleteChat, "ui/trash", t("lite.chat.delete_chat")).in_menu());
        }
        Fill { actions, settings: window.then(|| (Hit::Settings, t("lite.chat.settings"))), new, ..Fill::default() }
    }

    fn layout_top(&mut self) {
        let fill = self.fill();
        self.top.layout(&self.text, self.w, &fill);
    }

    fn relayout_top(&mut self, cx: &mut Cx<Self>) {
        self.layout_top();
        self.damage(cx, (0.0, 0.0, self.w, top::H));
    }

    // ---------- files ----------

    /// Chooses files for the next message.
    fn attach(&mut self, cx: &mut Cx<Self>) {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
        let mut fc = FileChooser::open(Options::open(true).title(t("lite.chat.attach")).start(home));
        fc.layout(&self.text, self.w, self.h);
        self.menu = None;
        self.top.bar.close_menu();
        self.fx.reset();
        self.chooser = Some(fc);
        self.damage_all(cx);
    }

    fn chooser_event(&mut self, cx: &mut Cx<Self>, ev: ChooserEvent) {
        match ev {
            ChooserEvent::None => {}
            ChooserEvent::Repaint(Some(r)) => self.damage(cx, r),
            ChooserEvent::Repaint(None) => self.damage_all(cx),
            ChooserEvent::Cancel => {
                self.chooser = None;
                self.damage_all(cx);
            }
            ChooserEvent::Chosen(paths) => {
                self.chooser = None;
                for p in paths {
                    if !self.attached.contains(&p) {
                        self.attached.push(p);
                    }
                }
                self.layout_strip();
                self.composer.focused = self.has_keyboard;
                self.check_composer(cx);
                self.damage_all(cx);
            }
        }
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
                ai::send("ai state error");
            }
            voice::Outcome::Download(p) => {
                if self.shown() {
                    let msg = i18n::tf("common.downloadingModel", &[("model", "Vosk"), ("percent", &p.to_string())]);
                    self.notice(cx, &msg);
                }
            }
        }
    }

    /// Where a notice shows: over the box one writes in.
    fn place_toast(&mut self) -> R {
        let (a, h) = (self.area(), self.box_rect().1 + 10.0);
        self.toast.place_in(&self.text, (a.0, 0.0, a.2, h))
    }

    fn notice(&mut self, cx: &mut Cx<Self>, msg: &str) {
        self.toast.show(msg.to_string(), false);
        let r = self.place_toast();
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
        self.relayout_top(cx);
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
            Hit::Back => self.close_list(cx),
            Hit::More => {
                let fill = self.fill();
                let r = self.top.toggle_menu(&self.text, &fill, (self.w, self.h));
                if let Some(r) = r {
                    self.damage(cx, inflate(r, 30.0));
                }
                self.damage(cx, (0.0, 0.0, self.w, top::H));
            }
            Hit::MoreRow(i) => {
                let fill = self.fill();
                let what = self.top.menu_action(&fill, i as usize);
                self.top.bar.close_menu();
                self.fx.reset();
                self.damage_all(cx);
                if let Some(h) = what {
                    self.press(cx, h);
                }
            }
            Hit::DeleteChat => {
                let id = self.conv.id.clone();
                if !id.is_empty() {
                    self.ask_delete(cx, id);
                }
            }
            Hit::Attach => self.attach(cx),
            Hit::Attached(i) => {
                if let Some(p) = self.strip.path(i as usize) {
                    lite_core::open::later(p.to_string_lossy());
                }
            }
            Hit::Unattach(i) => {
                if (i as usize) < self.attached.len() {
                    self.attached.remove(i as usize);
                    self.layout_strip();
                    self.fx.reset();
                    self.check_composer(cx);
                    self.damage_all(cx);
                }
            }
            Hit::File(row, i) => {
                if let Some(p) = self.conv.rows.get(row as usize).and_then(|r| attach::paths(&r.data).into_iter().nth(i as usize)) {
                    lite_core::open::later(p.to_string_lossy());
                }
            }
            Hit::Search => self.focus_find(cx, true),
            Hit::SearchClear => {
                self.chats.find.set("");
                self.searched(cx);
            }
            Hit::Chat(i) => self.choose(cx, i as usize),
            Hit::Trash(i) => {
                if let Some(id) = self.chats.entries.get(i as usize).map(|e| e.id.clone()) {
                    self.ask_delete(cx, id);
                }
            }
            Hit::Continue => {
                if let Some(id) = self.peek.take().map(|p| p.conv.id) {
                    self.open_chat(cx, &id);
                    self.layout_chats();
                    self.relayout_top(cx);
                    self.damage_all(cx);
                    self.notice(cx, t("lite.chat.resumed"));
                }
            }
            Hit::Play(row) => {
                // The player of the Music app: plays, or stops for a moment.
                let app = self.conv.rows.get(row as usize).and_then(|r| r.data["app"].as_str()).unwrap_or("");
                if app != "lite-music" || !lite_core::bus::send("lite-music-player", "toggle") {
                    self.press(cx, Hit::Open(row));
                }
            }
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
                self.damage_page(cx);
            }
            Hit::StepOf(row) => {
                let row = row as usize;
                self.open.toggle(true, row);
                self.thread.update(&self.text, &self.conv.rows, self.content_w(), &self.open, row);
                self.relayout_live(false);
                self.follow = false;
                self.fit_scroll(false);
                self.damage_page(cx);
            }
            Hit::HistoryFold(row) | Hit::HistoryStepOf(row) => {
                if let Some(p) = self.peek.as_mut() {
                    p.open.toggle(matches!(hit, Hit::HistoryStepOf(_)), row as usize);
                }
                self.layout_peek();
                self.damage_page(cx);
            }
            Hit::Open(row) if self.conv.rows.get(row as usize).is_some_and(|r| r.data["drawn"].is_array()) => {
                if let Some(p) = self.conv.rows.get(row as usize).and_then(|r| r.data["picture"].as_str()) {
                    lite_core::open::later(p);
                }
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
                self.chats.find.focused = false;
                self.damage_all(cx);
            }
            Hit::MenuRow(i) => {
                if let Some(m) = self.models.get(i as usize).cloned() {
                    self.conf.set_model(&m);
                    self.update_link();
                }
                self.menu = None;
                self.damage_all(cx);
            }
            Hit::Form(_) | Hit::Block | Hit::Composer | Hit::Side => {}
            Hit::ConfirmOk => {
                if let Some(id) = self.confirm.as_ref().map(|c| c.0.clone()) {
                    self.delete_chat(cx, &id);
                }
            }
            Hit::ConfirmCancel => {
                self.confirm = None;
                self.damage_all(cx);
            }
        }
    }

    /// Opens a link with its app, or copies it when nothing can open it.
    fn open_link(&mut self, cx: &mut Cx<Self>, url: String) {
        let ok = lite_core::open::scheme(&url).is_some_and(|s| ["http", "https", "mailto"].contains(&s.as_str()));
        if !(ok && lite_core::open::target(&url)) {
            if let Some(c) = self.clip.as_mut() {
                c.set(url);
            }
            self.notice(cx, t("lite.chat.link_copied"));
        }
    }

    // ---------- commands ----------

    /// Shows the chat on the thread, which stands in for the window. False: it has a
    /// window as usual.
    fn on_thread(&mut self, cx: &mut Cx<Self>, cmd: &ai::Cmd) -> bool {
        use ai::Cmd;
        let Some(home) = std::env::var_os("LITE_CHAT_ON").and_then(|h| h.into_string().ok()).filter(|h| !h.is_empty()) else { return false };
        let say = |what: &str| lite_core::bus::send_or_start(&home, what);
        match cmd {
            Cmd::Show | Cmd::Toggle | Cmd::New => say("ask"),
            Cmd::History => say("chats"),
            Cmd::Hide => {}
            Cmd::Listen => say("listen"),
            Cmd::Ask(text) => {
                self.ask_text(cx, text.clone());
                say(&format!("chat {}", self.conv.id));
            }
            _ => return false,
        }
        true
    }

    fn command(&mut self, cx: &mut Cx<Self>, cmd: ai::Cmd) {
        use ai::Cmd;
        if self.on_thread(cx, &cmd) {
            return;
        }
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
                    ai::send("ai state error");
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
        let (x, w) = self.column();
        (x - 6.0, self.top() + self.geom.pending, w + 12.0, h)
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
            Step::Drawing(p) if *p > 0.0 => format!("{} {:.0}%", t("step.renderingImage"), p * 100.0),
            Step::Drawing(_) => t("step.renderingImage").to_string(),
            Step::Waiting => t("lite.chat.step.waiting").to_string(),
        }
    }

    fn paint_card(&mut self, cv: &mut Canvas) {
        let (w, h) = (self.w, self.h);
        lite_ui::glass::fill_window(cv, c("palette.panel"));
        std::mem::swap(&mut self.hits, &mut self.prev_hits);
        self.hits.clear();
        if self.split() {
            self.paint_talk(cv);
            self.paint_side(cv, true);
        } else {
            match self.chats.nav.frame(w) {
                Frame::Still(Pane::Chat) => self.paint_talk(cv),
                Frame::Still(Pane::List) => self.paint_side(cv, false),
                Frame::Slide { dx, .. } => {
                    self.paint_talk(cv);
                    panes::edge(cv, (0.0, 0.0, w, h), dx);
                    cv.shifted(dx, 0.0, |cv| {
                        fill_rect(cv, 0.0, 0.0, w, h, c("palette.panel"));
                        self.paint_side(cv, false);
                    });
                    self.hits.clear();
                }
            }
        }
        // What scrolled under the top cannot be pressed there.
        for (r, hit) in &mut self.hits {
            if hit.zone() == Zone::Thread {
                let cut = (top::H - r.1).clamp(0.0, r.3);
                r.1 += cut;
                r.3 -= cut;
            }
        }
        self.paint_top(cv);
        if let Some(m) = &self.menu {
            let fx = &self.fx;
            m.paint(cv, &mut self.text, |i| fx.get(Hit::MenuRow(i as u16)));
            for i in 0..m.items.len() {
                if let Some(r) = m.row_rect(i) {
                    self.hits.push((r, Hit::MenuRow(i as u16)));
                }
            }
        }
        if let Some((_, conf)) = &self.confirm {
            let fx = &self.fx;
            conf.paint(cv, &mut self.text, (0.0, 0.0, w, h), [fx.get(Hit::ConfirmCancel), fx.get(Hit::ConfirmOk)]);
            self.hits.push((conf.card, Hit::Block));
            self.hits.push((conf.cancel_r, Hit::ConfirmCancel));
            self.hits.push((conf.ok_r, Hit::ConfirmOk));
        }
        if let Some(f) = &self.form {
            let fx = &self.fx;
            f.paint(cv, &mut self.text, (0.0, 0.0, w, h), |p| fx.get(Hit::Form(p)));
            for (r, p) in f.parts() {
                self.hits.push((r, Hit::Form(p)));
            }
        }
        if let Some(fc) = &mut self.chooser {
            fc.paint(cv, &mut self.text);
        }
        if self.toast.shown() {
            self.place_toast();
            self.toast.paint(cv, &mut self.text);
        }
    }

    fn paint_top(&mut self, cv: &mut Canvas) {
        let fill = self.fill();
        let fx = &self.fx;
        self.hits.extend(self.top.hits().map(|(r, k)| (r, k.unwrap_or(Hit::More))));
        let shown = self.peek.as_ref().map_or(&self.conv, |p| &p.conv);
        let title = match shown.shown_title() {
            s if s.is_empty() => t("lite.chat.title").to_string(),
            s => s,
        };
        if cv.visible(0.0, 0.0, self.w, top::H) {
            self.barred = self.under_top();
        }
        self.top.paint(cv, &mut self.text, &fill, Some(Mini { picture: None, title: &title }), self.barred, |h| fx.get(h), fx.get(Hit::More));
        if self.place == Place::Docked {
            // Its own controls, where a window has them.
            for (x, hit, icon) in [(8.0, Hit::Close, "ui/close"), (46.0, Hit::Detach, "ui/window")] {
                let r = (x, top::CY - 17.0, 34.0, 34.0);
                IconButton::new(icon).paint(cv, r, fx.get(hit));
                self.hits.push((r, hit));
            }
        }
        if self.w <= chrome::NARROW && (self.place == Place::Docked || self.listing()) {
            // The name of the page, between the controls and the actions.
            let left = chrome::inset(self.w) + 6.0 + if self.listing() { 40.0 } else { 0.0 };
            let right = self.top.hits().map(|(r, _)| r.0).filter(|x| *x > left).fold(self.w, f32::min);
            let title = if self.listing() { t("lite.chat.history") } else { &title };
            self.text.draw_fit(cv, title, left, lite_ui::text::baseline(0.0, top::H, 14.0), 14.0, Weight::Bold, c("palette.text"), right - left - 8.0);
        }
        if self.top.bar.menu_open() {
            self.top.paint_menu(cv, &mut self.text, &fill, |i| fx.get(Hit::MoreRow(i as u8)));
            self.hits.extend(self.top.bar.menu_rows().map(|(r, i)| (r, Hit::MoreRow(i as u8))));
        }
    }

    /// The conversation with the box one writes in, or a chat that is only read.
    fn paint_talk(&mut self, cv: &mut Canvas) {
        let a = self.area();
        if !cv.visible(a.0, a.1, a.2, a.3) {
            self.keep_hits(Zone::Thread);
            return self.keep_hits(Zone::Composer);
        }
        let deep = if self.place == Place::Docked { 190.0 } else { 260.0 };
        head::still_tone(cv, (a.0, 0.0, a.2, deep));
        if self.peek.is_some() {
            self.talk_scroll().pane(cv, a);
            return self.paint_peek(cv);
        }
        self.scroll.pane(cv, a);
        self.paint_conversation(cv);
        self.paint_composer(cv);
    }

    /// The list of chats: the search over it, the days, a row for each.
    fn paint_side(&mut self, cv: &mut Canvas, beside: bool) {
        let w = self.chats.column.area().2;
        if !cv.visible(0.0, 0.0, w, self.h) {
            return self.keep_hits(Zone::Side);
        }
        if beside {
            parts::side_ground(cv, (0.0, 0.0, w, self.h));
        } else {
            head::still_tone(cv, (0.0, 0.0, w, 190.0));
        }
        self.hits.push(((0.0, top::H, w, self.h - top::H), Hit::Side));
        let fr = self.find_rect();
        let fx = &self.fx;
        self.hits.push((fr, Hit::Search));
        let p = field::search_bar(cv, &mut self.text, fr, &self.chats.find, t("lite.chat.search"), fx.get(Hit::Search), fx.get(Hit::SearchClear));
        self.hits.extend(p.clear.map(|r| (r, Hit::SearchClear)));
        let l = &self.chats;
        let area = l.column.area();
        if l.rows.is_empty() {
            let none = if l.find.is_empty() { "lite.chat.no_chats" } else { "lite.chat.nothing_found" };
            self.text.draw_center(cv, t(none), w / 2.0, area.1 + 34.0, 13.5, Weight::Regular, c("palette.muted"));
            return;
        }
        let shown = self.peek.as_ref().map_or(&self.conv.id, |p| &p.conv.id);
        let row_h = lite_ui::theme::line(parts::ROW_TWO);
        let trash = |r: R| (r.0 + r.2 - 42.0, r.1 + (r.3 - 34.0) / 2.0, 34.0, 34.0);
        for (y, i) in &l.rows {
            let r = l.column.row(*y, row_h, parts::SIDE_PAD);
            if let Some(seen) = l.column.seen(r) {
                self.hits.push((seen, Hit::Chat(*i as u16)));
            }
            if let Some(seen) = l.column.seen(trash(r)) {
                self.hits.push((seen, Hit::Trash(*i as u16)));
            }
        }
        let text = &mut self.text;
        l.column.paint(cv, |cv| {
            for (y, day) in &l.days {
                let r = l.column.row(*y, DAY_H, parts::SIDE_PAD);
                if r.1 < area.1 + area.3 && r.1 + r.3 > area.1 {
                    text.draw(cv, t(day), r.0 + parts::ROW_PAD, lite_ui::text::baseline(r.1 + 12.0, 16.8, 12.0), 12.0, Weight::Regular, c("palette.muted"));
                }
            }
            for (y, i) in &l.rows {
                let r = l.column.row(*y, row_h, parts::SIDE_PAD);
                if r.1 >= area.1 + area.3 || r.1 + r.3 <= area.1 {
                    continue;
                }
                let e = &l.entries[*i];
                let on = e.id == *shown;
                let bin = fx.get(Hit::Trash(*i as u16));
                let hover = fx.get(Hit::Chat(*i as u16)).max(bin);
                data::row_ground(cv, r, on, hover);
                // The bin comes with the pointer.
                let room = r.2 - 2.0 * parts::ROW_PAD - if hover > 0.0 { 32.0 } else { 0.0 };
                let title = if e.title.is_empty() { t("lite.chat.title") } else { &e.title };
                parts::row_text(cv, text, r, r.0 + parts::ROW_PAD, room, title, &e.small(), on);
                if hover > 0.0 {
                    IconButton::new("ui/trash").size(17.0).color(lite_ui::color::fade(c("palette.muted"), hover)).paint(cv, trash(r), bin);
                }
            }
        });
    }

    fn paint_composer(&mut self, cv: &mut Canvas) {
        let a = self.area();
        let b = self.box_rect();
        let from = b.1 - BOX_REACH;
        still_foot(cv, (a.0, from, a.2, self.h - from));
        if !cv.visible(a.0, from, a.2, self.h - from) {
            return self.keep_hits(Zone::Composer);
        }
        fade_foot(cv, (a.0, b.1 - BOX_REACH, a.2, self.h - b.1 + BOX_REACH));
        lite_ui::canvas::soft_shadow(cv, (b.0, b.1, b.2, b.3, BOX_R), 18.0, 8.0, lite_ui::color::rgba(0, 0, 0, 0.11));
        lite_ui::canvas::fill_rrect(cv, b.0, b.1, b.2, b.3, BOX_R, c("palette.tone"));
        self.hits.push((b, Hit::Composer));
        self.composer.paint(cv, &mut self.text, t("lite.chat.placeholder"));
        if !self.strip.is_empty() {
            let at = (b.0 + BOX_TEXT.0, b.1 + BOX_TEXT.1);
            let fx = &self.fx;
            let thumbs = self.thumbs.as_mut().map(RefCell::new);
            let thumb = |w: &Want| thumbs.as_ref()?.borrow_mut().get(w);
            let remove = |i: usize| fx.get(Hit::Unattach(i as u16));
            self.strip.paint(cv, &mut self.text, at, &thumb, &|i| fx.get(Hit::Attached(i as u16)), Some(&remove));
            for (i, r) in self.strip.rects(at.0, at.1).enumerate() {
                self.hits.push((r, Hit::Attached(i as u16)));
                self.hits.push((attachments::remove_rect(r), Hit::Unattach(i as u16)));
            }
        }
        let ar = self.attach_rect();
        IconButton::new("ui/plus").paint(cv, ar, self.fx.get(Hit::Attach));
        self.hits.push((ar, Hit::Attach));
        // Send, or Stop while a turn runs.
        let sr = self.send_rect();
        let busy = self.live.is_some();
        let hit = if busy { Hit::Stop } else { Hit::Send };
        let icon = if busy { "ui/stop" } else { "ui/arrow-up" };
        IconButton::new(icon).key().paint(cv, sr, self.fx.get(hit));
        self.hits.push((sr, hit));
        // The model, and how full its window is once that matters.
        let mr = self.model_rect();
        let label = self.model_label().to_string();
        let muted = c("palette.muted");
        lite_ui::access::add(cv, mr, || lite_ui::access::Info::button(&i18n::tf("lite.chat.model_pick", &[("model", &label)])));
        lite_ui::widgets::highlight(cv, mr, mr.3 / 2.0, 0.06, self.fx.get(Hit::Model));
        let cy = mr.1 + mr.3 / 2.0;
        self.text.draw_fit(cv, &label, mr.0 + 8.0, (cy + 12.5 * 0.36).round(), 12.5, Weight::Regular, muted, mr.2 - 33.0);
        icons::chevron_down(cv, mr.0 + mr.2 - 13.0, cy, 16.0, muted);
        self.hits.push((mr, Hit::Model));
        let limit = self.conf.limit();
        let threshold = context::summary_threshold(limit);
        if self.used * 2 >= threshold {
            let frac = self.used as f32 / context::gauge_scale(limit).max(1) as f32;
            let tone = if frac >= 0.85 {
                Tone::Hot
            } else if self.used >= threshold {
                Tone::Warn
            } else {
                Tone::Normal
            };
            let (gx, gy) = self.gauge_center();
            chat::gauge(cv, gx, gy, 18.0, frac, tone);
        }
    }

    fn paint_conversation(&mut self, cv: &mut Canvas) {
        let a = self.area();
        let top = self.top();
        let (x, w) = self.column();
        let mut hits = std::mem::take(&mut self.hits);
        let label = self.step_label();
        if self.conv.rows.iter().all(|r| r.kind == Kind::Note) && self.live.is_none() {
            let body = (a.0, top::H, a.2, (self.box_rect().1 - top::H).max(0.0));
            if self.conf.ready() {
                self.empty.paint_in(cv, &mut self.text, body, "ui/message-circle", t("lite.chat.empty"), "");
            } else {
                let b = Button::new(t("lite.chat.configure"), ButtonKind::Primary);
                let bw = b.width(&self.text);
                let r = ((a.0 + (a.2 - bw) / 2.0).round(), (body.1 + body.3 / 2.0 - PILL_H / 2.0).round(), bw, PILL_H);
                b.paint(cv, &mut self.text, r, self.fx.get(Hit::Configure));
                hits.push((r, Hit::Configure));
            }
            self.hits = hits;
            return;
        }
        let fx = &self.fx;
        let hover = |h: Hit| fx.get(h);
        let field = self.live.as_ref().and_then(|l| l.ask).map(|(row, _)| (row, &self.ask_field, self.ask_focus && self.has_keyboard));
        let live = self.live.as_ref().filter(|_| self.geom.merged).map(|l| (label.as_str(), feedback::spinner_angle(l.spin_at.elapsed())));
        let pictures = self.pictures.as_mut().map(RefCell::new);
        let picture = |slot: u64, file: &Path, spec: &Spec| view::picture(&mut pictures.as_ref()?.borrow_mut(), slot, file, spec);
        let thumbs = self.thumbs.as_mut().map(RefCell::new);
        let thumb = |w: &Want| -> Option<Rc<Thumb>> { thumbs.as_ref()?.borrow_mut().get(w) };
        let p = PaintCx { rows: &self.conv.rows, x, top, clip: a, hover: &hover, hover_row: self.hover_row, field, live, picture: &picture, thumb: &thumb, inert: false };
        self.thread.paint(cv, &mut self.text, &p, &mut hits);
        if let Some(l) = &self.live {
            let g = self.geom;
            let line = lite_ui::theme::line(view::LH);
            // Messages typed while it works, waiting for the model.
            let mut y = top + g.queued;
            for q in &l.queued {
                if !q.files.is_empty() {
                    let files = Files::message(&q.files, w * 0.82, true);
                    files.paint(cv, &mut self.text, (x + w - w * 0.82, y), &thumb, &|_| 0.0, None);
                    y += files.height + if q.text.is_empty() { GAP } else { attachments::GAP };
                }
                let q = &q.text;
                if q.is_empty() {
                    continue;
                }
                let lines = view::wrap(&self.text, q, view::SIZE, w * 0.82 - 2.0 * BUBBLE.0);
                let widest = lines.iter().map(|&(s, e)| self.text.width(q[s..e].trim_end(), view::SIZE, Weight::Regular)).fold(0.0f32, f32::max);
                let bw = (widest + 2.0 * BUBBLE.0).ceil().clamp(44.0, (w * 0.82).max(44.0));
                let bh = lines.len() as f32 * line + 2.0 * BUBBLE.1;
                chat::bubble(cv, (x + w - bw, y, bw, bh), lite_ui::color::fade(c("chat.user_bubble"), 0.75));
                let mut ly = y + BUBBLE.1;
                for &(s, e) in &lines {
                    self.text.draw(cv, q[s..e].trim_end_matches('\n'), x + w - bw + BUBBLE.0, lite_ui::text::baseline(ly, line, view::SIZE), view::SIZE, Weight::Regular, c("chat.user_text"));
                    ly += line;
                }
                y += bh + GAP;
            }
            if !l.thinking.trim().is_empty() {
                let r = (x, top + g.fold, w, chat::FOLD_H);
                chat::fold_head(cv, &mut self.text, r, t("lite.chat.thinking"), l.fold_open, fx.get(Hit::Fold(u32::MAX)));
                hits.push((r, Hit::Fold(u32::MAX)));
                if l.fold_open {
                    let fh = chat::fold_body_height(l.fold_lines.len());
                    chat::fold_body(cv, &mut self.text, (x, r.1 + chat::FOLD_H, w, fh), &l.thinking, &l.fold_lines);
                }
            }
            if !l.text.trim().is_empty() {
                let by = top + g.answer;
                let clip = (a.1, a.1 + a.3);
                view::md_paint(cv, &mut self.text, &l.stable, x, by, w, clip, |r, li| hits.push((r, Hit::Link(u32::MAX, li))));
                let ty = by + if l.stable.lines.is_empty() { 0.0 } else { l.stable.height + STABLE_GAP };
                view::md_paint(cv, &mut self.text, &l.tail, x, ty, w, clip, |_, _| {});
                if l.stopping {
                    // Stopping: what came stays, dimmed.
                    fill_rect(cv, x, by, w, live_answer_h(l), lite_ui::color::fade(c("palette.panel"), 0.45));
                }
            }
            if l.ask.is_none() && !g.merged {
                let cy = top + g.pending + chat::PENDING_H / 2.0;
                let angle = feedback::spinner_angle(l.spin_at.elapsed());
                chat::pending(cv, &mut self.text, x, cy, w, &label, angle);
            }
        }
        self.hits = hits;
        if self.scroll.scrolls() {
            self.scroll.paint_bar(cv, a);
        }
    }

    /// A chat that is only read: nothing but its folds opens.
    fn paint_peek(&mut self, cv: &mut Canvas) {
        let a = self.area();
        let (x, _) = self.column();
        let mut hits = std::mem::take(&mut self.hits);
        let (fx, text) = (&self.fx, &mut self.text);
        let Some(pk) = &self.peek else { return };
        if pk.conv.is_empty() {
            text.draw_center(cv, t("lite.chat.no_messages"), a.0 + a.2 / 2.0, TALK_TOP + 30.0, 13.5, Weight::Regular, c("palette.muted"));
        }
        let own = |h: Hit| match h {
            Hit::Fold(r) => Some(Hit::HistoryFold(r)),
            Hit::StepOf(r) => Some(Hit::HistoryStepOf(r)),
            _ => None,
        };
        let hover = |h: Hit| own(h).map_or(0.0, |h| fx.get(h));
        let pictures = self.pictures.as_mut().map(RefCell::new);
        let picture = |slot: u64, file: &Path, spec: &Spec| view::picture(&mut pictures.as_ref()?.borrow_mut(), slot, file, spec);
        let thumbs = self.thumbs.as_mut().map(RefCell::new);
        let thumb = |w: &Want| -> Option<Rc<Thumb>> { thumbs.as_ref()?.borrow_mut().get(w) };
        let p = PaintCx { rows: &pk.conv.rows, x, top: TALK_TOP - pk.scroll.offset(), clip: a, hover: &hover, hover_row: None, field: None, live: None, picture: &picture, thumb: &thumb, inert: true };
        let mut found = Vec::new();
        pk.thread.paint(cv, text, &p, &mut found);
        hits.extend(found.into_iter().filter_map(|(r, h)| own(h).map(|h| (r, h))));
        if pk.scroll.scrolls() {
            pk.scroll.paint_bar(cv, a);
        }
        let foot = BOX_REACH + BOX_PAD + PILL_H;
        still_foot(cv, (a.0, self.h - foot, a.2, foot));
        fade_foot(cv, (a.0, self.h - foot, a.2, foot));
        let b = Button::new(t("lite.chat.continue"), ButtonKind::Primary);
        let bw = b.width(text);
        let r = ((a.0 + (a.2 - bw) / 2.0).round(), self.h - BOX_PAD - PILL_H, bw, PILL_H);
        b.paint(cv, text, r, fx.get(Hit::Continue));
        hits.push((r, Hit::Continue));
        self.hits = hits;
    }

    /// Keeps the last frame's hits of a part this repaint skips.
    fn keep_hits(&mut self, zone: Zone) {
        self.hits.extend(self.prev_hits.iter().filter(|(_, h)| h.zone() == zone));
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
        let over = self.peek.is_some() || self.listing() || matches!(h.map(Hit::zone), Some(Zone::Top | Zone::Side | Zone::Composer | Zone::Over));
        let row = if !over && inside(self.area(), x, y) {
            let ty = y - self.top();
            self.thread.blocks.iter().find(|b| matches!(b.body, view::Body::Answer { .. }) && ty >= b.y && ty < b.y + b.h + GAP).map(|b| b.row)
        } else {
            None
        };
        if row != self.hover_row {
            for r in [self.hover_row, row].into_iter().flatten() {
                if let Some(b) = self.thread.block_of(r) {
                    let top = self.top();
                    let (x, w) = self.column();
                    self.damage(cx, (x + w - view::COPY.0 - 2.0, top + b.y + b.h - 10.0, view::COPY.0 + 4.0, view::COPY.1 + 4.0));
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
        } else if self.chats.find.focused {
            if self.chats.find.insert(s) {
                self.searched(cx);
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

/// How far down the talk shows through a foot `h` high.
fn foot_deep(h: f32) -> f32 {
    (h * 0.34).round()
}

/// The foot `r` stays while the talk scrolls under it, and only its first rows change.
fn still_foot(cv: &Canvas, r: R) {
    let deep = foot_deep(r.3);
    lite_ui::slide::fixed(cv, (r.0, r.1 + deep, r.2, r.3 - deep), c("palette.panel").alpha() >= 1.0);
    lite_ui::slide::fixed(cv, (r.0, r.1, r.2, deep), false);
}

/// The page over what scrolls under the box one writes in, down `r`: from nothing to all of
/// it in the first third.
fn fade_foot(cv: &mut Canvas, r: R) {
    let page = c("palette.panel");
    let deep = foot_deep(r.3);
    let mut y = r.1;
    while y < r.1 + deep {
        let k = (y + 1.0 - r.1) / deep;
        // Without gradients: one step.
        if !lite_ui::tint::grey() {
            fill_rect(cv, r.0, y, r.2, 2.0, lite_ui::color::fade(page, k.min(1.0)));
        } else if k > 0.5 {
            fill_rect(cv, r.0, y, r.2, 2.0, page);
        }
        y += 2.0;
    }
    fill_rect(cv, r.0, y, r.2, r.1 + r.3 - y, page);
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

/// Between the finished part of a streaming answer and the rest.
const STABLE_GAP: f32 = 8.0;

/// The height of the live answer.
fn live_answer_h(l: &Live) -> f32 {
    let stable = if l.stable.lines.is_empty() { 0.0 } else { l.stable.height + STABLE_GAP };
    let tail = if l.tail.lines.is_empty() { 0.0 } else { l.tail.height };
    (stable + tail).max(lite_ui::theme::line(view::LH)) + ANSWER_FOOT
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
        self.chats.nav.resize(self.w);
        self.layout_chats();
        self.layout_peek();
        self.layout_top();
        if let Some((_, conf)) = self.confirm.as_mut() {
            conf.layout(&self.text, self.w, self.h);
        }
        if let Some(fc) = self.chooser.as_mut() {
            fc.layout(&self.text, self.w, self.h);
        }
        self.top.bar.close_menu();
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
            MenuEntry::action(5, t("lite.chat.dock"), Some("ui/window")).at(Spot::new(Title::View)),
            MenuEntry::action(4, t("lite.chat.settings"), Some("ui/settings")).at(Spot::new(Title::App)),
        ]
    }

    fn window_menu_run(&mut self, cx: &mut Cx<Self>, _id: Id, action: u32) {
        let hit = match action {
            1 => Hit::New,
            2 => Hit::History,
            3 => Hit::Think,
            4 => Hit::Settings,
            5 => Hit::Detach,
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
        if let Some(fc) = self.chooser.as_mut() {
            let ev = match ev {
                Pointer::Enter { x, y } => Pointer::Enter { x: x - m, y: y - m },
                Pointer::Motion { x, y } => Pointer::Motion { x: x - m, y: y - m },
                Pointer::Press { button, x, y } => Pointer::Press { button, x: x - m, y: y - m },
                Pointer::Release { button, x, y } => Pointer::Release { button, x: x - m, y: y - m },
                other => other,
            };
            let ev = fc.pointer(&self.text, ev, cx.modifiers());
            return self.chooser_event(cx, ev);
        }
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
                if self.chats.nav.running() {
                    self.chats.nav.settle();
                    self.relayout_top(cx);
                    return self.damage_all(cx);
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
                if self.confirm.is_some() {
                    match hit {
                        Some(h @ (Hit::ConfirmOk | Hit::ConfirmCancel)) => self.press(cx, h),
                        Some(Hit::Block) => {}
                        _ => {
                            self.confirm = None;
                            self.damage_all(cx);
                        }
                    }
                    return;
                }
                if self.top.bar.menu_open() && !matches!(hit, Some(Hit::MoreRow(_) | Hit::More)) {
                    self.top.bar.close_menu();
                    return self.damage_all(cx);
                }
                if self.chats.find.focused && !matches!(hit, Some(Hit::Search | Hit::SearchClear | Hit::Chat(_) | Hit::Trash(_) | Hit::Side)) {
                    self.focus_find(cx, false);
                }
                match hit {
                    Some(Hit::Composer) => {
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
                    Some(Hit::Search) if self.chats.find.focused => {
                        let f = field::search_parts(self.find_rect(), !self.chats.find.is_empty()).field;
                        self.chats.find.click(&self.text, f, x, 13.5);
                        self.damage(cx, f);
                    }
                    Some(h) => {
                        if !matches!(h, Hit::AskField(_)) && self.ask_focus {
                            self.ask_focus = false;
                        }
                        self.press(cx, h);
                    }
                    None if y < top::H && self.place == Place::Window => cx.begin_move(id),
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
                if self.top.bar.menu_open() {
                    if self.top.bar.scroll_menu(dy) {
                        self.damage_all(cx);
                    }
                    return;
                }
                if self.form.is_some() || self.confirm.is_some() {
                    return;
                }
                if self.listing() || self.split() && x < SIDE {
                    if self.chats.column.wheel(x, y, dy) {
                        self.list_scrolled(cx);
                    }
                    return;
                }
                if let Some(p) = self.peek.as_mut() {
                    if p.scroll.by(dy) {
                        self.damage_scrolled(cx);
                    }
                    return;
                }
                if inside(self.composer_rect(), x, y) && self.composer.scroll_by(dy) {
                    if let Some(r) = self.composer.take_damage() {
                        self.damage(cx, r);
                    }
                    return;
                }
                if self.scroll.by(dy) {
                    let a = self.area();
                    // Back at the bottom: follow again.
                    let max = (self.content_height() - a.3).max(0.0);
                    self.follow = dy > 0.0 && self.scroll.offset() + dy >= max - 2.0;
                    self.damage_scrolled(cx);
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if let Some(fc) = self.chooser.as_mut() {
            let ev = fc.key(k);
            return self.chooser_event(cx, ev);
        }
        if k.code == code::ESC {
            if self.menu.take().is_some() {
                return self.damage_all(cx);
            }
            if self.form.is_some() {
                return self.close_form(cx, false);
            }
            if self.confirm.take().is_some() || self.top.bar.close_menu().is_some() {
                return self.damage_all(cx);
            }
            if self.chats.find.focused && !self.chats.find.is_empty() {
                self.chats.find.set("");
                return self.searched(cx);
            }
            if self.listing() {
                return self.close_list(cx);
            }
            if self.chats.find.focused {
                return self.focus_find(cx, false);
            }
            if self.peek.take().is_some() {
                self.layout_chats();
                self.relayout_top(cx);
                return self.damage_all(cx);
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
        if self.confirm.is_some() {
            if k.code == code::ENTER {
                self.press(cx, Hit::ConfirmOk);
            }
            return;
        }
        let letter = k.letter.map(|c| c.to_ascii_lowercase());
        if k.ctrl && !k.alt && !k.shift && letter == Some('n') {
            return self.new_chat(cx);
        }
        if k.ctrl && !k.alt && !k.shift && letter == Some('f') {
            if !self.split() && !self.listing() {
                self.open_history(cx);
            }
            return self.focus_find(cx, true);
        }
        if self.listing() || self.chats.find.focused {
            if k.ctrl && letter == Some('v') {
                if let Some(s) = self.clip.as_mut().and_then(|c| c.request()) {
                    self.take_paste(cx, &s);
                }
                return;
            }
            self.chats.find.focused = true;
            match self.chats.find.key(k) {
                field::FieldEvent::Changed => self.searched(cx),
                field::FieldEvent::Submit => {
                    if let Some(i) = self.chats.rows.first().map(|r| r.1) {
                        self.choose(cx, i);
                    }
                }
                _ => {
                    let f = self.find_rect();
                    self.damage(cx, inflate(f, 2.0));
                }
            }
            return;
        }
        if self.peek.is_some() {
            if k.code == code::ENTER {
                self.press(cx, Hit::Continue);
            }
            return;
        }
        match k.code {
            code::PAGE_UP | code::PAGE_DOWN => {
                let a = self.area();
                let dy = if k.code == code::PAGE_UP { -a.3 * 0.8 } else { a.3 * 0.8 };
                if self.scroll.by(dy) {
                    self.follow = false;
                    self.damage_scrolled(cx);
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
    }

    fn key_repeat(&self) -> bool {
        true
    }

    fn focus(&mut self, cx: &mut Cx<Self>, id: Id, on: bool) {
        if Some(id) != self.id {
            return;
        }
        self.has_keyboard = on;
        self.composer.focused = on && !self.ask_focus && !self.chats.find.focused;
        let r = self.composer_rect();
        self.damage(cx, inflate(r, 2.0));
        if self.chats.find.focused {
            let f = self.find_rect();
            self.damage(cx, inflate(f, 2.0));
        }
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
        if self.reap_at.is_some_and(|t| now >= t) {
            self.reap();
        }
        self.tell_far();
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
                let base = answer_top + if l.stable.lines.is_empty() { 0.0 } else { l.stable.height + STABLE_GAP };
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
        if self.toast.expire(now) {
            let r = self.place_toast();
            self.damage(cx, inflate(r, 14.0));
        }
        let running = self.fx.running();
        self.fx_running = !running.is_empty();
        for h in running {
            if let Some(r) = self.rect_of(h) {
                self.damage(cx, inflate(r, 2.0));
            }
        }
        if self.talk_scroll().running() || self.place == Place::Window {
            self.damage_scrolled(cx);
        }
        if self.chats.nav.tick() {
            if !self.chats.nav.running() {
                self.relayout_top(cx);
            }
            self.damage_all(cx);
        }
        if self.chats.column.running() || self.place == Place::Window {
            self.list_scrolled(cx);
        }
        if let Some(fc) = self.chooser.as_mut() {
            let ev = fc.tick();
            self.chooser_event(cx, ev);
        }
        if let Some(r) = self.composer.take_damage() {
            self.damage(cx, r);
        }
    }

    fn animating(&self, _id: Id) -> bool {
        self.slide.running() || self.hiding || self.fx_running || self.scroll.running() || self.chats.nav.running()
            || self.chats.column.running()
            || self.peek.as_ref().is_some_and(|p| p.scroll.running())
            || self.chooser.as_ref().is_some_and(|fc| fc.animating())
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
            if l.dirty && self.id.is_some() {
                at.push(l.laid_at + STREAM_FRAME);
            }
            if l.ask.is_none() && self.shown() {
                at.push(self.last_spin + SPIN_FRAME);
            }
        }
        at.extend(self.far.due());
        at.into_iter().map(|t| t.saturating_duration_since(now)).min()
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        let mut v = vec![self.wake_rd.as_fd()];
        v.extend(self.pictures.as_ref().map(Backdrops::fd));
        v.extend(self.thumbs.as_ref().map(Thumbs::fd));
        v.extend(self.kb_watch.as_ref().map(|w| w.events.as_fd()));
        if let Some(c) = &self.clip {
            v.push(c.fd());
            v.extend(c.paste_fd());
        }
        v
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, index: usize) {
        // The pictures' and the thumbnails' come after the turns', when there are.
        let index = match (index, self.pictures.as_mut()) {
            (1, Some(p)) => {
                if p.take() {
                    self.damage_page(cx);
                }
                return;
            }
            (i, Some(_)) if i > 1 => i - 1,
            (i, _) => i,
        };
        let index = match (index, self.thumbs.as_mut()) {
            (1, Some(t)) => {
                if t.take() {
                    self.damage_page(cx);
                }
                return;
            }
            (i, Some(_)) if i > 1 => i - 1,
            (i, _) => i,
        };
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
    // A command (`show`, `ask <text>`, or one of those of the assistant's dots): sent to the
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
        let mut composer = TextArea::new(TaStyle { line_h: 20.0, ..TaStyle::default() });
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
            composer_h: 20.0,
            attached: Vec::new(),
            strip: Files::default(),
            thumbs: Thumbs::new().ok(),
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
            chats: Chats { entries: Vec::new(), find: TextField::default(), nav: PaneStack::new(&[Pane::Chat, Pane::List]).max_width(chrome::NARROW), column: SideColumn::default(), days: Vec::new(), rows: Vec::new() },
            peek: None,
            confirm: None,
            top: Top::default(),
            barred: false,
            chooser: None,
            pictures: Backdrops::new().ok(),
            link: ai::Link::default(),
            far: far::Screens::default(),
            note: String::new(),
            rules: String::new(),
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
        if let Err(e) = far::listen(me.outbox()) {
            eprintln!("{APP}: no phone can show the chat: {e}");
        }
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
