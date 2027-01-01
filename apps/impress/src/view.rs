//! Layout and painting: the thumbnails, the stage with the slide, what is typed and
//! the chosen object's handles, the speaker notes. The shell (`lite_office::shell`)
//! draws the rest.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use lite_compat::odp_spec as spec;
use lite_impress_core::foreign::{Look as Layout, Mark};
use lite_impress_core::model::{DeckSlide, Element};
use lite_office::files;
use lite_ui::boxtext::{self, Editor, Style};
use lite_ui::canvas::{fill_rect, fill_rrect, Canvas};
use lite_ui::chrome::{self, MenuEntry, Spot, Title};
use lite_ui::color::fade;
use lite_ui::compact::Action;
use lite_ui::formatbar::Item;
use lite_ui::richbox::{self, Rich};
use lite_ui::text::Text;
use lite_ui::tiny_skia::{Color, Pixmap};
use lite_ui::{i18n, objects, pages, theme, Key, R};

use crate::foreign::{edit, paint as rich};
use crate::stage::{self, Show};
use crate::{icons, t, Act, Impress, Place};

const STRIP_W: f32 = 156.0;
const STRIP_H: f32 = 74.0;

pub fn actions(me: &Impress) -> Vec<Action<'static, Act>> {
    let new = Action::named(Act::New, "ui/plus", i18n::t("plugin.impress.toolbar.newDeck"));
    let open = Action::named(Act::Open, "ui/folder-open", i18n::t("lite.office.open"));
    if me.sh.home {
        return vec![open, new];
    }
    let mut v = vec![
        Action::icon(Act::Undo, icons::undo, i18n::t("plugin.impress.toolbar.undo")).disabled(!me.d.can_undo()),
        Action::icon(Act::Redo, icons::redo, i18n::t("plugin.impress.toolbar.redo")).disabled(!me.d.can_redo()),
        Action::icon(Act::Save, icons::save, i18n::t("lite.office.save")).disabled(!me.d.dirty()),
        Action::icon(Act::Insert, icons::insert, i18n::t("plugin.impress.toolbar.insert")),
        Action::icon(Act::Present, icons::present, i18n::t("plugin.impress.toolbar.present")),
        Action::icon(Act::Export, icons::export, i18n::t("plugin.impress.menu.exportPdf")),
        open.in_menu(),
        Action::named(Act::SaveAs, "ui/save", i18n::t("lite.office.saveAs")).in_menu(),
        Action::named(Act::Delete, "ui/trash", i18n::t("plugin.impress.toolbar.deleteDeck")).disabled(me.d.path.is_none()).in_menu(),
        new,
    ];
    if lite_core::print::available() {
        let at = v.iter().position(|a| a.id == Act::Export).map_or(v.len(), |i| i + 1);
        v.insert(at, Action::icon(Act::Print, icons::printer, i18n::t("lite.office.print")));
    }
    v
}

/// What the formatting row shows.
#[derive(Clone, PartialEq, Default)]
pub struct Look {
    layout: String,
    theme: String,
    transition: String,
    pub size: String,
    fill: Option<Color>,
    ink: Option<Color>,
    stroke: Option<Color>,
    bold: bool,
    italic: bool,
    underline: bool,
    /// 0 left, 1 center, 2 right.
    align: u8,
    /// 1 a mark, 2 a number before the paragraph.
    list: u8,
}

pub fn layout_label(l: &str) -> &'static str {
    i18n::tn("plugin.impress.layout", if l == "two-column" { "twoColumn" } else { l })
}

/// The name of a layout of another program's deck. An .odp has none of its own: a page
/// style of the file, and which places it fills.
pub fn look_label(l: &Layout, many: bool) -> String {
    let Some((master, key)) = l.name.split_once('\u{1f}') else { return l.name.clone() };
    let name = match key {
        "two" => layout_label("two-column"),
        "only" => t("lite.office.titleOnly"),
        "centered" => t("lite.office.centeredText"),
        k => layout_label(k),
    };
    if many { format!("{master}: {name}") } else { name.to_string() }
}

/// The table cell being typed in, or that was last.
pub fn cell(me: &Impress) -> edit::At {
    match (&me.edit, me.object) {
        (Some((Place::Cell(i, r, c), _)), Some(o)) if *i == o => Some((*r, *c)),
        _ => None,
    }
}

/// A size as its deck counts it: in points when another program made it.
pub fn points(me: &Impress, size: f64) -> f64 {
    size / me.d.st.design.as_ref().map_or(1.0, |d| d.point)
}

fn number(v: f64) -> String {
    let v = (v * 10.0).round() / 10.0;
    if v.fract() == 0.0 { format!("{v:.0}") } else { format!("{v:.1}") }
}

pub fn look(me: &Impress) -> Look {
    let s = me.slide();
    let p = spec::palette(&me.d.st.theme);
    let e = me.object.and_then(|i| s.elements.get(i));
    let c = |v: Option<&String>| v.and_then(|v| lite_impress_core::model::resolve_color(v, &p, stage::dark(s))).map(|c| stage::hex(&c));
    let looks = me.d.st.design.as_ref().zip(s.more.as_ref());
    let mut l = Look {
        layout: looks.and_then(|(d, m)| Some(look_label(d.looks.get(m.look)?, false))).unwrap_or_else(|| layout_label(&s.base.layout).into()),
        theme: i18n::tn("plugin.impress.theme", &me.d.st.theme).into(),
        transition: i18n::tn("plugin.impress.transition", &s.base.transition).into(),
        size: e.map(|e| number(points(me, e.size))).unwrap_or_default(),
        fill: c(e.map(|e| &e.fill)),
        ink: c(e.map(|e| &e.color)),
        stroke: c(e.map(|e| &e.stroke)),
        bold: e.is_some_and(|e| e.bold),
        italic: e.is_some_and(|e| e.italic),
        align: e.map_or(0, |e| match e.align.as_str() { "center" => 1, "right" => 2, _ => 0 }),
        ..Look::default()
    };
    if let Some(e) = e.filter(|e| e.more.is_some()) {
        let at = me.edit.as_ref().map_or(0, |(_, e)| e.selection().map_or(e.cursor(), |s| s.0 + 1));
        if let Some((k, q)) = edit::look(e, cell(me), at) {
            let k = me.pen.clone().unwrap_or(k);
            (l.bold, l.italic, l.underline, l.align) = (k.bold, k.italic, k.underline, q.align);
            l.size = number(points(me, f64::from(k.size)));
            l.ink = Some(rich::color(k.color));
            l.list = q.bullet.as_ref().map_or(0, |b| if matches!(b.mark, Mark::Count(..)) { 2 } else { 1 });
        }
    }
    l
}

pub fn tools<'a>(me: &Impress, l: &'a Look) -> Vec<Item<'a, Act>> {
    match me.object.and_then(|i| me.slide().elements.get(i)) {
        Some(e) => object_tools(e, l),
        None => slide_tools(me, l),
    }
}

fn slide_tools<'a>(me: &Impress, l: &'a Look) -> Vec<Item<'a, Act>> {
    let s = me.slide();
    if s.more.is_some() {
        // The deck has its own design, and lists that build are in its file.
        return vec![
            Item::tool(Act::AddSlide, icons::plus),
            Item::tool(Act::CopySlide, icons::copy),
            Item::tool(Act::DropSlide, icons::trash).disabled(me.d.st.slides.len() < 2),
            Item::select(Act::Layout, &l.layout, 184.0).group(),
            Item::select(Act::Transition, &l.transition, 104.0).group(),
            Item::tool(Act::ApplyAll, icons::all),
            Item::tool(Act::Notes, icons::notes).active(me.notes_on).group(),
        ];
    }
    vec![
        Item::tool(Act::AddSlide, icons::plus),
        Item::tool(Act::CopySlide, icons::copy),
        Item::tool(Act::DropSlide, icons::trash).disabled(me.d.st.slides.len() < 2),
        Item::select(Act::Layout, &l.layout, 124.0).group(),
        Item::select(Act::Theme, &l.theme, 104.0),
        Item::select(Act::Transition, &l.transition, 104.0).group(),
        Item::tool(Act::Reveal, icons::reveal).active(s.base.reveal == "bullets"),
        Item::tool(Act::ApplyAll, icons::all),
        Item::tool(Act::Notes, icons::notes).active(me.notes_on).group(),
    ]
}

fn object_tools<'a>(e: &Element, l: &'a Look) -> Vec<Item<'a, Act>> {
    let line = DeckSlide::is_line(e);
    let none = Some(Color::TRANSPARENT);
    let foreign = e.more.is_some();
    let fixed = edit::fixed(e);
    let mut v = Vec::new();
    let align = |a: u8| l.align == a;
    let words = !fixed && if foreign { edit::takes_text(e) } else { e.kind == "text" || (e.kind == "shape" && !line) };
    let table = e.kind == "table" && !fixed;
    if words || (foreign && table) {
        v.extend([
            Item::select(Act::Size, &l.size, 56.0),
            Item::tool(Act::Bold, icons::bold).active(l.bold),
        ]);
        if e.kind == "text" || foreign {
            v.push(Item::tool(Act::Italic, icons::italic).active(l.italic));
        }
        if foreign {
            v.push(Item::tool(Act::Underline, icons::underline).active(l.underline));
        }
        v.extend([
            Item::swatch(Act::Ink, icons::ink, l.ink),
            Item::tool(Act::Left, icons::left).active(align(0)).group(),
            Item::tool(Act::Center, icons::center).active(align(1)),
            Item::tool(Act::Right, icons::right).active(align(2)),
        ]);
        if e.kind == "text" || foreign {
            v.push(Item::tool(Act::VAlign, icons::middle));
        }
        if foreign {
            v.extend([
                Item::tool(Act::Bullets, icons::reveal).active(l.list == 1).group(),
                Item::tool(Act::Numbers, icons::numbers).active(l.list == 2),
                Item::tool(Act::Outdent, icons::outdent),
                Item::tool(Act::Indent, icons::indent),
            ]);
        }
    } else if table {
        v.push(Item::select(Act::Size, &l.size, 56.0));
    }
    if table {
        if !foreign {
            v.push(Item::tool(Act::Header, icons::header).active(e.header));
        }
        v.extend([
            Item::tool(Act::RowAdd, icons::row_add).group(),
            Item::tool(Act::RowDel, icons::row_del).disabled(e.rows.len() < 2),
            Item::tool(Act::ColAdd, icons::plus).group(),
            Item::tool(Act::ColDel, icons::minus).disabled(e.rows.first().is_none_or(|r| r.len() < 2)),
        ]);
    }
    if e.kind == "image" && !foreign {
        v.extend([Item::tool(Act::Place, icons::place), Item::tool(Act::Fit, icons::fit).active(e.fit == "cover")]);
    }
    if e.kind == "image" || fixed {
        v.push(Item::tool(Act::Alt, icons::notes));
    }
    if words || (foreign && table) {
        v.push(Item::swatch(Act::Fill, icons::fill, l.fill.or(none)).group());
    }
    if !fixed && (e.kind == "shape" || (foreign && !table)) {
        let s = Item::swatch(Act::Stroke, icons::stroke, l.stroke.or(none));
        v.push(if line { s.group() } else { s });
        v.push(Item::tool(Act::StrokeWidth, icons::insert));
    }
    v.extend([Item::tool(Act::Front, icons::front).group(), Item::tool(Act::Back, icons::back)]);
    if !foreign {
        v.push(Item::tool(Act::Behind, icons::behind).active(e.behind));
    }
    v.extend([Item::tool(Act::Copy, icons::copy), Item::tool(Act::Drop, icons::trash)]);
    v
}

/// What a tool is called.
fn name_of(a: &Act) -> &'static str {
    i18n::t(match a {
        Act::AddSlide => "plugin.impress.ops.addSlide",
        Act::CopySlide | Act::Copy => "plugin.impress.object.duplicate",
        Act::DropSlide => "plugin.impress.ops.deleteSlide",
        Act::Layout => "plugin.impress.inspector.layout",
        Act::Theme => "plugin.impress.toolbar.theme",
        Act::Transition => "plugin.impress.inspector.transition",
        Act::Reveal => "plugin.impress.reveal.bullets",
        Act::ApplyAll => "plugin.impress.inspector.applyAllLabel",
        Act::Notes => "plugin.impress.inspector.speakerNotes",
        Act::Size => "plugin.impress.object.size",
        Act::Bold => "plugin.impress.object.bold",
        Act::Italic => "plugin.impress.object.italic",
        Act::Underline => "lite.impress.underline",
        Act::Bullets => "plugin.impress.inspector.bullets",
        Act::Numbers => "lite.impress.numbers",
        Act::Indent => "lite.impress.indent",
        Act::Outdent => "lite.impress.outdent",
        Act::Left => "plugin.impress.object.alignLeft",
        Act::Center => "plugin.impress.object.alignCenter",
        Act::Right => "plugin.impress.object.alignRight",
        Act::VAlign => "plugin.impress.object.valign",
        Act::Ink => "plugin.impress.object.color",
        Act::Fill => "plugin.impress.object.fill",
        Act::Stroke => "plugin.impress.object.stroke",
        Act::StrokeWidth => "plugin.impress.object.strokeWidth",
        Act::Place => "plugin.impress.object.placement",
        Act::Fit => "plugin.impress.object.fit",
        Act::Alt => "plugin.impress.object.alt",
        Act::RowAdd => "plugin.impress.table.addRow",
        Act::RowDel => "plugin.impress.table.removeRow",
        Act::ColAdd => "plugin.impress.table.addColumn",
        Act::ColDel => "plugin.impress.table.removeColumn",
        Act::Header => "plugin.impress.table.header",
        Act::Front => "plugin.impress.object.forward",
        Act::Back => "plugin.impress.object.backward",
        Act::Behind => "plugin.impress.object.behind",
        Act::Drop => "plugin.impress.object.delete",
        _ => return "",
    })
}

/// All that can be done here, for the board: its widgets show a part of it.
pub fn everything(me: &Impress) -> Vec<(Act, MenuEntry)> {
    let mut v = chrome::arrange(chrome::from_actions(&actions(me)), |a| match a {
        Act::Undo => Spot::new(Title::Edit).keys("Ctrl+Z"),
        Act::Redo => Spot::new(Title::Edit).keys("Ctrl+Y"),
        Act::Insert => Spot::new(Title::Insert),
        Act::Present => Spot::new(Title::View).keys("F5"),
        Act::Save => Spot::new(Title::File).keys("Ctrl+S"),
        _ => Spot::new(Title::File),
    });
    if !me.sh.home {
        let l = look(me);
        v.extend(chrome::from_tools(&slide_tools(me, &l), Title::Own(t("plugin.impress.toolbar.inspector").into()), name_of));
        if let Some(e) = me.object.and_then(|i| me.slide().elements.get(i)) {
            v.extend(chrome::from_tools(&object_tools(e, &l), Title::Format, name_of));
        }
    }
    v
}

pub fn status(me: &Impress) -> (String, String) {
    let n = me.d.st.slides.len();
    let left = if me.d.st.design.is_some() { format!("{} / {n}", me.at + 1) } else { format!("{} / {n} · {}", me.at + 1, i18n::tn("plugin.impress.theme", &me.d.st.theme)) };
    let right = match (me.d.dirty(), me.saved_at) {
        (true, _) => t("plugin.impress.state.unsaved").to_string(),
        (false, Some(at)) => i18n::tf("plugin.impress.state.saved", &[("time", &files::local_time(at, "%H:%M"))]),
        _ => String::new(),
    };
    (left, right)
}

pub fn place(me: &mut Impress) {
    if me.face.is_some() {
        return crate::face::lay_out(me);
    }
    let b = me.sh.lay.body;
    let compact = me.sh.lay.compact;
    let nh = if me.notes_on { theme::line(104.0).min(b.3 * 0.35) } else { 0.0 };
    // Above the slide in a tall window, beside it in a wide one: a short window has no
    // height to give away.
    let above = compact && b.3 > b.2 * 0.7;
    let side = if compact { STRIP_W * 0.6 } else { STRIP_W };
    if above {
        me.lay_strip = (b.0, b.1, b.2, STRIP_H);
        me.lay_stage = (b.0, b.1 + STRIP_H, b.2, (b.3 - STRIP_H - nh).max(0.0));
    } else {
        me.lay_strip = (b.0, b.1, side, b.3);
        me.lay_stage = (b.0 + side, b.1, b.2 - side, (b.3 - nh).max(0.0));
    }
    me.lay_notes = (me.lay_stage.0, me.lay_stage.1 + me.lay_stage.3, me.lay_stage.2, nh);
    let n = me.d.st.slides.len();
    me.strip.thumb = if above { 46.0 } else { side - 40.0 };
    me.strip.set_view(me.lay_strip, above);
    let page = me.d.st.page();
    me.strip.set_pages(vec![(160.0, (160.0 * page.1 / page.0) as f32); n], Vec::new());
    me.strip.active = me.at;
    let s = me.lay_stage;
    let pad = if compact { 8.0 } else { 20.0 };
    let q = me.d.st.room((s.2 - 2.0 * pad).max(64.0), (s.3 - 2.0 * pad).max(36.0));
    me.page = ((s.0 + (s.2 - q.2) / 2.0).floor(), (s.1 + (s.3 - q.3) / 2.0).floor(), q.2, q.3);
    if nh > 0.0 {
        let r = me.lay_notes;
        me.notes.set_rect((r.0 + 12.0, r.1 + 6.0, r.2 - 24.0, r.3 - 14.0), &me.sh.text);
    }
}

/// Screen pixels per page unit.
pub fn zoom(me: &Impress) -> f32 {
    me.page.2 / lite_impress_core::model::PAGE_W as f32
}

pub fn to_screen(me: &Impress, r: R) -> R {
    let z = zoom(me);
    (me.page.0 + r.0 * z, me.page.1 + r.1 * z, r.2 * z, r.3 * z)
}

pub fn to_page(me: &Impress, x: f32, y: f32) -> (f32, f32) {
    let z = zoom(me);
    ((x - me.page.0) / z, (y - me.page.1) / z)
}

/// The box and style of what is being typed in, in page units.
pub fn typing(me: &Impress, p: &Place) -> Option<(R, Style, f32)> {
    let s = me.slide();
    let pal = spec::palette(&me.d.st.theme);
    let dark = stage::dark(s);
    Some(match p {
        Place::Field(name) => {
            let f = stage::fields(s, &me.d.st.theme).into_iter().find(|f| f.name == *name)?;
            (f.r, f.style, if f.shrink { s.base.fit as f32 } else { 1.0 })
        }
        Place::Text(i) => {
            let e = s.elements.get(*i)?;
            (stage::label_box(e), stage::text_style(e, &pal, dark), 1.0)
        }
        Place::Cell(i, r, c) => {
            let e = s.elements.get(*i)?;
            let q = stage::cell(e, *r, *c);
            ((q.0 + stage::PAD, q.1, q.2 - 2.0 * stage::PAD, q.3), stage::cell_style(e, &pal, dark, *r == 0 && e.header), 1.0)
        }
    })
}

/// The layout of what is being typed: its box in page units, its text.
pub enum Typed {
    Plain(R, Style, boxtext::Layout),
    Rich(R, Rich, richbox::Layout),
}

impl Typed {
    pub fn r(&self) -> R {
        match self {
            Typed::Plain(r, ..) | Typed::Rich(r, ..) => *r,
        }
    }

    /// Its box with the lines that reach over it.
    pub fn area(&self) -> R {
        let r = self.r();
        let (top, end) = match self {
            Typed::Plain(_, _, l) => (l.lines.first().map_or(0.0, |l| l.y), l.lines.first().map_or(0.0, |l| l.y) + l.height),
            Typed::Rich(_, _, l) => (l.lines.iter().map(|l| l.y).fold(0.0, f32::min), l.lines.iter().map(|l| l.y + l.h).fold(0.0, f32::max)),
        };
        lite_ui::geom::union(r, (r.0, r.1 + top, r.2, end - top))
    }

    /// The byte under a point of the page.
    pub fn at(&self, e: &Editor, x: f32, y: f32, m: &Text) -> usize {
        match self {
            Typed::Plain(r, st, l) => l.at(e.text(), st, x - r.0, y - r.1, m),
            Typed::Rich(r, t, l) => l.at(t, x - r.0, y - r.1, m),
        }
    }

    pub fn key(&self, e: &mut Editor, k: Key, m: &Text) -> boxtext::Event {
        match self {
            Typed::Plain(_, st, l) => e.key(k, l, st, m),
            Typed::Rich(_, t, l) => rich::press(e, k, t, l, m),
        }
    }
}

pub fn typed(me: &Impress) -> Option<Typed> {
    let (p, e) = me.edit.as_ref()?;
    if let (Some(d), Place::Text(i) | Place::Cell(i, ..)) = (&me.d.st.design, p) {
        let (r, t, l) = rich::typing(me.slide().elements.get(*i)?, cell(me), d.unit, &me.sh.text)?;
        return Some(Typed::Rich(r, t, l));
    }
    let (r, st, k) = typing(me, p)?;
    Some(Typed::Plain(r, st, boxtext::at_scale(e.text(), &st, r.2, r.3, k, &me.sh.text)))
}

/// The box of an object and how it is turned: a table as high as its text makes it.
pub fn frame(me: &Impress, e: &Element) -> (R, f32) {
    let Some(m) = &e.more else { return (stage::rect(e), 0.0) };
    if DeckSlide::is_line(e) {
        return (stage::rect(e), 0.0);
    }
    let r = rich::frame(e).0;
    if m.table.is_some() {
        return ((r.0, r.1, r.2, rich::rows(e, &me.sh.text).iter().sum::<f32>().max(1.0)), 0.0);
    }
    (r, m.angle)
}

fn hint(field: &str) -> &'static str {
    match field {
        "title" => i18n::t("plugin.impress.slide.addTitle"),
        "subtitle" => i18n::t("plugin.impress.slide.addSubtitle"),
        "attribution" => i18n::t("plugin.impress.slide.attribution"),
        _ => i18n::t("plugin.impress.slide.addText"),
    }
}

pub fn paint(me: &mut Impress, cv: &mut Canvas) {
    if me.face.is_some() {
        return crate::face::paint(me, cv);
    }
    let th = theme::current();
    lite_ui::glass::fill_window(cv, th.color("palette.panel"));
    if me.sh.home {
        let acts = actions(me);
        me.sh.paint(cv, &acts, &[], ("", ""));
        return me.sh.paint_over(cv, &acts, &[]);
    }
    paint_stage(me, cv);
    paint_strip(me, cv);
    paint_notes(me, cv);
    let (acts, look) = (actions(me), look(me));
    let tools = tools(me, &look);
    let st = std::mem::take(&mut me.status);
    me.sh.paint(cv, &acts, &tools, (&st.0, &st.1));
    me.status = st;
    me.sh.paint_over(cv, &acts, &tools);
}

pub fn paint_stage(me: &mut Impress, cv: &mut Canvas) {
    let a = me.lay_stage;
    if !cv.visible(a.0, a.1, a.2, a.3) {
        return;
    }
    let th = theme::current();
    let (fg, accent) = (th.color("palette.text"), th.color("palette.accent"));
    let r = me.page;
    // Its edge alone: a veil under the whole slide would cost more than the slide. On a
    // board the widget is its edge.
    let edge = !me.board;
    for l in [(r.0 - 1.0, r.1 - 1.0, r.2 + 2.0, 1.0), (r.0 - 1.0, r.1 + r.3, r.2 + 2.0, 1.0), (r.0 - 1.0, r.1, 1.0, r.3), (r.0 + r.2, r.1, 1.0, r.3)].into_iter().filter(|_| edge) {
        fill_rect(cv, l.0, l.1, l.2, l.3, fade(fg, 0.25));
    }
    match me.edit {
        // Only the text changes from key to key: the rest is painted once.
        Some(_) => paint_behind(me, cv, r),
        None => {
            me.back = None;
            paint_slide(me, cv, r);
        }
    }
    let z = zoom(me);
    if let Some(typed) = typed(me) {
        let b = typed.r();
        let (x, y) = (r.0 + b.0 * z, r.1 + b.1 * z);
        let place = match &me.edit {
            Some((Place::Text(i), _)) => Some((*i, None)),
            Some((Place::Cell(i, r, c), _)) => Some((*i, Some((*r, *c)))),
            _ => None,
        };
        let marks = place.and_then(|(i, c)| rich::body(me.slide().elements.get(i)?, c)).map(rich::picture_marks).unwrap_or_default();
        if let Some((_, e)) = &me.edit {
            // A frame says where the typing goes.
            let q = (x - 4.0, y - 4.0, b.2 * z + 8.0, b.3 * z + 8.0);
            for l in [(q.0, q.1, q.2, 1.0), (q.0, q.1 + q.3, q.2, 1.0), (q.0, q.1, 1.0, q.3), (q.0 + q.2, q.1, 1.0, q.3)] {
                fill_rect(cv, l.0, l.1, l.2, l.3, fade(accent, 0.7));
            }
            match &typed {
                Typed::Plain(_, st, lay) => {
                    e.paint_marks(cv, &me.sh.text, lay, st, x, y, z, accent);
                    boxtext::paint(cv, &mut me.sh.text, e.text(), lay, st, x, y, z);
                }
                Typed::Rich(_, t, lay) => {
                    richbox::paint_marks(cv, e, t, lay, &me.sh.text, x, y, z, accent);
                    richbox::paint(cv, &mut me.sh.text, t, lay, x, y, z, usize::MAX);
                    rich::dots(&mut me.stage, cv, &me.sh.text, &me.d.pictures, &marks, t, lay, (x, y), z, usize::MAX);
                }
            }
        }
    }
    if let (Some(e), None) = (me.object.and_then(|i| me.slide().elements.get(i)), &me.edit) {
        let (b, angle) = frame(me, e);
        objects::paint_turned(cv, to_screen(me, b), DeckSlide::is_line(e), angle, !edit::fixed(e));
    }
    objects::paint_guides(cv, r, z, &me.guides);
}

/// The slide with everything but what is being typed.
fn paint_slide(me: &mut Impress, cv: &mut Canvas, r: R) {
    let place = me.edit.as_ref().map(|e| e.0.clone());
    let show = Show {
        hints: Some(&hint),
        without: match &place {
            Some(Place::Field(f)) => Some(f),
            _ => None,
        },
        without_text: match place {
            Some(Place::Text(i)) => Some((i, None)),
            Some(Place::Cell(i, r, c)) => Some((i, Some((r, c)))),
            _ => None,
        },
        ..Show::default()
    };
    // Objects may hang over the slide's edge: what is outside is cut.
    let slide = &me.d.st.slides[me.at];
    let (stage, text, deck, at) = (&mut me.stage, &mut me.sh.text, &me.d, me.at);
    let over = slide.elements.iter().any(|e| { let b = stage::rect(e); b.0 < 0.0 || b.1 < 0.0 || b.0 + b.2 > 640.0 || b.1 + b.3 > deck.st.page().1 as f32 || e.more.is_some() });
    if over {
        lite_ui::canvas::clipped(cv, r, |cv| stage.paint(cv, text, &deck.st, at, &deck.pictures, r, &show));
    } else {
        stage.paint(cv, text, &deck.st, at, &deck.pictures, r, &show);
    }
}

/// The same from a picture of it, made again when anything but the typed text changes.
fn paint_behind(me: &mut Impress, cv: &mut Canvas, r: R) {
    let s = cv.scale();
    let (w, h) = ((r.2 * s).round().max(1.0) as u32, (r.3 * s).round().max(1.0) as u32);
    let mut slide = me.slide().clone();
    let mut own = String::new();
    match me.edit.as_ref().map(|e| &e.0) {
        Some(Place::Field(f)) => crate::doc::set_field(&mut slide, f, ""),
        Some(p @ (Place::Text(i) | Place::Cell(i, ..))) if *i < slide.elements.len() => {
            let at = if let Place::Cell(_, r, c) = p { Some((*r, *c)) } else { None };
            let mut e = slide.elements.remove(*i);
            if e.kind == "table" && e.more.is_some() {
                // The rows below move when the text makes this one higher.
                own = format!("{:?}", rich::rows(&e, &me.sh.text));
            }
            match at.and_then(|(r, c)| e.rows.get_mut(r)?.get_mut(c)) {
                Some(t) => t.clear(),
                None => e.text.clear(),
            }
            edit::blank(&mut e, at);
            own.push_str(&format!("{p:?}{e:?}"));
        }
        _ => {}
    }
    let mut h1 = std::collections::hash_map::DefaultHasher::new();
    (stamp(&slide, &me.d.st.theme, w), h, me.edit.as_ref().map(|e| format!("{:?}", e.0)), own).hash(&mut h1);
    let key = h1.finish();
    if me.back.as_ref().is_none_or(|b| b.0 != key) {
        me.back = None;
        let Some(mut pm) = Pixmap::new(w, h) else { return paint_slide(me, cv, r) };
        pm.fill(Color::WHITE);
        let mut c = Canvas::scaled(pm.as_mut(), 0, 0, r.2.ceil() as u32, r.3.ceil() as u32, s);
        paint_slide(me, &mut c, (0.0, 0.0, r.2, r.3));
        me.back = Some((key, pm));
    }
    if let Some((_, pm)) = &me.back {
        pages::blit_scaled(cv, pm.as_ref(), r, r);
    }
}

pub fn stamp(s: &DeckSlide, theme: &str, w: u32) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(s).unwrap_or_default().hash(&mut h);
    // The rich parts are new ones when they change.
    s.more.as_ref().map(Arc::as_ptr).hash(&mut h);
    s.elements.iter().for_each(|e| e.more.as_ref().map(Arc::as_ptr).hash(&mut h));
    (theme, w).hash(&mut h);
    h.finish()
}

pub fn paint_strip(me: &mut Impress, cv: &mut Canvas) {
    let r = me.lay_strip;
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    let p = th.color("palette.panel");
    if !me.board {
        fill_rect(cv, r.0, r.1, r.2, r.3, Color::from_rgba(p.red(), p.green(), p.blue(), 1.0).unwrap_or(p));
        lite_ui::parts::side_ground(cv, r);
    }
    let vis = me.strip.visible();
    let s = cv.scale();
    // The thumbnails in view, drawn when their slide changed.
    for i in vis.clone() {
        let Some(q) = me.strip.picture(i) else { continue };
        let (w, h) = ((q.2 * s).round().max(1.0) as u32, (q.3 * s).round().max(1.0) as u32);
        let k = stamp(&me.d.st.slides[i], &me.d.st.theme, w);
        if me.thumbs.get(&i).is_some_and(|t| t.0 == k || (i == me.at && me.thumb_due.is_some())) {
            continue;
        }
        let Some(mut pm) = Pixmap::new(w, h) else { continue };
        let mut c = Canvas::new(pm.as_mut(), 0, 0, w, h);
        me.stage.missed = false;
        me.stage.paint(&mut c, &mut me.sh.text, &me.d.st, i, &me.d.pictures, (0.0, 0.0, w as f32, h as f32), &Show::default());
        // Again when its pictures are there.
        me.thumbs.insert(i, (if me.stage.missed { !k } else { k }, pm));
    }
    if me.thumbs.len() > vis.len() + 24 {
        me.thumbs.retain(|i, _| vis.contains(i));
    }
    let (thumbs, slides) = (&me.thumbs, &me.d.st.slides);
    let veil = fade(p, 0.65);
    me.strip.paint(cv, &mut me.sh.text, |_| 0.0, |cv, i, q| {
        if let Some((_, pm)) = thumbs.get(&i) {
            pages::blit_scaled(cv, pm.as_ref(), q, r);
        }
        if slides.get(i).and_then(|s| s.more.as_ref()).is_some_and(|m| m.hidden) {
            // Not shown when presenting.
            fill_rect(cv, q.0, q.1, q.2, q.3, veil);
            icons::hidden(cv, q.0 + q.2 / 2.0, q.1 + q.3 / 2.0, 16.0, th.color("palette.text"));
        }
    });
}

fn paint_notes(me: &mut Impress, cv: &mut Canvas) {
    let r = me.lay_notes;
    if r.3 <= 0.0 || !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let p = theme::current().color("palette.panel");
    fill_rrect(cv, r.0, r.1, r.2, r.3, 0.0, Color::from_rgba(p.red(), p.green(), p.blue(), 1.0).unwrap_or(p));
    me.notes.paint(cv, &mut me.sh.text, t("plugin.impress.inspector.speakerNotes"));
}
