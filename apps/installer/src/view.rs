//! Painting: the top with the steps, and the page under it. Every hit is added
//! where its thing is drawn.

use lite_installer_core::engine::STAGES;
use lite_installer_core::layout::{self, Os, Span, SpanKind};
use lite_installer_core::plan::{DiskInfo, Mode, Role};
use lite_installer_core::wizard::{Field, Step, Wizard};
use lite_ui::button::{Button, ButtonKind};
use lite_ui::canvas::{clipped, fill_ring, fill_rrect, Canvas};
use lite_ui::data::{self, row_ground};
use crate::diskmap::{self, Look, Part};
use lite_ui::field::{checkbox, hint, label, search_bar};
use lite_ui::head::{self, Content, HeadAction, Kind};
use lite_ui::parts::{self, page_pad, TILE_GAP, TILE_TITLED, TILE_X, TILE_Y};
use lite_ui::text::Weight;
use lite_ui::compact::Action;
use lite_ui::top::{self, Fill};
use lite_ui::geom::inflate;
use lite_ui::{feedback, i18n, icon, theme, R};

use crate::*;

/// The size of the text in a field.
pub const FIELD_TEXT: f32 = 14.0;
const FIELD_H: f32 = 38.0;
/// The height of a row of the lists of languages, layouts and time zones.
pub const LIST_ROW: f32 = 40.0;
/// Up to here the tiles of a page are one under the other.
const NARROW: f32 = 640.0;

/// A size as the fields of the partitions show it.
pub fn whole_gib(bytes: u64) -> u64 {
    (bytes + (1 << 29)) >> 30
}

fn t(key: &str) -> String {
    i18n::t(&format!("plugin.installer.{key}")).to_string()
}

fn tf(key: &str, params: &[(&str, &str)]) -> String {
    i18n::tf(&format!("plugin.installer.{key}"), params)
}

/// "476 GiB", "1.5 GiB", "300 MiB".
pub fn size(bytes: u64) -> String {
    let gib = bytes as f64 / (1u64 << 30) as f64;
    if gib >= 10.0 {
        format!("{gib:.0} GiB")
    } else if gib >= 1.0 {
        format!("{gib:.1} GiB")
    } else {
        format!("{} MiB", bytes >> 20)
    }
}

fn role_name(role: Role) -> String {
    t(match role {
        Role::Esp => "disk.timeline.plannedEfi",
        Role::Swap => "disk.timeline.plannedSwap",
        Role::Home => "disk.timeline.plannedHome",
        Role::Root => "disk.timeline.plannedRoot",
    })
}

/// What a person calls an existing partition.
fn part_name(part: &DiskInfo) -> String {
    let base = match layout::partition_os(part) {
        Os::Windows => t("disk.os.windows"),
        Os::MacOs => t("disk.os.macos"),
        Os::Linux => t("disk.os.linux"),
        Os::Encrypted => t("disk.os.encrypted"),
        Os::Startup => t("disk.timeline.plannedEfi"),
        Os::Swap => t("disk.timeline.plannedSwap"),
        Os::Data => t("disk.os.data"),
        Os::Empty => t("disk.os.empty"),
        Os::Other => part.fstype.clone(),
    };
    if part.label.is_empty() || part.label == base {
        base
    } else {
        format!("{base} ({})", part.label)
    }
}

/// What pressing a span of a disk bar chooses.
pub fn span_hit(w: &Wizard, span: &Span) -> Option<Hit> {
    match (w.mode, &span.kind) {
        (Mode::Existing, SpanKind::Kept(i) | SpanKind::Doomed(i) | SpanKind::Reused(i)) => Some(Hit::Root(*i as u8)),
        (Mode::Manual, SpanKind::Free) => {
            let gaps = layout::gaps(w.disk_info()?);
            gaps.iter().position(|g| g.extent.start_bytes == span.start && g.fits).map(|i| Hit::Gap(i as u8))
        }
        _ => None,
    }
}

fn span_name(disk: &DiskInfo, span: &Span) -> String {
    match &span.kind {
        SpanKind::Kept(i) | SpanKind::Doomed(i) | SpanKind::Reused(i) => disk.children.get(*i).map(part_name).unwrap_or_default(),
        SpanKind::Free => t("disk.timeline.legendFree"),
        SpanKind::New(role) => role_name(*role),
    }
}

fn span_look(span: &Span) -> Look {
    match span.kind {
        SpanKind::Kept(_) | SpanKind::Reused(_) => Look::Kept,
        SpanKind::Doomed(_) => Look::Erased,
        SpanKind::Free => Look::Free,
        SpanKind::New(Role::Root | Role::Swap) => Look::New,
        SpanKind::New(_) => Look::NewAlt,
    }
}

fn parts_of(w: &Wizard, disk: &DiskInfo, spans: &[Span], handles: bool) -> Vec<Part> {
    spans
        .iter()
        .map(|s| {
            let selected = match &s.kind {
                SpanKind::Doomed(_) => true,
                SpanKind::Free => w.mode == Mode::Manual && w.gap == Some(s.start),
                _ => false,
            };
            let handle = handles && matches!(s.kind, SpanKind::New(Role::Swap | Role::Home | Role::Root));
            Part { size: s.size, look: span_look(s), label: span_name(disk, s), handle, selected }
        })
        .collect()
}

/// What happens to the files already there, in a line.
fn outcome(w: &Wizard) -> String {
    let Some(disk) = w.disk_info() else { return String::new() };
    let names = |skip: Option<&str>| {
        let mut names: Vec<String> = Vec::new();
        for p in disk.children.iter().filter(|p| Some(p.path.as_str()) != skip) {
            if matches!(layout::partition_os(p), Os::Windows | Os::MacOs | Os::Linux | Os::Encrypted | Os::Data) {
                let n = part_name(p);
                if !names.contains(&n) {
                    names.push(n);
                }
            }
        }
        names
    };
    let kept = |skip| {
        let n = names(skip);
        match n.len() {
            0 => t("disk.outcome.nothingTouched"),
            1 => tf("disk.outcome.keptOne", &[("name", &n[0])]),
            _ => tf("disk.outcome.keptMany", &[("names", &n.join(", "))]),
        }
    };
    match w.mode {
        Mode::Erase if disk.children.is_empty() && disk.fstype.is_empty() => t("disk.outcome.emptyDisk"),
        Mode::Erase => t("disk.outcome.eraseAll"),
        Mode::Manual if w.gap.is_none() => t("disk.outcome.pickGap"),
        Mode::Manual => kept(None),
        Mode::Existing => match w.root_info() {
            Some(p) => tf("disk.outcome.replace", &[("name", &part_name(p))]),
            None => t("disk.outcome.pickPartition"),
        },
    }
}

impl Installer {
    pub fn paint_all(&mut self, cv: &mut Canvas) {
        self.hits.clear();
        let th = theme::current();
        cv.fill(th.color("palette.panel"));
        let off = self.scroll.offset();
        self.scroll.pane(cv, (0.0, 0.0, self.w, self.h));
        let end = match self.screen {
            Screen::Loading => self.paint_state(cv, "ui/drive", t("chrome.installer"), t("state.loading"), None),
            Screen::NotLive => self.paint_state(cv, "ui/usb-drive", t("state.notLive.title"), t("state.notLive.body"), None),
            Screen::Down => self.paint_state(cv, "ui/warning", t("state.helperDown.title"), t("state.helperDown.body"), Some((t("common.retry"), Hit::Retry))),
            Screen::Steps(_) | Screen::Progress => {
                self.paint_head(cv, -off);
                let pad = page_pad(self.w);
                let (x, y, w) = (pad, self.head.h - off + 6.0, self.w - 2.0 * pad);
                match self.screen {
                    Screen::Steps(Step::Language) => self.paint_lists(cv, x, y, w, &[(LOCALE, "")]),
                    Screen::Steps(Step::Keyboard) => self.paint_lists(cv, x, y, w, &[(KEYBOARD, "keyboard"), (TIMEZONE, "timezone")]),
                    Screen::Steps(Step::Disk) => self.paint_disk(cv, x, y, w),
                    Screen::Steps(Step::Space) => self.paint_space(cv, x, y, w),
                    Screen::Steps(Step::Account) => self.paint_account(cv, x, y, w),
                    Screen::Steps(Step::Assistant) => self.paint_assistant(cv, x, y, w),
                    Screen::Steps(Step::Extras) => self.paint_extras(cv, x, y, w),
                    Screen::Steps(Step::Driver) => self.paint_driver(cv, x, y, w),
                    Screen::Steps(Step::Review) => self.paint_review(cv, x, y, w),
                    _ => self.paint_progress(cv, x, y, w),
                }
            }
        };
        self.scroll.layout((end + off + 24.0).max(0.0), self.h);
        self.scroll.paint_bar(cv, (0.0, top::H, self.w, self.h - top::H));
        self.paint_top(cv);
    }

    /// The head of the page: which step it is, what was chosen, and the way on.
    fn paint_head(&mut self, cv: &mut Canvas, y: f32) {
        let steps = self.wizard.steps();
        let mut eyebrow = t("chrome.installer");
        let (mut title, mut figure, mut extra) = (String::new(), String::new(), 0.0);
        let sub;
        let mut actions = Vec::new();
        let next = || HeadAction::Pill("ui/chevron-right", t("common.next"));
        match self.screen {
            Screen::Steps(step) => {
                let at = steps.iter().position(|s| *s == step).unwrap_or(0);
                eyebrow = format!("{eyebrow} · {}/{}", at + 1, steps.len());
                title = step_name(step);
                sub = match step {
                    Step::Language => t("steps.region.subtitle"),
                    Step::Keyboard => self.region_name(LOCALE),
                    Step::Driver => self.wizard.hardware.product.clone(),
                    Step::Space => self.wizard.disk_info().map(|d| format!("{} · {}", disk_name(d), size(d.size_bytes))).unwrap_or_default(),
                    Step::Assistant => t("ai.later"),
                    Step::Extras => t("ai.later"),
                    _ => t(&format!("steps.{}.subtitle", step.key())),
                };
                if step != Step::Review {
                    actions.push(next());
                }
            }
            _ => {
                let job = &self.job;
                match (job.done, job.success) {
                    (false, _) => {
                        eyebrow = t("progress.title");
                        figure = job.progress.to_string();
                        extra = 30.0;
                        sub = STAGES.iter().find(|s| s.0 == job.stage).map(|s| stage_name(s.0)).unwrap_or_else(|| t("progress.stage.prepare"));
                    }
                    (true, true) => {
                        title = t(if self.simulated { "progress.dryDoneTitle" } else { "progress.installDoneTitle" });
                        sub = t(if self.simulated { "progress.dryDoneBody" } else { "progress.installDoneBody" });
                        actions.push(HeadAction::Pill("ui/refresh", t("common.restart")));
                    }
                    (true, false) => {
                        title = t("progress.failed");
                        sub = job.error.clone().unwrap_or_else(|| t("progress.failedBody"));
                        actions.push(HeadAction::Pill("ui/chevron-left", t("progress.back")));
                    }
                }
            }
        }
        if self.simulated {
            eyebrow = format!("{eyebrow} · {}", t("chrome.dryRun"));
        }
        let content = Content { kind: Kind::Plain, eyebrow: &eyebrow, title: &title, figure: (&figure, "%"), sub: &sub, extra, actions, min_height: 250.0, ..Default::default() };
        self.head.layout(&self.text, self.w, &content);
        let over = self.fx.get(Hit::Head);
        self.head.paint(cv, &mut self.text, y, None, |_| over);
        self.hits.extend(self.head.actions.iter().map(|r| ((r.0, r.1 + y, r.2, r.3), Hit::Head)));
        if extra > 0.0 {
            let e = self.head.extra;
            feedback::progress(cv, (e.0, e.1 + y + 18.0, e.2, 8.0), self.job.progress as f32 / 100.0, false);
        }
    }

    fn paint_top(&mut self, cv: &mut Canvas) {
        let current = self.step();
        let (next, refresh) = (t("common.next"), t("common.retry"));
        // The steps, as the pages of the other apps: one press goes back to any of them.
        let steps = if current.is_some() { self.wizard.steps() } else { Vec::new() };
        let names: Vec<String> = steps.iter().map(|s| step_name(*s)).collect();
        let pages: Vec<(Hit, &str, &str)> = steps.iter().enumerate().map(|(i, s)| (Hit::Step(i as u8), names[i].as_str(), step_glyph(*s))).collect();
        let mut actions = Vec::new();
        if current == Some(Step::Disk) {
            actions.push(Action::named(Hit::Refresh, "ui/refresh", &refresh));
        }
        // The way on is in the head; once that scrolled away, up here.
        self.topped = self.top_state();
        let (bar, away) = self.topped;
        let fill = Fill {
            pages: &pages,
            page: current.and_then(|c| steps.iter().position(|s| *s == c)).unwrap_or(0),
            actions,
            new: current.filter(|s| away && *s != Step::Review).map(|_| (Hit::Next, "ui/chevron-right", next.as_str())),
            ..Default::default()
        };
        let mut top = std::mem::take(&mut self.top);
        top.layout(&self.text, self.w, &fill);
        self.hits.extend(top.hits().map(|(r, k)| (r, k.unwrap_or(Hit::More))));
        let fx = &self.fx;
        top.paint(cv, &mut self.text, &fill, None, bar, |h| fx.get(h), fx.get(Hit::More));
        self.top = top;
    }

    fn paint_state(&mut self, cv: &mut Canvas, glyph: &str, title: String, body: String, button: Option<(String, Hit)>) -> f32 {
        head::tone_down(cv, (0.0, 0.0, self.w, 330.0));
        let area: R = (0.0, top::H, self.w, self.h - top::H);
        self.empty.paint_in(cv, &mut self.text, area, glyph, &title, &body);
        if let Some((name, hit)) = button {
            let b = Button::new(&name, ButtonKind::Primary);
            let bw = b.width(&self.text);
            let r = ((self.w - bw) / 2.0, self.h - 90.0, bw, 40.0);
            b.paint(cv, &mut self.text, r, self.fx.get(hit));
            self.hits.push((r, hit));
        }
        0.0
    }

    /// Text over as many lines as it takes; returns where it ends.
    fn para(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32, msg: &str, error: bool) -> f32 {
        if msg.is_empty() {
            return y;
        }
        y + hint(cv, &mut self.text, x, y, w, msg, error, &mut self.lines)
    }

    /// A line with its icon on a tile: what will happen, or what to know.
    fn notice(&mut self, cv: &mut Canvas, (x, y, w): (f32, f32, f32), glyph: &str, title: &str, body: &str) -> f32 {
        let th = theme::current();
        let room = w - 2.0 * TILE_X - 34.0;
        let under = lite_ui::field::hint_height(&self.text, body, room, &mut self.lines);
        let h = TILE_Y * 2.0 + 22.0 + under;
        parts::tile(cv, (x, y, w, h));
        icon::draw(cv, glyph, x + TILE_X + 10.0, y + TILE_Y + 11.0, 20.0, th.color("palette.accent"));
        self.text.draw_fit(cv, title, x + TILE_X + 34.0, y + TILE_Y + 16.0, 15.0, Weight::Bold, th.color("palette.text"), room);
        self.para(cv, x + TILE_X + 34.0, y + TILE_Y + 20.0, room, body, false);
        y + h
    }

    /// The places of `n` tiles beside each other, no narrower than `least`.
    fn columns(x: f32, w: f32, n: usize, least: f32) -> (usize, impl Fn(usize) -> (f32, f32)) {
        let cols = (((w + TILE_GAP) / (least + TILE_GAP)) as usize).clamp(1, n.max(1));
        let cw = (w - TILE_GAP * (cols - 1) as f32) / cols as f32;
        (cols, move |i| (x + (i % cols) as f32 * (cw + TILE_GAP), cw))
    }

    // ---------- language ----------

    fn paint_lists(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32, lists: &[(usize, &str)]) -> f32 {
        let n = if self.w > NARROW { lists.len() } else { 1 };
        // A single list is not stretched over a wide window.
        let (_, col) = Self::columns(x, if lists.len() == 1 { w.min(620.0) } else { w }, n, 60.0);
        let h = if n == lists.len() { (self.h - self.head.h - 30.0).max(300.0) } else { 330.0 };
        for (k, (i, key)) in lists.iter().enumerate() {
            let (cx, cw) = col(k);
            let top = y + (k / n) as f32 * (h + TILE_GAP);
            let title = if key.is_empty() { String::new() } else { t(&format!("region.{key}.label")) };
            self.paint_list(cv, (cx, top, cw, h), *i, &title);
        }
        y + lists.len().div_ceil(n) as f32 * (h + TILE_GAP) - TILE_GAP
    }

    /// A tile with a list to choose from, and its search.
    fn paint_list(&mut self, cv: &mut Canvas, r: R, i: usize, title: &str) {
        let th = theme::current();
        parts::tile(cv, r);
        if !title.is_empty() {
            parts::tile_title(cv, &mut self.text, r, title);
        }
        let f = i as u8;
        let bar = (r.0 + 12.0, r.1 + if title.is_empty() { 12.0 } else { TILE_TITLED - 4.0 }, r.2 - 24.0, 38.0);
        let search = search_bar(cv, &mut self.text, bar, &self.fields[i], &t("common.search"), self.fx.get(Hit::Field(f)), self.fx.get(Hit::Clear(f)));
        self.hits.push((bar, Hit::Field(f)));
        self.hits.extend(search.clear.map(|c| (c, Hit::Clear(f))));
        let y = bar.1 + bar.3 + 8.0;
        let view = (r.0 + 8.0, y, r.2 - 16.0, (r.1 + r.3 - y - 8.0).max(LIST_ROW));
        self.views[i] = view;
        self.lists[i].layout(self.found[i].len() as f32 * LIST_ROW, view.3);
        let (off, chosen) = (self.lists[i].offset(), self.chosen(i));
        let first = (off / LIST_ROW) as usize;
        let last = (((off + view.3) / LIST_ROW).ceil() as usize).min(self.found[i].len());
        let (text, fx, hits, found) = (&mut self.text, &self.fx, &mut self.hits, &self.found[i]);
        clipped(cv, view, |cv| {
            for (n, (name, code)) in found.iter().enumerate().take(last).skip(first) {
                let row = (view.0, view.1 + n as f32 * LIST_ROW - off, view.2, LIST_ROW);
                let (hit, on) = (Hit::Pick(f, n as u16), chosen == Some(n));
                row_ground(cv, row, on, fx.get(hit));
                let mut right = row.0 + row.2 - parts::ROW_PAD;
                if on {
                    icon::draw(cv, "ui/check", right - 8.0, row.1 + LIST_ROW / 2.0, 16.0, th.color("palette.accent"));
                    right -= 26.0;
                } else if i == KEYBOARD {
                    right = parts::row_note(cv, text, row, right, code) - 10.0;
                }
                let x = row.0 + parts::ROW_PAD;
                parts::row_text(cv, text, row, x, (right - x).max(20.0), name, "", on);
                // Only what shows can be pressed.
                let (a, b) = (row.1.max(view.1), (row.1 + row.3).min(view.1 + view.3));
                if b > a {
                    hits.push(((row.0, a, row.2, b - a), hit));
                }
            }
        });
        self.lists[i].paint_bar(cv, view);
    }

    // ---------- account ----------

    /// A captioned field with what is wrong with it under it.
    fn field(&mut self, cv: &mut Canvas, (x, y, w): (f32, f32, f32), i: usize, caption: &str, note: &str, error: bool) -> f32 {
        label(cv, &mut self.text, x, y, w, caption);
        let r = (x, y + 22.0, w, FIELD_H);
        self.fields[i].paint(cv, &mut self.text, r, FIELD_TEXT, "");
        self.hits.push((r, Hit::Field(i as u8)));
        let y = r.1 + r.3 + 4.0;
        self.para(cv, x, y, w, note, error) + 14.0
    }

    fn paint_account(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32) -> f32 {
        // Who it is, as the login screen will show it.
        let beside = self.w > 760.0;
        let (side, gap) = if beside { (280.0, TILE_GAP) } else { (w, 0.0) };
        let (fx, fy, fw) = if beside { (x + side + gap, y, w - side - gap) } else { (x, y + 132.0 + TILE_GAP, w) };
        let two = fw > 520.0;
        let inner = fw - 2.0 * TILE_X;
        let cw = if two { (inner - 18.0) / 2.0 } else { inner };
        let rows: [&[(usize, Field, &str)]; 3] = [
            &[(FULL_NAME, Field::FullName, "fullName")],
            &[(USERNAME, Field::Username, "username"), (HOSTNAME, Field::Hostname, "hostname")],
            &[(PASSWORD, Field::Password, "password"), (PASSWORD2, Field::Password2, "password2")],
        ];
        // The tile is as tall as what is in it: measured first, painted over it.
        let notes: Vec<Vec<(String, bool)>> = rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|&(i, field, _)| {
                        // What is missing is told once something was typed there and left, or on Next.
                        let told = self.show_errors || (!self.fields[i].is_empty() && self.focus != Some(i));
                        let problem = self.wizard.problem(field).filter(|_| told).map(|k| i18n::t(&k).to_string());
                        match problem {
                            Some(p) => (p, true),
                            None if i == PASSWORD => (t("account.req.length") + " · " + &t("account.req.quality"), false),
                            None if i == PASSWORD2 && !self.fields[i].is_empty() && self.wizard.password == self.wizard.password2 => (t("account.req.match"), false),
                            None if i < PASSWORD => (t(&format!("account.{}.hint", field_key(i))), false),
                            None => (String::new(), false),
                        }
                    })
                    .collect()
            })
            .collect();
        let tall = |text: &lite_ui::Text, note: &str, w: f32| 22.0 + FIELD_H + 4.0 + lite_ui::field::hint_height(text, note, w, &mut Vec::new()) + 14.0;
        let heights: Vec<f32> = notes
            .iter()
            .map(|row| {
                let each = row.iter().map(|(n, _)| tall(&self.text, n, if two && row.len() == 1 { inner } else { cw }));
                if two { each.fold(0.0, f32::max) } else { each.sum() }
            })
            .collect();
        let h = 2.0 * TILE_Y + heights.iter().sum::<f32>() + 6.0;
        parts::tile(cv, (fx, fy, fw, h));
        let mut ry = fy + TILE_Y + 4.0;
        for ((row, notes), rh) in rows.iter().zip(&notes).zip(&heights) {
            let mut cy = ry;
            for (k, (&(i, _, key), (note, error))) in row.iter().zip(notes).enumerate() {
                let at = if two { (fx + TILE_X + k as f32 * (cw + 18.0), ry, if row.len() == 1 { inner } else { cw }) } else { (fx + TILE_X, cy, cw) };
                cy = self.field(cv, at, i, &t(&format!("account.{key}.label")), note, *error);
            }
            ry += rh;
        }
        let card = (x, y, side, if beside { h } else { 132.0 });
        parts::tile(cv, card);
        let d = if beside { 112.0 } else { 84.0 };
        let (ax, ay) = if beside { (x + side / 2.0, y + (h - 190.0) / 2.0 + d / 2.0) } else { (x + TILE_X + d / 2.0, y + 66.0) };
        self.person(cv, ax, ay, d);
        let th = theme::current();
        let name = if self.wizard.full_name.is_empty() { t("account.fullName.label") } else { self.wizard.full_name.clone() };
        let ink = th.color(if self.wizard.full_name.is_empty() { "palette.muted" } else { "palette.text" });
        let small = if self.wizard.username.is_empty() { String::new() } else { format!("@{}", self.wizard.username) };
        let computer = self.wizard.hostname.clone();
        if beside {
            let mid = x + side / 2.0;
            let mut line = |s: &str, y: f32, size: f32, weight: Weight, ink| {
                let s = self.text.fit(s, size, weight, side - 2.0 * TILE_X);
                self.text.draw_center(cv, &s, mid, y, size, weight, ink);
            };
            line(&name, ay + d / 2.0 + 34.0, 19.0, Weight::Bold, ink);
            line(&small, ay + d / 2.0 + 56.0, 14.0, Weight::Regular, th.color("palette.muted"));
            line(&computer, ay + d / 2.0 + 76.0, 14.0, Weight::Regular, th.color("palette.muted"));
        } else {
            let (tx, room) = (x + TILE_X + d + 18.0, w - 2.0 * TILE_X - d - 18.0);
            self.text.draw_fit(cv, &name, tx, y + 58.0, 19.0, Weight::Bold, ink, room);
            self.text.draw_fit(cv, &small, tx, y + 80.0, 14.0, Weight::Regular, th.color("palette.muted"), room);
            self.text.draw_fit(cv, &computer, tx, y + 100.0, 14.0, Weight::Regular, th.color("palette.muted"), room);
        }
        fy + h
    }

    /// The round face of the account: its initials, or a person before it has a name.
    fn person(&mut self, cv: &mut Canvas, cx: f32, cy: f32, d: f32) {
        let name = self.wizard.full_name.trim().to_string();
        if name.is_empty() {
            let th = theme::current();
            lite_ui::canvas::fill_circle(cv, cx, cy, d / 2.0, th.color("palette.soft2"));
            icon::draw(cv, "ui/user", cx, cy, d * 0.42, th.color("palette.muted"));
        } else {
            data::avatar(cv, &mut self.text, cx, cy, d, &name, &data::initials(&name), None);
        }
    }

    // ---------- choices ----------

    /// The hover and the ring of a tile that can be chosen, over its ground.
    fn chosen_ground(&mut self, cv: &mut Canvas, r: R, hit: Hit, on: bool, enabled: bool) {
        let th = theme::current();
        let round = th.round(16.0);
        if enabled {
            let over = self.fx.get(hit);
            if over > 0.0 && !on {
                fill_rrect(cv, r.0, r.1, r.2, r.3, round, lite_ui::color::fade(th.color("palette.soft"), over));
            }
            self.hits.push((r, hit));
        }
        if on {
            fill_ring(cv, (r.0, r.1, r.2, r.3, round), (r.0 + 2.0, r.1 + 2.0, r.2 - 4.0, r.3 - 4.0, (round - 2.0).max(0.0)), th.color("palette.accent"));
        }
    }

    /// A tile to choose: an icon, a title and a line, a check and a ring when it is on.
    #[allow(clippy::too_many_arguments)]
    fn choice(&mut self, cv: &mut Canvas, r: R, hit: Hit, glyph: &str, on: bool, enabled: bool, title: &str, small: &str) {
        let th = theme::current();
        parts::tile(cv, r);
        self.chosen_ground(cv, r, hit, on, enabled);
        let ink = |name| if enabled { th.color(name) } else { th.color("palette.faint") };
        let (cx, cy) = (r.0 + TILE_X + BADGE / 2.0, r.1 + TILE_Y + BADGE / 2.0);
        lite_ui::canvas::fill_circle(cv, cx, cy, BADGE / 2.0, th.color(if on { "palette.accent" } else { "palette.soft2" }));
        icon::draw(cv, glyph, cx, cy, 22.0, if on { th.color("palette.on_accent") } else { ink("palette.text") });
        let (tx, room) = (r.0 + TILE_X + BADGE + 14.0, r.2 - 2.0 * TILE_X - BADGE - 14.0);
        self.text.wrap(small, 13.0, Weight::Regular, room, &mut self.lines);
        let n = if small.is_empty() { 0 } else { self.lines.len() };
        let mut y = if n == 0 { cy + 5.5 } else { r.1 + TILE_Y + 16.0 };
        self.text.draw_fit(cv, title, tx, y, 15.5, Weight::Bold, ink("palette.text"), room);
        for &(a, b) in self.lines.iter().take(n) {
            y += theme::line(18.0) + if y < r.1 + TILE_Y + 17.0 { 3.0 } else { 0.0 };
            if let Some(s) = small.get(a..b) {
                self.text.draw(cv, s, tx, y, 13.0, Weight::Regular, ink("palette.muted"));
            }
        }
    }

    /// Tiles to choose from, as many beside each other as fit, a row as tall as its
    /// tallest one.
    fn choices(&mut self, cv: &mut Canvas, (x, y, w): (f32, f32, f32), least: f32, list: &[Choice]) -> f32 {
        let (cols, col) = Self::columns(x, w, list.len(), least);
        let mut y = y;
        for (k, row) in list.chunks(cols).enumerate() {
            let room = col(0).1 - 2.0 * TILE_X - BADGE - 14.0;
            let mut lines = Vec::new();
            let most = row.iter().map(|c| if c.small.is_empty() { 0 } else { self.text.wrap(&c.small, 13.0, Weight::Regular, room, &mut lines); lines.len() }).max().unwrap_or(0);
            let h = (2.0 * TILE_Y + BADGE).max(TILE_Y * 2.0 + 24.0 + most as f32 * theme::line(18.0));
            for (i, c) in row.iter().enumerate() {
                let (cx, cw) = col(k * cols + i);
                self.choice(cv, (cx, y, cw, h), c.hit, c.glyph, c.on, c.enabled, &c.title, &c.small);
            }
            y += h + TILE_GAP;
        }
        y
    }

    /// A box and what it says.
    #[allow(clippy::too_many_arguments)]
    fn tick_row(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32, hit: Hit, on: bool, enabled: bool, msg: &str) -> f32 {
        let th = theme::current();
        let mut lines = Vec::new();
        self.text.wrap(msg, 14.0, Weight::Regular, w - 36.0, &mut lines);
        let h = (lines.len().max(1) as f32 * theme::line(19.0) + 12.0).max(36.0);
        checkbox(cv, (x, y + 8.0, 20.0, 20.0), on, self.fx.get(hit));
        let ink = th.color(if enabled { "palette.text" } else { "palette.faint" });
        let mut ty = y + 23.0;
        for &(a, b) in &lines {
            if let Some(s) = msg.get(a..b) {
                self.text.draw(cv, s, x + 32.0, ty, 14.0, Weight::Regular, ink);
            }
            ty += theme::line(19.0);
        }
        if enabled {
            self.hits.push(((x, y, w, h), hit));
        }
        y + h + 6.0
    }

    // ---------- disk ----------

    /// How tall the tile of a disk's bar is.
    fn map_height(&self, w: f32, after: bool) -> f32 {
        let n = if after { self.wizard.after_spans().len() } else { self.wizard.now_spans().len() };
        let cols = legend_columns(w - 2.0 * TILE_X);
        TILE_TITLED + diskmap::H + 12.0 + n.div_ceil(cols) as f32 * 32.0 + 8.0
    }

    /// A tile with a bar and its legend: a line a part, pressable where it chooses something.
    fn map(&mut self, cv: &mut Canvas, tile: R, after: bool, caption: &str) {
        let Some(disk) = self.wizard.disk_info().cloned() else { return };
        let spans = if after { self.wizard.after_spans() } else { self.wizard.now_spans() };
        let movable = after && self.wizard.mode != Mode::Existing && self.step() == Some(Step::Space);
        let bar = parts_of(&self.wizard, &disk, &spans, movable);
        parts::tile(cv, tile);
        parts::tile_title(cv, &mut self.text, tile, caption);
        let (x, w) = (tile.0 + TILE_X, tile.2 - 2.0 * TILE_X);
        let r = (x, tile.1 + TILE_TITLED, w, diskmap::H);
        let map = if after { &mut self.after_map } else { &mut self.now_map };
        map.layout(r, &bar);
        let active = if after {
            self.after_roles = spans.iter().map(|s| if let SpanKind::New(role) = s.kind { Some(role) } else { None }).collect();
            self.handle.and_then(|role| self.after_roles.iter().position(|r| *r == Some(role)))
        } else {
            None
        };
        let map = if after { &self.after_map } else { &self.now_map };
        map.paint(cv, &mut self.text, &bar, active);
        if self.step() == Some(Step::Space) {
            self.hits.push((inflate(r, 6.0), Hit::Map(after)));
        }
        let th = theme::current();
        let mut y = r.1 + r.3 + 12.0;
        let cols = legend_columns(w);
        let gap = 16.0;
        let cw = (w - gap * (cols - 1) as f32) / cols as f32;
        for (i, (span, part)) in spans.iter().zip(&bar).enumerate() {
            let cx = x + (i % cols) as f32 * (cw + gap);
            let row = (cx - 6.0, y, cw + 12.0, 30.0);
            // Choosing is done on the disk as it is.
            let hit = span_hit(&self.wizard, span).filter(|_| !after).filter(|h| match h {
                Hit::Root(i) => disk.children.get(*i as usize).is_some_and(DiskInfo::root_candidate),
                _ => true,
            });
            if let Some(hit) = hit {
                // What can be chosen stands out from what cannot.
                fill_rrect(cv, row.0, row.1, row.2, row.3, th.round(8.0), th.color("palette.soft"));
                let on = part.selected || matches!(hit, Hit::Root(i) if self.wizard.root.as_deref() == disk.children.get(i as usize).map(|p| p.path.as_str()));
                row_ground(cv, row, on, self.fx.get(hit));
                self.hits.push((row, hit));
            }
            let (fill, _) = diskmap::colors(part.look);
            fill_rrect(cv, cx + 4.0, y + 10.0, 10.0, 10.0, 3.0, fill);
            let figure = size(span.size);
            let fw = self.text.width(&figure, 13.0, Weight::Medium);
            self.text.draw_fit(cv, &part.label, cx + 24.0, y + 19.5, 13.5, Weight::Regular, th.color("palette.text"), (cw - fw - 40.0).max(20.0));
            self.text.draw_right(cv, &figure, cx + cw - 4.0, y + 19.5, 13.0, Weight::Medium, th.color("palette.muted"));
            if i % cols == cols - 1 {
                y += 32.0;
            }
        }
    }

    fn paint_disk(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32) -> f32 {
        let disks: Vec<DiskTile> = self
            .wizard
            .shown_disks()
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let free: u64 = if d.children.is_empty() && d.fstype.is_empty() { d.size_bytes } else { d.free_extents.iter().map(|e| e.size_bytes).sum() };
                DiskTile {
                    hit: Hit::Disk(i as u8),
                    on: self.wizard.disk.as_deref() == Some(d.path.as_str()),
                    refused: self.wizard.refused(d).first().map(|r| t(&format!("disk.reason.{}", r.key()))),
                    title: disk_name(d),
                    used: 1.0 - (free as f64 / d.size_bytes.max(1) as f64) as f32,
                    size: size(d.size_bytes),
                    pairs: vec![(t("disk.timeline.legendFree"), size(free)), (t("common.device"), d.path.clone()), (t("common.serial"), d.serial.clone())],
                }
            })
            .collect();
        if disks.is_empty() {
            let area = (x, y, w, (self.h - y - 20.0).max(260.0));
            self.empty.paint_in(cv, &mut self.text, area, "ui/drive", &t("disk.empty.title"), &t("disk.empty.body"));
            return y + 260.0;
        }
        self.disk_tiles(cv, (x, y, w), &disks) - TILE_GAP
    }

    fn paint_space(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32) -> f32 {
        let Some(disk) = self.wizard.disk_info().cloned() else { return y };
        let beside = match layout::disk_os(&disk) {
            Some(Os::Windows) => tf("disk.intent.beside", &[("os", &t("disk.os.windows"))]),
            Some(Os::MacOs) => tf("disk.intent.beside", &[("os", &t("disk.os.macos"))]),
            Some(Os::Linux) => tf("disk.intent.beside", &[("os", &t("disk.os.linux"))]),
            _ => t("disk.intent.free"),
        };
        let modes: Vec<Choice> = [
            (Mode::Manual, "ui/plus", beside, "disk.intent.free"),
            (Mode::Existing, "ui/swap-vertical", t("disk.intent.replace"), "disk.intent.partition"),
            (Mode::Erase, "ui/eraser", t("disk.intent.erase"), "disk.intent.erase"),
        ]
        .into_iter()
        .map(|(mode, glyph, title, key)| {
            let offered = self.wizard.offers(&disk, mode);
            let small = match (offered, mode) {
                (true, _) => t(&format!("{key}.desc")),
                (false, Mode::Erase) => disk.reasons(Mode::Erase, self.wizard.hardware.live_medium.as_deref()).first().map(|r| t(&format!("disk.reason.{}", r.key()))).unwrap_or_default(),
                (false, _) => t(&format!("{key}.none")),
            };
            Choice { hit: Hit::Intent(mode), glyph, on: offered && self.wizard.mode == mode, enabled: offered, title, small }
        })
        .collect();
        let mut y = self.choices(cv, (x, y, w), 260.0, &modes);
        if !self.wizard.offers(&disk, self.wizard.mode) {
            return y - TILE_GAP;
        }
        // The disk as it is, only where something on it is chosen; as it will be, once it is.
        let gaps = layout::gaps(&disk).iter().filter(|g| g.fits).count();
        let now = self.wizard.mode == Mode::Existing || (self.wizard.mode == Mode::Manual && gaps > 1);
        let after = self.wizard.mode != Mode::Existing || self.wizard.root.is_some();
        for (which, key) in [(false, "disk.timeline.now"), (true, "disk.timeline.after")] {
            if if which { after } else { now } {
                let h = self.map_height(w, which);
                self.map(cv, (x, y, w, h), which, &t(key));
                y += h + TILE_GAP;
            }
        }
        if self.wizard.root_needs_confirm() {
            let name = self.wizard.root_info().map(part_name).unwrap_or_default();
            let msg = tf("disk.existing.confirmShort", &[("name", &name)]);
            let on = self.wizard.root_confirmed;
            y = self.tick_row(cv, x, y, w, Hit::Confirm, on, true, &msg);
        }
        let line = outcome(&self.wizard);
        y = self.notice(cv, (x, y, w), if self.wizard.mode == Mode::Manual { "ui/shield" } else { "ui/warning" }, &line, "");
        if self.wizard.mode != Mode::Existing {
            y = self.paint_sizes(cv, x, y + TILE_GAP, w);
        }
        y
    }

    /// The disks: how much of each is taken, as Monitor shows memory.
    fn disk_tiles(&mut self, cv: &mut Canvas, (x, y, w): (f32, f32, f32), list: &[DiskTile]) -> f32 {
        let th = theme::current();
        let (cols, col) = Self::columns(x, w, list.len().max(2), 330.0);
        let h = TILE_TITLED + parts::RING + TILE_Y + 2.0;
        let mut y = y;
        for (i, d) in list.iter().enumerate() {
            let (cx, cw) = col(i);
            let r = (cx, y, cw, h);
            parts::tile(cv, r);
            self.chosen_ground(cv, r, d.hit, d.on, d.refused.is_none());
            parts::tile_title(cv, &mut self.text, (r.0, r.1, r.2 - 30.0, r.3), &d.title);
            if d.on {
                icon::draw(cv, "ui/check", cx + cw - 28.0, y + 27.0, 18.0, th.color("palette.accent"));
            }
            let ring = (cx + TILE_X, y + TILE_TITLED, parts::RING, parts::RING);
            let (figure, unit) = d.size.split_once(' ').unwrap_or((&d.size, ""));
            parts::ring(cv, &mut self.text, ring, if d.refused.is_some() { 0.0 } else { d.used }, figure, unit);
            let (px, room) = (ring.0 + parts::RING + 20.0, cw - 2.0 * TILE_X - parts::RING - 20.0);
            match &d.refused {
                Some(why) => _ = self.para(cv, px, y + TILE_TITLED + 18.0, room, why, false),
                None => {
                    let list: Vec<(&str, &str)> = d.pairs.iter().filter(|p| !p.1.is_empty()).map(|(k, v)| (k.as_str(), v.as_str())).collect();
                    let tall = list.len() as f32 * theme::line(parts::PAIR_ROW) - 5.0;
                    parts::pairs(cv, &mut self.text, px, ring.1 + (parts::RING - tall) / 2.0, room, parts::PAIR_ROW, &list);
                }
            }
            if i % cols == cols - 1 || i + 1 == list.len() {
                y += h + TILE_GAP;
            }
        }
        y
    }

    /// The new partitions, each with its switch and its size.
    fn paint_sizes(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32) -> f32 {
        let th = theme::current();
        let top = y;
        // For who wants them: closed until pressed.
        let title = t("disk.timeline.exact");
        let row = (x, top + 4.0, self.text.width(&title, 15.0, Weight::Bold) + 60.0, 40.0);
        row_ground(cv, row, false, self.fx.get(Hit::Exact));
        icon::draw(cv, if self.exact { "ui/minus" } else { "ui/plus" }, x + 20.0, row.1 + 20.0, 18.0, th.color("palette.muted"));
        self.text.draw(cv, &title, x + 40.0, row.1 + 25.5, 15.0, Weight::Bold, th.color("palette.text"));
        self.hits.push((row, Hit::Exact));
        let mut y = top + 54.0;
        if !self.exact {
            return y - 10.0;
        }
        let reset = (x + w - 38.0, top + 6.0, 38.0, 38.0);
        lite_ui::button::IconButton::new("ui/undo").size(18.0).paint(cv, reset, self.fx.get(Hit::ResetSizes));
        self.hits.push((reset, Hit::ResetSizes));
        let (cols, col) = Self::columns(x, w, 3, 300.0);
        let cw = col(0).1;
        let rows = [
            (SIZE_SWAP, Role::Swap, Some(Hit::Swap), "disk.manual.swap", "disk.manual.swapHint"),
            (SIZE_HOME, Role::Home, Some(Hit::Home), "disk.toggle.home", "disk.manual.homeHint"),
            (SIZE_ROOT, Role::Root, None, "disk.manual.system", "disk.manual.systemHint"),
        ];
        let inner = cw - 2.0 * TILE_X;
        let hints = rows.map(|r| lite_ui::field::hint_height(&self.text, &t(r.4), inner, &mut self.lines));
        let h = TILE_Y + 26.0 + hints.iter().copied().fold(0.0, f32::max) + 12.0 + FIELD_H + TILE_Y;
        for (i, (f, role, switch, name, hint)) in rows.into_iter().enumerate() {
            let cx = col(i).0;
            let r = (cx, y, cw, h);
            parts::tile(cv, r);
            let bytes = self.size_of(role);
            let on = bytes > 0;
            parts::tile_title(cv, &mut self.text, (r.0, r.1, r.2 - 60.0, r.3), &t(name));
            if let Some(hit) = switch {
                let s = (cx + cw - TILE_X - lite_ui::widgets::SWITCH_W, y + TILE_Y);
                lite_ui::widgets::switch(cv, s.0, s.1, if on { 1.0 } else { 0.0 });
                self.hits.push(((cx, y, cw, h - FIELD_H - TILE_Y), hit));
            }
            self.para(cv, cx + TILE_X, y + TILE_Y + 24.0, inner, &t(hint), false);
            if on {
                if self.focus != Some(f) {
                    let shown = whole_gib(bytes).to_string();
                    if self.fields[f].text() != shown {
                        self.fields[f].set(&shown);
                    }
                }
                let fr = (cx + TILE_X, y + h - TILE_Y - FIELD_H, 110.0, FIELD_H);
                self.fields[f].paint(cv, &mut self.text, fr, FIELD_TEXT, "");
                self.hits.push((fr, Hit::Field(f as u8)));
                self.text.draw(cv, "GiB", fr.0 + fr.2 + 12.0, fr.1 + 24.0, 14.0, Weight::Regular, th.color("palette.muted"));
                // Its share of the room there is.
                let mx = fr.0 + fr.2 + 52.0;
                lite_ui::chart::meter(cv, (mx, fr.1 + FIELD_H / 2.0 - 2.0, (cx + cw - TILE_X - mx).max(10.0), lite_ui::chart::METER_H), (bytes as f64 / self.wizard.usable().max(1) as f64) as f32, lite_ui::chart::Tone::Normal);
            }
            if i % cols == cols - 1 || i == 2 {
                y += h + TILE_GAP;
            }
        }
        y - TILE_GAP
    }

    /// The title of a part of the page; returns where that part begins.
    fn section(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32, title: &str) -> f32 {
        lite_ui::media::heading(cv, &mut self.text, x, y + 30.0, title, w);
        y + 46.0
    }

    // ---------- system version ----------

    /// Who answers in the chat. None is proposed: it is the person's choice.
    fn paint_assistant(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32) -> f32 {
        let chosen = self.wizard.ai.assistant;
        let small = lite_ai::machine::unfit_here(lite_ai::machine::slow()).is_some();
        let archive = lite_ai::ollama::asset().map_or(0, |a| a.size);
        let services: Vec<&str> = lite_ai::presets::PRESETS.iter().filter(|p| p.kind == lite_ai::presets::Kind::Remote).map(|p| p.name).collect();
        // Room for the model while it is converted, and for the system.
        let sizes = self.wizard.fitted();
        let room = sizes.root.max(sizes.home) >= lite_ai::strata_install::PEAK + (10 << 30);
        let mut list = vec![
            (Assistant::Ollama, "ui/monitor", "Ollama".to_string(), if small { t("ai.unfit") } else { tf("ai.ollamaSize", &[("size", &size(archive))]) }),
            (Assistant::Online, "ui/globe", t("ai.online"), services.join(", ")),
            (Assistant::Off, "ui/brain-off", t("profile.ai.off.title"), t("ai.offHint")),
        ];
        if self.wizard.hardware.strata {
            list.insert(0, (Assistant::Strata, "ui/brain", "Qwen4 · Strata".to_string(), t("ai.strata")));
        }
        let list: Vec<Choice> = list.into_iter().map(|(which, glyph, title, small_print)| Choice {
            hit: Hit::Assistant(which),
            glyph,
            on: chosen == which,
            enabled: match which {
                Assistant::Ollama => !small,
                Assistant::Strata => room,
                _ => true,
            },
            title,
            small: small_print,
        }).collect();
        self.choices(cv, (x, y, w), 300.0, &list) - TILE_GAP
    }

    /// Voice and music: any of them, or none.
    fn paint_extras(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32) -> f32 {
        let ai = self.wizard.ai;
        let locale = self.wizard.locale.clone();
        let speech = lite_voice::lang::find(&locale).and_then(|l| l.small.or(l.large));
        let voice = lite_ai::qwen_tts::language(locale.split('_').next().unwrap_or("")).is_some();
        let [model, codec] = [lite_ai::qwen_tts::MODELS[0].size, lite_ai::qwen_tts::CODEC.size];
        let songs = lite_ai::music::yue2::ENGINE_BYTES + lite_ai::music::yue2::LANGUAGE_MODELS[0].1 + lite_ai::music::yue2::SHARED.iter().map(|f| f.1).sum::<u64>();
        let list = [
            Choice { hit: Hit::Listen, glyph: "ui/mic", on: ai.listen && speech.is_some(), enabled: speech.is_some(), title: t("ai.listen"), small: speech.map_or_else(|| t("ai.noModel"), |m| format!("Vosk · {}", size(m.size))) },
            Choice { hit: Hit::Speak, glyph: "ui/volume", on: ai.speak && voice, enabled: voice, title: t("ai.speak"), small: if voice { format!("Qwen3-TTS · {}", size(model + codec + lite_ai::qwen_tts::GNU.size)) } else { t("ai.noVoice") } },
            Choice { hit: Hit::Songs, glyph: "ui/music", on: ai.songs, enabled: true, title: t("ai.songs"), small: format!("{} {} · {}", t("ai.songsHint"), t("ai.nonCommercial"), size(songs)) },
        ];
        let y = self.choices(cv, (x, y, w), 300.0, &list);
        if (ai.speak || ai.songs) && lite_ai::machine::unfit_here(lite_ai::machine::slow()).is_some() {
            return self.para(cv, x, y, w, &t("ai.heavy"), false);
        }
        y - TILE_GAP
    }

    fn paint_driver(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32) -> f32 {
        let mut y = y;
        if self.wizard.hardware.is_t2 {
            y = self.paint_kernel(cv, x, y, w);
        }
        if let Some(card) = self.wizard.hardware.nvidia.clone() {
            y = self.paint_nvidia(cv, x, y, w, &card);
        }
        y - TILE_GAP
    }

    fn paint_nvidia(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32, card: &str) -> f32 {
        let y = self.section(cv, x, y, w, card);
        let own = self.wizard.nvidia;
        let list = [
            Choice { hit: Hit::Nvidia(false), glyph: "ui/unlock", on: !own, enabled: true, title: t("profile.nvidia.open.title"), small: t("profile.nvidia.open.desc") },
            Choice { hit: Hit::Nvidia(true), glyph: "ui/speed", on: own, enabled: true, title: t("profile.nvidia.proprietary.title"), small: t("profile.nvidia.download") },
        ];
        let mut y = self.choices(cv, (x, y, w), 320.0, &list);
        if !own {
            return y;
        }
        if self.wizard.hardware.hybrid {
            y = self.notice(cv, (x, y, w), "ui/info", &t("profile.nvidia.hybridTitle"), &t("profile.nvidia.hybridBody")) + TILE_GAP;
        }
        // The license itself: there may be no browser to read it in.
        let tile = (x, y, w, 330.0);
        parts::tile(cv, tile);
        parts::tile_title(cv, &mut self.text, tile, &t("profile.nvidia.license.driver"));
        let view = (x + TILE_X, y + TILE_TITLED, w - 2.0 * TILE_X, 218.0);
        self.views[LICENSE] = view;
        self.text.wrap(NVIDIA_LICENSE, 13.0, Weight::Regular, view.2 - 14.0, &mut self.lines);
        let step = theme::line(18.0);
        self.lists[LICENSE].layout(self.lines.len() as f32 * step, view.3);
        let off = self.lists[LICENSE].offset();
        let ink = theme::current().color("palette.muted");
        let (text, lines) = (&mut self.text, &self.lines);
        clipped(cv, view, |cv| {
            let first = (off / step) as usize;
            for (n, &(a, b)) in lines.iter().enumerate().skip(first).take((view.3 / step) as usize + 2) {
                text.draw(cv, NVIDIA_LICENSE[a..b].trim_end(), view.0, view.1 + n as f32 * step - off + 13.0, 13.0, Weight::Regular, ink);
            }
        });
        self.lists[LICENSE].paint_bar(cv, view);
        let on = self.wizard.nvidia_license;
        let accept = t("profile.nvidia.license.accept");
        // Next was pressed without it.
        if self.show_errors && !on {
            let th = theme::current();
            fill_ring(cv, (x, y, w, tile.3, th.round(16.0)), (x + 2.0, y + 2.0, w - 4.0, tile.3 - 4.0, (th.round(16.0) - 2.0).max(0.0)), th.color("palette.danger"));
        }
        self.tick_row(cv, x + TILE_X, y + tile.3 - 48.0, view.2, Hit::License, on, true, &accept);
        y + tile.3 + TILE_GAP
    }

    fn paint_kernel(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32) -> f32 {
        let y = self.section(cv, x, y, w, &t("steps.profile.title"));
        let t2 = self.wizard.profile == lite_installer_core::plan::PROFILE_T2;
        let list = [(true, "t2", "ui/shield"), (false, "generic", "ui/monitor")].map(|(is_t2, key, glyph)| Choice {
            hit: Hit::Profile(is_t2),
            glyph,
            on: t2 == is_t2,
            enabled: true,
            title: t(&format!("profile.{key}.title")),
            small: t(&format!("profile.{key}.desc")),
        });
        let y = self.choices(cv, (x, y, w), 320.0, &list);
        let (glyph, title, body) = if !t2 {
            ("ui/warning", "profile.generic.warnTitle", "profile.generic.warnBody")
        } else if self.wizard.hardware.wireless_firmware {
            ("ui/check", "profile.t2.firmwareFoundTitle", "profile.t2.firmwareFoundBody")
        } else {
            ("ui/info", "profile.t2.firmwareMissingTitle", "profile.t2.firmwareMissingBody")
        };
        self.notice(cv, (x, y, w), glyph, &t(title), &t(body)) + TILE_GAP
    }

    // ---------- review ----------

    fn paint_review(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32) -> f32 {
        let Some(disk) = self.wizard.disk_info().cloned() else { return y };
        // What it is about to do, and the only button that does it.
        let (ok, problem) = match &self.wizard.checked {
            None => (false, t("review.validating")),
            Some(c) if c.ok => (true, String::new()),
            Some(c) => (false, format!("{}: {}", t("review.validationFailed"), c.errors.join("; "))),
        };
        let check = t(match self.wizard.mode {
            Mode::Erase => "review.confirm.checkErase",
            Mode::Existing => "review.confirm.checkExisting",
            Mode::Manual => "review.confirm.checkManual",
        });
        let name = t("common.install");
        let ready = self.wizard.step_done(Step::Review);
        let b = Button::new(&name, ButtonKind::Danger).disabled(!ready);
        let bw = b.width(&self.text).max(180.0);
        let beside = w > 620.0;
        let inner = w - 2.0 * TILE_X;
        let room = if beside { inner - bw - 24.0 } else { inner };
        let mut lines = Vec::new();
        self.text.wrap(&check, 14.0, Weight::Regular, room - 36.0, &mut lines);
        let tick_h = (lines.len().max(1) as f32 * theme::line(19.0) + 12.0).max(36.0);
        let bad = lite_ui::field::hint_height(&self.text, &problem, room, &mut lines);
        let h = 2.0 * TILE_Y + tick_h + bad + if beside { 0.0 } else { 52.0 };
        parts::tile(cv, (x, y, w, h));
        let on = self.wizard.ack;
        let below = self.tick_row(cv, x + TILE_X, y + TILE_Y, room, Hit::Ack, on, ok, &check) - 6.0;
        self.para(cv, x + TILE_X, below, room, &problem, self.wizard.checked.is_some());
        let r = if beside { (x + w - TILE_X - bw, y + (h - 40.0) / 2.0, bw, 40.0) } else { (x + TILE_X, y + h - TILE_Y - 40.0, inner, 40.0) };
        b.paint(cv, &mut self.text, r, self.fx.get(Hit::Install));
        if ready {
            self.hits.push((r, Hit::Install));
        }
        let mut y = y + h + TILE_GAP;
        let line = outcome(&self.wizard);
        y = self.notice(cv, (x, y, w), if self.wizard.mode == Mode::Manual { "ui/shield" } else { "ui/warning" }, &line, "") + TILE_GAP;

        let wiz = &self.wizard;
        let mode = t(match wiz.mode {
            Mode::Erase => "disk.intent.erase",
            Mode::Manual => "disk.intent.free",
            Mode::Existing => "disk.intent.replace",
        });
        let target = vec![(t("review.destination"), disk.model.clone()), (String::new(), format!("{} · {}", size(disk.size_bytes), disk.path)), (t("common.serial"), disk.serial.clone()), (t("review.mode"), mode)];
        let assistant = match wiz.ai.assistant {
            Assistant::Later => t("profile.ai.off.meta"),
            Assistant::Off => t("profile.ai.off.title"),
            Assistant::Online => t("ai.online"),
            Assistant::Ollama => "Ollama".into(),
            Assistant::Strata => "Qwen4 · Strata".into(),
        };
        let mut system = vec![(t("steps.assistant.title"), assistant)];
        let extras: Vec<String> = [(wiz.ai.listen, "ai.listen"), (wiz.ai.speak, "ai.speak"), (wiz.ai.songs, "ai.songs")].into_iter().filter(|e| e.0 && wiz.ai.assistant != Assistant::Off).map(|e| t(e.1)).collect();
        for (i, name) in extras.into_iter().enumerate() {
            system.push((if i == 0 { t("steps.extras.title") } else { String::new() }, name));
        }
        if wiz.hardware.nvidia.is_some() {
            system.push((t("review.gpu"), t(if wiz.nvidia { "profile.nvidia.proprietary.title" } else { "profile.nvidia.open.title" })));
        }
        if wiz.hardware.is_t2 {
            system.push((t("review.system"), t(if wiz.profile == lite_installer_core::plan::PROFILE_T2 { "profile.t2.title" } else { "profile.generic.title" })));
        }
        let region = vec![
            (t("region.locale.label"), self.region_name(LOCALE)),
            (t("region.keyboard.label"), self.region_name(KEYBOARD)),
            (t("region.timezone.label"), self.region_name(TIMEZONE)),
        ];
        let account = vec![(t("account.fullName.label"), wiz.full_name.clone()), (t("account.username.label"), wiz.username.clone()), (t("account.hostname.label"), wiz.hostname.clone())];
        let tiles = [(Step::Disk, "steps.disk.label", target), (Step::Language, "steps.region.label", region), (Step::Account, "steps.account.label", account), (Step::Assistant, "steps.assistant.title", system)];
        let steps = wiz.steps();
        let (cols, col) = Self::columns(x, w, 4, 270.0);
        for row in tiles.chunks(cols).enumerate().map(|(k, row)| (k * cols, row)) {
            let most = row.1.iter().map(|t| t.2.len()).max().unwrap_or(0);
            let h = TILE_TITLED + most as f32 * theme::line(parts::PAIR_ROW) + TILE_Y - 4.0;
            for (i, (step, name, pairs)) in row.1.iter().enumerate() {
                let (cx, cw) = col(row.0 + i);
                let r = (cx, y, cw, h);
                let hit = Hit::Step(steps.iter().position(|s| s == step).unwrap_or(0) as u8);
                parts::tile(cv, r);
                parts::tile_title(cv, &mut self.text, (r.0, r.1, r.2 - 40.0, r.3), &t(name));
                // Pressing it goes back to change it.
                let edit = (cx + cw - 44.0, y + 10.0, 34.0, 34.0);
                lite_ui::button::IconButton::new("ui/pencil").size(18.0).paint(cv, edit, self.fx.get(hit));
                self.hits.push((edit, hit));
                let list: Vec<(&str, &str)> = pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                parts::pairs(cv, &mut self.text, cx + TILE_X, y + TILE_TITLED, cw - 2.0 * TILE_X, parts::PAIR_ROW, &list);
            }
            y += h + TILE_GAP;
        }
        y - TILE_GAP
    }

    // ---------- progress ----------

    fn paint_progress(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32) -> f32 {
        let th = theme::current();
        let job = self.job.clone();
        let (cols, col) = Self::columns(x, w, if job.log.is_empty() { 1 } else { 2 }, 380.0);
        let stages: Vec<_> = STAGES.iter().filter(|s| s.0 != "driver" || self.wizard.nvidia).collect();
        let h = TILE_Y * 2.0 + stages.len() as f32 * 34.0;
        let mut y = y;
        if job.no_driver {
            y = self.notice(cv, (x, y, w), "ui/warning", &t("profile.nvidia.failed"), job.log.iter().rev().find(|l| l.starts_with("NVIDIA: ")).map_or("", |l| l.lines().next().unwrap_or(""))) + TILE_GAP;
        }
        let (sx, sw) = col(0);
        parts::tile(cv, (sx, y, sw, h));
        let at = stages.iter().position(|s| s.0 == job.stage);
        for (i, (stage, percent)) in stages.into_iter().enumerate() {
            let done = job.success || at.is_some_and(|a| i < a) || (at.is_none() && job.progress > *percent);
            let active = !job.done && at == Some(i);
            let ink = th.color(if done || active { "palette.text" } else { "palette.faint" });
            let cy = y + TILE_Y + i as f32 * 34.0 + 17.0;
            let mark = sx + TILE_X + 11.0;
            if done {
                lite_ui::canvas::fill_circle(cv, mark, cy, 11.0, th.color("palette.accent"));
                icon::draw(cv, "ui/check", mark, cy, 14.0, th.color("palette.on_accent"));
            } else {
                lite_ui::canvas::fill_circle(cv, mark, cy, 11.0, th.color("palette.soft2"));
                if active {
                    lite_ui::canvas::fill_circle(cv, mark, cy, 5.0, th.color("palette.accent"));
                }
            }
            self.text.draw_fit(cv, &stage_name(stage), mark + 26.0, cy + 5.0, 14.5, if active { Weight::Bold } else { Weight::Regular }, ink, sw - 2.0 * TILE_X - 40.0);
        }
        let mut end = y + h;
        if !job.log.is_empty() {
            let (lx, lw) = col(1);
            let ly = if cols == 2 { y } else { y + h + TILE_GAP };
            parts::tile(cv, (lx, ly, lw, h));
            parts::tile_title(cv, &mut self.text, (lx, ly, lw, h), &t("progress.log"));
            // The last lines: the newest are what explain a failure.
            let fits = ((h - TILE_TITLED - TILE_Y) / 18.0) as usize;
            for (i, line) in job.log.iter().skip(job.log.len().saturating_sub(fits)).enumerate() {
                self.text.draw_fit(cv, line, lx + TILE_X, ly + TILE_TITLED + 12.0 + i as f32 * 18.0, 12.0, Weight::Mono, th.color("palette.muted"), lw - 2.0 * TILE_X);
            }
            end = ly + h;
        }
        if !job.done {
            let name = t(if self.cancelling() { "progress.cancelling" } else { "progress.cancel" });
            let b = Button::new(&name, ButtonKind::Secondary);
            let r = (x, end + TILE_GAP, b.width(&self.text).min(w), 40.0);
            b.paint(cv, &mut self.text, r, self.fx.get(Hit::Cancel));
            self.hits.push((r, Hit::Cancel));
            end = r.1 + r.3;
        }
        end
    }
}

/// The side of the round ground under the icon of a [`Choice`].
const BADGE: f32 = 44.0;

/// Something to choose, on a tile.
struct Choice {
    hit: Hit,
    glyph: &'static str,
    on: bool,
    enabled: bool,
    title: String,
    small: String,
}

/// A disk to choose.
struct DiskTile {
    hit: Hit,
    on: bool,
    refused: Option<String>,
    title: String,
    /// The part of it that is taken.
    used: f32,
    size: String,
    pairs: Vec<(String, String)>,
}

const NVIDIA_LICENSE: &str = include_str!("../data/nvidia-license.txt");

fn step_name(step: Step) -> String {
    t(&format!("steps.{}.title", step.key()))
}

fn disk_name(d: &DiskInfo) -> String {
    if d.model.is_empty() { d.path.clone() } else { d.model.clone() }
}

fn stage_name(stage: &str) -> String {
    match stage {
        "driver" => t("profile.nvidia.proprietary.title"),
        stage => t(&format!("progress.stage.{stage}")),
    }
}

fn field_key(i: usize) -> &'static str {
    match i {
        FULL_NAME => "fullName",
        USERNAME => "username",
        _ => "hostname",
    }
}

fn legend_columns(w: f32) -> usize {
    if w >= 520.0 { 2 } else { 1 }
}

/// The step's icon in the strip of the window's top.
fn step_glyph(step: Step) -> &'static str {
    match step {
        Step::Language => "ui/globe",
        Step::Keyboard => "ui/keyboard",
        Step::Disk => "ui/download",
        Step::Space => "ui/layers",
        Step::Account => "ui/user",
        Step::Assistant => "ui/brain",
        Step::Extras => "ui/mic",
        Step::Driver => "ui/settings",
        Step::Review => "ui/check",
    }
}
