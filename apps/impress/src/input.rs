//! Pointer and keys on the stage, typing on the slide, objects, slides, the menus,
//! and the `debug ...` messages headless tests send.

use std::path::Path;

use lite_compat::odp_spec as spec;
use lite_impress_core::foreign::{self as rich, Chars, Mark, Para, Rgba};
use lite_impress_core::model::{self, DeckSlide, Element, PAGE_H, PAGE_W};
use lite_impress_core::package::Picture;
use lite_office::files;
use lite_ui::app::{Cx, Pointer, BTN_LEFT, BTN_RIGHT};
use lite_ui::boxtext::{Editor, Event as Typed};
use lite_ui::button::ButtonKind;
use lite_ui::dnd::Dropped;
use lite_ui::filechooser::{Filter, Options};
use lite_ui::keys::code;
use lite_ui::menu::{Entry, Item};
use lite_ui::objects;
use lite_ui::textarea::TaEvent;
use lite_ui::{i18n, inside, Key};

use crate::doc::{self, element, Format};
use crate::foreign::edit;
use crate::{present, stage, t, tag, view, Act, Answer, Drag, Event as Ev, Impress, Next, Place, APP, STORE};

const SIZES: [&str; 12] = ["10", "12", "14", "16", "18", "20", "24", "28", "32", "40", "54", "72"];
const WIDTHS: [&str; 6] = ["1", "2", "3", "4", "6", "10"];
pub const TRANSITIONS: [&str; 5] = ["none", "fade", "slide", "push", "zoom"];
const PLACES: [&str; 4] = ["full", "left", "right", "center"];

fn item(id: u32, label: impl Into<String>, icon: &'static str) -> Entry {
    Entry::Item(Item::new(id, label, icon))
}

pub fn event(me: &mut Impress, cx: &mut Cx<Impress>, e: Ev) -> bool {
    match e {
        Ev::Pass => return false,
        Ev::Form(tag::PASSWORD, f) => me.unlock(cx, lite_office::crypt::Secret::new(f.value(0).to_string())),
        Ev::Done | Ev::Status(_) | Ev::Form(..) => {}
        Ev::Do(a) => act(me, cx, a),
        Ev::Home => go(me, cx, true),
        Ev::Document => go(me, cx, false),
        Ev::Open(p) if me.d.path.as_ref() == Some(&p) => go(me, cx, false),
        Ev::Open(p) => me.leave(cx, Next::Open(p)),
        Ev::Title => documents(me, cx),
        Ev::Menu(what, id) => menu(me, cx, what, id),
        Ev::Answer(what, n) => answer(me, cx, what, n),
        Ev::Text(what, s) => text(me, cx, what, s.trim()),
        Ev::Color(what, c) => color(me, cx, what, c.map(|c| format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]))),
        Ev::Files(what, p) => {
            for p in p {
                chosen(me, cx, what, &p);
            }
        }
        Ev::Cancel(tag::SAVE_AS) => me.next = None,
        Ev::Cancel(tag::PASSWORD) => me.locked = None,
        Ev::Cancel(_) => {}
    }
    true
}

/// Changes the chosen object as one step.
fn object(me: &mut Impress, cx: &mut Cx<Impress>, what: Option<&str>, f: impl FnOnce(&mut Element)) {
    let Some(i) = me.object else { return };
    me.change(cx, what, |s| {
        if let Some(e) = s.elements.get_mut(i) {
            f(e);
            if let Some(c) = model::canonical_element(e.clone()) {
                *e = c;
            }
        }
    });
}

/// Whether the chosen object is another program's, with looks of its own.
fn is_rich(me: &Impress) -> bool {
    me.object.and_then(|i| me.slide().elements.get(i)).is_some_and(|e| e.more.is_some())
}

/// What is selected of the text being typed, of a rich object: its bytes.
fn part(me: &Impress) -> Option<(usize, usize)> {
    me.edit.as_ref().and_then(|(_, e)| e.selection())
}

/// Changes the looks of what is selected; of the next letters while typing with nothing
/// selected; else of the whole object.
fn restyle(me: &mut Impress, cx: &mut Cx<Impress>, f: &dyn Fn(&mut Chars)) {
    let (cell, part) = (view::cell(me), part(me));
    if let (Some((_, e)), None) = (&me.edit, part) {
        let at = e.cursor();
        let now = me.object.and_then(|i| me.slide().elements.get(i)).and_then(|e| edit::look(e, cell, at)).map(|k| k.0);
        if let Some(mut k) = me.pen.take().or(now) {
            f(&mut k);
            me.pen = Some(k);
        }
        return me.sync(cx);
    }
    object(me, cx, None, |e| edit::restyle(e, cell, part, f));
}

/// The same for the paragraphs the cursor or the selection is in.
fn paras(me: &mut Impress, cx: &mut Cx<Impress>, f: &dyn Fn(&mut Para)) {
    let cell = view::cell(me);
    let part = me.edit.as_ref().map(|(_, e)| e.selection().unwrap_or((e.cursor(), e.cursor())));
    object(me, cx, None, |e| edit::paras(e, cell, part, f));
}

/// The looks the toolbar shows: those a button turns around.
fn looks(me: &Impress) -> Option<(Chars, Option<Mark>)> {
    let at = me.edit.as_ref().map_or(0, |(_, e)| e.selection().map_or(e.cursor(), |s| s.0 + 1));
    let (k, p) = edit::look(me.slide().elements.get(me.object?)?, view::cell(me), at)?;
    Some((me.pen.clone().unwrap_or(k), p.bullet.as_ref().map(|b| b.mark.clone())))
}

/// The buttons that change text and paragraphs of a rich object.
fn rich_act(me: &mut Impress, cx: &mut Cx<Impress>, a: Act) -> bool {
    let Some((now, mark)) = looks(me) else { return false };
    let point = me.d.st.design.as_ref().map_or(1.0, |d| d.point as f32);
    match a {
        Act::Bold => restyle(me, cx, &|c| c.bold = !now.bold),
        Act::Italic => restyle(me, cx, &|c| c.italic = !now.italic),
        Act::Underline => restyle(me, cx, &|c| c.underline = !now.underline),
        Act::Left => paras(me, cx, &|p| p.align = 0),
        Act::Center => paras(me, cx, &|p| p.align = 1),
        Act::Right => paras(me, cx, &|p| p.align = 2),
        Act::Bullets | Act::Numbers => {
            let to = match (a, &mark) {
                (Act::Bullets, Some(Mark::Text(_) | Mark::Picture(_))) | (Act::Numbers, Some(Mark::Count(..))) => None,
                (Act::Bullets, _) => Some(Mark::Text("\u{2022}".into())),
                _ => Some(Mark::Count("arabicPeriod".into(), 1)),
            };
            paras(me, cx, &|p| edit::listed(p, to.clone(), point));
        }
        Act::Indent => paras(me, cx, &|p| edit::indent(p, true, point)),
        Act::Outdent => paras(me, cx, &|p| edit::indent(p, false, point)),
        _ => return false,
    }
    true
}

pub fn act(me: &mut Impress, cx: &mut Cx<Impress>, a: Act) {
    let rich = is_rich(me);
    let look = matches!(a, Act::Bold | Act::Italic | Act::Underline | Act::Left | Act::Center | Act::Right | Act::Bullets | Act::Numbers | Act::Indent | Act::Outdent);
    if rich && look && rich_act(me, cx, a) {
        return;
    }
    let cell = view::cell(me);
    // Looks of what is being typed keep the typing going.
    if !look && !(rich && matches!(a, Act::Size | Act::Ink | Act::VAlign)) {
        commit(me, cx);
    }
    let at = crate::face::anchor(me).unwrap_or_else(|| me.sh.anchor(a));
    let e = me.object.and_then(|i| me.slide().elements.get(i)).cloned();
    match a {
        Act::Undo | Act::Redo => step(me, cx, a == Act::Undo),
        Act::Save => me.save(cx),
        Act::Open => menu(me, cx, tag::DOCUMENTS, 2),
        Act::SaveAs => menu(me, cx, tag::DOCUMENTS, 4),
        Act::Delete => menu(me, cx, tag::DOCUMENTS, 5),
        Act::Present => {
            let i = me.at;
            present::start(me, cx, i);
        }
        Act::New => me.leave(cx, Next::New),
        Act::Print => {
            if lite_core::print::available() {
                commit(me, cx);
                let (snap, title) = (me.d.snap(), me.title());
                me.busy(cx);
                me.jobs.spawn(move || Answer::Printed(lite_office::shell::print(&title, snap.encode(Format::Pdf))));
            }
        }
        Act::Export => me.sh.menu(cx, vec![item(0, t("plugin.impress.menu.exportPdf"), "ui/file"), item(1, t("plugin.impress.menu.exportPptx"), "ui/present"), item(2, "OpenDocument (.odp)", "ui/present")], at, tag::EXPORT),
        Act::Insert => {
            let rows = vec![
                item(0, t("plugin.impress.insert.picture"), "ui/image"),
                item(1, t("plugin.impress.insert.table"), "ui/grid"),
                item(2, t("plugin.impress.insert.text"), "ui/type"),
                Entry::Separator,
                item(3, t("plugin.impress.object.rect"), "ui/marquee-rect"),
                item(4, t("plugin.impress.object.ellipse"), "ui/marquee-ellipse"),
                item(5, t("plugin.impress.object.line"), "ui/minus"),
                item(6, t("plugin.impress.object.arrow"), "ui/forward"),
            ];
            me.sh.menu(cx, rows, at, tag::INSERT);
        }
        Act::AddSlide => add_slide(me, cx, false),
        Act::CopySlide => add_slide(me, cx, true),
        Act::DropSlide => drop_slide(me, cx),
        Act::Layout if me.d.st.design.is_some() => {
            let (Some(d), now) = (me.d.st.design.clone(), me.slide().more.as_ref().map(|m| m.look)) else { return };
            let many = d.looks.iter().any(|l| l.part != d.looks[0].part && l.name.contains('\u{1f}'));
            let rows = d.looks.iter().enumerate().map(|(i, l)| Entry::Item(Item::new(i as u32, view::look_label(l, many), "ui/present").checked(Some(i) == now))).collect();
            me.sh.menu(cx, rows, at, tag::LAYOUT);
        }
        Act::Layout => {
            let now = me.slide().base.layout.clone();
            let rows = spec::LAYOUTS.iter().enumerate().map(|(i, l)| Entry::Item(Item::new(i as u32, view::layout_label(l), "ui/present").checked(*l == now))).collect();
            me.sh.menu(cx, rows, at, tag::LAYOUT);
        }
        Act::Theme => {
            let rows = spec::THEMES.iter().enumerate().map(|(i, l)| Entry::Item(Item::new(i as u32, i18n::tn("plugin.impress.theme", l), "ui/palette").checked(*l == me.d.st.theme))).collect();
            me.sh.menu(cx, rows, at, tag::THEME);
        }
        Act::Transition => {
            let now = me.slide().base.transition.clone();
            let rows = TRANSITIONS.iter().enumerate().map(|(i, l)| Entry::Item(Item::new(i as u32, i18n::tn("plugin.impress.transition", l), "ui/forward").checked(*l == now))).collect();
            me.sh.menu(cx, rows, at, tag::TRANSITION);
        }
        Act::Reveal => me.change(cx, None, |s| s.base.reveal = if s.base.reveal == "bullets" { "all" } else { "bullets" }.into()),
        Act::ApplyAll => {
            let (tr, rv, at) = (me.slide().base.transition.clone(), me.slide().base.reveal.clone(), me.at);
            me.d.change(at, None, |st| st.slides.iter_mut().for_each(|s| (s.base.transition, s.base.reveal) = (tr.clone(), rv.clone())));
            me.changed(cx);
            me.sh.say(cx, t("plugin.impress.inspector.applyAllLabel"), false);
        }
        Act::Notes if me.face.is_some() => crate::face::grow(me, cx, "notes"),
        Act::Notes => {
            me.notes_on = !me.notes_on;
            me.notes_focus = me.notes_on;
            me.notes.focused = me.notes_on;
            me.relayout(cx);
        }
        Act::Size => {
            let now = view::look(me).size;
            let mut rows: Vec<Entry> = SIZES.iter().enumerate().map(|(i, s)| Entry::Item(Item::new(i as u32, *s, "ui/type").checked(*s == now))).collect();
            rows.push(item(100, t("lite.office.other"), "ui/more"));
            me.sh.menu(cx, rows, at, tag::SIZE);
        }
        Act::Bold => object(me, cx, None, |e| e.bold = !e.bold),
        Act::Italic => object(me, cx, None, |e| e.italic = !e.italic),
        Act::Left => object(me, cx, None, |e| e.align = "left".into()),
        Act::Center => object(me, cx, None, |e| e.align = "center".into()),
        Act::Right => object(me, cx, None, |e| e.align = "right".into()),
        // Only a rich object has them.
        Act::Underline | Act::Bullets | Act::Numbers | Act::Indent | Act::Outdent => {}
        Act::VAlign => {
            let now = e.map(|e| e.valign).unwrap_or_default();
            let rows = ["top", "middle", "bottom"].iter().enumerate().map(|(i, l)| Entry::Item(Item::new(i as u32, i18n::tn("plugin.impress.valign", l), "ui/swap-vertical").checked(*l == now))).collect();
            me.sh.menu(cx, rows, at, tag::VALIGN);
        }
        Act::Ink | Act::Fill | Act::Stroke if rich => {
            // The palette at once: the deck's names for its colors are its own.
            let k = looks(me).map(|k| k.0.color);
            let of = |s: String| rich::rgba(&s);
            let (tag, now) = match a {
                Act::Ink => (tag::INK, k),
                Act::Fill => (tag::FILL, e.and_then(|e| of(e.fill))),
                _ => (tag::STROKE, e.and_then(|e| of(e.stroke))),
            };
            let auto = if a == Act::Ink { t("plugin.impress.color.auto") } else { t("plugin.impress.color.none") };
            me.sh.colors(cx, at, auto, t("lite.office.colorCode"), now.map(|c| [c[0], c[1], c[2]]), tag + 1000);
        }
        Act::Ink | Act::Fill | Act::Stroke => {
            let (tag, auto) = match a {
                Act::Ink => (tag::INK, t("plugin.impress.color.auto")),
                Act::Fill => (tag::FILL, t("plugin.impress.color.none")),
                _ => (tag::STROKE, t("plugin.impress.color.none")),
            };
            // The theme's own colors first: they follow it when it changes.
            let dark = stage::dark(me.slide());
            let names = ["accent", "ink", "body", "light", "dark"];
            let mut rows = vec![item(0, auto, "ui/close")];
            rows.extend(stage::tokens(&me.d.st.theme, dark).iter().enumerate().map(|(i, _)| item(1 + i as u32, i18n::tn("plugin.impress.color", names[i]), "ui/droplet")));
            rows.push(Entry::Separator);
            rows.push(item(100, t("lite.office.customColor"), "ui/palette"));
            me.sh.menu(cx, rows, at, tag);
        }
        Act::StrokeWidth => {
            let rows = WIDTHS.iter().enumerate().map(|(i, w)| Entry::Item(Item::new(i as u32, *w, "ui/stroke").checked(e.as_ref().is_some_and(|e| format!("{:.0}", if rich { view::points(me, e.stroke_width) } else { e.stroke_width }) == *w)))).collect();
            me.sh.menu(cx, rows, at, tag::WIDTH);
        }
        Act::Place => {
            let rows = PLACES.iter().enumerate().map(|(i, p)| item(i as u32, i18n::tn("plugin.impress.placement", p), "ui/image")).collect();
            me.sh.menu(cx, rows, at, tag::PLACE);
        }
        Act::Fit => object(me, cx, None, |e| e.fit = if e.fit == "cover" { "contain" } else { "cover" }.into()),
        Act::Alt => {
            let now = e.map(|e| e.alt).unwrap_or_default();
            me.sh.prompt(cx, t("plugin.impress.object.altPlaceholder"), &now, t("lite.office.ok"), t("lite.office.cancel"), tag::ALT);
        }
        Act::RowAdd | Act::RowDel | Act::ColAdd | Act::ColDel if rich => {
            let Some(e) = e else { return };
            let column = matches!(a, Act::ColAdd | Act::ColDel);
            let n = if column { e.rows.first().map_or(0, Vec::len) } else { e.rows.len() };
            let add = matches!(a, Act::RowAdd | Act::ColAdd);
            // By the cell that was typed in, else at the end.
            let at = cell.map_or(n.saturating_sub(1), |c| if column { c.1 } else { c.0 });
            if n < 2 && !add {
                return;
            }
            object(me, cx, None, |e| {
                rich::table_edit(e, column, if add { at + 1 } else { at }, add);
                if let Some(t) = e.more.as_ref().and_then(|m| m.table.as_ref()).filter(|_| !column) {
                    e.h = t.rows.iter().map(|r| f64::from(r.0)).sum();
                }
            });
        }
        Act::RowAdd => object(me, cx, None, |e| {
            if e.rows.len() < model::MAX_TABLE_ROWS {
                let (n, h) = (e.rows.first().map_or(1, Vec::len), e.h / e.rows.len().max(1) as f64);
                e.rows.push(vec![String::new(); n]);
                e.h = (e.h + h).min(PAGE_H - e.y.max(0.0)).max(e.h);
            }
        }),
        Act::RowDel => object(me, cx, None, |e| {
            if e.rows.len() > 1 {
                e.h -= e.h / e.rows.len() as f64;
                e.rows.pop();
            }
        }),
        Act::ColAdd => object(me, cx, None, |e| {
            if e.rows.first().is_some_and(|r| r.len() < model::MAX_TABLE_COLS) {
                e.rows.iter_mut().for_each(|r| r.push(String::new()));
            }
        }),
        Act::ColDel => object(me, cx, None, |e| {
            if e.rows.first().is_some_and(|r| r.len() > 1) {
                e.rows.iter_mut().for_each(|r| drop(r.pop()));
            }
        }),
        Act::Header => object(me, cx, None, |e| e.header = !e.header),
        Act::Behind => object(me, cx, None, |e| e.behind = !e.behind),
        Act::Front | Act::Back if rich => {
            let Some(i) = me.object else { return };
            let mut to = i;
            me.change(cx, None, |s| to = rich::order(&mut s.elements, i, a == Act::Front));
            me.object = Some(to);
        }
        Act::Front | Act::Back => {
            let Some(i) = me.object else { return };
            let to = if a == Act::Front { (i + 1).min(me.slide().elements.len() - 1) } else { i.saturating_sub(1) };
            me.change(cx, None, |s| s.elements.swap(i, to));
            me.object = Some(to);
        }
        Act::Copy => {
            if let Some(e) = e {
                put(me, cx, e, 12.0);
            }
        }
        Act::Drop => drop_object(me, cx),
    }
}

pub fn step(me: &mut Impress, cx: &mut Cx<Impress>, back: bool) {
    if let Some(i) = me.d.step(back, me.at) {
        me.object = None;
        me.at = i;
        me.turn(cx, i);
        let n = me.slide().base.notes.clone();
        me.notes.set_text(&n, &me.sh.text);
        me.relayout(cx);
    }
}

fn add_slide(me: &mut Impress, cx: &mut Cx<Impress>, copy: bool) {
    let at = me.at;
    if me.d.st.slides.len() >= model::MAX_SLIDES {
        return;
    }
    me.d.change(at, None, |st| {
        let mut s = if copy { st.slides[at].clone() } else if let Some(d) = &st.design {
            // After a title comes the content; else another like this one.
            let now = st.slides[at].more.as_ref().map_or(0, |m| m.look);
            st.new_slide(if now == edit::look_for(d, "title") { edit::look_for(d, "content") } else { now })
        } else { model::canonical_slide(DeckSlide::blank()) };
        if copy {
            s.elements.iter_mut().for_each(|e| e.id = model::new_element_id());
        } else {
            // Like the slide before it moves.
            (s.base.transition, s.base.reveal) = (st.slides[at].base.transition.clone(), st.slides[at].base.reveal.clone());
        }
        st.slides.insert(at + 1, s);
    });
    me.changed(cx);
    me.turn(cx, at + 1);
}

pub fn drop_slide(me: &mut Impress, cx: &mut Cx<Impress>) {
    let at = me.at;
    if me.d.st.slides.len() > 1 {
        me.d.change(at, None, |st| drop(st.slides.remove(at)));
        me.at = at.min(me.d.st.slides.len() - 1);
        me.object = None;
        me.relayout(cx);
        let n = me.slide().base.notes.clone();
        me.notes.set_text(&n, &me.sh.text);
        me.changed(cx);
    }
}

/// Puts an object on the slide, `off` units from where it was, and chooses it.
fn put(me: &mut Impress, cx: &mut Cx<Impress>, mut e: Element, off: f64) {
    if me.slide().elements.len() >= model::MAX_ELEMENTS {
        return me.sh.say(cx, t("plugin.impress.toast.tooManyObjects"), true);
    }
    e.id = model::new_element_id();
    (e.x, e.y) = (e.x + off, e.y + off);
    if let Some(d) = &me.d.st.design {
        if e.more.is_none() {
            // The middle of this page, and the size of this deck's text.
            e.y += (d.height - PAGE_H) / 2.0;
            e.size *= if e.kind == "text" { 18.0 / 20.0 * d.point } else { d.point };
            e = rich::adopt(e, d);
        }
    }
    me.change(cx, None, |s| s.elements.push(e));
    me.object = Some(me.slide().elements.len() - 1);
    me.changed(cx);
}

fn drop_object(me: &mut Impress, cx: &mut Cx<Impress>) {
    if let Some(i) = me.object.take() {
        me.change(cx, None, |s| {
            let e = s.elements.remove(i);
            // A side picture gives its half back to the text.
            if e.kind == "image" && !s.elements.iter().any(|e| e.kind == "image") {
                s.image_side = "none".into();
            }
        });
    }
}

pub fn add_picture(me: &mut Impress, cx: &mut Cx<Impress>, p: Picture, name: &str, at: Option<(f32, f32)>) {
    let (w, h) = (f64::from(p.width.max(1)), f64::from(p.height.max(1)));
    let k = (300.0 / w).min(220.0 / h);
    if me.slide().elements.len() >= model::MAX_ELEMENTS {
        return me.sh.say(cx, t("plugin.impress.toast.tooManyObjects"), true);
    }
    let src = me.d.add_picture(p);
    let e = Element { src, alt: name.into(), w: w * k, h: h * k, x: (PAGE_W - w * k) / 2.0, y: (PAGE_H - h * k) / 2.0, ..element("image", "") };
    put(me, cx, e, 0.0);
    if let Some((x, y)) = at {
        me.d.seal();
        object(me, cx, None, |e| (e.x, e.y) = (f64::from(x) - e.w / 2.0, f64::from(y) - e.h / 2.0));
    }
}

// ---------- Menus ----------

/// The menu of the open document, under its tab.
pub fn documents(me: &mut Impress, cx: &mut Cx<Impress>) {
    commit(me, cx);
    if me.face.is_some() {
        return crate::face::documents(me, cx);
    }
    let file = me.d.path.is_some();
    let rows = vec![
        Entry::Item(Item::new(3, t("lite.office.save"), "ui/save").disabled(!me.d.dirty())),
        Entry::Item(Item::new(4, t("lite.office.saveAs"), "ui/save")),
        Entry::Item(Item::new(6, format!("{}…", t("plugin.impress.layout.title")), "ui/pencil").disabled(file)),
        Entry::Separator,
        Entry::Item(Item::new(5, t("plugin.impress.toolbar.deleteDeck"), "ui/trash").disabled(!file)),
    ];
    let at = me.sh.lay.title;
    me.sh.menu(cx, rows, at, tag::DOCUMENTS);
}

/// Shows the start page, or the open document.
pub fn go(me: &mut Impress, cx: &mut Cx<Impress>, home: bool) {
    commit(me, cx);
    me.sh.go(cx, home);
    crate::face::plain(me, cx);
    me.relayout(cx);
}

pub fn slide_menu(me: &mut Impress, cx: &mut Cx<Impress>, at: (f32, f32)) {
    let (i, n) = (me.at, me.d.st.slides.len());
    let mut rows = vec![
        item(0, t("plugin.impress.ops.addSlide"), "ui/plus"),
        item(1, t("plugin.impress.object.duplicate"), "ui/copy"),
        Entry::Item(Item::new(2, t("plugin.impress.ops.moveUp"), "ui/chevron-up").disabled(i == 0)),
        Entry::Item(Item::new(3, t("plugin.impress.ops.moveDown"), "ui/chevron-down").disabled(i + 1 >= n)),
        Entry::Separator,
        Entry::Item(Item::new(4, t("plugin.impress.ops.deleteSlide"), "ui/trash").disabled(n < 2)),
    ];
    if let Some(m) = &me.slide().more {
        rows.insert(4, Entry::Item(Item::new(5, t("lite.office.hideSlide"), "ui/eye").checked(m.hidden)));
    }
    me.sh.menu_at(cx, rows, at, tag::SLIDE);
}

fn object_menu(me: &mut Impress, cx: &mut Cx<Impress>, at: (f32, f32)) {
    let one = me.object.is_some();
    let behind = me.object.and_then(|i| me.slide().elements.get(i)).is_some_and(|e| e.behind);
    let mut rows = Vec::new();
    if one {
        rows.extend([item(1, t("lite.office.cut"), "ui/scissors"), item(2, t("lite.office.copy"), "ui/copy")]);
    }
    rows.push(Entry::Item(Item::new(3, t("lite.office.paste"), "ui/clipboard").disabled(me.copied.is_none())));
    if one {
        rows.extend([
            Entry::Separator,
            item(4, t("plugin.impress.object.forward"), "ui/chevron-up"),
            item(5, t("plugin.impress.object.backward"), "ui/chevron-down"),
            item(7, t("plugin.impress.object.duplicate"), "ui/copy"),
            item(8, t("plugin.impress.object.delete"), "ui/trash"),
        ]);
    }
    if one && !is_rich(me) {
        let at = rows.len() - 2;
        rows.insert(at, Entry::Item(Item::new(6, t("plugin.impress.object.behind"), "ui/layers").checked(behind)));
    }
    me.sh.menu_at(cx, rows, at, tag::CONTEXT);
}

pub fn menu(me: &mut Impress, cx: &mut Cx<Impress>, what: u32, id: u32) {
    let i = id as usize;
    match what {
        tag::DOCUMENTS => match id {
            1 => me.leave(cx, Next::New),
            2 => {
                let mut o = Options::open(false).filter(crate::filter());
                if let Some(d) = me.d.path.as_deref().and_then(Path::parent) {
                    o = o.start(d.to_path_buf());
                }
                me.sh.files(cx, o, tag::OPEN);
            }
            3 => me.save(cx),
            4 => me.save_as(cx),
            5 => {
                let q = i18n::tf("plugin.impress.dialog.deleteDeck", &[("title", &me.title())]);
                me.sh.ask(cx, &q, "", &[(t("plugin.impress.toolbar.deleteDeck"), ButtonKind::Danger), (t("lite.office.cancel"), ButtonKind::Ghost)], tag::DELETE);
            }
            6 => {
                let title = me.title();
                me.sh.prompt(cx, t("plugin.impress.layout.title"), &title, t("lite.office.ok"), t("lite.office.cancel"), tag::TITLE);
            }
            // The rest is in the menu of a board only.
            7 => go(me, cx, true),
            8 => act(me, cx, Act::Print),
            20..=22 => menu(me, cx, tag::EXPORT, id - 20),
            n if n >= 100 => {
                if let Some(r) = STORE.recent().get(n as usize - 100) {
                    event(me, cx, Ev::Open(r.path.clone()));
                }
            }
            _ => {}
        },
        tag::EXPORT => {
            let f = [Format::Pdf, Format::Pptx, Format::Odp][i % 3];
            let o = me.save_options(f).filter(Filter::new(f.ext(), &[f.ext()]));
            me.sh.files(cx, o, tag::EXPORT_TO);
        }
        tag::INSERT => match id {
            0 => me.sh.files(cx, Options::open(true).title(t("plugin.impress.insert.picture")).filter(Filter::images()), tag::PICTURE),
            n => {
                let (k, s) = [("table", ""), ("text", ""), ("shape", "rect"), ("shape", "ellipse"), ("shape", "line"), ("shape", "arrow")][n as usize - 1];
                put(me, cx, element(k, s), 0.0);
                if k == "text" {
                    let o = me.object.unwrap_or(0);
                    edit(me, cx, Place::Text(o), None);
                }
            }
        },
        tag::LAYOUT if me.d.st.design.is_some() => {
            if let Some(d) = me.d.st.design.clone() {
                me.change(cx, None, |s| rich::relook(s, &d, i));
                me.object = None;
                me.changed(cx);
            }
        }
        tag::LAYOUT => {
            let to = spec::LAYOUTS[i % spec::LAYOUTS.len()];
            me.change(cx, None, |s| doc::set_layout(s, to));
        }
        tag::THEME => {
            let (to, at) = (spec::THEMES[i % spec::THEMES.len()], me.at);
            me.d.change(at, None, |st| st.theme = to.into());
            me.changed(cx);
        }
        tag::TRANSITION => me.change(cx, None, |s| s.base.transition = TRANSITIONS[i % 5].into()),
        tag::SIZE if id == 100 => {
            let now = view::look(me).size;
            me.sh.prompt(cx, t("plugin.impress.object.size"), &now, t("lite.office.ok"), t("lite.office.cancel"), tag::SIZE_OTHER);
        }
        tag::SIZE => size(me, cx, SIZES[i % SIZES.len()].parse().unwrap_or(20.0)),
        tag::WIDTH => {
            let k = if is_rich(me) { me.d.st.design.as_ref().map_or(1.0, |d| d.point) } else { 1.0 };
            object(me, cx, None, |e| e.stroke_width = k * WIDTHS[i % WIDTHS.len()].parse().unwrap_or(2.0));
        }
        tag::VALIGN if is_rich(me) => {
            let cell = view::cell(me);
            object(me, cx, None, |e| edit::stand(e, cell, (i % 3) as u8));
        }
        tag::VALIGN => object(me, cx, None, |e| e.valign = ["top", "middle", "bottom"][i % 3].into()),
        tag::INK | tag::FILL | tag::STROKE => match id {
            0 => color(me, cx, what, None),
            100 => {
                let a = [Act::Ink, Act::Fill, Act::Stroke][(what - tag::INK) as usize % 3];
                let at = crate::face::anchor(me).unwrap_or_else(|| me.sh.anchor(a));
                me.sh.colors(cx, at, t("plugin.impress.color.none"), t("lite.office.colorCode"), None, what + 1000);
            }
            n => {
                if let Some((tok, _)) = stage::tokens(&me.d.st.theme, false).get(n as usize - 1) {
                    color(me, cx, what, Some(tok.to_string()));
                }
            }
        },
        // The palette's last row: a color by its code.
        n if n >= 1000 => me.sh.prompt(cx, t("lite.office.colorCode"), "#", t("lite.office.ok"), t("lite.office.cancel"), n - 1000 - tag::INK + tag::INK_CODE),
        tag::PLACE => {
            let Some((x, y, w, h, behind, fit, side)) = model::placement_box(PLACES[i % 4]) else { return };
            let Some(o) = me.object else { return };
            me.change(cx, None, |s| {
                s.image_side = side.into();
                if let Some(e) = s.elements.get_mut(o) {
                    (e.x, e.y, e.w, e.h, e.behind, e.fit) = (x, y, w, h, behind, fit.into());
                }
            });
        }
        tag::SLIDE => match id {
            0 => add_slide(me, cx, false),
            1 => add_slide(me, cx, true),
            2 => move_slide(me, cx, me.at, me.at.saturating_sub(1)),
            3 => move_slide(me, cx, me.at, me.at + 1),
            5 => me.change(cx, None, |s| {
                if let Some(m) = &mut s.more {
                    let m = std::sync::Arc::make_mut(m);
                    m.hidden = !m.hidden;
                }
            }),
            _ => drop_slide(me, cx),
        },
        tag::CONTEXT => match id {
            1 => {
                copy(me);
                drop_object(me, cx);
            }
            2 => copy(me),
            3 => paste_object(me, cx),
            4 => act(me, cx, Act::Front),
            5 => act(me, cx, Act::Back),
            6 => act(me, cx, Act::Behind),
            7 => act(me, cx, Act::Copy),
            _ => drop_object(me, cx),
        },
        _ => {}
    }
}

fn move_slide(me: &mut Impress, cx: &mut Cx<Impress>, from: usize, to: usize) {
    let to = to.min(me.d.st.slides.len().saturating_sub(1));
    if from != to && from < me.d.st.slides.len() {
        me.d.change(from, None, |st| {
            let s = st.slides.remove(from);
            st.slides.insert(to, s);
        });
        me.at = to;
        me.thumbs.clear();
        me.changed(cx);
        me.turn(cx, to);
    }
}

/// The text is this large: points in another program's deck.
fn size(me: &mut Impress, cx: &mut Cx<Impress>, n: f64) {
    let n = n.clamp(1.0, 400.0);
    let Some(d) = me.d.st.design.clone().filter(|_| is_rich(me)) else { return object(me, cx, None, |e| e.size = n) };
    let to = (n * d.point) as f32;
    if part(me).is_some() || me.edit.is_some() {
        return restyle(me, cx, &|c| c.size = to);
    }
    // All of it: what is larger or smaller stays so.
    if let Some(k) = looks(me).map(|k| to / k.0.size.max(0.1)) {
        restyle(me, cx, &|c| c.size = (c.size * k).max(1.0));
    }
}

fn color(me: &mut Impress, cx: &mut Cx<Impress>, what: u32, c: Option<String>) {
    let what = if what >= 1000 { what - 1000 } else { what };
    if let Some(d) = me.d.st.design.clone().filter(|_| is_rich(me)) {
        let c: Option<Rgba> = c.and_then(|c| rich::color_in(&d, &c));
        let under = edit::ground(&me.d.st, me.slide());
        return match what {
            tag::INK => {
                // Without one of its own it goes with its ground.
                let on = me.object.and_then(|i| rich::rgba(&me.slide().elements.get(i)?.fill)).unwrap_or(under);
                restyle(me, cx, &|k| match c {
                    Some(c) => (k.color, k.auto) = (c, None),
                    None => {
                        k.auto = Some(k.color);
                        k.stand_on(on, &d);
                    }
                });
            }
            tag::FILL => object(me, cx, None, |e| edit::fill(e, c, under, &d)),
            _ => object(me, cx, None, |e| e.stroke = c.map_or_else(|| "none".into(), rich::hex)),
        };
    }
    object(me, cx, None, |e| match what {
        tag::INK => e.color = c.unwrap_or_else(|| "auto".into()),
        tag::FILL => e.fill = c.unwrap_or_else(|| "none".into()),
        _ => e.stroke = c.unwrap_or_else(|| "none".into()),
    });
}

fn text(me: &mut Impress, cx: &mut Cx<Impress>, what: u32, s: &str) {
    match what {
        tag::SIZE_OTHER => {
            if let Ok(n) = s.replace(',', ".").parse::<f64>() {
                size(me, cx, n);
            }
        }
        tag::INK_CODE | tag::FILL_CODE | tag::STROKE_CODE => {
            let c = model::clean_color(s, "");
            if !c.is_empty() {
                color(me, cx, what - tag::INK_CODE + tag::INK, Some(c));
            }
        }
        tag::ALT => object(me, cx, None, |e| e.alt = s.into()),
        tag::TITLE if !s.is_empty() => {
            me.d.title = s.into();
            me.sync(cx);
        }
        _ => {}
    }
}

fn answer(me: &mut Impress, cx: &mut Cx<Impress>, what: u32, n: usize) {
    match (what, n) {
        (tag::CHANGED, 0) => me.save(cx),
        (tag::CHANGED, 1) => {
            if let Some(n) = me.next.take() {
                me.go(cx, n);
            }
        }
        (tag::LOST | tag::DISK, 0) => {
            me.pending = None;
            me.save_as(cx);
        }
        (tag::LOST, 1) => {
            me.d.accepted = true;
            if let Some((p, f)) = me.pending.take() {
                me.write(cx, p, f);
            }
        }
        (tag::DISK, 1) => {
            me.d.mtime = None;
            me.save(cx);
        }
        (tag::CHANGED | tag::LOST | tag::DISK, _) => (me.next, me.pending) = (None, None),
        (tag::RECOVER, n) if !me.recover.is_empty() => {
            let r = me.recover.remove(0);
            if n == 0 {
                me.load(cx, r.file.clone(), Some(r));
            } else {
                STORE.drop_recovered(&r);
                if let Some(r) = me.recover.first().cloned() {
                    me.sh.ask_recover(cx, &r.title, tag::RECOVER);
                }
            }
        }
        (tag::DELETE, 0) => {
            if let Some(p) = me.d.path.clone() {
                match files::trash(&p) {
                    Ok(_) => {
                        STORE.forget(&p);
                        crate::notify_widgets();
                        me.new_document(cx);
                        go(me, cx, true);
                    }
                    Err(e) => me.sh.say(cx, format!("{}: {e}", t("plugin.impress.toast.deleteFailed")), true),
                }
            }
        }
        _ => {}
    }
}

fn chosen(me: &mut Impress, cx: &mut Cx<Impress>, what: u32, p: &Path) {
    match what {
        tag::OPEN => me.leave(cx, Next::Open(p.to_path_buf())),
        tag::SAVE_AS => {
            let f = Format::of(&files::ext_of(p)).filter(|f| *f != Format::Pdf).unwrap_or(Format::Odp);
            me.write(cx, p.to_path_buf(), f);
        }
        tag::EXPORT_TO => {
            commit(me, cx);
            let (snap, f, p) = (me.d.snap(), Format::of(&files::ext_of(p)).unwrap_or(Format::Pdf), p.to_path_buf());
            me.busy(cx);
            me.jobs.spawn(move || {
                let result = snap.encode(f).and_then(|b| lite_core::paths::write_atomic(&p, &b).map_err(|e| e.to_string()));
                Answer::Exported { path: p, result }
            });
        }
        tag::PICTURE => {
            let p = p.to_path_buf();
            me.busy(cx);
            me.jobs.spawn(move || Answer::Picture { result: std::fs::read(&p).map_err(|e| e.to_string()).and_then(doc::picture), name: files::title_of(&p), at: None });
        }
        _ => {}
    }
}

// ---------- Typing on the slide ----------

fn text_at(me: &Impress, p: &Place) -> String {
    let s = me.slide();
    match p {
        Place::Field(f) => doc::field(s, f),
        Place::Text(i) => s.elements.get(*i).map(|e| e.text.clone()).unwrap_or_default(),
        Place::Cell(i, r, c) => s.elements.get(*i).and_then(|e| e.rows.get(*r)?.get(*c).cloned()).unwrap_or_default(),
    }
}

/// Starts typing in `p`, the cursor at a page point or at the end.
fn edit(me: &mut Impress, cx: &mut Cx<Impress>, p: Place, at: Option<(f32, f32)>) {
    commit(me, cx);
    let mut e = Editor::new(&text_at(me, &p));
    e.single = matches!(p, Place::Field("title" | "attribution"));
    (me.pen, me.typing, me.typed_in) = (None, 0, None);
    me.object = match p {
        Place::Field(_) => None,
        Place::Text(i) | Place::Cell(i, ..) => Some(i),
    };
    me.edit = Some((p, e));
    if let (true, Some((_, e))) = (is_rich(me), &mut me.edit) {
        e.soft = Some(rich::BREAK);
    }
    me.notes_focus = false;
    me.notes.focused = false;
    me.d.seal();
    if let (Some((x, y)), Some(l)) = (at, view::typed(me)) {
        if let Some((_, e)) = &mut me.edit {
            let i = l.at(e, x, y, &me.sh.text);
            e.place(i, false);
        }
    }
    cx.mark_area(me.sh.id, me.lay_stage);
    me.sync(cx);
}

/// Takes what is typed into the slide as it is typed: one step until it is left. `new`:
/// the bytes that were put in, for the looks chosen before.
fn typed(me: &mut Impress, cx: &mut Cx<Impress>, new: Option<(usize, usize)>) {
    let Some((p, e)) = &me.edit else { return };
    let (p, s) = (p.clone(), e.text().to_string());
    let what = format!("{p:?}");
    let bars = |me: &Impress| (me.d.dirty(), me.d.can_undo(), me.d.can_redo(), view::look(me));
    // What else moves with the text: the box that grows, the size all of a slide's text shares.
    let around = |me: &Impress| (me.slide().base.fit, me.object.and_then(|i| me.slide().elements.get(i)).map(|e| (e.x, e.y, view::frame(me, e).0)));
    let old = (bars(me), around(me));
    let pen = me.pen.take().filter(|_| new.is_some());
    let cell = view::cell(me);
    me.quietly(Some(&what), |slide| match &p {
        Place::Field(f) => doc::set_field(slide, f, &s),
        Place::Text(i) => {
            if let Some(e) = slide.elements.get_mut(*i) {
                // A label's look is only kept once it has a text.
                if e.kind == "shape" && e.text.is_empty() && e.more.is_none() {
                    (e.size, e.align) = (if e.size > 0.0 { e.size } else { 18.0 }, if e.align.is_empty() { "center".into() } else { e.align.clone() });
                    if e.color.is_empty() {
                        e.color = "light".into();
                    }
                }
                e.text = s;
                rich::settle(e);
            }
        }
        Place::Cell(i, r, c) => {
            let Some(e) = slide.elements.get_mut(*i) else { return };
            if let Some(x) = e.rows.get_mut(*r).and_then(|r| r.get_mut(*c)) {
                *x = s;
            }
            rich::settle(e);
        }
    });
    if let (Some(k), Some(part)) = (pen, new) {
        let i = me.object;
        me.quietly(Some(&what), |slide| {
            if let Some(e) = i.and_then(|i| slide.elements.get_mut(i)) {
                edit::restyle(e, cell, Some(part), &|c| *c = k.clone());
            }
        });
    }
    if bars(me) != old.0 {
        me.sync(cx);
    }
    let same = around(me) == old.1;
    me.typed(cx, same);
}

/// Stops typing.
pub fn commit(me: &mut Impress, cx: &mut Cx<Impress>) {
    if me.edit.take().is_some() {
        me.d.seal();
        me.pen = None;
        me.thumb_due = None;
        cx.mark_area(me.sh.id, me.lay_stage);
        cx.mark_area(me.sh.id, me.lay_strip);
    }
}

// ---------- Clipboard ----------

fn copy(me: &mut Impress) {
    let Some(e) = me.object.and_then(|i| me.slide().elements.get(i)).cloned() else { return };
    let words = if e.kind == "table" { e.rows.iter().map(|r| r.join("\t")).collect::<Vec<_>>().join("\n") } else if e.text.is_empty() { e.alt.clone() } else { e.text.clone() };
    if let Some(c) = &mut me.sh.clip {
        c.set(if words.is_empty() { " ".into() } else { words });
    }
    me.copied = Some(e);
}

fn paste_object(me: &mut Impress, cx: &mut Cx<Impress>) {
    if let Some(e) = me.copied.clone() {
        let off = if me.slide().elements.iter().any(|x| (x.x, x.y) == (e.x, e.y)) { 12.0 } else { 0.0 };
        put(me, cx, e, off);
    }
}

fn request(me: &mut Impress, cx: &mut Cx<Impress>) {
    if let Some(s) = me.sh.clip.as_mut().and_then(|c| c.request()) {
        pasted(me, cx, s);
    }
}

pub fn pasted(me: &mut Impress, cx: &mut Cx<Impress>, s: String) {
    if me.notes_focus {
        if me.notes.insert(&s, &me.sh.text) {
            take_notes(me, cx);
        }
    } else if let Some((_, e)) = &mut me.edit {
        let from = e.selection().map_or(e.cursor(), |s| s.0);
        e.insert(&s);
        let to = e.cursor();
        me.d.seal();
        typed(me, cx, Some((from, to)));
        me.d.seal();
    } else if me.copied.is_some() {
        paste_object(me, cx);
    } else if !s.trim().is_empty() {
        put(me, cx, Element { text: s, ..element("text", "") }, 0.0);
    }
}

fn take_notes(me: &mut Impress, cx: &mut Cx<Impress>) {
    let n = me.notes.text();
    me.change(cx, Some("notes"), |s| s.base.notes = n);
    cx.mark_area(me.sh.id, me.lay_notes);
}

// ---------- Pointer ----------

/// The object under a page point, the topmost first.
fn object_at(me: &Impress, x: f32, y: f32) -> Option<usize> {
    let reach = 4.0 / view::zoom(me);
    let list = &me.slide().elements;
    let hit = |i: &usize| {
        let (r, angle) = view::frame(me, &list[*i]);
        let (x, y) = objects::turned((x, y), (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0), -angle);
        objects::on(r, DeckSlide::is_line(&list[*i]), x, y, reach)
    };
    let over = (0..list.len()).rev().filter(|i| !list[*i].behind).find(hit);
    // Those behind the text only where there is no text to click.
    over.or_else(|| {
        let text = stage::fields(me.slide(), &me.d.st.theme).iter().any(|f| inside(f.r, x, y));
        (0..list.len()).rev().filter(|i| list[*i].behind && !text).find(hit)
    })
}

pub fn pointer(me: &mut Impress, cx: &mut Cx<Impress>, ev: Pointer) {
    match ev {
        Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
            if me.drag.is_some() {
                drag(me, cx, x, y);
            } else if me.notes.dragging() && me.notes.drag(x, y, &me.sh.text) {
                cx.mark_area(me.sh.id, me.lay_notes);
            }
        }
        Pointer::Leave => {}
        Pointer::Release { x, y, .. } => {
            me.notes.release();
            if me.drag.is_some() && me.sh.moved(x, y) {
                drag(me, cx, x, y);
            }
            release(me, cx);
        }
        Pointer::Scroll { dy } => {
            let (x, y) = me.sh.pointer;
            if inside(me.lay_strip, x, y) {
                if me.strip.scroll_by(dy) {
                    me.strip.mark_scrolled(cx, me.sh.id);
                }
            } else if inside(me.lay_notes, x, y) {
                if me.notes.scroll_by(dy) {
                    cx.mark_area(me.sh.id, me.lay_notes);
                }
            } else if me.edit.is_none() && dy.abs() > 4.0 {
                let i = if dy > 0.0 { me.at + 1 } else { me.at.saturating_sub(1) };
                me.turn(cx, i);
            }
        }
        Pointer::Press { button, x, y } => press(me, cx, button, x, y),
    }
}

fn press(me: &mut Impress, cx: &mut Cx<Impress>, button: u32, x: f32, y: f32) {
    let on_notes = inside(me.lay_notes, x, y);
    if me.notes_focus != on_notes {
        me.notes_focus = on_notes;
        me.notes.focused = on_notes;
        cx.mark_area(me.sh.id, me.lay_notes);
    }
    if on_notes {
        commit(me, cx);
        let (_, shift) = cx.modifiers();
        me.notes.press(x, y, shift, &me.sh.text);
        me.d.seal();
        return cx.mark_area(me.sh.id, me.lay_notes);
    }
    if inside(me.lay_strip, x, y) {
        let Some(i) = me.strip.at(x, y) else { return };
        me.turn(cx, i);
        if button == BTN_RIGHT {
            slide_menu(me, cx, (x, y));
        } else {
            me.strip.begin_drag(i);
            me.drag = Some(Drag::Thumb(i));
        }
        return;
    }
    let (px, py) = view::to_page(me, x, y);
    let reach = 9.0 / view::zoom(me);
    // Inside what is being typed: the cursor.
    if let Some(l) = view::typed(me) {
        let r = l.area();
        if button == BTN_LEFT && inside((r.0 - 4.0, r.1 - 4.0, r.2 + 8.0, r.3 + 8.0), px, py) {
            let (_, shift) = cx.modifiers();
            let clicks = me.sh.clicks;
            if let Some((_, e)) = &mut me.edit {
                e.place(l.at(e, px, py, &me.sh.text), shift);
                match clicks {
                    2 => e.select_word(),
                    3 => e.select_all(),
                    _ => {}
                }
            }
            me.drag = Some(Drag::Select);
            return moved(me, cx);
        }
    }
    // A handle of the chosen object.
    if let (Some(i), None, BTN_LEFT) = (me.object, &me.edit, button) {
        let e = &me.slide().elements[i];
        let (r, angle) = view::frame(me, e);
        let (px, py) = objects::turned((px, py), (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0), -angle);
        if let Some(h) = objects::handle_at(r, DeckSlide::is_line(e), px, py, reach).filter(|_| !edit::fixed(e)) {
            me.drag = Some(Drag::Size(i, h, r));
            me.d.seal();
            return;
        }
    }
    let chosen = me.object;
    commit(me, cx);
    if let Some(i) = object_at(me, px, py) {
        me.choose(cx, Some(i));
        if button == BTN_RIGHT {
            return object_menu(me, cx, (x, y));
        }
        let e = me.slide().elements[i].clone();
        if e.more.is_some() {
            if let Some(p) = rich_place(me, i, &e, (px, py), chosen == Some(i)) {
                edit(me, cx, p, Some((px, py)));
                me.drag = Some(Drag::Select);
                return;
            }
        } else if me.sh.clicks == 2 {
            match e.kind.as_str() {
                "text" => return edit(me, cx, Place::Text(i), Some((px, py))),
                "shape" if !DeckSlide::is_line(&e) => return edit(me, cx, Place::Text(i), None),
                "table" => {
                    let (rows, cols) = (e.rows.len(), e.rows.first().map_or(1, Vec::len));
                    for (r, c) in (0..rows).flat_map(|r| (0..cols).map(move |c| (r, c))) {
                        if inside(stage::cell(&e, r, c), px, py) {
                            return edit(me, cx, Place::Cell(i, r, c), Some((px, py)));
                        }
                    }
                }
                _ => {}
            }
        }
        me.d.seal();
        // Moved by its own box: that of a table has the height of its text.
        me.drag = Some(Drag::Move(i, (px, py), stage::rect(&e), false));
        return;
    }
    me.choose(cx, None);
    if button == BTN_RIGHT {
        return object_menu(me, cx, (x, y));
    }
    // The layout's text: typed in at once.
    if let Some(f) = stage::fields(me.slide(), &me.d.st.theme).into_iter().find(|f| inside(f.r, px, py)) {
        edit(me, cx, Place::Field(f.name), Some((px, py)));
        me.drag = Some(Drag::Select);
    }
}

/// Where a click on a rich object types: the places of the layout at once, as on a slide
/// made here (unless their edge is taken), others and those already chosen by two clicks.
fn rich_place(me: &Impress, i: usize, e: &Element, at: (f32, f32), chosen: bool) -> Option<Place> {
    if edit::fixed(e) {
        return None;
    }
    let twice = me.sh.clicks == 2;
    if e.kind == "table" {
        let all = crate::foreign::paint::cells(e, &me.sh.text);
        return all.into_iter().find(|q| twice && inside(q.2, at.0, at.1)).map(|q| Place::Cell(i, q.0, q.1));
    }
    if !edit::takes_text(e) {
        return None;
    }
    let (r, angle) = view::frame(me, e);
    let (x, y) = objects::turned(at, (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0), -angle);
    let near = 5.0 / view::zoom(me);
    let within = inside((r.0 + near, r.1 + near, r.2 - 2.0 * near, r.3 - 2.0 * near), x, y);
    let holder = e.more.as_ref().is_some_and(|m| m.holder.is_some());
    (twice || (holder && within && !chosen)).then_some(Place::Text(i))
}

/// The cursor is somewhere else.
fn moved(me: &mut Impress, cx: &mut Cx<Impress>) {
    me.pen = None;
    me.typing = 0;
    me.d.seal();
    let l = view::look(me);
    if me.shown.as_ref() != Some(&l) {
        me.shown = Some(l);
        me.sync(cx);
    }
    let same = me.typed_in.is_some();
    me.typed(cx, same);
}

fn drag(me: &mut Impress, cx: &mut Cx<Impress>, x: f32, y: f32) {
    let (px, py) = view::to_page(me, x, y);
    let (ctrl, shift) = cx.modifiers();
    let reach = if ctrl { 0.0 } else { 5.0 / view::zoom(me) };
    match me.drag {
        Some(Drag::Move(i, from, r, moving)) => {
            let (dx, dy) = (px - from.0, py - from.1);
            // A click with a trembling hand moves nothing.
            if !moving && dx.abs() + dy.abs() < 3.0 / view::zoom(me) {
                return;
            }
            me.drag = Some(Drag::Move(i, from, r, true));
            let others: Vec<_> = me.slide().elements.iter().enumerate().filter(|(n, e)| *n != i && !DeckSlide::is_line(e)).map(|(_, e)| stage::rect(e)).collect();
            // A turned one snaps by nothing: its box is not where its edges are.
            let turned = view::frame(me, &me.slide().elements[i]).1 != 0.0;
            let page = me.d.st.page();
            let (to, g) = objects::moved(r, dx, dy, (page.0 as f32, page.1 as f32), &others, if turned { 0.0 } else { reach });
            me.guides = g;
            object(me, cx, Some("move"), |e| (e.x, e.y) = (to.0.into(), to.1.into()));
        }
        Some(Drag::Size(i, h, r)) => {
            let e = &me.slide().elements[i];
            let picture = e.kind == "image";
            let angle = view::frame(me, e).1;
            let page = me.d.st.page();
            let mid = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
            // Sized in its own directions.
            let (px, py) = objects::turned((px, py), mid, -angle);
            let (to, g) = objects::resized(r, h, px, py, picture != shift, 8.0, (page.0 as f32, page.1 as f32), if angle != 0.0 { 0.0 } else { reach });
            let to = if angle != 0.0 { objects::settled(r, to, angle) } else { to };
            let table = e.more.as_ref().is_some_and(|m| m.table.is_some());
            let was = if table { crate::foreign::paint::rows(e, &me.sh.text).iter().sum::<f32>() } else { 0.0 };
            me.guides = g;
            object(me, cx, Some("size"), |e| {
                (e.x, e.y, e.w, e.h) = (to.0.into(), to.1.into(), to.2.into(), to.3.into());
                if table && was > 0.0 {
                    rich::stretch_rows(e, f64::from(to.3 / was));
                }
            });
        }
        Some(Drag::Select) => {
            let Some(l) = view::typed(me) else { return };
            if let Some((_, e)) = &mut me.edit {
                let at = l.at(e, px, py, &me.sh.text);
                if at != e.cursor() {
                    e.place(at, true);
                    moved(me, cx);
                }
            }
        }
        Some(Drag::Thumb(_)) => {
            if me.strip.drag_to(x, y) {
                cx.mark_area(me.sh.id, me.lay_strip);
            }
        }
        None => {}
    }
}

fn release(me: &mut Impress, cx: &mut Cx<Impress>) {
    match me.drag.take() {
        Some(Drag::Move(..) | Drag::Size(..)) => {
            me.d.seal();
            if !std::mem::take(&mut me.guides).is_empty() {
                cx.mark_area(me.sh.id, me.lay_stage);
            }
        }
        Some(Drag::Thumb(_)) => {
            if let Some((from, to)) = me.strip.end_drag() {
                move_slide(me, cx, from, to);
            }
            cx.mark_area(me.sh.id, me.lay_strip);
        }
        _ => {}
    }
}

// ---------- Keys ----------

pub fn key(me: &mut Impress, cx: &mut Cx<Impress>, k: Key) {
    let letter = k.letter.map(|c| c.to_ascii_lowercase());
    if k.ctrl && !k.alt {
        match letter {
            Some('p') => return act(me, cx, Act::Print),
            Some('s') if k.shift => return me.save_as(cx),
            Some('s') => return me.save(cx),
            Some('o') => return menu(me, cx, tag::DOCUMENTS, 2),
            Some('n') => return me.leave(cx, Next::New),
            Some('w') | Some('q') => return me.leave(cx, Next::Close),
            Some('m') => return act(me, cx, Act::AddSlide),
            _ => {}
        }
    }
    if k.code == code::F5 {
        let i = if k.shift { me.at } else { 0 };
        return present::start(me, cx, i);
    }
    if me.notes_focus {
        if k.code == code::ESC {
            me.notes_focus = false;
            me.notes.focused = false;
            return cx.mark_area(me.sh.id, me.lay_notes);
        }
        match me.notes.key(k, &me.sh.text) {
            TaEvent::Changed => take_notes(me, cx),
            TaEvent::Copy(s) => drop(me.sh.clip.as_mut().map(|c| c.set(s))),
            TaEvent::Cut(s) => {
                if let Some(c) = &mut me.sh.clip {
                    c.set(s);
                }
                take_notes(me, cx);
            }
            TaEvent::Paste => request(me, cx),
            _ => {}
        }
        return cx.mark_area(me.sh.id, me.lay_notes);
    }
    if me.edit.is_some() {
        return typing_key(me, cx, k);
    }
    if k.ctrl && !k.alt {
        match letter {
            Some('z') if k.shift => return step(me, cx, false),
            Some('z') => return step(me, cx, true),
            Some('y') => return step(me, cx, false),
            Some('d') => return act(me, cx, if me.object.is_some() { Act::Copy } else { Act::CopySlide }),
            Some('c') => return copy(me),
            Some('x') if me.object.is_some() => {
                copy(me);
                return drop_object(me, cx);
            }
            Some('v') => return request(me, cx),
            Some('b') if me.object.is_some() => return act(me, cx, Act::Bold),
            Some('i') if me.object.is_some() => return act(me, cx, Act::Italic),
            Some('u') if me.object.is_some() => return act(me, cx, Act::Underline),
            _ => {}
        }
    }
    let nudge = |me: &mut Impress, cx: &mut Cx<Impress>, dx: f64, dy: f64| {
        let n = if k.shift { 10.0 } else { 1.0 };
        object(me, cx, Some("nudge"), |e| (e.x, e.y) = (e.x + dx * n, e.y + dy * n));
    };
    let one = me.object.is_some();
    match k.code {
        code::ESC => me.choose(cx, None),
        code::LEFT if one => nudge(me, cx, -1.0, 0.0),
        code::RIGHT if one => nudge(me, cx, 1.0, 0.0),
        code::UP if one => nudge(me, cx, 0.0, -1.0),
        code::DOWN if one => nudge(me, cx, 0.0, 1.0),
        code::LEFT | code::UP | code::PAGE_UP => me.turn(cx, me.at.saturating_sub(1)),
        code::RIGHT | code::DOWN | code::PAGE_DOWN => me.turn(cx, me.at + 1),
        code::HOME => me.turn(cx, 0),
        code::END => me.turn(cx, usize::MAX),
        code::DELETE | code::BACKSPACE if one => drop_object(me, cx),
        code::DELETE => drop_slide(me, cx),
        code::ENTER | code::F2 => {
            let i = me.object.unwrap_or(0);
            match me.object.and_then(|i| me.slide().elements.get(i)).map(|e| (e.kind.clone(), DeckSlide::is_line(e) || (e.more.is_some() && e.kind != "table" && !edit::takes_text(e)))) {
                Some((k, false)) if k == "text" || k == "shape" => edit(me, cx, Place::Text(i), None),
                Some((k, _)) if k == "table" => edit(me, cx, Place::Cell(i, 0, 0), None),
                None if me.d.st.design.is_some() => {
                    if let Some(i) = me.slide().elements.iter().position(edit::takes_text) {
                        edit(me, cx, Place::Text(i), None);
                    }
                }
                None => {
                    if let Some(f) = stage::fields(me.slide(), &me.d.st.theme).first() {
                        edit(me, cx, Place::Field(f.name), None);
                    }
                }
                _ => {}
            }
        }
        code::TAB => {
            let n = me.slide().elements.len();
            if n > 0 {
                let i = me.object.map_or(0, |i| if k.shift { (i + n - 1) % n } else { (i + 1) % n });
                me.choose(cx, Some(i));
            }
        }
        _ => {}
    }
}

fn typing_key(me: &mut Impress, cx: &mut Cx<Impress>, k: Key) {
    let Some((place, _)) = me.edit.clone() else { return };
    let rich = is_rich(me);
    if rich && rich_key(me, cx, k, &place) {
        return;
    }
    // Enter in a title goes on to the next box, Tab to the next box or cell.
    let next = (k.code == code::TAB && !(rich && matches!(place, Place::Text(_)))) || (k.code == code::ENTER && matches!(place, Place::Field("title" | "attribution")));
    if next {
        let to = match &place {
            Place::Field(f) => {
                let list = stage::fields(me.slide(), &me.d.st.theme);
                let i = list.iter().position(|x| x.name == *f).unwrap_or(0);
                let n = list.len();
                Some(Place::Field(list[if k.shift { (i + n - 1) % n } else { (i + 1) % n }].name))
            }
            Place::Cell(i, r, c) => {
                let (rows, cols) = me.slide().elements.get(*i).map_or((1, 1), |e| (e.rows.len(), e.rows.first().map_or(1, Vec::len)));
                let all = (rows * cols).max(1);
                let step = if k.shift { all - 1 } else { 1 };
                let table = me.slide().elements.get(*i).and_then(|e| e.more.as_ref()?.table.as_ref());
                // Not into the places a wider cell lies over.
                let seen = |n: usize| table.and_then(|t| t.cells.get(n / cols)?.get(n % cols)).is_none_or(|c| !c.covered);
                let mut n = (r * cols + c + step) % all;
                for _ in 0..all {
                    if seen(n) {
                        break;
                    }
                    n = (n + step) % all;
                }
                Some(Place::Cell(*i, n / cols, n % cols))
            }
            Place::Text(_) => None,
        };
        if let Some(to) = to {
            return edit(me, cx, to, None);
        }
    }
    if k.code == code::ESC {
        commit(me, cx);
        return me.sync(cx);
    }
    let Some(l) = view::typed(me) else { return };
    let Some((_, e)) = &mut me.edit else { return };
    let from = e.selection().map_or(e.cursor(), |s| s.0);
    match l.key(e, k, &me.sh.text) {
        Typed::Changed => {
            let to = e.cursor();
            typed(me, cx, Some((from, to)).filter(|_| to > from));
        }
        Typed::Moved => moved(me, cx),
        Typed::Copy(s) => drop(me.sh.clip.as_mut().map(|c| c.set(s))),
        Typed::Cut(s) => {
            if let Some(c) = &mut me.sh.clip {
                c.set(s);
            }
            typed(me, cx, None);
        }
        Typed::Paste => request(me, cx),
        Typed::Ignored => {}
    }
}

/// The keys of rich text that are not only letters: looks, lists, steps back.
fn rich_key(me: &mut Impress, cx: &mut Cx<Impress>, k: Key, place: &Place) -> bool {
    let letter = k.letter.map(|c| c.to_ascii_lowercase());
    if k.ctrl && !k.alt {
        let a = match letter {
            Some('b') => Act::Bold,
            Some('i') => Act::Italic,
            Some('u') => Act::Underline,
            Some('z') => {
                retype(me, cx, !k.shift);
                return true;
            }
            Some('y') => {
                retype(me, cx, false);
                return true;
            }
            _ => return false,
        };
        act(me, cx, a);
        return true;
    }
    // Letters in a row are one step, and so are deletions; anything else is its own.
    let kind = match k.code {
        code::BACKSPACE | code::DELETE => 2,
        code::ENTER | code::TAB => 3,
        _ if k.text().is_some_and(|c| c != ' ') => 1,
        _ => 0,
    };
    if kind != me.typing || kind == 3 {
        me.d.seal();
    }
    me.typing = kind;
    let (Some((_, e)), Place::Text(_) | Place::Cell(..)) = (&me.edit, place) else { return false };
    let text = e.text();
    let at = e.cursor();
    let start = e.selection().is_none() && (at == 0 || text.as_bytes()[at - 1] == b'\n');
    let empty = start && (at == text.len() || text.as_bytes()[at] == b'\n');
    let item = looks(me).is_some_and(|l| l.1.is_some());
    match k.code {
        // The mark goes before the paragraph does.
        code::ENTER if empty && item && !k.shift => paras(me, cx, &|p| edit::listed(p, None, 1.0)),
        code::BACKSPACE if start && item => paras(me, cx, &|p| edit::listed(p, None, 1.0)),
        code::TAB if matches!(place, Place::Text(_)) => {
            if k.shift || (start && item) {
                act(me, cx, if k.shift { Act::Outdent } else { Act::Indent });
            } else if let Some((_, e)) = &mut me.edit {
                e.insert("\t");
                typed(me, cx, None);
            }
        }
        _ => return false,
    }
    true
}

/// A step back or forward while typing: the typing goes on where it changed.
fn retype(me: &mut Impress, cx: &mut Cx<Impress>, back: bool) {
    let Some((p, e)) = me.edit.take() else { return };
    let (old, slide, id) = (e.text().to_string(), me.at, me.object.and_then(|i| me.slide().elements.get(i)).map(|e| e.id.clone()));
    step(me, cx, back);
    if me.at != slide {
        return;
    }
    let Some(i) = me.slide().elements.iter().position(|e| Some(&e.id) == id.as_ref()) else { return };
    let p = match p {
        Place::Cell(_, r, c) if me.slide().elements[i].rows.get(r).is_some_and(|r| c < r.len()) => Place::Cell(i, r, c),
        Place::Text(_) => Place::Text(i),
        _ => return,
    };
    edit(me, cx, p, None);
    if let Some((_, e)) = &mut me.edit {
        // After what came or went.
        let new = e.text();
        let same = old.chars().rev().zip(new.chars().rev()).take_while(|(a, b)| a == b).map(|(c, _)| c.len_utf8()).sum::<usize>();
        let at = new.len() - same.min(new.len());
        e.place(at, false);
    }
}

/// Files let go over the window: pictures go on the slide, a deck is opened.
pub fn dropped(me: &mut Impress, cx: &mut Cx<Impress>, at: (f32, f32), what: Dropped) {
    let on = inside(me.page, at.0, at.1).then(|| view::to_page(me, at.0, at.1));
    let home = me.sh.home;
    match what {
        Dropped::Files(files) => {
            let name = |p: &Path| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let pictures: Vec<_> = files.iter().filter(|p| !home && Filter::images().matches(&name(p))).cloned().collect();
            if !pictures.is_empty() {
                commit(me, cx);
                me.busy(cx);
                for (i, p) in pictures.into_iter().enumerate() {
                    let at = on.map(|q| (q.0 + 12.0 * i as f32, q.1 + 12.0 * i as f32));
                    me.jobs.spawn(move || Answer::Picture { result: std::fs::read(&p).map_err(|e| e.to_string()).and_then(doc::picture), name: files::title_of(&p), at });
                }
            } else if let Some(p) = files.into_iter().find(|p| crate::filter().matches(&name(p))) {
                me.leave(cx, Next::Open(p));
            }
        }
        Dropped::Picture(_) if home => {}
        Dropped::Picture(bytes) => {
            commit(me, cx);
            me.busy(cx);
            me.jobs.spawn(move || Answer::Picture { result: doc::picture(bytes), name: String::new(), at: on });
        }
    }
}

// ---------- Headless tests ----------

/// `debug ...` messages drive the window without a pointer.
pub fn debug(me: &mut Impress, cx: &mut Cx<Impress>, d: &str) {
    let (what, rest) = d.split_once(' ').unwrap_or((d, ""));
    match what {
        // debug set title Some text (\n for a new line)
        "set" => {
            let (f, s) = rest.split_once(' ').unwrap_or((rest, ""));
            let (f, s) = (f.to_string(), s.replace("\\n", "\n"));
            me.change(cx, None, |sl| doc::set_field(sl, &f, &s));
        }
        "home" => go(me, cx, rest != "off"),
        "documents" => documents(me, cx),
        "act" => {
            let all = [Act::Undo, Act::Redo, Act::Save, Act::Insert, Act::Present, Act::Export, Act::AddSlide, Act::CopySlide, Act::DropSlide, Act::Layout, Act::Theme, Act::Transition, Act::Reveal, Act::Notes, Act::Fill, Act::Ink, Act::Bold, Act::Behind, Act::Italic, Act::Underline, Act::Left, Act::Center, Act::Right, Act::Bullets, Act::Numbers, Act::Indent, Act::Outdent, Act::Size, Act::Stroke, Act::VAlign, Act::RowAdd, Act::RowDel, Act::ColAdd, Act::ColDel, Act::Front, Act::Back, Act::Copy, Act::Drop, Act::ApplyAll];
            if let Some(a) = all.into_iter().find(|a| format!("{a:?}").eq_ignore_ascii_case(rest)) {
                act(me, cx, a);
            }
        }
        // debug menu <tag> <id>
        "menu" => {
            let mut p = rest.split(' ').filter_map(|s| s.parse().ok());
            if let (Some(a), Some(b)) = (p.next(), p.next()) {
                me.sh.popup = None;
                menu(me, cx, a, b);
            }
        }
        "slide" => me.turn(cx, rest.parse::<usize>().unwrap_or(1).saturating_sub(1)),
        "choose" => me.choose(cx, rest.parse().ok()),
        "picture" => chosen(me, cx, tag::PICTURE, Path::new(rest)),
        "save" => chosen(me, cx, tag::SAVE_AS, Path::new(rest)),
        "export" => chosen(me, cx, tag::EXPORT_TO, Path::new(rest)),
        "next" => present::key(me, cx, Key { code: code::RIGHT, ch: None, letter: None, ctrl: false, shift: false, alt: false }),
        "stop" => present::stop(me, cx),
        "close" => {
            me.sh.popup = None;
            me.sh.close_menu();
            me.sh.tools.close_panel();
            cx.mark(me.sh.id);
        }
        // debug type <object> Some text: at the end of what the object says
        "type" => {
            let (i, s) = rest.split_once(' ').unwrap_or((rest, ""));
            if let Ok(i) = i.parse() {
                edit(me, cx, Place::Text(i), None);
                pasted(me, cx, s.replace("\\n", "\n"));
            }
        }
        "key" => {
            let (code, shift) = rest.split_once(' ').unwrap_or((rest, ""));
            key(me, cx, Key { code: code.parse().unwrap_or(0), ch: None, letter: None, ctrl: false, shift: shift == "shift", alt: false });
        }
        "color" => {
            let mut p = rest.split(' ');
            if let (Some(what), Some(c)) = (p.next().and_then(|w| w.parse().ok()), p.next()) {
                color(me, cx, what, Some(c.into()));
            }
        }
        "stats" => eprintln!("{APP}: slides {} at {} objects {} dirty {} chosen {:?} typing {}", me.d.st.slides.len(), me.at + 1, me.slide().elements.len(), me.d.dirty(), me.object, me.edit.is_some()),
        "quit" => cx.quit(),
        _ => eprintln!("{APP}: unknown debug command {d:?}"),
    }
}
