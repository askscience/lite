//! The screen: the lock screen's clock and form ([`lite_ui::gate`]), with the
//! choice of user and session, the keyboard layout, restart and shut down.
//!
//! greetd is spoken to on a thread, one request at a time: PAM may take seconds.

use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Datelike, Local, Timelike};
use lite_core::theme::c;
use lite_core::{sway, system};
use lite_ui::anim::{Anim, Ease, Fades};
use lite_ui::app::{self, App, Cx, Id, LayerSpec, Pointer, BTN_LEFT};
use lite_ui::button::IconButton;
use lite_ui::canvas::{fill_rect, fill_rrect};
use lite_ui::field::{FieldEvent, TextField};
use lite_ui::gate::{self, places, Places, EDGE, FIELD_H, FIELD_TEXT};
use lite_ui::i18n::{self, t};
use lite_ui::theme::line;
use lite_ui::{data, feedback, glass, icon, inside, keys, widgets, Canvas, Key, Text, Weight, R};

use crate::greetd::{self, Answer, Ask, Reply, Request};
use crate::who::{self, Session, User};

const APP: &str = "lite-login";

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Hit {
    Name,
    Field,
    Go,
    Previous,
    Next,
    Layout,
    Session,
    Restart,
    ShutDown,
}

/// What is being waited for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Step {
    /// The user's turn.
    Typing,
    /// greetd is checking.
    Checking,
    /// PAM asked something more: a code, a new password.
    Asked(Ask),
    /// The session is being started.
    Starting,
}

struct Link {
    requests: mpsc::Sender<Request>,
    replies: mpsc::Receiver<std::io::Result<Reply>>,
    /// A byte for each reply, to wake the loop.
    bell: std::io::PipeReader,
}

fn link(socket: PathBuf) -> std::io::Result<Link> {
    let mut stream = UnixStream::connect(socket)?;
    let (requests, todo) = mpsc::channel::<Request>();
    let (done, replies) = mpsc::channel();
    let (bell, mut ring) = std::io::pipe()?;
    std::thread::spawn(move || {
        for r in todo {
            let reply = greetd::talk(&mut stream, &r);
            if done.send(reply).is_err() || ring.write_all(b".").is_err() {
                return;
            }
        }
    });
    Ok(Link { requests, replies, bell })
}

struct Screen {
    text: Text,
    link: Link,
    users: Vec<User>,
    /// The chosen account; `users.len()` is "another user", whose name is typed.
    user: usize,
    sessions: Vec<Session>,
    session: usize,
    name: TextField,
    /// The keyboard is in the name field (another user).
    naming: bool,
    field: TextField,
    step: Step,
    /// The password typed, until PAM asks for it.
    pending: Option<Answer>,
    /// A conversation is open in greetd.
    open: bool,
    /// Replies still to come that say nothing (a cancel).
    ignore: u32,
    /// PAM's words, or one of ours.
    message: String,
    error: bool,
    shake: Anim,
    since: Instant,
    /// Restart or shut down, asked once: a second click does it.
    armed: Option<(Hit, Instant)>,
    now: DateTime<Local>,
    layouts: Vec<String>,
    layout: usize,
    caps: bool,
    hits: Vec<(R, Hit)>,
    fx: Fades<Hit>,
    surface: Id,
}

impl Screen {
    fn other(&self) -> bool {
        self.user >= self.users.len()
    }

    fn account(&self) -> String {
        match self.users.get(self.user) {
            Some(u) => u.name.clone(),
            None => self.name.text().trim().to_string(),
        }
    }

    fn redraw(&self, cx: &mut Cx<Self>) {
        cx.mark(self.surface);
    }

    fn send(&mut self, r: Request) {
        // A thread that ended (greetd gone) shows as a check that never answers.
        if self.link.requests.send(r).is_err() {
            self.fail(t("lite.login.failed").to_string());
        }
    }

    fn fail(&mut self, message: String) {
        self.step = Step::Typing;
        self.open = false;
        self.pending = None;
        self.message = message;
        self.error = true;
        self.shake.set(1.0);
        self.shake.to(0.0, Duration::from_millis(420), Ease::Linear);
    }

    /// Ends the conversation with greetd, when one is open.
    fn cancel(&mut self) {
        if self.open {
            self.open = false;
            self.ignore += 1;
            self.send(Request::Cancel);
        }
        self.pending = None;
        self.field.wipe();
        self.step = Step::Typing;
        self.message.clear();
    }

    fn choose(&mut self, cx: &mut Cx<Self>, by: isize) {
        if matches!(self.step, Step::Checking | Step::Starting) || self.users.is_empty() {
            return;
        }
        self.cancel();
        let n = self.users.len() as isize + 1;
        self.user = (self.user as isize + by).rem_euclid(n) as usize;
        self.naming = self.other();
        self.redraw(cx);
    }

    fn submit(&mut self, cx: &mut Cx<Self>) {
        match self.step {
            Step::Typing => {
                if self.naming {
                    if !self.name.is_empty() {
                        self.naming = false;
                    }
                } else if self.account().is_empty() {
                    self.naming = true;
                } else {
                    self.pending = Some(Answer::new(self.field.text()));
                    self.field.wipe();
                    self.message.clear();
                    self.step = Step::Checking;
                    self.since = Instant::now();
                    self.open = true;
                    let user = self.account();
                    self.send(Request::Create(user));
                }
            }
            Step::Asked(_) => {
                let a = Answer::new(self.field.text());
                self.field.wipe();
                self.step = Step::Checking;
                self.since = Instant::now();
                self.send(Request::Answer(a));
            }
            Step::Checking | Step::Starting => {}
        }
        self.redraw(cx);
    }

    fn reply(&mut self, cx: &mut Cx<Self>, reply: std::io::Result<Reply>) {
        if self.ignore > 0 {
            self.ignore -= 1;
            return;
        }
        match reply {
            Ok(Reply::Success) if self.step == Step::Starting => {
                who::remember(&self.account(), &self.sessions[self.session].cmd);
                return cx.quit();
            }
            Ok(Reply::Success) => {
                let s = &self.sessions[self.session];
                let start = Request::Start { cmd: vec![s.cmd.clone()], env: s.env.clone() };
                self.step = Step::Starting;
                self.send(start);
            }
            Ok(Reply::Ask { kind: Ask::Secret, text }) => match self.pending.take() {
                Some(a) => self.send(Request::Answer(a)),
                None => self.ask(Ask::Secret, text),
            },
            Ok(Reply::Ask { kind: Ask::Visible, text }) => self.ask(Ask::Visible, text),
            Ok(Reply::Ask { kind, text }) => {
                self.message = text;
                self.error = kind == Ask::Error;
                self.send(Request::Answer(Answer::none()));
            }
            Ok(Reply::Error { auth: true, .. }) => self.fail(t("lock.wrongPassword").to_string()),
            Ok(Reply::Error { text, .. }) => {
                eprintln!("{APP}: greetd: {text}");
                self.fail(t("lite.login.failed").to_string());
            }
            Err(e) => {
                eprintln!("{APP}: greetd: {e}");
                self.fail(t("lite.login.failed").to_string());
            }
        }
        self.redraw(cx);
    }

    fn ask(&mut self, kind: Ask, text: String) {
        self.step = Step::Asked(kind);
        self.message = text;
        self.error = false;
    }

    fn power(&mut self, cx: &mut Cx<Self>, what: Hit) {
        match self.armed {
            Some((h, at)) if h == what && at.elapsed() < Duration::from_secs(4) => {
                if what == Hit::Restart {
                    system::reboot();
                } else {
                    system::poweroff();
                }
                self.armed = None;
            }
            _ => self.armed = Some((what, Instant::now())),
        }
        self.redraw(cx);
    }

    fn notice(&self) -> Option<(String, bool)> {
        if let Some((h, _)) = self.armed {
            let key = if h == Hit::Restart { "lite.login.confirm.restart" } else { "lite.login.confirm.shutdown" };
            return Some((t(key).to_string(), false));
        }
        if !self.message.is_empty() {
            return Some((self.message.clone(), self.error));
        }
        self.caps.then(|| (t("lite.lock.caps").to_string(), false))
    }

    /// A rounded field on its own ground: it must read on any picture.
    fn pill(cv: &mut Canvas, r: R, focused: bool) {
        fill_rrect(cv, r.0, r.1, r.2, r.3, r.3 / 2.0, lite_ui::color::fade(c("palette.panel"), 0.86));
        lite_ui::field::frame(cv, r, r.3 / 2.0, focused);
    }

    fn paint_form(&mut self, cv: &mut Canvas, p: &Places, w: f32) {
        let (ink, dim) = (c("lock.text"), c("lock.dim"));
        let cx = w / 2.0;
        let idle = matches!(self.step, Step::Typing | Step::Asked(_));
        let top = p.avatar.1 - p.avatar.0 / 2.0;
        if let Some(u) = self.users.get(self.user) {
            if p.avatar.0 > 0.0 {
                data::avatar(cv, &mut self.text, cx, p.avatar.1, p.avatar.0, &u.name, &data::initials(&u.display), None);
            }
            let name = self.text.fit(&u.display, 19.0, Weight::Bold, w - 120.0);
            self.text.draw_center(cv, &name, cx, p.name_y, 19.0, Weight::Bold, ink);
        } else {
            // Another user: the name is typed where the avatar and the name are.
            let y = (p.name_y - line(24.0) - 10.0).max(top);
            let r = (p.field.0, y, p.field.2, FIELD_H);
            Self::pill(cv, r, self.naming);
            self.name.focused = self.naming && idle;
            self.name.paint_bare(cv, &mut self.text, (r.0 + 8.0, r.1, r.2 - 16.0, r.3), FIELD_TEXT, t("lite.login.user"));
            self.hits.push((r, Hit::Name));
        }
        if !self.users.is_empty() {
            let y = if p.avatar.0 > 0.0 { p.avatar.1 } else { p.name_y - 7.0 };
            let half = p.field.2 / 2.0;
            for (name, hit, x) in [("ui/chevron-left", Hit::Previous, cx - half - 4.0), ("ui/chevron-right", Hit::Next, cx + half - 32.0)] {
                let y = if self.other() { p.field.1 + FIELD_H / 2.0 } else { y };
                let x = if self.other() { if hit == Hit::Previous { p.field.0 - 44.0 } else { p.field.0 + p.field.2 + 8.0 } } else { x };
                let r = (x, y - 18.0, 36.0, 36.0);
                IconButton::new(name).size(20.0).color(ink).strength(0.18).paint(cv, r, self.fx.get(hit));
                self.hits.push((r, hit));
            }
        }
        // Wrong: the field shakes its head.
        let k = self.shake.value();
        let dx = ((k * std::f32::consts::TAU * 3.0).sin() * 9.0 * k).round();
        let f = (p.field.0 + dx, p.field.1, p.field.2, p.field.3);
        let typing = idle && !self.naming;
        Self::pill(cv, f, typing);
        let go = (f.0 + f.2 - f.3 + 5.0, f.1 + 5.0, f.3 - 10.0, f.3 - 10.0);
        let text = (f.0 + 8.0, f.1, f.2 - f.3 - 8.0, f.3);
        self.field.focused = typing;
        let hint = match self.step {
            Step::Asked(_) => self.message.clone(),
            _ => t("lite.lock.password").to_string(),
        };
        self.field.paint_bare(cv, &mut self.text, text, FIELD_TEXT, &hint);
        if idle {
            IconButton::new("ui/chevron-right").key().paint(cv, go, self.fx.get(Hit::Go));
        } else {
            feedback::spinner(cv, go.0 + go.2 / 2.0, go.1 + go.3 / 2.0, 18.0, feedback::spinner_angle(self.since.elapsed()), c("palette.accent"));
        }
        self.hits.push((text, Hit::Field));
        self.hits.push((go, Hit::Go));
        if let Some((m, error)) = self.notice() {
            let m = self.text.fit(&m, 13.5, Weight::Medium, w - 32.0);
            self.text.draw_center(cv, &m, cx, p.message.1 + line(22.0), 13.5, Weight::Medium, if error { c("lock.error") } else { dim });
        }
    }

    /// An icon and a word that can be clicked, at the foot.
    #[allow(clippy::too_many_arguments)]
    fn chip(&mut self, cv: &mut Canvas, x: f32, cy: f32, glyph: &str, label: &str, max: f32, hit: Hit, click: bool) -> f32 {
        let (ink, dim) = (c("lock.text"), c("lock.dim"));
        let tw = self.text.width(label, 13.0, Weight::Regular).min(max);
        let area = (x, cy - 16.0, tw + 46.0, 32.0);
        if click {
            widgets::highlight(cv, area, 16.0, 0.16, self.fx.get(hit));
            self.hits.push((area, hit));
        }
        icon::draw(cv, glyph, x + 18.0, cy, 17.0, dim);
        self.text.draw_fit(cv, label, x + 36.0, cy + 5.0, 13.0, Weight::Regular, if click { ink } else { dim }, tw + 1.0);
        x + area.2 + 8.0
    }

    fn paint_foot(&mut self, cv: &mut Canvas, r: R) {
        let ink = c("lock.text");
        let cy = r.1 + r.3 / 2.0;
        let mut x = EDGE - 10.0;
        if let Some(name) = self.layouts.get(self.layout).filter(|n| !n.is_empty()).cloned() {
            x = self.chip(cv, x, cy, "ui/keyboard", &name, r.2 * 0.3, Hit::Layout, self.layouts.len() > 1);
        }
        let session = self.sessions[self.session].name.clone();
        self.chip(cv, x, cy, "ui/monitor", &session, r.2 * 0.3, Hit::Session, self.sessions.len() > 1);
        let mut x = r.2 - EDGE - 30.0;
        for (name, hit) in [("ui/power", Hit::ShutDown), ("ui/refresh", Hit::Restart)] {
            let b = (x, cy - 18.0, 36.0, 36.0);
            let color = if self.armed.is_some_and(|(h, _)| h == hit) { c("lock.error") } else { ink };
            IconButton::new(name).size(19.0).color(color).strength(0.18).paint(cv, b, self.fx.get(hit));
            self.hits.push((b, hit));
            x -= 44.0;
        }
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }
}

impl App for Screen {
    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        let (w, h) = (cv.width() as f32, cv.height() as f32);
        glass::backdrop(cv, (cv.width(), cv.height()), 28.0);
        fill_rect(cv, 0.0, 0.0, w, h, c("lock.shade"));
        let p = places(w, h);
        let day = (self.now.weekday().num_days_from_monday(), self.now.day(), self.now.month0());
        gate::paint_clock(cv, &mut self.text, &p, (self.now.hour(), self.now.minute()), day);
        self.hits.clear();
        self.paint_form(cv, &p, w);
        self.paint_foot(cv, p.foot);
    }

    fn keyboard_state(&mut self, cx: &mut Cx<Self>) {
        let (names, i) = cx.layout();
        (self.layouts, self.layout) = (names.to_vec(), i);
        self.caps = cx.caps_lock();
        self.redraw(cx);
    }

    fn key_repeat(&self) -> bool {
        true
    }

    /// Tab moves between the name and the password, the arrows choose the user.
    fn own_key(&self, _id: Id, k: &Key) -> bool {
        k.code == keys::code::TAB && self.other()
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if matches!(self.step, Step::Checking | Step::Starting) {
            return;
        }
        match k.code {
            keys::code::ESC => {
                self.cancel();
                self.armed = None;
                return self.redraw(cx);
            }
            keys::code::UP => return self.choose(cx, -1),
            keys::code::DOWN => return self.choose(cx, 1),
            keys::code::TAB if self.other() => {
                self.naming = !self.naming;
                return self.redraw(cx);
            }
            _ => {}
        }
        let field = if self.naming { &mut self.name } else { &mut self.field };
        match field.key(k) {
            FieldEvent::Submit => self.submit(cx),
            FieldEvent::Changed | FieldEvent::Moved => {
                if self.step == Step::Typing {
                    self.message.clear();
                }
                self.armed = None;
                self.redraw(cx);
            }
            FieldEvent::Ignored => {}
        }
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                let h = self.hit_at(x, y);
                self.fx.hover(h);
                if !self.fx.running().is_empty() {
                    cx.mark(id);
                }
            }
            Pointer::Leave => {
                self.fx.hover(None);
                cx.mark(id);
            }
            Pointer::Press { button: BTN_LEFT, x, y } => {
                let hit = self.hit_at(x, y);
                let busy = matches!(self.step, Step::Checking | Step::Starting);
                match hit {
                    Some(Hit::Go) => self.submit(cx),
                    Some(Hit::Name) if !busy => {
                        self.naming = true;
                        self.redraw(cx);
                    }
                    Some(Hit::Field) if !busy => {
                        self.naming = false;
                        self.redraw(cx);
                    }
                    Some(Hit::Previous) => self.choose(cx, -1),
                    Some(Hit::Next) => self.choose(cx, 1),
                    Some(Hit::Layout) => {
                        sway::run_once("input type:keyboard xkb_switch_layout next");
                    }
                    Some(Hit::Session) if !busy => {
                        self.session = (self.session + 1) % self.sessions.len();
                        self.redraw(cx);
                    }
                    Some(h @ (Hit::Restart | Hit::ShutDown)) => self.power(cx, h),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let now = Local::now();
        if (now.minute(), now.hour()) != (self.now.minute(), self.now.hour()) {
            self.now = now;
            self.redraw(cx);
        }
        if self.armed.is_some_and(|(_, at)| at.elapsed() >= Duration::from_secs(4)) {
            self.armed = None;
            self.redraw(cx);
        }
        if self.animating(self.surface) {
            self.redraw(cx);
        }
    }

    fn animating(&self, _id: Id) -> bool {
        matches!(self.step, Step::Checking | Step::Starting) || self.shake.running() || self.fx.moving()
    }

    fn wake_in(&self) -> Option<Duration> {
        if self.armed.is_some() {
            return Some(Duration::from_millis(500));
        }
        Some(Duration::from_millis(60_050 - (Local::now().timestamp_millis() % 60_000) as u64))
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        vec![self.link.bell.as_fd()]
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, _index: usize) {
        let mut b = [0u8; 1];
        if self.link.bell.read(&mut b).unwrap_or(0) == 0 {
            // The thread is gone: nothing more can be asked. sway ends, greetd starts over.
            return cx.quit();
        }
        if let Ok(r) = self.link.replies.try_recv() {
            self.reply(cx, r);
        }
    }
}

/// Shows the screen until greetd starts a session; the process's exit status.
pub fn run(socket: PathBuf) -> i32 {
    // No core dump and no debugger on the process that holds the password a moment.
    // SAFETY: PR_SET_DUMPABLE takes no pointers.
    unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) };
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    let link = match link(socket) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("{APP}: greetd's socket: {e}");
            return 1;
        }
    };
    let users = who::users(&std::fs::read_to_string("/etc/passwd").unwrap_or_default());
    let sessions = who::installed_sessions();
    let (last_user, last_cmd) = who::last();
    let user = users.iter().position(|u| u.name == last_user).unwrap_or(0);
    let session = sessions.iter().position(|s| s.cmd == last_cmd).unwrap_or(0);
    app::run(APP, |cx: &mut Cx<Screen>| {
        cx.name_layouts();
        let surface = cx.create(LayerSpec::overlay(APP, 0));
        Screen {
            text: Text::new(),
            link,
            naming: users.is_empty(),
            users,
            user,
            sessions,
            session,
            name: TextField::new(""),
            field: TextField::password(511),
            step: Step::Typing,
            pending: None,
            open: false,
            ignore: 0,
            message: String::new(),
            error: false,
            shake: Anim::new(0.0),
            since: Instant::now(),
            armed: None,
            now: Local::now(),
            layouts: Vec::new(),
            layout: 0,
            caps: false,
            hits: Vec::new(),
            fx: Fades::default(),
            surface,
        }
    });
    0
}
