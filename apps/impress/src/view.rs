//! Layout and painting: the thumbnails, the stage with the slide, what is typed and
//! the chosen object's handles, the speaker notes. The shell (`lite_office::shell`)
//! draws the rest.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use lite_compat::odp_spec as spec;
use lite_impress_core::model::{DeckSlide, Element};
use lite_office::files;
use lite_ui::boxtext::{self, Style};
use lite_ui::canvas::{fill_rect, fill_rrect, Canvas};
use lite_ui::color::fade;
use lite_ui::compact::Action;
use lite_ui::formatbar::Item;
use lite_ui::tiny_skia::{Color, Pixmap};
use lite_ui::{i18n, objects, pages, theme, R};

use crate::stage::{self, Show};
use crate::{icons, t, Act, Impress, Place};

const STRIP_W: f32 = 156.0;
const STRIP_H: f32 = 74.0;
const NOTES_H: f32 = 104.0;

pub fn actions(me: &Impress) -> Vec<Action<'static, Act>> {
    let mut v = vec![
        Action::icon(Act::Undo, icons::undo, i18n::t("plugin.impress.toolbar.undo")).disabled(!me.d.can_undo()).keep(),
        Action::icon(Act::Redo, icons::redo, i18n::t("plugin.impress.toolbar.redo")).disabled(!me.d.can_redo()),
        Action::icon(Act::Save, icons::save, i18n::t("lite.office.save")).disabled(!me.d.dirty()),
        Action::icon(Act::Insert, icons::insert, i18n::t("plugin.impress.toolbar.insert")).keep(),
        Action::icon(Act::Present, icons::present, i18n::t("plugin.impress.toolbar.present")).keep(),
        Action::icon(Act::Export, icons::export, i18n::t("plugin.impress.menu.exportPdf")),
        Action::icon(Act::New, icons::file, i18n::t("plugin.impress.toolbar.newDeck")),
    ];
    if lite_core::print::available() {
        let at = v.iter().position(|a| a.id == Act::Export).map_or(v.len(), |i| i + 1);
        v.insert(at, Action::icon(Act::Print, icons::printer, i18n::t("lite.office.print")));
    }
    v
}

/// The names the formatting row shows.
pub struct Look {
    layout: String,
    theme: String,
    transition: String,
    size: String,
    fill: Option<Color>,
    ink: Option<Color>,
    stroke: Option<Color>,
}

pub fn layout_label(l: &str) -> &'static str {
    i18n::tn("plugin.impress.layout", if l == "two-column" { "twoColumn" } else { l })
}

pub fn look(me: &Impress) -> Look {
    let s = me.slide();
    let p = spec::palette(&me.d.st.theme);
    let e = me.object.and_then(|i| s.elements.get(i));
    let c = |v: Option<&String>| v.and_then(|v| lite_impress_core::model::resolve_color(v, &p, stage::dark(s))).map(|c| stage::hex(&c));
    Look {
        layout: layout_label(&s.base.layout).into(),
        theme: i18n::tn("plugin.impress.theme", &me.d.st.theme).into(),
        transition: i18n::tn("plugin.impress.transition", &s.base.transition).into(),
        size: e.map(|e| format!("{:.0}", e.size)).unwrap_or_default(),
        fill: c(e.map(|e| &e.fill)),
        ink: c(e.map(|e| &e.color)),
        stroke: c(e.map(|e| &e.stroke)),
    }
}

pub fn tools<'a>(me: &Impress, l: &'a Look) -> Vec<Item<'a, Act>> {
    let s = me.slide();
    if let Some(e) = me.object.and_then(|i| s.elements.get(i)) {
        return object_tools(e, l);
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
    let mut v = Vec::new();
    let align = |a: &str| e.align == a;
    if e.kind == "text" || (e.kind == "shape" && !line) {
        v.extend([
            Item::select(Act::Size, &l.size, 56.0),
            Item::tool(Act::Bold, icons::bold).active(e.bold),
        ]);
        if e.kind == "text" {
            v.push(Item::tool(Act::Italic, icons::italic).active(e.italic));
        }
        v.extend([
            Item::swatch(Act::Ink, icons::ink, l.ink),
            Item::tool(Act::Left, icons::left).active(align("left")).group(),
            Item::tool(Act::Center, icons::center).active(align("center")),
            Item::tool(Act::Right, icons::right).active(align("right")),
        ]);
        if e.kind == "text" {
            v.push(Item::tool(Act::VAlign, icons::middle));
        }
    }
    if e.kind == "table" {
        v.extend([
            Item::select(Act::Size, &l.size, 56.0),
            Item::tool(Act::Header, icons::header).active(e.header),
            Item::tool(Act::RowAdd, icons::row_add).group(),
            Item::tool(Act::RowDel, icons::row_del).disabled(e.rows.len() < 2),
            Item::tool(Act::ColAdd, icons::plus).group(),
            Item::tool(Act::ColDel, icons::minus).disabled(e.rows.first().is_none_or(|r| r.len() < 2)),
        ]);
    }
    if e.kind == "image" {
        v.extend([Item::tool(Act::Place, icons::place), Item::tool(Act::Fit, icons::fit).active(e.fit == "cover"), Item::tool(Act::Alt, icons::notes)]);
    }
    if e.kind == "text" || (e.kind == "shape" && !line) {
        v.push(Item::swatch(Act::Fill, icons::fill, l.fill.or(none)).group());
    }
    if e.kind == "shape" {
        let s = Item::swatch(Act::Stroke, icons::stroke, l.stroke.or(none));
        v.push(if line { s.group() } else { s });
        v.push(Item::tool(Act::StrokeWidth, icons::insert));
    }
    v.extend([
        Item::tool(Act::Front, icons::front).group(),
        Item::tool(Act::Back, icons::back),
        Item::tool(Act::Behind, icons::behind).active(e.behind),
        Item::tool(Act::Copy, icons::copy),
        Item::tool(Act::Drop, icons::trash),
    ]);
    v
}

pub fn status(me: &Impress) -> (String, String) {
    let n = me.d.st.slides.len();
    let left = format!("{} / {n} · {}", me.at + 1, i18n::tn("plugin.impress.theme", &me.d.st.theme));
    let right = match (me.d.dirty(), me.saved_at) {
        (true, _) => t("plugin.impress.state.unsaved").to_string(),
        (false, Some(at)) => i18n::tf("plugin.impress.state.saved", &[("time", &files::local_time(at, "%H:%M"))]),
        _ => String::new(),
    };
    (left, right)
}

pub fn place(me: &mut Impress) {
    let b = me.sh.lay.body;
    let compact = me.sh.lay.compact;
    let nh = if me.notes_on { NOTES_H.min(b.3 * 0.35) } else { 0.0 };
    if compact {
        me.lay_strip = (b.0, b.1, b.2, STRIP_H);
        me.lay_stage = (b.0, b.1 + STRIP_H, b.2, (b.3 - STRIP_H - nh).max(0.0));
    } else {
        me.lay_strip = (b.0, b.1, STRIP_W, b.3);
        me.lay_stage = (b.0 + STRIP_W, b.1, b.2 - STRIP_W, (b.3 - nh).max(0.0));
    }
    me.lay_notes = (me.lay_stage.0, me.lay_stage.1 + me.lay_stage.3, me.lay_stage.2, nh);
    let n = me.d.st.slides.len();
    me.strip.thumb = if compact { 46.0 } else { 116.0 };
    me.strip.set_view(me.lay_strip, compact);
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

/// The layout of what is being typed.
pub fn typed(me: &Impress) -> Option<(R, Style, boxtext::Layout)> {
    let (p, e) = me.edit.as_ref()?;
    let (r, st, k) = typing(me, p)?;
    Some((r, st, boxtext::at_scale(e.text(), &st, r.2, r.3, k, &me.sh.text)))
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
    let th = theme::current();
    lite_ui::glass::fill_window(cv, th.color("palette.panel"));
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

fn paint_stage(me: &mut Impress, cv: &mut Canvas) {
    let a = me.lay_stage;
    if !cv.visible(a.0, a.1, a.2, a.3) {
        return;
    }
    let th = theme::current();
    let (fg, accent) = (th.color("palette.text"), th.color("palette.accent"));
    let r = me.page;
    fill_rect(cv, r.0 - 1.0, r.1 - 1.0, r.2 + 2.0, r.3 + 2.0, fade(fg, 0.25));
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
    let z = zoom(me);
    if let Some((b, st, lay)) = typed(me) {
        let (x, y) = (r.0 + b.0 * z, r.1 + b.1 * z);
        if let Some((_, e)) = &me.edit {
            // A frame says where the typing goes.
            let q = (x - 4.0, y - 4.0, b.2 * z + 8.0, b.3 * z + 8.0);
            for l in [(q.0, q.1, q.2, 1.0), (q.0, q.1 + q.3, q.2, 1.0), (q.0, q.1, 1.0, q.3), (q.0 + q.2, q.1, 1.0, q.3)] {
                fill_rect(cv, l.0, l.1, l.2, l.3, fade(accent, 0.7));
            }
            e.paint_marks(cv, &me.sh.text, &lay, &st, x, y, z, accent);
            boxtext::paint(cv, &mut me.sh.text, e.text(), &lay, &st, x, y, z);
        }
    }
    if let (Some(e), None) = (me.object.and_then(|i| me.slide().elements.get(i)), &me.edit) {
        objects::paint(cv, to_screen(me, stage::rect(e)), DeckSlide::is_line(e));
    }
    objects::paint_guides(cv, r, z, &me.guides);
}

fn stamp(s: &DeckSlide, theme: &str, w: u32) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(s).unwrap_or_default().hash(&mut h);
    // The rich parts are new ones when they change.
    s.more.as_ref().map(Arc::as_ptr).hash(&mut h);
    s.elements.iter().for_each(|e| e.more.as_ref().map(Arc::as_ptr).hash(&mut h));
    (theme, w).hash(&mut h);
    h.finish()
}

fn paint_strip(me: &mut Impress, cv: &mut Canvas) {
    let r = me.lay_strip;
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    let p = th.color("palette.panel");
    fill_rect(cv, r.0, r.1, r.2, r.3, Color::from_rgba(p.red(), p.green(), p.blue(), 1.0).unwrap_or(p));
    let vis = me.strip.visible();
    let s = cv.scale();
    // The thumbnails in view, drawn when their slide changed.
    for i in vis.clone() {
        let Some(q) = me.strip.picture(i) else { continue };
        let (w, h) = ((q.2 * s).round().max(1.0) as u32, (q.3 * s).round().max(1.0) as u32);
        let k = stamp(&me.d.st.slides[i], &me.d.st.theme, w);
        if me.thumbs.get(&i).is_some_and(|t| t.0 == k) {
            continue;
        }
        let Some(mut pm) = Pixmap::new(w, h) else { continue };
        let mut c = Canvas::new(pm.as_mut(), 0, 0, w, h);
        me.stage.paint(&mut c, &mut me.sh.text, &me.d.st, i, &me.d.pictures, (0.0, 0.0, w as f32, h as f32), &Show::default());
        me.thumbs.insert(i, (k, pm));
    }
    if me.thumbs.len() > vis.len() + 24 {
        me.thumbs.retain(|i, _| vis.contains(i));
    }
    let thumbs = &me.thumbs;
    me.strip.paint(cv, &mut me.sh.text, |_| 0.0, |cv, i, q| {
        if let Some((_, pm)) = thumbs.get(&i) {
            pages::blit_scaled(cv, pm.as_ref(), q, r);
        }
    });
    let line = th.color("control.separator");
    if me.sh.lay.compact {
        fill_rect(cv, r.0, r.1 + r.3 - 1.0, r.2, 1.0, line);
    } else {
        fill_rect(cv, r.0 + r.2 - 1.0, r.1, 1.0, r.3, line);
    }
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
