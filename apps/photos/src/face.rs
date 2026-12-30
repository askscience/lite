//! Photos' other face, in the experimental session (docs/boards.md): the same library,
//! viewer and editor as widgets over a thread ([`lite_ui::loom`]). There are two boards.
//! The library is where one starts: the pictures in the large widget, the search, the
//! sections, the places and the albums around it, and what was looked at along the
//! thread. A picture opens on a board of its own ([`crate::board`]).

use std::rc::Rc;
use std::time::Instant;

use lite_photos_core::edit::Recipe;
use lite_photos_core::store;
use lite_ui::app::{Cx, Pointer, BTN_LEFT};
use lite_ui::field;
use lite_ui::geom::inside;
use lite_ui::loom::{Grow, Knot, Look, Loom, Mark, Out, Pen, Place, Skin, Tile, AMBER, BLUE, CORAL, GREEN, PINK, TEAL, VIOLET};
use lite_ui::tiny_skia::Pixmap;
use lite_ui::{chrome, i18n, icon, keys::code, Canvas, Key, Text, R};

use crate::{t, view, Act, Hit, Kind, Photos, Press, View, SECTIONS, USER};

/// The session that has this face says so.
const ASKED: &str = "LITE_LOOM";
/// The bar of the scroll, beside the pictures.
pub const BAR: f32 = 10.0;
/// The name of a large widget, over what it holds.
const HEAD: f32 = 52.0;
/// Points kept of what was looked at.
const MOST: usize = 40;

/// What only the boards have.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Bd {
    /// A ratio of the crop.
    Ratio(u8),
    Look(u8),
    /// The photo is in this album, or not.
    InAlbum(u16),
    NewAlbum,
    /// The other photos of the place.
    Here,
}

const WIDE: Place = [0.0, 0.0, 4.0, 4.0];
const LIBRARY: [Tile; 5] = [
    Tile::main("shelf", WIDE, BLUE),
    Tile::tool("find", [4.0, 0.0, 1.0, 0.75], VIOLET),
    Tile::tool("kinds", [4.0, 0.75, 1.0, 1.45], AMBER).grows(Grow::Places(&[("shelf", [0.0, 0.0, 3.5, 4.0]), ("kinds", [3.5, 0.0, 1.5, 3.25]), ("find", [3.5, 3.25, 1.5, 0.75])])),
    Tile::tool("places", [4.0, 2.2, 1.0, 0.8], GREEN).filled().calm().grows(Grow::Beside(&["find", "kinds", "albums"])),
    Tile::tool("albums", [4.0, 3.0, 1.0, 1.0], PINK).grows(Grow::Beside(&["find", "kinds", "places"])),
];

pub struct Face {
    pub loom: Loom<Hit>,
    text: Text,
    /// What was looked at in the library, a point each.
    kept: Vec<View>,
    at: usize,
    /// The photo that was open: the last point of the library.
    was: Option<(i64, String)>,
    /// Photos in each section.
    counts: [i64; 5],
    last: Instant,
    /// The photo that is open.
    pub(crate) open: Open,
}

/// The board of one photo.
#[derive(Default)]
pub struct Open {
    pub id: i64,
    /// The recipe at each point of the thread, and the one looked at.
    pub steps: Vec<(Knot, Recipe)>,
    pub cur: usize,
    /// How much of the picture is this light, from dark to bright.
    pub light: Vec<f32>,
    /// The picture under each look, for the photo and the size they were made for.
    pub looks: Vec<Rc<Pixmap>>,
    pub looks_of: (i64, u64, u32, u32),
    /// The colors around the picture.
    pub glow: Option<(i64, Rc<Pixmap>)>,
    /// The width of the finer picture that was asked for.
    pub asked: u32,
    /// The albums it is in, and how many photos the library has of its place.
    pub albums: Vec<i64>,
    pub here: i64,
    /// Where the pointer took hold of the picture, and whether it moved since.
    pub held: Option<(f32, f32)>,
    pub moved: bool,
    pub pressed: Option<(Instant, u8)>,
}

impl Face {
    pub fn wanted() -> Option<Face> {
        std::env::var_os(ASKED).filter(|v| v == "1")?;
        let look = Look::load();
        look.dress(AMBER);
        Some(Face { loom: Loom::new(look), text: Text::new(), kept: Vec::new(), at: 0, was: None, counts: [0; 5], last: Instant::now(), open: Open::default() })
    }
}

fn hue(k: Kind) -> u32 {
    match k {
        Kind::Favorites => AMBER,
        Kind::Videos => VIOLET,
        Kind::Recent => TEAL,
        Kind::Places | Kind::Results => GREEN,
        Kind::Albums | Kind::Album(_) => PINK,
        Kind::Trash => CORAL,
        Kind::Search => VIOLET,
        Kind::All => BLUE,
    }
}

/// The widget a page of cards stands on.
fn host(k: Kind) -> Option<&'static str> {
    match k {
        Kind::Albums => Some("albums"),
        Kind::Places => Some("places"),
        _ => None,
    }
}

/// The part of a widget a control drawn in the window's measures has: `r` in the
/// widget's own units, `area` where it stands.
pub(crate) fn units(p: &Pen<Hit>, area: R, r: R) -> R {
    let z = p.w / area.2.max(1.0);
    ((r.0 - area.0) * z, (r.1 - area.1) * z, r.2 * z, r.3 * z)
}

/// Round tools beside the name of a large widget, the last at the edge. Those that can
/// do nothing now are only drawn.
pub(crate) fn tools(p: &mut Pen<Hit>, list: &[(Hit, &'static str, &str, bool, bool)]) -> f32 {
    let own = p.skin;
    let mut x = p.w - p.pad - 16.0;
    for (h, name, label, on, off) in list.iter().rev() {
        if *off {
            icon::draw(p.cv, name, x, 27.0, 18.0, lite_ui::color::fade(own.ink, 0.3));
        } else {
            if !on {
                (p.skin.accent, p.skin.on) = (own.line, own.ink);
            }
            p.round_at((x, 27.0), 16.0, Mark::Icon(name), label, *h);
            p.skin = own;
        }
        x -= 38.0;
    }
    x + 16.0
}

pub fn layout(p: &mut Photos) {
    if p.viewer.is_some() {
        return p.lay_out_photo();
    }
    let Some(mut f) = p.face.take() else { return };
    p.lay.compact = p.w <= chrome::NARROW;
    f.loom.set(&LIBRARY);
    f.loom.resize(p.w, p.h);
    // A page of cards stands where its widget has grown.
    let page = host(p.view.kind);
    if page != f.loom.grown().filter(|g| page.is_some() || matches!(*g, "albums" | "places")) {
        f.loom.grow(page);
    }
    if f.kept.is_empty() {
        f.kept.push(p.view.clone());
    }
    let on = page.unwrap_or("shelf");
    if let Some(r) = f.loom.body(on, HEAD) {
        p.lay.body = (r.0.round(), r.1.round(), (r.2 + BAR).round(), r.3.round());
    }
    p.lay.search = f.loom.body("find", 44.0).map_or((0.0, 0.0, 0.0, 0.0), |r| (r.0, r.1.round(), r.2, 34.0));
    let mut v: Vec<Knot> = f.kept.iter().map(|v| Knot { name: name_of(p, v), hue: hue(v.kind) }).collect();
    v.extend(f.was.iter().map(|w| Knot { name: w.1.clone(), hue: AMBER }));
    f.loom.knots(v, f.at);
    p.face = Some(f);
    p.head_id = None;
    // The pinned tags, then the pictures or the cards.
    let active = p.active_tags().into_iter().filter(|t| p.tags.pins.has(&t.id)).collect();
    p.tags.set_active(active);
    let row = if p.selecting { 0.0 } else { p.tags.row_h() };
    let (x, w) = view::column(p);
    p.tags.place(&p.text, (x, 0.0, if row > 0.0 { w } else { 0.0 }, row));
    (p.lay.chips_y, p.lay.tags_y, p.lay.grid_y) = (0.0, 0.0, row);
    view::layout_cards(p);
    if view::is_empty(p) {
        let (r, text) = (view::empty_rect(p), view::empty_state(p).2);
        p.empty_h = p.empty.layout(&p.text, text, r.2);
    }
}

/// What a view is called.
fn name_of(p: &Photos, v: &View) -> String {
    match v.kind {
        Kind::Album(id) => p.albums.iter().find(|a| a.id == id).map_or_else(|| v.title.clone(), |a| a.name.clone()),
        Kind::Results if v.title.is_empty() => t("plugin.photos.results").into(),
        Kind::Results | Kind::Search => v.title.clone(),
        k => SECTIONS.iter().find(|s| s.0 == k).map(|s| t(s.2).to_string()).unwrap_or_default(),
    }
}

/// A file's name as the title of its board.
pub(crate) fn stem(name: &str) -> String {
    name.rsplit_once('.').map_or(name, |n| n.0).to_string()
}

impl Photos {
    /// The listing was read again.
    pub fn face_loaded(&mut self) {
        let Some(f) = &mut self.face else { return };
        for (n, i) in f.counts.iter_mut().zip(view::SIDE) {
            *n = store::count(&self.db, USER, &View::section(SECTIONS[i].0).params()).unwrap_or(0);
        }
    }

    /// Another view: a point more, or the one before again.
    pub fn face_seen(&mut self) {
        let v = self.view.clone();
        let Some(f) = &mut self.face else { return };
        let same = |k: Option<&View>| k.is_some_and(|k| k.kind == v.kind && (k.title == v.title || k.kind != Kind::Results));
        if same(f.kept.get(f.at)) {
            f.kept[f.at] = v;
        } else if f.at > 0 && same(f.kept.get(f.at - 1)) {
            f.at -= 1;
        } else {
            f.kept.truncate(f.at + 1);
            f.kept.push(v);
            f.was = None;
            if f.kept.len() > MOST {
                f.kept.remove(0);
            }
            f.at = f.kept.len() - 1;
        }
    }

    /// The photo that was open stays the last point.
    pub(crate) fn face_was(&mut self, id: i64, name: &str) {
        if let Some(f) = &mut self.face {
            f.kept.truncate(f.at + 1);
            f.was = Some((id, stem(name)));
        }
    }

    fn over_face(&self) -> bool {
        self.face.is_none() || self.menu.is_some() || self.dialog.is_some() || self.chooser.is_some() || self.tags.is_open()
    }

    /// Over the page or the search field: the pointer is theirs.
    fn on_live(&self, x: f32, y: f32) -> bool {
        self.viewer.is_none() && self.face.as_ref().is_some_and(|f| !f.loom.growing()) && (inside(self.lay.body, x, y) || inside(self.lay.search, x, y))
    }

    /// The pointer on the board; false: it is for what stands over it.
    pub fn face_pointer(&mut self, cx: &mut Cx<Self>, ev: &Pointer) -> bool {
        if self.over_face() {
            // The press that opened a dialog ends under it.
            let Some(f) = self.face.as_mut().filter(|f| f.loom.holding() && matches!(ev, Pointer::Release { .. })) else { return false };
            f.loom.pointer(ev);
            self.face_marks(cx);
            return true;
        }
        let at = match *ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } | Pointer::Press { x, y, .. } | Pointer::Release { x, y, .. } => (x, y),
            Pointer::Scroll { .. } => self.pointer,
            Pointer::Leave => (-1.0, -1.0),
        };
        self.pointer = at;
        let held = self.face.as_ref().is_some_and(|f| f.loom.holding());
        if !held && (self.press != Press::None || self.on_live(at.0, at.1)) {
            return false;
        }
        for h in self.fx.hover(None) {
            self.mark_hit(cx, h);
        }
        if self.viewer.is_some() && self.photo_pointer(cx, ev) {
            return true;
        }
        if matches!(ev, Pointer::Press { .. }) && self.search.focused {
            self.search.focused = false;
            cx.mark_area(self.id, self.lay.search);
        }
        let Some(f) = &mut self.face else { return false };
        let was = f.loom.grown();
        let out = f.loom.pointer(ev);
        self.face_grew(cx, was);
        if let Some(o) = out {
            self.face_out(cx, o, at);
        }
        self.face_marks(cx);
        true
    }

    fn face_marks(&mut self, cx: &mut Cx<Self>) {
        let Some(f) = &mut self.face else { return };
        for r in f.loom.dirty() {
            cx.mark_area(self.id, r);
        }
    }

    /// Makes a widget grow.
    pub(crate) fn face_grow(&mut self, cx: &mut Cx<Self>, id: &str) {
        let Some(f) = &mut self.face else { return };
        let was = f.loom.grown();
        f.loom.grow(if was == Some(id) { None } else { Some(id) });
        self.face_grew(cx, was);
        cx.mark(self.id);
    }

    /// Another widget has grown, or none: what it holds comes with it.
    fn face_grew(&mut self, cx: &mut Cx<Self>, was: Option<&'static str>) {
        let Some(f) = &self.face else { return };
        let now = f.loom.grown();
        if now == was {
            return;
        }
        if self.viewer.is_some() {
            return self.photo_grew(cx);
        }
        let paged = host(self.view.kind);
        match now {
            Some("albums") if paged != now => {
                self.load_albums();
                self.set_view(cx, View::section(Kind::Albums), false);
            }
            Some("places") if paged != now => {
                self.load_places();
                self.set_view(cx, View::section(Kind::Places), false);
            }
            _ if paged.is_some() && paged != now => {
                // Back to the pictures seen before.
                let v = f.kept[..=f.at].iter().rev().find(|v| host(v.kind).is_none()).cloned();
                self.set_view(cx, v.unwrap_or(View::section(Kind::All)), false);
                // A widget that grew instead of the page still does.
                if let Some(f) = &mut self.face {
                    f.loom.grow(now);
                }
                self.relayout(cx);
            }
            _ => self.relayout(cx),
        }
    }

    /// A key on the board; false: the board has nothing to do with it.
    pub fn face_key(&mut self, cx: &mut Cx<Self>, k: Key) -> bool {
        let Some(f) = &self.face else { return false };
        let (writing, grown) = (f.loom.writing(), f.loom.grown());
        if !writing {
            if self.viewer.is_some() {
                if self.photo_key(cx, &k, grown.is_some()) {
                    return true;
                }
            } else {
                let own = match k.code {
                    code::ESC => grown.is_none(),
                    code::DELETE | code::PAGE_DOWN | code::PAGE_UP | code::HOME | code::END => true,
                    _ => k.ctrl || matches!(k.ch, Some('+' | '=' | '-')),
                };
                if own || self.search.focused {
                    return false;
                }
            }
        }
        let Some(f) = &mut self.face else { return false };
        let Ok(out) = f.loom.key(&k) else { return true };
        self.face_grew(cx, grown);
        if let Some(o) = out {
            self.face_out(cx, o, self.pointer);
        }
        self.face_marks(cx);
        true
    }

    fn face_out(&mut self, cx: &mut Cx<Self>, out: Out<Hit>, at: (f32, f32)) {
        match out {
            Out::Say(s) => ask_chat(&s),
            out if self.viewer.is_some() => self.photo_out(cx, out, at),
            Out::Press(h, _) => self.press(cx, h, at.0, at.1, BTN_LEFT),
            Out::Drag(..) => {}
            Out::Go(i) => {
                let Some(f) = &mut self.face else { return };
                if let Some(v) = f.kept.get(i).cloned() {
                    if i != f.at {
                        f.at = i;
                        self.set_view(cx, v, false);
                    }
                } else if let Some((id, _)) = f.was {
                    self.open_id(cx, id);
                }
            }
        }
    }

    /// The board moves on.
    pub fn face_tick(&mut self, cx: &mut Cx<Self>) {
        let Some(f) = &mut self.face else { return };
        let dt = f.last.elapsed().as_secs_f32();
        f.last = Instant::now();
        let grows = f.loom.growing();
        if f.loom.tick(dt) {
            if grows { cx.mark(self.id) } else { cx.mark_area(self.id, f.loom.thread_area()) }
        }
    }

    fn face_title(&self) -> String {
        match &self.viewer {
            Some(v) => v.item.as_ref().map(|i| stem(&i.name)).unwrap_or_default(),
            None => name_of(self, &self.view),
        }
    }
}

/// A question for the assistant, as from the other apps.
fn ask_chat(q: &str) {
    let msg = format!("ask {q}");
    if !lite_ui::app::send("lite-chat", &msg) {
        if let Ok(mut c) = std::process::Command::new("lite-chat").arg(&msg).spawn() {
            std::thread::spawn(move || c.wait());
        }
    }
}

pub fn paint(p: &mut Photos, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>, want: &mut Vec<(i64, u32)>) {
    let Some(mut f) = p.face.take() else { return };
    let title = p.face_title();
    let photo = p.viewer.is_some();
    let say = if photo { String::new() } else { view::status_words(p).unwrap_or_default() };
    if !photo {
        // The face counts as there for the page's own measures.
        hits.push((p.lay.search, Hit::Search));
        if let Some(c) = field::search_parts(p.lay.search, !p.search.is_empty()).clear {
            hits.push((c, Hit::SearchClear));
        }
    }
    let (text, counts) = (&mut f.text, f.counts);
    let mut open = std::mem::take(&mut f.open);
    let areas = |id: &str| f.loom.area(id).unwrap_or_default();
    let pic = areas("pic");
    let mut page = Vec::new();
    f.loom.paint(cv, text, &title, &say, |id, pen| match id {
        _ if photo => p.draw_photo(&mut open, id, pen, pic),
        "shelf" => draw_shelf(p, pen, &mut page, want),
        "find" => draw_find(p, pen),
        "kinds" => draw_kinds(p, pen, &counts),
        "places" => draw_places(p, pen, &mut page, want),
        _ => draw_albums(p, pen, &mut page, want),
    });
    f.open = open;
    p.face = Some(f);
    if !photo {
        view::body_hits(p, hits);
    }
}

// ---------- the widgets of the library ----------

/// The name of a large widget with its tools; the name takes what they leave.
pub(crate) fn heading(p: &mut Pen<Hit>, name: &str, sub: &str, list: &[(Hit, &'static str, &str, bool, bool)]) {
    use lite_ui::text::baseline;
    use lite_ui::Weight;
    let end = if list.is_empty() { p.w - p.pad } else { tools(p, list) - 22.0 };
    let base = baseline(p.y, 23.0, 17.0);
    let x = p.pad;
    let x = p.text.draw_fit(p.cv, name, x, base, 17.0, Weight::Medium, p.skin.ink, (end - x).max(20.0)) + 12.0;
    if end - x > 40.0 {
        p.text.draw_fit(p.cv, sub, x, base, 15.0, Weight::Regular, p.skin.muted, end - x);
    }
    p.y += 27.0;
}

fn act(a: Act, on: bool, off: bool) -> (Hit, &'static str, &'static str, bool, bool) {
    (Hit::Act(a), a.icon(), a.label(), on, off)
}

fn page(p: &mut Photos, pen: &mut Pen<Hit>, hits: &mut Vec<(R, Hit)>, want: &mut Vec<(i64, u32)>) {
    pen.window(|cv, _| view::paint_body(p, cv, hits, want));
}

fn draw_shelf(p: &mut Photos, pen: &mut Pen<Hit>, hits: &mut Vec<(R, Hit)>, want: &mut Vec<(i64, u32)>) {
    let n = p.rows.len();
    if p.selecting {
        let mut v: Vec<_> = view::sel_actions(p).iter().map(|a| act(a.id, false, a.disabled)).collect();
        v.push(act(Act::Done, true, false));
        let n = p.sel.len();
        heading(pen, &i18n::tp("plugin.photos.count.selected", n as i64, &[("count", &n.to_string())]), "", &v);
    } else {
        let mut v = Vec::new();
        if p.view.prev.is_some() {
            v.push((Hit::Back, "ui/chevron-left", t("plugin.photos.back"), false, false));
        }
        v.extend(view::head_actions(p).iter().filter(|a| a.id != Act::Open).map(|a| act(a.id, false, a.disabled)));
        v.extend(view::top_actions(p).iter().filter(|a| !a.in_menu).map(|a| act(a.id, a.active, a.disabled)));
        v.push((Hit::Tags, "ui/filter", t("lite.photos.filters"), !p.active_tags().is_empty(), false));
        heading(pen, &view::items(n), "", &v);
    }
    page(p, pen, hits, want);
}

fn draw_find(p: &mut Photos, pen: &mut Pen<Hit>) {
    pen.title(t("plugin.photos.search.label"), "");
    // The name writes too, and the field in its own measures.
    pen.hit((0.0, 0.0, pen.w, 42.0), t("plugin.photos.search.label"), p.search.focused, Hit::Search);
    let (r, fx) = (p.lay.search, [p.fx.get(Hit::Search), p.fx.get(Hit::SearchClear)]);
    pen.window(|cv, text| {
        field::search_bar(cv, text, r, &p.search, "", fx[0], fx[1]);
    });
}

fn draw_kinds(p: &Photos, pen: &mut Pen<Hit>, counts: &[i64; 5]) {
    pen.title(t("plugin.photos.section.library"), "");
    let low = if pen.big { 120.0 } else { 0.0 };
    let room = (((pen.h - pen.pad * 0.6 - low - pen.y) / 32.0) as usize).clamp(1, 5);
    let on = view::SIDE.iter().position(|i| SECTIONS[*i].0 == p.view.kind);
    for k in 0..room {
        // The one that shows is always among them.
        let k = if k + 1 == room { on.filter(|o| *o >= room).unwrap_or(k) } else { k };
        let i = view::SIDE[k];
        let sub = if counts[k] > 0 { counts[k].to_string() } else { String::new() };
        pen.choice(view::side_label(i), &sub, on == Some(k), Hit::Section(i as u8));
    }
    if pen.big {
        let v = [Act::Import, Act::Scan, Act::Settings].map(|a| (a.label(), false, Hit::Act(a)));
        pen.chips(&v, true);
    }
}

fn draw_places(p: &mut Photos, pen: &mut Pen<Hit>, hits: &mut Vec<(R, Hit)>, want: &mut Vec<(i64, u32)>) {
    if pen.big {
        heading(pen, t("plugin.photos.section.places"), &p.places.len().to_string(), &[]);
        return page(p, pen, hits, want);
    }
    let n = p.places.len();
    pen.title(t("plugin.photos.section.places"), &if n > 1 { n.to_string() } else { String::new() });
    let Some(best) = p.places.iter().max_by_key(|p| p.count) else {
        return pen.words(t("plugin.photos.empty.places"), 16.0, pen.pad * 0.5);
    };
    let name = best.name.split(',').next().unwrap_or_default();
    pen.number(if name.is_empty() { t("plugin.photos.places.unnamed") } else { name });
    pen.foot(&view::items(best.count.max(0) as usize), 0.0);
}

fn draw_albums(p: &mut Photos, pen: &mut Pen<Hit>, hits: &mut Vec<(R, Hit)>, want: &mut Vec<(i64, u32)>) {
    let title = t("plugin.photos.section.albums");
    if pen.big {
        heading(pen, title, &p.albums.len().to_string(), &[act(Act::NewAlbum, true, false)]);
        return page(p, pen, hits, want);
    }
    let n = p.albums.len();
    pen.title(title, &if n > 0 { n.to_string() } else { String::new() });
    if n == 0 {
        pen.chips(&[(t("plugin.photos.album.new"), false, Hit::Act(Act::NewAlbum))], true);
        return;
    }
    let room = (((pen.h - pen.pad * 0.6 - pen.y) / 32.0) as usize).clamp(1, n);
    let on = p.albums.iter().position(|a| p.view.kind == Kind::Album(a.id));
    for k in 0..room {
        let k = if k + 1 == room { on.filter(|o| *o >= room).unwrap_or(k) } else { k };
        let a = &p.albums[k];
        pen.choice(&a.name, &a.count.to_string(), on == Some(k), Hit::Album(k as u32));
    }
}

/// The picture's own marks are light in every look.
pub(crate) fn on_picture(p: &mut Pen<Hit>) -> Skin {
    let own = p.skin;
    (p.skin.accent, p.skin.on) = (lite_ui::rgba(20, 20, 24, 0.62), lite_ui::tiny_skia::Color::WHITE);
    own
}
