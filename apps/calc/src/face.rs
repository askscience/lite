//! Calc's other face, in the experimental session (docs/boards.md): the same document,
//! grid, actions and menus over a thread ([`lite_ui::loom`]). The table has the window; what
//! a column comes to, a chart, the cell, what to show only and a "what if" come beside the
//! cell that is touched. A month without numbers waits in fog with what it may come to.
//! Every step of the document is a point one can go back to.

use std::collections::{BTreeMap, HashMap};
use std::time::Instant;

use lite_calc_core::engine::{col_name, parse_range, ref_name, Pos, Value};
use lite_calc_core::workbook::{Filter, FilterCol};
use lite_office::shell::Ev;
use lite_ui::app::{App as _, Cx, Pointer};
use lite_ui::canvas::{clipped, fill_rect, fill_rrect, zoomed, Canvas};
use lite_ui::color::fade;
use lite_ui::feedback;
use lite_ui::formatbar;
use lite_ui::grid::Block;
use lite_ui::i18n::{self, tf};
use lite_ui::keys::code;
use lite_ui::loom::{Fog, Grow, Knot, Look, Loom, Mark, Out, Pen, Place, Skin, Tile, AMBER, BLUE, GREEN, PINK, VIOLET};
use lite_ui::menu::{Entry, Item};
use lite_ui::text::baseline;
use lite_ui::{inside, plot, Key, Text, Weight, R};

use crate::doc::{block_name, key as key_of};
use crate::facts::{Facts, Gap};
use crate::{input, t, tag, view, Act, Calc};

/// The session that has this face says so.
const ASKED: &str = "LITE_LOOM";

/// What can be touched on the widgets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tap {
    Do(Act),
    /// Item of a menu of the application, by its tag.
    Menu(u32, u32),
    /// The column of the table with these numbers.
    Column(usize),
    /// Only the rows with value `i` of the column that is shown.
    Only(usize),
    /// The column to choose values of.
    By(usize),
    /// Value `i` in or out, beside the others.
    With(usize),
    AllValues,
    /// The values there is no room for: the widget grows.
    More,
    What(usize),
    Reset,
    Take,
    Kind(usize),
    /// Another chart of the sheet.
    Chart(usize),
    ChartDo(u32),
    /// What the empty month may come to: it counts, or it is written by hand, or back.
    Use,
    Mine,
    Back,
}

const SIDE: Place = [3.0, 0.0, 2.0, 4.0];
const TABLE: Place = [0.0, 0.0, 3.0, 3.0];
const LOW: [Place; 2] = [[0.0, 3.0, 1.5, 1.0], [1.5, 3.0, 1.5, 1.0]];

const GRID: Tile = Tile::main("grid", [0.0, 0.0, 4.0, 3.0], GREEN);
const TOT: Tile = Tile::tool("tot", [4.0, 0.0, 1.0, 1.0], GREEN).filled().calm();
const CHART: Tile = Tile::tool("chart", [4.0, 1.0, 1.0, 1.4], BLUE);
const CELL: Tile = Tile::tool("cell", [0.0, 3.0, 1.0, 1.0], AMBER);
const ONLY: Tile = Tile::tool("only", [1.0, 3.0, 1.5, 1.0], PINK);
const WHAT: Tile = Tile::tool("what", [3.0, 3.0, 1.0, 1.0], VIOLET).filled().calm();

const TILES: [Tile; 6] = [
    GRID,
    TOT.grows(Grow::Places(&[("tot", SIDE), ("grid", TABLE), ("cell", LOW[0]), ("only", LOW[1])])),
    CHART.grows(Grow::Places(&[("chart", [2.0, 0.0, 3.0, 4.0]), ("grid", [0.0, 0.0, 2.0, 3.0]), ("tot", [0.0, 3.0, 1.0, 1.0]), ("cell", [1.0, 3.0, 1.0, 1.0])])),
    CELL.grows(Grow::Places(&[("cell", SIDE), ("grid", TABLE), ("tot", LOW[0]), ("only", LOW[1])])),
    ONLY.grows(Grow::Places(&[("only", SIDE), ("grid", TABLE), ("tot", LOW[0]), ("what", LOW[1])])),
    WHAT.grows(Grow::Places(&[("what", SIDE), ("grid", TABLE), ("tot", LOW[0]), ("only", LOW[1])])),
];

/// On a phone the table has no room beside another that has grown.
const PHONE: [Tile; 6] = [
    GRID,
    TOT.grows(Grow::Beside(&["chart", "cell"])),
    CHART.grows(Grow::Beside(&["tot", "cell"])),
    CELL.grows(Grow::Beside(&["tot", "chart"])),
    ONLY.grows(Grow::Beside(&["tot", "what"])),
    WHAT.grows(Grow::Beside(&["tot", "only"])),
];

/// Before a document is open: the recent ones.
const HOME: [Tile; 3] = [
    Tile::main("recent", [0.0, 0.0, 4.0, 4.0], GREEN),
    Tile::tool("new", [4.0, 0.0, 1.0, 1.0], GREEN).filled().stays(),
    Tile::tool("open", [4.0, 1.0, 1.0, 1.0], BLUE).stays(),
];
/// Room beside and under the table alone, for its bars.
pub const BARS: f32 = 8.0;
/// The fog of the month without numbers.
const GAP: u32 = 1;

pub struct Face {
    pub loom: Loom<Tap>,
    text: Text,
    last: Instant,
    /// The pointer was on the grid or on another part with hands of its own.
    on_live: bool,
    /// What the points were made for.
    points: (u64, usize, usize, String),
    /// How much wider than their own the columns are, to fill the window.
    pub stretch: f32,
    s: Shows,
}

/// What the widgets show.
#[derive(Default)]
struct Shows {
    facts: Facts,
    /// The values one can choose of a column: as the filter names them, as they are shown,
    /// whether their rows show.
    values: (usize, Vec<(String, String, bool)>),
    /// The column they are of, when it was chosen.
    by: Option<usize>,
    /// Percent more or less of a column, and what the table comes to with it.
    what: BTreeMap<usize, i32>,
    outcome: Option<f64>,
    /// The chart shown last.
    chart: usize,
    /// The month that waits; whether it was taken, with the document right after; the names
    /// of those one writes by hand.
    gap: Option<Gap>,
    taken: Option<u64>,
    mine: Vec<String>,
    /// The row of the tools, the page of the recent documents, the widget of the cell.
    tools: R,
    recent: R,
    /// How much of that page is left out over it: its title is the board's.
    skipped: f32,
    cell: R,
}

impl Shows {
    /// Percent of column `c` that is tried.
    fn part(&self, c: usize) -> i32 {
        self.what.get(&c).copied().unwrap_or(0)
    }
}

impl Face {
    pub fn wanted() -> Option<Face> {
        std::env::var_os(ASKED).filter(|v| v == "1")?;
        let look = Look::load();
        look.dress(GREEN);
        Some(Face { loom: Loom::new(look).with_all(), text: Text::new(), last: Instant::now(), on_live: false, points: (u64::MAX, 0, 0, String::new()), stretch: 1.0, s: Shows { facts: Facts::none(), ..Shows::default() } })
    }

    /// The scale of the board.
    fn k(&self) -> f32 {
        self.loom.unit()
    }

    /// The names of the documents, over the risen thread.
    fn strip(&self) -> R {
        self.loom.names_area()
    }
}

/// Another document is there.
pub fn fresh(me: &mut Calc) {
    if let Some(f) = &mut me.face {
        f.s.what.clear();
        (f.s.gap, f.s.taken) = (None, None);
        f.s.mine.clear();
        f.loom.untouched();
        (f.s.facts, f.s.by, f.s.outcome, f.s.chart) = (Facts::none(), None, None, 0);
        f.points.0 = u64::MAX;
    }
}

/// A board has the ground of its look, not the app's tint.
pub fn plain(me: &Calc, cx: &mut Cx<Calc>) {
    if me.face.is_some() {
        cx.set_tint(me.sh.id, None);
    }
}

/// Where a menu opens: at the tool pressed, else where the pointer is.
pub fn anchor(me: &Calc) -> Option<R> {
    let f = me.face.as_ref()?;
    let (x, y) = me.sh.pointer;
    let y = if inside(f.s.tools, x, y) { f.s.tools.1 + f.s.tools.3 - 6.0 } else { y };
    Some((x, y, 1.0, 1.0))
}

// ---------- Layout ----------

/// Gives the grid, the formula, the tabs and the tools their places on the widgets.
pub fn lay_out(me: &mut Calc) {
    let Some(f) = &mut me.face else { return };
    let (w, h) = (me.sh.w, me.sh.h);
    let phone = w < h * 0.9;
    f.loom.set(if me.sh.home { &HOME } else if phone { &PHONE } else { &TILES });
    f.loom.resize(w, h);
    let none = R::default();
    (me.lay_bar, me.lay_grid, me.lay_tabs, f.s.tools) = (none, none, none, none);
    me.sh.lay.title = f.strip();
    if me.sh.home {
        me.small = true;
        f.s.recent = f.loom.area("recent").unwrap_or_default();
        me.sh.start.layout(&me.sh.text, &me.sh.kind, f.s.recent.2, f.s.recent.3);
        let s = &me.sh.start;
        f.s.skipped = if s.docs.is_empty() { 0.0 } else { s.file(0).1 + s.scroll.offset() - 16.0 };
        me.sh.start.layout(&me.sh.text, &me.sh.kind, f.s.recent.2, f.s.recent.3 + f.s.skipped);
        f.loom.knots(vec![Knot { name: t(me.sh.kind.title).to_string(), hue: GREEN }], 0);
        f.points.0 = u64::MAX;
        return;
    }
    let grown = f.loom.grown();
    me.small = true;
    if let Some(mut b) = f.loom.body("grid", 10.0) {
        (b.2, b.3) = (b.2 + BARS, b.3 + BARS);
        [me.lay_bar, me.lay_grid, me.lay_tabs] = view::rooms(b, false, me.d.wb.sheets.len() > 1);
    }
    if let (Some("cell"), Some(b)) = (grown, f.loom.body("cell", 96.0)) {
        f.s.cell = f.loom.area("cell").unwrap_or_default();
        me.lay_bar = view::rooms(b, true, false)[0];
        f.s.tools = (b.0 - 8.0, b.1 + me.lay_bar.3 + 4.0, b.2 + 16.0, formatbar::HEIGHT);
    }
    // The document's part of the window: what is outside is the shell's.
    let own = [me.lay_bar, me.lay_grid, me.lay_tabs];
    let own = || own.iter().filter(|r| r.2 > 0.0 && r.3 > 0.0);
    let (x, y) = own().fold((f32::MAX, f32::MAX), |a, r| (a.0.min(r.0), a.1.min(r.1)));
    let (right, low) = own().fold((0.0f32, 0.0f32), |a, r| (a.0.max(r.0 + r.2), a.1.max(r.1 + r.3)));
    me.sh.lay.body = (x, y, (right - x).max(0.0), (low - y).max(0.0));
    let tools = view::tools(me);
    let r = me.face.as_ref().map_or(none, |f| f.s.tools);
    me.sh.tools.layout(if r.3 > 0.0 { &tools } else { &[] }, r);
}

/// The table fills the window, unless the person chose a zoom.
pub fn fit(me: &mut Calc) {
    if me.face.is_none() || me.sh.home {
        return;
    }
    fit_zoom(me);
    let own = me.d.widths();
    let cols = me.d.extent().1.min(64) as usize;
    let wide: f32 = (0..cols).map(|c| own.get(&c).copied().unwrap_or(crate::COL_W)).sum::<f32>() * me.zoom;
    if let Some(f) = &mut me.face {
        // A table of one or two columns does not become a wide empty one.
        f.stretch = if cols < 3 { 1.0 } else { ((me.lay_grid.2 - BARS) / wide.max(1.0)).clamp(1.0, 2.2) };
    }
}

fn fit_zoom(me: &mut Calc) {
    let s = me.d.sheet();
    if let Some(z) = me.zooms.get(&s.name) {
        return me.zoom = *z;
    }
    if !me.small {
        return me.zoom = s.setup.zoom.map_or(1.0, |z| (z as f32 / 100.0).clamp(0.5, 2.0));
    }
    let own = me.d.widths();
    let cols = me.d.extent().1.min(64) as usize;
    let wide: f32 = (0..cols).map(|c| own.get(&c).copied().unwrap_or(crate::COL_W)).sum();
    if wide <= 0.0 {
        return me.zoom = 1.15;
    }
    let (heights, _) = me.d.heights();
    let high: f32 = (0..me.d.extent().0.min(200) as usize).map(|r| heights.get(&r).copied().unwrap_or(crate::ROW_H)).sum();
    let z = ((me.lay_grid.2 - BARS) / wide).clamp(0.9, 1.5);
    // Whole rows too, when that takes little.
    let whole = (me.lay_grid.3 - BARS) / high.max(1.0);
    me.zoom = if whole >= (z * 0.75).max(0.9) { z.min(whole) } else { z };
}

// ---------- What there is to tell ----------

/// The widgets follow the document and the cell.
pub fn sync(me: &mut Calc, cx: &mut Cx<Calc>) {
    if me.face.is_none() {
        return;
    }
    learn(me);
    let Some(f) = &mut me.face else { return };
    for id in ["tot", "chart", "cell", "only", "what"] {
        if let Some(r) = f.loom.area(id) {
            cx.mark_area(me.sh.id, r);
        }
    }
    cx.mark_area(me.sh.id, f.loom.say_area());
}

fn learn(me: &mut Calc) {
    let Some(mut f) = me.face.take() else { return };
    let now = (me.d.rev(), me.d.wb.active, me.hidden.len());
    let (r, c) = me.active;
    let fresh = f.s.facts.key != now;
    if fresh || !f.s.facts.table.contains(r, c) && !me.d.raw(r, c).is_empty() {
        let new = Facts::of(&me.d, (r, c), &me.hidden);
        if new.table != f.s.facts.table || new.key.1 != f.s.facts.key.1 {
            f.s.what.clear();
        }
        f.s.facts = new;
        let shown = &f.s.facts;
        f.s.what.retain(|c, _| shown.tried().any(|x| x.at == *c));
        f.s.outcome = (!f.s.what.is_empty()).then(|| f.s.facts.outcome(&me.d, &f.s.what));
        let filter = me.d.sheet().filter.as_ref();
        let chosen = filter.and_then(|x| x.columns.keys().next()).and_then(|c| lite_calc_core::engine::parse_col(c)).map(|c| c as usize);
        f.s.by = f.s.by.filter(|c| (f.s.facts.table.c0..=f.s.facts.table.c1).contains(c));
        let by = f.s.by.or(chosen).or(f.s.facts.label).unwrap_or(f.s.facts.table.c0);
        f.s.gap = f.s.facts.gap(&me.d).filter(|g| !f.s.mine.contains(&g.name)).or(f.s.gap.take().filter(|_| f.s.taken == Some(me.d.rev())));
        if f.s.taken != Some(me.d.rev()) {
            f.s.taken = None;
        }
        f.s.values = (by, if f.s.facts.table.is_cell() { Vec::new() } else { in_order(me, range(me, &f.s.facts), by) });
    }
    f.s.chart = me.chart.unwrap_or(f.s.chart).min(me.d.sheet().charts.len().saturating_sub(1));
    let (points, cur) = me.d.points();
    let title = me.title();
    let was = (me.d.rev(), points.len(), cur, title.clone());
    if !me.sh.home && f.points != was {
        let first = Knot { name: title, hue: BLUE };
        f.loom.knots(std::iter::once(first).chain(points.into_iter().map(|(name, hue)| Knot { name, hue })).collect(), cur);
        f.loom.others(other(me).into_iter().map(|r| r.1).collect());
        f.points = was;
    }
    me.face = Some(f);
}

/// The values of column `c`: numbers and dates by size, texts as they come in the sheet
/// (the months of a year, not their alphabet).
fn in_order(me: &Calc, (a, b): (Pos, Pos), c: usize) -> Vec<(String, String, bool)> {
    let mut v = input::values_of(me, (a, b), c);
    let mut met: HashMap<String, usize> = HashMap::new();
    for r in a.row as usize..b.row as usize {
        let x = me.d.value(r, c);
        if matches!(x, Some(lite_calc_core::engine::Value::Number(_))) {
            return v;
        }
        met.entry(lite_calc_core::workbook::filter_text(x)).or_insert(r);
    }
    v.sort_by_key(|x| met.get(&x.0).copied().unwrap_or(usize::MAX));
    v
}

/// The cells the values are of: those of the filter, else the table.
fn range(me: &Calc, facts: &Facts) -> (Pos, Pos) {
    me.d.sheet().filter.as_ref().and_then(|f| parse_range(&f.range, me.d.sheet().rows)).unwrap_or_else(|| {
        let (mut a, b) = facts.filtered();
        if !facts.head {
            // The first row of a filter is its header.
            a.row = a.row.saturating_sub(1).max(1);
        }
        (a, b)
    })
}

/// A number as column `c` of the table writes them.
fn written(me: &Calc, facts: &Facts, c: usize, n: f64) -> String {
    let n = (n * 1e4).round() / 1e4;
    let num = (facts.first()..=facts.last()).find(|r| matches!(me.d.value(*r, c), Some(Value::Number(_)))).and_then(|r| me.d.look(r, c).num);
    match num {
        Some(f) => me.d.loc.seen("0", Some(&Value::Number(n)), Some(&f)).text,
        None => me.d.loc.number(n),
    }
}

fn signed(s: String, n: f64) -> String {
    if n > 0.0 { format!("+{s}") } else { s }
}

/// The three parts of what is said of some cells: the sum, the average, how many.
fn told(me: &Calc, sum: f64, n: usize, all: usize) -> Vec<String> {
    let r = |x: f64| me.d.loc.number((x * 100.0).round() / 100.0);
    tf("plugin.calc.status.range", &[("sum", &r(sum)), ("average", &r(sum / n.max(1) as f64)), ("count", &all.to_string())]).split(" · ").map(str::to_string).collect()
}

/// The cell before this one, when it can be compared with it: the one over it where the rows
/// are moments, the one beside it where the columns are. And its name.
fn before(me: &Calc, facts: &Facts, (r, c): (usize, usize)) -> Option<(f64, String)> {
    let at = |r: usize, c: usize| if let Some(Value::Number(n)) = me.d.value(r, c) { Some(*n) } else { None };
    if facts.down && r > facts.first() && r <= facts.last() {
        return Some((at(r - 1, c)?, me.d.text(me.d.wb.active, &key_of(r - 1, facts.label?))));
    }
    let i = facts.columns.iter().position(|x| x.at == c).filter(|_| facts.across)?;
    let p = facts.columns.get(i.checked_sub(1)?)?;
    crate::facts::is_time(&facts.columns[i].name).then_some((at(r, p.at)?, p.name.clone()))
}

// ---------- Pointer and keys ----------

fn over(me: &Calc) -> bool {
    me.sh.popup.is_some() || me.sh.menu_open()
}

/// Over the grid, the formula, the tabs or the tools: the pointer is theirs.
fn live(me: &Calc, f: &Face, x: f32, y: f32) -> bool {
    !me.sh.home && !f.loom.growing() && !f.loom.covers(x, y) && [me.lay_grid, me.lay_bar, me.lay_tabs, f.s.tools].iter().any(|r| inside(*r, x, y))
}

/// The pointer on the board; false: it is for the document, or for what stands over it.
pub fn pointer(me: &mut Calc, cx: &mut Cx<Calc>, ev: &Pointer) -> bool {
    if me.face.is_none() || over(me) || me.drag.is_some() {
        return false;
    }
    let at = match *ev {
        Pointer::Enter { x, y } | Pointer::Motion { x, y } | Pointer::Press { x, y, .. } | Pointer::Release { x, y, .. } => (x, y),
        Pointer::Scroll { .. } => me.sh.pointer,
        Pointer::Leave => (-1.0, -1.0),
    };
    if let Some(f) = &mut me.face {
        if !matches!(ev, Pointer::Press { .. }) {
            f.loom.see(ev);
        }
    }
    marks(me, cx);
    let Some(f) = &me.face else { return false };
    if !f.loom.holding() {
        let on = live(me, f, at.0, at.1) || me.sh.tools.panel().is_some() || (me.hints.is_open() && me.hints.contains(at.0, at.1));
        let left = f.on_live && !on;
        if let Some(f) = &mut me.face {
            f.on_live = on;
        }
        if on {
            return false;
        }
        if left {
            // Nothing there is under the pointer any more.
            let (acts, tools) = (view::actions(me), view::tools(me));
            let _ = me.sh.pointer(cx, Pointer::Leave, &acts, &tools);
            input::pointer(me, cx, Pointer::Leave);
        }
    }
    if at.0 >= 0.0 {
        me.sh.pointer = at;
    }
    if let Pointer::Press { .. } = ev {
        if !input::commit(me, cx) || over(me) {
            return true;
        }
    }
    if me.sh.home && !me.face.as_ref().is_some_and(|f| f.loom.covers(at.0, at.1) || f.loom.holding()) && page(me, cx, ev, at) {
        return true;
    }
    let Some(f) = &mut me.face else { return false };
    let was = f.loom.grown();
    let out = f.loom.pointer(ev);
    if was != f.loom.grown() {
        me.relayout(cx);
        learn(me);
    }
    if let Some(o) = out {
        told_of(me, cx, o);
    }
    marks(me, cx);
    true
}

/// The page of the recent documents.
fn page(me: &mut Calc, cx: &mut Cx<Calc>, ev: &Pointer, at: (f32, f32)) -> bool {
    use lite_office::start::Hit;
    let (r, skipped) = me.face.as_ref().map_or(Default::default(), |f| (f.s.recent, f.s.skipped));
    if !inside(r, at.0, at.1) {
        return false;
    }
    match ev {
        Pointer::Scroll { dy } => {
            if me.sh.start.scroll.by(*dy) {
                cx.mark_area(me.sh.id, r);
            }
        }
        Pointer::Press { button, .. } if *button == lite_ui::app::BTN_LEFT => match me.sh.start.hit(at.0 - r.0, at.1 - r.1 + skipped) {
            Some(Hit::Open) => input::act(me, cx, Act::Open),
            Some(Hit::File(i)) => {
                if let Some(p) = me.sh.start.docs.get(i as usize).map(|d| d.path.clone()) {
                    input::event(me, cx, Ev::Open(p));
                }
            }
            None => {}
        },
        _ => {}
    }
    true
}

/// The other documents one can go to from this one.
fn other(me: &Calc) -> Vec<(std::path::PathBuf, String)> {
    crate::STORE.recent().into_iter().map(|r| (r.path, r.title)).filter(|r| me.d.path.as_ref() != Some(&r.0)).take(4).collect()
}

/// After the pointer or a key did something in the document: the tools stand beside the cell
/// that was pressed, and go when one writes or moves on by the keys.
pub fn beside(me: &mut Calc, cx: &mut Cx<Calc>, ev: Option<&Pointer>) {
    if me.face.is_none() || me.sh.home || over(me) {
        return;
    }
    let press = matches!(ev, Some(Pointer::Release { button, .. }) if *button == lite_ui::app::BTN_LEFT);
    if ev.is_some() && !press {
        // The wheel takes the cell away from under them.
        if !matches!(ev, Some(Pointer::Scroll { .. })) {
            return;
        }
    }
    let (sel, (r, c)) = (me.sel(), me.active);
    let q = me.grid.shown(me.grid.spread(sel)).filter(|_| press && me.edit.is_none() && me.drag.is_none());
    let Some(f) = &mut me.face else { return };
    let facts = &f.s.facts;
    let tools: &[&str] = if !sel.is_cell() {
        &["tot", "chart"]
    } else if facts.columns.iter().any(|x| x.at == c) && facts.table.contains(r, c) {
        if r < facts.first() { &["tot", "chart", "what"] } else { &["cell", "tot", "chart"] }
    } else if facts.table.contains(r, c) && !me.d.raw(r, c).is_empty() {
        &["cell", "only"]
    } else {
        &["cell"]
    };
    match q {
        Some(q) => f.loom.touched(q, tools),
        None => f.loom.untouched(),
    }
    marks(me, cx);
}

fn marks(me: &mut Calc, cx: &mut Cx<Calc>) {
    let Some(f) = &mut me.face else { return };
    for r in f.loom.dirty() {
        cx.mark_area(me.sh.id, r);
    }
}

/// A key on the board; false: it is for the document. Alt and a letter begin the words for
/// the assistant, as letters go in the cells.
pub fn key(me: &mut Calc, cx: &mut Cx<Calc>, k: &Key) -> bool {
    let Some(f) = &me.face else { return false };
    if over(me) || me.sh.tools.panel().is_some() {
        return false;
    }
    let mut k = *k;
    if !f.loom.takes(&k) {
        let calm = me.edit.is_none() && !me.hints.is_open();
        let letter = k.text().is_some_and(|c| c.is_alphabetic());
        let ours = if me.sh.home {
            letter && !k.alt
        } else if k.alt && calm {
            letter || matches!(k.code, code::LEFT | code::RIGHT)
        } else {
            k.code == code::ESC && calm && (f.loom.grown().is_some() || f.loom.has_tools()) && me.sel().is_cell() && me.chart.is_none()
        };
        if !ours {
            return false;
        }
        k.alt = false;
    }
    let grown = f.loom.grown();
    let Some(Ok(out)) = me.face.as_mut().map(|f| f.loom.key(&k)) else { return false };
    if grown != me.face.as_ref().and_then(|f| f.loom.grown()) {
        me.relayout(cx);
        learn(me);
    }
    if let Some(o) = out {
        told_of(me, cx, o);
    }
    marks(me, cx);
    true
}

fn told_of(me: &mut Calc, cx: &mut Cx<Calc>, out: Out<Tap>) {
    match out {
        Out::Press(Tap::What(c), at) => slide(me, cx, c, at.0, false),
        Out::Drag(Tap::What(c), at, done) => slide(me, cx, c, at.0, done),
        Out::Press(h, _) => tap(me, cx, h),
        Out::Drag(..) => {}
        Out::Go(i) => go(me, cx, i),
        Out::Say(s) => ask(&s),
        Out::All => {
            let v = me.window_menu(me.sh.id);
            if let Some(f) = &mut me.face {
                f.loom.everything(&v);
            }
        }
        Out::Run(n) => me.window_menu_run(cx, me.sh.id, n),
        Out::Other(0) => documents(me, cx),
        Out::Other(i) => {
            if let Some(r) = other(me).into_iter().nth(i - 1) {
                input::event(me, cx, Ev::Open(r.0));
            }
        }
    }
}

/// Words for the assistant.
fn ask(s: &str) {
    let msg = format!("ask {s}");
    if s.is_empty() || lite_ui::app::send("lite-chat", &msg) {
        return;
    }
    if let Ok(mut child) = std::process::Command::new("lite-chat").arg(&msg).spawn() {
        std::thread::spawn(move || child.wait());
    }
}

/// The document as it was at point `i`.
fn go(me: &mut Calc, cx: &mut Cx<Calc>, i: usize) {
    if me.sh.home || !input::commit(me, cx) {
        return;
    }
    let mut at = None;
    loop {
        let cur = me.d.points().1;
        if cur == i {
            break;
        }
        match me.d.step(cur > i) {
            Some(b) => at = Some(b),
            None => break,
        }
    }
    let Some(b) = at else { return };
    (me.anchor, me.active, me.chart) = ((b.r1, b.c1), (b.r0, b.c0), None);
    me.relayout(cx);
    me.grid.reveal(b.r0, b.c0);
    me.changed(cx, false);
}

fn slide(me: &mut Calc, cx: &mut Cx<Calc>, c: usize, part: f32, done: bool) {
    let by = ((part.clamp(0.0, 1.0) - 0.5) * 100.0).round() as i32;
    // The middle is easy to find again.
    let by = if by.abs() < 2 { 0 } else { by };
    let small = me.d.wb.cell_count() < 20_000;
    let Some(f) = &mut me.face else { return };
    if f.s.part(c) == by && !done {
        return;
    }
    let _ = if by == 0 { f.s.what.remove(&c) } else { f.s.what.insert(c, by) };
    if small || done {
        f.s.outcome = (!f.s.what.is_empty()).then(|| f.s.facts.outcome(&me.d, &f.s.what));
    }
    if let Some(r) = f.loom.area("what") {
        cx.mark_area(me.sh.id, r);
    }
}

fn tap(me: &mut Calc, cx: &mut Cx<Calc>, h: Tap) {
    let Some(f) = &me.face else { return };
    let facts = &f.s.facts;
    match h {
        Tap::Do(a) => input::act(me, cx, a),
        Tap::Menu(tag::FILTER, id) => {
            let by = f.s.values.0;
            me.about = by;
            if id < 2 && me.d.sheet().filter.is_none() {
                let head = facts.head;
                return input::sort(me, cx, by, id == 0, &[], head);
            }
            if me.d.sheet().filter.is_none() {
                filter(me, cx, by, None);
            }
            input::menu(me, cx, tag::FILTER, id);
        }
        Tap::Menu(what, id) => input::menu(me, cx, what, id),
        Tap::Column(c) => {
            let (a, b) = ((facts.first(), c), (facts.last(), c));
            me.select(cx, b, a, true);
        }
        Tap::Only(i) => {
            let Some((v, _, on)) = f.s.values.1.get(i).cloned() else { return };
            let alone = on && f.s.values.1.iter().filter(|x| x.2).count() == 1;
            let by = f.s.values.0;
            filter(me, cx, by, if alone { None } else { Some(vec![v]) });
        }
        Tap::With(i) => {
            let mut v = f.s.values.1.clone();
            if let Some(x) = v.get_mut(i) {
                x.2 = !x.2;
            }
            let (by, all) = (f.s.values.0, v.iter().all(|x| x.2));
            filter(me, cx, by, (!all).then(|| v.into_iter().filter(|x| x.2).map(|x| x.0).collect()));
        }
        Tap::More => {
            if let Some(f) = &mut me.face {
                f.loom.grow(Some("only"));
            }
            me.relayout(cx);
            learn(me);
        }
        Tap::AllValues => {
            let by = f.s.values.0;
            if me.d.sheet().filter.is_none() {
                filter(me, cx, by, None);
            }
            input::filter_menu(me, cx, by);
        }
        Tap::By(c) => {
            if let Some(f) = &mut me.face {
                (f.s.by, f.s.facts.key.0) = (Some(c), u64::MAX);
            }
            sync(me, cx);
        }
        Tap::What(_) => {}
        Tap::Use => {
            let Some(g) = f.s.gap.clone() else { return };
            let (Some(a), Some(b)) = (g.cells.first(), g.cells.last()) else { return };
            let at = Block::of(a.at, b.at);
            let cells = g.cells.iter().map(|x| (x.at.0, x.at.1, Some(x.formula.clone()))).collect();
            let looks = g.cells.iter().map(|x| (x.at.0, x.at.1, Some(me.d.look(x.like.0, x.like.1)))).collect();
            me.d.doing = Some((g.name, GREEN));
            me.d.set_all(cells, looks, at);
            me.d.doing = None;
            if let Some(f) = &mut me.face {
                f.s.taken = Some(me.d.rev());
                f.loom.decided(GAP, true);
            }
            me.changed(cx, false);
        }
        Tap::Back => {
            let whole = f.s.taken == Some(me.d.rev());
            if let Some(f) = &mut me.face {
                (f.s.taken, f.s.gap, f.s.facts.key.0) = (None, None, u64::MAX);
                f.loom.undecided(GAP);
            }
            if whole {
                me.d.step(true);
                me.changed(cx, true);
            }
        }
        Tap::Mine => {
            let Some(g) = f.s.gap.clone() else { return };
            if let Some(f) = &mut me.face {
                f.s.mine.push(g.name);
                (f.s.gap, f.s.facts.key.0) = (None, u64::MAX);
            }
            let at = g.cells[0].at;
            me.select(cx, at, at, true);
            cx.mark_area(me.sh.id, me.lay_grid);
        }
        Tap::Reset => {
            if let Some(f) = &mut me.face {
                (f.s.outcome, _) = (None, f.s.what.clear());
            }
            sync(me, cx);
        }
        Tap::Take => {
            let cells = facts.changed(&me.d, &f.s.what);
            let (Some(a), Some(b)) = (cells.first(), cells.last()) else { return };
            let at = Block::of((a.0, a.1), (b.0, b.1));
            let cells = cells.iter().map(|(r, c, n)| (*r, *c, Some(lite_calc_core::xlsx::value_text(&Value::Number(*n))))).collect();
            if let Some(f) = &mut me.face {
                (f.s.outcome, _) = (None, f.s.what.clear());
            }
            me.d.doing = Some((t("lite.calc.whatIf").to_string(), VIOLET));
            me.d.set_cells(cells, at);
            me.d.doing = None;
            me.changed(cx, false);
        }
        Tap::Kind(i) => {
            if me.d.sheet().charts.is_empty() {
                input::menu(me, cx, tag::CHART, i as u32);
            } else {
                me.chart = Some(f.s.chart);
                input::menu(me, cx, tag::CONTEXT, 40 + i as u32);
            }
        }
        Tap::Chart(i) => {
            me.chart = Some(i);
            me.sync(cx);
        }
        Tap::ChartDo(id) => {
            me.chart = Some(f.s.chart).filter(|c| *c < me.d.sheet().charts.len());
            if me.chart.is_some() {
                input::menu(me, cx, tag::CONTEXT, id);
            }
        }
    }
}

/// Shows only the rows with `values` in column `c`; with `None` all of them, and without a
/// filter any more when nothing else is chosen.
fn filter(me: &mut Calc, cx: &mut Cx<Calc>, c: usize, values: Option<Vec<String>>) {
    let Some(f) = &me.face else { return };
    let (a, b) = range(me, &f.s.facts);
    if a.row >= b.row {
        return;
    }
    let sel = me.sel();
    let name = format!("{}:{}", ref_name(a), ref_name(b));
    let had = me.d.sheet().filter.is_some();
    me.d.change(sel, |s| {
        s.unhide_filtered();
        let fl = s.filter.get_or_insert_with(|| Filter { range: name, columns: Default::default() });
        let col = fl.columns.entry(col_name(c as u32)).or_default();
        col.values = values;
        fl.columns.retain(|_, c| *c != FilterCol::default());
        if had && fl.columns.is_empty() {
            s.filter = None;
        }
    });
    me.changed(cx, true);
}

/// The menu of the document, under its name: all that is not on a widget.
pub fn documents(me: &mut Calc, cx: &mut Cx<Calc>) {
    let file = me.d.path.is_some();
    let item = |id: u32, label: String, icon: &'static str| Item::new(id, label, icon);
    let own = |k: &str| t(k).to_string();
    let mut rows = vec![
        Entry::Item(item(1, own("plugin.calc.toolbar.newSheet"), "ui/plus")),
        Entry::Item(item(2, own("lite.office.open"), "ui/folder-open")),
    ];
    let recent: Vec<Entry> = crate::STORE.recent().iter().take(12).enumerate().map(|(i, r)| Entry::Item(item(100 + i as u32, r.title.clone(), "ui/calc"))).collect();
    if !recent.is_empty() {
        rows.push(Entry::Submenu(item(0, own("plugin.calc.widget.recent.name"), "ui/clock"), recent));
    }
    rows.extend([Entry::Item(item(7, own("lite.office.home"), "ui/home")), Entry::Separator, Entry::Item(item(3, own("lite.office.save"), "ui/save").disabled(!me.d.dirty()))]);
    let kinds = ["OpenDocument (.ods)", "Excel (.xlsx)", "CSV"].iter().enumerate().map(|(i, k)| Entry::Item(item(20 + i as u32, k.to_string(), "ui/calc"))).collect();
    rows.push(Entry::Submenu(item(0, own("lite.office.saveAs"), "ui/save"), kinds));
    if lite_core::print::available() {
        rows.push(Entry::Item(item(8, own("lite.office.print"), "ui/printer")));
    }
    rows.extend([Entry::Item(item(6, format!("{}…", t("plugin.calc.chart.title")), "ui/pencil").disabled(file)), Entry::Separator, Entry::Item(item(5, own("plugin.calc.toolbar.deleteSheet"), "ui/trash").disabled(!file))]);
    let r = me.face.as_ref().map_or(R::default(), |f| f.strip());
    let x = me.face.as_ref().and_then(|f| f.loom.area("grid")).map_or(20.0, |g| g.0);
    me.sh.menu(cx, rows, (x, r.1 + r.3 * 0.3, 1.0, r.3 * 0.55), tag::DOCUMENTS);
}

// ---------- Time and painting ----------

pub fn tick(me: &mut Calc, cx: &mut Cx<Calc>) {
    let Some(f) = &mut me.face else { return };
    let dt = f.last.elapsed().as_secs_f32();
    f.last = Instant::now();
    if f.loom.settled().contains(&GAP) {
        (f.s.taken, f.s.gap) = (None, None);
    }
    if f.loom.tick(dt) {
        marks(me, cx);
    }
}

/// The month that waits, where its cells show.
fn fogs(me: &Calc, f: &Shows, loom: &Loom<Tap>) -> Vec<Fog<Tap>> {
    let Some(g) = f.gap.as_ref().filter(|_| !me.sh.home) else { return Vec::new() };
    let v = me.lay_grid;
    let low = me.grid.cut().unwrap_or(v.1 + v.3);
    let at: Vec<R> = g.cells.iter().filter(|x| me.on_view(x.at.0, x.at.1)).map(|x| me.grid.whole(x.at.0, x.at.1)).filter(|r| r.1 + r.3 <= low + 0.5 && r.0 + r.2 <= v.0 + v.2 && r.1 >= v.1).map(|r| (r.0 + 2.0, r.1 + 2.0, r.2 - 4.0, r.3 - 4.0)).collect();
    let (say, ways) = if f.taken.is_some() {
        (tf("lite.fog.counts", &[("name", &g.name)]), vec![(t("plugin.calc.cell.undo").to_string(), Tap::Back)])
    } else {
        (tf("lite.fog.average", &[("name", &g.name)]), vec![(t("lite.fog.use").to_string(), Tap::Use), (t("lite.fog.mine").to_string(), Tap::Mine)])
    };
    vec![Fog { id: GAP, at, ground: Skin::of(GREEN, false, loom.look).ground, hue: GREEN, say, ways, inside: false }]
}

/// What is said over the thread: what is wrong with the cell, the numbers of the selection,
/// when the document was saved.
fn say(me: &Calc) -> String {
    if me.sh.home {
        return String::new();
    }
    let wrong = matches!(me.d.value(me.active.0, me.active.1), Some(Value::Error(_)));
    if wrong || !me.sel().is_cell() {
        return view::status(me).0;
    }
    match me.saved_at.filter(|_| !me.d.dirty()) {
        Some(at) => tf("plugin.calc.status.savedAt", &[("time", &lite_office::files::local_time(at, "%H:%M"))]),
        None => String::new(),
    }
}

pub fn paint(me: &mut Calc, cv: &mut Canvas) {
    learn(me);
    if !me.sh.home {
        view::place_tips(me);
    }
    let Some(mut f) = me.face.take() else { return };
    let title = if me.sh.home { t(me.sh.kind.title).to_string() } else { format!("{}{}", me.title(), if me.d.dirty() { " \u{2022}" } else { "" }) };
    let say = say(me);
    let still = !f.loom.growing();
    let fogs = fogs(me, &f.s, &f.loom);
    f.loom.fogs(fogs);

    let Face { loom, text, s, .. } = &mut *f;
    loom.paint(cv, text, &title, &say, |id, p| draw(me, s, id, p));
    if let Some(since) = me.sh.busy {
        let k = f.k();
        feedback::spinner(cv, me.sh.w - 44.0 * k, 44.0 * k, 18.0, feedback::spinner_angle(since.elapsed()), f.loom.look.ink());
    }
    me.face = Some(f);
    if still && !me.sh.home {
        me.hints.paint(cv, &mut me.sh.text);
    }
    let (acts, tools) = (view::actions(me), view::tools(me));
    me.sh.paint_over(cv, &acts, &tools);
}

fn draw(me: &mut Calc, f: &Shows, id: &str, p: &mut Pen<Tap>) {
    match id {
        "grid" => draw_grid(me, f, p),
        "tot" => draw_total(me, f, p),
        "chart" => draw_chart(me, f, p),
        "cell" => draw_cell(me, f, p),
        "only" => draw_only(me, f, p),
        "what" => draw_what(me, f, p),
        "recent" => {
            let (r, skipped) = (f.recent, f.skipped);
            p.window(|cv, _| {
                zoomed(cv, (r.0, r.1 - skipped), 1.0, |cv| {
                    let sh = &mut me.sh;
                    sh.start.paint(cv, &mut sh.text, &sh.kind, |_| 0.0);
                });
            });
        }
        "new" => {
            p.title(t("plugin.calc.toolbar.newSheet"), "");
            p.round(Mark::Icon("ui/plus"), t("plugin.calc.toolbar.newSheet"), Tap::Do(Act::New));
        }
        _ => {
            p.title(t("lite.office.open"), "");
            p.round(Mark::Icon("ui/folder-open"), t("lite.office.open"), Tap::Do(Act::Open));
        }
    }
}

/// The tools of the format, where they are on a widget.
fn paint_tools(me: &mut Calc, f: &Shows, p: &mut Pen<Tap>) {
    if f.tools.3 <= 0.0 {
        return;
    }
    p.window(|cv, _| {
        let tools = view::tools(me);
        let sh = &mut me.sh;
        let (over, more) = (sh.fx.current(), sh.fx.current() == Some(lite_office::shell::Part::ToolMore));
        sh.tools.paint(cv, &mut sh.text, &tools, |a| f32::from(over == Some(lite_office::shell::Part::Tool(a))), f32::from(more));
    });
}

fn draw_grid(me: &mut Calc, f: &Shows, p: &mut Pen<Tap>) {
    let ground = p.skin.ground;
    p.window(|cv, _| {
        let mut r = me.lay_grid;
        paint_bars(me, cv);
        (r.2, r.3) = (r.2 - BARS, r.3 - BARS);
        clipped(cv, r, |cv| {
            view::paint_grid(me, cv);
            if f.taken.is_none() {
                paint_gap(me, f, cv);
            }
            // No row is cut in two, where they are not all as high.
            if let Some(y) = me.grid.cut().filter(|_| !me.grid.rows.even()) {
                fill_rect(cv, r.0, y, r.2, r.1 + r.3 - y, ground);
            }
            for tip in &me.tips {
                tip.paint(cv, &mut me.sh.text);
            }
            view::paint_edit(me, cv);
        });
        if me.lay_tabs.3 > 0.0 {
            view::paint_tabs(me, cv);
        }
    });
}

/// What the month may come to, as it would be written.
fn paint_gap(me: &mut Calc, f: &Shows, cv: &mut Canvas) {
    let Some(g) = &f.gap else { return };
    let _cell = lite_ui::theme::unscaled();
    let (size, ink) = (crate::view::CELL_TEXT * me.zoom, lite_ui::theme::current().color("palette.text"));
    for x in &g.cells {
        if !me.on_view(x.at.0, x.at.1) {
            continue;
        }
        let r = me.grid.whole(x.at.0, x.at.1);
        let s = match me.d.look(x.like.0, x.like.1).num {
            Some(n) => me.d.loc.seen("0", Some(&Value::Number(x.value)), Some(&n)).text,
            None => me.d.loc.number((x.value * 100.0).round() / 100.0),
        };
        me.sh.text.draw_right(cv, &s, r.0 + r.2 - 6.0 * me.zoom, baseline(r.1, r.3, size), size, Weight::Regular, ink);
    }
}

/// Where in the cells that hold something the table alone is, at its edges.
fn paint_bars(me: &Calc, cv: &mut Canvas) {
    let (g, v, z) = (&me.grid, me.lay_grid, f64::from(me.zoom));
    let (rows, cols) = me.d.extent();
    let (w, h) = (v.2 - BARS, v.3 - BARS);
    let (all_w, all_h) = ((g.cols.start(cols as usize) * z) as f32, (g.rows.start(rows as usize) * z) as f32);
    let (x, y) = g.offset();
    let ink = lite_ui::theme::current().color("control.scrollbar");
    let part = |room: f32, all: f32, at: f32| {
        let long = (room * room / all).max(24.0);
        ((room - long) * (at / (all - room)).clamp(0.0, 1.0), long)
    };
    if all_h > h + 2.0 {
        let (at, long) = part(h, all_h, y);
        fill_rrect(cv, v.0 + v.2 - 3.0, v.1 + at, 3.0, long, 1.5, ink);
    }
    if all_w > w + 2.0 {
        let (at, long) = part(w, all_w, x);
        let r = g.turned((v.0 + at, v.1 + v.3 - 3.0, long, 3.0));
        fill_rrect(cv, r.0, r.1, r.2, r.3, 1.5, ink);
    }
}

/// A name and a number on a row; it ends at the foot of the widget.
fn row(p: &mut Pen<Tap>, name: &str, value: &str, on: bool, h: Option<Tap>) -> bool {
    if p.y + 32.0 > p.h - p.pad * 0.5 {
        return false;
    }
    let (x, y, w) = (p.pad, p.y, p.inner());
    if on {
        fill_rrect(p.cv, x - 8.0, y + 1.0, w + 16.0, 30.0, 10.0, p.skin.line);
    }
    let base = baseline(y, 32.0, 17.0);
    let room = p.text.width(value, 17.0, Weight::Regular);
    p.text.draw_right(p.cv, value, x + w, base, 17.0, Weight::Regular, p.skin.ink);
    p.text.draw_fit(p.cv, name, x, base, 17.0, Weight::Regular, if on { p.skin.ink } else { p.skin.muted }, w - room - 12.0);
    if let Some(h) = h {
        p.hit((x - 8.0, y, w + 16.0, 32.0), name, on, h);
    }
    p.y += 32.0;
    true
}

fn draw_total(me: &mut Calc, f: &Shows, p: &mut Pen<Tap>) {
    let sel = me.sel();
    if !sel.is_cell() {
        let (sum, n, all) = me.d.totals(sel);
        if n > 0 {
            p.title(&block_name(sel), "");
            p.number(&me.d.loc.number((sum * 1e4).round() / 1e4));
            let v = told(me, sum, n, all);
            if !p.big {
                return p.foot(v.get(1).map_or("", |s| s), 0.0);
            }
            for s in &v[1..] {
                p.words(s, 17.0, p.pad);
            }
            p.y += 10.0;
            return columns(me, f, p);
        }
    }
    let Some(c) = f.facts.column(me.active.1) else {
        let sum = told(me, 0.0, 0, 0);
        p.title(sum[0].trim_end_matches(['0', ' ']), "");
        return p.number("0");
    };
    p.title(&c.name, "");
    p.number(&written(me, &f.facts, c.at, c.sum));
    let v = told(me, c.sum, c.many, c.many);
    let first = f.facts.columns.iter().position(|x| x.at == c.at).and_then(|i| i.checked_sub(1));
    let past = first.map(|i| &f.facts.columns[i]).filter(|b| f.facts.across && crate::facts::is_time(&c.name) && crate::facts::is_time(&b.name));
    let foot = match past {
        Some(b) => tf("lite.calc.against", &[("change", &signed(written(me, &f.facts, c.at, c.sum - b.sum), c.sum - b.sum)), ("name", &b.name)]),
        None => v.get(1).cloned().unwrap_or_default(),
    };
    if !p.big {
        return p.foot(&foot, 0.0);
    }
    if past.is_some() {
        p.words(&foot, 17.0, p.pad);
    }
    for s in &v[1..] {
        p.words(s, 17.0, p.pad);
    }
    p.y += 10.0;
    columns(me, f, p);
}

/// All the columns with what they come to; a touch selects one.
fn columns(me: &Calc, f: &Shows, p: &mut Pen<Tap>) {
    let at = f.facts.column(me.active.1).map(|c| c.at);
    for c in &f.facts.columns {
        if !row(p, &c.name, &written(me, &f.facts, c.at, c.sum), at == Some(c.at), Some(Tap::Column(c.at))) {
            break;
        }
    }
}

/// What the bars show: a name, the number, and which one is looked at.
type Bars = (String, Vec<(String, f64)>, Option<usize>);

/// The numbers for the bars: those of the chart, else the totals of the columns where these are
/// moments, else the column looked at.
fn bars(me: &mut Calc, f: &Shows) -> Bars {
    if let Some(ch) = me.d.sheet().charts.get(f.chart).cloned() {
        let d = me.d.chart_data(&ch);
        let v: Vec<(String, f64)> = d.names.iter().enumerate().map(|(i, n)| (n.clone(), d.series.iter().filter_map(|s| s.values.get(i).copied().flatten()).sum())).collect();
        let row = Some(me.active.0).filter(|r| (f.facts.first()..=f.facts.last()).contains(r)).map(|r| r - f.facts.first()).filter(|i| *i < v.len());
        return (if ch.title.is_empty() { t("plugin.calc.chart.edit").to_string() } else { ch.title }, v, row);
    }
    let facts = &f.facts;
    if facts.across {
        let v: Vec<_> = facts.columns.iter().filter(|c| crate::facts::is_time(&c.name)).collect();
        let on = v.iter().position(|c| c.at == me.active.1);
        let sum = told(me, 0.0, 0, 0);
        return (sum[0].trim_end_matches(['0', ' ']).to_string(), v.iter().map(|c| (c.name.clone(), c.sum)).collect(), on);
    }
    let Some(c) = facts.column(me.active.1) else { return (String::new(), Vec::new(), None) };
    let i = me.d.wb.active;
    let mut on = None;
    let mut v = Vec::new();
    for r in (facts.first()..=facts.last()).filter(|r| !me.hidden.contains(&(*r as u32 + 1))).take(400) {
        if r == me.active.0 {
            on = Some(v.len());
        }
        let n = if let Some(Value::Number(n)) = me.d.value(r, c.at) { *n } else { 0.0 };
        v.push((facts.label.map_or_else(|| (r + 1).to_string(), |l| me.d.text(i, &key_of(r, l))), n));
    }
    (c.name.clone(), v, on)
}

fn short(me: &Calc, n: f64) -> String {
    let a = n.abs();
    let one = |v: f64| me.d.loc.number((v * 10.0).round() / 10.0);
    if a >= 1e6 { format!("{}M", one(n / 1e6)) } else if a >= 1e5 { format!("{}k", one(n / 1e3)) } else if a >= 100.0 { me.d.loc.number(n.round()) } else { one(n) }
}

fn draw_bars(me: &Calc, p: &mut Pen<Tap>, (_, v, on): &Bars, low: f32) {
    let (top, w) = (p.y + 6.0, p.inner());
    let tall = p.h - p.pad - low - top - 46.0;
    if v.is_empty() || tall < 12.0 {
        return;
    }
    let n = ((w + 8.0) / 54.0).floor().clamp(1.0, 24.0) as usize;
    let n = n.min(v.len());
    // The last ones, or those up to the one looked at.
    let end = on.map_or(v.len(), |i| if i + n >= v.len() { v.len() } else { (i + 1).max(n) });
    let on = on.unwrap_or(v.len() - 1);
    let part = &v[end - n..end];
    let most = part.iter().map(|x| x.1.abs()).fold(0.0, f64::max).max(1e-9);
    let each = ((w + 8.0) / n as f32).min(110.0);
    for (i, (name, x)) in part.iter().enumerate() {
        let (x0, wide) = (p.pad + i as f32 * each, each - 8.0);
        let h = ((x.abs() / most) as f32 * tall).max(3.0);
        let y = top + 20.0 + tall - h;
        let here = end - n + i == on;
        fill_rrect(p.cv, x0, y, wide, h, (wide / 2.0).min(10.0).min(h / 2.0), if here { p.skin.accent } else { fade(p.skin.accent, 0.42) });
        let (s, name) = (short(me, *x), p.text.fit(name, 13.0, Weight::Regular, each - 3.0));
        let s = p.text.fit(&s, 13.0, Weight::Regular, each - 1.0);
        let mid = x0 + wide / 2.0;
        p.text.draw_center(p.cv, &s, mid, baseline(y - 20.0, 18.0, 13.0), 13.0, Weight::Regular, if here { p.skin.ink } else { p.skin.muted });
        p.text.draw_center(p.cv, &name, mid, baseline(top + 20.0 + tall + 6.0, 18.0, 13.0), 13.0, Weight::Regular, if here { p.skin.ink } else { p.skin.muted });
    }
}

fn draw_chart(me: &mut Calc, f: &Shows, p: &mut Pen<Tap>) {
    let b = bars(me, f);
    let chart = me.d.sheet().charts.get(f.chart).cloned();
    if !p.big {
        p.title(if b.0.is_empty() { t("plugin.calc.chart.type") } else { &b.0 }, "");
        if b.1.is_empty() {
            return p.words(t("plugin.calc.chart.empty"), 16.0, p.pad);
        }
        return draw_bars(me, p, &b, 0.0);
    }
    p.title(if b.0.is_empty() { t("plugin.calc.chart.type") } else { &b.0 }, &chart.as_ref().map(|c| c.cells()).unwrap_or_default());
    let many = me.d.sheet().charts.len();
    if many > 1 {
        let names: Vec<String> = me.d.sheet().charts.iter().enumerate().map(|(i, c)| if c.title.is_empty() { (i + 1).to_string() } else { c.title.clone() }).collect();
        let v: Vec<(&str, bool, Tap)> = names.iter().enumerate().take(8).map(|(i, n)| (n.as_str(), i == f.chart, Tap::Chart(i))).collect();
        p.y += 4.0;
        p.chips(&v, false);
    }
    // The kinds and the rest at the foot; the chart has the room between.
    let kinds: Vec<(String, bool, Tap)> = input::KINDS_OF_CHART.iter().enumerate().map(|(i, k)| (input::chart_name(k).to_string(), chart.as_ref().is_some_and(|c| c.kind == *k), Tap::Kind(i))).collect();
    let kinds: Vec<(&str, bool, Tap)> = kinds.iter().map(|k| (k.0.as_str(), k.1, k.2)).collect();
    let (title, cells) = (format!("{}…", t("plugin.calc.chart.title")), format!("{}…", t("plugin.calc.chart.range")));
    let rest: Vec<(&str, bool, Tap)> = chart.as_ref().map_or(Vec::new(), |c| {
        vec![(title.as_str(), false, Tap::ChartDo(30)), (cells.as_str(), false, Tap::ChartDo(31)), (t("plugin.calc.chart.header"), c.header, Tap::ChartDo(32)), (t("plugin.calc.chart.labels"), c.labels, Tap::ChartDo(33)), (t("plugin.calc.chart.delete"), false, Tap::ChartDo(34))]
    });
    let top = p.y;
    let low = rows_of(p, &kinds) + if rest.is_empty() { 0.0 } else { rows_of(p, &rest) + 8.0 };
    if let Some(ch) = &chart {
        let data = me.d.chart_data(ch);
        let r = (p.pad - 10.0, top + 4.0, p.inner() + 20.0, p.h - p.pad - low - top - 14.0);
        let loc = me.d.loc;
        plot::paint(p.cv, p.text, r, &data.plot(""), p.skin.ground, p.skin.ink, 1.3, &|n| loc.number(n), t("plugin.calc.chart.empty"));
    } else {
        draw_bars(me, p, &b, low + 14.0);
    }
    p.y = p.h - p.pad - low + 7.0;
    p.chips(&kinds, false);
    if !rest.is_empty() {
        p.y += 8.0;
        p.chips(&rest, false);
    }
}

/// How high the rows of these chips are, as [`Pen::chips`] lays them.
fn rows_of(p: &Pen<Tap>, v: &[(&str, bool, Tap)]) -> f32 {
    let (mut x, mut rows) = (0.0, 1.0);
    for c in v {
        let w = (p.text.width(c.0, 15.0, Weight::Regular) + 26.0).min(p.inner());
        if x > 0.0 && x + w > p.inner() {
            (x, rows) = (0.0, rows + 1.0);
        }
        x += w + 7.0;
    }
    rows * 39.0
}

fn draw_cell(me: &mut Calc, f: &Shows, p: &mut Pen<Tap>) {
    let ((r, c), facts) = (me.active, &f.facts);
    let i = me.d.wb.active;
    let within = facts.table.contains(r, c);
    let name = |at: Option<(usize, usize)>| at.filter(|a| within && *a != (r, c)).map(|(r, c)| me.d.text(i, &key_of(r, c))).filter(|s| !s.is_empty());
    let names = [name(facts.label.map(|l| (r, l))), name(facts.head.then_some((facts.table.r0, c)))].into_iter().flatten().collect::<Vec<_>>().join(", ");
    let address = block_name(me.sel());
    if names.is_empty() { p.title(&address, "") } else { p.title(&names, &address) }
    let shown = me.d.shown(r, c).text.replace('\n', " ");
    let raw = me.d.loc.editable(me.d.raw(r, c), me.d.value(r, c), me.look.num.as_ref());
    if shown.is_empty() {
        p.text.draw_fit(p.cv, t("plugin.calc.formula.placeholder"), p.pad, baseline(p.y, 40.0, 16.0), 16.0, Weight::Regular, p.skin.muted, p.w - 2.0 * p.pad);
        p.y += 46.0;
    } else {
        p.number(&shown);
    }
    let change = match (me.d.value(r, c), before(me, facts, (r, c))) {
        (Some(Value::Number(n)), Some((was, name))) if was != 0.0 => {
            let by = ((n / was - 1.0) * 100.0).round();
            Some(tf("lite.calc.against", &[("change", &signed(format!("{}%", me.d.loc.number(by)), by)), ("name", &name)]))
        }
        _ => None,
    };
    if !p.big {
        let foot = if raw.starts_with('=') { raw } else { change.unwrap_or_default() };
        return p.foot(&foot, 0.0);
    }
    p.window(|cv, _| view::paint_bar(me, cv));
    paint_tools(me, f, p);
    // Under the two rows that are the window's own.
    let low = f.tools.1 + f.tools.3;
    p.y = p.y.max((low - f.cell.1) / f.cell.3.max(1.0) * p.h + 10.0);
    if let Some(s) = change {
        p.words(&s, 17.0, p.pad);
        p.y += 8.0;
    }
    let now = me.look.num.as_ref().map_or("general", |n| n.kind.as_str()).to_string();
    p.title(t("plugin.calc.format.number"), "");
    let mut v: Vec<(&str, bool, Tap)> = input::KINDS.iter().enumerate().map(|(i, k)| (i18n::tn("plugin.calc.numfmt", k), *k == now, Tap::Menu(tag::NUMBER, i as u32))).collect();
    v.extend([(t("plugin.calc.numfmt.moreDecimals"), false, Tap::Menu(tag::NUMBER, 20)), (t("plugin.calc.numfmt.fewerDecimals"), false, Tap::Menu(tag::NUMBER, 21))]);
    if p.y + rows_of(p, &v) < p.h {
        p.chips(&v, false);
    }
    let v: Vec<(&str, bool, Tap)> = ["all", "outer", "inner", "top", "bottom", "left", "right", "thick", "none"].iter().enumerate().map(|(i, k)| (i18n::tn("plugin.calc.border", k), false, Tap::Menu(tag::BORDERS, i as u32))).collect();
    if p.y + 37.0 + rows_of(p, &v) < p.h {
        p.y += 10.0;
        p.title(t("plugin.calc.format.borders"), "");
        p.chips(&v, false);
    }
}

fn draw_only(me: &mut Calc, f: &Shows, p: &mut Pen<Tap>) {
    let (by, values) = &f.values;
    let title = |c: usize| if f.facts.head { me.d.text(me.d.wb.active, &key_of(f.facts.table.r0, c)) } else { String::new() };
    let title = |c: usize| Some(title(c)).filter(|s| !s.is_empty()).unwrap_or_else(|| col_name(c as u32));
    p.title(t("lite.calc.only"), &if f.facts.table.is_cell() { String::new() } else { title(*by) });
    if values.is_empty() {
        return;
    }
    let any = values.iter().any(|v| !v.2);
    let label = |s: &str| if s.is_empty() { t("plugin.calc.filter.blank").to_string() } else { s.to_string() };
    if !p.big {
        // As many as there is room for, the ones that show first.
        let room = ((p.h - p.y - p.pad + 7.0) / 39.0).floor().max(1.0) * 39.0;
        let names: Vec<(usize, String)> = values.iter().enumerate().filter(|v| any && v.1 .2).chain(values.iter().enumerate().filter(|v| !(any && v.1 .2))).take(40).map(|(i, v)| (i, label(&v.1))).collect();
        let mut v: Vec<(&str, bool, Tap)> = Vec::new();
        for (i, n) in &names {
            v.push((n, any && values[*i].2, Tap::Only(*i)));
            if rows_of(p, &v) > room {
                v.pop();
                break;
            }
        }
        let mut more = String::new();
        while v.len() < values.len() {
            more = format!("+{}", values.len() - v.len());
            let mut all = v.clone();
            all.push((&more, false, Tap::More));
            if v.is_empty() || rows_of(p, &all) <= room {
                break;
            }
            v.pop();
        }
        if !more.is_empty() {
            v.push((&more, false, Tap::More));
        }
        return p.chips(&v, true);
    }
    let names: Vec<(usize, String)> = (f.facts.table.c0..=f.facts.table.c1).take(10).map(|c| (c, title(c))).collect();
    let v: Vec<(&str, bool, Tap)> = names.iter().map(|(c, n)| (n.as_str(), c == by, Tap::By(*c))).collect();
    p.y += 4.0;
    p.chips(&v, false);
    p.y += 8.0;
    let on = me.d.sheet().filter.is_some();
    let ask = format!("{}…", t("plugin.calc.filter.condition"));
    let has = me.d.sheet().filter.as_ref().and_then(|x| x.columns.get(&col_name(*by as u32))).is_some_and(|c| c.condition.is_some());
    let mut v: Vec<(&str, bool, Tap)> = vec![(t("plugin.calc.sort.asc"), false, Tap::Menu(tag::FILTER, 0)), (t("plugin.calc.sort.desc"), false, Tap::Menu(tag::FILTER, 1)), (&ask, has, Tap::Menu(tag::FILTER, 2))];
    if on {
        v.push((t("plugin.calc.filter.remove"), false, Tap::Menu(tag::FILTER, 4)));
    }
    let low = rows_of(p, &v) + p.pad;
    let room = ((p.h - low - 6.0 - p.y) / 32.0).max(0.0) as usize;
    let part = if values.len() > room { room.saturating_sub(1) } else { values.len() };
    for (i, x) in values.iter().take(part).enumerate() {
        p.choice(&label(&x.1), "", x.2, Tap::With(i));
    }
    if part < values.len() {
        let y = p.y;
        p.chips(&[(&format!("+{}", values.len() - part), false, Tap::AllValues)], false);
        p.y = y;
    }
    p.y = p.h - low + 7.0;
    p.chips(&v, false);
}

fn draw_what(me: &mut Calc, f: &Shows, p: &mut Pen<Tap>) {
    p.title(t("lite.calc.whatIf"), "");
    let facts = &f.facts;
    // The one looked at, else the one with most to it.
    let most = || facts.tried().max_by(|a, b| a.sum.abs().total_cmp(&b.sum.abs()));
    let Some(c) = facts.tried().find(|c| c.at == me.active.1).or_else(|| facts.tried().find(|c| f.part(c.at) != 0)).or_else(most) else {
        return p.number("0");
    };
    let last = facts.columns.last().map_or(c.at, |l| l.at);
    let was = facts.all;
    let now = f.outcome.unwrap_or(was);
    p.number(&written(me, facts, last, now));
    let percent = |c: usize| { let n = f.part(c); signed(format!("{n}%"), f64::from(n)) };
    if !p.big {
        p.y = (p.h - p.pad - 36.0).max(p.y - 4.0);
        return p.slider(&c.name, &percent(c.at), f.part(c.at) as f32 / 100.0 + 0.5, Tap::What(c.at));
    }
    p.words(&signed(written(me, facts, last, now - was), now - was), 17.0, p.pad);
    p.y += 10.0;
    for c in facts.tried() {
        if p.y + 45.0 > p.h - p.pad - 44.0 {
            break;
        }
        p.slider(&c.name, &percent(c.at), f.part(c.at) as f32 / 100.0 + 0.5, Tap::What(c.at));
    }
    if !f.what.is_empty() {
        p.button(t("plugin.calc.filter.apply"), true, Tap::Take);
        let y = p.y;
        p.y = p.h - p.pad - 33.0;
        p.chips(&[("0%", false, Tap::Reset)], false);
        p.y = y;
    }
}
