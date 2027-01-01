//! Layout and painting: the formula bar, the grid with its cells and charts, the
//! sheet tabs. The shell (`lite_office::shell`) draws the rest.

use std::rc::Rc;

use lite_calc_core::engine::{col_name, parse_ref, ref_name, Pos, Value};
use lite_calc_core::workbook::{border_parts, Borders, STACKED};
use lite_ui::button::{tool_button, IconButton};
use lite_ui::canvas::{clipped, fill_circle, fill_rect, fill_rrect, turned, Canvas};
use lite_ui::chrome::{self, MenuEntry, Spot, Title};
use lite_ui::color::{fade, on_dark};
use lite_ui::compact::Action;
use lite_ui::formatbar::Item;
use lite_ui::grid::Colors;
use lite_ui::plot;
use lite_ui::text::Weight;
use lite_ui::tip::Tip;
use lite_ui::tiny_skia::Color;
use lite_ui::{i18n, icons as ui_icons, inside, theme, widgets, Text, R};
use lite_office::files;

use crate::doc::{block_name, Piece, Shown};
use crate::{icons, marks, t, Act, Calc};

fn bar_h() -> f32 {
    theme::line(34.0)
}
fn tabs_h() -> f32 {
    theme::line(32.0)
}
pub const CELL_TEXT: f32 = 13.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hit {
    /// The formula bar's text.
    Formula,
    /// Leave the edit, or take it.
    Cancel,
    Take,
    Tab(usize),
    AddSheet,
    TabsBack,
    TabsOn,
}

pub fn actions(me: &Calc) -> Vec<Action<'static, Act>> {
    let new = Action::named(Act::New, "ui/plus", i18n::t("plugin.calc.toolbar.newSheet"));
    let open = Action::named(Act::Open, "ui/folder-open", i18n::t("lite.office.open"));
    if me.sh.home {
        return vec![open, new];
    }
    let mut v = vec![
        Action::icon(Act::Undo, icons::undo, i18n::t("plugin.calc.cell.undo")).disabled(!me.d.can_undo()),
        Action::icon(Act::Redo, icons::redo, i18n::t("plugin.calc.cell.redo")).disabled(!me.d.can_redo()),
        Action::icon(Act::Save, icons::save, i18n::t("lite.office.save")).disabled(!me.d.dirty()),
        Action::icon(Act::Export, icons::export, i18n::t("lite.office.saveAs")),
        open.in_menu(),
        Action::named(Act::Delete, "ui/trash", i18n::t("plugin.calc.toolbar.deleteSheet")).disabled(me.d.path.is_none()).in_menu(),
        new,
    ];
    if lite_core::print::available() {
        let at = v.iter().position(|a| a.id == Act::Export).map_or(v.len(), |i| i + 1);
        v.insert(at, Action::icon(Act::Print, icons::printer, i18n::t("lite.office.print")));
    }
    v
}

pub fn hex(s: &Option<String>) -> Option<Color> {
    let n = u32::from_str_radix(s.as_deref()?.trim_start_matches('#'), 16).ok()?;
    Some(Color::from_rgba8((n >> 16) as u8, (n >> 8) as u8, n as u8, 255))
}

/// A size as the toolbar shows it. There are few, so each is kept.
fn size_name(size: f32) -> &'static str {
    thread_local!(static KEPT: std::cell::RefCell<Vec<(u32, &'static str)>> = const { std::cell::RefCell::new(Vec::new()) });
    KEPT.with_borrow_mut(|v| {
        if let Some(k) = v.iter().find(|k| k.0 == size.to_bits()) {
            return k.1;
        }
        let s: &'static str = Box::leak(format!("{size}").into_boxed_str());
        v.push((size.to_bits(), s));
        s
    })
}

pub fn tools(me: &Calc) -> Vec<Item<'static, Act>> {
    let l = &me.look;
    let align = |a: &str| l.align.as_deref() == Some(a);
    vec![
        Item::tool(Act::Bold, icons::bold).active(l.b),
        Item::tool(Act::Italic, icons::italic).active(l.i),
        Item::tool(Act::Underline, icons::underline).active(l.u),
        Item::tool(Act::Strike, icons::strike).active(l.s),
        Item::select(Act::Size, size_name(l.size.unwrap_or(me.d.wb.font_size())), 52.0),
        Item::swatch(Act::Ink, icons::ink, hex(&l.color)),
        Item::swatch(Act::Fill, icons::fill, Some(hex(&l.fill).unwrap_or(Color::TRANSPARENT))),
        Item::tool(Act::Left, icons::left).active(align("left")).group(),
        Item::tool(Act::Center, icons::center).active(align("center")),
        Item::tool(Act::Right, icons::right).active(align("right")),
        Item::tool(Act::Wrap, icons::wrap).active(l.wrap),
        Item::tool(Act::Borders, icons::borders).active(l.border.is_some()),
        Item::tool(Act::Number, icons::number).active(l.num.is_some()).group(),
        Item::tool(Act::Clear, icons::clear),
        Item::tool(Act::Sort, icons::sort).group(),
        Item::tool(Act::Filter, icons::filter).active(me.d.sheet().filter.is_some()),
        Item::tool(Act::Freeze, icons::freeze).active(me.d.sheet().freeze != Default::default()),
        Item::tool(Act::Chart, icons::chart),
    ]
}

/// What a tool is called, with the keys that do the same.
fn name_of(a: &Act) -> &'static str {
    i18n::t(match a {
        Act::Bold => "plugin.calc.format.bold",
        Act::Italic => "plugin.calc.format.italic",
        Act::Underline => "plugin.calc.format.underline",
        Act::Strike => "plugin.calc.format.strike",
        Act::Size => "lite.calc.size",
        Act::Ink => "plugin.calc.format.color",
        Act::Fill => "plugin.calc.format.fill",
        Act::Left => "plugin.calc.format.alignLeft",
        Act::Center => "plugin.calc.format.alignCenter",
        Act::Right => "plugin.calc.format.alignRight",
        Act::Wrap => "plugin.calc.format.wrap",
        Act::Borders => "plugin.calc.format.borders",
        Act::Number => "plugin.calc.format.number",
        Act::Clear => "plugin.calc.format.clear",
        Act::Sort => "plugin.calc.sort.button",
        Act::Filter => "plugin.calc.filter.button",
        Act::Freeze => "plugin.calc.freeze.button",
        Act::Chart => "plugin.calc.chart.add",
        _ => return "",
    })
}

/// All that can be done here, for the board: its widgets show a part of it.
pub fn everything(me: &Calc) -> Vec<(Act, MenuEntry)> {
    let mut v = chrome::arrange(chrome::from_actions(&actions(me)), |a| match a {
        Act::Undo => Spot::new(Title::Edit).keys("Ctrl+Z"),
        Act::Redo => Spot::new(Title::Edit).keys("Ctrl+Y"),
        Act::Save => Spot::new(Title::File).keys("Ctrl+S"),
        _ => Spot::new(Title::File),
    });
    if !me.sh.home {
        v.extend(chrome::from_tools(&tools(me), Title::Format, name_of));
    }
    v
}

pub fn status(me: &Calc) -> (String, String) {
    let b = me.sel();
    let (r, c) = me.active;
    let left = if b.is_cell() {
        match me.d.value(r, c) {
            Some(Value::Error(e @ lite_calc_core::engine::ErrorKind::Spill)) => e.code().to_string(),
            Some(Value::Error(e)) => {
                let k = match e.code() {
                    "#DIV/0!" => "div0",
                    "#VALUE!" => "value",
                    "#NAME?" => "name",
                    "#REF!" => "ref",
                    "#NUM!" => "num",
                    "#N/A" => "na",
                    "#CIRC!" => "circ",
                    _ => "parse",
                };
                i18n::tn("plugin.calc.error", k).to_string()
            }
            _ => i18n::tp("plugin.calc.status.cells", me.d.sheet().cells.len() as i64, &[]),
        }
    } else {
        let (sum, n, all) = me.d.totals(b);
        if n > 0 {
            i18n::tf("plugin.calc.status.range", &[("sum", &me.d.loc.number(sum)), ("average", &me.d.loc.number(sum / n as f64)), ("count", &all.to_string())])
        } else {
            i18n::tp("plugin.calc.status.cells", all as i64, &[])
        }
    };
    let save = match (me.d.dirty(), me.saved_at) {
        (true, _) => t("plugin.calc.status.unsaved").to_string(),
        (false, Some(at)) => i18n::tf("plugin.calc.status.savedAt", &[("time", &files::local_time(at, "%H:%M"))]),
        _ => String::new(),
    };
    let zoom = format!("{}%", (me.zoom * 100.0).round());
    (left, if save.is_empty() { zoom } else { format!("{save}   {zoom}") })
}

/// The formula bar, the grid and the sheet tabs one under the other in `b`.
pub fn rooms(b: R, bar: bool, tabs: bool) -> [R; 3] {
    let (bar, tabs) = (if bar { bar_h() } else { 0.0 }, if tabs { tabs_h() } else { 0.0 });
    [(b.0, b.1, b.2, bar), (b.0, b.1 + bar, b.2, (b.3 - bar - tabs).max(0.0)), (b.0, b.1 + b.3 - tabs, b.2, tabs)]
}

pub fn place(me: &mut Calc) {
    // On a board they have their places already ([`crate::face::lay_out`]).
    if me.face.is_none() {
        [me.lay_bar, me.lay_grid, me.lay_tabs] = rooms(me.sh.lay.body, true, true);
    }
    me.parts.clear();
    if me.lay_bar.3 > 0.0 {
        place_bar(me);
    }
    if me.lay_tabs.3 > 0.0 {
        place_tabs(me);
    }
}

fn place_bar(me: &mut Calc) {
    let (b, bar) = (me.lay_bar, me.lay_bar.3);
    let name_w = name_w(me);
    let editing = me.edit.is_some();
    let mut right = b.0 + b.2 - 8.0;
    if editing {
        for h in [Hit::Take, Hit::Cancel] {
            right -= 28.0;
            me.parts.push(((right, b.1 + ((bar - 28.0) / 2.0).round(), 28.0, 28.0), h));
        }
    }
    me.parts.push(((b.0 + name_w, b.1 + 3.0, right - b.0 - name_w - 4.0, bar - 6.0), Hit::Formula));
}

fn place_tabs(me: &mut Calc) {
    let (b, tabs) = (me.lay_tabs, me.lay_tabs.3);
    // The tabs, from the first shown; arrows when they do not all fit.
    let y = me.lay_tabs.1 + 3.0;
    let h = tabs - 6.0;
    let widths: Vec<f32> = me.d.wb.sheets.iter().map(|s| (me.sh.text.width(&s.name, 12.5, Weight::Medium) + 24.0).min(180.0)).collect();
    let mut x = b.0 + 8.0;
    let room = b.2 - 16.0 - 34.0;
    if widths.iter().map(|w| w + 4.0).sum::<f32>() > room {
        me.tabs_from = me.tabs_from.min(widths.len() - 1);
        me.parts.push(((x, y, 24.0, h), Hit::TabsBack));
        me.parts.push(((x + 24.0, y, 24.0, h), Hit::TabsOn));
        x += 52.0;
    } else {
        me.tabs_from = 0;
    }
    for (i, w) in widths.iter().enumerate().skip(me.tabs_from) {
        if x + w > b.0 + b.2 - 42.0 {
            break;
        }
        me.parts.push(((x, y, *w, h), Hit::Tab(i)));
        x += w + 4.0;
    }
    me.parts.push(((x, y, 28.0, h), Hit::AddSheet));
}

/// The room of the address at the start of the formula bar.
fn name_w(me: &Calc) -> f32 {
    theme::line(if me.sh.lay.compact { 64.0 } else { 90.0 })
}

pub fn hit(me: &Calc, x: f32, y: f32) -> Option<Hit> {
    me.parts.iter().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
}

/// Chart `i`'s rectangle on screen.
pub fn chart_rect(me: &Calc, i: usize) -> Option<R> {
    let ch = me.d.sheet().charts.get(i)?;
    if let (Some(g), true) = (me.ghost, me.chart == Some(i)) {
        return Some(g);
    }
    let p = parse_ref(&ch.anchor)?;
    Some(me.grid.place(p.row as usize - 1, p.col as usize, ch.width as f32, ch.height as f32))
}

/// Where the button of filtered column `c` is: in its header cell.
pub fn filter_button(r: R) -> R {
    let s = (r.3 - 4.0).min(18.0);
    (r.0 + r.2 - s - 2.0, r.1 + (r.3 - s) / 2.0, s, s)
}

/// The range of the filter's header row: row, first and last column.
pub fn filter_head(me: &Calc) -> Option<(usize, usize, usize)> {
    let f = me.d.sheet().filter.as_ref()?;
    let (a, b) = lite_calc_core::engine::parse_range(&f.range, me.d.sheet().rows)?;
    Some((a.row as usize - 1, a.col as usize, b.col as usize))
}

pub fn paint(me: &mut Calc, cv: &mut Canvas) {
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
    place_tips(me);
    paint_grid(me, cv);
    for tip in &me.tips {
        tip.paint(cv, &mut me.sh.text);
    }
    paint_edit(me, cv);
    paint_bar(me, cv);
    paint_tabs(me, cv);
    let (acts, tools) = (actions(me), tools(me));
    let st = std::mem::take(&mut me.status);
    me.sh.paint(cv, &acts, &tools, (&st.0, &st.1));
    me.status = st;
    me.hints.paint(cv, &mut me.sh.text);
    me.sh.paint_over(cv, &acts, &tools);
}

fn opaque() -> Color {
    let p = theme::current().color("palette.panel");
    Color::from_rgba(p.red(), p.green(), p.blue(), 1.0).unwrap_or(p)
}

pub fn paint_grid(me: &mut Calc, cv: &mut Canvas) {
    if !cv.visible(me.lay_grid.0, me.lay_grid.1, me.lay_grid.2, me.lay_grid.3) {
        return;
    }
    let k = Colors::current();
    let z = me.zoom;
    let size = CELL_TEXT * z;
    let head = filter_head(me);
    let filtered: Vec<usize> = me.d.sheet().filter.as_ref().map(|f| f.columns.keys().filter_map(|c| lite_calc_core::engine::parse_col(c)).map(|c| c as usize).collect()).unwrap_or_default();
    let charts: Vec<(R, lite_calc_core::workbook::Chart, crate::doc::Drawing, bool)> = (0..if me.small { 0 } else { me.d.sheet().charts.len() })
        .filter_map(|i| {
            let r = chart_rect(me, i)?;
            if !cv.visible(r.0, r.1, r.2, r.3) {
                return None;
            }
            let ch = me.d.sheet().charts[i].clone();
            let data = me.d.chart_data(&ch);
            Some((r, ch, data, me.chart == Some(i)))
        })
        .collect();
    let first = me.grid.visible().1.start;
    let cols = me.grid.cols.len();
    let sel = me.sel();
    let loc = me.d.loc;
    // The table alone has its lines across only.
    let lines = me.small && !me.d.sheet().setup.no_grid;
    let (grid, d, text) = (&me.grid, &mut me.d, &mut me.sh.text);
    let (floats, stage, drawn) = (&me.floats, &mut me.stage, d.floats.clone());
    grid.paint(
        cv,
        text,
        &k,
        sel,
        me.active,
        |cv, text, r, c, q| {
            if lines {
                fill_rect(cv, q.0, q.1 + q.3 - 1.0, q.2, 1.0, k.line);
            }
            // Text of a cell left of the view that runs on into it.
            if c == first && c > grid.frozen.1 && !grid.leftward && d.shown(r, c).text.is_empty() {
                for b in (c.saturating_sub(12)..c).rev() {
                    let s = d.shown(r, b);
                    if !s.text.is_empty() {
                        if grid.merged_at(r, b).is_none() && b >= grid.frozen.1 {
                            cell(cv, text, &k, grid.cell(r, b), &s, size, z, run_room(grid, d, r, b, cols, &s, text, size));
                        }
                        break;
                    }
                }
            }
            let s = d.shown(r, c);
            if s.is_bare() {
                return;
            }
            let room = if q.2 > grid.cell(r, c).2 { q.2 } else { run_room(grid, d, r, c, cols, &s, text, size) };
            cell(cv, text, &k, q, &s, size, z, room);
        },
        |cv, text| {
            for (id, at, b) in floats {
                let (x, y, ..) = grid.place(at.row as usize - 1, at.col as usize, 0.0, 0.0);
                // From the right on a sheet that runs to the left.
                let x = if grid.leftward { x - (2.0 * b[0] + b[2]) as f32 * z } else { x };
                if let Some(all) = &drawn {
                    all.paint(stage, cv, text, *id, *b, (x, y), z);
                }
            }
            for (r, ch, data, on) in &charts {
                if *on {
                    fill_rrect(cv, r.0 - 2.0, r.1 - 2.0, r.2 + 4.0, r.3 + 4.0, 12.0, k.accent);
                }
                widgets::page_card(cv, *r, 10.0, k.ground);
                plot::paint(cv, text, *r, &data.plot(&ch.title), k.ground, k.ink, z, &|n| loc.number(n), i18n::t("plugin.calc.chart.empty"));
                if *on {
                    fill_circle(cv, r.0 + r.2 - 4.0, r.1 + r.3 - 4.0, 6.0, k.accent);
                }
            }
        },
        |c| col_name(c as u32),
    );
    // Where the notes are.
    let v = me.lay_grid;
    let (left, top) = (v.0 + me.grid.heads().0, v.1 + me.grid.heads().1);
    for (r, c) in me.d.sheet().extras.notes.keys().filter_map(|k| parse_ref(k)).map(|p| (p.row as usize - 1, p.col as usize)) {
        if !me.on_view(r, c) {
            continue;
        }
        let q = me.grid.whole(r, c);
        let n = (5.0 * z).round().min(q.2 / 2.0).min(q.3 / 2.0) as usize;
        for i in 0..n {
            let (w, y) = ((n - i) as f32, q.1 + i as f32);
            let shows = if me.grid.leftward { q.0 + q.2 <= v.0 + v.2 - (left - v.0) } else { q.0 + q.2 - w > left };
            if y >= top && shows {
                fill_rect(cv, q.0 + q.2 - 1.0 - w, y, w, 1.0, theme::current().color("palette.danger"));
            }
        }
    }
    if let Some(a) = me.arrow {
        IconButton::draw(icons::chevron_down).fill(k.accent).color(k.ground).corner(4.0).size(a.3 * 0.6).paint(cv, a, 0.0);
    }
    // The filter's buttons on its header row.
    if let Some((r, a, b)) = head {
        let v = me.lay_grid;
        for c in a..=b.min(cols - 1) {
            let q = me.grid.cell(r, c);
            let f = filter_button(q);
            let (head, top) = me.grid.heads();
            if (if me.grid.leftward { f.0 + f.2 > v.0 + v.2 - head } else { f.0 < v.0 + head }) || f.1 < v.1 + top || f.1 + f.3 > v.1 + v.3 {
                continue;
            }
            let on = filtered.contains(&c);
            let (face, ink) = if on { (k.accent, k.ground) } else { (k.head, k.muted) };
            IconButton::draw(icons::chevron_down).fill(face).color(ink).corner(4.0).size(f.3 * 0.6).paint(cv, f, 0.0);
        }
    }
}

/// Puts the cards of the cells, and the button of the active cell's list, where the grid
/// stands now.
pub fn place_tips(me: &mut Calc) {
    me.tips.clear();
    me.arrow = None;
    if me.d.sheet().extras.is_empty() {
        return;
    }
    let calm = me.edit.is_none() && me.sh.popup.is_none();
    let over = Some(me.sh.pointer).filter(|_| calm && me.over && me.drag.is_none()).and_then(|(x, y)| match me.grid.at(x, y) {
        Some(lite_ui::grid::Hit::Cell(r, c)) => Some((r, c)),
        _ => None,
    });
    let active = me.active;
    let x = &me.d.sheet().extras;
    let mut cells: Vec<(usize, usize)> = x.notes.iter().filter(|(_, n)| n.shown).filter_map(|(k, _)| parse_ref(k)).map(|p| (p.row as usize - 1, p.col as usize)).filter(|p| *p != active).collect();
    cells.extend(over.filter(|p| *p != active && !cells.contains(p)));
    cells.push(active);
    let mut tips = Vec::new();
    for (r, c) in cells {
        if !me.on_view(r, c) {
            continue;
        }
        let p = Pos { row: r as u32 + 1, col: c as u32 };
        let here = (r, c) == active;
        let hint = x.check(p).filter(|_| here).map(|c| &c.hint).filter(|h| !h.0.is_empty() || !h.1.is_empty());
        let note = x.notes.get(&ref_name(p)).filter(|n| calm || n.shown);
        let link = x.link(p).filter(|_| calm).map(|l| if l.tip.is_empty() { l.target.trim_start_matches('#') } else { &l.tip });
        let title = hint.map(|h| h.0.as_str()).filter(|t| !t.is_empty()).or(note.map(|n| n.author.as_str())).unwrap_or("");
        let body: Vec<&str> = [hint.map(|h| h.1.as_str()), note.map(|n| n.text.as_str()), link].into_iter().flatten().filter(|s| !s.is_empty()).collect();
        if !title.is_empty() || !body.is_empty() {
            tips.push(((r, c), Tip::new(title, body.join("\n"))));
        }
    }
    if x.check(Pos { row: active.0 as u32 + 1, col: active.1 as u32 }).is_some_and(|c| c.arrow && c.lists()) && me.chart.is_none() && me.on_view(active.0, active.1) {
        let (q, v) = (me.grid.whole(active.0, active.1), me.lay_grid);
        let s = (q.3 - 2.0).clamp(10.0, 20.0 * me.zoom.max(1.0));
        let x = if q.0 + q.2 + s > v.0 + v.2 { v.0 + v.2 - s - 2.0 } else { q.0 + q.2 + 1.0 };
        me.arrow = Some((x, q.1 + q.3 - s - 1.0, s, s));
    }
    for ((r, c), mut tip) in tips {
        let mut q = me.grid.whole(r, c);
        if let Some(a) = me.arrow.filter(|_| (r, c) == active) {
            q.2 = q.2.max(a.0 + a.2 - q.0);
        }
        tip.place(&me.sh.text, q, me.lay_grid);
        me.tips.push(tip);
    }
}

/// How far a cell's text may run over empty cells to its right (its own width when
/// it fits, wraps or is not on the left).
#[allow(clippy::too_many_arguments)]
fn run_room(grid: &lite_ui::grid::Grid, d: &mut crate::doc::Doc, r: usize, c: usize, cols: usize, s: &Rc<Shown>, text: &Text, size: f32) -> f32 {
    let q = grid.cell(r, c);
    if grid.leftward || s.align != 0 || s.look.as_ref().is_some_and(|l| l.wrap || l.turn != 0) || text.width(&s.text, size * s.size, s.weight) + 8.0 <= q.2 {
        return q.2;
    }
    let mut w = q.2;
    for n in c + 1..(c + 14).min(cols) {
        if !d.shown(r, n).text.is_empty() {
            break;
        }
        w += grid.cell(r, n).2;
    }
    w
}

/// A cell whose letters do not all look the same. `base`: the size of the workbook's
/// letters, the ink of those without a color, and the room a picture takes.
#[allow(clippy::too_many_arguments)]
fn rich_text(cv: &mut Canvas, text: &mut Text, q: R, s: &Shown, runs: &[Piece], (base, ink, aside): (f32, Color, f32), z: f32, room: f32, ground: Color) {
    let filled = s.look.as_ref().is_some_and(|l| hex(&l.fill).is_some());
    let look = s.look.as_ref();
    let pad = 4.0 * z;
    let indent = look.map_or(0.0, |l| f32::from(l.indent)) * 9.0 * z + if s.align == 0 { aside } else { 0.0 };
    let max = (room - 2.0 * pad - indent).max(1.0);
    let wraps = look.is_some_and(|l| l.wrap);
    let small = |p: &Piece| base * p.size * if p.look.raised == 0 { 1.0 } else { 0.62 };
    // Words, each of one piece or several, laid into lines.
    type Part<'a> = (&'a Piece, &'a str, f32);
    let mut lines: Vec<(Vec<Part>, f32)> = vec![(Vec::new(), 0.0)];
    let mut word: Vec<Part> = Vec::new();
    fn end_word<'a>(word: &mut Vec<Part<'a>>, lines: &mut Vec<(Vec<Part<'a>>, f32)>, wraps: bool, max: f32) {
        let wide: f32 = word.iter().map(|w| w.2).sum();
        let line = lines.last_mut().expect("a line");
        if wraps && !line.0.is_empty() && line.1 + wide > max {
            lines.push((Vec::new(), 0.0));
        }
        let line = lines.last_mut().expect("a line");
        line.1 += wide;
        line.0.append(word);
    }
    for p in runs {
        for t in p.text.split_inclusive([' ', '\n']) {
            let shown = t.trim_end_matches('\n');
            word.push((p, shown, text.width(shown, small(p), p.weight)));
            if t.ends_with([' ', '\n']) {
                end_word(&mut word, &mut lines, wraps, max);
            }
            if t.ends_with('\n') {
                lines.push((Vec::new(), 0.0));
            }
        }
    }
    end_word(&mut word, &mut lines, wraps, max);
    let high = |l: &[Part]| l.iter().map(|p| base * p.0.size).fold(0.0, f32::max).max(if l.is_empty() { base } else { 0.0 }) * 1.3;
    let mut whole: f32 = lines.iter().map(|l| high(&l.0)).sum();
    while lines.len() > 1 && whole > q.3 {
        whole -= lines.pop().map_or(0.0, |l| high(&l.0));
    }
    let mut top = match look.and_then(|l| l.valign.as_deref()) {
        Some("top") => q.1 + 2.0,
        Some("bottom") => q.1 + q.3 - whole - 2.0,
        None if q.3 > whole + 14.0 * z => q.1 + q.3 - whole - 3.0 * z,
        _ => q.1 + (q.3 - whole) / 2.0,
    };
    for (line, wide) in &lines {
        let line_h = high(line);
        let base_y = (top + line_h * 0.5 + line_h / 1.3 * 0.36).round();
        let wide = wide.min(max);
        let mut x = match s.align {
            1 => q.0 + (q.2 - wide) / 2.0,
            2 => q.0 + q.2 - pad - indent - wide - 1.0,
            _ => q.0 + pad + indent,
        }
        .max(q.0 + 1.0);
        let stop = x + max;
        for (p, t, _) in line {
            if x >= stop {
                break;
            }
            let size = base * p.size;
            let color = hex(&p.look.color).map_or(ink, |c| if filled { c } else { on_dark(c, ground) });
            let y = base_y - f32::from(p.look.raised) * size * if p.look.raised > 0 { 0.35 } else { 0.12 };
            let end = text.draw_fit(cv, t, x, y, small(p), p.weight, color, stop - x);
            for (on, y) in [(p.look.u, y + 2.0), (p.look.s, y - small(p) * 0.3)] {
                if on {
                    fill_rect(cv, x, y.round(), end - x, z.max(1.0).round(), color);
                }
            }
            x = end;
        }
        top += line_h;
    }
}

#[allow(clippy::too_many_arguments)]
pub fn cell(cv: &mut Canvas, text: &mut Text, k: &Colors, q: R, s: &Shown, size: f32, z: f32, room: f32) {
    let look = s.look.as_ref();
    let fill = look.and_then(|l| hex(&l.fill));
    if let Some(f) = fill {
        // Over the lines of the grid too, as the programs these files come from.
        fill_rect(cv, q.0, q.1, q.2, q.3, f);
    }
    if let Some(b) = &s.bar {
        marks::bar(cv, q, b, z);
    }
    if let Some(p) = &s.spark {
        marks::spark(cv, q, p, z, &|c| if fill.is_some() { c } else { on_dark(c, k.ground) });
    }
    let mut aside = 0.0;
    if let Some((set, i)) = &s.icon {
        let side = (size * 1.05).min(q.3 - 4.0).max(4.0);
        // At the foot of a high cell, beside its text.
        let y = if q.3 > size * 1.3 + 14.0 * z { q.1 + q.3 - size * 0.65 - 3.0 * z } else { q.1 + q.3 / 2.0 };
        marks::picture(cv, set, *i, (q.0 + 4.0 * z + side / 2.0, y), side);
        aside = side + 4.0 * z;
    }
    if !s.text.is_empty() {
        let size = size * s.size;
        // Ink that reads on the fill when none was chosen.
        let own = |c: Color| if fill.is_some() { c } else { on_dark(c, k.ground) };
        let ink = hex(&s.color).or_else(|| look.and_then(|l| hex(&l.color))).map(own).unwrap_or(match fill {
            Some(f) if f.red() * 0.3 + f.green() * 0.59 + f.blue() * 0.11 > 0.55 => Color::from_rgba8(20, 22, 28, 255),
            Some(_) => Color::WHITE,
            None if s.error => theme::current().color("palette.danger"),
            None if s.link => k.accent,
            None => k.ink,
        });
        let w = s.weight;
        if let Some(turn) = look.map(|l| l.turn).filter(|t| *t != 0) {
            turned_text(cv, text, q, s, (size, w, ink), turn, z);
            if let Some(b) = look.and_then(|l| l.border.as_ref()) {
                borders(cv, k, q, b, fill.is_some());
            }
            return;
        }
        if let Some(runs) = &s.runs {
            rich_text(cv, text, q, s, runs, (size / s.size, ink, aside), z, room, k.ground);
            if let Some(b) = look.and_then(|l| l.border.as_ref()) {
                borders(cv, k, q, b, fill.is_some());
            }
            return;
        }
        let pad = 4.0 * z;
        let indent = look.map_or(0.0, |l| f32::from(l.indent)) * 9.0 * z + if s.align == 0 { aside } else { 0.0 };
        let max = (room - 2.0 * pad - indent).max(1.0);
        let line = size * 1.3;
        let mut spans = Vec::new();
        if look.is_some_and(|l| l.wrap) || s.text.contains('\n') {
            text.wrap(&s.text, size, w, max, &mut spans);
            spans.truncate((q.3 / line).max(1.0) as usize);
        } else {
            spans.push((0, s.text.len()));
        }
        let high = spans.len() as f32 * line;
        let top = match look.and_then(|l| l.valign.as_deref()) {
            Some("top") => q.1 + 2.0,
            Some("bottom") => q.1 + q.3 - high - 2.0,
            Some(_) => q.1 + (q.3 - high) / 2.0,
            // By itself a text stands at the foot of a high cell.
            None if q.3 > high + 14.0 * z => q.1 + q.3 - high - 3.0 * z,
            None => q.1 + (q.3 - high) / 2.0,
        };
        for (n, (a, e)) in spans.iter().enumerate() {
            // The spaces after a number keep it in line with those above and below.
            let part = if s.number { &s.text[*a..*e] } else { s.text[*a..*e].trim_end() };
            let base = (top + line * n as f32 + line * 0.5 + size * 0.36).round();
            let tw = text.width(part, size, w);
            // A number cut short would read as another number.
            let hashes;
            let (part, tw) = if tw > max && (s.number || s.align == 2 && part.ends_with(|c: char| c.is_ascii_digit() || c == '%' || c == '€')) {
                hashes = "#".repeat((max / text.width("#", size, w)).max(1.0) as usize);
                (hashes.as_str(), text.width(&hashes, size, w))
            } else {
                // What the format fills up stands at the left, the rest at the right.
                let filled = s.fill.filter(|f| spans.len() == 1 && tw < max && part.is_char_boundary(f.0));
                if let Some((at, with)) = filled {
                    let (left, right) = part.split_at(at);
                    let wide = text.width(right, size, w);
                    let from = text.draw_fit(cv, left, q.0 + pad, base, size, w, ink, max);
                    if with != ' ' {
                        let one = text.width(with.encode_utf8(&mut [0; 4]), size, w).max(1.0);
                        let many = ((q.0 + q.2 - pad - 1.0 - wide - from) / one).max(0.0) as usize;
                        text.draw_fit(cv, &with.to_string().repeat(many), from, base, size, w, ink, max);
                    }
                    (right, wide)
                } else {
                    (part, tw.min(max))
                }
            };
            let to_the_right = s.fill.is_some() && spans.len() == 1;
            let x = match s.align {
                _ if to_the_right => q.0 + q.2 - pad - tw - 1.0,
                1 => q.0 + (q.2 - tw) / 2.0,
                2 => q.0 + q.2 - pad - indent - tw - 1.0,
                _ => q.0 + pad + indent,
            };
            let end = text.draw_fit(cv, part, x.max(q.0 + 1.0), base, size, w, ink, max.max(1.0));
            let mut rule = |y: f32| fill_rect(cv, x, y.round(), end - x, (z).max(1.0).round(), ink);
            if look.is_some_and(|l| l.u) {
                rule(base + 2.0);
            }
            if look.is_some_and(|l| l.s) {
                rule(base - size * 0.3);
            }
        }
    }
    if let Some(b) = look.and_then(|l| l.border.as_ref()) {
        borders(cv, k, q, b, fill.is_some());
    }
}

/// A text that stands turned in its cell, or with its letters one under the other.
fn turned_text(cv: &mut Canvas, text: &mut Text, q: R, s: &Shown, (size, w, ink): (f32, Weight, Color), turn: i16, z: f32) {
    let line = size * 1.3;
    let look = s.look.as_ref();
    let top = |high: f32| match look.and_then(|l| l.valign.as_deref()) {
        Some("top") => q.1 + 3.0 * z,
        Some("middle") => q.1 + (q.3 - high) / 2.0,
        _ => q.1 + q.3 - high - 3.0 * z,
    };
    let left = |wide: f32| match s.align {
        0 => q.0 + 3.0 * z,
        1 => q.0 + (q.2 - wide) / 2.0,
        _ => q.0 + q.2 - wide - 4.0 * z,
    };
    if turn == STACKED {
        let step = size * 1.15;
        let y = top(step * s.text.chars().count() as f32).max(q.1);
        let x = left(size) + size / 2.0;
        clipped(cv, (q.0, q.1, q.2 - 1.0, q.3 - 1.0), |cv| {
            for (n, c) in s.text.chars().enumerate() {
                text.draw_center(cv, c.encode_utf8(&mut [0; 4]), x, (y + step * n as f32 + size * 0.95).round(), size, w, ink);
            }
        });
        return;
    }
    let upright = turn.abs() == 90;
    let mut spans = Vec::new();
    if upright && look.is_some_and(|l| l.wrap) || s.text.contains('\n') {
        text.wrap(&s.text, size, w, if upright { (q.3 - 6.0 * z).max(size) } else { f32::MAX }, &mut spans);
    } else {
        spans.push((0, s.text.len()));
    }
    let lines: Vec<(&str, f32)> = spans.iter().map(|(a, b)| s.text[*a..*b].trim_end()).map(|t| (t, text.width(t, size, w))).collect();
    let (tw, th) = (lines.iter().map(|l| l.1).fold(1.0, f32::max) + 2.0, line * lines.len() as f32);
    let (sin, cos) = f32::from(turn).to_radians().sin_cos();
    let (bw, bh) = (tw * cos.abs() + th * sin.abs(), tw * sin.abs() + th * cos.abs());
    let at = (left(bw) + bw / 2.0, top(bh) + bh / 2.0);
    let area = if upright { (q.0, q.1, q.2 - 1.0, q.3 - 1.0) } else { (q.0 - bw, q.1, q.2 + 2.0 * bw, q.3 - 1.0) };
    clipped(cv, area, |cv| {
        turned(cv, (tw, th), at, f32::from(turn), |cv| {
            for (n, (t, _)) in lines.iter().enumerate() {
                let base = line * n as f32 + line * 0.5 + size * 0.36;
                let end = text.draw(cv, t, 1.0, base, size, w, ink);
                if look.is_some_and(|l| l.u) {
                    fill_rect(cv, 1.0, base + 2.0, end - 1.0, z.max(1.0), ink);
                }
                if look.is_some_and(|l| l.s) {
                    fill_rect(cv, 1.0, base - size * 0.3, end - 1.0, z.max(1.0), ink);
                }
            }
        });
    });
}

pub fn kind_of(k: &str, hole: bool) -> plot::Kind {
    match k {
        "bar" => plot::Kind::Bar,
        "line" => plot::Kind::Line,
        "area" => plot::Kind::Area,
        "pie" if hole => plot::Kind::Ring,
        "pie" => plot::Kind::Pie,
        "scatter" => plot::Kind::Scatter,
        "radar" => plot::Kind::Radar,
        _ => plot::Kind::Column,
    }
}

/// A chart on paper: its card is a plain frame.
pub fn chart(cv: &mut Canvas, text: &mut Text, d: &mut crate::doc::Doc, ch: &lite_calc_core::workbook::Chart, r: R, k: &Colors, z: f32) {
    let data = d.chart_data(ch);
    let loc = d.loc;
    fill_rect(cv, r.0 - 1.0, r.1 - 1.0, r.2 + 2.0, r.3 + 2.0, k.line);
    fill_rect(cv, r.0, r.1, r.2, r.3, k.ground);
    plot::paint(cv, text, r, &data.plot(&ch.title), k.ground, k.ink, z, &|n| loc.number(n), "");
}

fn borders(cv: &mut Canvas, k: &Colors, q: R, b: &Borders, filled: bool) {
    let mut side = |s: &Option<String>, r: &dyn Fn(f32) -> R, across: bool| {
        let Some((s, color)) = s.as_deref().map(border_parts) else { return };
        let ink = color.and_then(|c| hex(&Some(c.to_string()))).map_or(k.ink, |c| if filled { c } else { on_dark(c, k.ground) });
        let w = match s {
            "medium" => 2.0,
            "thick" => 3.0,
            _ => 1.0,
        };
        let r = r(w);
        if s == "dashed" {
            let len = if across { r.2 } else { r.3 };
            let mut at = 0.0;
            while at < len {
                let n = 4.0f32.min(len - at);
                if across { fill_rect(cv, r.0 + at, r.1, n, r.3, ink) } else { fill_rect(cv, r.0, r.1 + at, r.2, n, ink) }
                at += 7.0;
            }
        } else {
            fill_rect(cv, r.0, r.1, r.2, r.3, ink);
        }
    };
    side(&b.top, &|w| (q.0 - 1.0, q.1 - 1.0, q.2 + 1.0, w), true);
    side(&b.bottom, &|w| (q.0 - 1.0, q.1 + q.3 - w, q.2 + 1.0, w), true);
    side(&b.left, &|w| (q.0 - 1.0, q.1 - 1.0, w, q.3 + 1.0), false);
    side(&b.right, &|w| (q.0 + q.2 - w, q.1 - 1.0, w, q.3 + 1.0), false);
}

/// Where the cell being edited shows its text: it grows to the right.
pub fn edit_rect(me: &Calc) -> Option<R> {
    let e = me.edit.as_ref()?;
    let q = me.grid.whole(e.at.0, e.at.1);
    let v = me.lay_grid;
    let _cell = theme::unscaled();
    let want = me.sh.text.width(e.field.text(), CELL_TEXT * me.zoom, Weight::Regular) + 22.0;
    let w = q.2.max(want).min(v.0 + v.2 - q.0).max(q.2.min(40.0));
    Some((q.0 - 1.0, q.1 - 1.0, w + 1.0, q.3 + 1.0))
}

pub fn paint_edit(me: &mut Calc, cv: &mut Canvas) {
    let Some(r) = edit_rect(me) else { return };
    let v = me.lay_grid;
    let heads = me.grid.heads();
    if r.1 < v.1 + heads.1 - 2.0 || r.0 < v.0 + heads.0 - 2.0 || r.1 > v.1 + v.3 {
        return;
    }
    let th = theme::current();
    fill_rect(cv, r.0 - 1.0, r.1 - 1.0, r.2 + 2.0, r.3 + 2.0, th.color("palette.accent"));
    fill_rect(cv, r.0 + 1.0, r.1 + 1.0, r.2 - 2.0, r.3 - 2.0, opaque());
    let Some(e) = &me.edit else { return };
    // The cell's own size, whatever the interface's.
    let _cell = theme::unscaled();
    e.field.paint_bare(cv, &mut me.sh.text, r, CELL_TEXT * me.zoom, "");
}

pub fn paint_bar(me: &mut Calc, cv: &mut Canvas) {
    let r = me.lay_bar;
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
    fill_rect(cv, r.0, r.1, r.2, r.3, opaque());
    let base = (r.1 + r.3 / 2.0 + 4.5).round();
    let name = block_name(me.sel());
    let name_w = name_w(me);
    me.sh.text.draw_fit(cv, &name, r.0 + 12.0, base, 12.5, Weight::Medium, fg, name_w - 16.0);
    let parts = me.parts.clone();
    for (b, h) in parts {
        let hv = if me.hover == Some(h) { 1.0 } else { 0.0 };
        match h {
            Hit::Formula => {
                fill_rrect(cv, b.0, b.1, b.2, b.3, th.pill(b.3).min(10.0), th.color("palette.soft"));
                if let Some(e) = &me.edit {
                    e.field.paint_bare(cv, &mut me.sh.text, (b.0 + 2.0, b.1, b.2 - 4.0, b.3), 13.0, "");
                    continue;
                }
                let (rr, c) = me.active;
                let raw = me.d.loc.editable(me.d.raw(rr, c), me.d.value(rr, c), me.look.num.as_ref());
                let (s, ink) = if raw.is_empty() { (t("plugin.calc.formula.placeholder").to_string(), fade(muted, 0.7)) } else { (raw.replace('\n', " "), fg) };
                me.sh.text.draw_fit(cv, &s, b.0 + 6.0, base, 13.0, Weight::Regular, ink, b.2 - 12.0);
            }
            Hit::Cancel => tool_button(cv, b.0 + 14.0, b.1 + 14.0, 26.0, ui_icons::close, muted, hv),
            Hit::Take => tool_button(cv, b.0 + 14.0, b.1 + 14.0, 26.0, ui_icons::check, th.color("palette.accent"), hv),
            _ => {}
        }
    }
}

pub fn paint_tabs(me: &mut Calc, cv: &mut Canvas) {
    let r = me.lay_tabs;
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
    fill_rect(cv, r.0, r.1, r.2, r.3, opaque());
    for (b, h) in &me.parts {
        let hv = if me.hover == Some(*h) { 1.0 } else { 0.0 };
        let (cx, cy) = (b.0 + b.2 / 2.0, b.1 + b.3 / 2.0);
        match h {
            Hit::Tab(i) => {
                let on = *i == me.d.wb.active;
                if on || hv > 0.0 {
                    fill_rrect(cv, b.0, b.1, b.2, b.3, th.pill(b.3), if on { th.color("palette.soft2") } else { fade(fg, 0.07) });
                }
                if let Some(c) = hex(&me.d.wb.sheets[*i].setup.tab) {
                    fill_rrect(cv, b.0 + 10.0, b.1 + b.3 - 3.0, b.2 - 20.0, 2.0, 1.0, c);
                }
                let muted = if me.d.wb.sheets[*i].hidden { fade(muted, 0.55) } else { muted };
                let name = &me.d.wb.sheets[*i].name;
                me.sh.text.draw_fit(cv, name, b.0 + 12.0, (cy + 4.5).round(), 12.5, if on { Weight::Medium } else { Weight::Regular }, if on { fg } else { muted }, b.2 - 20.0);
            }
            Hit::AddSheet => tool_button(cv, cx, cy, 26.0, ui_icons::plus, muted, hv),
            Hit::TabsBack => tool_button(cv, cx, cy, 24.0, ui_icons::chevron_left, muted, hv),
            Hit::TabsOn => tool_button(cv, cx, cy, 24.0, ui_icons::chevron_right, muted, hv),
            _ => {}
        }
    }
}
