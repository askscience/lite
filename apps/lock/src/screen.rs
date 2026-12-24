//! The lock screen itself (`lite-lock --screen`): on every output the wallpaper,
//! blurred, with the time and the date; on the output in use also the user, the
//! password field, the keyboard layout, the battery, how many notifications wait and
//! the music's controls. The compositor gives it the whole session's input.
//!
//! The password is checked on a thread ([`auth::check`]); only its [`Verdict::Right`]
//! reaches `Cx::unlock_session`. No message, no signal and no error does.

use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Datelike, Local, Timelike};
use lite_core::theme::c;
use lite_core::{bus, sway, Settings};
use lite_sys::media::{self, Do, Track};
use lite_sys::power::{self, Battery};
use lite_ui::anim::{Anim, Ease, Fades};
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::button::IconButton;
use lite_ui::canvas::{fill_rect, fill_rrect};
use lite_ui::field::{FieldEvent, TextField};
use lite_ui::i18n::{self, t};
use lite_ui::lock::LockEvent;
use lite_ui::text::{Metrics, Spaced, FIGURE_SPACING};
use lite_ui::theme::{self, line};
use lite_ui::{data, feedback, glass, icon, inside, keys, widgets, Canvas, Key, Text, Weight, R};

use crate::auth::{self, Secret, User, Verdict};
use crate::{end, APP};

pub const SCREEN: &str = bus::LOCK_SCREEN;
/// How the process ends ([`end`]); lost to the compositor unless said otherwise.
static RESULT: AtomicI32 = AtomicI32::new(end::GONE);

const FIELD_W: f32 = 300.0;
const FIELD_H: f32 = 44.0;
const FIELD_TEXT: f32 = 15.0;
const MUSIC_W: f32 = 380.0;
const MUSIC_H: f32 = 56.0;
const EDGE: f32 = 24.0;
/// Wrong passwords before the field makes the user wait, and the longest wait.
const FREE_TRIES: u32 = 3;
const MAX_WAIT: u64 = 30;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Hit {
    Field,
    Go,
    Layout,
    Music(u8),
}

/// Where everything is on a surface of one size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Places {
    clock_size: f32,
    /// Baselines.
    clock_y: f32,
    date_y: f32,
    clock: R,
    avatar: (f32, f32),
    name_y: f32,
    field: R,
    message: R,
    music: R,
    foot: R,
}

/// The layout for a `w`×`h` surface: down to a netbook's 600 rows and below, where
/// the avatar makes room.
pub fn places(w: f32, h: f32) -> Places {
    let cx = (w / 2.0).round();
    let clock_size = (h * 0.17).clamp(44.0, 132.0).round();
    let clock_y = (h * 0.11 + clock_size * 0.8).round();
    let date_y = clock_y + (clock_size * 0.28).round() + line(14.0);
    let foot = (0.0, h - 48.0, w, 48.0);
    // The form sits between the date and the music.
    let music = ((cx - MUSIC_W.min(w - 32.0) / 2.0).round(), foot.1 - MUSIC_H - 8.0, MUSIC_W.min(w - 32.0), MUSIC_H);
    let (top, bottom) = (date_y + 14.0, music.1 - 10.0);
    // Under the avatar the name, the field, the message.
    let (name, gap, note) = (line(24.0), line(14.0), line(34.0));
    let avatar = if bottom - top >= 64.0 + name + gap + FIELD_H + note { 64.0 } else { 0.0 };
    let form = avatar + name + gap + FIELD_H + note;
    let y = (top + ((bottom - top - form) * 0.45).max(0.0)).round();
    let name_y = y + avatar + name;
    let fw = FIELD_W.min(w - 32.0);
    let field = ((cx - fw / 2.0).round(), name_y + gap, fw, FIELD_H);
    Places {
        clock_size,
        clock_y,
        date_y,
        clock: (0.0, clock_y - clock_size, w, date_y - clock_y + clock_size + 10.0),
        avatar: (avatar, y + avatar / 2.0),
        name_y,
        field,
        message: (0.0, field.1 + FIELD_H, w, note),
        music,
        foot,
    }
}

/// How long the field waits after `wrong` wrong passwords in a row.
pub fn wait_after(wrong: u32) -> Duration {
    if wrong < FREE_TRIES {
        return Duration::ZERO;
    }
    Duration::from_secs((2u64 << (wrong - FREE_TRIES).min(8)).min(MAX_WAIT))
}

struct Screen {
    text: Text,
    user: User,
    field: TextField,
    now: DateTime<Local>,
    battery: Option<Battery>,
    layouts: Vec<String>,
    layout: usize,
    caps: bool,
    unread: Option<u32>,
    lite: Option<Track>,
    mpris: Arc<Mutex<Option<Track>>>,
    /// The output in use: the only one with the form.
    active: Option<Id>,
    /// The check that runs: its answer comes on the pipe.
    checking: Option<std::io::PipeReader>,
    started: Instant,
    wrong: u32,
    wait: Option<Instant>,
    message: &'static str,
    shake: Anim,
    hits: Vec<(R, Hit)>,
    fx: Fades<Hit>,
    plain: bool,
    music: bool,
    /// Locked and asking for the extras.
    extras: bool,
}

impl Screen {
    fn track(&self) -> Option<Track> {
        let other = self.mpris.lock().ok().and_then(|m| m.clone());
        media::pick(self.lite.as_ref(), other.as_ref())
    }

    /// Asks for what the lock screen shows of the session, once it is locked (the
    /// message socket is there by then).
    fn start_extras(&mut self) {
        if self.plain {
            return;
        }
        self.extras = true;
        if self.unread.is_some() {
            bus::send(bus::NOTIFICATIONS, "state");
        }
        if self.music {
            bus::send(media::PLAYER, &format!("subscribe {SCREEN}"));
            bus::send(media::PLAYER, "state");
            media::follow(self.mpris.clone(), || {
                bus::send(SCREEN, "media");
            });
        }
    }

    fn mark_on(cx: &mut Cx<Self>, id: Id, part: fn(&Places) -> R) {
        if let Some((w, h)) = cx.size(id) {
            cx.mark_area(id, part(&places(w as f32, h as f32)));
        }
    }

    /// Repaints a part of the form on the output that shows it.
    fn mark(&self, cx: &mut Cx<Self>, part: fn(&Places) -> R) {
        if let Some(id) = self.active {
            Self::mark_on(cx, id, part);
        }
    }

    fn mark_form(&self, cx: &mut Cx<Self>) {
        self.mark(cx, |p| (p.field.0 - 14.0, p.field.1 - 2.0, p.field.2 + 28.0, p.field.3 + 4.0));
        self.mark(cx, |p| p.message);
    }

    /// The output the user is at.
    fn at(&mut self, cx: &mut Cx<Self>, id: Id) {
        if self.active != Some(id) {
            for i in [self.active, Some(id)].into_iter().flatten() {
                cx.mark(i);
            }
            self.active = Some(id);
        }
    }

    fn submit(&mut self, cx: &mut Cx<Self>) {
        if self.checking.is_some() || self.wait.is_some() {
            return;
        }
        // An empty line is tried as well: an account without a password (a live
        // system) must not be locked out. It counts for nothing when wrong.
        let empty = self.field.is_empty();
        let pw = Secret::new(self.field.text());
        self.field.wipe();
        let Ok((r, mut w)) = std::io::pipe() else { return };
        let user = self.user.name.clone();
        std::thread::spawn(move || {
            let answer = match auth::check(&user, pw) {
                Verdict::Right => b'y',
                Verdict::Wrong if empty => b'e',
                Verdict::Wrong => b'n',
                Verdict::Failed => b'f',
            };
            let _ = w.write_all(&[answer]);
        });
        self.checking = Some(r);
        self.started = Instant::now();
        self.message = "";
        self.mark_form(cx);
    }

    fn answered(&mut self, cx: &mut Cx<Self>) {
        let Some(mut pipe) = self.checking.take() else { return };
        let mut b = [0u8; 1];
        // A thread that died sends nothing: that is no answer, so no unlock.
        let got = matches!(pipe.read(&mut b), Ok(1)).then_some(b[0]);
        match got {
            Some(b'y') => {
                if cx.unlock_session() {
                    RESULT.store(end::UNLOCKED, Ordering::Relaxed);
                    cx.quit();
                }
                return;
            }
            Some(b'e') => {}
            Some(b'n') => {
                self.wrong += 1;
                self.message = "lock.wrongPassword";
                let d = wait_after(self.wrong);
                self.wait = (!d.is_zero()).then(|| Instant::now() + d);
                self.shake.set(1.0);
                self.shake.to(0.0, Duration::from_millis(420), Ease::Linear);
            }
            _ => self.message = "lock.checkFailed",
        }
        self.mark_form(cx);
    }

    fn notice(&self) -> Option<(String, bool)> {
        if let Some(w) = self.wait {
            let s = w.saturating_duration_since(Instant::now()).as_millis().div_ceil(1000).max(1);
            return Some((i18n::tp("lite.lock.wait", s as i64, &[("count", &s.to_string())]), true));
        }
        if !self.message.is_empty() {
            return Some((t(self.message).to_string(), true));
        }
        self.caps.then(|| (t("lite.lock.caps").to_string(), false))
    }

    fn date(&self) -> String {
        let pick = |k: &str, i: u32| t(k).split(',').nth(i as usize).unwrap_or("").to_string();
        let (weekday, month) = (pick("lite.lock.weekdays", self.now.weekday().num_days_from_monday()), pick("lite.lock.months", self.now.month0()));
        i18n::tf("lite.lock.date", &[("weekday", &weekday), ("day", &self.now.day().to_string()), ("month", &month)])
    }

    fn paint_form(&mut self, cv: &mut Canvas, p: &Places, w: f32) {
        let (ink, dim) = (c("lock.text"), c("lock.dim"));
        let cx = w / 2.0;
        if p.avatar.0 > 0.0 {
            let letters = data::initials(&self.user.display);
            data::avatar(cv, &mut self.text, cx, p.avatar.1, p.avatar.0, &self.user.name, &letters, None);
        }
        let name = self.text.fit(&self.user.display, 19.0, Weight::Bold, w - 48.0);
        self.text.draw_center(cv, &name, cx, p.name_y, 19.0, Weight::Bold, ink);
        // Wrong: the field shakes its head.
        let k = self.shake.value();
        let dx = ((k * std::f32::consts::TAU * 3.0).sin() * 9.0 * k).round();
        let f = (p.field.0 + dx, p.field.1, p.field.2, p.field.3);
        // Its own ground: the theme's words must read on any picture.
        fill_rrect(cv, f.0, f.1, f.2, f.3, f.3 / 2.0, lite_ui::color::fade(c("palette.panel"), 0.86));
        lite_ui::field::frame(cv, f, f.3 / 2.0, true);
        let go = (f.0 + f.2 - f.3 + 5.0, f.1 + 5.0, f.3 - 10.0, f.3 - 10.0);
        let text = (f.0 + 8.0, f.1, f.2 - f.3 - 8.0, f.3);
        self.field.focused = self.checking.is_none() && self.wait.is_none();
        self.field.paint_bare(cv, &mut self.text, text, FIELD_TEXT, t("lite.lock.password"));
        if self.checking.is_some() {
            feedback::spinner(cv, go.0 + go.2 / 2.0, go.1 + go.3 / 2.0, 18.0, feedback::spinner_angle(self.started.elapsed()), c("palette.accent"));
        } else {
            IconButton::new("ui/chevron-right").key().disabled(self.wait.is_some()).paint(cv, go, self.fx.get(Hit::Go));
        }
        self.hits.push((text, Hit::Field));
        self.hits.push((go, Hit::Go));
        if let Some((m, error)) = self.notice() {
            let m = self.text.fit(&m, 13.5, Weight::Medium, w - 32.0);
            self.text.draw_center(cv, &m, cx, p.message.1 + line(22.0), 13.5, Weight::Medium, if error { c("lock.error") } else { dim });
        }
    }

    fn paint_foot(&mut self, cv: &mut Canvas, r: R) {
        let (ink, dim) = (c("lock.text"), c("lock.dim"));
        let (base, cy) = (r.1 + r.3 / 2.0 + 5.0, r.1 + r.3 / 2.0);
        if let Some(name) = self.layouts.get(self.layout).filter(|n| !n.is_empty()) {
            let many = self.layouts.len() > 1;
            let tw = self.text.width(name, 13.0, Weight::Regular).min(r.2 * 0.4);
            let area = (EDGE - 10.0, cy - 16.0, tw + 46.0, 32.0);
            if many {
                widgets::highlight(cv, area, 16.0, 0.16, self.fx.get(Hit::Layout));
                self.hits.push((area, Hit::Layout));
            }
            icon::draw(cv, "ui/keyboard", EDGE + 8.0, cy, 17.0, dim);
            self.text.draw_fit(cv, name, EDGE + 26.0, base, 13.0, Weight::Regular, if many { ink } else { dim }, tw + 1.0);
        }
        let mut x = r.2 - EDGE;
        if let Some(b) = &self.battery {
            let s = format!("{}%", b.percent);
            x -= self.text.width(&s, 13.0, Weight::Regular);
            self.text.draw(cv, &s, x, base, 13.0, Weight::Regular, ink);
            icon::draw(cv, b.icon(), x - 15.0, cy, 19.0, if b.low() { c("lock.error") } else { ink });
            x -= 46.0;
        }
        if let Some(n) = self.unread.filter(|n| *n > 0) {
            // How many, never what or from whom.
            let s = i18n::tp("lite.lock.notifications", n as i64, &[("count", &n.to_string())]);
            x -= self.text.width(&s, 13.0, Weight::Regular);
            self.text.draw(cv, &s, x, base, 13.0, Weight::Regular, dim);
            icon::draw(cv, "ui/bell", x - 14.0, cy, 16.0, dim);
        }
    }

    fn paint_music(&mut self, cv: &mut Canvas, r: R, tr: &Track) {
        fill_rrect(cv, r.0, r.1, r.2, r.3, theme::current().round(18.0), c("lock.card"));
        let (ink, dim) = (c("lock.text"), c("lock.dim"));
        let b = 36.0;
        let tw = r.2 - 3.0 * b - 40.0;
        icon::draw(cv, "ui/music", r.0 + 22.0, r.1 + r.3 / 2.0, 18.0, dim);
        let one = tr.artist.is_empty();
        self.text.draw_fit(cv, &tr.title, r.0 + 42.0, r.1 + if one { 33.0 } else { 25.0 }, 14.0, Weight::Medium, ink, tw - 14.0);
        if !one {
            self.text.draw_fit(cv, &tr.artist, r.0 + 42.0, r.1 + 43.0, 12.5, Weight::Regular, dim, tw - 14.0);
        }
        let icons = ["ui/skip-previous", if tr.playing { "ui/pause" } else { "ui/play" }, "ui/skip-next"];
        for (i, name) in icons.into_iter().enumerate() {
            let br = (r.0 + r.2 - 10.0 - (3 - i) as f32 * b, r.1 + (r.3 - b) / 2.0, b, b);
            let h = Hit::Music(i as u8);
            IconButton::new(name).size(20.0).color(ink).strength(0.18).paint(cv, br, self.fx.get(h));
            self.hits.push((br, h));
        }
    }

    fn hit_at(&self, id: Id, x: f32, y: f32) -> Option<Hit> {
        if self.active != Some(id) {
            return None;
        }
        self.hits.iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }
}

impl App for Screen {
    fn locks_session(&self) -> bool {
        true
    }

    fn session_lock(&mut self, cx: &mut Cx<Self>, ev: LockEvent) {
        match ev {
            LockEvent::Locked => {
                // The supervisor's word that the session is locked.
                let mut o = std::io::stdout();
                let _ = o.write_all(b"locked\n").and_then(|_| o.flush());
                self.start_extras();
            }
            LockEvent::Refused | LockEvent::Finished => {
                RESULT.store(end::REFUSED, Ordering::Relaxed);
                cx.quit();
            }
        }
    }

    fn paint(&mut self, id: Id, cv: &mut Canvas) {
        let (w, h) = (cv.width() as f32, cv.height() as f32);
        glass::backdrop(cv, (cv.width(), cv.height()), 28.0);
        fill_rect(cv, 0.0, 0.0, w, h, c("lock.shade"));
        let p = places(w, h);
        let clock = format!("{:02}:{:02}", self.now.hour(), self.now.minute());
        // Large and light, as the figures of the bar's menus.
        let cw = Spaced(&self.text, FIGURE_SPACING).width(&clock, p.clock_size, Weight::Light);
        self.text.draw_spaced(cv, &clock, ((w - cw) / 2.0).round(), p.clock_y, p.clock_size, Weight::Light, FIGURE_SPACING, c("lock.text"));
        let date = self.date();
        self.text.draw_center(cv, &date, w / 2.0, p.date_y, 19.0, Weight::Regular, c("lock.dim"));
        if self.active != Some(id) {
            return;
        }
        self.hits.clear();
        self.paint_form(cv, &p, w);
        self.paint_foot(cv, p.foot);
        if let Some(tr) = self.track() {
            self.paint_music(cv, p.music, &tr);
        }
    }

    fn configured(&mut self, cx: &mut Cx<Self>, id: Id, _w: u32, _h: u32) {
        if self.active.is_none_or(|a| !cx.exists(a)) {
            self.active = Some(id);
        }
    }

    fn focus(&mut self, cx: &mut Cx<Self>, id: Id, on: bool) {
        if on {
            self.at(cx, id);
        }
    }

    fn keyboard_state(&mut self, cx: &mut Cx<Self>) {
        let (names, i) = cx.layout();
        (self.layouts, self.layout) = (names.to_vec(), i);
        self.caps = cx.caps_lock();
        self.mark(cx, |p| p.foot);
        self.mark(cx, |p| p.message);
    }

    fn key_repeat(&self) -> bool {
        true
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if self.checking.is_some() || self.wait.is_some() {
            return;
        }
        if k.code == keys::code::ESC {
            self.field.wipe();
            self.message = "";
            return self.mark_form(cx);
        }
        match self.field.key(k) {
            FieldEvent::Submit => self.submit(cx),
            FieldEvent::Changed | FieldEvent::Moved => {
                self.message = "";
                self.mark_form(cx);
            }
            FieldEvent::Ignored => {}
        }
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                self.at(cx, id);
                let h = self.hit_at(id, x, y);
                self.fx.hover(h);
            }
            Pointer::Leave => {
                self.fx.hover(None);
            }
            Pointer::Press { button: BTN_LEFT, x, y } => match self.hit_at(id, x, y) {
                Some(Hit::Go) => self.submit(cx),
                Some(Hit::Field) => {
                    if let Some((r, _)) = self.hits.iter().find(|(_, h)| *h == Hit::Field) {
                        self.field.click(&self.text, *r, x, FIELD_TEXT);
                        self.mark_form(cx);
                    }
                }
                Some(Hit::Layout) => {
                    sway::run_once("input type:keyboard xkb_switch_layout next");
                }
                Some(Hit::Music(i)) => {
                    if let Some(tr) = self.track() {
                        media::act(&tr.source, [Do::Previous, Do::Toggle, Do::Next][i.min(2) as usize], bus::send);
                    }
                }
                None => {}
            },
            _ => {}
        }
    }

    /// What the messages may do: tell what plays and how many notifications wait.
    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        if !self.extras {
            return;
        }
        if let Some(json) = msg.strip_prefix("player ") {
            let track = media::lite(json);
            if track != self.lite && self.music {
                self.lite = track;
                self.mark(cx, |p| p.music);
            }
        } else if msg == "media" {
            self.mark(cx, |p| p.music);
        } else if let Some(n) = msg.strip_prefix("notifications ") {
            if self.unread.is_some() {
                self.unread = n.split_whitespace().next().and_then(|n| n.parse().ok()).or(self.unread);
                self.mark(cx, |p| p.foot);
            }
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let now = Local::now();
        if (now.minute(), now.hour()) != (self.now.minute(), self.now.hour()) {
            self.now = now;
            let ids: Vec<Id> = cx.lock_surfaces().collect();
            for id in ids {
                Self::mark_on(cx, id, |p| p.clock);
            }
            let b = power::battery();
            if b != self.battery {
                self.battery = b;
                self.mark(cx, |p| p.foot);
            }
        }
        if let Some(w) = self.wait {
            if w <= Instant::now() {
                self.wait = None;
                self.message = "";
            }
            self.mark_form(cx);
        }
        if self.checking.is_some() || self.shake.running() {
            self.mark(cx, |p| (p.field.0 - 14.0, p.field.1 - 2.0, p.field.2 + 28.0, p.field.3 + 4.0));
        }
        let running = self.fx.running();
        if let Some(id) = self.active {
            for h in running {
                if let Some((r, _)) = self.hits.iter().find(|(_, x)| *x == h) {
                    cx.mark_area(id, lite_ui::geom::inflate(*r, 2.0));
                }
            }
        }
    }

    fn animating(&self, id: Id) -> bool {
        self.active == Some(id) && (self.checking.is_some() || self.shake.running() || self.fx.moving())
    }

    fn wake_in(&self) -> Option<Duration> {
        let minute = Duration::from_millis(60_050 - (Local::now().timestamp_millis() % 60_000) as u64);
        Some(match self.wait {
            Some(w) => {
                // The next whole second of the countdown.
                let left = w.saturating_duration_since(Instant::now()).as_millis() as u64;
                Duration::from_millis(left % 1000 + 5)
            }
            None => minute,
        })
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        self.checking.iter().map(|p| p.as_fd()).collect()
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, _index: usize) {
        self.answered(cx);
    }
}

/// Runs the screen; how it ended ([`end`]). `plain`: without the user's theme and
/// without the extras, for when a screen with them died.
pub fn run(plain: bool) -> i32 {
    // No core dump and no debugger of the same user on the process that holds the
    // password for a moment.
    // SAFETY: PR_SET_DUMPABLE takes no pointers.
    unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) };
    if plain {
        std::env::set_var("XDG_CONFIG_HOME", "/nonexistent");
    }
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    let Some(user) = auth::me() else {
        eprintln!("{APP}: no account for this user");
        return end::REFUSED;
    };
    let set = Settings::load();
    app::run(SCREEN, |cx: &mut Cx<Screen>| {
        cx.name_layouts();
        Screen {
            text: Text::new(),
            user,
            field: TextField::password(511),
            now: Local::now(),
            battery: power::battery(),
            layouts: Vec::new(),
            layout: 0,
            caps: false,
            unread: (!plain && set.lock_notifications).then_some(0),
            lite: None,
            mpris: Arc::default(),
            active: None,
            checking: None,
            started: Instant::now(),
            wrong: 0,
            wait: None,
            message: "",
            shake: Anim::new(0.0),
            hits: Vec::new(),
            fx: Fades::default(),
            plain,
            music: set.lock_music,
            extras: false,
        }
    });
    RESULT.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_overlaps_from_a_netbook_to_a_large_screen() {
        for k in [0.8, 1.0, 1.6] {
            lite_ui::theme::set_text_scale(k);
            for (w, h) in [(1024.0, 600.0), (800.0, 480.0), (640.0, 480.0), (1536.0, 960.0), (3840.0, 2160.0), (1080.0, 1920.0)] {
                let p = places(w, h);
                let at = format!("{w}x{h} text {k}: {p:?}");
                assert!(p.clock.1 >= 0.0, "{at}");
                assert!(p.date_y < p.avatar.1 - p.avatar.0 / 2.0, "{at}");
                assert!(p.name_y > p.avatar.1 + p.avatar.0 / 2.0 && p.name_y < p.field.1, "{at}");
                assert!(p.message.1 + p.message.3 <= p.music.1, "{at}");
                assert!(p.music.1 + p.music.3 <= p.foot.1, "{at}");
            }
        }
        lite_ui::theme::set_text_scale(1.0);
    }

    #[test]
    fn wrong_passwords_slow_down() {
        let s: Vec<u64> = (0..12).map(|n| wait_after(n).as_secs()).collect();
        assert_eq!(s, [0, 0, 0, 2, 4, 8, 16, 30, 30, 30, 30, 30]);
    }
}
