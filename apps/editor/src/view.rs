//! Layout and painting: the top of the window (the strip of open files and, at its
//! right, what can be done with the one shown), the find bar,
//! the outside-change banner, the text (and the Markdown preview), the status
//! line, the empty state, then the menus, dialogs, the file chooser and the
//! toast. Every part is placed in [`Editor::relayout`]; a paint draws only the
//! parts inside the damaged area.

use lite_ui::app::Cx;
use lite_ui::button::{tool_button, ICON};
use lite_ui::canvas::{clipped, fill_rect};
use lite_ui::color::fade;
use lite_ui::compact::{self, Action};
use lite_ui::data;
use lite_ui::field;
use lite_ui::geom::inside;
use lite_ui::icons::IconFn;
use lite_ui::richtext;
use lite_ui::parts;
use lite_ui::tabs::{Mark, StripHit};
use lite_ui::text::{baseline, Weight};
use lite_ui::tiny_skia::Color;
use lite_ui::{chrome, i18n, theme, top, widgets, Canvas, R};

use crate::highlight::Deco;
use crate::icons;
use crate::preview::{self, Preview};
use crate::syntax;
use crate::tab::Disk;
use crate::{files, t, Act, Dialog, Editor, Focus, Hit};

pub const HEADER: f32 = top::H;
pub const FIND_ROW: f32 = 44.0;
pub const BANNER: f32 = 52.0;
pub const STATUS: f32 = 30.0;
/// The files keep at least this share of the top; the buttons that do not fit beside
/// them go under More.
const STRIP_SHARE: f32 = 0.46;
/// A recent file on the empty page.
const RECENT_H: f32 = parts::ROW_TWO;
const BTN: f32 = 32.0;
const CHIPS: [&str; 3] = ["Aa", "W", ".*"];
/// Under this width the status line drops its line endings, encoding and size.
const META_MIN: f32 = 520.0;
/// The find field's least width before the controls wrap under it.
const FIELD_MIN: f32 = 140.0;
/// The preview sits beside the text from this body width.
const SPLIT_MIN: f32 = 640.0;

fn c(key: &str) -> Color {
    theme::current().color(key)
}

/// The toolbar's actions (LiteAura's bar; a phone moves Save as, Recent and
/// the text size into More, with New, Save all, Replace and Show in Files).
pub fn actions(ed: &Editor) -> Vec<Action<'static, Act>> {
    actions_of(ed, ed.lay.compact)
}

/// The bar's actions; a compact bar's menu has some more.
pub fn actions_of(ed: &Editor, compact: bool) -> Vec<Action<'static, Act>> {
    let has = ed.tab().is_some();
    let md = ed.tab().is_some_and(|t| t.lang() == "markdown");
    let fold = |a: Action<'static, Act>| if compact { a.in_menu() } else { a };
    let mut v = vec![
        Action::icon(Act::Open, icons::folder_open as IconFn, t("plugin.editor.action.open")),
        Action::icon(Act::Save, icons::save, t("plugin.editor.action.save")).keep().disabled(!has),
        fold(Action::icon(Act::SaveAs, icons::download, t("plugin.editor.action.saveAs")).disabled(!has)),
        fold(Action::icon(Act::Recent, icons::history, t("plugin.editor.action.recent"))),
        Action::icon(Act::Find, icons::search, t("plugin.editor.action.find")).disabled(!has),
        Action::icon(Act::GoTo, icons::list_ordered, t("plugin.editor.action.goTo")).disabled(!has),
        Action::icon(Act::Wrap, icons::align_left, t("plugin.editor.action.wrap")).active(ed.prefs.wrap),
        fold(Action::icon(Act::Smaller, icons::zoom_out, t("plugin.editor.action.fontSmaller"))),
        fold(Action::icon(Act::Bigger, icons::zoom_in, t("plugin.editor.action.fontBigger"))),
    ];
    if md {
        v.push(Action::icon(Act::Preview, icons::eye, t("plugin.editor.action.preview")).active(ed.preview_shown()));
    }
    if compact {
        v.push(Action::icon(Act::New, icons::plus, t("plugin.editor.action.new")).in_menu());
        v.push(Action::icon(Act::SaveAll, icons::save, t("plugin.editor.action.saveAll")).in_menu().disabled(!ed.tabs.iter().any(|t| t.dirty())));
        v.push(Action::icon(Act::Replace, icons::pencil, t("plugin.editor.action.replace")).in_menu().disabled(!has));
        v.push(Action::icon(Act::Reveal, icons::folder, t("plugin.editor.action.reveal")).in_menu().disabled(ed.tab().is_none_or(|t| t.path.is_none())));
    }
    v
}

/// The status line's texts: the position, and the line endings, encoding and size.
pub fn status_text(ed: &Editor) -> (String, String) {
    let Some(tab) = ed.tab() else { return (String::new(), String::new()) };
    let buf = tab.view.buffer();
    let cur = tab.view.cursor();
    let line = buf.line(cur.line);
    let col = line.get(..cur.col.min(line.len())).map_or(cur.col, |s| s.chars().count()) + 1;
    let (a, b) = tab.view.selection();
    let ln = (cur.line + 1).to_string();
    let col = col.to_string();
    let pos = if b > a {
        // Characters, as LiteAura counts them; a huge selection counts its bytes.
        let n = if b - a <= 1 << 20 { buf.slice(a, b).chars().count() } else { b - a };
        i18n::tf("plugin.editor.status.positionSelected", &[("line", &ln), ("column", &col), ("n", &n.to_string())])
    } else {
        i18n::tf("plugin.editor.status.position", &[("line", &ln), ("column", &col)])
    };
    let eol = if tab.eol.as_str() == "crlf" { "CRLF" } else { "LF" };
    let enc = if tab.encoding.as_str() == "latin1" { "Latin-1" } else { "UTF-8" };
    (pos, format!("{eol}  {enc}  {}px", ed.prefs.font))
}

/// Where hit `h` is on screen (to repaint its hover).
pub fn rect_of(ed: &Editor, h: Hit) -> Option<R> {
    match h {
        Hit::Tab(i) | Hit::TabClose(i) => ed.strip.rect_of(StripHit::Tab(i)),
        Hit::TabAdd => ed.strip.rect_of(StripHit::Add),
        Hit::Act(a) => ed.bar.rect_of(a),
        Hit::More => ed.bar.more,
        Hit::Lang => Some(ed.lay.lang),
        _ => ed.lay.parts.iter().find(|(_, x)| *x == h).map(|(r, _)| *r),
    }
}

impl Editor {
    /// Whether the preview shows (beside the text, or over it when narrow).
    pub fn preview_shown(&self) -> bool {
        self.prefs.preview && self.tab().is_some_and(|t| t.lang() == "markdown" && t.view.buffer().len() <= preview::MAX_SOURCE)
    }

    /// Places everything for the window's size and state, then repaints it all.
    pub fn relayout(&mut self, cx: &mut Cx<Self>) {
        let (w, h) = (self.w, self.h);
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let compact = compact::is_compact(w);
        let l = &mut self.lay;
        l.compact = compact;
        l.parts.clear();
        // The window controls come first (lite-ui's chrome), then the files, and the
        // actions at the right end.
        let (left, end) = (chrome::inset(w), w - chrome::left(w));
        l.strip = (0.0, 0.0, w, HEADER);
        let titles: Vec<String> = self.tabs.iter().map(|t| t.title()).collect();
        let names: Vec<&str> = titles.iter().map(String::as_str).collect();
        let acts = actions(self);
        let all = acts.iter().filter(|a| !a.in_menu).count() as f32 * (ICON + 4.0);
        let least = if w <= chrome::NARROW { 2.0 * (ICON + 4.0) } else { all.min((end - left) * (1.0 - STRIP_SHARE)) };
        self.strip.layout(&self.text, left, end - least - 8.0, top::CY, &names, self.active, w <= chrome::NARROW);
        let bx = self.strip.end() + 8.0;
        self.lay.bar = (bx, top::CY - ICON / 2.0, (end - bx).max(ICON), ICON);
        self.bar.layout(&self.text, &acts, self.lay.bar, compact);
        self.shown_dirty = self.tabs.iter().map(crate::tab::Tab::unsaved).collect();
        let mut y = HEADER;
        let has = !self.tabs.is_empty();
        // The find bar.
        // The find bar: the field, then the chips, the count and the buttons on
        // its row; a narrow window wraps them under the field (LiteAura's find
        // row is a wrapping flex row, the field at least 140 px).
        // The count is as wide as its longest text (LiteAura: at least 64 px, 44 when narrow).
        let sample = i18n::tf("plugin.editor.find.count", &[("n", "9999"), ("total", "9999")]);
        let longest = [t("plugin.editor.find.none"), sample.as_str()].iter().map(|s| self.text.width(s, 12.0, Weight::Regular)).fold(0.0, f32::max);
        let count_w = (longest + 10.0).ceil().clamp(if w <= META_MIN { 44.0 } else { 64.0 }, 140.0);
        let chips_w: f32 = CHIPS.iter().map(|c| data::chip_width(&self.text, c, false, false) + 4.0).sum();
        let controls = 4.0 * (BTN + 4.0) + count_w + chips_w;
        let wrapped = w - 16.0 - 4.0 - controls < FIELD_MIN;
        let rows = if self.find.open && has { 1 + usize::from(wrapped) + usize::from(self.find.replace) } else { 0 };
        self.lay.find = (0.0, y, w, rows as f32 * FIND_ROW);
        if rows > 0 {
            let by = y + ((FIND_ROW - BTN) / 2.0).round();
            let cy = if wrapped { by + FIND_ROW } else { by };
            let mut x = w - 8.0;
            fn right(x: &mut f32, by: f32, wd: f32, hit: Hit, parts: &mut Vec<(R, Hit)>) {
                *x -= wd;
                parts.push(((*x, by, wd, BTN), hit));
                *x -= 4.0;
            }
            let parts = &mut self.lay.parts;
            let from = parts.len();
            right(&mut x, cy, BTN, Hit::FindClose, parts);
            right(&mut x, cy, BTN, Hit::ReplToggle, parts);
            right(&mut x, cy, BTN, Hit::Next, parts);
            right(&mut x, cy, BTN, Hit::Prev, parts);
            x -= count_w;
            for (i, hit) in [Hit::Regex, Hit::Word, Hit::Case].into_iter().enumerate() {
                let cw = data::chip_width(&self.text, CHIPS[2 - i], false, false);
                right(&mut x, cy, cw, hit, parts);
            }
            if wrapped {
                // Wrapped controls start at the left, as a flex row does.
                let shift = (x + 4.0 - 8.0).max(0.0);
                for (r, _) in &mut parts[from..] {
                    r.0 -= shift;
                }
            }
            let fw = if wrapped { w - 16.0 } else { (x - 8.0 - 4.0).max(80.0) };
            let field_r = (8.0, by, fw, BTN);
            parts.push((field_r, Hit::Search));
            if let Some(cl) = field::search_parts(field_r, !self.find.query.is_empty()).clear {
                parts.push((cl, Hit::SearchClear));
            }
            if self.find.replace {
                let by2 = cy + FIND_ROW;
                let mut x2 = w - 8.0 - BTN;
                parts.push(((x2, by2, BTN, BTN), Hit::ReplAll));
                x2 -= 4.0 + BTN;
                parts.push(((x2, by2, BTN, BTN), Hit::ReplOne));
                parts.push(((8.0, by2, (x2 - 12.0).max(80.0), BTN), Hit::ReplField));
            }
        }
        y += self.lay.find.3;
        // The banner.
        let disk = self.tab().map_or(Disk::Fine, |t| t.disk);
        self.lay.banner = (0.0, y, w, if disk == Disk::Fine { 0.0 } else { BANNER });
        if disk != Disk::Fine {
            let by = y + ((BANNER - BTN) / 2.0).round();
            self.lay.parts.push(((w - 16.0 - BTN, by, BTN, BTN), Hit::Keep));
            if disk == Disk::Changed {
                self.lay.parts.push(((w - 20.0 - 2.0 * BTN, by, BTN, BTN), Hit::Reload));
            }
            y += BANNER;
        }
        // The status line and the body.
        self.lay.status = if has { (0.0, h - STATUS, w, STATUS) } else { (0.0, h, w, 0.0) };
        let bottom = h - self.lay.status.3;
        self.lay.body = (0.0, y, w, (bottom - y).max(0.0));
        let body = self.lay.body;
        let shown = self.preview_shown();
        if shown && !compact && body.2 >= SPLIT_MIN {
            let half = (body.2 / 2.0).round();
            self.lay.edit = (0.0, y, half, body.3);
            self.lay.preview = (half, y, body.2 - half, body.3);
        } else if shown && compact {
            // A phone shows one pane: the preview slides over the text.
            self.lay.edit = (0.0, y, 0.0, body.3);
            self.lay.preview = body;
        } else {
            self.lay.edit = body;
            self.lay.preview = (0.0, 0.0, 0.0, 0.0);
            self.preview.clear();
        }
        if has {
            // The language button sits left of the meta.
            let meta = status_text(self).1;
            let meta_w = if w > META_MIN { self.text.width(&meta, 12.0, Weight::Regular) + 16.0 } else { 0.0 };
            let lang = self.tab().map_or("", |t| syntax::by_id(t.lang()).name);
            let lw = self.text.width(lang, 12.0, Weight::Medium) + 20.0;
            self.lay.lang = (w - 8.0 - meta_w - lw, h - STATUS + 3.0, lw, STATUS - 6.0);
        } else {
            self.lay.lang = (0.0, 0.0, 0.0, 0.0);
        }
        // The empty state.
        self.lay.empty = (0.0, 0.0, 0.0, 0.0);
        if !has {
            let ew = body.2.min(420.0);
            let eh = self.empty.layout(&self.text, "", ew);
            let (rows, row) = (self.recent.len().min(8), theme::line(RECENT_H));
            let total = eh + 14.0 + BTN + 22.0 + rows as f32 * row;
            let top = (body.1 + ((body.3 - total) / 2.0).max(16.0)).round();
            let x0 = ((w - ew) / 2.0).round();
            self.lay.empty = (x0, top, ew, eh);
            let by = top + eh + 14.0;
            let cxm = w / 2.0;
            self.lay.parts.push(((cxm - BTN - 4.0, by, BTN, BTN), Hit::New));
            self.lay.parts.push(((cxm + 4.0, by, BTN, BTN), Hit::Open));
            let mut ry = by + BTN + 22.0;
            for i in 0..rows {
                self.lay.parts.push(((x0, ry, ew, row), Hit::Recent(i)));
                ry += row;
            }
        }
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.view.compact = compact;
            tab.view.set_rect(self.lay.edit, &self.text);
        }
        self.status_key = status_text(self).0;
        self.fx.reset();
        cx.mark(self.id);
    }
}

// ---------- painting ----------

pub fn paint(ed: &mut Editor, cv: &mut Canvas) {
    let w = ed.w;
    let panel = c("palette.panel");
    let clip = cv.clip();
    // The text area paints its own paper: skip the fill for a typing frame.
    let in_text = ed.tab().is_some() && inside_r(ed.lay.edit, clip);
    if !in_text {
        lite_ui::glass::fill_window(cv, panel);
    }
    if cv.visible(0.0, 0.0, w, HEADER) {
        paint_header(ed, cv);
    }
    if ed.lay.find.3 > 0.0 && cv.visible(ed.lay.find.0, ed.lay.find.1, ed.lay.find.2, ed.lay.find.3) {
        paint_find(ed, cv);
    }
    if ed.lay.banner.3 > 0.0 && cv.visible(ed.lay.banner.0, ed.lay.banner.1, ed.lay.banner.2, ed.lay.banner.3) {
        paint_banner(ed, cv);
    }
    paint_body(ed, cv);
    let s = ed.lay.status;
    if s.3 > 0.0 && cv.visible(s.0, s.1, s.2, s.3) {
        paint_status(ed, cv);
    }
    paint_overlays(ed, cv);
}

fn inside_r(outer: R, r: R) -> bool {
    outer.2 > 0.0 && r.0 >= outer.0 && r.1 >= outer.1 && r.0 + r.2 <= outer.0 + outer.2 && r.1 + r.3 <= outer.1 + outer.3
}

fn paint_header(ed: &mut Editor, cv: &mut Canvas) {
    let fx = &ed.fx;
    let hover = |p: StripHit| match p {
        StripHit::Tab(i) => fx.get(Hit::Tab(i)),
        StripHit::Close(i) => fx.get(Hit::TabClose(i)),
        StripHit::Add => fx.get(Hit::TabAdd),
    };
    if !ed.tabs.is_empty() {
        let titles: Vec<String> = ed.tabs.iter().map(|t| t.title()).collect();
        let names: Vec<&str> = titles.iter().map(String::as_str).collect();
        let tabs = &ed.tabs;
        ed.strip.paint(cv, &mut ed.text, &names, |i| if tabs[i].unsaved() { Mark::Unsaved } else { Mark::Icon("ui/doc") }, hover);
    } else {
        ed.strip.paint(cv, &mut ed.text, &[], |_| Mark::Letter, hover);
    }
    let acts = actions(ed);
    let fx = &ed.fx;
    ed.bar.paint(cv, &mut ed.text, &acts, |k| fx.get(Hit::Act(k)), fx.get(Hit::More));
}

fn part(ed: &Editor, h: Hit) -> R {
    ed.lay.parts.iter().find(|(_, x)| *x == h).map_or((0.0, 0.0, 0.0, 0.0), |(r, _)| *r)
}

fn tool(cv: &mut Canvas, r: R, icon: IconFn, color: Color, hover: f32) {
    tool_button(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, BTN, icon, color, hover);
}

fn paint_find(ed: &mut Editor, cv: &mut Canvas) {
    let f = ed.lay.find;
    let muted = c("palette.muted");
    if !cv.visible(f.0, f.1, f.2, f.3) {
        return;
    }
    let fx = &ed.fx;
    let field_r = part(ed, Hit::Search);
    let mut q = ed.find.query.clone();
    q.focused = ed.focus == Focus::Find && ed.has_focus;
    let invalid = ed.find.opts.regex && !q.is_empty() && ed.find.re.is_none();
    field::search_bar(cv, &mut ed.text, field_r, &q, t("plugin.editor.find.placeholder"), fx.get(Hit::Search), fx.get(Hit::SearchClear));
    if invalid {
        let d = c("palette.danger");
        let (x, y, w, h) = field_r;
        lite_ui::canvas::fill_ring(cv, (x, y, w, h, h / 2.0), (x + 1.0, y + 1.0, w - 2.0, h - 2.0, h / 2.0 - 1.0), d);
    }
    let opts = ed.find.opts;
    for (i, (hit, on)) in [(Hit::Case, opts.case), (Hit::Word, opts.word), (Hit::Regex, opts.regex)].into_iter().enumerate() {
        let (r, a) = (part(ed, hit), ed.fx.get(hit));
        data::chip(cv, &mut ed.text, r, CHIPS[i], None, on, a, None);
    }
    // The count, right of the chips.
    let count = if q.is_empty() {
        String::new()
    } else if ed.find.found.ranges.is_empty() {
        t("plugin.editor.find.none").to_string()
    } else {
        let n = ed.find.found.ranges.len();
        let total = if n >= crate::find::MATCH_CAP { format!("{n}+") } else { n.to_string() };
        i18n::tf("plugin.editor.find.count", &[("n", &(ed.find.found.current.unwrap_or(0) + 1).to_string()), ("total", &total)])
    };
    let prev = part(ed, Hit::Prev);
    let regex_r = part(ed, Hit::Regex);
    let room = prev.0 - 4.0 - (regex_r.0 + regex_r.2 + 4.0);
    if !count.is_empty() {
        let tw = ed.text.width(&count, 12.0, Weight::Regular).min(room);
        ed.text.draw_fit(cv, &count, prev.0 - 6.0 - tw, prev.1 + prev.3 / 2.0 + 4.0, 12.0, Weight::Regular, muted, room);
    }
    let fx = &ed.fx;
    tool(cv, prev, icons::chevron_up, muted, fx.get(Hit::Prev));
    tool(cv, part(ed, Hit::Next), icons::chevron_down, muted, fx.get(Hit::Next));
    let rt = part(ed, Hit::ReplToggle);
    if ed.find.replace {
        widgets::highlight(cv, rt, BTN / 2.0, 1.0, 1.0);
    }
    tool(cv, rt, icons::pencil, if ed.find.replace { c("palette.accent") } else { muted }, fx.get(Hit::ReplToggle));
    tool(cv, part(ed, Hit::FindClose), icons::close, muted, fx.get(Hit::FindClose));
    if ed.find.replace {
        let r = part(ed, Hit::ReplField);
        let mut wf = ed.find.with.clone();
        wf.focused = ed.focus == Focus::Replace && ed.has_focus;
        wf.paint(cv, &mut ed.text, r, 13.5, t("plugin.editor.find.replacePlaceholder"));
        tool(cv, part(ed, Hit::ReplOne), icons::check, muted, fx.get(Hit::ReplOne));
        tool(cv, part(ed, Hit::ReplAll), icons::select_all, muted, fx.get(Hit::ReplAll));
    }
}

fn paint_banner(ed: &mut Editor, cv: &mut Canvas) {
    let b = ed.lay.banner;
    let Some(tab) = ed.tab() else { return };
    let changed = tab.disk == Disk::Changed;
    let warn = Color::from_rgba8(0xd9, 0xa4, 0x00, 255);
    lite_ui::canvas::fill_rrect(cv, b.0 + 8.0, b.1 + 4.0, b.2 - 16.0, b.3 - 8.0, theme::current().round(16.0), fade(warn, 0.14));
    lite_ui::icons::warning(cv, 30.0, b.1 + b.3 / 2.0, 18.0, warn);
    let msg = t(if changed { "plugin.editor.banner.changed" } else { "plugin.editor.banner.deleted" });
    let first_btn = if changed { part(ed, Hit::Reload) } else { part(ed, Hit::Keep) };
    let room = first_btn.0 - 8.0 - 50.0;
    ed.text.draw_fit(cv, msg, 50.0, baseline(b.1, b.3, 14.0), 14.0, Weight::Regular, c("palette.text"), room);
    let muted = c("palette.muted");
    if changed {
        tool(cv, part(ed, Hit::Reload), icons::refresh, muted, ed.fx.get(Hit::Reload));
    }
    tool(cv, part(ed, Hit::Keep), icons::check, muted, ed.fx.get(Hit::Keep));
}

fn paint_body(ed: &mut Editor, cv: &mut Canvas) {
    let body = ed.lay.body;
    if !cv.visible(body.0, body.1, body.2, body.3) {
        return;
    }
    if ed.tabs.is_empty() {
        return paint_empty(ed, cv);
    }
    let overlay = ed.dialog.is_some() || ed.chooser.is_some() || ed.menu.is_some() || ed.lang_menu.is_some();
    let focused = ed.has_focus && ed.focus == Focus::Editor && !overlay;
    let active = ed.active;
    let Editor { tabs, find, flash, text, styles, lay, preview, .. } = ed;
    let tab = &mut tabs[active];
    if lay.edit.2 > 0.0 && cv.visible(lay.edit.0, lay.edit.1, lay.edit.2, lay.edit.3) {
        tab.view.focused = focused;
        let fl = flash.as_ref().filter(|f| f.0 == tab.id).map(|f| (f.1, f.2));
        let matches = find.open.then_some(&find.found);
        let mut deco = Deco { hl: &mut tab.hl, matches, flash: fl };
        tab.view.paint(cv, text, &mut deco, styles);
    }
    let p = lay.preview;
    if p.2 > 0.0 && cv.visible(p.0, p.1, p.2, p.3) {
        paint_preview(cv, text, tab, preview, p);
    }
}

fn paint_preview(cv: &mut Canvas, text: &mut lite_ui::Text, tab: &mut crate::tab::Tab, pv: &mut Preview, r: R) {
    let base = (tab.view.font_size() + 1.0).max(13.0);
    let view = &tab.view;
    pv.ensure(&tab.id, view.revision(), || view.text(), r, base, text);
    clipped(cv, r, |cv| {
        fill_rect(cv, r.0, r.1, r.2, r.3, c("palette.panel"));
        let x = (r.0 + ((r.2 - pv.lay.width).max(40.0) / 2.0).min(28.0)).round();
        let y = r.1 + 20.0 - pv.scroll.offset();
        richtext::paint(cv, text, &pv.lay, (x, y), &Preview::colors(), |_, _, _| false);
        pv.scroll.pane(cv, r);
        pv.scroll.paint_bar(cv, r);
    });
}

fn paint_empty(ed: &mut Editor, cv: &mut Canvas) {
    let r = ed.lay.empty;
    ed.empty.paint(cv, &mut ed.text, r, icons::doc, t("plugin.editor.empty.title"), "");
    let muted = c("palette.muted");
    let fx = &ed.fx;
    tool(cv, part(ed, Hit::New), icons::plus, muted, fx.get(Hit::New));
    tool(cv, part(ed, Hit::Open), icons::folder_open, muted, fx.get(Hit::Open));
    for (i, p) in ed.recent.iter().take(8).enumerate() {
        let rr = part(ed, Hit::Recent(i));
        data::row_ground(cv, rr, false, ed.fx.get(Hit::Recent(i)));
        icons::file(cv, rr.0 + 24.0, rr.1 + rr.3 / 2.0, 22.0, muted);
        let name = files::base_name(p);
        let folder = files::folder_of(p);
        let folder = if folder.is_empty() { "~" } else { folder };
        parts::row_text(cv, &mut ed.text, rr, rr.0 + 48.0, rr.2 - 48.0 - parts::ROW_PAD, name, folder, false);
    }
}

fn paint_status(ed: &mut Editor, cv: &mut Canvas) {
    let s = ed.lay.status;
    let muted = c("palette.muted");
    fill_rect(cv, s.0, s.1, s.2, s.3, c("palette.panel"));
    let (pos, meta) = status_text(ed);
    let base = s.1 + s.3 / 2.0 + 4.0;
    let lang_r = ed.lay.lang;
    ed.text.draw_fit(cv, &pos, 16.0, base, 12.0, Weight::Regular, muted, lang_r.0 - 20.0);
    let lang = ed.tab().map_or("", |t| syntax::by_id(t.lang()).name);
    widgets::highlight(cv, lang_r, lang_r.3 / 2.0, 1.0, ed.fx.get(Hit::Lang));
    ed.text.draw(cv, lang, lang_r.0 + 10.0, base, 12.0, Weight::Medium, muted);
    if ed.w > META_MIN {
        let mw = ed.text.width(&meta, 12.0, Weight::Regular);
        ed.text.draw(cv, &meta, ed.w - 16.0 - mw, base, 12.0, Weight::Regular, muted);
    }
}

fn paint_overlays(ed: &mut Editor, cv: &mut Canvas) {
    let win = (0.0, 0.0, ed.w, ed.h);
    if ed.bar.menu_open() {
        let acts = actions(ed);
        let p = ed.pointer;
        let rows: Vec<(R, usize)> = ed.bar.menu_rows().collect();
        let hovered = rows.iter().find(|(r, _)| inside(*r, p.0, p.1)).map(|(_, i)| *i);
        ed.bar.paint_menu(cv, &mut ed.text, &acts, |i| if Some(i) == hovered { 1.0 } else { 0.0 });
    }
    if let Some((m, _)) = &ed.menu {
        m.paint(cv, &mut ed.text);
    }
    if let Some(m) = &ed.lang_menu {
        let p = ed.pointer;
        m.paint(cv, &mut ed.text, |i| if m.row_rect(i).is_some_and(|r| inside(r, p.0, p.1)) { 1.0 } else { 0.0 });
    }
    let p = ed.pointer;
    let hv = |r: R| if inside(r, p.0, p.1) { 1.0 } else { 0.0 };
    match &ed.dialog {
        Some(Dialog::Confirm(d, _)) => d.paint(cv, &mut ed.text, win, [hv(d.cancel_r), hv(d.ok_r)]),
        Some(Dialog::GoTo(d)) => d.paint(cv, &mut ed.text, win, [hv(d.cancel_r), hv(d.ok_r)]),
        None => {}
    }
    if let Some((fc, _)) = &mut ed.chooser {
        fc.paint(cv, &mut ed.text);
    }
    ed.toast.paint(cv, &mut ed.text);
}
