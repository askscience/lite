//! The sheet of the parts every app is made of, in a window of its own, to look at them
//! and to compare them with the design:
//! `cargo run -p lite-ui --example controls -- PICTURE.png...` inside a sway session.
//! A press on a picture gives everything its tint; the second page has the parts of a
//! page that shows something (a head, a shelf, rows, tiles, the player bar).
//!
//! Messages (`lite_ui::app::send`): `tint N` (a picture, or
//! `none`), `hue DEGREES CHROMA`, `page N`, `scroll Y`. `LITE_SHEET_IT=1`: the words of
//! the design.

use std::os::fd::BorrowedFd;
use std::time::Instant;

use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec, BTN_LEFT};
use lite_ui::backdrop::Backdrops;
use lite_ui::button::{Button, ButtonKind, IconButton, ICON, KEY, KEY_SMALL, PILL_H, ROUND};
use lite_ui::chart::{Series, Tone};
use lite_ui::field::{self, TextField};
use lite_ui::head::{tone_down, Content, Head, HeadAction, Kind};
use lite_ui::media::{self, Card, Shape};
use lite_ui::menu::{Menu, ROW_H};
use lite_ui::playerbar::{self, PlayerBar, Playing};
use lite_ui::scroll::Scroll;
use lite_ui::tint::Tint;
use lite_ui::tiny_skia::Pixmap;
use lite_ui::top::{self, Fill, Mini, Top};
use lite_ui::{chrome, data, dialog, feedback, icon, inside, parts, text, theme, widgets, Canvas, Text, Weight, R};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Hit {
    Page(usize),
    More,
    Picture(usize),
    Chip(usize),
    Switch(usize),
    Slider,
    Button(usize),
    Head(usize),
    Card(usize),
    Row(usize),
    Player(usize),
}

struct Sheet {
    id: Id,
    text: Text,
    size: (f32, f32),
    top: Top<Hit>,
    page: usize,
    scroll: Scroll,
    fx: Fades<Hit>,
    hits: Vec<(R, Hit)>,
    /// The pictures' files, themselves small, their tints.
    files: Vec<String>,
    small: Vec<(Pixmap, Pixmap)>,
    tints: Vec<Tint>,
    picture: usize,
    backs: Backdrops,
    head: Head,
    chip: usize,
    on: [bool; 2],
    value: f32,
    drag: bool,
    search: TextField,
    name: TextField,
    empty: feedback::Empty,
    series: Series,
    italian: bool,
}

/// The picture in the middle of a disc 44 px wide.
fn disc(pm: &Pixmap) -> Option<Pixmap> {
    let mut d = lite_ui::backdrop::cover(pm, 44, 44)?;
    lite_ui::canvas::round_corners(&mut d, 22.0);
    Some(d)
}

fn decode(file: &str) -> Option<Pixmap> {
    Pixmap::decode_png(&std::fs::read(file).ok()?).ok()
}

impl Sheet {
    fn say(&self, en: &'static str, it: &'static str) -> &'static str {
        if self.italian { it } else { en }
    }

    fn pages(&self) -> [(Hit, &'static str, &'static str); 2] {
        [(Hit::Page(0), self.say("Controls", "Controlli"), "ui/swatches"), (Hit::Page(1), self.say("Parts", "Pezzi"), "ui/list")]
    }

    fn layout(&mut self) {
        let (w, h) = self.size;
        let pages = self.pages();
        let fill = Fill { pages: &pages, page: self.page, ..Fill::default() };
        self.top.layout(&self.text, w, &fill);
        let bar = if self.page == 1 { playerbar::H } else { 0.0 };
        let content = if self.page == 0 { self.controls_h() } else { self.parts_h() };
        self.scroll.layout(content, h - bar);
    }

    fn columns(&self) -> usize {
        if self.size.0 <= chrome::NARROW { 1 } else { 2 }
    }

    fn controls_h(&self) -> f32 {
        if self.columns() == 2 { 1012.9 } else { 1660.0 }
    }

    fn heading(&mut self, cv: &mut Canvas, x: f32, y: f32, s: &str) {
        let ink = theme::current().color("palette.text");
        self.text.draw_spaced(cv, s, x, text::baseline(y, 27.55, 19.0), 19.0, Weight::Bold, text::HEADING_SPACING, ink);
    }

    /// The first page: the parts of the design's sheet.
    fn paint_controls(&mut self, cv: &mut Canvas, top: f32) {
        let w = self.size.0;
        let two = self.columns() == 2;
        let pad = if two { 34.0 } else { 20.0 };
        let th = theme::current();
        tone_down(cv, (0.0, top, w, 258.6));
        self.text.draw(cv, "lite-ui", pad, text::baseline(top + 80.0, 18.125, 12.5), 12.5, Weight::Bold, th.color("palette.accent"));
        let title = self.say("The same parts for every app", "Gli stessi pezzi per tutte le app");
        let size = if w <= 960.0 { 34.0 } else { 40.0 };
        let mut lines = Vec::new();
        self.text.wrap(title, size, Weight::Bold, w - 2.0 * pad, &mut lines);
        let mut y = top + 104.125;
        for (a, b) in lines {
            self.text.draw_spaced(cv, &title[a..b], pad, text::baseline(y, size * 1.08, size), size, Weight::Bold, text::TITLE_SPACING, th.color("palette.text"));
            y += size * 1.08;
        }
        y += 18.0;
        let mut x = pad;
        for i in 0..self.small.len() {
            if x + 44.0 > w - pad {
                x = pad;
                y += 50.0;
            }
            media::artwork(cv, (x, y, 44.0, 44.0), Some(&self.small[i].0), "", Shape::Round);
            self.hits.push(((x, y, 44.0, 44.0), Hit::Picture(i)));
            x += 50.0;
        }
        y += 44.0 + 7.0;
        let sub = self.say("Touch a picture: everything takes its tint.", "Tocca un'immagine: tutto prende la sua tinta.");
        self.text.draw(cv, sub, pad, text::baseline(y, 20.3, 14.0), 14.0, Weight::Regular, th.color("palette.muted"));

        let y0 = y + 20.3 + 22.0 + 6.0;
        let col = if two { (w - 2.0 * pad - 40.0) / 2.0 } else { w - 2.0 * pad };
        let x1 = if two { pad + col + 40.0 } else { pad };
        let mut at = y0;
        // Commands.
        self.heading(cv, pad, at, self.say("Commands", "Comandi"));
        let ay = at + 39.55;
        for (i, (r, icon)) in [((pad, ay, KEY, KEY), "ui/play"), ((pad + 62.0, ay + 6.0, KEY_SMALL, KEY_SMALL), "ui/plus"), ((pad + 112.0, ay + 6.0, ROUND, ROUND), "ui/heart"), ((pad + 162.0, ay + 10.0, ICON, ICON), "ui/more")].into_iter().enumerate() {
            let b = IconButton::new(icon);
            let b = match i {
                0 | 1 => b.key(),
                2 => b.soft(),
                _ => b,
            };
            b.paint(cv, r, self.fx.get(Hit::Button(i)));
            self.hits.push((r, Hit::Button(i)));
        }
        let mut bx = pad;
        for (i, (label, kind)) in [(self.say("Save", "Salva"), ButtonKind::Primary), (self.say("Cancel", "Annulla"), ButtonKind::Secondary), (self.say("Delete", "Elimina"), ButtonKind::Danger)].into_iter().enumerate() {
            let b = Button::new(label, kind);
            let r = (bx, ay + 74.0, b.width(&self.text), PILL_H);
            b.paint(cv, &mut self.text, r, self.fx.get(Hit::Button(4 + i)));
            self.hits.push((r, Hit::Button(4 + i)));
            bx += r.2 + 8.0;
        }
        // Choices.
        if !two {
            at += 156.4 + 26.0;
        }
        self.heading(cv, x1, at, self.say("Choices", "Scelte"));
        let mut cx = x1;
        for (i, label) in [self.say("All", "Tutti"), self.say("Favorites", "Preferiti"), self.say("Recent", "Recenti")].into_iter().enumerate() {
            let r = (cx, at + 39.55, data::chip_width(&self.text, label, false, false), data::CHIP_H);
            data::chip(cv, &mut self.text, r, label, None, i == self.chip, self.fx.get(Hit::Chip(i)), None);
            self.hits.push((r, Hit::Chip(i)));
            cx += r.2 + 6.0;
        }
        for i in 0..2 {
            let r = (x1 + 58.0 * i as f32, (at + 90.4).round(), widgets::SWITCH_W, widgets::SWITCH_H);
            widgets::switch(cv, r.0, r.1, if self.on[i] { 1.0 } else { 0.0 });
            self.hits.push((r, Hit::Switch(i)));
        }
        let sy = (at + 143.4).round();
        widgets::slider(cv, x1, x1 + col, sy, self.value, true);
        self.hits.push(((x1, sy - 13.0, col, 26.0), Hit::Slider));
        // Fields.
        let at = if two { y0 + 182.4 } else { at + 156.4 + 26.0 };
        self.heading(cv, pad, at, self.say("Fields", "Campi"));
        let hint = self.say("Search", "Cerca");
        field::search_bar(cv, &mut self.text, (pad, (at + 39.5).round(), col, 40.0), &self.search, hint, 0.0, 0.0);
        self.name.paint(cv, &mut self.text, (pad, (at + 89.5).round(), col, 40.0), 14.0, "");
        // Menu.
        let my = if two { at } else { at + 129.5 + 26.0 };
        self.heading(cv, x1, my, "Menu");
        let rows = [("ui/play", self.say("Play", "Ascolta")), ("ui/list", self.say("Add to the queue", "Aggiungi alla coda")), ("ui/heart", self.say("Favorite", "Preferito")), ("ui/trash", self.say("Delete", "Elimina"))];
        let names: Vec<String> = rows.iter().map(|r| r.1.to_string()).collect();
        // Under an anchor that ends where the menu begins.
        let anchor = (x1, (my + 39.5).round() - 6.0 - 20.0, 230.0, 20.0);
        let mut menu = Menu::open_with_icons(&self.text, &names, anchor, (self.size.0, 4000.0));
        menu.rect = (x1, (my + 39.5).round(), 230.0, 4.0 * ROW_H + 12.0);
        let ink = th.color("palette.text");
        menu.paint_actions(cv, &mut self.text, |i| if i == 1 { 1.0 } else { 0.0 }, |_| ink, |cv, _, i, x, y, c| _ = icon::draw(cv, rows[i].0, x, y, 16.0, c));
        // Empty page.
        let ey = my + 39.5 + 157.2 + 26.0;
        self.heading(cv, pad, ey, self.say("Empty page", "Pagina vuota"));
        let r = (pad, ey + 39.5, col, 273.6);
        let (title, body) = (self.say("No songs yet", "Ancora nessun brano"), self.say("Choose a folder and the music shows here.", "Scegli una cartella e la musica compare qui."));
        let go = Button::new(self.say("Choose folder", "Scegli cartella"), ButtonKind::Primary);
        let h = self.empty.layout(&self.text, body, col);
        let area = (r.0, r.1 + 40.0, r.2, h);
        self.empty.paint(cv, &mut self.text, area, |cv, x, y, s, c| _ = icon::draw(cv, "ui/music", x, y, s, c), title, body);
        let b = feedback::Empty::action(area, h, go.width(&self.text));
        go.paint(cv, &mut self.text, b, self.fx.get(Hit::Button(7)));
        self.hits.push((b, Hit::Button(7)));
        // Question.
        let qy = if two { ey } else { ey + 39.5 + 273.6 + 26.0 };
        self.heading(cv, x1, qy, self.say("Question", "Domanda"));
        let r = (x1, (qy + 39.5).round(), col, 159.0);
        dialog::ground(cv, r);
        self.heading(cv, r.0 + 22.0, r.1 + 22.0, self.say("Delete \"Low tide\"?", "Eliminare \"Bassa marea\"?"));
        self.text.draw(cv, self.say("It goes to the trash and can be put back.", "Va nel cestino e puoi recuperarla."), r.0 + 22.0, text::baseline(r.1 + 56.5, 20.3, 14.0), 14.0, Weight::Regular, th.color("palette.muted"));
        let labels = [self.say("Cancel", "Annulla"), self.say("Delete", "Elimina")];
        for (i, (b, kind)) in dialog::buttons(&self.text, r, &labels).into_iter().zip([ButtonKind::Secondary, ButtonKind::Danger]).enumerate() {
            Button::new(labels[i], kind).paint(cv, &mut self.text, b, self.fx.get(Hit::Button(8 + i)));
            self.hits.push((b, Hit::Button(8 + i)));
        }
    }

    fn shelf(&self) -> (usize, f32) {
        let w = self.size.0;
        media::grid(w - 2.0 * parts::page_pad(w), if w <= chrome::NARROW { media::CARD_MIN_NARROW } else { media::CARD_MIN }, media::GAP)
    }

    fn head_content(&self) -> Content<'static> {
        Content {
            kind: Kind::Right,
            eyebrow: "Album",
            title: "Slow light",
            sub: "Nora Vale · 2026 · 4 songs",
            actions: vec![HeadAction::Key("ui/play", "Play".into()), HeadAction::Round("ui/shuffle", "Shuffle".into(), false), HeadAction::Round("ui/heart", "Favorite".into(), true)],
            ..Content::default()
        }
    }

    fn parts_h(&mut self) -> f32 {
        let c = self.head_content();
        self.head.layout(&self.text, self.size.0, &c);
        let (_, card) = self.shelf();
        self.head.h + 4.0 * parts::ROW_ONE + 70.0 + card + 40.0 + 190.0 + 230.0
    }

    /// The second page: what a page that shows something is made of.
    fn paint_parts(&mut self, cv: &mut Canvas, top: f32) {
        let w = self.size.0;
        let pad = parts::page_pad(w);
        let made = self.files.get(self.picture).cloned().and_then(|f| {
            let id = f.clone();
            self.backs.head(0, &id, &self.head.spec(cv.scale()), || Box::new(move || decode(&f)))
        });
        let fx = &self.fx;
        self.head.paint(cv, &mut self.text, top, made.as_deref(), |i| fx.get(Hit::Head(i)));
        for (i, r) in self.head.actions.iter().enumerate() {
            self.hits.push(((r.0, r.1 + top, r.2, r.3), Hit::Head(i)));
        }
        let mut y = top + self.head.h + 6.0;
        for (i, (name, small, time)) in [("Low tide", "", "3:20"), ("Glass", "", "4:02"), ("After the rain", "", "2:48"), ("North", "", "5:11")].into_iter().enumerate() {
            let r = (pad - parts::ROW_PAD, y, w - 2.0 * (pad - parts::ROW_PAD), parts::ROW_ONE);
            data::row_ground(cv, r, i == 1, self.fx.get(Hit::Row(i)));
            self.text.draw_center(cv, &(i + 1).to_string(), pad + 10.0, text::baseline(r.1, r.3, 12.5), 12.5, Weight::Regular, theme::current().color("palette.muted"));
            parts::row_text(cv, &mut self.text, r, pad + 34.0, w - 2.0 * pad - 90.0, name, small, i == 1);
            parts::row_note(cv, &mut self.text, r, w - pad, time);
            self.hits.push((r, Hit::Row(i)));
            y += parts::ROW_ONE;
        }
        y += 28.0;
        media::heading(cv, &mut self.text, pad, y, "Similar", w - 2.0 * pad);
        y += media::SHELF_HEAD_H;
        let (cols, cw) = self.shelf();
        for i in 0..cols.min(self.small.len()) {
            let r = (media::grid_x(pad, w - 2.0 * pad, cols, media::GAP, i), y, cw, cw);
            let hover = self.fx.get(Hit::Card(i));
            Card { art: Some(&self.small[i].1), icon: "ui/music", title: "Low tide", sub: "Nora Vale", progress: if i == 1 { 0.4 } else { 0.0 }, current: i == 2, play: Some(hover), hover, ..Card::default() }.paint(cv, &mut self.text, r);
            self.hits.push((r, Hit::Card(i)));
        }
        y += cw + 40.0;
        // Tiles: rings, meters, pairs, events.
        let n = if w > 960.0 { 3 } else if w > chrome::NARROW { 2 } else { 1 };
        let tw = (w - 2.0 * pad - parts::TILE_GAP * (n - 1) as f32) / n as f32;
        for i in 0..n {
            let r = (pad + (tw + parts::TILE_GAP) * i as f32, y, tw, 190.0);
            parts::tile(cv, r);
            parts::tile_title(cv, &mut self.text, r, ["Processor", "Temperatures", "Today"][i]);
            let (x, yy, iw) = (r.0 + parts::TILE_X, r.1 + parts::TILE_TITLED, tw - 2.0 * parts::TILE_X);
            match i {
                0 => {
                    parts::ring(cv, &mut self.text, (x, yy + 8.0, parts::RING, parts::RING), 0.42, "42%", "Load");
                    parts::pairs(cv, &mut self.text, x + parts::RING + 18.0, yy + 10.0, iw - parts::RING - 18.0, parts::PAIR_ROW, &[("Cores", "8"), ("Clock", "3.2 GHz"), ("Load", "1.24")]);
                }
                1 => {
                    for (k, (label, v, value)) in [("Package", 0.6, "61°"), ("Core 1", 0.55, "57°"), ("Disk", 0.3, "38°")].into_iter().enumerate() {
                        parts::meter_row(cv, &mut self.text, (x, yy + parts::METER_ROW * k as f32, iw, parts::METER_ROW), label, v, Tone::Normal, value);
                    }
                }
                _ => {
                    let c = lite_ui::rgba(80, 140, 240, 1.0);
                    parts::event(cv, &mut self.text, (x, yy, iw, parts::EVENT_H), c, "Meeting", "10:00 to 11:00", 0.0);
                    parts::event(cv, &mut self.text, (x, yy + parts::EVENT_H + 8.0, iw, parts::EVENT_H), lite_ui::rgba(230, 120, 60, 1.0), "Lunch", "13:00", 0.0);
                }
            }
        }
        y += 190.0 + 20.0;
        lite_ui::chart::area(cv, (pad, y, w - 2.0 * pad, 120.0), &self.series, 1.0, 60, Some((0.0, 0.4)));
        let r = (0.0, self.size.1 - playerbar::H, w, playerbar::H);
        let bar = PlayerBar::place(&self.text, r, "0:00 / 0:00", 0, 0, 2);
        let art = self.small.get(self.picture).map(|s| &s.0);
        bar.paint(cv, &mut self.text, &Playing { art, icon: "ui/music", title: "Glass", artist: "Nora Vale", time: "1:25 / 4:02", frac: 0.35, playing: true }, [Hit::Player(0), Hit::Player(1), Hit::Player(2)].map(|h| self.fx.get(h)));
        for (i, icon) in ["ui/volume", "ui/list"].into_iter().enumerate() {
            if let Some(r) = bar.side.get(i) {
                IconButton::new(icon).paint(cv, *r, 0.0);
            }
        }
        self.hits.extend([bar.prev, Some(bar.key), Some(bar.next)].into_iter().enumerate().filter_map(|(i, r)| Some((r?, Hit::Player(i)))));
    }

    fn show(&mut self, cx: &mut Cx<Self>, i: usize) {
        self.picture = i.min(self.files.len().saturating_sub(1));
        cx.set_tint(self.id, self.tints.get(self.picture).copied());
        cx.mark(self.id);
    }

    fn slide(&mut self, cx: &mut Cx<Self>, x: f32) {
        if let Some((r, _)) = self.hits.iter().find(|h| h.1 == Hit::Slider) {
            self.value = ((x - r.0) / r.2).clamp(0.0, 1.0);
            cx.mark(self.id);
        }
    }

    fn press(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        match self.hit(x, y) {
            Some(Hit::Page(p)) => {
                self.page = p;
                self.scroll.reset();
                self.fx.reset();
                self.layout();
            }
            Some(Hit::Picture(i)) => self.show(cx, i),
            Some(Hit::Chip(i)) => self.chip = i,
            Some(Hit::Switch(i)) => self.on[i] = !self.on[i],
            Some(Hit::Slider) => {
                self.drag = true;
                self.slide(cx, x);
            }
            _ => {}
        }
        cx.mark(self.id);
    }

    /// What was painted last lies on top.
    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.iter().rev().find(|(r, _)| inside(*r, x, y)).map(|h| h.1)
    }
}

impl App for Sheet {
    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        let t0 = Instant::now();
        let top = -self.scroll.offset();
        self.hits.clear();
        if self.page == 0 {
            self.paint_controls(cv, top);
        } else {
            self.paint_parts(cv, top);
        }
        let (w, h) = self.size;
        let pages = self.pages();
        let fill = Fill { pages: &pages, page: self.page, ..Fill::default() };
        let scrolled = top::scrolled(self.scroll.offset());
        let title = if self.page == 0 { "" } else { "Slow light" };
        let mini = Mini { picture: self.small.get(self.picture).filter(|_| self.page == 1).map(|s| &s.0), title };
        let fx = &self.fx;
        self.top.paint(cv, &mut self.text, &fill, Some(mini), scrolled, |k| fx.get(k), fx.get(Hit::More));
        self.hits.extend(self.top.hits().map(|(r, k)| (r, k.unwrap_or(Hit::More))));
        self.scroll.paint_bar(cv, (0.0, top::H, w, h - top::H));
        if std::env::var_os("LITE_SHEET_TIMING").is_some() {
            let c = cv.clip();
            eprintln!("paint {:.2} ms ({}x{})", t0.elapsed().as_secs_f64() * 1e3, c.2, c.3);
        }
    }

    fn configured(&mut self, cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {
        self.size = (w as f32, h as f32);
        self.layout();
        cx.set_window_controls(id, Some(top::CY));
        cx.mark(id);
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, _id: Id) {
        cx.quit();
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, _id: Id, ev: Pointer) {
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                if self.drag {
                    return self.slide(cx, x);
                }
                let h = self.hit(x, y);
                if !self.fx.hover(h).is_empty() {
                    cx.mark(self.id);
                }
            }
            Pointer::Leave => {
                if !self.fx.hover(None).is_empty() {
                    cx.mark(self.id);
                }
            }
            Pointer::Press { button: BTN_LEFT, x, y } => self.press(cx, x, y),
            Pointer::Release { .. } => self.drag = false,
            Pointer::Scroll { dy } => {
                if self.scroll.by(dy) {
                    cx.mark(self.id);
                }
            }
            _ => {}
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        let mut words = msg.split_whitespace();
        let what = words.next().unwrap_or_default();
        let n: Vec<f32> = words.filter_map(|w| w.parse().ok()).collect();
        match (what, n.as_slice()) {
            ("tint", [i]) => self.show(cx, *i as usize),
            ("tint", _) => cx.set_tint(self.id, None),
            ("hue", [h, c]) => cx.set_tint(self.id, Some(Tint::new(*h, *c))),
            ("page", [p]) => {
                self.page = (*p as usize).min(1);
                self.scroll.reset();
                self.layout();
            }
            ("scroll", [y]) => self.scroll.jump(*y),
            _ => return,
        }
        cx.mark(self.id);
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        vec![self.backs.fd()]
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, _index: usize) {
        if self.backs.take() {
            cx.mark(self.id);
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        if self.scroll.running() || !self.fx.running().is_empty() {
            cx.mark(self.id);
        }
    }

    fn animating(&self, _id: Id) -> bool {
        self.fx.moving() || self.scroll.running()
    }
}

fn main() {
    let files: Vec<String> = std::env::args().skip(1).collect();
    // The themes of the desktop, which its apps get from lite-core.
    for (id, json) in [("night", include_str!("../../core/themes/night.json")), ("light", include_str!("../../core/themes/light.json"))] {
        theme::add_builtin(id, json);
    }
    let (mut small, mut tints) = (Vec::new(), Vec::new());
    for f in &files {
        let Some(pm) = decode(f) else {
            eprintln!("{f}: not a picture");
            std::process::exit(1);
        };
        tints.push(Tint::of_picture(&pm));
        if let (Some(a), Some(b)) = (disc(&pm), lite_ui::backdrop::cover(&pm, 360, 360)) {
            small.push((a, b));
        }
    }
    let mut series = Series::new(60);
    for i in 0..60 {
        let t = i as f32 / 6.0;
        series.push(0.45 + 0.25 * t.sin() + 0.1 * (t * 2.7).cos());
    }
    app::run("lite-controls-demo", move |cx: &mut Cx<Sheet>| {
        let id = cx.open_window(WindowSpec { app_id: "lite-controls-demo", title: "Controls".into(), size: (1180, 760), min_size: (320, 400) });
        // The hue of the design's sheet.
        cx.set_tint(id, Some(Tint::new(300.0, 0.05)));
        let mut name = TextField::new(if std::env::var_os("LITE_SHEET_IT").is_some() { "Luce lenta" } else { "Slow light" });
        name.focused = true;
        Sheet {
            id,
            text: Text::new(),
            size: (0.0, 0.0),
            top: Top::default(),
            page: 0,
            scroll: Scroll::default(),
            fx: Fades::default(),
            hits: Vec::new(),
            files,
            small,
            tints,
            picture: 0,
            backs: Backdrops::new().expect("a socket pair"),
            head: Head::default(),
            chip: 0,
            on: [true, false],
            value: 0.62,
            drag: false,
            search: TextField::new(""),
            name,
            empty: feedback::Empty::default(),
            series,
            italian: std::env::var_os("LITE_SHEET_IT").is_some(),
        }
    });
}
