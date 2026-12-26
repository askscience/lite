//! lite-habits: Habits kept day by day, with the last week of each.
//!
//! One page: its title, a field that adds, and the list under it. The top of the window has
//! the search and the key button; everything is laid out in `layout` from the window's size
//! and painted from there. What is kept is in `store.rs`.
//!
//! Keyboard: Ctrl+N goes to the field, Ctrl+F searches, Esc leaves them.

mod store;

use lite_ui::access::{self, Info, Role};
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec, BTN_LEFT};
use lite_ui::button::{IconButton, ICON};
use lite_ui::canvas::clipped;
use lite_ui::datepicker::Date;
use lite_ui::chrome::{self, MenuEntry};
use lite_ui::feedback::Empty;
use lite_ui::field::{self, FieldEvent, TextField};
use lite_ui::geom::inflate;
use lite_ui::head::still_tone;
use lite_ui::parts::{self, PageTitle, ROW_PAD, ROW_TWO};
use lite_ui::scroll::Scroll;
use lite_ui::tint::Tint;
use lite_ui::top::{self, Fill, Top};
use lite_ui::{data, i18n, inside, keys, theme, Canvas, Key, Text, R};

use store::Store;

const APP: &str = "lite-habits";
/// The app's own hue.
const OWN: Tint = Tint::new(40.0, 0.06);

const FIELD_H: f32 = 40.0;
const FIELD_TEXT: f32 = 14.0;
const GAP: f32 = 18.0;
const FOOT: f32 = 20.0;
/// The widest the page's content gets: longer lines are hard to read.
const PAGE_W: f32 = 860.0;
/// A day's mark and the step to the next.
const DAY: f32 = 22.0;
const DAY_STEP: f32 = 30.0;

/// Today, as days since 1970.
fn today() -> i64 {
    chrono::Local::now().date_naive().signed_duration_since(chrono::NaiveDate::default()).num_days()
}

/// Everything that can be pressed.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Hit {
    Search,
    CloseSearch,
    New,
    More,
    Field,
    /// A row, by its place in the store.
    Row(usize),
    Remove(usize),
    /// A habit on a day: how many days ago.
    Day(usize, i64),
}

/// Where everything is.
#[derive(Default)]
struct Layout {
    field: R,
    /// The part that scrolls, and the rows in it: left edge and width.
    list: R,
    rows: (f32, f32),
}

struct Page {
    id: Id,
    size: (f32, f32),
    text: Text,
    top: Top<Hit>,
    title: PageTitle,
    lay: Layout,
    scroll: Scroll,
    empty: Empty,
    add: TextField,
    search: TextField,
    searching: bool,
    fx: Fades<Hit>,
    moving: bool,
    hits: Vec<(R, Hit)>,
    pointer: (f32, f32),
    store: Store,
    /// The places in the store of what is listed now.
    shown: Vec<usize>,
}

impl Page {
    fn fill(&self) -> Fill<'static, Hit> {
        Fill {
            search: Some((Hit::Search, i18n::t("lite.habits.search"))),
            searching: self.searching,
            new: Some((Hit::New, "ui/plus", i18n::t("lite.habits.new"))),
            ..Fill::default()
        }
    }

    fn layout(&mut self) {
        let (w, h) = self.size;
        let fill = self.fill();
        self.top.layout(&self.text, w, &fill);
        let pad = parts::page_pad(w);
        let page = (w - 2.0 * pad).min(PAGE_W);
        let x = pad;
        let y = parts::DETAILS_TOP;
        self.title.layout(&self.text, (x, y, page), parts::title_size(w), i18n::t("lite.habits.title"), "", 0);
        self.lay.field = (x, (y + self.title.h + GAP).round(), page, FIELD_H);
        let list = (self.lay.field.1 + FIELD_H + GAP).round();
        self.lay.list = (0.0, list, w, (h - list).max(0.0));
        // The ground of a row is wider than its texts: they stand under the title.
        self.lay.rows = (x - ROW_PAD, page + 2.0 * ROW_PAD);
        self.find();
    }

    /// What is listed: everything, or what the search finds.
    fn find(&mut self) {
        let q = self.search.text().trim().to_lowercase();
        self.shown = (0..self.store.items.len()).filter(|&i| q.is_empty() || self.store.items[i].text.to_lowercase().contains(&q)).collect();
        self.scroll.layout(self.shown.len() as f32 * theme::line(ROW_TWO) + FOOT, self.lay.list.3);
    }

    fn row(&self, at: usize) -> R {
        let h = theme::line(ROW_TWO);
        (self.lay.rows.0, self.lay.list.1 + at as f32 * h - self.scroll.offset(), self.lay.rows.1, h)
    }

    fn paint_all(&mut self, cv: &mut Canvas) {
        let mut hits = std::mem::take(&mut self.hits);
        hits.clear();
        still_tone(cv, (0.0, 0.0, self.size.0, 300.0));
        self.title.paint(cv, &mut self.text, 0.0);
        hits.push((self.lay.field, Hit::Field));
        self.add.paint(cv, &mut self.text, self.lay.field, FIELD_TEXT, i18n::t("lite.habits.add"));

        let list = self.lay.list;
        self.scroll.pane(cv, list);
        if self.shown.is_empty() {
            let (icon, title, body) = if self.store.items.is_empty() { ("ui/check", "lite.habits.empty", "lite.habits.empty.body") } else { ("ui/search", "lite.habits.none", "lite.habits.none.body") };
            self.empty.paint_in(cv, &mut self.text, list, icon, i18n::t(title), i18n::t(body));
        }
        // The rows are pushed whether or not this paint reaches them.
        let rows: Vec<(usize, R)> = self.shown.iter().enumerate().map(|(at, &i)| (i, self.row(at))).filter(|(_, r)| r.1 + r.3 > list.1 && r.1 < list.1 + list.3).collect();
        for &(i, r) in &rows {
            hits.push((r, Hit::Row(i)));
            hits.push((Self::remove_r(r), Hit::Remove(i)));
            hits.extend((0..self.days()).map(|ago| (Self::day_r(r, ago), Hit::Day(i, ago))));
        }
        clipped(cv, list, |cv| {
            for &(i, r) in &rows {
                self.paint_row(cv, i, r);
            }
            self.scroll.paint_bar(cv, list);
        });

        let fill = self.fill();
        let fx = &self.fx;
        self.top.paint(cv, &mut self.text, &fill, None, true, |k| fx.get(k), fx.get(Hit::More));
        if let Some(r) = self.top.field {
            let parts = field::search_bar(cv, &mut self.text, r, &self.search, i18n::t("lite.habits.search"), 0.0, fx.get(Hit::CloseSearch));
            hits.push((r, Hit::Search));
            hits.extend(parts.clear.map(|c| (c, Hit::CloseSearch)));
        }
        hits.extend(self.top.hits().map(|(r, k)| (r, k.unwrap_or(Hit::More))));
        self.hits = hits;
    }

    /// How many days a row of this width shows.
    fn days(&self) -> i64 {
        if self.size.0 < chrome::NARROW { 3 } else { 7 }
    }

    /// The mark of the day `ago` days ago in row `r`.
    fn day_r(r: R, ago: i64) -> R {
        let right = Self::remove_r(r).0 - 14.0;
        (right - DAY - ago as f32 * DAY_STEP, (r.1 + (r.3 - DAY) / 2.0 + 5.0).round(), DAY, DAY)
    }

    fn remove_r(r: R) -> R {
        (r.0 + r.2 - ROW_PAD - ICON, (r.1 + (r.3 - ICON) / 2.0).round(), ICON, ICON)
    }

    fn paint_row(&mut self, cv: &mut Canvas, i: usize, r: R) {
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        let item = &self.store.items[i];
        let now = today();
        let lit = self.fx.get(Hit::Row(i)).max(self.fx.get(Hit::Remove(i)));
        data::row_ground(cv, r, false, lit);
        let x = r.0 + ROW_PAD;
        let remove = Self::remove_r(r);
        let first = Self::day_r(r, self.days() - 1).0;
        let streak = match item.streak(now) {
            0 => i18n::t("lite.habits.start").to_string(),
            n => i18n::tp("lite.habits.streak", n as i64, &[]),
        };
        parts::row_text(cv, &mut self.text, r, x, first - 14.0 - x, &item.text, &streak, false);
        let muted = theme::current().color("palette.muted");
        for ago in 0..self.days() {
            let d = Self::day_r(r, ago);
            let date = Date::from_days(now - ago);
            access::add(cv, d, || Info::new(Role::Switch, &format!("{}, {}-{:02}-{:02}", item.text, date.year, date.month, date.day)));
            field::round_check(cv, d.0 + DAY / 2.0, d.1 + DAY / 2.0, DAY, item.days.contains(&(now - ago)), None, 1.5, self.fx.get(Hit::Day(i, ago)));
            let day = date.day.to_string();
            self.text.draw_center(cv, &day, d.0 + DAY / 2.0, d.1 - 3.0, 10.0, lite_ui::Weight::Regular, muted);
        }
        access::add(cv, remove, || Info::button(i18n::t("lite.habits.remove")));
        IconButton::new("ui/trash").strength(lit.max(0.35)).paint(cv, remove, self.fx.get(Hit::Remove(i)));
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        let on = |h: Hit| !matches!(h, Hit::Row(_) | Hit::Remove(_) | Hit::Day(..)) || inside(self.lay.list, x, y);
        self.hits.iter().rev().find(|(r, h)| inside(*r, x, y) && on(*h)).map(|(_, h)| *h)
    }

    fn rect_of(&self, hit: Hit) -> Option<R> {
        self.hits.iter().find(|(_, h)| *h == hit).map(|(r, _)| *r)
    }

    /// The typing goes to the field, to the search, or to nobody.
    fn focus(&mut self, cx: &mut Cx<Self>, add: bool, search: bool) {
        self.add.focused = add;
        self.search.focused = search;
        self.searching = search || !self.search.is_empty();
        self.again(cx);
    }

    /// Something that moves the page changed.
    fn again(&mut self, cx: &mut Cx<Self>) {
        self.layout();
        self.fx.reset();
        cx.mark(self.id);
    }

    fn press(&mut self, cx: &mut Cx<Self>, hit: Hit, x: f32) {
        app::trace_input(format_args!("acted {hit:?}"));
        match hit {
            Hit::New => self.focus(cx, true, false),
            Hit::Field => {
                self.add.click(&self.text, self.lay.field, x, FIELD_TEXT);
                self.focus(cx, true, false);
            }
            Hit::Search => {
                if let Some(r) = self.top.field {
                    self.search.click(&self.text, field::search_parts(r, !self.search.is_empty()).field, x, 13.5);
                }
                self.focus(cx, false, true);
            }
            Hit::CloseSearch => {
                self.search.set("");
                self.focus(cx, false, false);
            }
            Hit::Row(i) => {
                self.store.toggle(i, today());
                cx.mark_area(self.id, self.lay.list);
            }
            Hit::Day(i, ago) => {
                self.store.toggle(i, today() - ago);
                cx.mark_area(self.id, self.lay.list);
            }
            Hit::Remove(i) => {
                self.store.remove(i);
                self.again(cx);
            }
            Hit::More => {
                let fill = self.fill();
                self.top.toggle_menu(&self.text, &fill, self.size);
                cx.mark(self.id);
            }
        }
    }
}

impl App for Page {
    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        self.paint_all(cv);
    }

    fn configured(&mut self, _cx: &mut Cx<Self>, _id: Id, w: u32, h: u32) {
        self.size = (w as f32, h as f32);
        self.layout();
    }

    fn targets(&self, _id: Id, out: &mut lite_ui::nav::Targets) {
        out.hits(&self.hits);
    }

    fn window_menu(&self, _id: Id) -> Vec<MenuEntry> {
        chrome::numbered(self.menu())
    }

    fn window_menu_run(&mut self, cx: &mut Cx<Self>, _id: Id, action: u32) {
        if let Some(hit) = chrome::pick(self.menu(), action) {
            self.press(cx, hit, 0.0);
        }
    }

    /// `refresh`: the MCP server changed what is kept.
    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        if msg == "refresh" {
            self.store = Store::load();
            self.again(cx);
        }
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                self.pointer = (x, y);
                self.fx.hover(self.hit_at(x, y));
            }
            Pointer::Leave => _ = self.fx.hover(None),
            Pointer::Press { button: BTN_LEFT, x, y } => match self.hit_at(x, y) {
                Some(hit) => self.press(cx, hit, x),
                // The top stands for a title bar: dragging it moves the window.
                None if y < top::H => cx.begin_move(id),
                None => self.focus(cx, false, false),
            },
            Pointer::Scroll { dy } if inside(self.lay.list, self.pointer.0, self.pointer.1) => {
                if self.scroll.by(dy) {
                    cx.mark_scroll(id, self.lay.list, &self.scroll);
                }
            }
            _ => {}
        }
    }

    fn key_repeat(&self) -> bool {
        self.add.focused || self.search.focused
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if k.ctrl && k.letter == Some('n') {
            return self.focus(cx, true, false);
        }
        if k.ctrl && k.letter == Some('f') {
            return self.focus(cx, false, true);
        }
        if k.code == keys::code::ESC {
            self.search.set("");
            return self.focus(cx, false, false);
        }
        if self.add.focused {
            if self.add.key(k) == FieldEvent::Submit && self.store.add(self.add.text()) {
                self.add.set("");
                self.scroll.reset();
                return self.again(cx);
            }
            cx.mark_area(self.id, inflate(self.lay.field, 2.0));
        } else if self.search.focused {
            if self.search.key(k) == FieldEvent::Changed {
                self.scroll.reset();
                self.find();
            }
            cx.mark(self.id);
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let running = self.fx.running();
        self.moving = !running.is_empty();
        for r in running.into_iter().filter_map(|h| self.rect_of(h)) {
            cx.mark_area(self.id, inflate(r, 2.0));
        }
        cx.mark_scroll(self.id, self.lay.list, &self.scroll);
    }

    fn animating(&self, _id: Id) -> bool {
        self.moving || self.scroll.running()
    }
}

impl Page {
    /// What the top bar's menu of this window offers.
    fn menu(&self) -> Vec<(Hit, MenuEntry)> {
        vec![(Hit::New, MenuEntry::action(0, i18n::t("lite.habits.new"), Some("ui/plus"))), (Hit::Search, MenuEntry::action(0, i18n::t("lite.habits.search"), Some("ui/search")))]
    }
}

fn main() {
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    app::run(APP, |cx: &mut Cx<Page>| {
        let size = (900, 640);
        let id = cx.open_window(WindowSpec { app_id: APP, title: i18n::t("lite.habits.title").to_string(), size, min_size: (320, 420) });
        cx.set_window_controls(id, Some(top::CY));
        cx.set_tint(id, Some(OWN));
        Page {
            id,
            size: (size.0 as f32, size.1 as f32),
            text: Text::new(),
            top: Top::default(),
            title: PageTitle::default(),
            lay: Layout::default(),
            scroll: Scroll::default(),
            empty: Empty::default(),
            add: TextField::default(),
            search: TextField::default(),
            searching: false,
            fx: Fades::default(),
            moving: false,
            hits: Vec::new(),
            pointer: (0.0, 0.0),
            store: Store::load(),
            shown: Vec::new(),
        }
    });
}
