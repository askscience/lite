//! The page's rulers: across what the caret's paragraph has, down the page being read,
//! and what a drag changes.
//! A drag shows a line over the page and changes the document once, when it ends.

use lite_ui::app::Cx;
use lite_ui::canvas::fill_rect;
use lite_ui::color::fade;
use lite_ui::ruler::{Grab, Marks, Ruler, Tab, SIZE};
use lite_ui::{theme, Canvas, R};
use lite_word_core::engine::DEFAULT_MARGIN_MM;
use serde_json::{json, Value};
use wordcraft_doc::props::{TabAlign, TabLeader, TabStop};
use wordcraft_layout::{Placed, ViewMode};

use crate::Word;

/// Both rulers.
#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub across: Ruler,
    pub down: Ruler,
    pub marks: Marks,
    tabs: Vec<TabStop>,
    /// Left and right margins change places on this page.
    mirrored: bool,
    gutter: f32,
    /// The page the ruler across belongs to.
    page: usize,
}

/// A marker on its way.
#[derive(Clone, Copy, Debug)]
pub struct Drag {
    pub grab: Grab,
    pub down: bool,
    pub at: f32,
    /// Far from the ruler: a tab stop let go here is gone.
    pub off: bool,
    moved: bool,
}

/// Whether lengths are in inches here, as the system's settings say.
fn inches() -> bool {
    static I: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *I.get_or_init(|| {
        let v = ["LC_ALL", "LC_MEASUREMENT", "LANG"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty())).unwrap_or_default();
        ["_US", "_LR", "_MM"].iter().any(|c| v.contains(c))
    })
}

/// Whether the rulers show: a wide window, pages, not the preview.
pub fn shows(me: &Word) -> bool {
    me.ruler_on && me.preview.is_none() && !me.nav.is_stacked()
}

/// The rulers as they are now.
pub fn now(me: &Word) -> Option<Rule> {
    place(me, None)
}

/// The rulers after a scroll: the document and the caret are as they were, so on the same
/// page only the places change. Reading a long document's sections again at each step costs
/// more than painting it.
pub fn scrolled(me: &Word) -> Option<Rule> {
    place(me, me.rule.as_ref())
}

fn place(me: &Word, was: Option<&Rule>) -> Option<Rule> {
    if !shows(me) || me.d.s.view.mode != ViewMode::Print {
        return None;
    }
    let vis = me.view.visible();
    let i = if vis.contains(&me.d.s.page_hint) { me.d.s.page_hint } else { me.view.current() };
    let (page, r) = (me.lay.pages.get(i)?, me.view.page_rect(i)?);
    let v = me.lay_page;
    let px = r.2 / page.w.max(1.0);
    let b = &page.body;
    // Down the side: the page being read, not one that has mostly scrolled away.
    let j = me.view.current();
    let (read, at) = (me.lay.pages.get(j)?, me.view.page_rect(j)?);
    let across = Ruler { r: (v.0, v.1 - SIZE, v.2, SIZE), upright: false, from: r.0, px, page: page.w, text: (b.x, b.x + b.w), inches: inches() };
    let down = Ruler { r: (v.0 - SIZE, v.1, SIZE, v.3), upright: true, from: at.1, px, page: read.h, text: (read.body.y, read.body.y + read.body.h), inches: inches() };
    if let Some(was) = was.filter(|r| r.page == i) {
        return Some(Rule { across, down, ..was.clone() });
    }
    let doc = &me.d.s.doc;
    let rp = doc.styles.resolve_para(&doc.para_at(&me.d.s.sel.focus)?.props);
    let (x, w) = column(me, i).unwrap_or((b.x, b.w));
    let rtl = rp.bidi;
    let from = |d: f32| if rtl { x + w - d } else { x + d };
    let marks = Marks {
        start: x,
        end: x + w,
        first: from(rp.indent_left + rp.indent_first),
        left: from(rp.indent_left),
        right: from(w - rp.indent_right),
        tabs: rp
            .tabs
            .iter()
            .map(|t| {
                let k = match t.align {
                    TabAlign::Center => Tab::Center,
                    TabAlign::Right => Tab::Right,
                    TabAlign::Decimal => Tab::Decimal,
                    _ => Tab::Left,
                };
                (from(t.pos), k)
            })
            .collect(),
        rtl,
    };
    let sections = doc.sections();
    let gutter = sections.get(page.section).map_or(0.0, |s| s.1.gutter);
    Some(Rule { across, down, marks, tabs: rp.tabs.clone(), mirrored: doc.settings.mirror_margins && page.number.is_multiple_of(2), gutter, page: i })
}

/// Where the caret's lines may go on page `i`: its cell's text area, or its column.
fn column(me: &Word, i: usize) -> Option<(f32, f32)> {
    let s = &me.d.s;
    let (page, at) = (me.lay.pages.get(i)?, &s.sel.focus);
    if let Some((tp, row, cell)) = at.path.cell() {
        let r = page.items.iter().chain(&page.header).chain(&page.footer).find_map(|it| match it {
            Placed::Cell { rect, table, row: r, cell: c, story, .. } if *story == at.story && *table == tp && (*r, *c) == (row, cell) => Some(*rect),
            _ => None,
        })?;
        let m = wordcraft_layout::cell_margins(&s.doc, s.doc.table(at.story, &tp)?, row, cell);
        return Some((r.x + m[1].max(0.0), (r.w - m[1].max(0.0) - m[3].max(0.0)).max(0.0)));
    }
    let sections = s.doc.sections();
    let c = &sections.get(page.section)?.1.columns;
    if c.count < 2 || at.story != wordcraft_doc::StoryRef::Body {
        return None;
    }
    let b = &page.body;
    let n = c.count as usize;
    let even = (b.w - c.space * (n - 1) as f32) / n as f32;
    let caret = me.lay.caret_on(at, i)?.x;
    let mut x = b.x;
    let mut last = None;
    for k in 0..n {
        let (w, gap) = c.widths.get(k).copied().unwrap_or((even, c.space));
        last = Some((x, w));
        if caret < x + w + gap / 2.0 {
            break;
        }
        x += w + gap;
    }
    last
}

/// Paints the rulers, their corner, and the line of a drag over the page.
pub fn paint(me: &mut Word, cv: &mut Canvas) {
    let Some(k) = me.rule.clone() else { return };
    let th = theme::current();
    let v = me.lay_page;
    fill_rect(cv, v.0 - SIZE, v.1 - SIZE, SIZE, SIZE, th.color("palette.panel"));
    let on = |down: bool| me.rule_drag.filter(|d| d.down == down).map(|d| (d.grab, d.at));
    let mut marks = k.marks.clone();
    if let Some(d) = me.rule_drag {
        if let Grab::Tab(i) = d.grab {
            if d.off && i < marks.tabs.len() {
                marks.tabs.remove(i);
            } else if !d.off && i == marks.tabs.len() {
                marks.tabs.push((d.at, Tab::Left));
            }
        }
    }
    let (a, b) = (on(false).filter(|_| !me.rule_drag.is_some_and(|d| d.off)), on(true));
    for r in [k.across.r, k.down.r] {
        if cv.visible(r.0, r.1, r.2, r.3) {
            fill_rect(cv, r.0, r.1, r.2, r.3, th.color("palette.panel"));
        }
    }
    k.across.paint(cv, &mut me.sh.text, Some(&marks), a);
    k.down.paint(cv, &mut me.sh.text, None, b);
    if let Some(l) = line(me) {
        fill_rect(cv, l.0, l.1, l.2, l.3, fade(th.color("palette.accent"), 0.8));
    }
}

/// The line over the page that shows where the marker is.
fn line(me: &Word) -> Option<R> {
    let (k, d, v) = (me.rule.as_ref()?, me.rule_drag.filter(|d| d.moved && !d.off)?, me.lay_page);
    Some(if d.down { (v.0, (k.down.from + d.at * k.down.px).round(), v.2, 1.0) } else { ((k.across.from + d.at * k.across.px).round(), v.1, 1.0, v.3) }).filter(|l| lite_ui::overlaps(*l, v))
}

fn mark(me: &Word, cx: &mut Cx<Word>) {
    if let Some(k) = &me.rule {
        cx.mark_area(me.sh.id, k.across.r);
        cx.mark_area(me.sh.id, k.down.r);
    }
    if let Some(l) = line(me) {
        cx.mark_area(me.sh.id, l);
    }
}

/// A press on the rulers: true when it was theirs.
pub fn press(me: &mut Word, cx: &mut Cx<Word>, x: f32, y: f32, clicks: u8) -> bool {
    let Some(k) = me.rule.clone() else { return false };
    let down = lite_ui::inside(k.down.r, x, y);
    if !down && !lite_ui::inside(k.across.r, x, y) {
        return false;
    }
    let (r, m) = if down { (&k.down, None) } else { (&k.across, Some(&k.marks)) };
    let at = r.at(x, y);
    let hit = r.hit(m, x, y);
    if let (2, Some(g @ (Grab::From | Grab::To))) = (clicks, hit) {
        let pt = DEFAULT_MARGIN_MM * 72.0 / 25.4;
        margin(me, cx, &k, g, down, pt);
        return true;
    }
    let drag = |grab, at| Some(Drag { grab, down, at, off: false, moved: false });
    me.rule_drag = match hit {
        Some(g) => {
            let own = match g {
                Grab::From => r.text.0,
                Grab::To => r.text.1,
                Grab::First => k.marks.first,
                Grab::Left => k.marks.left,
                Grab::Right => k.marks.right,
                Grab::Tab(i) => k.marks.tabs[i].0,
            };
            drag(g, own)
        }
        // A new tab stop, where the lines are.
        None if !down && at > k.marks.start && at < k.marks.end => {
            let g = Grab::Tab(k.marks.tabs.len());
            drag(g, r.moved(g, at, m, cx.modifiers().0))
        }
        None => None,
    };
    mark(me, cx);
    true
}

pub fn drag(me: &mut Word, cx: &mut Cx<Word>, x: f32, y: f32) {
    let (Some(k), Some(mut d)) = (me.rule.clone(), me.rule_drag) else { return };
    let (r, m) = if d.down { (&k.down, None) } else { (&k.across, Some(&k.marks)) };
    let at = r.moved(d.grab, r.at(x, y), m, cx.modifiers().0);
    let off = matches!(d.grab, Grab::Tab(_)) && r.off(x, y);
    if at == d.at && off == d.off {
        return;
    }
    mark(me, cx);
    (d.at, d.off, d.moved) = (at, off, true);
    me.rule_drag = Some(d);
    mark(me, cx);
}

fn margin(me: &mut Word, cx: &mut Cx<Word>, k: &Rule, g: Grab, down: bool, v: f32) {
    let side = match (down, (g == Grab::From) != (k.mirrored && !down)) {
        (true, true) => "top",
        (true, false) => "bottom",
        (false, true) => "left",
        (false, false) => "right",
    };
    me.run(cx, "layout.margins", json!({ side: v.max(0.0) }));
    me.relayout(cx);
}

fn stop(t: &TabStop, pos: f32, align: TabAlign) -> Value {
    let a = match align {
        TabAlign::Center => "center",
        TabAlign::Right => "right",
        TabAlign::Decimal => "decimal",
        _ => "left",
    };
    let l = match t.leader {
        TabLeader::Dot => "dot",
        TabLeader::Hyphen => "hyphen",
        TabLeader::Underscore => "underscore",
        TabLeader::MiddleDot => "middleDot",
        TabLeader::None => "none",
    };
    json!({"pos": pos, "align": a, "leader": l})
}

/// The marker was let go: the document follows.
pub fn release(me: &mut Word, cx: &mut Cx<Word>) {
    mark(me, cx);
    let (Some(k), Some(d)) = (me.rule.clone(), me.rule_drag.take()) else { return };
    let m = &k.marks;
    let from = |at: f32| if m.rtl { m.end - at } else { at - m.start };
    match d.grab {
        Grab::Tab(i) => {
            let pos = from(d.at);
            let old = k.tabs.get(i);
            let p = match old {
                None if d.off => return,
                None => json!({"set": [{"pos": pos, "align": "left"}]}),
                Some(t) if d.off => json!({"clear": [t.pos]}),
                Some(t) if d.moved => json!({"clear": [t.pos], "set": [stop(t, pos, t.align)]}),
                // A click: the next kind of stop.
                Some(t) => {
                    let next = match t.align {
                        TabAlign::Left => TabAlign::Center,
                        TabAlign::Center => TabAlign::Right,
                        TabAlign::Right => TabAlign::Decimal,
                        _ => TabAlign::Left,
                    };
                    json!({"set": [stop(t, t.pos, next)]})
                }
            };
            me.run_quiet(cx, "para.tabs", p);
        }
        _ if !d.moved => {}
        Grab::From => margin(me, cx, &k, d.grab, d.down, d.at - if d.down { 0.0 } else { k.gutter }),
        Grab::To => margin(me, cx, &k, d.grab, d.down, if d.down { k.down.page } else { k.across.page } - d.at),
        Grab::First => drop(me.run_quiet(cx, "para.indents", json!({"firstLine": from(d.at) - from(m.left)}))),
        Grab::Left => drop(me.run_quiet(cx, "para.indents", json!({"left": from(d.at)}))),
        Grab::Right => drop(me.run_quiet(cx, "para.indents", json!({"right": m.end - m.start - from(d.at)}))),
    }
}
