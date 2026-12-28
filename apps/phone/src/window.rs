//! The window: the code a phone scans, the number to compare, the phones and their files.
//!
//! It keeps nothing: it shows the status the service writes (service.rs, `show`), read again
//! at each `status` message, and sends it its messages. With no phone yet it shows a code
//! at once.

use std::path::{Path, PathBuf};
use std::time::Duration;

use lite_core::bus;
use lite_ui::access::{self, Info};
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec, BTN_LEFT};
use lite_ui::button::{Button, ButtonKind, IconButton, ICON, PILL_H};
use lite_ui::canvas::clipped;
use lite_ui::chrome::{self, MenuEntry};
use lite_ui::dialog::Confirm;
use lite_ui::dnd::Dropped;
use lite_ui::feedback::{self, Toast};
use lite_ui::filechooser::{Event, FileChooser, Options};
use lite_ui::geom::inflate;
use lite_ui::head::still_tone;
use lite_ui::parts::{self, PageTitle, ROW_PAD, ROW_TWO};
use lite_ui::scroll::Scroll;
use lite_ui::tiny_skia::Pixmap;
use lite_ui::tint::Tint;
use lite_ui::top::{self, Fill, Top};
use lite_ui::{data, i18n, icon, inside, keys, media, qr, theme, Canvas, Key, Text, Weight, R};
use serde_json::Value;

use crate::{APP, WINDOW};

/// The app's own hue.
const OWN: Tint = Tint::new(190.0, 0.05);
const GAP: f32 = 22.0;
const FOOT: f32 = 24.0;
const PAGE_W: f32 = 760.0;
const QR: u32 = 216;
const BODY: f32 = 14.5;
const CODE: f32 = 22.0;
const NUMBER: f32 = 44.0;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Hit {
    Add,
    More,
    Again,
    Yes,
    No,
    /// A phone, by its place.
    Row(usize),
    Ring(usize),
    Send(usize),
    Forget(usize),
    Cancel,
    Ok,
}

/// What stands over the phones.
#[derive(Clone, PartialEq, Debug, Default)]
enum Pairing {
    #[default]
    None,
    /// The service is making a code.
    Starting,
    Code(String),
    Number(String, String),
    Failed(&'static str),
}

struct Phone {
    id: String,
    name: String,
    here: bool,
}

struct Page {
    id: Id,
    size: (f32, f32),
    text: Text,
    top: Top<Hit>,
    title: PageTitle,
    scroll: Scroll,
    /// The phones and what stands over them; from the top of the list, before scrolling.
    list: R,
    pairing: Pairing,
    qr: Option<(String, Pixmap)>,
    phones: Vec<Phone>,
    file: Value,
    /// The service answers.
    on: bool,
    ask: Option<(Confirm, String)>,
    chooser: Option<(FileChooser, String)>,
    toast: Toast,
    fx: Fades<Hit>,
    moving: bool,
    hits: Vec<(R, Hit)>,
    pointer: (f32, f32),
}

fn tr(key: &str) -> &'static str {
    i18n::tn("lite.phone", key)
}

fn tell(msg: &str) -> bool {
    bus::send(APP, msg)
}

/// The service, started when it does not run.
fn wake() -> bool {
    if tell("ping") {
        return true;
    }
    crate::start_service();
    (0..30).any(|_| {
        std::thread::sleep(Duration::from_millis(50));
        tell("ping")
    })
}

fn failed(why: &str) -> &'static str {
    match why {
        "refused" => "failed.refused",
        "expired" => "failed.expired",
        "lost" => "failed.lost",
        _ => "failed.unfound",
    }
}

impl Page {
    fn read(&mut self) {
        let v: Value = std::fs::read(crate::status()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let s = |v: &Value| v.as_str().unwrap_or("").to_string();
        self.phones = v["phones"].as_array().into_iter().flatten().map(|p| Phone { id: s(&p["id"]), name: s(&p["name"]), here: p["here"] == true }).collect();
        self.file = v["file"].clone();
        let p = &v["pairing"];
        self.pairing = if let Some(link) = p["link"].as_str() {
            if self.qr.as_ref().is_none_or(|(l, _)| l != link) {
                self.qr = tsassist::qr_matrix(link).and_then(|m| qr::pixmap(m.width, &m.dark, QR)).map(|pm| (link.to_string(), pm));
            }
            Pairing::Code(s(&p["code"]))
        } else if p["number"].is_string() {
            Pairing::Number(s(&p["name"]), s(&p["number"]))
        } else if let Some(why) = p["why"].as_str() {
            Pairing::Failed(failed(why))
        } else {
            if let Some(name) = p["paired"].as_str() {
                self.toast.show(i18n::tf("lite.phone.paired", &[("name", name)]), false);
                tell("cancel");
            }
            Pairing::None
        };
        if self.pairing == Pairing::None && self.phones.is_empty() && self.on {
            self.show();
        }
    }

    fn show(&mut self) {
        self.pairing = Pairing::Starting;
        tell("show");
    }

    fn fill(&self) -> Fill<'static, Hit> {
        Fill { new: (self.pairing == Pairing::None && !self.phones.is_empty()).then(|| (Hit::Add, "ui/plus", tr("add"))), ..Fill::default() }
    }

    fn page(&self) -> (f32, f32) {
        let pad = parts::page_pad(self.size.0);
        (pad, (self.size.0 - 2.0 * pad).min(PAGE_W))
    }

    fn layout(&mut self) {
        let (w, h) = self.size;
        let fill = self.fill();
        self.top.layout(&self.text, w, &fill);
        let (x, page) = self.page();
        self.title.layout(&self.text, (x, parts::DETAILS_TOP, page), parts::title_size(w), tr("title"), "", 0);
        let y = (parts::DETAILS_TOP + self.title.h + GAP).round();
        self.list = (0.0, y, w, (h - y).max(0.0));
        // Painted once on nothing to know how tall it is.
        let tall = self.content(None);
        self.scroll.layout(tall + FOOT, self.list.3);
        let win = self.size;
        if let Some((c, _)) = &mut self.ask {
            c.layout(&self.text, win.0, win.1);
        }
        if let Some((fc, _)) = &mut self.chooser {
            fc.layout(&self.text, win.0, win.1);
        }
    }

    /// Words over as many lines as they need; the height they take.
    #[allow(clippy::too_many_arguments)]
    fn words(&mut self, cv: Option<&mut Canvas>, s: &str, x: f32, y: f32, w: f32, size: f32, weight: Weight, ink: &str) -> f32 {
        let mut lines = Vec::new();
        self.text.wrap(s, size, weight, w, &mut lines);
        let step = theme::line(size * 1.4);
        if let Some(cv) = cv {
            let color = theme::current().color(ink);
            for (i, (a, b)) in lines.iter().enumerate() {
                self.text.draw(cv, s[*a..*b].trim_end(), x, y + i as f32 * step + size, size, weight, color);
            }
        }
        lines.len() as f32 * step
    }

    fn button(&mut self, cv: &mut Canvas, x: f32, y: f32, label: &str, kind: ButtonKind, hit: Hit) -> f32 {
        let b = Button::new(label, kind);
        let r = (x, y, b.width(&self.text), PILL_H);
        b.paint(cv, &mut self.text, r, self.fx.get(hit));
        self.hits.push((r, hit));
        r.0 + r.2
    }

    /// Everything under the title, painted when there is a canvas; how tall it is.
    fn content(&mut self, mut cv: Option<&mut Canvas>) -> f32 {
        let (x, w) = self.page();
        let top = self.list.1 - if cv.is_some() { self.scroll.offset() } else { 0.0 };
        let mut y = top;
        match self.pairing.clone() {
            Pairing::None => {
                if !self.on {
                    y += self.words(cv.as_deref_mut(), tr("off"), x, y, w, BODY, Weight::Regular, "palette.muted") + GAP;
                }
            }
            Pairing::Starting => y += QR as f32 + GAP,
            Pairing::Code(code) => {
                let side = self.qr.as_ref().map_or(QR as f32, |(_, p)| p.width() as f32);
                if let (Some(cv), Some((_, pm))) = (cv.as_deref_mut(), &self.qr) {
                    qr::paint(cv, pm.as_ref(), x, y);
                }
                // Beside the code, or under it in a narrow window.
                let beside = w >= side + 240.0;
                let (tx, tw) = if beside { (x + side + 28.0, w - side - 28.0) } else { (x, w) };
                let mut ty = if beside { y } else { y + side + GAP };
                if let Some(cv) = cv.as_deref_mut() {
                    media::heading(cv, &mut self.text, tx, ty + media::HEADING, tr("scan"), tw);
                }
                ty += media::HEADING + 14.0;
                ty += self.words(cv.as_deref_mut(), tr("scan.body"), tx, ty, tw, BODY, Weight::Regular, "palette.muted") + 10.0;
                ty += self.words(cv.as_deref_mut(), &code, tx, ty, tw, CODE, Weight::Mono, "palette.text");
                y = ty.max(y + side) + GAP;
            }
            Pairing::Number(name, number) => {
                // In threes, as the phone shows it.
                let number = if number.len() == 6 { format!("{} {}", &number[..3], &number[3..]) } else { number };
                y += self.words(cv.as_deref_mut(), &i18n::tf("lite.phone.same", &[("name", &name)]), x, y, w, media::HEADING, Weight::Bold, "palette.text") + 6.0;
                y += self.words(cv.as_deref_mut(), &number, x, y, w, NUMBER, Weight::Mono, "palette.text") + 6.0;
                y += self.words(cv.as_deref_mut(), tr("same.body"), x, y, w, BODY, Weight::Regular, "palette.muted") + 16.0;
                if let Some(cv) = cv.as_deref_mut() {
                    let bx = self.button(cv, x, y, tr("yes"), ButtonKind::Primary, Hit::Yes);
                    self.button(cv, bx + 10.0, y, tr("no"), ButtonKind::Secondary, Hit::No);
                }
                y += PILL_H + GAP;
            }
            Pairing::Failed(why) => {
                y += self.words(cv.as_deref_mut(), tr(why), x, y, w, media::HEADING, Weight::Bold, "palette.text") + 14.0;
                if let Some(cv) = cv.as_deref_mut() {
                    self.button(cv, x, y, tr("again"), ButtonKind::Primary, Hit::Again);
                }
                y += PILL_H + GAP;
            }
        }
        let h = theme::line(ROW_TWO);
        for i in 0..self.phones.len() {
            if let Some(cv) = cv.as_deref_mut() {
                self.phone(cv, i, (x - ROW_PAD, y, w + 2.0 * ROW_PAD, h));
            }
            y += h;
        }
        if self.file.is_object() {
            y += GAP;
            if let Some(cv) = cv {
                self.last_file(cv, (x, y, w, h));
            }
            y += h;
        }
        y - top
    }

    fn phone(&mut self, cv: &mut Canvas, i: usize, r: R) {
        let all = [(Hit::Ring(i), "ui/bell", "ring"), (Hit::Send(i), "ui/send", "send"), (Hit::Forget(i), "ui/trash", "forget")];
        self.hits.push((r, Hit::Row(i)));
        let lit = all.iter().map(|(h, ..)| self.fx.get(*h)).fold(self.fx.get(Hit::Row(i)), f32::max);
        data::row_ground(cv, r, false, lit);
        let p = &self.phones[i];
        let color = theme::current().color(if p.here { "palette.text" } else { "palette.muted" });
        icon::draw(cv, "ui/phone", r.0 + ROW_PAD + 12.0, r.1 + r.3 / 2.0, 24.0, color);
        let x = r.0 + ROW_PAD + 24.0 + 14.0;
        let end = r.0 + r.2 - ROW_PAD - all.len() as f32 * (ICON + 4.0);
        parts::row_text(cv, &mut self.text, r, x, end - 8.0 - x, &p.name, tr(if p.here { "here" } else { "away" }), false);
        for (n, (hit, name, label)) in all.into_iter().enumerate() {
            let b = (end + 4.0 + n as f32 * (ICON + 4.0), (r.1 + (r.3 - ICON) / 2.0).round(), ICON, ICON);
            access::add(cv, b, || Info::button(tr(label)));
            IconButton::new(name).paint(cv, b, self.fx.get(hit));
            self.hits.push((b, hit));
        }
    }

    fn last_file(&mut self, cv: &mut Canvas, r: R) {
        let f = &self.file;
        let out = f["out"] == true;
        let (done, size) = (f["done"].as_f64().unwrap_or(0.0), f["size"].as_f64().unwrap_or(0.0));
        let how = match (f["end"] == true, f["why"].as_str()) {
            (false, _) => tr(if out { "sending" } else { "getting" }),
            (_, None) => tr(if out { "sent" } else { "got" }),
            (_, Some("away" | "lost")) => tr("waits"),
            _ => tr("unsent"),
        };
        let color = theme::current().color("palette.muted");
        icon::draw(cv, if out { "ui/upload" } else { "ui/download" }, r.0 + 12.0, r.1 + r.3 / 2.0, 24.0, color);
        let x = r.0 + 24.0 + 14.0;
        parts::row_text(cv, &mut self.text, r, x, r.0 + r.2 - x, f["name"].as_str().unwrap_or(""), how, false);
        if f["end"] != true && size > 0.0 {
            feedback::progress(cv, (x, r.1 + r.3, r.0 + r.2 - x, 4.0), (done / size) as f32, false);
        }
    }

    fn paint_all(&mut self, cv: &mut Canvas) {
        self.hits.clear();
        still_tone(cv, (0.0, 0.0, self.size.0, 300.0));
        self.title.paint(cv, &mut self.text, 0.0);
        let list = self.list;
        self.scroll.pane(cv, list);
        clipped(cv, list, |cv| {
            self.content(Some(cv));
            self.scroll.paint_bar(cv, list);
        });
        let fill = self.fill();
        let fx = &self.fx;
        self.top.paint(cv, &mut self.text, &fill, None, true, |k| fx.get(k), fx.get(Hit::More));
        self.hits.extend(self.top.hits().map(|(r, k)| (r, k.unwrap_or(Hit::More))));
        let win = (0.0, 0.0, self.size.0, self.size.1);
        self.toast.paint(cv, &mut self.text);
        if let Some((c, _)) = &self.ask {
            c.paint(cv, &mut self.text, win, [fx.get(Hit::Cancel), fx.get(Hit::Ok)]);
            self.hits = vec![(c.cancel_r, Hit::Cancel), (c.ok_r, Hit::Ok)];
        }
        if let Some((fc, _)) = &mut self.chooser {
            fc.paint(cv, &mut self.text);
        }
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        let on = |h: Hit| matches!(h, Hit::Add | Hit::More | Hit::Cancel | Hit::Ok) || inside(self.list, x, y);
        self.hits.iter().rev().find(|(r, h)| inside(*r, x, y) && on(*h)).map(|(_, h)| *h)
    }

    /// Something that moves the page changed.
    fn again(&mut self, cx: &mut Cx<Self>) {
        self.layout();
        self.toast.place(&self.text, self.size.0, self.size.1);
        cx.mark(self.id);
    }

    /// To the phone with that id, or with none to the one that is here, or the first.
    fn send(&mut self, id: Option<&str>, files: &[PathBuf]) -> bool {
        let to = id.map(String::from).or_else(|| self.phones.iter().find(|p| p.here).or(self.phones.first()).map(|p| p.id.clone()));
        let Some(to) = to else { return false };
        files.iter().filter(|f| f.is_file()).filter(|f| tell(&format!("send {to} {}", f.display()))).count() > 0
    }

    fn press(&mut self, cx: &mut Cx<Self>, hit: Hit) {
        app::trace_input(format_args!("acted {hit:?}"));
        match hit {
            Hit::Add | Hit::Again => self.show(),
            Hit::More => {
                let fill = self.fill();
                self.top.toggle_menu(&self.text, &fill, self.size);
            }
            Hit::Yes | Hit::No => {
                tell(if hit == Hit::Yes { "yes" } else { "no" });
            }
            Hit::Row(_) => return,
            Hit::Ring(i) => {
                let p = &self.phones[i];
                tell(&format!("ring {}", p.id));
                self.toast.show(i18n::tf("lite.phone.ringing", &[("name", &p.name)]), false);
            }
            Hit::Send(i) => {
                let mut fc = FileChooser::open(Options::open(true));
                fc.layout(&self.text, self.size.0, self.size.1);
                self.chooser = Some((fc, self.phones[i].id.clone()));
            }
            Hit::Forget(i) => {
                let p = &self.phones[i];
                self.ask = Some((Confirm::new(i18n::tf("lite.phone.forget.ask", &[("name", &p.name)]), tr("forget"), i18n::t("common.cancel"), true), p.id.clone()));
            }
            Hit::Cancel => self.ask = None,
            Hit::Ok => {
                if let Some((_, id)) = self.ask.take() {
                    tell(&format!("forget {id}"));
                }
            }
        }
        self.fx.reset();
        self.again(cx);
    }

    fn chosen(&mut self, cx: &mut Cx<Self>, ev: Event) {
        match ev {
            Event::Chosen(files) => {
                if let Some((_, id)) = self.chooser.take() {
                    self.send(Some(&id), &files);
                }
                self.again(cx);
            }
            Event::Cancel => {
                self.chooser = None;
                cx.mark(self.id);
            }
            Event::Repaint(Some(r)) => cx.mark_area(self.id, r),
            Event::Repaint(None) => cx.mark(self.id),
            Event::None => {}
        }
    }

    fn menu(&self) -> Vec<(Hit, MenuEntry)> {
        vec![(Hit::Add, MenuEntry::action(0, tr("add"), Some("ui/plus")))]
    }
}

impl App for Page {
    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        self.paint_all(cv);
    }

    fn configured(&mut self, _cx: &mut Cx<Self>, _id: Id, w: u32, h: u32) {
        self.size = (w as f32, h as f32);
        self.layout();
        self.toast.place(&self.text, self.size.0, self.size.1);
    }

    fn targets(&self, _id: Id, out: &mut lite_ui::nav::Targets) {
        out.hits(&self.hits);
    }

    fn window_menu(&self, _id: Id) -> Vec<MenuEntry> {
        chrome::numbered(self.menu())
    }

    fn window_menu_run(&mut self, cx: &mut Cx<Self>, _id: Id, action: u32) {
        if let Some(hit) = chrome::pick(self.menu(), action) {
            self.press(cx, hit);
        }
    }

    /// `status`: the service has something new; `open <file>`: to send, one a line.
    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        if let Some(files) = msg.strip_prefix("send ") {
            let files: Vec<PathBuf> = files.lines().map(PathBuf::from).collect();
            self.send(None, &files);
        } else if msg == "status" {
            self.read();
            self.again(cx);
        }
    }

    fn takes_drops(&self) -> bool {
        true
    }

    fn drag_over(&mut self, _cx: &mut Cx<Self>, _id: Id, at: Option<(f32, f32)>, picture: bool) -> bool {
        at.is_some() && !picture && !self.phones.is_empty()
    }

    fn dropped(&mut self, _cx: &mut Cx<Self>, _id: Id, at: (f32, f32), what: Dropped) {
        if let Dropped::Files(files) = what {
            let on = self.hits.iter().find_map(|(r, h)| match h {
                Hit::Row(i) if inside(*r, at.0, at.1) => Some(self.phones[*i].id.clone()),
                _ => None,
            });
            self.send(on.as_deref(), &files);
        }
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if let Some((fc, _)) = &mut self.chooser {
            let ev = fc.pointer(&self.text, ev, cx.modifiers());
            return self.chosen(cx, ev);
        }
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                self.pointer = (x, y);
                self.fx.hover(self.hit_at(x, y));
            }
            Pointer::Leave => _ = self.fx.hover(None),
            Pointer::Press { button: BTN_LEFT, x, y } => match self.hit_at(x, y) {
                Some(hit) => self.press(cx, hit),
                None if self.ask.is_some() => {}
                // The top stands for a title bar: dragging it moves the window.
                None if y < top::H => cx.begin_move(id),
                None => {}
            },
            Pointer::Scroll { dy } if self.ask.is_none() && inside(self.list, self.pointer.0, self.pointer.1) => {
                if self.scroll.by(dy) {
                    cx.mark_scroll(id, self.list, &self.scroll);
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if let Some((fc, _)) = &mut self.chooser {
            let ev = fc.key(k);
            return self.chosen(cx, ev);
        }
        match k.code {
            keys::code::ESC if self.ask.is_some() => self.press(cx, Hit::Cancel),
            keys::code::ENTER if self.ask.is_some() => self.press(cx, Hit::Ok),
            // Another phone after all not: the code goes.
            keys::code::ESC if self.pairing != Pairing::None && !self.phones.is_empty() => {
                tell("cancel");
            }
            _ if k.ctrl && k.letter == Some('n') && self.fill().new.is_some() => self.press(cx, Hit::Add),
            _ => {}
        }
    }

    fn wake_in(&self) -> Option<Duration> {
        self.toast.deadline().map(|d| d.saturating_duration_since(std::time::Instant::now()))
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        if self.toast.expire(std::time::Instant::now()) {
            cx.mark(self.id);
        }
        if let Some((fc, _)) = &mut self.chooser {
            let ev = fc.tick();
            self.chosen(cx, ev);
        }
        let running = self.fx.running();
        self.moving = !running.is_empty();
        for (r, _) in self.hits.iter().filter(|(_, h)| running.contains(h)) {
            cx.mark_area(self.id, inflate(*r, 2.0));
        }
        cx.mark_scroll(self.id, self.list, &self.scroll);
    }

    fn animating(&self, _id: Id) -> bool {
        self.moving || self.scroll.running() || self.chooser.as_ref().is_some_and(|(fc, _)| fc.animating())
    }
}

/// Opens the window, or gives `files` to the one that is open.
pub fn run(files: &[PathBuf]) {
    let files: Vec<String> = files.iter().filter_map(|f| std::path::absolute(f).ok()).filter(|f: &PathBuf| Path::is_file(f)).map(|f| f.display().to_string()).collect();
    if bus::send(WINDOW, "status") {
        if !files.is_empty() {
            bus::send(WINDOW, &format!("send {}", files.join("\n")));
        }
        return;
    }
    let on = wake();
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    app::run(WINDOW, |cx: &mut Cx<Page>| {
        let size = (760, 560);
        let id = cx.open_window(WindowSpec { app_id: WINDOW, title: tr("title").to_string(), size, min_size: (320, 420) });
        cx.set_window_controls(id, Some(top::CY));
        cx.set_tint(id, Some(OWN));
        let mut p = Page {
            id,
            size: (size.0 as f32, size.1 as f32),
            text: Text::new(),
            top: Top::default(),
            title: PageTitle::default(),
            scroll: Scroll::default(),
            list: R::default(),
            pairing: Pairing::None,
            qr: None,
            phones: Vec::new(),
            file: Value::Null,
            on,
            ask: None,
            chooser: None,
            toast: Toast::default(),
            fx: Fades::default(),
            moving: false,
            hits: Vec::new(),
            pointer: (0.0, 0.0),
        };
        // What an earlier window left there: a code nobody sees is no code.
        tell("cancel");
        p.read();
        if !files.is_empty() {
            p.send(None, &files.iter().map(PathBuf::from).collect::<Vec<_>>());
        }
        p
    });
    tell("closed");
}
