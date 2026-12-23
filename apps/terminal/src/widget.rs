//! `lite-terminal --widgets`: the "Command" desktop widget (LiteAura's
//! `widget.js`).
//!
//! Each placed widget keeps its own commands (`config.commands`). A tap runs
//! one in a new Terminal tab (`run {…}`: typed, and Enter unless it is set to
//! only be typed); the window keeps what it printed until the shell is quiet
//! and writes it to `last-run.json`, then sends `refresh`. Sizes: 2x2 one row
//! per command (name and command), 4x2 two columns of buttons and the last
//! run's final line, 4x4 the buttons and the last run's output. The + in the
//! head adds a command, a right click on one edits it: both open the form in
//! the Terminal window, since a widget takes no keyboard. Nothing polls.

use lite_core::widgets::{self as lw, Host, Item};
use lite_terminal_core::widget::{self as cmds, Command, LastRun};
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT, BTN_RIGHT};
use lite_ui::canvas::fill_rrect;
use lite_ui::color::fade;
use lite_ui::icon;
use lite_ui::icons;
use lite_ui::widget::{self as wui, EmptyBox};
use lite_ui::{i18n, inside, theme, Canvas, Text, Weight, R};
use serde_json::json;

use crate::{last_run_path, APP};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Add,
    Command(usize),
    Empty,
}

const BUTTON_H: f32 = 36.0;
const MONO: f32 = 11.0;

struct Surf {
    id: Id,
    item: Item,
    w: f32,
    h: f32,
    list: Vec<Command>,
    /// Each command's button.
    buttons: Vec<R>,
    /// Where the last run shows (4x2: one line; 4x4: a panel).
    out: Option<R>,
    empty: Option<EmptyBox>,
    hits: Vec<(R, Hit)>,
    hover: Option<Hit>,
}

struct Widgets {
    host: Host,
    text: Text,
    last: Option<LastRun>,
    surfs: Vec<Surf>,
}

fn t(key: &'static str) -> &'static str {
    i18n::t(key)
}

/// Columns of buttons for a widget `w` cells wide.
fn columns(w: i32) -> usize {
    if w >= 4 {
        2
    } else {
        1
    }
}

impl Widgets {
    fn load_last(&mut self) {
        self.last = std::fs::read_to_string(last_run_path()).ok().and_then(|t| LastRun::parse(&t));
    }

    fn layout(&mut self, i: usize) {
        let has_last = self.last.is_some();
        let s = &mut self.surfs[i];
        s.list = cmds::commands_of(&s.item.config);
        s.buttons.clear();
        s.hits.clear();
        s.empty = None;
        s.out = None;
        if s.w <= 0.0 {
            return;
        }
        let f = lw::FRAME as f32;
        let b = wui::body((f, f, s.w - 2.0 * f, s.h - 2.0 * f));
        // The + at the head's right.
        let add = (b.0 + b.2 - 24.0, b.1 - 6.0, 26.0, wui::HEAD_H + 12.0);
        if s.list.len() < cmds::MAX_COMMANDS {
            s.hits.push((add, Hit::Add));
        }
        let top = b.1 + wui::HEAD_H + wui::GAP;
        let area = (b.0, top, b.2, b.1 + b.3 - top);
        if s.list.is_empty() {
            let e = wui::empty_layout(&self.text, area, Some(t("plugin.terminal.widget.add")));
            if let Some(btn) = e.button {
                s.hits.push((btn, Hit::Empty));
            }
            s.empty = Some(e);
            return;
        }
        let cols = columns(s.item.w);
        let wide = s.item.w >= 4;
        let tall = s.item.h >= 4;
        // 2x2: rows with the command under the name; 4xN: buttons.
        let row_h = if wide { BUTTON_H } else { 36.0 };
        let gap = 6.0;
        // Room left for the last run.
        let out_h = if wide && tall {
            (area.3 * 0.5).max(60.0)
        } else if wide && has_last {
            18.0
        } else {
            0.0
        };
        let room = area.3 - if out_h > 0.0 { out_h + gap } else { 0.0 };
        let lines = (((room + gap) / (row_h + gap)).floor() as usize).max(1);
        let cw = (area.2 - gap * (cols - 1) as f32) / cols as f32;
        for n in 0..s.list.len().min(lines * cols) {
            let (c, l) = (n % cols, n / cols);
            let r = (area.0 + c as f32 * (cw + gap), area.1 + l as f32 * (row_h + gap), cw, row_h);
            s.hits.push((r, Hit::Command(n)));
            s.buttons.push(r);
        }
        if out_h > 0.0 {
            let used = s.buttons.last().map_or(area.1, |r| r.1 + r.3) + gap;
            let y = if tall { used } else { area.1 + area.3 - out_h };
            s.out = Some((area.0, y, area.2, area.1 + area.3 - y));
        }
    }

    fn layout_all(&mut self, cx: &mut Cx<Self>) {
        for i in 0..self.surfs.len() {
            self.layout(i);
            cx.mark(self.surfs[i].id);
        }
    }

    fn hit_at(&self, i: usize, x: f32, y: f32) -> Option<Hit> {
        self.surfs[i].hits.iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }

    fn set_hover(&mut self, cx: &mut Cx<Self>, i: usize, h: Option<Hit>) {
        let s = &mut self.surfs[i];
        if s.hover == h {
            return;
        }
        for old in [s.hover, h].into_iter().flatten() {
            if let Some((r, _)) = s.hits.iter().find(|(_, x)| *x == old) {
                cx.mark_area(s.id, (r.0 - 6.0, r.1 - 6.0, r.2 + 12.0, r.3 + 12.0));
            }
        }
        s.hover = h;
    }

    fn sync(&mut self, cx: &mut Cx<Self>) {
        let fresh = self.host.sync(cx, APP);
        if self.host.shown.is_empty() {
            cx.quit();
            return;
        }
        self.surfs.retain(|s| self.host.item(s.id).is_some());
        for (id, item) in &self.host.shown {
            match self.surfs.iter_mut().find(|s| s.id == *id) {
                Some(s) => s.item = item.clone(),
                None => self.surfs.push(Surf { id: *id, item: item.clone(), w: 0.0, h: 0.0, list: Vec::new(), buttons: Vec::new(), out: None, empty: None, hits: Vec::new(), hover: None }),
            }
        }
        for id in fresh {
            if let Some(i) = self.surfs.iter().position(|s| s.id == id) {
                self.layout(i);
                cx.mark(id);
            }
        }
    }

    fn paint_surf(&mut self, i: usize, cv: &mut Canvas) {
        let th = theme::current();
        let fg = th.color("palette.text");
        let muted = th.color("palette.muted");
        let s = &self.surfs[i];
        cv.fill(lite_ui::tiny_skia::Color::TRANSPARENT);
        let card = lw::paint_card(cv, s.w, s.h);
        let b = wui::body(card);
        let label = String::from(t("plugin.terminal.widget.title"));
        let add_w = if s.hits.iter().any(|(_, h)| *h == Hit::Add) { 30.0 } else { 0.0 };
        wui::head(cv, &mut self.text, (b.0, b.1, b.2 - add_w, b.3), Some(prompt), &label, "", false);
        if let Some((r, _)) = s.hits.iter().find(|(_, h)| *h == Hit::Add) {
            if s.hover == Some(Hit::Add) {
                lite_ui::widgets::highlight(cv, (r.0, r.1 + 2.0, r.2, r.3 - 4.0), 8.0, 0.08, 1.0);
            }
            icons::plus(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 16.0, muted);
        }
        if let Some(e) = &s.empty {
            wui::empty(cv, &mut self.text, e, prompt, t("plugin.terminal.widget.empty"), Some(t("plugin.terminal.widget.add")), s.hover == Some(Hit::Empty));
            return;
        }
        let wide = s.item.w >= 4;
        for (n, r) in s.buttons.iter().enumerate() {
            if !cv.visible(r.0 - 4.0, r.1 - 4.0, r.2 + 8.0, r.3 + 8.0) {
                continue;
            }
            let c = &s.list[n];
            let hover = s.hover == Some(Hit::Command(n));
            fill_rrect(cv, r.0, r.1, r.2, r.3, 11.0, fade(wui::tint(), if hover { 0.26 } else { 0.14 }));
            let glyph = if c.enter { "ui/play" } else { "ui/keyboard" };
            icon::draw(cv, glyph, r.0 + 15.0, r.1 + r.3 / 2.0, 13.0, wui::tint());
            let x = r.0 + 28.0;
            let room = r.2 - 34.0;
            let weight = if c.label.is_empty() { Weight::Mono } else { Weight::Medium };
            if !wide && !c.label.is_empty() {
                // 2x2: the name, and the command under it.
                self.text.draw_fit(cv, &c.label, x, r.1 + 15.0, 12.5, Weight::Medium, fg, room);
                self.text.draw_fit(cv, &c.command, x, r.1 + 29.0, MONO, Weight::Mono, muted, room);
            } else {
                self.text.draw_fit(cv, c.shown(), x, (r.1 + r.3 / 2.0 + 4.5).round(), 12.5, weight, fg, room);
            }
        }
        let Some(o) = s.out else { return };
        let Some(last) = &self.last else {
            // 4x4 before any run: what this space is for.
            self.text.draw_fit(cv, t("plugin.terminal.widget.hint"), o.0, o.1 + 16.0, 12.0, Weight::Regular, muted, o.2);
            return;
        };
        // The prompt in the widget's color, as a shell shows it.
        let cmd = &last.command;
        let sign = self.text.width("$ ", MONO, Weight::Mono);
        if s.item.h < 4 {
            // 4x2: the command and the final line.
            let tail = if last.running { t("plugin.terminal.widget.running") } else if last.tail().is_empty() { t("plugin.terminal.widget.noOutput") } else { last.tail() };
            let cw = self.text.width(cmd, MONO, Weight::Mono).min(o.2 * 0.45);
            let base = o.1 + o.3 - 4.0;
            self.text.draw(cv, "$", o.0, base, MONO, Weight::Mono, wui::tint());
            self.text.draw_fit(cv, cmd, o.0 + sign, base, MONO, Weight::Mono, fg, cw + 1.0);
            self.text.draw_fit(cv, tail, o.0 + sign + cw + 8.0, base, MONO, Weight::Mono, muted, o.2 - sign - cw - 8.0);
            return;
        }
        // 4x4: a panel with the command, the time and the output's last lines.
        fill_rrect(cv, o.0, o.1, o.2, o.3, 10.0, fade(th.color("palette.background"), 0.6));
        let time = if last.running { t("plugin.terminal.widget.running").to_string() } else { cmds::local_hhmm(last.at) };
        let tw = self.text.width(&time, 11.0, Weight::Regular);
        self.text.draw(cv, &time, o.0 + o.2 - 10.0 - tw, o.1 + 17.0, 11.0, Weight::Regular, muted);
        self.text.draw(cv, "$", o.0 + 10.0, o.1 + 17.0, MONO, Weight::Mono, wui::tint());
        self.text.draw_fit(cv, cmd, o.0 + 10.0 + sign, o.1 + 17.0, MONO, Weight::Mono, fg, o.2 - tw - sign - 28.0);
        let line_h = 14.0;
        let fit = (((o.3 - 30.0) / line_h).floor() as usize).max(1);
        let lines: Vec<&str> = last.output.lines().collect();
        if lines.is_empty() && !last.running {
            self.text.draw(cv, t("plugin.terminal.widget.noOutput"), o.0 + 10.0, o.1 + 36.0, MONO, Weight::Mono, muted);
        }
        let start = lines.len().saturating_sub(fit);
        for (k, l) in lines[start..].iter().enumerate() {
            self.text.draw_fit(cv, l, o.0 + 10.0, o.1 + 36.0 + k as f32 * line_h, MONO, Weight::Mono, fade(fg, 0.85), o.2 - 20.0);
        }
    }
}

fn prompt(cv: &mut Canvas, x: f32, y: f32, s: f32, c: lite_ui::tiny_skia::Color) {
    icon::draw(cv, "apps/terminal", x, y, s, c);
}

impl App for Widgets {
    fn paint(&mut self, id: Id, cv: &mut Canvas) {
        if let Some(i) = self.surfs.iter().position(|s| s.id == id) {
            self.paint_surf(i, cv);
        }
    }

    fn configured(&mut self, _cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {
        let Some(i) = self.surfs.iter().position(|s| s.id == id) else { return };
        let s = &mut self.surfs[i];
        if (s.w, s.h) == (w as f32, h as f32) {
            return;
        }
        s.w = w as f32;
        s.h = h as f32;
        self.layout(i);
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        let Some(i) = self.surfs.iter().position(|s| s.id == id) else { return };
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                let h = self.hit_at(i, x, y);
                self.set_hover(cx, i, h);
            }
            Pointer::Leave => self.set_hover(cx, i, None),
            Pointer::Release { button, x, y } => {
                let item = self.surfs[i].item.id.clone();
                match (self.hit_at(i, x, y), button) {
                    (Some(Hit::Add | Hit::Empty), BTN_LEFT) => lw::open_app(APP, Some(&format!("widget-edit {}", json!({ "item": item })))),
                    (Some(Hit::Command(n)), BTN_LEFT) => {
                        let c = &self.surfs[i].list[n];
                        lw::open_app(APP, Some(&format!("run {}", json!({ "command": c.command, "enter": c.enter }))));
                    }
                    (Some(Hit::Command(n)), BTN_RIGHT) => lw::open_app(APP, Some(&format!("widget-edit {}", json!({ "item": item, "index": n })))),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        match msg {
            "reload" => {
                self.sync(cx);
                self.layout_all(cx);
            }
            "refresh" => {
                self.load_last();
                self.layout_all(cx);
            }
            _ => {}
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.layout_all(cx);
    }
}

/// Runs the widget process until no Command widget is placed.
pub fn run() {
    if app::send(&lw::bus_name(APP), "reload") {
        return;
    }
    wui::character(wui::Hue::Green);
    app::run(&lw::bus_name(APP), |cx: &mut Cx<Widgets>| {
        let mut w = Widgets { host: Host::default(), text: Text::new(), last: None, surfs: Vec::new() };
        w.load_last();
        w.sync(cx);
        w
    });
}

#[cfg(test)]
mod tests {
    use super::columns;

    #[test]
    fn wide_widgets_have_two_columns() {
        assert_eq!(columns(2), 1);
        assert_eq!(columns(4), 2);
    }
}
