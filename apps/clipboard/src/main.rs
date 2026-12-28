//! lite-clipboard: the clipboard's history.
//!
//! It runs with the session and remembers what was copied, text and pictures
//! ([`watch`], [`store`]): in memory only unless the user wants it kept, within a
//! size limit, and never what a password manager marks as secret. When the program
//! that copied something ends, the copy stays: this process offers it on.
//!
//! The panel (Super+V) lists it under the bar: typing searches, a click or Enter puts
//! an item back on the clipboard, a pin keeps it, the cross forgets it, the bin
//! forgets everything not pinned, the switch stops it all and empties it.
//!
//! Idle it sleeps in the poll loop; the panel's surface exists once it was opened.
//!
//! Messages: `open`, `close`, `toggle`, `clear`, `reload` (the settings changed).

mod store;
mod watch;

use std::collections::HashSet;
use std::os::fd::BorrowedFd;
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

use lite_core::overlay::Overlay;
use lite_core::theme::{c, fg};
use lite_core::{bus, Settings};
use lite_ui::anim::{Anim, Ease, Fades, FAST};
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT, BTN_MIDDLE};
use lite_ui::canvas::clipped;
use lite_ui::feedback::Empty;
use lite_ui::field::{self, FieldEvent, TextField};
use lite_ui::geom::inflate;
use lite_ui::hudmenu::{self, Row};
use lite_ui::i18n::{self, t};
use lite_ui::scroll::Scroll;
use lite_ui::theme::line;
use lite_ui::tiny_skia::Pixmap;
use lite_ui::{inside, keys, widgets, Canvas, Key, Text, Weight, R};

use store::{Kind, Store};
use watch::{Copied, Format, Watch, TEXT};

const APP: &str = bus::CLIPBOARD;
const WIDTH: f32 = 400.0;
const MARGIN: f32 = 6.0;
const PAD: f32 = 10.0;
/// A picture larger than this is not opened for the list.
const MAX_PIXELS: u64 = 40_000_000;
/// The longest text told to another app, in bytes: what fits in one message.
const SHARED: usize = 8000;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Hit {
    Search,
    ClearSearch,
    Switch,
    Bin,
    /// An item, by its number.
    Item(u64),
    Pin(u64),
    Remove(u64),
}

/// A picture made small: the item, the image's size and premultiplied pixels.
type Small = (u64, (u32, u32), u32, u32, Vec<u8>);

struct Clip {
    ov: Overlay,
    text: Text,
    settings: Settings,
    store: Store,
    watch: Option<Watch>,
    /// The item that is on the clipboard now.
    current: Option<u64>,
    query: TextField,
    /// What the search leaves, in the list's order.
    list: Vec<u64>,
    chosen: usize,
    scroll: Scroll,
    on: Anim,
    fx: Fades<Hit>,
    moving: bool,
    /// Apps told what text is copied (`subscribe <app>`): lite-phone, for the phones.
    subs: Vec<String>,
    size: (f32, f32),
    scale: f32,
    empty: Empty,
    /// Pictures already asked for.
    asked: HashSet<u64>,
    small: (Sender<Small>, Receiver<Small>),
}

/// Where the panel's parts are.
#[derive(Clone, Copy, Default)]
struct Places {
    card: R,
    search: R,
    bin: R,
    switch: R,
    list: R,
}

fn row_h() -> f32 {
    line(hudmenu::ROW_SUB_H) + 2.0
}

impl Clip {
    fn new() -> Clip {
        let settings = Settings::load();
        let on = Anim::new(settings.clipboard as u8 as f32);
        let mut c = Clip {
            ov: Overlay::new(APP, "panel.menu_backdrop"),
            text: Text::new(),
            settings,
            store: Store::default(),
            watch: None,
            current: None,
            query: TextField::new(""),
            list: Vec::new(),
            chosen: 0,
            scroll: Scroll::default(),
            on,
            fx: Fades::default(),
            moving: false,
            subs: Vec::new(),
            size: (1024.0, 568.0),
            scale: 1.0,
            empty: Empty::default(),
            asked: HashSet::new(),
            small: channel(),
        };
        c.query.focused = true;
        c.follow();
        c
    }

    fn limit(&self) -> usize {
        self.settings.clipboard_mb as usize * 1_000_000
    }

    /// Does what the settings say: starts or stops, keeps or removes, trims.
    fn follow(&mut self) {
        if !self.settings.clipboard {
            self.store.clear(true);
            self.store.keep(None, 0);
            self.current = None;
            if self.subs.is_empty() {
                self.watch = None;
            } else {
                self.connect();
            }
            // Also what an earlier session kept.
            let _ = std::fs::remove_dir_all(store::state_dir());
            return;
        }
        let limit = self.limit();
        if self.settings.clipboard_keep {
            self.store.keep(Some(store::state_dir()), limit);
        } else {
            self.store.keep(None, limit);
        }
        self.store.trim(limit);
        self.connect();
    }

    fn connect(&mut self) {
        if self.watch.is_none() {
            self.watch = Watch::connect();
            if self.watch.is_none() {
                eprintln!("{APP}: the compositor has no data-control protocol");
            }
        }
    }

    fn reload(&mut self, cx: &mut Cx<Self>) {
        let s = Settings::load();
        if s == self.settings {
            return;
        }
        self.settings = s;
        self.on.to(self.settings.clipboard as u8 as f32, FAST, Ease::OutCubic);
        self.follow();
        self.refresh(cx);
    }

    fn switch(&mut self, cx: &mut Cx<Self>) {
        let mut s = Settings::load();
        s.clipboard = !s.clipboard;
        s.save();
        bus::settings_changed();
        self.reload(cx);
    }

    // ---------- the clipboard ----------

    fn clipboard_ready(&mut self, cx: &mut Cx<Self>) {
        let Some(w) = self.watch.as_mut() else { return };
        match w.dispatch() {
            Err(()) => {
                eprintln!("{APP}: the clipboard was taken away");
                self.watch = None;
            }
            Ok(Some(Copied::Reading | Copied::Secret)) => self.current = None,
            // The program that copied it ended: the copy is offered on.
            Ok(Some(Copied::Gone)) => {
                if let Some(f) = self.current.and_then(|id| self.store.get(id)).map(|i| i.formats.clone()) {
                    w.set(f);
                }
            }
            Ok(Some(Copied::Other) | None) => {}
        }
        // A short copy is in the pipe already.
        self.read(cx);
    }

    fn read(&mut self, cx: &mut Cx<Self>) {
        let limit = self.limit();
        let Some(w) = self.watch.as_mut() else { return };
        // One read, and only when there is something: the pipe blocks.
        let ready = w.wake_in().is_some_and(|d| d.is_zero()) || w.pipe().is_some_and(readable);
        if !ready {
            return;
        }
        if let Some(f) = w.read(limit) {
            self.tell(&f);
            // (Switched off it only tells.)
            if self.settings.clipboard {
                self.current = self.store.add(f, limit);
                self.refresh(cx);
            }
        }
    }

    /// Tells who asked what text is on the clipboard now.
    fn tell(&mut self, f: &[Format]) {
        let text = f.iter().find(|f| TEXT.contains(&f.mime.as_str())).and_then(|f| std::str::from_utf8(&f.data).ok());
        if let Some(t) = text.filter(|t| t.len() <= SHARED && !t.trim().is_empty()) {
            self.subs.retain(|s| bus::send(s, &format!("copied {t}")));
        }
    }

    /// A text of another device of the user's, put on the clipboard. It is not told again.
    fn take(&mut self, cx: &mut Cx<Self>, text: &str) {
        let f = vec![Format { mime: TEXT[0].into(), data: text.as_bytes().into() }];
        self.connect();
        let limit = self.limit();
        let Some(w) = self.watch.as_mut() else { return };
        w.set(f.clone());
        if self.settings.clipboard {
            self.current = self.store.add(f, limit);
            self.refresh(cx);
        }
    }

    fn subscribe(&mut self, app: &str) {
        if !self.subs.iter().any(|s| s == app) {
            self.subs.push(app.into());
        }
        self.connect();
        if let Some(f) = self.current.and_then(|id| self.store.get(id)).map(|i| i.formats.clone()) {
            self.tell(&f);
        }
    }

    /// Puts item `id` on the clipboard and closes.
    fn pick(&mut self, cx: &mut Cx<Self>, id: u64) {
        let Some(f) = self.store.get(id).map(|i| i.formats.clone()) else { return };
        let limit = self.limit();
        if let Some(w) = self.watch.as_mut() {
            w.set(f.clone());
            self.tell(&f);
            self.current = self.store.add(f, limit);
        }
        self.ov.close(cx);
    }

    fn forgotten(&mut self, cx: &mut Cx<Self>) {
        // What is no longer in the list does not stay on the clipboard through us.
        if self.current.is_some_and(|id| self.store.get(id).is_none()) {
            self.current = None;
            if let Some(w) = self.watch.as_mut() {
                w.unset();
            }
        }
        self.refresh(cx);
    }

    fn remove(&mut self, cx: &mut Cx<Self>, id: u64) {
        self.store.remove(id);
        self.forgotten(cx);
    }

    fn clear(&mut self, cx: &mut Cx<Self>) {
        self.store.clear(false);
        self.forgotten(cx);
    }

    fn pin(&mut self, cx: &mut Cx<Self>, id: u64) {
        self.store.toggle_pin(id);
        self.refresh(cx);
    }

    // ---------- the panel ----------

    fn open(&mut self, cx: &mut Cx<Self>) {
        if self.ov.is_open() {
            return;
        }
        self.query.set("");
        self.chosen = 0;
        self.scroll.reset();
        self.fx.reset();
        self.on.set(self.settings.clipboard as u8 as f32);
        self.search();
        self.ov.open(cx);
        self.pictures(cx);
    }

    /// The list changed.
    fn refresh(&mut self, cx: &mut Cx<Self>) {
        if !self.ov.is_open() {
            return;
        }
        self.search();
        self.pictures(cx);
        self.mark(cx);
    }

    fn mark(&self, cx: &mut Cx<Self>) {
        if let Some(id) = self.ov.id {
            cx.mark(id);
        }
    }

    fn search(&mut self) {
        let q = self.query.text().trim().to_lowercase();
        self.list = self.store.items.iter().filter(|i| i.matches(&q)).map(|i| i.id).collect();
        self.chosen = self.chosen.min(self.list.len().saturating_sub(1));
        self.lay();
    }

    /// Has the pictures of the images made small, on a thread that ends with them.
    fn pictures(&mut self, cx: &mut Cx<Self>) {
        self.scale = self.ov.id.and_then(|id| cx.win(id)).map_or(1.0, |w| w.ui.scale()).max(1.0);
        let room = ((hudmenu::PICTURE.0 * self.scale) as u32, (hudmenu::PICTURE.1 * self.scale) as u32);
        let mut work: Vec<(u64, Arc<[u8]>)> = Vec::new();
        for i in &self.store.items {
            if i.kind == Kind::Image && i.thumb.is_none() && self.asked.insert(i.id) {
                work.push((i.id, i.formats[0].data.clone()));
            }
        }
        if work.is_empty() {
            return;
        }
        let tx = self.small.0.clone();
        let _ = std::thread::Builder::new().stack_size(2 << 20).spawn(move || {
            for (id, data) in work {
                if let Some(s) = shrink(id, &data, room) {
                    if tx.send(s).is_err() {
                        return;
                    }
                    bus::send(APP, "pictures");
                }
            }
        });
    }

    fn take_pictures(&mut self, cx: &mut Cx<Self>) {
        while let Ok((id, size, w, h, px)) = self.small.1.try_recv() {
            let Some(i) = self.store.items.iter_mut().find(|i| i.id == id) else { continue };
            let Some(mut p) = Pixmap::new(w, h) else { continue };
            p.data_mut().copy_from_slice(&px);
            (i.size, i.thumb) = (Some(size), Some(Rc::new(p)));
        }
        self.mark(cx);
    }

    fn places(&self) -> Places {
        let w = WIDTH.max(line(WIDTH * 0.8)).min(self.size.0 - 2.0 * MARGIN);
        let head = line(44.0);
        let bar = line(34.0);
        let rows = if self.list.is_empty() { line(170.0) } else { self.list.len() as f32 * row_h() };
        let top = head + bar + 10.0;
        let h = (top + rows + PAD).min(self.size.1 - 2.0 * MARGIN);
        let card = (((self.size.0 - w) / 2.0).round(), MARGIN, w, h.round());
        let cy = card.1 + head / 2.0 + 2.0;
        let switch = (card.0 + w - PAD - 6.0 - widgets::SWITCH_W, cy - widgets::SWITCH_H / 2.0, widgets::SWITCH_W, widgets::SWITCH_H);
        let bin = (switch.0 - 12.0 - hudmenu::BUTTON, cy - hudmenu::BUTTON / 2.0, hudmenu::BUTTON, hudmenu::BUTTON);
        Places { card, search: (card.0 + PAD, card.1 + head, w - 2.0 * PAD, bar), bin, switch, list: (card.0 + PAD, card.1 + top, w - 2.0 * PAD, card.3 - top - PAD) }
    }

    fn lay(&mut self) {
        let p = self.places();
        self.scroll.layout(self.list.len() as f32 * row_h(), p.list.3);
    }

    fn row_rect(&self, p: &Places, k: usize) -> R {
        (p.list.0, p.list.1 + k as f32 * row_h() - self.scroll.offset(), p.list.2, row_h() - 2.0)
    }

    /// The pin's and the cross's places in a row (as [`hudmenu::row`] puts them).
    fn buttons(r: R) -> [R; 2] {
        let b = hudmenu::BUTTON;
        let y = r.1 + r.3 / 2.0 - b / 2.0;
        let cross = (r.0 + r.2 - 10.0 - b + 6.0, y, b, b);
        [(cross.0 - 4.0 - b + 6.0, y, b, b), cross]
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        let p = self.places();
        if inside(p.search, x, y) {
            let clear = field::search_parts(p.search, !self.query.is_empty()).clear;
            return Some(if clear.is_some_and(|r| inside(r, x, y)) { Hit::ClearSearch } else { Hit::Search });
        }
        if inside(inflate(p.switch, 6.0), x, y) {
            return Some(Hit::Switch);
        }
        if inside(p.bin, x, y) {
            return self.can_clear().then_some(Hit::Bin);
        }
        if !inside(p.list, x, y) {
            return None;
        }
        let k = ((y - p.list.1 + self.scroll.offset()) / row_h()) as usize;
        let id = *self.list.get(k)?;
        let [pin, cross] = Self::buttons(self.row_rect(&p, k));
        Some(if inside(cross, x, y) {
            Hit::Remove(id)
        } else if inside(pin, x, y) {
            Hit::Pin(id)
        } else {
            Hit::Item(id)
        })
    }

    fn rect_of(&self, h: Hit) -> R {
        let p = self.places();
        match h {
            Hit::Search | Hit::ClearSearch => p.search,
            Hit::Switch => p.switch,
            Hit::Bin => p.bin,
            Hit::Item(id) | Hit::Pin(id) | Hit::Remove(id) => self.list.iter().position(|x| *x == id).map_or(R::default(), |k| self.row_rect(&p, k)),
        }
    }

    fn can_clear(&self) -> bool {
        self.store.items.iter().any(|i| !i.pinned)
    }

    fn paint_panel(&mut self, cv: &mut Canvas) {
        let p = self.places();
        hudmenu::popup(cv, p.card, c("panel.card"));
        let base = (p.switch.1 + p.switch.3 / 2.0 + 5.0).round();
        let x = p.card.0 + PAD + 6.0;
        let room = p.bin.0 - 8.0 - x;
        let end = self.text.draw_fit(cv, t("hud.clipboard"), x, base, 15.0, Weight::Medium, fg(), room);
        // How many, where there is room to say it.
        let left = p.bin.0 - 8.0 - (end + 10.0);
        if !self.store.items.is_empty() && left > 60.0 {
            let n = self.store.items.len();
            let count = i18n::tp("clip.count", n as i64, &[("count", &n.to_string()), ("shortcut", "Super+V")]);
            self.text.draw_fit(cv, &count, end + 10.0, base, 11.5, Weight::Regular, c("palette.muted"), left);
        }
        hudmenu::icon_button(cv, p.bin, "ui/trash", self.fx.get(Hit::Bin), !self.can_clear());
        widgets::switch(cv, p.switch.0, p.switch.1, self.on.value());
        field::search_bar(cv, &mut self.text, p.search, &self.query, t("lite.clipboard.search"), self.fx.get(Hit::Search), self.fx.get(Hit::ClearSearch));

        if self.list.is_empty() {
            let (title, body) = if !self.settings.clipboard {
                (t("lite.clipboard.off"), t("lite.clipboard.off.body"))
            } else if self.watch.is_none() {
                (t("clip.unavailable"), "")
            } else if self.store.items.is_empty() {
                (t("clip.nothing"), t("lite.clipboard.nothing.body"))
            } else {
                (t("lite.clipboard.no_match"), "")
            };
            return self.empty.paint_in(cv, &mut self.text, p.list, "ui/clipboard", title, body);
        }
        clipped(cv, p.list, |cv| {
            for (k, id) in self.list.iter().enumerate() {
                let r = self.row_rect(&p, k);
                if r.1 + r.3 < p.list.1 || r.1 > p.list.1 + p.list.3 || !cv.visible(r.0, r.1, r.2, r.3) {
                    continue;
                }
                let Some(i) = self.store.get(*id) else { continue };
                let over = [Hit::Item(*id), Hit::Pin(*id), Hit::Remove(*id)].map(|h| self.fx.get(h));
                let near = over[0].max(over[1]).max(over[2]);
                let chosen = k == self.chosen;
                let size = i.size.map(|(w, h)| format!("{w} × {h}")).unwrap_or_default();
                let (icon, title, sub) = match i.kind {
                    Kind::Text => ("ui/clipboard", i.lines.0.as_str(), i.lines.1.as_str()),
                    Kind::Files => ("ui/file", i.lines.0.as_str(), i.lines.1.as_str()),
                    Kind::Image => ("ui/image", t("lite.clipboard.image"), size.as_str()),
                };
                // The buttons show on the row under the pointer or chosen by the
                // keys; a pinned item keeps its pin in sight.
                let all = near > 0.02 || chosen;
                let row = Row {
                    icon,
                    picture: i.thumb.as_deref(),
                    title,
                    sub: (!sub.is_empty()).then_some(sub),
                    action: true,
                    hover: if chosen { 1.0 } else { near },
                    selected: false,
                    ..Default::default()
                };
                // The text ends where the buttons begin.
                let room = if all || i.pinned { 2.0 * hudmenu::BUTTON } else { 0.0 };
                widgets::highlight(cv, r, 10.0, 0.08, row.hover);
                hudmenu::row(cv, &mut self.text, (r.0, r.1, r.2 - room, r.3), &Row { action: false, ..row });
                let [pin, cross] = Self::buttons(r);
                if i.pinned || all {
                    lite_ui::button::IconButton::new("ui/pin").corner(8.0).size(15.0).color(if i.pinned { lite_core::theme::accent() } else { c("palette.muted") }).paint(cv, pin, over[1]);
                }
                if all {
                    hudmenu::icon_button(cv, cross, "ui/close", over[2], false);
                }
            }
        });
        if self.scroll.scrolls() {
            self.scroll.paint_bar(cv, p.list);
        }
    }

    fn choose(&mut self, cx: &mut Cx<Self>, k: usize) {
        if k < self.list.len() {
            self.chosen = k;
            self.scroll.reveal(k as f32 * row_h(), (k + 1) as f32 * row_h());
            self.mark(cx);
        }
    }

    fn act(&mut self, cx: &mut Cx<Self>, h: Hit, x: f32) {
        match h {
            Hit::Search => {
                let r = field::search_parts(self.places().search, !self.query.is_empty()).field;
                self.query.click(&self.text, r, x, 14.0);
                self.mark(cx);
            }
            Hit::ClearSearch => {
                self.query.set("");
                self.search();
                self.mark(cx);
            }
            Hit::Switch => self.switch(cx),
            Hit::Bin => self.clear(cx),
            Hit::Item(id) => self.pick(cx, id),
            Hit::Pin(id) => self.pin(cx, id),
            Hit::Remove(id) => self.remove(cx, id),
        }
    }
}

/// Whether a read of `fd` does not block.
fn readable(fd: BorrowedFd) -> bool {
    use rustix::event::{poll, PollFd, PollFlags};
    poll(&mut [PollFd::from_borrowed_fd(fd, PollFlags::IN)], 0).is_ok_and(|n| n > 0)
}

/// Decodes an image and makes it fit `room`, in device pixels.
fn shrink(id: u64, data: &[u8], room: (u32, u32)) -> Option<Small> {
    let open = || image::io::Reader::new(std::io::Cursor::new(data)).with_guessed_format().ok();
    let (w, h) = open()?.into_dimensions().ok()?;
    if w == 0 || h == 0 || w as u64 * h as u64 > MAX_PIXELS {
        return None;
    }
    let img = open()?.decode().ok()?;
    // Never larger than it is.
    let k = (room.0 as f32 / w as f32).min(room.1 as f32 / h as f32).min(1.0);
    let small = img.thumbnail_exact(((w as f32 * k).round() as u32).max(1), ((h as f32 * k).round() as u32).max(1));
    drop(img);
    let mut px = small.to_rgba8();
    for p in px.pixels_mut() {
        let a = p.0[3] as u32;
        for v in &mut p.0[..3] {
            *v = (*v as u32 * a / 255) as u8;
        }
    }
    Some((id, (w, h), px.width(), px.height(), px.into_raw()))
}

impl App for Clip {
    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        let size = (cv.width() as f32, cv.height() as f32);
        if size != self.size {
            self.size = size;
            self.lay();
        }
        let mut ov = std::mem::replace(&mut self.ov, Overlay::new(APP, "panel.menu_backdrop"));
        ov.paint(cv, |cv| self.paint_panel(cv));
        self.ov = ov;
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if !self.ov.is(id) || !self.ov.is_open() {
            return;
        }
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                let h = self.hit_at(x, y);
                self.fx.hover(h);
            }
            Pointer::Leave => {
                self.fx.hover(None);
            }
            Pointer::Press { button: BTN_LEFT, x, y } => match self.hit_at(x, y) {
                Some(h) => self.act(cx, h, x),
                None if !inside(self.places().card, x, y) => self.ov.close(cx),
                None => {}
            },
            Pointer::Press { button: BTN_MIDDLE, x, y } => {
                if let Some(Hit::Item(id)) = self.hit_at(x, y) {
                    self.remove(cx, id);
                }
            }
            Pointer::Scroll { dy } if self.scroll.by(dy) => self.mark(cx),
            _ => {}
        }
    }

    fn key_repeat(&self) -> bool {
        true
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if !self.ov.is_open() {
            return;
        }
        let at = self.list.get(self.chosen).copied();
        match k.code {
            keys::code::ESC if self.query.is_empty() => self.ov.close(cx),
            keys::code::ESC => self.act(cx, Hit::ClearSearch, 0.0),
            keys::code::ENTER => {
                if let Some(id) = at {
                    self.pick(cx, id);
                }
            }
            keys::code::DOWN => self.choose(cx, self.chosen + 1),
            keys::code::UP => self.choose(cx, self.chosen.saturating_sub(1)),
            keys::code::DELETE if self.query.is_empty() => {
                if let Some(id) = at {
                    self.remove(cx, id);
                }
            }
            _ if k.ctrl && k.letter == Some('p') => {
                if let Some(id) = at {
                    self.pin(cx, id);
                }
            }
            _ => match self.query.key(k) {
                FieldEvent::Changed => {
                    self.chosen = 0;
                    self.scroll.reset();
                    self.search();
                    self.mark(cx);
                }
                FieldEvent::Moved => self.mark(cx),
                _ => {}
            },
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        match msg {
            "open" => self.open(cx),
            "close" => self.ov.close(cx),
            "toggle" if self.ov.is_open() => self.ov.close(cx),
            "toggle" => self.open(cx),
            "clear" => self.clear(cx),
            "reload" => self.reload(cx),
            "pictures" => self.take_pictures(cx),
            _ => match msg.split_once(' ') {
                Some(("subscribe", app)) => self.subscribe(app),
                Some(("unsubscribe", app)) => {
                    self.subs.retain(|s| s != app);
                    if self.subs.is_empty() && !self.settings.clipboard {
                        self.watch = None;
                    }
                }
                Some(("take", text)) => self.take(cx, text),
                _ => {}
            },
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        self.ov.tick(cx);
        let running = self.fx.running();
        self.moving = !running.is_empty() || self.scroll.running() || self.on.running();
        let Some(id) = self.ov.id.filter(|_| self.ov.is_open() && !self.ov.cpu_fade()) else { return };
        if self.scroll.running() {
            cx.mark_area(id, self.places().list);
        }
        if self.on.running() {
            cx.mark_area(id, inflate(self.places().switch, 2.0));
        }
        for h in running {
            cx.mark_area(id, inflate(self.rect_of(h), 2.0));
        }
    }

    fn animating(&self, id: Id) -> bool {
        self.ov.is(id) && (self.ov.animating() || self.moving)
    }

    fn wake_in(&self) -> Option<Duration> {
        self.watch.as_ref().and_then(Watch::wake_in)
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        let Some(w) = &self.watch else { return Vec::new() };
        std::iter::once(w.fd()).chain(w.pipe()).collect()
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, index: usize) {
        if index == 0 {
            self.clipboard_ready(cx);
        } else {
            self.read(cx);
        }
    }
}

fn main() {
    // What is copied stays between this process and the programs that paste: no
    // core dump, and no other program of the user reads its memory.
    // SAFETY: a plain flag of this process.
    unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) };
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    if std::env::args().nth(1).as_deref() == Some("clear") {
        bus::send(APP, "clear");
        return;
    }
    let start_open = bus::panel_command_line(APP);
    // A second copy would take the first one's messages.
    if !start_open && bus::send(APP, "reload") {
        return;
    }
    app::run(APP, |cx: &mut Cx<Clip>| {
        let mut c = Clip::new();
        if start_open {
            c.open(cx);
        }
        c
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_fit_their_room_in_their_own_shape() {
        let img = image::RgbaImage::from_pixel(400, 100, image::Rgba([200, 100, 0, 128]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageOutputFormat::Png).unwrap();
        let (id, size, w, h, px) = shrink(7, &png, (56, 38)).unwrap();
        assert_eq!((id, size, w, h), (7, (400, 100), 56, 14));
        assert_eq!(px[..4], [100, 50, 0, 128]);
        assert!(shrink(1, b"no picture", (56, 38)).is_none());
    }
}
