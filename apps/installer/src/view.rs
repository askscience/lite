//! Painting: the top with the steps, and the page under it. Every hit is added
//! where its thing is drawn.

use lite_installer_core::engine::STAGES;
use lite_installer_core::layout::{self, Os, Span, SpanKind};
use lite_installer_core::plan::{DiskInfo, Mode, Role};
use lite_installer_core::wizard::{Field, Step, Wizard};
use lite_ui::button::{Button, ButtonKind};
use lite_ui::canvas::{fill_rrect, Canvas};
use lite_ui::data::{row_ground, KeyValue};
use lite_ui::diskmap::{self, Look, Part};
use lite_ui::field::{checkbox, hint, label, ToggleRow};
use lite_ui::parts::{page_pad, title_size};
use lite_ui::text::Weight;
use lite_ui::compact::Action;
use lite_ui::top::{self, Fill};
use lite_ui::geom::inflate;
use lite_ui::{feedback, i18n, icon, theme, R};

use crate::*;

/// The size of the text in a field.
pub const FIELD_TEXT: f32 = 14.0;
const FIELD_H: f32 = 38.0;
/// The widest the page's column gets, and that of a form.
const COLUMN: f32 = 720.0;
const FORM: f32 = 520.0;
const ROW: f32 = 56.0;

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
        cv.fill(th.color("palette.background"));
        let pad = page_pad(self.w);
        let form = matches!(self.screen, Screen::Steps(Step::Region | Step::Account));
        let w = (self.w - 2.0 * pad).min(if form { FORM } else { COLUMN });
        let x = ((self.w - w) / 2.0).round();
        let off = self.scroll.offset();
        let y0 = top::H + 6.0 - off;
        let end = match self.screen {
            Screen::Loading => self.paint_state(cv, "ui/drive", t("chrome.installer"), t("state.loading"), None),
            Screen::NotLive => self.paint_state(cv, "ui/usb-drive", t("state.notLive.title"), t("state.notLive.body"), None),
            Screen::Down => self.paint_state(cv, "ui/warning", t("state.helperDown.title"), t("state.helperDown.body"), Some((t("common.retry"), Hit::Retry))),
            Screen::Steps(step) => {
                let y = self.paint_title(cv, x, y0, w, t(&format!("steps.{}.title", step.key())));
                match step {
                    Step::Region => self.paint_region(cv, x, y, w),
                    Step::Disk => self.paint_disk(cv, x, y, w),
                    Step::Account => self.paint_account(cv, x, y, w),
                    Step::Profile => self.paint_profile(cv, x, y, w),
                    Step::Review => self.paint_review(cv, x, y, w),
                }
            }
            Screen::Progress => self.paint_progress(cv, x, y0, w),
        };
        self.scroll.layout((end + off + 24.0).max(0.0), self.h);
        // The page got shorter: draw it again where the scroll now is.
        self.scroll.paint_bar(cv, (0.0, top::H, self.w, self.h - top::H));
        self.paint_top(cv);
        if let Some(i) = self.focus.filter(|i| *i <= TIMEZONE) {
            if let Some(&(r, _)) = self.hits.iter().find(|(_, h)| *h == Hit::Field(i as u8)) {
                self.list.place(&self.text, r, (self.w, self.h));
                self.list.paint(cv, &mut self.text);
            }
        }
    }

    fn paint_top(&mut self, cv: &mut Canvas) {
        let steps = self.wizard.steps();
        let names: Vec<String> = steps.iter().map(|s| t(&format!("steps.{}.label", s.key()))).collect();
        let icons = |s: Step| match s {
            Step::Region => "ui/globe",
            Step::Disk => "ui/drive",
            Step::Account => "ui/user",
            Step::Profile => "ui/layers",
            Step::Review => "ui/check",
        };
        let current = self.step();
        let pages: Vec<(Hit, &str, &str)> = match current {
            Some(_) => steps.iter().enumerate().map(|(i, s)| (Hit::Step(i as u8), names[i].as_str(), icons(*s))).collect(),
            None => Vec::new(),
        };
        let at = current.and_then(|c| steps.iter().position(|s| *s == c)).unwrap_or(0);
        let (back, next, refresh) = (t("common.back"), t("common.next"), t("common.retry"));
        let mut actions = Vec::new();
        if current == Some(Step::Disk) {
            actions.push(Action::named(Hit::Refresh, "ui/refresh", &refresh));
        }
        let fill = Fill {
            pages: &pages,
            page: at,
            back: (current.is_some() && at > 0).then_some((Hit::Back, back.as_str())),
            actions,
            new: current.filter(|s| *s != Step::Review).map(|_| (Hit::Next, "ui/chevron-right", next.as_str())),
            ..Default::default()
        };
        let mut top = std::mem::take(&mut self.top);
        top.layout(&self.text, self.w, &fill);
        self.hits.extend(top.hits().map(|(r, k)| (r, k.unwrap_or(Hit::More))));
        let fx = &self.fx;
        top.paint(cv, &mut self.text, &fill, None, self.scroll.offset() > 0.0, |h| fx.get(h), fx.get(Hit::More));
        self.top = top;
    }

    fn paint_title(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32, title: String) -> f32 {
        let aside = if self.simulated { t("chrome.dryRun") } else { String::new() };
        self.title.layout(&self.text, (x, y, w), title_size(self.w) * 0.8, &title, &aside, 0);
        self.title.paint(cv, &mut self.text, 0.0);
        y + self.title.h + 18.0
    }

    fn paint_state(&mut self, cv: &mut Canvas, glyph: &str, title: String, body: String, button: Option<(String, Hit)>) -> f32 {
        let area: R = (0.0, top::H, self.w, self.h - top::H);
        self.empty.paint_in(cv, &mut self.text, area, glyph, &title, &body);
        if let Some((name, hit)) = button {
            let b = Button::new(&name, ButtonKind::Primary);
            let bw = b.width(&self.text);
            let r = ((self.w - bw) / 2.0, self.h - 90.0, bw, 36.0);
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

    /// A captioned field with what is wrong with it under it.
    fn field(&mut self, cv: &mut Canvas, (x, y, w): (f32, f32, f32), i: usize, caption: &str, note: &str, error: bool) -> f32 {
        label(cv, &mut self.text, x, y, w, caption);
        let r = (x, y + 22.0, w, FIELD_H);
        let placeholder = match i {
            LOCALE => self.wizard.locale.as_str(),
            KEYBOARD => self.wizard.keyboard.as_str(),
            TIMEZONE => self.wizard.timezone.as_str(),
            _ => "",
        };
        self.fields[i].paint(cv, &mut self.text, r, FIELD_TEXT, placeholder);
        self.hits.push((r, Hit::Field(i as u8)));
        let y = r.1 + r.3 + 4.0;
        self.para(cv, x, y, w, note, error) + 14.0
    }

    fn paint_region(&mut self, cv: &mut Canvas, x: f32, mut y: f32, w: f32) -> f32 {
        for (i, key) in [(LOCALE, "locale"), (KEYBOARD, "keyboard"), (TIMEZONE, "timezone")] {
            y = self.field(cv, (x, y, w), i, &t(&format!("region.{key}.label")), "", false);
        }
        y
    }

    fn paint_account(&mut self, cv: &mut Canvas, x: f32, mut y: f32, w: f32) -> f32 {
        let list = [
            (FULL_NAME, Field::FullName, "fullName"),
            (USERNAME, Field::Username, "username"),
            (HOSTNAME, Field::Hostname, "hostname"),
            (PASSWORD, Field::Password, "password"),
            (PASSWORD2, Field::Password2, "password2"),
        ];
        for (i, field, key) in list {
            // What is missing is told once something was typed there and left, or on Next.
            let told = self.show_errors || (!self.fields[i].is_empty() && self.focus != Some(i));
            let problem = self.wizard.problem(field).filter(|_| told).map(|k| i18n::t(&k).to_string());
            let note = match (&problem, i) {
                (Some(p), _) => p.clone(),
                (None, PASSWORD) => t("account.req.length") + " · " + &t("account.req.quality"),
                _ => String::new(),
            };
            y = self.field(cv, (x, y, w), i, &t(&format!("account.{key}.label")), &note, problem.is_some());
        }
        y
    }

    /// A choice among a few: a round mark, a title and a line.
    #[allow(clippy::too_many_arguments)]
    fn choice(&mut self, cv: &mut Canvas, (x, y, w): (f32, f32, f32), hit: Hit, on: bool, enabled: bool, title: &str, small: &str) -> f32 {
        let th = theme::current();
        let small_w = w - 52.0;
        let mut lines = Vec::new();
        self.text.wrap(small, 12.5, Weight::Regular, small_w, &mut lines);
        let h = if small.is_empty() { 44.0 } else { 34.0 + lines.len() as f32 * theme::line(17.0) + 6.0 };
        let r = (x, y, w, h);
        row_ground(cv, r, on, if enabled { self.fx.get(hit) } else { 0.0 });
        let ink = th.color(if enabled { "palette.text" } else { "palette.faint" });
        let mark = if on { "palette.accent" } else { "palette.soft2" };
        lite_ui::canvas::fill_circle(cv, x + 22.0, y + 22.0, 8.0, th.color(mark));
        if on {
            lite_ui::canvas::fill_circle(cv, x + 22.0, y + 22.0, 3.0, th.color("palette.on_accent"));
        }
        self.text.draw_fit(cv, title, x + 42.0, y + 27.0, 14.5, Weight::Medium, ink, w - 52.0);
        let mut ty = y + 45.0;
        for &(a, b) in &lines {
            if let Some(s) = small.get(a..b) {
                self.text.draw(cv, s, x + 42.0, ty, 12.5, Weight::Regular, th.color("palette.muted"));
            }
            ty += theme::line(17.0);
        }
        if enabled {
            self.hits.push((r, hit));
        }
        y + h + 4.0
    }

    /// A box and what it says.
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

    fn disk_rows(&mut self, cv: &mut Canvas, x: f32, mut y: f32, w: f32) -> f32 {
        let th = theme::current();
        let rows: Vec<(u8, String, String, bool, bool)> = self
            .wizard
            .shown_disks()
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let name = if d.model.is_empty() { d.path.clone() } else { d.model.clone() };
                let reason = self.wizard.refused(d).first().map(|r| t(&format!("disk.reason.{}", r.key())));
                let usable = reason.is_none();
                let small = reason.unwrap_or_else(|| format!("{} · {}", size(d.size_bytes), d.path));
                (i as u8, name, small, self.wizard.disk.as_deref() == Some(d.path.as_str()), usable)
            })
            .collect();
        for (i, name, small, on, usable) in rows {
            let r = (x, y, w, ROW);
            let hit = Hit::Disk(i);
            row_ground(cv, r, on, if usable { self.fx.get(hit) } else { 0.0 });
            let ink = th.color(if usable { "palette.text" } else { "palette.faint" });
            icon::draw(cv, "ui/drive", x + 26.0, y + ROW / 2.0, 22.0, ink);
            self.text.draw_fit(cv, &name, x + 50.0, y + 24.0, 14.5, Weight::Medium, ink, w - 60.0);
            self.text.draw_fit(cv, &small, x + 50.0, y + 43.0, 12.5, Weight::Regular, th.color("palette.muted"), w - 60.0);
            if usable {
                self.hits.push((r, hit));
            }
            y += ROW + 4.0;
        }
        y
    }

    /// A bar and its legend: a line a part, pressable where it chooses something.
    fn map(&mut self, cv: &mut Canvas, (x, y, w): (f32, f32, f32), after: bool, caption: &str) -> f32 {
        let Some(disk) = self.wizard.disk_info().cloned() else { return y };
        let spans = if after { self.wizard.after_spans() } else { self.wizard.now_spans() };
        let parts = parts_of(&self.wizard, &disk, &spans, after && self.wizard.mode != Mode::Existing);
        label(cv, &mut self.text, x, y, w, caption);
        let r = (x, y + 24.0, w, diskmap::H);
        let map = if after { &mut self.after_map } else { &mut self.now_map };
        map.layout(r, &parts);
        let active = if after {
            self.after_roles = spans.iter().map(|s| if let SpanKind::New(role) = s.kind { Some(role) } else { None }).collect();
            self.handle.and_then(|role| self.after_roles.iter().position(|r| *r == Some(role)))
        } else {
            None
        };
        let map = if after { &self.after_map } else { &self.now_map };
        map.paint(cv, &mut self.text, &parts, active);
        self.hits.push((inflate(r, 6.0), Hit::Map(after)));
        let th = theme::current();
        let mut y = r.1 + r.3 + 10.0;
        let (cols, gap) = if w >= 520.0 { (2, 16.0) } else { (1, 0.0) };
        let cw = (w - gap * (cols - 1) as f32) / cols as f32;
        for (i, (span, part)) in spans.iter().zip(&parts).enumerate() {
            let cx = x + (i % cols) as f32 * (cw + gap);
            let row = (cx, y, cw, 28.0);
            let hit = span_hit(&self.wizard, span).filter(|h| match h {
                Hit::Root(i) => disk.children.get(*i as usize).is_some_and(DiskInfo::root_candidate),
                _ => true,
            });
            // Choosing is done on the disk as it is.
            let hit = hit.filter(|_| !after);
            if let Some(hit) = hit {
                // What can be chosen stands out from what cannot.
                fill_rrect(cv, row.0, row.1, row.2, row.3, th.round(8.0), th.color("palette.soft"));
                row_ground(cv, row, part.selected || matches!(hit, Hit::Root(i) if self.wizard.root.as_deref() == disk.children.get(i as usize).map(|p| p.path.as_str())), self.fx.get(hit));
                self.hits.push((row, hit));
            }
            let (fill, _) = diskmap::colors(part.look);
            fill_rrect(cv, cx + 6.0, y + 9.0, 10.0, 10.0, 3.0, fill);
            let figure = size(span.size);
            let fw = self.text.width(&figure, 12.5, Weight::Regular);
            self.text.draw_fit(cv, &part.label, cx + 24.0, y + 19.0, 13.0, Weight::Regular, th.color("palette.text"), (cw - fw - 40.0).max(20.0));
            self.text.draw_right(cv, &figure, cx + cw - 8.0, y + 19.0, 12.5, Weight::Regular, th.color("palette.muted"));
            if i % cols == cols - 1 || i + 1 == spans.len() {
                y += 30.0;
            }
        }
        y + 8.0
    }

    fn paint_disk(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32) -> f32 {
        if self.wizard.shown_disks().is_empty() {
            let area = (x, y, w, (self.h - y - 20.0).max(260.0));
            self.empty.paint_in(cv, &mut self.text, area, "ui/drive", &t("disk.empty.title"), &t("disk.empty.body"));
            return y + 260.0;
        }
        let mut y = self.disk_rows(cv, x, y, w) + 10.0;
        let Some(disk) = self.wizard.disk_info().cloned() else { return y };
        let beside = match layout::disk_os(&disk) {
            Some(Os::Windows) => tf("disk.intent.beside", &[("os", &t("disk.os.windows"))]),
            Some(Os::MacOs) => tf("disk.intent.beside", &[("os", &t("disk.os.macos"))]),
            Some(Os::Linux) => tf("disk.intent.beside", &[("os", &t("disk.os.linux"))]),
            _ => t("disk.intent.free"),
        };
        let choices = [
            (Mode::Manual, beside, "disk.intent.free.noneShort"),
            (Mode::Existing, t("disk.intent.replace"), "disk.intent.partition.noneShort"),
            (Mode::Erase, t("disk.intent.erase"), ""),
        ];
        for (mode, title, none) in choices {
            let offered = self.wizard.offers(&disk, mode);
            let small = match (offered, mode) {
                (true, _) => String::new(),
                (false, Mode::Erase) => disk.reasons(Mode::Erase, self.wizard.hardware.live_medium.as_deref()).first().map(|r| t(&format!("disk.reason.{}", r.key()))).unwrap_or_default(),
                (false, _) => t(none),
            };
            let on = offered && self.wizard.mode == mode;
            y = self.choice(cv, (x, y, w), Hit::Intent(mode), on, offered, &title, &small);
        }
        if !self.wizard.offers(&disk, self.wizard.mode) {
            return y;
        }
        y = self.map(cv, (x, y + 10.0, w), false, &t("disk.timeline.now"));
        // Until a partition is chosen, "after" would be the same bar again.
        if self.wizard.mode != Mode::Existing || self.wizard.root.is_some() {
            y = self.map(cv, (x, y + 4.0, w), true, &t("disk.timeline.after"));
        }
        let line = outcome(&self.wizard);
        y = self.para(cv, x, y, w, &line, false) + 8.0;
        if self.wizard.root_needs_confirm() {
            let name = self.wizard.root_info().map(part_name).unwrap_or_default();
            let msg = tf("disk.existing.confirmShort", &[("name", &name)]);
            let on = self.wizard.root_confirmed;
            y = self.tick_row(cv, x, y, w, Hit::Confirm, on, true, &msg);
        }
        if self.wizard.mode != Mode::Existing {
            let w = w.min(420.0);
            let (swap, home) = (self.wizard.sizes.swap > 0, self.wizard.sizes.home > 0);
            for (hit, on, key) in [(Hit::Swap, swap, "disk.manual.swap"), (Hit::Home, home, "disk.toggle.home")] {
                let row = ToggleRow::new(&t(key), "");
                let r = (x, y, w, row.h);
                row.paint(cv, &mut self.text, r, if on { 1.0 } else { 0.0 }, self.fx.get(hit));
                self.hits.push((r, hit));
                y += row.h + 2.0;
            }
        }
        y
    }

    fn paint_profile(&mut self, cv: &mut Canvas, x: f32, mut y: f32, w: f32) -> f32 {
        let t2 = self.wizard.profile == lite_installer_core::plan::PROFILE_T2;
        y = self.choice(cv, (x, y, w), Hit::Profile(true), t2, true, &t("profile.t2.title"), &t("profile.t2.desc"));
        y = self.choice(cv, (x, y, w), Hit::Profile(false), !t2, true, &t("profile.generic.title"), &t("profile.generic.desc"));
        let (title, body) = if !t2 {
            ("profile.generic.warnTitle", "profile.generic.warnBody")
        } else if self.wizard.hardware.wireless_firmware {
            ("profile.t2.firmwareFoundTitle", "profile.t2.firmwareFoundBody")
        } else {
            ("profile.t2.firmwareMissingTitle", "profile.t2.firmwareMissingBody")
        };
        let th = theme::current();
        self.text.draw_fit(cv, &t(title), x, y + 26.0, 14.0, Weight::Bold, th.color("palette.text"), w);
        self.para(cv, x, y + 34.0, w, &t(body), false)
    }

    fn paint_review(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32) -> f32 {
        let Some(disk) = self.wizard.disk_info().cloned() else { return y };
        let wiz = &self.wizard;
        let mode = match wiz.mode {
            Mode::Erase => t("disk.intent.erase"),
            Mode::Manual => t("disk.intent.free"),
            Mode::Existing => t("disk.intent.replace"),
        };
        let mut rows = vec![
            (t("review.destination"), format!("{} · {} · {}", disk.model, size(disk.size_bytes), disk.path)),
            (t("common.serial"), disk.serial.clone()),
            (t("review.mode"), mode),
            (t("region.locale.label"), wiz.locale.clone()),
            (t("region.keyboard.label"), wiz.keyboard.clone()),
            (t("region.timezone.label"), wiz.timezone.clone()),
            (t("review.account"), format!("{} (@{})", wiz.full_name, wiz.username)),
            (t("account.hostname.label"), wiz.hostname.clone()),
        ];
        if wiz.hardware.is_t2 {
            rows.push((t("review.system"), t(if wiz.profile == lite_installer_core::plan::PROFILE_T2 { "profile.t2.title" } else { "profile.generic.title" })));
        }
        let mut kv = KeyValue::default();
        let h = kv.layout(&self.text, rows.iter().map(|(k, v)| (k.as_str(), v.as_str())), w, 0.0);
        let ink = theme::current().color("palette.text");
        kv.paint(cv, &mut self.text, x, y, w, |_| 0.0, |_| ink);
        let mut y = self.map(cv, (x, y + h + 18.0, w), true, &t("disk.timeline.after"));
        let line = outcome(&self.wizard);
        y = self.para(cv, x, y, w, &line, false) + 10.0;
        let (ok, problem) = match &self.wizard.checked {
            None => (false, t("review.validating")),
            Some(c) if c.ok => (true, String::new()),
            Some(c) => (false, format!("{}: {}", t("review.validationFailed"), c.errors.join("; "))),
        };
        y = self.para(cv, x, y, w, &problem, self.wizard.checked.is_some());
        let check = t(match self.wizard.mode {
            Mode::Erase => "review.confirm.checkErase",
            Mode::Existing => "review.confirm.checkExisting",
            Mode::Manual => "review.confirm.checkManual",
        });
        let on = self.wizard.ack;
        y = self.tick_row(cv, x, y + 4.0, w, Hit::Ack, on, ok, &check);
        let name = t("common.install");
        let ready = self.wizard.step_done(Step::Review);
        let b = Button::new(&name, ButtonKind::Danger).disabled(!ready);
        let bw = b.width(&self.text).max(180.0).min(w);
        let r = (x + w - bw, y + 6.0, bw, 40.0);
        b.paint(cv, &mut self.text, r, self.fx.get(Hit::Install));
        if ready {
            self.hits.push((r, Hit::Install));
        }
        r.1 + r.3
    }

    fn paint_progress(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32) -> f32 {
        let th = theme::current();
        let job = self.job.clone();
        let title = t(match (job.done, job.success) {
            (false, _) => "progress.title",
            (true, true) if self.simulated => "progress.dryDoneTitle",
            (true, true) => "progress.installDoneTitle",
            (true, false) => "progress.failed",
        });
        let mut y = self.paint_title(cv, x, y, w, title);
        if job.done {
            let body = match job.success {
                true if self.simulated => t("progress.dryDoneBody"),
                true => t("progress.installDoneBody"),
                false => t("progress.failedBody"),
            };
            y = self.para(cv, x, y, w, &body, false) + 10.0;
            if let Some(e) = &job.error {
                y = self.para(cv, x, y, w, e, true) + 10.0;
            }
        }
        feedback::progress(cv, (x, y, w, 8.0), job.progress as f32 / 100.0, job.done && !job.success);
        self.text.draw_right(cv, &format!("{}%", job.progress), x + w, y + 28.0, 13.0, Weight::Medium, th.color("palette.muted"));
        y += 40.0;
        let at = STAGES.iter().position(|s| s.0 == job.stage);
        for (i, (stage, percent)) in STAGES.iter().enumerate() {
            let done = job.success || at.is_some_and(|a| i < a) || (at.is_none() && job.progress > *percent);
            let active = !job.done && at == Some(i);
            let ink = th.color(if done || active { "palette.text" } else { "palette.faint" });
            if done {
                icon::draw(cv, "ui/check", x + 9.0, y + 12.0, 16.0, th.color("palette.accent"));
            } else {
                lite_ui::canvas::fill_circle(cv, x + 9.0, y + 12.0, if active { 6.0 } else { 3.0 }, th.color(if active { "palette.accent" } else { "palette.soft2" }));
            }
            self.text.draw(cv, &t(&format!("progress.stage.{stage}")), x + 28.0, y + 17.0, 14.0, if active { Weight::Bold } else { Weight::Regular }, ink);
            y += 26.0;
        }
        y += 14.0;
        if job.done {
            let (name, hit, kind) = if job.success { (t("common.restart"), Hit::Restart, ButtonKind::Primary) } else { (t("progress.back"), Hit::ToReview, ButtonKind::Secondary) };
            y = self.action(cv, x, y, w, &name, hit, kind);
        } else {
            let name = t(if self.cancelling() { "progress.cancelling" } else { "progress.cancel" });
            y = self.action(cv, x, y, w, &name, Hit::Cancel, ButtonKind::Secondary);
        }
        if !job.log.is_empty() {
            label(cv, &mut self.text, x, y, w, &t("progress.log"));
            y += 22.0;
            // The last lines: the newest are what explain a failure.
            for line in job.log.iter().skip(job.log.len().saturating_sub(8)) {
                self.text.draw_fit(cv, line, x, y + 14.0, 12.0, Weight::Mono, th.color("palette.muted"), w);
                y += 18.0;
            }
        }
        y
    }

    #[allow(clippy::too_many_arguments)]
    fn action(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32, name: &str, hit: Hit, kind: ButtonKind) -> f32 {
        let b = Button::new(name, kind);
        let bw = b.width(&self.text).min(w);
        let r = (x, y, bw, 36.0);
        b.paint(cv, &mut self.text, r, self.fx.get(hit));
        self.hits.push((r, hit));
        y + 52.0
    }
}
