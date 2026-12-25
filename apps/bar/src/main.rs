//! lite-bar: the top bar.
//!
//! Left: the launcher button. Center: the date and time (a click opens the
//! calendar) and the weather. Right: the workspaces ([`workspaces`]), the
//! sound, network, Bluetooth and battery chips ([`status`]) and the power
//! button. The chips, the clock and the weather open their menus in lite-quick;
//! the button of the open panel or menu stays lit.
//!
//! Messages: `opened <app>` and `closed <app>` (a panel opened or closed; a
//! lite-quick menu reports itself as `lite-quick:<menu>`), `status` (volume or
//! network changed elsewhere), `weather` (a menu wants a fresh reading).
//!
//! `lite-bar workspace next|prev|new` steps through the workspaces (gestures,
//! keys). The weather is fetched by `lite-bar-weather` ([`status`]).
//!
//! After the left buttons: the focused window's name and its menus ([`appmenu`]).
//! The bar also runs the tiles of Settings › Desktop › Layout ([`tiling`]);
//! `lite-bar tiling on|off|toggle` is the setting for a key.

mod appmenu;
mod peek;
mod seams;
mod status;
mod tiling;
mod workspaces;

use std::time::Duration;

use lite_core::theme::{c, n, BAR_H};
use lite_core::bus;
use lite_ui::i18n;
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, LayerSpec, Pointer, BTN_LEFT, BTN_RIGHT};
use lite_ui::canvas::fill_rect;
use lite_ui::{icons, inside, widgets, Canvas, Text, Weight, R};
use chrono::{DateTime, Datelike, Local, Timelike};

/// The bar's buttons: two apps, the clock and the chips (menus of lite-quick),
/// and the workspaces.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Button {
    Launcher,
    Clock,
    Chip(status::Chip),
    Workspace(usize),
    /// The notification center (lite-notifications).
    Bell,
    /// The on-screen keyboard (lite-keyboard, when it is on in its settings).
    Keyboard,
    /// A screen recording is on (lite-capture): a press stops it, the right
    /// button shows its controls.
    Recording,
    Power,
}

impl Button {
    /// The lite-quick menu it opens.
    fn menu(self) -> Option<&'static str> {
        match self {
            Button::Clock => Some("calendar"),
            Button::Chip(k) => Some(k.menu()),
            _ => None,
        }
    }

    /// Whether `open` (what the panels reported) is this button's.
    fn is_open(self, open: Option<&str>) -> bool {
        let Some(open) = open else { return false };
        match self {
            Button::Launcher => open == bus::LAUNCHER,
            Button::Power => open == bus::POWER,
            Button::Bell => open == bus::NOTIFICATIONS,
            _ => self.menu().is_some_and(|m| open.strip_prefix(bus::QUICK).and_then(|r| r.strip_prefix(':')) == Some(m)),
        }
    }
}

struct Bar {
    text: Text,
    buttons: Vec<(R, Button)>,
    hover: Option<Button>,
    fx: Fades<Button>,
    fx_running: bool,
    /// The panel app that is open, as the panels report it.
    open: Option<String>,
    /// The status chips and the weather.
    st: status::Status,
    ws: workspaces::Workspaces,
    /// The workspace pills as painted, with their names.
    ws_zones: Vec<(R, String)>,
    minute: u32,
    /// The focused window's menu.
    wmenu: appmenu::WindowMenu,
    /// What drags the gaps between tiles.
    strips: seams::Strips,
    /// The bar over a full screen window.
    peek: peek::Peek,
    /// The SwayFX commands last sent for the theme's blur.
    glass_sent: String,
    /// lite-notifications is installed: the bell shows.
    bell: bool,
    /// What lite-keyboard reported: shown or hidden; `None` when it is off.
    keyboard: Option<bool>,
    /// What lite-notifications reported: unread notifications, Do not disturb.
    notif: (usize, bool),
    /// What lite-capture reported: a screen recording is on (`Some(paused)`).
    recording: Option<bool>,
}

/// A recording lite-capture left in its live file (the bar started after it).
fn capture_live() -> Option<bool> {
    let p = std::path::PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join("lite/capture.live");
    let s = std::fs::read_to_string(p).ok()?;
    // A flat JSON object written by lite-capture: `"key":value` pairs.
    let field = |k: &str| {
        let at = s.find(&format!("\"{k}\":"))? + k.len() + 3;
        let v = s[at..].split([',', '}']).next()?.trim();
        Some(v.trim_matches('"').to_string())
    };
    let pid = field("pid")?;
    if pid.is_empty() || !std::path::Path::new(&format!("/proc/{pid}")).exists() {
        return None;
    }
    match field("state")?.as_str() {
        "recording" | "starting" => Some(false),
        "paused" => Some(true),
        _ => None,
    }
}

/// The blur behind the bar, where the compositor takes a region for it.
fn blur_region(cx: &mut Cx<Bar>, id: Id) {
    lite_ui::glass::set_region(cx, id, &[((0.0, 0.0, 1.0e5, BAR_H as f32), 0.0)]);
}

/// Under SwayFX: brings its blur (radius, passes, on or off) in line with the
/// theme; sends only what changed since `sent`.
fn sync_swayfx(sent: &mut String) {
    let cmds = lite_ui::glass::swayfx_commands();
    if cmds.is_empty() {
        return;
    }
    let all = cmds.join("; ");
    if *sent != all {
        lite_core::sway::run_once(&all);
        *sent = all;
    }
}


impl App for Bar {
    /// The window menu's drop-downs go from title to title with the arrows themselves.
    fn own_key(&self, _id: Id, _k: &lite_ui::Key) -> bool {
        self.wmenu.is_open()
    }

    fn paint(&mut self, id: Id, cv: &mut Canvas) {
        if self.strips.has(id) || self.peek.is_strip(id) {
            return; // See-through.
        }
        // The bar and its menu surface both start at the screen's corner.
        lite_ui::glass::set_origin(Some((0.0, 0.0)));
        if self.wmenu.is_menu(id) {
            return self.wmenu.paint(id, cv, &mut self.text);
        }
        let w = cv.width() as f32;
        let bg = c("bar.background");
        let (fg, dim, ink) = (c("bar.text"), c("bar.date"), c("bar.icon"));
        let (hover, open_k) = (n("bar.hover"), n("bar.open"));
        lite_ui::glass::fill(cv, lite_ui::glass::Kind::Bar, (0.0, 0.0, w, BAR_H as f32), 0.0, bg);
        fill_rect(cv, 0.0, BAR_H as f32 - 1.0, w, 1.0, c("bar.border"));
        self.buttons.clear();
        let open = self.open.clone();
        let fx = &self.fx;
        let button_bg = |cv: &mut Canvas, r: R, b: Button| {
            if b.is_open(open.as_deref()) {
                widgets::highlight(cv, r, 8.0, open_k, 1.0);
            } else {
                widgets::highlight(cv, r, 8.0, hover, fx.get(b));
            }
        };

        // Launcher button.
        let lb = (6.0, 3.0, 36.0, 24.0);
        button_bg(cv, lb, Button::Launcher);
        icons::launcher(cv, lb.0 + lb.2 / 2.0, lb.1 + lb.3 / 2.0, 18.0, ink);
        self.buttons.push((lb, Button::Launcher));

        let left_end = self.buttons.iter().map(|(r, _)| r.0 + r.2).fold(0.0, f32::max);

        // The date and time in the middle: a click opens the calendar.
        let now = Local::now();
        let time = format!("{:02}:{:02}", now.hour(), now.minute());
        let date = short_date(&now);
        let tw = self.text.width(&time, 14.0, Weight::Medium);
        let dw = self.text.width(&date, 13.0, Weight::Regular);
        let cw = (dw + 8.0 + tw + 20.0).round();
        let cr = (((w - cw) / 2.0).round(), 3.0, cw, 24.0);
        button_bg(cv, cr, Button::Clock);
        self.text.draw(cv, &date, cr.0 + 10.0, 20.0, 13.0, Weight::Regular, dim);
        self.text.draw(cv, &time, (cr.0 + 10.0 + dw + 8.0).round(), 20.0, 14.0, Weight::Medium, fg);
        self.buttons.push((cr, Button::Clock));
        // The focused window's menus, after the left buttons.
        self.wmenu.paint_titles(cv, &mut self.text, left_end + 6.0, cr.0 - 12.0, BAR_H as f32);

        // Power button, right edge.
        let pb = (w - 38.0, 3.0, 32.0, 24.0);
        button_bg(cv, pb, Button::Power);
        icons::power(cv, pb.0 + pb.2 / 2.0, pb.1 + pb.3 / 2.0, 18.0, ink);
        self.buttons.push((pb, Button::Power));

        // The bell of the notification center, with a dot while something is unread.
        let mut right = pb.0 - 4.0;
        if self.bell {
            let bb = (right - 32.0, 3.0, 32.0, 24.0);
            button_bg(cv, bb, Button::Bell);
            let (bx, by) = (bb.0 + bb.2 / 2.0, bb.1 + bb.3 / 2.0);
            lite_ui::icon::draw(cv, if self.notif.1 { "ui/bell-off" } else { "ui/bell" }, bx, by, 17.0, ink);
            if self.notif.0 > 0 && !self.notif.1 {
                lite_ui::canvas::fill_circle(cv, bx + 6.0, by - 6.0, 3.5, c("palette.accent"));
            }
            self.buttons.push((bb, Button::Bell));
            right = bb.0 - 2.0;
        }
        // A screen recording: a red dot (a pause sign while paused); a press stops it.
        if let Some(paused) = self.recording {
            let rb = (right - 32.0, 3.0, 32.0, 24.0);
            button_bg(cv, rb, Button::Recording);
            let red = c("palette.danger");
            lite_ui::icon::draw(cv, if paused { "ui/pause" } else { "ui/record" }, rb.0 + rb.2 / 2.0, rb.1 + rb.3 / 2.0, 17.0, red);
            self.buttons.push((rb, Button::Recording));
            right = rb.0 - 2.0;
        }
        // The on-screen keyboard's button.
        if let Some(shown) = self.keyboard {
            let kb = (right - 32.0, 3.0, 32.0, 24.0);
            if shown {
                widgets::highlight(cv, kb, 8.0, open_k, 1.0);
            } else {
                button_bg(cv, kb, Button::Keyboard);
            }
            lite_ui::icon::draw(cv, "ui/keyboard", kb.0 + kb.2 / 2.0, kb.1 + kb.3 / 2.0, 17.0, ink);
            self.buttons.push((kb, Button::Keyboard));
            right = kb.0 - 2.0;
        }
        // The status chips (LiteAura's glyphs), then the workspaces.
        let (chips, x) = self.st.paint_right(cv, right, &mut |cv, r, k| button_bg(cv, r, Button::Chip(k)));
        self.buttons.extend(chips.into_iter().map(|(r, k)| (r, Button::Chip(k))));
        let ww = self.ws.width(&self.text);
        // The weather after the clock, where a narrow screen leaves it the room.
        let room = x - 10.0 - ww - 6.0;
        if let Some(r) = self.st.paint_weather(cv, &mut self.text, cr.0 + cr.2 + 2.0, room, &mut |cv, r, k| button_bg(cv, r, Button::Chip(k))) {
            self.buttons.push((r, Button::Chip(status::Chip::Weather)));
        }
        self.ws_zones = if ww > 0.0 { self.ws.paint(cv, &mut self.text, (x - 10.0 - ww).round(), &|i| fx.get(Button::Workspace(i))) } else { Vec::new() };
        self.buttons.extend(self.ws_zones.iter().enumerate().map(|(i, (r, _))| (*r, Button::Workspace(i))));
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if self.peek.is_strip(id) {
            return self.peek.strip_pointer(&ev);
        }
        if self.wmenu.is_menu(id) {
            if matches!(ev, Pointer::Enter { .. }) {
                self.peek.bar_pointer(true);
            }
            self.wmenu.pointer(cx, &self.text, ev);
            if !self.wmenu.is_open() {
                cx.mark(0);
            }
            return;
        }
        if self.strips.has(id) {
            let wmenu = &mut self.wmenu;
            if self.strips.pointer(cx, id, ev, |s| wmenu.seam_edge(s)) {
                self.pull_seam();
                self.strips.drop_it();
                self.wmenu.seam_dropped();
            }
            return;
        }
        let at = |b: &Bar, x: f32, y: f32| b.buttons.iter().find(|(r, _)| inside(*r, x, y)).map(|(_, b)| *b);
        match ev {
            Pointer::Enter { .. } => self.peek.bar_pointer(true),
            Pointer::Leave => self.peek.bar_pointer(false),
            _ => {}
        }
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                self.hover = at(self, x, y);
                self.fx.hover(self.hover);
                if self.wmenu.hover_at(Some((x, y))) {
                    cx.mark_area(id, self.wmenu.area().unwrap_or_default());
                }
            }
            Pointer::Leave => {
                self.hover = None;
                self.fx.hover(None);
                if self.wmenu.hover_at(None) {
                    cx.mark_area(id, self.wmenu.area().unwrap_or_default());
                }
            }
            Pointer::Press { button: BTN_LEFT, x, y } if self.wmenu.press(cx, x, y) => cx.mark(id),
            Pointer::Press { button: BTN_LEFT, x, y } => {
                let Some((r, b)) = self.buttons.iter().find(|(r, _)| inside(*r, x, y)).copied() else { return };
                match b {
                    // A panel's own button closes it; any other opens its app.
                    Button::Launcher => bus::send_or_start(bus::LAUNCHER, "toggle"),
                    Button::Power => bus::send_or_start(bus::POWER, "toggle"),
                    Button::Bell => bus::send_or_start(bus::NOTIFICATIONS, &format!("toggle {} {}{}", r.0, r.2, self.wmenu.over())),
                    Button::Keyboard => bus::send_or_start(bus::KEYBOARD, "toggle"),
                    Button::Recording => {
                        bus::send("lite-capture", "stop");
                    }
                    // A menu opens under its button.
                    Button::Clock | Button::Chip(_) => {
                        let menu = b.menu().unwrap_or("sound");
                        bus::send_or_start(bus::QUICK, &format!("toggle {menu} {} {}{}", r.0, r.2, self.wmenu.over()));
                    }
                    Button::Workspace(i) => {
                        if let Some((_, name)) = self.ws_zones.get(i).cloned() {
                            self.ws.switch(&name);
                        }
                    }
                }
                let _ = cx;
            }
            // The recording's controls: pause, marker, stop.
            Pointer::Press { button: BTN_RIGHT, x, y } if at(self, x, y) == Some(Button::Recording) => {
                bus::send("lite-capture", "controls");
            }
            _ => {}
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        sync_swayfx(&mut self.glass_sent);
        cx.mark_all();
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        if self.wmenu.take_tone(cx, msg) {
            return;
        }
        if let Some(titles) = self.wmenu.message(cx, &self.text, msg) {
            if titles {
                cx.mark(0);
            }
            return;
        }
        match msg.split_once(' ') {
            Some(("opened", app)) => {
                if app == bus::LAUNCHER {
                    self.wmenu.window_may_come();
                }
                self.open = Some(app.to_string());
            }
            // lite-quick closing closes the menu it showed.
            Some(("closed", app)) if self.open.as_deref().is_some_and(|o| o.split(':').next() == Some(app)) => self.open = None,
            Some(("notifications", rest)) => {
                let mut it = rest.split_whitespace();
                let unread = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                let dnd = it.next() == Some("1");
                if self.notif == (unread, dnd) && self.bell {
                    return;
                }
                (self.notif, self.bell) = ((unread, dnd), true);
            }
            // lite-capture: "capture recording|paused|off".
            Some(("capture", state)) => {
                let to = match state {
                    "recording" => Some(false),
                    "paused" => Some(true),
                    _ => None,
                };
                if std::mem::replace(&mut self.recording, to) == to {
                    return;
                }
            }
            Some(("keyboard", state)) => {
                let to = match state {
                    "0" => Some(false),
                    "1" => Some(true),
                    _ => None,
                };
                if std::mem::replace(&mut self.keyboard, to) == to {
                    return;
                }
            }
            _ if msg == "reload" => self.wmenu.reload(cx),
            _ if msg == "status" => self.st.reread(),
            _ if msg == "weather" => {
                self.st.fetch_weather(true);
                return;
            }
            _ => return,
        }
        cx.mark(0);
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        self.pull_seam();
        let held = self.wmenu.is_open() || self.open.is_some();
        self.wmenu.peek(&mut self.peek, held);
        self.peek.watch(cx, self.wmenu.fullscreen().is_some());
        if let Some(seams) = self.wmenu.seams() {
            self.strips.show(cx, seams);
        }
        let running = self.fx.running();
        self.fx_running = !running.is_empty();
        for b in running {
            if let Some(&(r, _)) = self.buttons.iter().find(|(_, x)| *x == b) {
                cx.mark_area(0, r);
            }
        }
        let m = Local::now().minute();
        if m != self.minute {
            // Once a minute: the clock, the Wi-Fi signal, the battery, the weather when due.
            self.minute = m;
            self.st.minute();
            cx.mark(0);
        }
    }

    fn animating(&self, _id: Id) -> bool {
        self.fx_running
    }

    fn configured(&mut self, cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {
        if id == 0 {
            self.wmenu.screen_changed();
        }
        self.wmenu.configured(cx, &self.text, id, w, h);
    }

    /// The bar's output went away: it is on another one now.
    fn reopened(&mut self, cx: &mut Cx<Self>, id: Id) {
        blur_region(cx, id);
    }

    fn closed(&mut self, cx: &mut Cx<Self>, id: Id) {
        self.strips.closed(id);
        self.peek.closed(id);
        if self.wmenu.is_menu(id) {
            self.wmenu.close(cx);
            cx.mark(0);
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, key: lite_ui::Key) {
        if self.wmenu.is_open() {
            self.wmenu.key(cx, &self.text, &key);
            if !self.wmenu.is_open() {
                cx.mark(0);
            }
        }
    }

    fn fds(&self) -> Vec<std::os::fd::BorrowedFd<'_>> {
        // In this order: the window menu's sway socket, the workspaces' one, the chips'.
        let mut v: Vec<_> = self.wmenu.fd().into_iter().chain(self.ws.fd()).collect();
        v.extend(self.st.fds());
        v
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, index: usize) {
        let ws = self.wmenu.fd().is_some() as usize;
        let chips = ws + self.ws.fd().is_some() as usize;
        if index >= chips {
            if self.st.ready(index - chips) {
                cx.mark(0);
            }
            return;
        }
        if index >= ws {
            if self.ws.events() {
                cx.mark(0);
            }
            return;
        }
        // The focused window changed: repaint the trigger (and close a menu
        // that belonged to another window).
        if self.wmenu.sway_events() {
            if self.wmenu.is_open() {
                self.wmenu.close(cx);
            }
            cx.mark(0);
        }
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Local::now();
        let ms = (60 - now.second() as u64) * 1000 - now.timestamp_subsec_millis().min(999) as u64 + 20;
        let minute = Duration::from_millis(ms);
        Some([self.wmenu.wake_in(), self.peek.wake_in()].into_iter().flatten().fold(minute, Duration::min))
    }
}

impl Bar {
    fn pull_seam(&mut self) {
        if let Some((s, to)) = self.strips.step() {
            self.wmenu.pull_seam(&s, to);
        }
    }
}

/// The bar's date, "sab 19 dic" or "Sat Dec 19": names and order from the catalog.
fn short_date(d: &DateTime<Local>) -> String {
    let wd = i18n::t("lite.bar.weekdays").split(',').nth(d.weekday().num_days_from_monday() as usize).unwrap_or("");
    let m = i18n::t("lite.bar.months").split(',').nth(d.month0() as usize).unwrap_or("");
    let day = d.day().to_string();
    i18n::tf("lite.bar.date", &[("weekday", wd), ("day", &day), ("month", m)])
}

/// Whether `prog` is on the `PATH` (checked once, at start).
fn installed(prog: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(prog).is_file()))
}

fn main() {
    // The shell theme keys and built-in themes, before anything draws.
    lite_core::theme::init();
    i18n::load("lite-bar", include_str!("../i18n/en.json"));
    // The window menu's strings: LiteAura's keys, built into lite-ui.
    lite_ui::chrome::load_strings();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("workspace") {
        std::process::exit(workspaces::command(args.get(1).map(String::as_str).unwrap_or("")));
    }
    if args.first().map(String::as_str) == Some("tiling") {
        std::process::exit(tiling::command(args.get(1).map(String::as_str).unwrap_or("toggle")));
    }
    if app::command_line(bus::BAR, &["status", "weather"]) {
        // The unread count, when lite-notifications already runs (it tells
        // the bar itself when it starts later).
        bus::send(bus::NOTIFICATIONS, "state");
        bus::send(bus::KEYBOARD, "state");
        app::run(bus::BAR, |cx: &mut Cx<Bar>| {
            let id = cx.create_kept(LayerSpec::bar(BAR_H));
            blur_region(cx, id);
            let mut glass_sent = String::new();
            sync_swayfx(&mut glass_sent);
            Bar {
                glass_sent,
                text: Text::new(),
                buttons: Vec::new(),
                hover: None,
                fx: Fades::default(),
                fx_running: false,
                open: None,
                st: status::Status::new(),
                ws: workspaces::Workspaces::new(),
                ws_zones: Vec::new(),
                minute: u32::MAX,
                wmenu: appmenu::WindowMenu::new(),
                strips: seams::Strips::default(),
                peek: peek::Peek::default(),
                bell: installed(bus::NOTIFICATIONS),
                keyboard: None,
                recording: capture_live(),
                notif: (0, false),
            }
        });
    }
}
