//! Pointer and keys on the grid, editing a cell, the menus, and the `debug ...`
//! messages headless tests send.

use std::path::Path;

use lite_calc_core::engine::{self, col_name, parse_col, parse_range, parse_ref, Pos, Value};
use lite_calc_core::extras::{self, Alert};
use lite_calc_core::locale::{from_tsv, to_tsv};
use lite_calc_core::numfmt::NumFormat;
use lite_calc_core::workbook::{self, CellFormat, Chart, FilterCol, FormatPatch, Freeze};
use lite_calc_core::xlsx;
use lite_office::files;
use lite_ui::app::{Cx, Pointer, BTN_LEFT, BTN_RIGHT};
use lite_ui::autocomplete::{AcKey, Suggestion};
use lite_ui::button::ButtonKind;
use lite_ui::field::{FieldEvent, TextField};
use lite_ui::filechooser::Options;
use lite_ui::grid::{Block, Hit as At};
use lite_ui::keys::code;
use lite_ui::menu::{Entry, Item};
use lite_ui::{i18n, inside, Key};

use crate::doc::{block_name, corners, key as key_of, Format};
use crate::view::{self, Hit};
use crate::{t, tag, Act, Calc, Drag, Edit, Event as Ev, Next, APP, STORE};

/// Cells copied here: they keep formulas and formats when pasted here.
pub struct Copied {
    text: String,
    from: (usize, usize),
    cells: Vec<Vec<(Option<String>, Option<CellFormat>)>>,
}

pub fn hex(s: &str) -> Option<[u8; 3]> {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 || !s.is_ascii() {
        return None;
    }
    let n = u32::from_str_radix(s, 16).ok()?;
    Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

fn css(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn item(id: u32, label: impl Into<String>, icon: &'static str) -> Entry {
    Entry::Item(Item::new(id, label, icon))
}

pub fn event(me: &mut Calc, cx: &mut Cx<Calc>, e: Ev) -> bool {
    match e {
        Ev::Pass => return false,
        Ev::Done => {}
        Ev::Do(a) => act(me, cx, a),
        Ev::Home => go(me, cx, true),
        Ev::Document => go(me, cx, false),
        Ev::Open(p) if me.d.path.as_ref() == Some(&p) => go(me, cx, false),
        Ev::Open(p) => me.leave(cx, Next::Open(p)),
        Ev::Title => documents(me, cx),
        Ev::Status(_) => {}
        Ev::Menu(what, id) => menu(me, cx, what, id),
        Ev::Answer(what, n) => answer(me, cx, what, n),
        Ev::Text(what, s) => text(me, cx, what, s.trim()),
        Ev::Form(tag::PASSWORD, f) => me.unlock(cx, lite_office::crypt::Secret::new(f.value(0).to_string())),
        Ev::Form(..) => {}
        Ev::Color(what, c) => {
            let c = c.map(css);
            let p = if what == tag::INK { FormatPatch { color: Some(c), ..Default::default() } } else { FormatPatch { fill: Some(c), ..Default::default() } };
            format(me, cx, &p);
        }
        Ev::Files(tag::OPEN, p) => {
            if let Some(p) = p.into_iter().next() {
                me.leave(cx, Next::Open(p));
            }
        }
        Ev::Files(_, p) => {
            if let Some(p) = p.into_iter().next() {
                let f = Format::of(&files::ext_of(&p)).unwrap_or(Format::Ods);
                me.save_to(cx, p, f);
            }
        }
        Ev::Cancel(tag::SAVE_AS) => me.next = None,
        Ev::Cancel(tag::PASSWORD) => me.locked = None,
        Ev::Cancel(_) => {}
    }
    true
}

fn format(me: &mut Calc, cx: &mut Cx<Calc>, p: &FormatPatch) {
    let b = clip(me, me.sel());
    if (b.r1 - b.r0 + 1) * (b.c1 - b.c0 + 1) > workbook::MAX_CELLS {
        return me.sh.say(cx, t("plugin.calc.toast.rangeTooLarge"), true);
    }
    me.d.format(b, p);
    // Bigger letters need higher rows.
    me.changed(cx, p.size.is_some() || p.clear);
}

/// Whole columns and rows end at the last cell that holds something.
fn clip(me: &Calc, b: Block) -> Block {
    let s = me.d.sheet();
    let (rows, cols) = s.used_extent();
    let mut b = b;
    if b.r0 == 0 && b.r1 + 1 == s.rows as usize {
        b.r1 = b.r1.min((rows as usize).max(DEFAULT_ROWS) - 1);
    }
    if b.c0 == 0 && b.c1 + 1 == s.cols as usize {
        b.c1 = b.c1.min((cols as usize).max(26) - 1);
    }
    b
}
const DEFAULT_ROWS: usize = workbook::DEFAULT_ROWS as usize;

pub fn act(me: &mut Calc, cx: &mut Cx<Calc>, a: Act) {
    commit(me, cx);
    let l = me.look.clone();
    let flag = |on: bool| Some(!on);
    let mut patch = FormatPatch::default();
    let at = crate::face::anchor(me).unwrap_or_else(|| me.sh.anchor(a));
    let same = |x: &str| Some(if l.align.as_deref() == Some(x) { None } else { Some(x.to_string()) });
    match a {
        Act::Undo | Act::Redo => return step(me, cx, a == Act::Undo),
        Act::Save => return me.save(cx),
        Act::Open => return menu(me, cx, tag::DOCUMENTS, 2),
        Act::Delete => return menu(me, cx, tag::DOCUMENTS, 5),
        Act::Print => {
            if lite_core::print::available() {
                let (wb, floats, title, path, loc) = (me.d.wb.clone(), me.d.floats.clone(), me.title(), me.d.path.clone(), me.d.loc);
                me.busy(cx);
                me.jobs.spawn(move || crate::Answer::Printed(lite_office::shell::print(&title, crate::print::pdf(wb, floats, &title, path.as_deref(), loc))));
            }
            return;
        }
        Act::Export => {
            let rows = vec![item(0, "OpenDocument (.ods)", "ui/calc"), item(1, "Excel (.xlsx)", "ui/calc"), item(2, "CSV", "ui/calc")];
            return me.sh.menu(cx, rows, at, tag::EXPORT);
        }
        Act::New => return me.leave(cx, Next::New),
        Act::Bold => patch.b = flag(l.b),
        Act::Italic => patch.i = flag(l.i),
        Act::Underline => patch.u = flag(l.u),
        Act::Strike => patch.s = flag(l.s),
        Act::Ink => return me.sh.colors(cx, at, t("plugin.calc.format.auto"), t("lite.office.customColor"), l.color.as_deref().and_then(hex), tag::INK),
        Act::Fill => return me.sh.colors(cx, at, t("lite.office.none"), t("lite.office.customColor"), l.fill.as_deref().and_then(hex), tag::FILL),
        Act::Left => patch.align = same("left"),
        Act::Center => patch.align = same("center"),
        Act::Right => patch.align = same("right"),
        Act::Wrap => patch.wrap = flag(l.wrap),
        Act::Size => {
            let own = me.d.wb.font_size();
            let now = l.size.unwrap_or(own);
            let mut sizes: Vec<f32> = [8.0, 9.0, 10.0, 11.0, 12.0, 14.0, 16.0, 18.0, 20.0, 24.0, 28.0, 36.0, 48.0, 72.0].into_iter().chain([own, now]).collect();
            sizes.sort_by(f32::total_cmp);
            sizes.dedup();
            // Quarter points: a whole number for the menu.
            let rows = sizes.iter().map(|s| Entry::Item(Item::new((s * 100.0) as u32, format!("{s}"), "ui/type").checked(*s == now))).collect();
            return me.sh.menu(cx, rows, at, tag::SIZE);
        }
        Act::Clear => patch.clear = true,
        Act::Borders => {
            let rows = ["all", "outer", "inner", "top", "bottom", "left", "right", "thick", "none"].iter().enumerate().map(|(i, k)| item(i as u32, i18n::tn("plugin.calc.border", k), "ui/grid")).collect();
            return me.sh.menu(cx, rows, at, tag::BORDERS);
        }
        Act::Number => {
            let now = l.num.as_ref().map_or("general", |n| n.kind.as_str());
            let mut rows: Vec<Entry> = KINDS.iter().enumerate().map(|(i, k)| Entry::Item(Item::new(i as u32, i18n::tn("plugin.calc.numfmt", k), "ui/calculator").checked(*k == now))).collect();
            rows.push(Entry::Separator);
            rows.push(item(20, t("plugin.calc.numfmt.moreDecimals"), "ui/plus"));
            rows.push(item(21, t("plugin.calc.numfmt.fewerDecimals"), "ui/minus"));
            return me.sh.menu(cx, rows, at, tag::NUMBER);
        }
        Act::Sort => return sort_menu(me, cx, at),
        Act::Filter => {
            let sel = me.sel();
            let b = if sel.is_cell() { me.d.table_around(me.active.0, me.active.1) } else { clip(me, sel) };
            let on = me.d.sheet().filter.is_some();
            if !on && b.r0 == b.r1 {
                return;
            }
            me.d.change(sel, |s| {
                s.unhide_filtered();
                s.filter = if on { None } else { Some(workbook::Filter { range: block_name(b), columns: Default::default() }) };
            });
            return me.changed(cx, true);
        }
        Act::Freeze => {
            let rows = ["topRow", "firstCol", "both", "toCell", "none"].iter().enumerate().map(|(i, k)| item(i as u32, i18n::tn("plugin.calc.freeze", k), if i == 4 { "ui/unlock" } else { "ui/lock" })).collect();
            return me.sh.menu(cx, rows, at, tag::FREEZE);
        }
        Act::Chart => {
            let rows = KINDS_OF_CHART.iter().enumerate().map(|(i, k)| item(i as u32, chart_name(k), "ui/curves")).collect();
            return me.sh.menu(cx, rows, at, tag::CHART);
        }
    }
    format(me, cx, &patch);
}

/// Sorts by the active cell's column, then by the columns picked in the submenu.
fn sort_menu(me: &mut Calc, cx: &mut Cx<Calc>, at: lite_ui::R) {
    let b = sort_block(me);
    me.then.retain(|(c, _)| (b.c0..=b.c1).contains(c) && *c != me.active.1);
    let column = |c: usize| i18n::tf("plugin.calc.sort.column", &[("column", &col_name(c as u32))]);
    let room = ((me.sh.h - 60.0) / 32.0).max(3.0) as usize;
    let more: Vec<Entry> = (b.c0..=b.c1)
        .filter(|c| *c != me.active.1)
        .take(room)
        .map(|c| {
            let k = me.then.iter().position(|x| x.0 == c);
            let head = if me.header_row { me.d.shown(b.r0, c).text.clone() } else { String::new() };
            let name = if head.is_empty() { column(c) } else { format!("{}: {head}", col_name(c as u32)) };
            let icon = if k.is_some_and(|k| me.then[k].1) { "ui/chevron-down" } else { "ui/arrow-up" };
            Entry::Item(Item::new(100 + c as u32, k.map_or(name.clone(), |k| format!("{}. {name}", k + 2)), icon).checked(k.is_some()))
        })
        .collect();
    let mut title = column(me.active.1);
    for (c, down) in &me.then {
        title.push_str(&format!(", {} {}", col_name(*c as u32), if *down { "↓" } else { "↑" }));
    }
    let mut rows = vec![Entry::Heading(title), item(0, t("plugin.calc.sort.asc"), "ui/arrow-up"), item(1, t("plugin.calc.sort.desc"), "ui/chevron-down"), Entry::Separator];
    if !more.is_empty() {
        rows.push(Entry::Submenu(Item::new(3, t("plugin.calc.sort.addKey"), "ui/list"), more));
    }
    rows.push(Entry::Item(Item::new(2, t("plugin.calc.sort.header"), "ui/heading").checked(me.header_row)));
    me.sh.menu(cx, rows, at, tag::SORT);
}

/// What a sort moves: the selection, or the table around the cell.
fn sort_block(me: &Calc) -> Block {
    let sel = me.sel();
    if sel.is_cell() { me.d.table_around(me.active.0, me.active.1) } else { clip(me, sel) }
}

pub(crate) const KINDS: [&str; 8] = ["general", "number", "percent", "currency", "date", "time", "datetime", "text"];
/// LiteAura's Calc has no points and webs.
pub(crate) fn chart_name(k: &str) -> &'static str {
    match k {
        "scatter" => t("lite.office.chart.scatter"),
        "radar" => t("lite.office.chart.radar"),
        k => i18n::tn("plugin.calc.chart.kind", k),
    }
}

pub(crate) const KINDS_OF_CHART: [&str; 7] = ["column", "bar", "line", "area", "pie", "scatter", "radar"];

fn step(me: &mut Calc, cx: &mut Cx<Calc>, back: bool) {
    me.edit = None;
    if let Some(b) = me.d.step(back) {
        (me.anchor, me.active) = ((b.r1, b.c1), (b.r0, b.c0));
        me.chart = None;
        me.relayout(cx);
        me.grid.reveal(b.r0, b.c0);
        me.changed(cx, false);
    }
}

/// The menu of the open document, under its tab.
pub(crate) fn documents(me: &mut Calc, cx: &mut Cx<Calc>) {
    commit(me, cx);
    let file = me.d.path.is_some();
    if me.face.is_some() {
        return crate::face::documents(me, cx);
    }
    let rows = vec![
        Entry::Item(Item::new(3, t("lite.office.save"), "ui/save").disabled(!me.d.dirty())),
        Entry::Item(Item::new(4, t("lite.office.saveAs"), "ui/save")),
        Entry::Item(Item::new(6, format!("{}…", t("plugin.calc.chart.title")), "ui/pencil").disabled(file)),
        Entry::Separator,
        Entry::Item(Item::new(5, t("plugin.calc.toolbar.deleteSheet"), "ui/trash").disabled(!file)),
    ];
    let at = me.sh.lay.title;
    me.sh.menu(cx, rows, at, tag::DOCUMENTS);
}

/// Shows the start page, or the open document.
pub(crate) fn go(me: &mut Calc, cx: &mut Cx<Calc>, home: bool) {
    commit(me, cx);
    me.sh.go(cx, home);
    crate::face::plain(me, cx);
    me.relayout(cx);
}

pub(crate) fn context_menu(me: &mut Calc, cx: &mut Cx<Calc>, at: (f32, f32)) {
    if me.chart.is_some() {
        return chart_menu(me, cx, at);
    }
    let mut rows = Vec::new();
    if me.d.sheet().extras.link(Pos { row: me.active.0 as u32 + 1, col: me.active.1 as u32 }).is_some() {
        rows.extend([item(20, t("lite.office.openLink"), "ui/link"), Entry::Separator]);
    }
    rows.extend([
        item(1, t("lite.office.cut"), "ui/scissors"),
        item(2, t("lite.office.copy"), "ui/copy"),
        item(3, t("lite.office.paste"), "ui/clipboard"),
        item(4, t("plugin.calc.cell.clear"), "ui/eraser"),
        Entry::Separator,
        item(5, t("plugin.calc.sort.asc"), "ui/arrow-up"),
        item(6, t("plugin.calc.sort.desc"), "ui/chevron-down"),
        item(7, t("plugin.calc.chart.add"), "ui/curves"),
    ]);
    me.sh.menu_at(cx, rows, at, tag::CONTEXT);
}

/// The menu of whole rows or columns.
fn head_menu(me: &mut Calc, cx: &mut Cx<Calc>, rows: bool, at: (f32, f32)) {
    let b = me.sel();
    let s = me.d.sheet();
    let gone = if rows { (b.r0..=b.r1).any(|r| me.hidden.contains(&(r as u32 + 1))) } else { s.hidden_cols.range(b.c0 as u32..=b.c1 as u32).next().is_some() };
    let (hide, show) = if rows { ("lite.office.hideRows", "lite.office.showRows") } else { ("lite.office.hideColumns", "lite.office.showColumns") };
    let whole = if rows { b.r1 - b.r0 + 1 >= s.rows as usize } else { b.c1 - b.c0 + 1 >= s.cols as usize };
    let list = vec![
        item(1, t("lite.office.cut"), "ui/scissors"),
        item(2, t("lite.office.copy"), "ui/copy"),
        item(3, t("lite.office.paste"), "ui/clipboard"),
        item(4, t("plugin.calc.cell.clear"), "ui/eraser"),
        Entry::Separator,
        Entry::Item(Item::new(if rows { 10 } else { 12 }, t(hide), "ui/close").disabled(whole)),
        Entry::Item(Item::new(if rows { 11 } else { 13 }, t(show), "ui/eye").disabled(!gone)),
    ];
    me.sh.menu_at(cx, list, at, tag::CONTEXT);
}

/// Hides the rows or columns of the selection, or shows those hidden among them.
fn conceal(me: &mut Calc, cx: &mut Cx<Calc>, rows: bool, hide: bool) {
    let b = me.sel();
    me.d.change(b, |s| {
        let (list, range) = if rows { (&mut s.hidden_rows, b.r0 as u32 + 1..=b.r1 as u32 + 1) } else { (&mut s.hidden_cols, b.c0 as u32..=b.c1 as u32) };
        if hide { list.extend(range) } else { list.retain(|i| !range.contains(i)) }
    });
    me.relayout(cx);
    me.changed(cx, false);
}

fn chart_menu(me: &mut Calc, cx: &mut Cx<Calc>, at: (f32, f32)) {
    let Some(ch) = me.chart.and_then(|i| me.d.sheet().charts.get(i)).cloned() else { return };
    let kinds = KINDS_OF_CHART.iter().enumerate().map(|(i, k)| Entry::Item(Item::new(40 + i as u32, chart_name(k), "ui/curves").checked(ch.kind == *k))).collect();
    let rows = vec![
        Entry::Submenu(Item::new(0, t("plugin.calc.chart.type"), "ui/curves"), kinds),
        item(30, format!("{}…", t("plugin.calc.chart.title")), "ui/pencil"),
        item(31, format!("{}…", t("plugin.calc.chart.range")), "ui/grid"),
        Entry::Item(Item::new(32, t("plugin.calc.chart.header"), "ui/heading").checked(ch.header)),
        Entry::Item(Item::new(33, t("plugin.calc.chart.labels"), "ui/list").checked(ch.labels)),
        Entry::Separator,
        item(34, t("plugin.calc.chart.delete"), "ui/trash"),
    ];
    me.sh.menu_at(cx, rows, at, tag::CONTEXT);
}

fn tab_menu(me: &mut Calc, cx: &mut Cx<Calc>, i: usize, at: (f32, f32)) {
    me.about = i;
    let n = me.d.wb.sheets.len();
    let rows = vec![
        item(0, t("plugin.calc.tabs.rename"), "ui/pencil"),
        item(1, t("plugin.calc.tabs.duplicate"), "ui/copy"),
        Entry::Item(Item::new(2, t("plugin.calc.tabs.moveLeft"), "ui/chevron-left").disabled(i == 0)),
        Entry::Item(Item::new(3, t("plugin.calc.tabs.moveRight"), "ui/chevron-right").disabled(i + 1 >= n)),
        Entry::Separator,
        Entry::Item(Item::new(4, t("plugin.calc.tabs.delete"), "ui/trash").disabled(n < 2)),
    ];
    me.sh.menu_at(cx, rows, at, tag::TAB);
}

/// The values of a filtered column, sorted: each with the text it shows and whether its rows
/// do.
pub(crate) fn filter_values(me: &Calc, c: usize) -> Vec<(String, String, bool)> {
    let Some((a, b)) = me.d.sheet().filter.as_ref().and_then(|f| parse_range(&f.range, me.d.sheet().rows)) else { return Vec::new() };
    values_of(me, (a, b), c)
}

/// The same for column `c` of a table that may have no filter.
pub(crate) fn values_of(me: &Calc, (a, b): (Pos, Pos), c: usize) -> Vec<(String, String, bool)> {
    let chosen = me.d.sheet().filter.as_ref().and_then(|f| f.columns.get(&col_name(c as u32))).and_then(|x| x.values.clone());
    let mut v: Vec<(Option<f64>, String, String, String)> = (a.row as usize..b.row as usize)
        .map(|r| {
            let v = me.d.value(r, c);
            let number = if let Some(Value::Number(n)) = v { Some(*n) } else { None };
            let text = me.d.text(me.d.wb.active, &key_of(r, c));
            (number, if number.is_none() { text.to_lowercase() } else { String::new() }, workbook::filter_text(v), text)
        })
        .collect();
    // Numbers and dates by what they are, then the texts.
    v.sort_by(|x, y| match (x.0, y.0) {
        (Some(a), Some(b)) => a.total_cmp(&b),
        (a, b) => b.is_some().cmp(&a.is_some()).then_with(|| x.1.cmp(&y.1)),
    });
    v.dedup_by(|x, y| x.2 == y.2);
    v.into_iter().map(|(_, _, s, text)| { let on = chosen.as_ref().is_none_or(|x| x.contains(&s)); (s, text, on) }).collect()
}

pub(crate) fn filter_menu(me: &mut Calc, cx: &mut Cx<Calc>, c: usize) {
    me.about = c;
    let col = me.d.sheet().filter.as_ref().and_then(|f| f.columns.get(&col_name(c as u32))).cloned().unwrap_or_default();
    let mut rows = vec![
        item(0, t("plugin.calc.sort.asc"), "ui/arrow-up"),
        item(1, t("plugin.calc.sort.desc"), "ui/chevron-down"),
        Entry::Item(Item::new(2, format!("{}…", t("plugin.calc.filter.condition")), "ui/filter").checked(col.condition.is_some())),
        Entry::Item(Item::new(3, t("plugin.calc.filter.clear"), "ui/close").disabled(col == FilterCol::default())),
        item(4, t("plugin.calc.filter.remove"), "ui/trash"),
        Entry::Separator,
    ];
    for (i, (_, s, on)) in filter_values(me, c).into_iter().enumerate() {
        let label = if s.is_empty() { t("plugin.calc.filter.blank").to_string() } else { s };
        rows.push(Entry::Item(Item::new(100 + i as u32, label, "ui/check").checked(on)));
    }
    let r = view::filter_head(me).map(|(r, ..)| view::filter_button(me.grid.cell(r, c))).unwrap_or_default();
    let r = crate::face::anchor(me).unwrap_or(r);
    me.sh.menu(cx, rows, r, tag::FILTER);
}

pub(crate) fn filter_change(me: &mut Calc, cx: &mut Cx<Calc>, f: impl FnOnce(&mut FilterCol)) {
    let (k, sel) = (col_name(me.about as u32), me.sel());
    me.d.change(sel, |s| {
        s.unhide_filtered();
        if let Some(fl) = &mut s.filter {
            let mut c = fl.columns.remove(&k).unwrap_or_default();
            f(&mut c);
            if c != FilterCol::default() {
                fl.columns.insert(k, c);
            }
        }
    });
    me.changed(cx, true);
}

/// Sorts the selection, or the table around the cell, by column `c`, then by those in
/// `then` (and whether down).
pub(crate) fn sort(me: &mut Calc, cx: &mut Cx<Calc>, c: usize, up: bool, then: &[(usize, bool)], header: bool) {
    let sel = me.sel();
    let b = sort_block(me);
    let keys: Vec<(u32, bool)> = std::iter::once((c as u32, !up)).chain(then.iter().map(|(c, down)| (*c as u32, *down))).collect();
    let (lo, hi) = corners(b);
    let i = me.d.wb.active;
    let values = me.d.values[i].clone();
    if me.d.book(sel, |w| workbook::sort_range(&mut w.sheets[i], &values, lo, hi, &keys, header)).is_err() {
        me.sh.say(cx, t("plugin.calc.toast.sortFailed"), true);
    }
    me.changed(cx, true);
}

pub(crate) fn menu(me: &mut Calc, cx: &mut Cx<Calc>, what: u32, id: u32) {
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
            4 => me.save_as(cx, me.d.format),
            5 => {
                let q = i18n::tf("plugin.calc.dialog.delete", &[("title", &me.title())]);
                me.sh.ask(cx, &q, "", &[(t("plugin.calc.toolbar.deleteSheet"), ButtonKind::Danger), (t("lite.office.cancel"), ButtonKind::Ghost)], tag::DELETE);
            }
            6 => {
                let title = me.title();
                me.sh.prompt(cx, t("plugin.calc.chart.title"), &title, t("lite.office.ok"), t("lite.office.cancel"), tag::TITLE);
            }
            // The rest is in the menu of a board only.
            7 => go(me, cx, true),
            8 => act(me, cx, Act::Print),
            20..=22 => me.save_as(cx, [Format::Ods, Format::Xlsx, Format::Csv][id as usize - 20]),
            n if n >= 100 => {
                if let Some(r) = STORE.recent().get(n as usize - 100) {
                    event(me, cx, Ev::Open(r.path.clone()));
                }
            }
            _ => {}
        },
        tag::EXPORT => me.save_as(cx, [Format::Ods, Format::Xlsx, Format::Csv][id as usize % 3]),
        tag::INK => me.sh.prompt(cx, t("lite.office.colorCode"), "#", t("lite.office.ok"), t("lite.office.cancel"), tag::INK_CODE),
        tag::FILL => me.sh.prompt(cx, t("lite.office.colorCode"), "#", t("lite.office.ok"), t("lite.office.cancel"), tag::FILL_CODE),
        tag::BORDERS => {
            let (mode, style) = [("all", "thin"), ("outer", "thin"), ("inner", "thin"), ("top", "thin"), ("bottom", "thin"), ("left", "thin"), ("right", "thin"), ("outer", "thick"), ("none", "thin")][id as usize % 9];
            format(me, cx, &FormatPatch { border: Some((mode.into(), style.into())), ..Default::default() });
        }
        tag::NUMBER => {
            let num = if id >= 20 {
                let n = me.look.num.clone().unwrap_or(NumFormat { kind: "number".into(), ..Default::default() });
                Some(n.with_decimals(id == 20))
            } else {
                let k = KINDS[id as usize % KINDS.len()];
                (k != "general").then(|| NumFormat { kind: k.into(), thousands: matches!(k, "number" | "currency"), ..Default::default() })
            };
            format(me, cx, &FormatPatch { num: Some(num), ..Default::default() });
        }
        tag::SIZE => {
            let size = id as f32 / 100.0;
            format(me, cx, &FormatPatch { size: Some((size != me.d.wb.font_size()).then_some(size)), ..Default::default() });
        }
        tag::SORT => {
            if id == 2 {
                me.header_row = !me.header_row;
                return act(me, cx, Act::Sort);
            }
            if id >= 100 {
                // In, the other way round, out.
                let c = id as usize - 100;
                match me.then.iter().position(|x| x.0 == c) {
                    None => me.then.push((c, false)),
                    Some(k) if !me.then[k].1 => me.then[k].1 = true,
                    Some(k) => drop(me.then.remove(k)),
                }
                return act(me, cx, Act::Sort);
            }
            let (c, h, then) = (me.active.1, me.header_row, std::mem::take(&mut me.then));
            sort(me, cx, c, id == 0, &then, h);
        }
        tag::FREEZE => {
            let (r, c) = (me.active.0 as u32, me.active.1 as u32);
            let f = [(1, 0), (0, 1), (1, 1), (r, c), (0, 0)][id as usize % 5];
            let sel = me.sel();
            me.d.change(sel, |s| s.freeze = Freeze { rows: f.0, cols: f.1 });
            me.changed(cx, true);
        }
        tag::CHART => add_chart(me, cx, KINDS_OF_CHART[id as usize % KINDS_OF_CHART.len()]),
        tag::FILTER => match id {
            0 | 1 => {
                let Some((a, b)) = me.d.sheet().filter.as_ref().and_then(|f| parse_range(&f.range, me.d.sheet().rows)) else { return };
                let was = (me.anchor, me.active);
                me.anchor = (a.row as usize - 1, a.col as usize);
                me.active = (b.row as usize - 1, b.col as usize);
                let c = me.about;
                sort(me, cx, c, id == 0, &[], true);
                (me.anchor, me.active) = was;
                me.changed(cx, false);
            }
            2 => {
                let now = me.d.sheet().filter.as_ref().and_then(|f| f.columns.get(&col_name(me.about as u32))?.condition.clone()).unwrap_or_default();
                me.sh.prompt(cx, t("plugin.calc.filter.conditionHint"), &now, t("lite.office.ok"), t("lite.office.cancel"), tag::CONDITION);
            }
            3 => filter_change(me, cx, |c| *c = FilterCol::default()),
            4 => {
                let sel = me.sel();
                me.d.change(sel, |s| {
                    s.unhide_filtered();
                    s.filter = None;
                });
                me.changed(cx, true);
            }
            n => {
                let mut v = filter_values(me, me.about);
                if let Some(x) = v.get_mut(n as usize - 100) {
                    x.2 = !x.2;
                }
                let all = v.iter().all(|x| x.2);
                filter_change(me, cx, |c| c.values = if all { None } else { Some(v.into_iter().filter(|x| x.2).map(|x| x.0).collect()) });
                let c = me.about;
                filter_menu(me, cx, c);
            }
        },
        tag::TAB => {
            let (i, sel) = (me.about, me.sel());
            match id {
                0 => {
                    let now = me.d.wb.sheets[i].name.clone();
                    return me.sh.prompt(cx, t("plugin.calc.tabs.renamePrompt"), &now, t("lite.office.ok"), t("lite.office.cancel"), tag::RENAME);
                }
                4 => {
                    let q = i18n::tf("plugin.calc.tabs.deleteConfirm", &[("name", &me.d.wb.sheets[i].name)]);
                    return me.sh.ask(cx, t("plugin.calc.tabs.delete"), &q, &[(t("plugin.calc.tabs.delete"), ButtonKind::Danger), (t("lite.office.cancel"), ButtonKind::Ghost)], tag::DELETE_SHEET);
                }
                _ => {}
            }
            let _ = me.d.book(sel, |w| {
                let to = match id {
                    1 => w.duplicate_sheet(i, None)?,
                    2 => w.move_sheet(i, i.saturating_sub(1))?,
                    _ => w.move_sheet(i, i + 1)?,
                };
                w.active = to;
                Ok(())
            });
            me.relayout(cx);
        }
        tag::ZOOM => me.set_zoom(cx, id as f32 / 100.0),
        tag::CONTEXT => match id {
            1 => cut(me, cx),
            2 => copy(me),
            3 => paste(me, cx),
            4 => clear(me, cx),
            5 | 6 => {
                let (c, h) = (me.active.1, me.header_row);
                sort(me, cx, c, id == 5, &[], h);
            }
            7 => add_chart(me, cx, "column"),
            20 => follow(me, cx, me.active),
            10..=13 => conceal(me, cx, id < 12, id % 2 == 0),
            30 | 31 => {
                let Some(ch) = me.chart.and_then(|i| me.d.sheet().charts.get(i)) else { return };
                let (label, now, tag) = if id == 30 { ("plugin.calc.chart.title", ch.title.clone(), tag::CHART_TITLE) } else { ("plugin.calc.chart.range", ch.cells(), tag::CHART_RANGE) };
                me.sh.prompt(cx, t(label), &now, t("lite.office.ok"), t("lite.office.cancel"), tag);
            }
            32 => chart_change(me, cx, |c| c.header = !c.header),
            33 => chart_change(me, cx, |c| c.labels = !c.labels),
            34 => delete_chart(me, cx),
            n if n >= 40 => chart_change(me, cx, |c| c.kind = KINDS_OF_CHART[n as usize - 40].into()),
            _ => {}
        },
        _ => {}
    }
}

pub(crate) fn chart_change(me: &mut Calc, cx: &mut Cx<Calc>, f: impl FnOnce(&mut Chart)) {
    let Some(i) = me.chart else { return };
    let sel = me.sel();
    me.d.change(sel, |s| {
        if let Some(c) = s.charts.get_mut(i) {
            f(c);
            workbook::sanitize_chart(c);
        }
    });
    me.changed(cx, false);
}

pub(crate) fn delete_chart(me: &mut Calc, cx: &mut Cx<Calc>) {
    if let Some(i) = me.chart.take() {
        let sel = me.sel();
        me.d.change(sel, |s| drop((i < s.charts.len()).then(|| s.charts.remove(i))));
        me.changed(cx, false);
    }
}

pub(crate) fn add_chart(me: &mut Calc, cx: &mut Cx<Calc>, kind: &str) {
    let sel = me.sel();
    let b = if sel.is_cell() { me.d.table_around(me.active.0, me.active.1) } else { clip(me, sel) };
    // Beside the numbers, or under them when there is no room.
    let ch = Chart { id: workbook::new_chart_id(), kind: kind.into(), range: block_name(b), anchor: key_of(b.r0, (b.c1 + 2).min(me.d.sheet().cols as usize - 1)), width: 440, height: 280, ..Default::default() };
    me.d.change(sel, |s| {
        if s.charts.len() < workbook::MAX_CHARTS {
            s.charts.push(ch);
        }
    });
    me.chart = Some(me.d.sheet().charts.len().saturating_sub(1));
    me.changed(cx, false);
}

fn text(me: &mut Calc, cx: &mut Cx<Calc>, what: u32, s: &str) {
    let sel = me.sel();
    match what {
        tag::INK_CODE | tag::FILL_CODE => {
            if let Some(c) = hex(s) {
                event(me, cx, Ev::Color(if what == tag::INK_CODE { tag::INK } else { tag::FILL }, Some(c)));
            }
        }
        tag::RENAME => {
            let i = me.about;
            if me.d.book(sel, |w| w.rename_sheet(i, s)).is_err() {
                me.sh.say(cx, t("plugin.calc.toast.badSheetName"), true);
            }
            me.relayout(cx);
        }
        tag::CONDITION => filter_change(me, cx, |c| (c.condition, c.second) = ((!s.is_empty()).then(|| s.to_string()), None)),
        tag::CHART_TITLE => chart_change(me, cx, |c| c.title = s.into()),
        tag::CHART_RANGE => {
            let own = me.d.sheet().name.clone();
            let (sheet, range) = workbook::split_sheet(s);
            let known = sheet.is_none_or(|n| me.d.wb.sheets.iter().any(|s| s.name.eq_ignore_ascii_case(&n)));
            if known && parse_range(range, me.d.sheet().rows).is_some() {
                chart_change(me, cx, |c| c.set_cells(s, &own));
            }
        }
        tag::TITLE if !s.is_empty() => {
            me.d.title = s.into();
            me.sync(cx);
        }
        _ => {}
    }
}

fn answer(me: &mut Calc, cx: &mut Cx<Calc>, what: u32, n: usize) {
    match (what, n) {
        (tag::CHANGED, 0) => me.save(cx),
        (tag::CHANGED, 1) => {
            if let Some(n) = me.next.take() {
                me.go(cx, n);
            }
        }
        (tag::LOST | tag::DISK, 0) => {
            me.pending = None;
            me.save_as(cx, me.d.format);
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
                    Err(e) => me.sh.say(cx, format!("{}: {e}", t("plugin.calc.toast.deleteFailed")), true),
                }
            }
        }
        // Not that value after all.
        (tag::CHECK, 1) => step(me, cx, true),
        (tag::DELETE_SHEET, 0) => {
            let (i, sel) = (me.about, me.sel());
            let _ = me.d.book(sel, |w| w.delete_sheet(i));
            me.relayout(cx);
        }
        _ => {}
    }
}

// ---------- Editing a cell ----------

/// Opens the active cell for editing, with `with` in place of what it holds.
fn edit(me: &mut Calc, cx: &mut Cx<Calc>, with: Option<char>, in_bar: bool) {
    let (r, c) = me.active;
    let now = match with {
        Some(ch) => ch.to_string(),
        None => me.d.loc.editable(me.d.raw(r, c), me.d.value(r, c), me.look.num.as_ref()),
    };
    let mut field = TextField::new(&now);
    field.focused = true;
    field.set_cursor(now.chars().count());
    me.grid.reveal(r, c);
    me.edit = Some(Edit { at: (r, c), field, in_bar, quick: with.is_some(), pick: None });
    view::place(me);
    cx.mark_area(me.sh.id, me.lay_grid);
    cx.mark_area(me.sh.id, me.lay_bar);
}

/// Takes the edit into the cell; false when the cell does not take it.
pub fn commit(me: &mut Calc, cx: &mut Cx<Calc>) -> bool {
    let Some(e) = me.edit.take() else { return true };
    close_hints(me, cx);
    let (r, c) = e.at;
    let num = me.d.look(r, c).num;
    let v = me.d.loc.stored_as(e.field.text(), num.as_ref());
    view::place(me);
    cx.mark_area(me.sh.id, me.lay_bar);
    put(me, cx, (r, c), v)
}

/// Writes `v` in a cell, when the cell takes it. False when it stays as it was.
fn put(me: &mut Calc, cx: &mut Cx<Calc>, (r, c): (usize, usize), v: String) -> bool {
    let p = Pos { row: r as u32 + 1, col: c as u32 };
    let said = me.d.sheet().extras.check(p).and_then(|k| Some((k.alert?, k.error.clone())));
    let said = said.filter(|_| me.d.raw(r, c) != v && !extras::takes(&me.d.wb, &me.d.values, me.d.wb.active, p, &v));
    if !matches!(said, Some((Alert::Stop, _))) {
        if me.d.set_cells(vec![(r, c, Some(v))], Block { r0: r, c0: c, r1: r, c1: c }) {
            me.changed(cx, false);
        } else {
            cx.mark_area(me.sh.id, me.lay_grid);
        }
    }
    let Some((alert, (title, body))) = said else { return true };
    cx.mark_area(me.sh.id, me.lay_grid);
    let body = if body.is_empty() { t("lite.office.notAllowed").to_string() } else { body };
    if alert == Alert::Warning {
        // It is there: leave it, or take it out again.
        let title = if title.is_empty() { t("lite.office.notAllowed").to_string() } else { title };
        me.sh.ask(cx, &title, if body == title { "" } else { &body }, &[(t("lite.office.ok"), ButtonKind::Primary), (t("lite.office.cancel"), ButtonKind::Ghost)], tag::CHECK);
    } else {
        me.sh.say(cx, if title.is_empty() { body } else { format!("{title}: {body}") }, alert == Alert::Stop);
    }
    alert != Alert::Stop
}

/// Opens the list of what the active cell takes, under it.
fn list(me: &mut Calc, cx: &mut Cx<Calc>) {
    let (r, c) = me.active;
    let i = me.d.wb.active;
    let all = extras::choices(&me.d.wb, &me.d.values, i, Pos { row: r as u32 + 1, col: c as u32 });
    let now = me.d.raw(r, c).to_string();
    let mut picks = Vec::with_capacity(all.len());
    let mut rows = Vec::with_capacity(all.len());
    for (v, from) in all {
        // As it is typed where it comes from; what a formula there gives.
        let raw = from.as_ref().and_then(|(s, k)| me.d.wb.sheets[*s].cells.get(k)).filter(|raw| !raw.trim_start().starts_with('=')).cloned();
        let shown = match (&from, &v) {
            (Some((s, k)), _) => me.d.text(*s, k),
            (None, Value::Number(n)) => me.d.loc.number(*n),
            (None, v) => v.to_text(),
        };
        rows.push(Suggestion { title: shown, ..Default::default() });
        picks.push(raw.unwrap_or_else(|| xlsx::value_text(&v)));
    }
    if picks.is_empty() {
        return;
    }
    me.grid.reveal(r, c);
    me.hints.set(rows);
    me.hints.active = picks.iter().position(|p| *p == now).unwrap_or(0);
    me.hints.place(&me.sh.text, me.grid.whole(r, c), (me.sh.w, me.lay_grid.1 + me.lay_grid.3));
    me.hint.2 = true;
    me.picks = Some(picks);
    cx.mark_area(me.sh.id, me.hints.area());
    cx.mark_area(me.sh.id, me.lay_grid);
}

/// Goes where the link in a cell leads.
fn follow(me: &mut Calc, cx: &mut Cx<Calc>, (r, c): (usize, usize)) {
    let Some(target) = me.d.sheet().extras.link(Pos { row: r as u32 + 1, col: c as u32 }).map(|l| l.target.clone()) else { return };
    let went = match target.strip_prefix('#') {
        Some(place) => extras::place(&me.d.wb, me.d.wb.active, place).map(|(s, a, b)| {
            if s != me.d.wb.active {
                me.show_sheet(cx, s);
            }
            me.select(cx, (b.row as usize - 1, b.col as usize), (a.row as usize - 1, a.col as usize), true);
        }).is_some(),
        None => files::open_link(&target, me.d.path.as_deref()),
    };
    if !went {
        me.sh.say(cx, t("lite.office.linkFailed"), true);
    }
}

fn cancel(me: &mut Calc, cx: &mut Cx<Calc>) {
    me.edit = None;
    close_hints(me, cx);
    view::place(me);
    cx.mark_area(me.sh.id, me.lay_grid);
    cx.mark_area(me.sh.id, me.lay_bar);
}

fn close_hints(me: &mut Calc, cx: &mut Cx<Calc>) {
    if me.hints.is_open() {
        cx.mark_area(me.sh.id, me.hints.area());
    }
    me.hints.close();
    me.picks = None;
}

/// What the word before the cursor of a formula could become.
fn hint(me: &mut Calc, cx: &mut Cx<Calc>) {
    let Some(e) = &me.edit else { return close_hints(me, cx) };
    let list = word_at(e.field.text(), e.field.cursor()).map(|(a, b, w)| {
        me.hint = (a, b, false);
        let own = me.d.wb.names.iter().map(|n| n.name.as_str()).chain(me.d.wb.tables.iter().map(|t| t.name.as_str()));
        let up = w.to_uppercase();
        let mut v: Vec<&str> = engine::FUNCTIONS.iter().copied().chain(own).filter(|n| n.to_uppercase().starts_with(&up)).take(60).collect();
        // Nothing to add to a name that is there already.
        if v.len() == 1 && v[0].eq_ignore_ascii_case(&w) {
            v.clear();
        }
        v.into_iter().map(|n| Suggestion { title: n.into(), ..Default::default() }).collect::<Vec<_>>()
    });
    let in_bar = e.in_bar;
    close_hints(me, cx);
    let Some(list) = list.filter(|l| !l.is_empty()) else { return };
    let under = if in_bar { me.parts.iter().find(|p| p.1 == Hit::Formula).map(|p| p.0) } else { view::edit_rect(me) };
    let mut under = under.unwrap_or(me.lay_bar);
    under.2 = under.2.min(260.0);
    me.hints.set(list);
    me.hints.place(&me.sh.text, under, (me.sh.w, me.lay_grid.1 + me.lay_grid.3));
    cx.mark_area(me.sh.id, me.hints.area());
}

/// The word a formula's cursor stands after: where it begins and ends, and it.
fn word_at(s: &str, cursor: usize) -> Option<(usize, usize, String)> {
    let s: Vec<char> = s.chars().take(cursor).collect();
    let of_word = |c: &char| c.is_alphanumeric() || matches!(c, '_' | '.');
    let a = s.iter().rposition(|c| !of_word(c))? + 1;
    let quoted = |q: char| s[..a].iter().filter(|c| **c == q).count() % 2 == 1;
    let w: String = s[a..].iter().collect();
    // A word after `!` or `[` belongs to a sheet or a table.
    (s[0] == '=' && w.starts_with(|c: char| c.is_alphabetic() || c == '_') && !quoted('"') && !quoted('\'') && !matches!(s[a - 1], '!' | '[' | '$')).then_some((a, cursor.min(s.len()), w))
}

/// Takes the hint or the value at `i`.
fn choose(me: &mut Calc, cx: &mut Cx<Calc>, i: usize) {
    let name = me.hints.items.get(i).map(|s| s.title.clone());
    match (me.picks.take(), name) {
        (Some(mut picks), Some(_)) => {
            close_hints(me, cx);
            put(me, cx, me.active, picks.swap_remove(i));
        }
        (None, Some(n)) => take_hint(me, cx, &n),
        _ => close_hints(me, cx),
    }
}

/// Writes `name` in place of the word: a function with its bracket.
fn take_hint(me: &mut Calc, cx: &mut Cx<Calc>, name: &str) {
    let (a, b, _) = me.hint;
    let function = engine::FUNCTIONS.contains(&name);
    if let Some(e) = &mut me.edit {
        let s: Vec<char> = e.field.text().chars().collect();
        let open = function && s.get(b) != Some(&'(');
        let new: Vec<char> = name.chars().chain(open.then_some('(')).collect();
        let out: String = s[..a].iter().chain(&new).chain(&s[b.min(s.len())..]).collect();
        e.field.set(&out);
        e.field.set_cursor(a + new.len() + usize::from(function && !open));
        e.pick = None;
    }
    close_hints(me, cx);
    cx.mark_area(me.sh.id, me.lay_grid);
    cx.mark_area(me.sh.id, me.lay_bar);
}

/// Whether a reference may follow what is typed: a click on a cell then writes it.
fn wants_ref(e: &Edit) -> bool {
    let s: Vec<char> = e.field.text().chars().take(e.field.cursor()).collect();
    s.first() == Some(&'=') && (e.pick.is_some() || s.last().is_some_and(|c| "=+-*/^&(<>;,: ".contains(*c)))
}

/// Writes the block from the pick's first cell to `to` into the formula.
fn pick(me: &mut Calc, cx: &mut Cx<Calc>, to: (usize, usize)) {
    let Some(e) = &mut me.edit else { return };
    let s: Vec<char> = e.field.text().chars().collect();
    let (a, b, first) = e.pick.unwrap_or_else(|| { let c = e.field.cursor(); (c, c, to) });
    let name: Vec<char> = block_name(Block::of(first, to)).chars().collect();
    let out: String = s[..a].iter().chain(&name).chain(&s[b.min(s.len())..]).collect();
    e.field.set(&out);
    e.field.set_cursor(a + name.len());
    e.pick = Some((a, a + name.len(), first));
    e.quick = false;
    cx.mark_area(me.sh.id, me.lay_grid);
    cx.mark_area(me.sh.id, me.lay_bar);
}

fn clear(me: &mut Calc, cx: &mut Cx<Calc>) {
    let b = clip(me, me.sel());
    let cells = blocks(b).map(|(r, c)| (r, c, None)).collect();
    if me.d.set_cells(cells, b) {
        me.changed(cx, false);
    }
}

fn blocks(b: Block) -> impl Iterator<Item = (usize, usize)> {
    (b.r0..=b.r1).flat_map(move |r| (b.c0..=b.c1).map(move |c| (r, c)))
}

// ---------- Clipboard ----------

fn copy(me: &mut Calc) {
    let b = clip(me, me.sel());
    let rows: Vec<Vec<String>> = (b.r0..=b.r1).filter(|r| !me.hidden.contains(&(*r as u32 + 1))).map(|r| (b.c0..=b.c1).map(|c| me.d.shown(r, c).text.clone()).collect()).collect();
    let text = to_tsv(&rows);
    let s = me.d.sheet();
    let cells = (b.r0..=b.r1).filter(|r| !me.hidden.contains(&(*r as u32 + 1))).map(|r| (b.c0..=b.c1).map(|c| { let k = key_of(r, c); (s.cells.get(&k).cloned(), s.look(&k).cloned()) }).collect()).collect();
    me.copied = Some(Copied { text: text.clone(), from: (b.r0, b.c0), cells });
    if let Some(c) = &mut me.sh.clip {
        c.set(text);
    }
}

fn cut(me: &mut Calc, cx: &mut Cx<Calc>) {
    copy(me);
    clear(me, cx);
}

fn paste(me: &mut Calc, cx: &mut Cx<Calc>) {
    match me.sh.clip.as_mut() {
        Some(c) => {
            if let Some(s) = c.request() {
                pasted(me, cx, s);
            }
        }
        // No clipboard to ask: what was copied here.
        None => {
            if let Some(s) = me.copied.as_ref().map(|c| c.text.clone()) {
                pasted(me, cx, s);
            }
        }
    }
}

/// Text from the clipboard: into the cell being edited, or over the cells from the
/// active one; cells copied here come with their formulas (moved) and formats.
pub fn pasted(me: &mut Calc, cx: &mut Cx<Calc>, s: String) {
    if let Some(e) = &mut me.edit {
        e.field.insert(&s.replace('\n', " "));
        close_hints(me, cx);
        cx.mark_area(me.sh.id, me.lay_grid);
        cx.mark_area(me.sh.id, me.lay_bar);
        return;
    }
    let sel = me.sel();
    let (r0, c0) = (sel.r0, sel.c0);
    let (max_r, max_c) = (engine::MAX_ROWS as usize, engine::MAX_COLS as usize);
    let mut cells = Vec::new();
    let mut looks = Vec::new();
    let (mut h, mut w) = (0, 0);
    let own = me.copied.as_ref().filter(|c| c.text == s);
    if let Some(own) = own {
        (h, w) = (own.cells.len(), own.cells.first().map_or(0, Vec::len));
        // One block over a bigger selection fills it.
        let (th, tw) = (((sel.r1 - r0 + 1) / h.max(1)).max(1), ((sel.c1 - c0 + 1) / w.max(1)).max(1));
        for y in 0..(h * th).min(max_r - r0) {
            for x in 0..(w * tw).min(max_c - c0) {
                let (raw, look) = &own.cells[y % h][x % w];
                let (fr, fc) = (own.from.0 + y % h, own.from.1 + x % w);
                let v = raw.as_ref().map(|raw| if raw.trim_start().starts_with('=') { engine::shift_formula(raw, (r0 + y) as i64 - fr as i64, (c0 + x) as i64 - fc as i64) } else { raw.clone() });
                cells.push((r0 + y, c0 + x, v));
                looks.push((r0 + y, c0 + x, look.clone()));
            }
        }
        (h, w) = (h * th, w * tw);
    } else {
        for (y, row) in from_tsv(&s).into_iter().enumerate().take(max_r - r0) {
            h = y + 1;
            for (x, v) in row.into_iter().enumerate().take(max_c - c0) {
                w = w.max(x + 1);
                let num = me.d.look(r0 + y, c0 + x).num;
                cells.push((r0 + y, c0 + x, Some(me.d.loc.stored_as(&v, num.as_ref()))));
            }
        }
    }
    if me.d.set_all(cells, looks, sel) {
        me.changed(cx, false);
        let to = ((r0 + h.max(1) - 1).min(me.d.sheet().rows as usize - 1), (c0 + w.max(1) - 1).min(me.d.sheet().cols as usize - 1));
        me.select(cx, to, (r0, c0), false);
    }
}

// ---------- Pointer ----------

pub fn pointer(me: &mut Calc, cx: &mut Cx<Calc>, ev: Pointer) {
    match ev {
        Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
            if me.hints.pointer(x, y) {
                cx.mark_area(me.sh.id, me.hints.area());
            }
            if me.drag.is_some() {
                return drag(me, cx, x, y);
            }
            me.over = !me.hints.contains(x, y);
            me.retip(cx);
            let h = view::hit(me, x, y).filter(|h| *h != Hit::Formula);
            if h != me.hover {
                let old = std::mem::replace(&mut me.hover, h);
                for h in [old, h].into_iter().flatten() {
                    if let Some((r, _)) = me.parts.iter().find(|p| p.1 == h) {
                        cx.mark_area(me.sh.id, *r);
                    }
                }
            }
        }
        Pointer::Leave => {
            me.over = false;
            me.retip(cx);
            if me.hover.take().is_some() {
                cx.mark_area(me.sh.id, me.lay_tabs);
            }
        }
        Pointer::Release { x, y, .. } => {
            // A quick drag may end before its last motion was told.
            if me.drag.is_some() && me.sh.moved(x, y) {
                drag(me, cx, x, y);
            }
            release(me, cx)
        }
        Pointer::Scroll { dy } => {
            let (x, y) = me.sh.pointer;
            let (ctrl, shift) = cx.modifiers();
            if me.hints.contains(x, y) {
                if me.hints.scroll(dy) {
                    cx.mark_area(me.sh.id, me.hints.area());
                }
                return;
            }
            close_hints(me, cx);
            if inside(me.lay_tabs, x, y) {
                return tabs_by(me, cx, if dy > 0.0 { 1 } else { -1 });
            }
            if ctrl {
                let z = me.zoom * if dy < 0.0 { 1.1 } else { 1.0 / 1.1 };
                return me.set_zoom(cx, z);
            }
            let (dx, dy) = if shift { (dy, 0.0) } else { (0.0, dy) };
            if if me.small { me.grid.scroll_rows(dx, dy) } else { me.grid.scroll_by(dx, dy) } {
                me.scrolled(cx, shift);
            }
        }
        Pointer::Press { button, x, y } => press(me, cx, button, x, y),
    }
}

fn tabs_by(me: &mut Calc, cx: &mut Cx<Calc>, d: i32) {
    me.tabs_from = (me.tabs_from as i32 + d).clamp(0, me.d.wb.sheets.len() as i32 - 1) as usize;
    view::place(me);
    cx.mark_area(me.sh.id, me.lay_tabs);
}

fn press(me: &mut Calc, cx: &mut Cx<Calc>, button: u32, x: f32, y: f32) {
    if me.hints.contains(x, y) {
        if let Some(i) = me.hints.row_at(x, y) {
            choose(me, cx, i);
        }
        return;
    }
    let listed = me.picks.is_some();
    close_hints(me, cx);
    if me.arrow.is_some_and(|a| inside(a, x, y)) && button == BTN_LEFT {
        commit(me, cx);
        if !listed && me.sh.popup.is_none() {
            list(me, cx);
        }
        return;
    }
    if let Some(h) = view::hit(me, x, y) {
        match h {
            Hit::Tab(i) if button == BTN_RIGHT => tab_menu(me, cx, i, (x, y)),
            Hit::Tab(i) if me.sh.clicks == 2 => {
                me.about = i;
                menu(me, cx, tag::TAB, 0);
            }
            Hit::Tab(i) => {
                if i != me.d.wb.active {
                    me.show_sheet(cx, i);
                }
            }
            Hit::AddSheet => {
                commit(me, cx);
                let sel = me.sel();
                let base = t("plugin.calc.tabs.base").to_string();
                let name = (1..).map(|n| format!("{base} {n}")).find(|n| me.d.wb.find_sheet(Some(n)).is_none());
                let at = me.d.wb.active + 1;
                let _ = me.d.book(sel, |w| { let i = w.add_sheet(name.as_deref(), Some(at))?; w.active = i; Ok(()) });
                (me.anchor, me.active) = ((0, 0), (0, 0));
                me.relayout(cx);
            }
            Hit::TabsBack => tabs_by(me, cx, -1),
            Hit::TabsOn => tabs_by(me, cx, 1),
            Hit::Cancel => cancel(me, cx),
            Hit::Take => drop(commit(me, cx)),
            Hit::Formula => {
                if me.edit.is_none() {
                    edit(me, cx, None, true);
                }
                let r = me.parts.iter().find(|p| p.1 == Hit::Formula).map(|p| p.0).unwrap_or_default();
                if let Some(e) = &mut me.edit {
                    (e.in_bar, e.quick, e.pick) = (true, false, None);
                    e.field.click(&me.sh.text, (r.0 + 2.0, r.1, r.2 - 4.0, r.3), x, 13.0);
                }
                cx.mark_area(me.sh.id, me.lay_bar);
            }
        }
        return;
    }
    // Inside the cell being edited: the cursor.
    if let (Some(r), Some(e)) = (view::edit_rect(me), &mut me.edit) {
        if inside(r, x, y) {
            let _cell = lite_ui::theme::unscaled();
            e.field.click(&me.sh.text, r, x, 13.0 * me.zoom);
            (e.quick, e.pick) = (false, None);
            return cx.mark_area(me.sh.id, r);
        }
    }
    if button == BTN_LEFT && me.edit.is_none() && me.chart.is_none() && me.grid.on_handle(me.sel(), x, y) {
        let b = me.sel();
        if me.sh.clicks == 2 {
            me.drag = None;
            let to = down_to(me, b);
            return fill(me, cx, b, to);
        }
        me.drag = Some(Drag::Fill(b));
        return;
    }
    let Some(at) = me.grid.at(x, y) else { return };
    // Charts lie over the cells.
    if matches!(at, At::Cell(..)) && !me.small {
        for i in (0..me.d.sheet().charts.len()).rev() {
            let Some(r) = view::chart_rect(me, i) else { continue };
            if inside((r.0 - 2.0, r.1 - 2.0, r.2 + 6.0, r.3 + 6.0), x, y) {
                commit(me, cx);
                let had = me.chart.replace(i);
                cx.mark_area(me.sh.id, me.lay_grid);
                if button == BTN_RIGHT || me.sh.clicks == 2 {
                    return context_menu(me, cx, (x, y));
                }
                let corner = had == Some(i) && x > r.0 + r.2 - 14.0 && y > r.1 + r.3 - 14.0;
                me.drag = Some(if corner { Drag::ChartSize(i) } else { Drag::Chart(i, x - r.0, y - r.1) });
                return;
            }
        }
    }
    let (ctrl, shift) = cx.modifiers();
    if let At::Cell(r, c) = at {
        if button == BTN_LEFT && me.edit.as_ref().is_some_and(wants_ref) {
            if let Some(e) = &mut me.edit {
                e.pick = None;
            }
            pick(me, cx, (r, c));
            me.drag = Some(Drag::Pick);
            return;
        }
    }
    commit(me, cx);
    let last = (me.d.sheet().rows as usize - 1, me.d.sheet().cols as usize - 1);
    if button == BTN_RIGHT {
        if let At::Cell(r, c) = at {
            if !me.sel().contains(r, c) {
                me.select(cx, (r, c), (r, c), false);
            }
            context_menu(me, cx, (x, y));
        }
        // The row or column pressed, unless it is among those selected.
        if let At::Row(r) | At::RowEdge(r) = at {
            let b = me.sel();
            if !(b.c0 == 0 && b.c1 == last.1 && (b.r0..=b.r1).contains(&r)) {
                me.select(cx, (r, last.1), (r, 0), false);
            }
            head_menu(me, cx, true, (x, y));
        }
        if let At::Col(c) | At::ColEdge(c) = at {
            let b = me.sel();
            if !(b.r0 == 0 && b.r1 == last.0 && (b.c0..=b.c1).contains(&c)) {
                me.select(cx, (last.0, c), (0, c), false);
            }
            head_menu(me, cx, false, (x, y));
        }
        return;
    }
    match at {
        At::Cell(r, c) => {
            if let Some((hr, a, b)) = view::filter_head(me) {
                if r == hr && (a..=b).contains(&c) && inside(view::filter_button(me.grid.cell(r, c)), x, y) {
                    me.select(cx, (r, c), (r, c), false);
                    return filter_menu(me, cx, c);
                }
            }
            if ctrl && me.d.sheet().extras.link(Pos { row: r as u32 + 1, col: c as u32 }).is_some() {
                me.select(cx, (r, c), (r, c), false);
                return follow(me, cx, (r, c));
            }
            if me.sh.clicks == 2 {
                me.select(cx, (r, c), (r, c), true);
                return edit(me, cx, None, false);
            }
            let anchor = if shift { me.anchor } else { (r, c) };
            extend(me, cx, anchor, (r, c));
            me.drag = Some(Drag::Select);
        }
        At::Col(c) => {
            let from = if shift { me.anchor.1 } else { c };
            me.select(cx, (last.0, c), (0, from), false);
            me.drag = Some(Drag::Cols(from));
        }
        At::Row(r) => {
            let from = if shift { me.anchor.0 } else { r };
            me.select(cx, (r, last.1), (from, 0), false);
            me.drag = Some(Drag::Rows(from));
        }
        At::Corner => me.select(cx, last, (0, 0), false),
        At::ColEdge(c) if me.sh.clicks == 2 => size_cols(me, cx, c, None),
        At::RowEdge(r) if me.sh.clicks == 2 => size_rows(me, cx, r, None),
        At::ColEdge(c) => me.drag = Some(Drag::ColSize(c, me.grid.cols.size(c), x)),
        At::RowEdge(r) => me.drag = Some(Drag::RowSize(r, me.grid.rows.size(r), y)),
    }
}

/// Where the corner of `b` goes when it is dragged to a cell: past one side of it.
fn reach(b: Block, (r, c): (usize, usize)) -> Block {
    let out = |x: usize, a: usize, z: usize| if x < a { a - x } else { x.saturating_sub(z) };
    let (dr, dc) = (out(r, b.r0, b.r1), out(c, b.c0, b.c1));
    if dr >= dc { Block { r0: b.r0.min(r), r1: b.r1.max(r), ..b } } else { Block { c0: b.c0.min(c), c1: b.c1.max(c), ..b } }
}

/// As far down as the cells beside `b` have something: a double click on its corner.
fn down_to(me: &Calc, b: Block) -> Block {
    let far = |c: usize| (b.r1 + 1..me.d.sheet().rows as usize).take_while(|r| !me.d.raw(*r, c).is_empty()).last();
    let side = b.c0.checked_sub(1).and_then(far).or_else(|| far(b.c1 + 1));
    Block { r1: side.unwrap_or(b.r1), ..b }
}

fn fill(me: &mut Calc, cx: &mut Cx<Calc>, from: Block, to: Block) {
    if to == from {
        return;
    }
    // A whole column goes on as far as it has something.
    let own = clip(me, from);
    let to = if (to.r0, to.r1) != (from.r0, from.r1) { Block { r0: to.r0, r1: to.r1, ..own } } else { Block { c0: to.c0, c1: to.c1, ..own } };
    let lists: Vec<Vec<String>> = ["weekdays", "months"].iter().map(|k| i18n::tn("lite.office", k).split(',').map(|s| s.trim().to_string()).collect()).collect();
    let (ctrl, _) = cx.modifiers();
    if me.d.fill(own, to, ctrl, &me.hidden, &lists) {
        me.changed(cx, false);
    }
    me.select(cx, (to.r1, to.c1), (to.r0, to.c0), false);
}

/// A selection with its first cell the active one: it grows from there.
fn extend(me: &mut Calc, cx: &mut Cx<Calc>, anchor: (usize, usize), to: (usize, usize)) {
    // `active` is where typing goes: the cell the selection began in.
    me.select(cx, to, anchor, false);
}

/// A line dragged thinner than this could not be found again.
const THIN: f32 = 6.0;

/// Column `c` (and the whole columns selected with it) gets a width, or its own.
fn size_cols(me: &mut Calc, cx: &mut Cx<Calc>, c: usize, w: Option<f32>) {
    let b = me.sel();
    let all = b.r0 == 0 && b.r1 + 1 == me.d.sheet().rows as usize && (b.c0..=b.c1).contains(&c);
    let range = if all { b.c0..=b.c1 } else { c..=c };
    me.d.change(b, |s| {
        for c in range {
            s.hidden_cols.remove(&(c as u32));
            match w {
                Some(w) => drop(s.col_widths.insert(c.to_string(), (w.round() as u32).clamp(workbook::MIN_COL_WIDTH, workbook::MAX_COL_WIDTH))),
                None => drop(s.col_widths.remove(&c.to_string())),
            }
        }
    });
    me.changed(cx, true);
}

fn size_rows(me: &mut Calc, cx: &mut Cx<Calc>, r: usize, h: Option<f32>) {
    let b = me.sel();
    let all = b.c0 == 0 && b.c1 + 1 == me.d.sheet().cols as usize && (b.r0..=b.r1).contains(&r);
    let range = if all { b.r0..=b.r1 } else { r..=r };
    me.d.change(b, |s| {
        for r in range {
            s.hidden_rows.remove(&(r as u32 + 1));
            match h {
                Some(h) => drop(s.row_heights.insert((r + 1).to_string(), (h.round() as u32).clamp(workbook::MIN_ROW_HEIGHT, workbook::MAX_ROW_HEIGHT))),
                None => drop(s.row_heights.remove(&(r + 1).to_string())),
            }
        }
    });
    me.changed(cx, true);
}

fn drag(me: &mut Calc, cx: &mut Cx<Calc>, x: f32, y: f32) {
    let v = me.lay_grid;
    let scroll = |me: &mut Calc, cx: &mut Cx<Calc>| {
        let step = |p: f32, a: f32, b: f32| if p < a { -40.0 } else if p > b { 40.0 } else { 0.0 };
        let dx = step(x, v.0 + 20.0, v.0 + v.2 - 12.0) * if me.grid.leftward { -1.0 } else { 1.0 };
        let dy = step(y, v.1 + 10.0, v.1 + v.3 - 12.0);
        if me.grid.scroll_by(dx, dy) {
            cx.mark_area(me.sh.id, v);
        }
    };
    match me.drag {
        Some(Drag::Select) => {
            let to = me.grid.nearest(x, y);
            if to != me.anchor {
                let from = me.active;
                extend(me, cx, from, to);
            }
            scroll(me, cx);
        }
        Some(Drag::Pick) => {
            let to = me.grid.nearest(x, y);
            pick(me, cx, to);
        }
        Some(Drag::Fill(b)) => {
            let to = reach(b, me.grid.nearest(x, y));
            let to = (to != b).then_some(to);
            if me.grid.target != to {
                me.grid.target = to;
                cx.mark_area(me.sh.id, v);
            }
            scroll(me, cx);
        }
        Some(Drag::Cols(from)) => {
            let c = me.grid.nearest(x, y).1;
            let last = me.d.sheet().rows as usize - 1;
            me.select(cx, (last, c), (0, from), false);
        }
        Some(Drag::Rows(from)) => {
            let r = me.grid.nearest(x, y).0;
            let last = me.d.sheet().cols as usize - 1;
            me.select(cx, (r, last), (from, 0), false);
        }
        Some(Drag::ColSize(c, w, at)) => {
            let w = (w + (if me.grid.leftward { at - x } else { x - at }) / me.zoom).clamp(THIN, workbook::MAX_COL_WIDTH as f32);
            me.grid.cols = me.grid.cols.resized(c, w);
            me.grid.layout(v);
            cx.mark_area(me.sh.id, v);
        }
        Some(Drag::RowSize(r, h, at)) => {
            let h = (h + (y - at) / me.zoom).clamp(THIN, workbook::MAX_ROW_HEIGHT as f32);
            me.grid.rows = me.grid.rows.resized(r, h);
            me.grid.layout(v);
            cx.mark_area(me.sh.id, v);
        }
        Some(Drag::Chart(i, dx, dy)) => {
            if let Some(r) = view::chart_rect(me, i) {
                me.ghost = Some((x - dx, y - dy, r.2, r.3));
                cx.mark_area(me.sh.id, v);
            }
        }
        Some(Drag::ChartSize(i)) => {
            if let Some(r) = view::chart_rect(me, i) {
                me.ghost = Some((r.0, r.1, (x - r.0).max(160.0 * me.zoom), (y - r.1).max(110.0 * me.zoom)));
                cx.mark_area(me.sh.id, v);
            }
        }
        None => {}
    }
}

fn release(me: &mut Calc, cx: &mut Cx<Calc>) {
    match me.drag.take() {
        Some(Drag::ColSize(c, w, _)) => {
            let now = me.grid.cols.size(c);
            if (now - w).abs() >= 1.0 {
                size_cols(me, cx, c, Some(now));
            }
        }
        Some(Drag::RowSize(r, h, _)) => {
            let now = me.grid.rows.size(r);
            if (now - h).abs() >= 1.0 {
                size_rows(me, cx, r, Some(now));
            }
        }
        Some(Drag::Fill(b)) => {
            if let Some(to) = me.grid.target.take() {
                cx.mark_area(me.sh.id, me.lay_grid);
                fill(me, cx, b, to);
            }
        }
        Some(Drag::Chart(..)) => {
            if let Some(g) = me.ghost.take() {
                let (r, c) = me.grid.nearest(if me.grid.leftward { g.0 + g.2 - 4.0 } else { g.0 + 4.0 }, g.1 + 4.0);
                chart_change(me, cx, |ch| ch.anchor = key_of(r, c));
            }
        }
        Some(Drag::ChartSize(_)) => {
            if let Some(g) = me.ghost.take() {
                let z = me.zoom;
                chart_change(me, cx, |ch| (ch.width, ch.height) = ((g.2 / z) as u32, (g.3 / z) as u32));
            }
        }
        _ => {}
    }
}

// ---------- Keys ----------

fn moved(me: &mut Calc, cx: &mut Cx<Calc>, dr: i32, dc: i32, shift: bool, ctrl: bool) {
    let last = (me.d.sheet().rows as i32 - 1, me.d.sheet().cols as i32 - 1);
    // Shift moves the far corner, and the cell typing goes to stays.
    let from = if shift { me.anchor } else { me.active };
    let mut to = if ctrl { me.d.jump(from, dr, dc) } else { ((from.0 as i32 + dr).clamp(0, last.0) as usize, (from.1 as i32 + dc).clamp(0, last.1) as usize) };
    // Merged cells are one: past them, or to the cell that holds them.
    if !shift && !ctrl {
        if let Some(m) = me.grid.merged_at(from.0, from.1).filter(|m| m.contains(to.0, to.1)) {
            to = ((if dr > 0 { m.r1 + 1 } else { to.0 }).min(last.0 as usize), (if dc > 0 { m.c1 + 1 } else { to.1 }).min(last.1 as usize));
        }
        to = me.grid.holder(to.0, to.1);
    }
    // Over the rows and columns that do not show.
    while dc != 0 && me.d.sheet().hidden_cols.contains(&(to.1 as u32)) && (0..=last.1).contains(&(to.1 as i32 + dc.signum())) {
        to.1 = (to.1 as i32 + dc.signum()) as usize;
    }
    while dr != 0 && me.hidden.contains(&(to.0 as u32 + 1)) && (0..=last.0).contains(&(to.0 as i32 + dr.signum())) {
        to.0 = (to.0 as i32 + dr.signum()) as usize;
    }
    if shift {
        let a = me.active;
        me.select(cx, to, a, false);
        if me.grid.reveal(to.0, to.1) {
            cx.mark_area(me.sh.id, me.lay_grid);
        }
    } else {
        me.select(cx, to, to, true);
    }
}

pub fn key(me: &mut Calc, cx: &mut Cx<Calc>, k: Key) {
    let letter = k.letter.map(|c| c.to_ascii_lowercase());
    // Keys that are not the list's close it.
    if me.picks.is_some() && !matches!(k.code, code::UP | code::DOWN | code::ENTER | code::TAB | code::ESC) {
        close_hints(me, cx);
    }
    if me.hints.is_open() && !k.ctrl {
        // Enter takes what is typed, unless the arrows went to a name.
        if k.code == code::ENTER && !me.hint.2 {
            close_hints(me, cx);
        }
        let area = me.hints.area();
        let names = me.hints.items.clone();
        match me.hints.key(&k) {
            AcKey::Pick(i) => {
                me.hints.items = names;
                cx.mark_area(me.sh.id, area);
                return choose(me, cx, i);
            }
            AcKey::Moved => {
                me.hint.2 = true;
                return cx.mark_area(me.sh.id, area);
            }
            AcKey::Closed => {
                me.picks = None;
                return cx.mark_area(me.sh.id, area);
            }
            AcKey::Ignored => {}
        }
    }
    if let Some(e) = &mut me.edit {
        let quick = e.quick;
        match k.code {
            code::ESC => return cancel(me, cx),
            code::ENTER => {
                if !commit(me, cx) {
                    return;
                }
                return moved(me, cx, if k.shift { -1 } else { 1 }, 0, false, false);
            }
            code::TAB => {
                if !commit(me, cx) {
                    return;
                }
                return moved(me, cx, 0, if k.shift { -1 } else { 1 }, false, false);
            }
            code::UP | code::DOWN | code::LEFT | code::RIGHT if quick => {
                commit(me, cx);
                let (r, c) = match k.code {
                    code::UP => (-1, 0),
                    code::DOWN => (1, 0),
                    code::LEFT => (0, if me.grid.leftward { 1 } else { -1 }),
                    _ => (0, if me.grid.leftward { -1 } else { 1 }),
                };
                return moved(me, cx, r, c, false, false);
            }
            code::F2 => {
                e.quick = false;
                return;
            }
            _ => {}
        }
        if k.ctrl && letter == Some('v') {
            return paste(me, cx);
        }
        if k.ctrl && letter == Some('s') {
            return me.save(cx);
        }
        e.pick = None;
        if !matches!(e.field.key(k), FieldEvent::Ignored) {
            if let Some(r) = view::edit_rect(me) {
                cx.mark_area(me.sh.id, (r.0 - 2.0, r.1 - 2.0, me.lay_grid.2, r.3 + 4.0));
            }
            cx.mark_area(me.sh.id, me.lay_bar);
            hint(me, cx);
        }
        return;
    }
    if k.ctrl && !k.alt {
        match letter {
            Some('p') => return act(me, cx, Act::Print),
            Some('s') if k.shift => return me.save_as(cx, me.d.format),
            Some('s') => return me.save(cx),
            Some('o') => return menu(me, cx, tag::DOCUMENTS, 2),
            Some('n') => return me.leave(cx, Next::New),
            Some('w') | Some('q') => return me.leave(cx, Next::Close),
            Some('z') if k.shift => return step(me, cx, false),
            Some('z') => return step(me, cx, true),
            Some('y') => return step(me, cx, false),
            Some('b') => return act(me, cx, Act::Bold),
            Some('i') => return act(me, cx, Act::Italic),
            Some('u') => return act(me, cx, Act::Underline),
            Some('c') => return copy(me),
            Some('x') => return cut(me, cx),
            Some('v') => return paste(me, cx),
            Some('a') => {
                let last = (me.d.sheet().rows as usize - 1, me.d.sheet().cols as usize - 1);
                return me.select(cx, last, (0, 0), false);
            }
            Some('0') => return me.set_zoom(cx, 1.0),
            Some('=') | Some('+') => return me.set_zoom(cx, me.zoom * 1.1),
            Some('-') => return me.set_zoom(cx, me.zoom / 1.1),
            _ => {}
        }
    }
    if k.alt && k.code == code::DOWN && me.arrow.is_some() {
        return list(me, cx);
    }
    let page = me.grid.page_rows() as i32;
    match k.code {
        code::ESC => {
            me.copied = None;
            let a = me.active;
            me.select(cx, a, a, false);
        }
        code::UP => moved(me, cx, -1, 0, k.shift, k.ctrl),
        code::DOWN => moved(me, cx, 1, 0, k.shift, k.ctrl),
        code::LEFT => moved(me, cx, 0, if me.grid.leftward { 1 } else { -1 }, k.shift, k.ctrl),
        code::RIGHT => moved(me, cx, 0, if me.grid.leftward { -1 } else { 1 }, k.shift, k.ctrl),
        code::PAGE_DOWN if k.ctrl => me.show_sheet(cx, (me.d.wb.active + 1).min(me.d.wb.sheets.len() - 1)),
        code::PAGE_UP if k.ctrl => me.show_sheet(cx, me.d.wb.active.saturating_sub(1)),
        code::PAGE_DOWN => moved(me, cx, page, 0, k.shift, false),
        code::PAGE_UP => moved(me, cx, -page, 0, k.shift, false),
        code::HOME => {
            let to = (if k.ctrl { 0 } else { me.active.0 }, 0);
            me.select(cx, to, if k.shift { me.active } else { to }, true);
        }
        code::END => {
            let (r, c) = me.d.sheet().used_extent();
            let to = (if k.ctrl { (r as usize).max(1) - 1 } else { me.active.0 }, (c as usize).max(1) - 1);
            me.select(cx, to, if k.shift { me.active } else { to }, true);
        }
        code::TAB => moved(me, cx, 0, if k.shift { -1 } else { 1 }, false, false),
        code::DELETE | code::BACKSPACE => {
            if me.chart.is_some() {
                delete_chart(me, cx);
            } else {
                clear(me, cx);
            }
        }
        code::ENTER | code::F2 => edit(me, cx, None, false),
        _ => {
            // AltGr comes as Ctrl+Alt on some keymaps: the character decides.
            if let Some(c) = k.ch.filter(|c| !c.is_control() && (!k.ctrl || k.alt)) {
                edit(me, cx, Some(c), false);
            }
        }
    }
}

// ---------- Headless tests ----------

/// `debug ...` messages drive the window without a pointer.
pub fn debug(me: &mut Calc, cx: &mut Cx<Calc>, d: &str) {
    let (what, rest) = d.split_once(' ').unwrap_or((d, ""));
    match what {
        // debug set B2 =A1*2
        "set" => {
            let (k, v) = rest.split_once(' ').unwrap_or((rest, ""));
            if let Some(p) = parse_ref(k) {
                let (r, c) = (p.row as usize - 1, p.col as usize);
                let v = me.d.loc.stored_as(v, me.d.look(r, c).num.as_ref());
                me.d.set_cells(vec![(r, c, Some(v))], Block { r0: r, c0: c, r1: r, c1: c });
                me.changed(cx, false);
            }
        }
        "select" => {
            if let Some((a, b)) = parse_range(rest, me.d.sheet().rows) {
                me.select(cx, (b.row as usize - 1, b.col as usize), (a.row as usize - 1, a.col as usize), true);
            }
        }
        "home" => go(me, cx, rest != "off"),
        "documents" => documents(me, cx),
        "act" => {
            let all = [Act::Undo, Act::Redo, Act::Save, Act::Export, Act::New, Act::Bold, Act::Ink, Act::Fill, Act::Center, Act::Borders, Act::Number, Act::Sort, Act::Filter, Act::Freeze, Act::Chart, Act::Clear];
            if let Some(a) = all.into_iter().find(|a| format!("{a:?}").eq_ignore_ascii_case(rest)) {
                act(me, cx, a);
            }
        }
        // debug fill A5: drags the selection's corner to there.
        "fill" => {
            if let Some(p) = parse_ref(rest) {
                let b = me.sel();
                fill(me, cx, b, reach(b, (p.row as usize - 1, p.col as usize)));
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
        "filter" => filter_menu(me, cx, parse_col(rest).unwrap_or(0) as usize),
        "scroll" => {
            me.grid.scroll_by(0.0, rest.parse().unwrap_or(0.0));
            cx.mark_area(me.sh.id, me.lay_grid);
        }
        "save" => {
            let p = Path::new(rest);
            me.save_to(cx, p.to_path_buf(), Format::of(&files::ext_of(p)).unwrap_or(Format::Ods));
        }
        "tools" => {
            let tools = view::tools(me);
            me.sh.tools.open_panel(&tools, (me.sh.w, me.sh.h));
            cx.mark(me.sh.id);
        }
        "close" => {
            me.sh.popup = None;
            me.sh.close_menu();
            me.sh.tools.close_panel();
            cx.mark(me.sh.id);
        }
        "stats" => eprintln!("{APP}: cells {} sheets {} dirty {}", me.d.wb.cell_count(), me.d.wb.sheets.len(), me.d.dirty()),
        "quit" => cx.quit(),
        _ => eprintln!("{APP}: unknown debug command {d:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_word_a_formula_is_at() {
        let w = |s: &str| word_at(s, s.chars().count()).map(|x| (x.0, x.2));
        assert_eq!(w("=su"), Some((1, "su".into())));
        assert_eq!(w("=1+SUM(A1,ave"), Some((10, "ave".into())));
        assert_eq!(w("=NORM.D"), Some((1, "NORM.D".into())));
        for s in ["su", "=", "=12", "=\"su", "='my su", "=Sheet!A", "=T[su", "=$A", ""] {
            assert_eq!(w(s), None, "{s}");
        }
        assert_eq!(word_at("=su+1", 2), Some((1, 2, "s".into())));
    }

    #[test]
    fn a_corner_goes_one_way() {
        let b = Block { r0: 2, c0: 2, r1: 4, c1: 3 };
        assert_eq!(reach(b, (9, 4)), Block { r1: 9, ..b });
        assert_eq!(reach(b, (5, 8)), Block { c1: 8, ..b });
        assert_eq!(reach(b, (0, 2)), Block { r0: 0, ..b });
        assert_eq!(reach(b, (3, 3)), b);
    }
}
