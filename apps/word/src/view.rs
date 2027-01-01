//! Layout and painting: the find bar, the outline, the pages with the caret and
//! the selection over them, the comments. The shell (`lite_office::shell`) draws
//! the bar, the formatting row, the status line and what pops up.

use lite_ui::button::{icon_button, tool_button, Button, ButtonKind};
use lite_ui::canvas::{clipped, fill_rect, fill_rrect, Canvas};
use lite_ui::chrome::{self, MenuEntry, Spot, Title};
use lite_ui::color::fade;
use lite_ui::compact::Action;
use lite_ui::formatbar::Item;
use lite_ui::panes::{self, Frame};
use lite_ui::text::Weight;
use lite_ui::{field, i18n, inside, theme, R};
use lite_office::files;
use lite_word_core::engine::Design;
use wordcraft_doc::props::Align;

use crate::{icons, t, Act, Look, Pane, Word, FULL};

pub const PANE_HEAD: f32 = 42.0;
pub const ROW: f32 = 30.0;
const OUTLINE_W: f32 = 220.0;
const COMMENTS_W: f32 = 280.0;
const FIND_H: f32 = 40.0;
const BTN: f32 = 30.0;
const FIELD_TEXT: f32 = 13.5;

/// The panels' and the find bar's own areas.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hit {
    Back,
    Heading(usize),
    AddComment,
    Card(u32),
    Reply(u32),
    Resolve(u32),
    Edit(u32),
    Delete(u32),
    What,
    With,
    Case,
    WholeWord,
    Prev,
    Next,
    Close,
    Replace,
    One,
    All,
}

pub fn actions(me: &Word) -> Vec<Action<'static, Act>> {
    let p = me.preview.is_some();
    let stacked = me.nav.is_stacked();
    let on = |x: Pane, open: bool| if stacked { me.nav.top() == x } else { open };
    let new = Action::named(Act::New, "ui/plus", i18n::t("plugin.word.toolbar.newDocument"));
    let open = Action::named(Act::Open, "ui/folder-open", i18n::t("lite.office.open"));
    if me.sh.home {
        return vec![open, new];
    }
    let mut v = vec![
        Action::icon(Act::Undo, icons::undo, i18n::t("plugin.word.toolbar.undo")).disabled(p || !me.d.s.can_undo()),
        Action::icon(Act::Redo, icons::redo, i18n::t("plugin.word.toolbar.redo")).disabled(p || !me.d.s.can_redo()),
        Action::icon(Act::Save, icons::save, i18n::t("lite.office.save")).disabled(!me.d.dirty()),
        Action::icon(Act::Find, icons::search, i18n::t("plugin.word.ctx.find")).active(me.find.open).disabled(p),
        Action::icon(Act::Preview, icons::eye, i18n::t("plugin.word.view.preview")).active(p),
        Action::icon(Act::Outline, icons::outline, i18n::t("plugin.word.toolbar.outline")).active(on(Pane::Outline, me.outline_on)),
        Action::icon(Act::Comments, icons::comment, i18n::t("plugin.word.comments.title")).active(on(Pane::Comments, me.comments_on)),
        Action::icon(Act::Design, icons::design, i18n::t("plugin.word.toolbar.design")),
        Action::icon(Act::Ai, icons::ai, i18n::t("plugin.word.ai.button")),
        Action::icon(Act::Export, icons::export, i18n::t("plugin.word.toolbar.export")),
        open.in_menu(),
        Action::named(Act::SaveAs, "ui/save", i18n::t("lite.office.saveAs")).in_menu(),
        Action::named(Act::Delete, "ui/trash", i18n::t("plugin.word.toolbar.deleteDocument")).disabled(me.d.path.is_none()).in_menu(),
        new,
    ];
    if lite_core::print::available() {
        let at = v.iter().position(|a| a.id == Act::Export).map_or(v.len(), |i| i + 1);
        v.insert(at, Action::icon(Act::Print, icons::printer, i18n::t("lite.office.print")));
    }
    v
}

/// A style's name in the user's language, for the ones LiteAura names.
pub fn style_label(id: &str) -> Option<&'static str> {
    Some(match id {
        "Normal" => i18n::t("plugin.word.block.normal"),
        "Heading1" => i18n::t("plugin.word.block.h1"),
        "Heading2" => i18n::t("plugin.word.block.h2"),
        "Heading3" => i18n::t("plugin.word.block.h3"),
        "Quote" => i18n::t("plugin.word.block.quote"),
        _ => return None,
    })
}

/// The paragraph styles the document has of its own or uses, by id and name: the ones
/// the menu does not name already.
pub fn own_styles(d: &wordcraft_doc::Document) -> Vec<(String, String)> {
    let mut used = std::collections::HashSet::new();
    lite_word_core::extras::each_para(&d.body, &mut |p| {
        if let Some(s) = &p.props.style {
            used.insert(s.clone());
        }
    });
    let mut v: Vec<(bool, String, String)> = d
        .styles
        .styles
        .iter()
        .filter(|s| s.kind == wordcraft_doc::styles::StyleKind::Paragraph && !s.hidden && !s.locked && style_label(&s.id).is_none() && !matches!(s.id.as_str(), "Title" | "Subtitle"))
        .filter(|s| used.contains(&s.id) || (!s.builtin && s.quick))
        .map(|s| (!used.contains(&s.id), s.id.clone(), s.name.clone()))
        .collect();
    // The ones in use first.
    v.sort_by(|a, b| (a.0, &a.2).cmp(&(b.0, &b.2)));
    v.into_iter().take(24).map(|s| (s.1, s.2)).collect()
}

fn rgb(c: [u8; 3]) -> lite_ui::tiny_skia::Color {
    lite_ui::tiny_skia::Color::from_rgba8(c[0], c[1], c[2], 255)
}

pub fn tools<'a>(l: &'a Look, me: &Word) -> Vec<Item<'a, Act>> {
    let sel = !me.d.s.sel.is_collapsed();
    let mut v = vec![
        Item::select(Act::Style, &l.style, 112.0),
        Item::select(Act::Font, &l.font, 130.0),
        Item::select(Act::Size, &l.size, 56.0),
        Item::tool(Act::Bold, icons::bold).active(l.on[0]).group(),
        Item::tool(Act::Italic, icons::italic).active(l.on[1]),
        Item::tool(Act::Underline, icons::underline).active(l.on[2]),
        Item::tool(Act::Strike, icons::strike).active(l.on[3]),
        Item::swatch(Act::Ink, icons::ink, l.ink.map(rgb)),
        Item::swatch(Act::Highlight, icons::highlight, Some(l.highlight.map_or(lite_ui::tiny_skia::Color::TRANSPARENT, rgb))),
        Item::tool(Act::Left, icons::left).active(l.align == 0).group(),
        Item::tool(Act::Center, icons::center).active(l.align == 1),
        Item::tool(Act::Right, icons::right).active(l.align == 2),
        Item::tool(Act::Justify, icons::justify).active(l.align == 3),
        Item::tool(Act::Bullets, icons::bullets).active(l.bullets).group(),
        Item::tool(Act::Numbers, icons::numbers).active(l.numbers),
        Item::tool(Act::Outdent, icons::outdent),
        Item::tool(Act::Indent, icons::indent),
    ];
    if l.table {
        v.extend([
            Item::tool(Act::RowAdd, icons::row_add).group(),
            Item::tool(Act::RowDel, icons::row_del),
            Item::tool(Act::Table, icons::table).active(true),
        ]);
    }
    v.extend([
        Item::tool(Act::Link, icons::link).group(),
        Item::tool(Act::Image, icons::image),
    ]);
    if !l.table {
        v.push(Item::tool(Act::Table, icons::table));
    }
    v.extend([
        Item::tool(Act::Break, icons::page_break).disabled(l.table),
        Item::tool(Act::Footnote, icons::note),
        Item::tool(Act::Comment, icons::comment).disabled(!sel),
        Item::tool(Act::Clear, icons::clear),
    ]);
    v
}

/// What a tool is called, with the keys that do the same.
fn name_of(a: &Act) -> &'static str {
    i18n::t(match a {
        Act::Style => "plugin.word.toolbar.style",
        Act::Font => "plugin.word.toolbar.font",
        Act::Size => "plugin.word.toolbar.size",
        Act::Bold => "plugin.word.toolbar.bold",
        Act::Italic => "plugin.word.toolbar.italic",
        Act::Underline => "plugin.word.toolbar.underline",
        Act::Strike => "plugin.word.toolbar.strike",
        Act::Ink => "plugin.word.toolbar.color",
        Act::Highlight => "plugin.word.toolbar.highlight",
        Act::Left => "plugin.word.toolbar.alignLeft",
        Act::Center => "plugin.word.toolbar.alignCenter",
        Act::Right => "plugin.word.toolbar.alignRight",
        Act::Justify => "plugin.word.toolbar.justify",
        Act::Bullets => "plugin.word.toolbar.bulletList",
        Act::Numbers => "plugin.word.toolbar.numberedList",
        Act::Outdent => "plugin.word.toolbar.outdent",
        Act::Indent => "plugin.word.toolbar.indent",
        Act::RowAdd => "plugin.word.table.addRow",
        Act::RowDel => "plugin.word.table.deleteRow",
        Act::ColAdd => "plugin.word.table.addColumn",
        Act::ColDel => "plugin.word.table.deleteColumn",
        Act::Link => "plugin.word.toolbar.link",
        Act::Image => "plugin.word.toolbar.image",
        Act::Table => "lite.word.table",
        Act::Break => "plugin.word.toolbar.pageBreak",
        Act::Footnote => "plugin.word.toolbar.footnote",
        Act::Comment => "plugin.word.toolbar.comment",
        Act::Clear => "plugin.word.toolbar.clear",
        _ => return "",
    })
}

/// All that can be done here, for the board: its widgets show a part of it.
pub fn everything(me: &Word) -> Vec<(Act, MenuEntry)> {
    let mut v = chrome::arrange(chrome::from_actions(&actions(me)), |a| match a {
        Act::Undo => Spot::new(Title::Edit).keys("Ctrl+Z"),
        Act::Redo => Spot::new(Title::Edit).keys("Ctrl+Y"),
        Act::Find => Spot::new(Title::Edit).keys("Ctrl+F"),
        Act::Save => Spot::new(Title::File).keys("Ctrl+S"),
        Act::Preview | Act::Outline | Act::Comments | Act::Design => Spot::new(Title::View),
        Act::Ai => Spot::new(Title::Tools),
        _ => Spot::new(Title::File),
    });
    if !me.sh.home {
        let mut tools = tools(&me.look, me);
        if me.look.table {
            tools.extend([Item::tool(Act::ColAdd, icons::plus), Item::tool(Act::ColDel, icons::row_del)]);
        }
        let (put, form): (Vec<_>, Vec<_>) = tools.into_iter().partition(|i| {
            matches!(i.id, Act::RowAdd | Act::RowDel | Act::ColAdd | Act::ColDel | Act::Link | Act::Image | Act::Table | Act::Break | Act::Footnote | Act::Comment)
        });
        v.extend(chrome::from_tools(&put, Title::Insert, name_of));
        v.extend(chrome::from_tools(&form, Title::Format, name_of));
    }
    v
}

/// The formatting at the caret.
pub fn look(me: &Word) -> Look {
    let s = &me.d.s;
    let v = wordcraft_engine::cmd::format::state(s);
    let text = |k: &str| v[k].as_str().unwrap_or("").to_string();
    let on = |k: &str| v[k].as_bool().unwrap_or(false);
    let color = |k: &str| crate::input::hex(v[k].as_str()?);
    let id = text("style");
    let p = s.doc.para_at(&s.sel.focus);
    let num = p.and_then(|p| p.props.numbering.or_else(|| s.doc.styles.resolve_para(&p.props).numbering)).filter(|n| n.num != 0);
    let bullet = num.as_ref().is_some_and(|n| s.doc.numbering.level(n.num, n.level).is_some_and(|l| matches!(l.format, wordcraft_doc::section::NumFormat::Bullet)));
    let size = v["size"].as_f64().map(|x| if x.fract() == 0.0 { format!("{x:.0}") } else { format!("{x}") });
    Look {
        style: style_label(&id).map(str::to_string).unwrap_or_else(|| text("styleName")),
        font: text("font"),
        size: size.unwrap_or_default(),
        on: [on("bold"), on("italic"), on("underline"), on("strike")],
        ink: color("color"),
        highlight: color("highlight"),
        align: match p.and_then(|p| p.props.align).or_else(|| s.doc.styles.get(&id).and_then(|st| st.para.align)) {
            Some(Align::Center) => 1,
            Some(Align::Right) => 2,
            Some(Align::Justify) => 3,
            _ => 0,
        },
        bullets: num.is_some() && bullet,
        numbers: num.is_some() && !bullet,
        table: me.d.in_table() && me.d.in_body(),
    }
}

pub fn status(me: &Word) -> (String, String) {
    let n = me.view.len();
    let mut left = String::new();
    if me.d.s.view.mode == wordcraft_layout::ViewMode::Print || me.preview.is_some() {
        left = i18n::tf("plugin.word.status.page", &[("page", &(me.view.current() + 1).to_string()), ("count", &n.to_string())]);
        left.push_str(" · ");
    }
    left.push_str(&i18n::tp("plugin.word.hero.words", me.words as i64, &[]));
    let save = match (me.d.dirty(), me.saved_at) {
        (true, _) => t("plugin.word.state.unsaved").to_string(),
        (false, Some(at)) => i18n::tf("plugin.word.state.saved", &[("time", &files::local_time(at, "%H:%M"))]),
        _ => String::new(),
    };
    let zoom = format!("{}%", (me.view.zoom() / FULL * 100.0).round());
    (left, if save.is_empty() { zoom } else { format!("{save}   {zoom}") })
}

/// Places the panels and the find bar in the shell's body.
pub fn place(me: &mut Word) {
    if me.board {
        // The board gave them their places ([`crate::face::place`]).
        return;
    }
    let b = me.sh.lay.body;
    me.parts.clear();
    let fh = place_find(me, b);
    let area = (b.0, b.1 + fh, b.2, (b.3 - fh).max(0.0));
    let stacked = me.nav.is_stacked();
    if stacked {
        (me.lay_outline, me.lay_page, me.lay_comments) = (area, area, area);
        return;
    }
    let ow = if me.outline_on { OUTLINE_W.min(area.2 * 0.3) } else { 0.0 };
    let cw = if me.comments_on { COMMENTS_W.min(area.2 * 0.35) } else { 0.0 };
    me.lay_outline = (area.0, area.1, ow, area.3);
    me.lay_comments = (area.0 + area.2 - cw, area.1, cw, area.3);
    me.lay_page = (area.0 + ow, area.1, area.2 - ow - cw, area.3);
    if crate::rule::shows(me) {
        let (r, k) = (me.lay_page, lite_ui::ruler::SIZE);
        me.lay_page = (r.0 + k, r.1 + k, r.2 - k, r.3 - k);
    }
}

/// Places the find bar at the top of `b`; how high it is.
pub fn place_find(me: &mut Word, b: R) -> f32 {
    let fh = if me.find.open && me.preview.is_none() { FIND_H * if me.find.replace { 2.0 } else { 1.0 } } else { 0.0 };
    me.lay_find = (b.0, b.1, b.2, fh);
    if fh > 0.0 {
        let by = |row: f32| b.1 + row * FIND_H + (FIND_H - BTN) / 2.0;
        let mut x = b.0 + b.2 - 8.0;
        let mut right = |h: Hit, row: f32, parts: &mut Vec<(R, Hit)>| {
            x -= BTN;
            parts.push(((x, by(row), BTN, BTN), h));
            x -= 2.0;
            x
        };
        for h in [Hit::Close, Hit::Next, Hit::Prev, Hit::Replace, Hit::WholeWord, Hit::Case] {
            right(h, 0.0, &mut me.parts);
        }
        let w = (x - 60.0 - b.0 - 8.0).clamp(60.0, 420.0);
        me.parts.push(((b.0 + 8.0, by(0.0), w, BTN), Hit::What));
        if me.find.replace {
            let mut x = b.0 + b.2 - 8.0;
            for (h, key) in [(Hit::All, "plugin.word.find.replaceAll"), (Hit::One, "plugin.word.toolbar.format")] {
                let bw = if h == Hit::One { BTN } else { Button::new(t(key), ButtonKind::Secondary).size(13.0).width(&me.sh.text) };
                x -= bw;
                me.parts.push(((x, by(1.0), bw, BTN), h));
                x -= 6.0;
            }
            me.parts.push(((b.0 + 8.0, by(1.0), w.min(x - b.0 - 8.0), BTN), Hit::With));
        }
    }
    fh
}

/// The comment cards: rectangle in the panel's content, thread, wrapped lines.
/// Each thread's replies follow it with a smaller indent.
pub struct Card {
    pub id: u32,
    pub root: bool,
    pub resolved: bool,
    pub who: String,
    pub lines: Vec<String>,
}

pub fn cards(me: &Word) -> Vec<(R, Card)> {
    let w = me.lay_comments.2;
    let mut out: Vec<(R, Card)> = Vec::new();
    if w <= 0.0 {
        return out;
    }
    let mut y = 8.0;
    let mut spans = Vec::new();
    for th in &me.threads {
        for (i, n) in std::iter::once(&th.head).chain(&th.replies).enumerate() {
            let x = if i == 0 { 10.0 } else { 24.0 };
            let cw = w - x - 10.0;
            me.sh.text.wrap(&n.text, 13.0, Weight::Regular, cw - 20.0, &mut spans);
            let lines: Vec<String> = spans.iter().map(|&(a, b)| n.text[a..b].trim_end().to_string()).collect();
            let h = 28.0 + lines.len() as f32 * theme::line(18.0) + if i == 0 { 34.0 } else { 8.0 };
            let day = n.date.get(..10).unwrap_or("");
            let who = if n.author.is_empty() { t("plugin.word.comments.you").to_string() } else { n.author.clone() };
            out.push(((x, y, cw, h), Card { id: n.id, root: i == 0, resolved: th.resolved, who: format!("{who} · {day}"), lines }));
            y += h + 6.0;
        }
        y += 6.0;
    }
    out
}

/// The buttons of a card at `r` (screen).
pub fn card_buttons(r: R, c: &Card) -> Vec<(R, Hit)> {
    let y = if c.root { r.1 + r.3 - 32.0 } else { r.1 + 2.0 };
    let list: &[Hit] = if c.root { &[Hit::Delete(c.id), Hit::Edit(c.id), Hit::Resolve(c.id), Hit::Reply(c.id)] } else { &[Hit::Delete(c.id)] };
    list.iter().enumerate().map(|(i, h)| ((r.0 + r.2 - 32.0 - i as f32 * 30.0, y, 28.0, 28.0), *h)).collect()
}

pub fn hit(me: &Word, x: f32, y: f32) -> Option<Hit> {
    if let Some((_, h)) = me.parts.iter().find(|(r, _)| inside(*r, x, y)) {
        return Some(*h);
    }
    let stacked = me.nav.is_stacked();
    let shows = |p: Pane| if stacked { me.nav.top() == p } else { p != Pane::Page };
    if shows(Pane::Outline) && inside(me.lay_outline, x, y) {
        let r = me.lay_outline;
        if stacked && y < r.1 + PANE_HEAD {
            return (x < r.0 + 46.0).then_some(Hit::Back);
        }
        let i = (y - r.1 - PANE_HEAD + me.outline_scroll.offset()) / ROW;
        return (y > r.1 + PANE_HEAD && (i as usize) < me.outline.len()).then_some(Hit::Heading(i as usize));
    }
    if shows(Pane::Comments) && inside(me.lay_comments, x, y) {
        let r = me.lay_comments;
        if y < r.1 + PANE_HEAD {
            return if stacked && x < r.0 + 46.0 { Some(Hit::Back) } else { (x > r.0 + r.2 - 42.0).then_some(Hit::AddComment) };
        }
        let off = r.1 + PANE_HEAD - me.comments_scroll.offset();
        for (c, card) in cards(me) {
            let s = (r.0 + c.0, off + c.1, c.2, c.3);
            if inside(s, x, y) {
                return card_buttons(s, &card).into_iter().find(|(b, _)| inside(*b, x, y)).map(|(_, h)| h).or(Some(Hit::Card(card.id)));
            }
        }
    }
    None
}

/// Whether (x, y) is on the page area, and shown.
pub fn on_page(me: &Word, x: f32, y: f32) -> bool {
    inside(me.lay_page, x, y) && (!me.nav.is_stacked() || me.nav.top() == Pane::Page)
}

/// The caret, or the selection's rectangles on the pages in view (screen).
pub fn marks(me: &Word) -> Vec<R> {
    if me.preview.is_some() {
        return Vec::new();
    }
    let s = &me.d.s;
    if s.sel.is_collapsed() {
        return me
            .lay
            .caret_on(&s.sel.focus, s.page_hint)
            .map(|c| {
                let r = me.view.rect_to_screen(c.page, [c.x, c.top, c.x, c.top + c.height]);
                vec![(r.0.round() - 1.0, r.1, 2.0, r.3)]
            })
            .unwrap_or_default();
    }
    let vis = me.view.visible();
    let (a, b) = s.sel.ordered();
    me.lay.selection_rects(&s.doc, &a, &b, s.page_hint).into_iter().filter(|(p, _)| vis.contains(p)).map(|(p, r)| me.view.rect_to_screen(p, [r.x, r.y, r.x + r.w.max(3.0), r.y + r.h])).collect()
}

// ---------- Painting ----------

pub fn paint(me: &mut Word, cv: &mut Canvas) {
    let th = theme::current();
    lite_ui::glass::fill_window(cv, th.color("palette.panel"));
    if me.sh.home {
        let acts = actions(me);
        me.sh.paint(cv, &acts, &[], ("", ""));
        return me.sh.paint_over(cv, &acts, &[]);
    }
    let b = me.sh.lay.body;
    if me.nav.is_stacked() {
        match me.nav.frame(b.2) {
            Frame::Still(p) => pane(me, cv, p),
            Frame::Slide { under, over, dx } => {
                pane(me, cv, under);
                panes::edge(cv, b, dx);
                cv.shifted(dx, 0.0, |cv| {
                    fill_rect(cv, b.0, b.1, b.2, b.3, th.color("palette.panel"));
                    pane(me, cv, over);
                });
            }
        }
    } else {
        pane(me, cv, Pane::Page);
        if me.lay_outline.2 > 0.0 {
            pane(me, cv, Pane::Outline);
        }
        if me.lay_comments.2 > 0.0 {
            pane(me, cv, Pane::Comments);
        }
    }
    if me.lay_find.3 > 0.0 {
        paint_find(me, cv);
    }
    let acts = actions(me);
    let look = me.look.clone();
    let tools = tools(&look, me);
    let st = std::mem::take(&mut me.status);
    me.sh.paint(cv, &acts, &tools, (&st.0, &st.1));
    me.status = st;
    me.sh.paint_over(cv, &acts, &tools);
}

fn pane(me: &mut Word, cv: &mut Canvas, p: Pane) {
    match p {
        Pane::Page => {
            paint_pages(me, cv);
            crate::rule::paint(me, cv);
        }
        Pane::Outline => paint_outline(me, cv),
        Pane::Comments => paint_comments(me, cv),
    }
}

/// The paper on its widget of the board: the pages, the rulers, the find bar.
pub fn paint_paper(me: &mut Word, cv: &mut Canvas) {
    paint_pages(me, cv);
    crate::rule::paint(me, cv);
    if me.lay_find.3 > 0.0 {
        paint_find(me, cv);
    }
}

fn paint_pages(me: &mut Word, cv: &mut Canvas) {
    let v = me.lay_page;
    if !me.view.shows(cv) {
        return;
    }
    let th = theme::current();
    let accent = th.color("palette.accent");
    let found = if me.find.open && me.preview.is_none() { find_rects(me) } else { Vec::new() };
    let web = me.preview.is_none() && me.d.s.view.mode != wordcraft_layout::ViewMode::Print;
    let (doc, lay) = match &me.preview {
        Some((d, l)) => (&**d, l.clone()),
        None => (&me.d.s.doc, me.lay.clone()),
    };
    let painter = &mut me.painter;
    if web {
        // One column of paper from edge to edge.
        fill_rect(cv, v.0, v.1, v.2, v.3, lite_ui::tiny_skia::Color::WHITE);
        for i in me.view.visible() {
            if let Some(r) = me.view.page_rect(i) {
                clipped(cv, v, |cv| painter.paint(cv, doc, &lay, i, r, v));
            }
        }
    } else if me.board {
        // The widget is the paper: only a line between a page and the next one.
        fill_rect(cv, v.0, v.1, v.2, v.3, lite_ui::tiny_skia::Color::WHITE);
        for i in me.view.visible() {
            let Some(r) = me.view.page_rect(i) else { continue };
            clipped(cv, v, |cv| painter.paint(cv, doc, &lay, i, r, v));
            if i + 1 < me.view.len() {
                lite_ui::pages::fill_cut(cv, (v.0, r.1 + r.3 + me.view.gap / 2.0, v.2, 1.0), v, rgb([222, 221, 216]));
            }
        }
    } else {
        me.view.paint(cv, |cv, i, r| painter.paint(cv, doc, &lay, i, r, v));
    }
    if me.in_head && me.preview.is_none() {
        // The text steps back while a header or a footer is written.
        for i in me.view.visible() {
            let (Some(p), Some(r)) = (me.lay.pages.get(i), me.view.page_rect(i)) else { continue };
            let z = me.view.zoom();
            let (top, end) = (r.1 + p.body.y * z, r.1 + (p.body.y + p.body.h) * z);
            lite_ui::pages::fill_cut(cv, (r.0, top, r.2, end - top), v, fade(lite_ui::tiny_skia::Color::WHITE, 0.6));
            for y in [top, end] {
                let mut x = r.0 + 8.0;
                while x < r.0 + r.2 - 8.0 {
                    lite_ui::pages::fill_cut(cv, (x, y.round(), 5.0, 1.0), v, accent);
                    x += 9.0;
                }
            }
        }
    }
    for (r, now) in found {
        lite_ui::pages::fill_cut(cv, r, v, if now { fade(rgb([255, 140, 0]), 0.45) } else { fade(rgb([255, 213, 0]), 0.4) });
    }
    let caret = me.d.s.sel.is_collapsed();
    for r in &me.marks {
        lite_ui::pages::fill_cut(cv, *r, v, if caret { rgb([20, 20, 24]) } else { fade(accent, 0.28) });
    }
    if me.preview.is_none() && me.words == 0 && me.d.s.doc.body.len() == 1 && caret && me.d.s.doc.body[0].as_para().is_some_and(|p| p.text.is_empty()) {
        if let Some(r) = me.marks.first() {
            let size = (r.3 * 0.7).clamp(11.0, 24.0);
            let _page = theme::unscaled();
            me.sh.text.draw(cv, t("plugin.word.editor.placeholder"), r.0 + 5.0, r.1 + r.3 * 0.76, size, Weight::Regular, rgb([150, 150, 156]));
        }
    }
    if let Some((_, _, r)) = me.drop_at {
        lite_ui::pages::fill_cut(cv, r, v, accent);
    }
    me.view.paint_bar(cv);
}

/// The find matches on the pages in view; `true` marks the current one.
fn find_rects(me: &mut Word) -> Vec<(R, bool)> {
    let vis = me.view.visible();
    let (a, b) = me.d.s.sel.ordered();
    let list: Vec<_> = me.d.s.find_highlights().to_vec();
    let mut out = Vec::new();
    for (p, q) in list {
        if out.len() > 400 || !me.lay.page_of(&p).is_some_and(|n| vis.contains(&n)) {
            continue;
        }
        for (n, r) in me.lay.selection_rects(&me.d.s.doc, &p, &q, vis.start) {
            out.push((me.view.rect_to_screen(n, [r.x, r.y, r.x + r.w, r.y + r.h]), p == a && q == b));
        }
    }
    out
}

fn head(me: &mut Word, cv: &mut Canvas, r: R, title: &str) {
    if me.board {
        return;
    }
    let th = theme::current();
    let mut x = r.0 + 14.0;
    if me.nav.is_stacked() {
        panes::back_button(cv, r.0 + 24.0, r.1 + PANE_HEAD / 2.0, if me.hover == Some(Hit::Back) { 1.0 } else { 0.0 });
        x = r.0 + 48.0;
    }
    me.sh.text.draw_fit(cv, title, x, r.1 + PANE_HEAD / 2.0 + 5.0, 13.5, Weight::Medium, th.color("palette.text"), r.2 - 90.0);
}

/// What an empty pane says, over as many lines as it takes.
fn hint(me: &mut Word, cv: &mut Canvas, list: R, s: &str) {
    let muted = theme::current().color("palette.muted");
    let mut spans = Vec::new();
    me.sh.text.wrap(s, 12.5, Weight::Regular, list.2 - 28.0, &mut spans);
    for (i, &(a, b)) in spans.iter().enumerate() {
        me.sh.text.draw(cv, &s[a..b], list.0 + 14.0, list.1 + 16.0 + i as f32 * theme::line(18.0), 12.5, Weight::Regular, muted);
    }
}

pub fn paint_outline(me: &mut Word, cv: &mut Canvas) {
    let r = me.lay_outline;
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
    if !me.nav.is_stacked() && !me.board {
        lite_ui::parts::side_ground(cv, r);
    }
    head(me, cv, r, t("plugin.word.toolbar.outline"));
    let list = (r.0, r.1 + PANE_HEAD, r.2 - 1.0, r.3 - PANE_HEAD);
    if me.outline.is_empty() {
        return hint(me, cv, list, t("plugin.word.nav.empty"));
    }
    let (outline, text, hover, off) = (&me.outline, &mut me.sh.text, me.hover, me.outline_scroll.offset());
    clipped(cv, list, |cv| {
        let first = (off / ROW) as usize;
        for (i, (_, level, s)) in outline.iter().enumerate().skip(first).take((list.3 / ROW) as usize + 2) {
            let y = list.1 + i as f32 * ROW - off;
            if hover == Some(Hit::Heading(i)) {
                fill_rrect(cv, list.0 + 6.0, y, list.2 - 12.0, ROW, 7.0, fade(fg, 0.07));
            }
            let x = list.0 + 14.0 + f32::from(level - 1) * 14.0;
            let (w, c) = if *level == 1 { (Weight::Medium, fg) } else { (Weight::Regular, if *level == 2 { fg } else { muted }) };
            text.draw_fit(cv, s, x, y + ROW / 2.0 + 4.5, 13.0, w, c, list.0 + list.2 - 10.0 - x);
        }
    });
    me.outline_scroll.paint_bar(cv, list);
}

pub fn paint_comments(me: &mut Word, cv: &mut Canvas) {
    let r = me.lay_comments;
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    let (fg, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
    if !me.nav.is_stacked() && !me.board {
        lite_ui::parts::side_ground(cv, r);
    }
    head(me, cv, r, t("plugin.word.comments.title"));
    let can = !me.d.s.sel.is_collapsed();
    if !me.board {
        tool_button(cv, r.0 + r.2 - 24.0, r.1 + PANE_HEAD / 2.0, 30.0, icons::plus, if can { fg } else { fade(fg, 0.35) }, if can && me.hover == Some(Hit::AddComment) { 1.0 } else { 0.0 });
    }
    let list = (r.0 + 1.0, r.1 + PANE_HEAD, r.2 - 1.0, r.3 - PANE_HEAD);
    let cards = cards(me);
    if cards.is_empty() {
        return hint(me, cv, list, t("plugin.word.comments.empty"));
    }
    let (text, hover, off, now) = (&mut me.sh.text, me.hover, me.comments_scroll.offset(), me.comment);
    clipped(cv, list, |cv| {
        for (c, card) in &cards {
            let s = (r.0 + c.0, list.1 + c.1 - off, c.2, c.3);
            if !cv.visible(s.0, s.1, s.2, s.3) {
                continue;
            }
            let dim = if card.resolved { 0.55 } else { 1.0 };
            fill_rrect(cv, s.0, s.1, s.2, s.3, 10.0, if now == Some(card.id) { fade(accent, 0.14) } else { fade(fg, 0.05) });
            text.draw_fit(cv, &card.who, s.0 + 10.0, s.1 + 18.0, 11.5, Weight::Medium, fade(muted, dim), s.2 - 46.0);
            for (i, l) in card.lines.iter().enumerate() {
                text.draw(cv, l, s.0 + 10.0, s.1 + 38.0 + i as f32 * theme::line(18.0), 13.0, Weight::Regular, fade(fg, dim));
            }
            if card.resolved && card.root {
                text.draw_fit(cv, i18n::t("plugin.word.comments.resolved"), s.0 + 10.0, s.1 + s.3 - 14.0, 11.5, Weight::Regular, muted, s.2 - 140.0);
            }
            for (b, h) in card_buttons(s, card) {
                let icon = match h {
                    Hit::Delete(_) => icons::trash,
                    Hit::Edit(_) => icons::pencil,
                    Hit::Resolve(_) => {
                        if card.resolved {
                            icons::undo
                        } else {
                            icons::check
                        }
                    }
                    _ => icons::reply,
                };
                tool_button(cv, b.0 + b.2 / 2.0, b.1 + b.3 / 2.0, b.2, icon, muted, if hover == Some(h) { 1.0 } else { 0.0 });
            }
        }
    });
    me.comments_scroll.paint_bar(cv, list);
}

fn paint_find(me: &mut Word, cv: &mut Canvas) {
    let r = me.lay_find;
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
    let ground = lite_ui::tiny_skia::Color::from_rgba(th.color("palette.panel").red(), th.color("palette.panel").green(), th.color("palette.panel").blue(), 1.0).unwrap_or(th.color("palette.panel"));
    if me.board {
        fill_rrect(cv, r.0, r.1, r.2, r.3, 16.0, ground);
    } else {
        fill_rect(cv, r.0, r.1, r.2, r.3, ground);
    }
    let parts = me.parts.clone();
    for (b, h) in parts {
        let hv = if me.hover == Some(h) { 1.0 } else { 0.0 };
        let (cx, cy) = (b.0 + b.2 / 2.0, b.1 + b.3 / 2.0);
        let tool = |cv: &mut Canvas, icon: lite_ui::icons::IconFn, on: bool| {
            if on {
                fill_rrect(cv, b.0, b.1, b.2, b.3, th.pill(b.3), th.color("palette.soft2"));
            }
            tool_button(cv, cx, cy, b.2, icon, if on { th.accent_ink() } else { fg }, hv);
        };
        match h {
            Hit::What => {
                field::search_bar(cv, &mut me.sh.text, b, &me.find.what, t("plugin.word.find.placeholder"), hv, 0.0);
                let label = if me.find.what.is_empty() {
                    String::new()
                } else if me.find.count == 0 {
                    "0".into()
                } else {
                    me.find.count.to_string()
                };
                me.sh.text.draw(cv, &label, b.0 + b.2 + 10.0, cy + 4.0, 12.5, Weight::Regular, muted);
            }
            Hit::With => {

                me.find.with.paint(cv, &mut me.sh.text, b, FIELD_TEXT, t("plugin.word.find.replaceWith"));
            }
            Hit::Case => tool(cv, icons::case, me.find.case),
            Hit::WholeWord => tool(cv, icons::word, me.find.word),
            Hit::Prev => tool(cv, icons::chevron_up, false),
            Hit::Next => tool(cv, icons::chevron_down, false),
            Hit::Replace => tool(cv, icons::replace, me.find.replace),
            Hit::Close => tool(cv, icons::close, false),
            Hit::One => {
                icon_button(cv, cx, cy, b.2, hv);
                icons::check(cv, cx, cy, 16.0, fg);
            }
            Hit::All => Button::new(t("plugin.word.find.replaceAll"), ButtonKind::Secondary).size(13.0).paint(cv, &mut me.sh.text, b, hv),
            _ => {}
        }
    }
}

/// The design as the user's page setup, for the design menu.
pub fn margins_text(d: &Design) -> [String; 4] {
    [d.margin_top, d.margin_right, d.margin_bottom, d.margin_left].map(|v| format!("{}", if v > 0.0 { v } else { lite_word_core::engine::DEFAULT_MARGIN_MM }))
}

