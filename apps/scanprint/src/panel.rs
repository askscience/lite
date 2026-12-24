//! What the columns hold: the printers and one printer's details, the queue,
//! the scan settings.

use lite_scanprint_core::printers::Device;
use lite_scanprint_core::sane::SourceKind;
use lite_scanprint_core::{media_label, Job, JobState, PrinterState};
use lite_ui::button::{Button, ButtonKind};
use lite_ui::column::{Column, Ink, FIELD_H};
use lite_ui::chart;
use lite_ui::{i18n, parts, Weight};

use crate::scanner::{error_text, FORMATS, MODES, SOURCES};
use crate::{icons, status, t, Hit, ScanPrint};

/// The widest the rows of a page grow, as in Settings.
const COLUMN: f32 = 572.0;

fn join(parts: &[&str]) -> String {
    parts.iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join(" \u{b7} ")
}

pub fn job_state(s: JobState) -> &'static str {
    t(match s {
        JobState::Pending => "job.pending",
        JobState::Held => "job.held",
        JobState::Printing => "job.printing",
        JobState::Stopped => "job.stopped",
        JobState::Canceled => "job.canceled",
        JobState::Aborted => "job.aborted",
        JobState::Completed => "job.completed",
    })
}

fn day(secs: Option<i64>) -> String {
    use chrono::TimeZone;
    secs.and_then(|s| chrono::Local.timestamp_opt(s, 0).single()).map(|d| d.format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default()
}

impl ScanPrint {
    pub fn build(&mut self) {
        let mut l = std::mem::take(&mut self.list);
        let mut d = std::mem::take(&mut self.detail);
        let pad = parts::page_pad(self.w);
        if self.section == 1 {
            l.begin_page(self.list_r, pad, COLUMN);
        } else {
            l.begin(self.list_r);
        }
        d.begin_page(self.detail_r, pad, COLUMN);
        match self.section {
            0 => {
                self.device_list(&mut l);
                self.device_page(&mut d);
            }
            1 => self.queue(&mut l),
            _ => self.scan_settings(&mut l),
        }
        l.end();
        d.end();
        (self.list, self.detail) = (l, d);
        self.build_dialog();
    }

    /// Whether the search ended with no printer at all: one page says so, without a list.
    pub fn no_printer(&self) -> bool {
        self.devices.as_ref().is_some_and(|l| l.is_empty()) && self.nearby().is_empty() && self.found.is_some()
    }

    fn device_list(&self, c: &mut Column<Hit>) {
        match &self.devices {
            None => c.spinner(),
            Some(_) if self.no_printer() => c.empty(&self.text, icons::printer, t("devices.empty"), t("devices.emptyHint")),
            Some(list) => {
                for (i, d) in list.iter().enumerate() {
                    let (state, _) = status(&d.printer);
                    let default = if d.printer.is_default && list.len() > 1 { t("devices.default") } else { "" };
                    let on = !self.panes.is_stacked() && self.selected.as_deref() == Some(d.id());
                    c.row_full("ui/printer", d.label(), &join(&[state, default, &d.printer.location]), on, d.printer.state == PrinterState::Printing, None, Some(Hit::Printer(i as u16)));
                }
            }
        }
        let near = self.nearby();
        if !near.is_empty() {
            c.heading(t("devices.found"));
            for (i, f) in near.iter().enumerate() {
                let what = if self.is_adding(&f.uri) { t("devices.adding") } else if f.usb { t("devices.usb") } else { &f.location };
                let model = if f.make_model == f.name { "" } else { &f.make_model };
                c.row_full("ui/printer", &f.name, &join(&[what, model]), false, false, Some(("ui/plus", Hit::Add(i as u16))), Some(Hit::Add(i as u16)));
            }
        } else if self.found.is_none() && self.devices.is_some() {
            c.heading(t("devices.found"));
            c.spinner();
        }
        if !self.scan.list.is_empty() {
            c.heading(t("devices.scanners"));
            for (i, s) in self.scan.list.iter().enumerate() {
                c.row("ui/scanner", &s.name, if s.usb { t("devices.usb") } else { t("devices.scanHint") }, false, Some(Hit::Scanner(i as u16)));
            }
        }
    }

    fn device_page(&self, c: &mut Column<Hit>) {
        let Some(d) = self.current() else {
            // Also with none added yet, when the list has some to add.
            if self.devices.is_some() && !self.no_printer() {
                c.empty(&self.text, icons::printer, t("devices.pick"), "");
            }
            return;
        };
        let (p, tx) = (&d.printer, &self.text);
        c.title(tx, d.label(), "", parts::title_size(self.w));
        let (state, bad) = status(p);
        c.para(tx, state, if bad { Ink::Danger } else { Ink::Muted });
        c.gap(4.0);
        let mut b = vec![(Button::new(t("action.testPage"), ButtonKind::Secondary).icon(icons::file), Hit::Test)];
        if !p.is_default {
            b.push((Button::new(t("action.makeDefault"), ButtonKind::Secondary).icon(icons::star), Hit::Default));
        }
        // Only a queue of CUPS can be stopped and started.
        if d.is_cups() {
            b.push(if p.state == PrinterState::Stopped { (Button::new(t("action.resume"), ButtonKind::Secondary).icon(icons::play), Hit::Resume) } else { (Button::new(t("action.pause"), ButtonKind::Secondary).icon(icons::pause), Hit::Pause) });
        }
        c.buttons(tx, &b, &[]);
        if !p.markers.is_empty() {
            c.group(t("devices.supplies"));
            for m in &p.markers {
                let level = m.level.map_or(t("devices.levelUnknown").to_string(), |l| format!("{l}%"));
                let tone = if m.level.is_some_and(|l| l <= 10) { chart::Tone::Hot } else { chart::Tone::Normal };
                c.meter(&m.name, m.level.unwrap_or(0) as f32 / 100.0, tone, &level);
            }
        }
        let paper = p.media_default.as_deref().map(media_label).unwrap_or_default();
        let uri = p.device_uri.clone().unwrap_or_default();
        c.gap(16.0);
        let list: Vec<(&str, &str)> = [("devices.model", &p.make_model), ("devices.location", &p.location), ("devices.paper", &paper), ("devices.address", &uri)].iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| (t(k), v.as_str())).collect();
        // Side by side, or one under the other where a value would be cut.
        let widest = |w: Weight, f: fn(&(&str, &str)) -> usize| list.iter().map(|p| tx.width(if f(p) == 0 { p.0 } else { p.1 }, 14.0, w)).fold(0.0, f32::max);
        if widest(Weight::Regular, |_| 0) + 14.0 + widest(Weight::Medium, |_| 1) <= c.width() {
            c.pairs(&list);
        } else {
            for (k, v) in &list {
                c.heading(k);
                c.para(tx, v, Ink::Text);
            }
        }
        c.gap(8.0);
        let mut b = Vec::new();
        if d.web().is_some() {
            b.push((Button::new(t("action.webPage"), ButtonKind::Secondary).icon(icons::globe), Hit::Web));
        }
        b.push((Button::new(t("action.rename"), ButtonKind::Secondary).icon(icons::pencil), Hit::Rename));
        b.push((Button::new(t("action.location"), ButtonKind::Secondary).icon(icons::pin), Hit::Place));
        b.push((Button::new(t("action.remove"), ButtonKind::Danger).icon(icons::trash), Hit::Remove));
        c.buttons(tx, &b, &[]);
    }

    /// The jobs in the order of the list: under way, then finished.
    pub fn job_at(&self, i: u16) -> Option<&Job> {
        self.active.iter().chain(&self.finished).nth(i as usize)
    }

    fn queue(&self, c: &mut Column<Hit>) {
        c.title(&self.text, t("section.queue"), "", parts::title_size(self.w));
        if !self.queue_known {
            return c.spinner();
        }
        if self.active.is_empty() && self.finished.is_empty() {
            return c.empty(&self.text, icons::queue, t("queue.empty"), t("queue.emptyHint"));
        }
        for (head, list, from) in [("queue.active", &self.active, 0), ("queue.done", &self.finished, self.active.len())] {
            if list.is_empty() {
                continue;
            }
            c.group(t(head));
            for (k, j) in list.iter().enumerate() {
                let i = (from + k) as u16;
                let title = if j.title.trim().is_empty() { t("job.untitled") } else { &j.title };
                let pages = j.pages.map(|n| i18n::tf("plugin.scanprint.job.pages", &[("count", &n.to_string())])).unwrap_or_default();
                let why = j.reasons.iter().find(|r| r.starts_with("offline") || r.contains("media") || r.contains("door")).map(|r| if r.starts_with("offline") { i18n::t("print.reason.offline") } else { i18n::t("print.reason.noPaper") }).unwrap_or("");
                let sub = join(&[job_state(j.state), why, &self.printer_name(&j.printer), &pages, &day(j.completed.or(j.created))]);
                let cups = self.is_cups_job(j);
                let trail = match j.state {
                    JobState::Held => Some(("ui/play", Hit::JobResume(i))),
                    s if !s.is_final() => Some(("ui/close", Hit::JobCancel(i))),
                    _ if cups => Some(("ui/refresh", Hit::JobAgain(i))),
                    _ => None,
                };
                c.row_full(if j.state == JobState::Aborted { "ui/warning" } else { "ui/doc" }, title, &sub, false, !j.state.is_final(), trail, None);
            }
        }
    }

    fn scan_settings(&self, c: &mut Column<Hit>) {
        let (s, tx) = (&self.scan, &self.text);
        c.heading(t("scan.scanner"));
        if s.looking {
            c.para(tx, t("scan.looking"), Ink::Muted);
            return c.spinner();
        }
        if s.list.is_empty() {
            return c.empty(tx, icons::scanner, t("scan.none"), t("scan.noneHint"));
        }
        c.field(FIELD_H, 0.0, Hit::PickScanner);
        let Some(r) = &s.ready else {
            return match s.error {
                Some(e) => c.para(tx, error_text(e), Ink::Danger),
                None => c.spinner(),
            };
        };
        let o = &r.options;
        let sources: Vec<_> = SOURCES.iter().enumerate().filter(|(_, x)| o.sources.iter().any(|c| c.kind == x.0)).collect();
        if sources.len() > 1 {
            c.heading(t("scan.source"));
            c.segment(tx, &sources.iter().map(|(i, x)| (t(x.1), None, Hit::Source(*i as u8))).collect::<Vec<_>>(), sources.iter().position(|(_, x)| x.0 == s.source).unwrap_or(0));
            if s.source != SourceKind::Flatbed {
                c.para(tx, t("scan.feederHint"), Ink::Muted);
            }
        }
        let modes: Vec<_> = MODES.iter().enumerate().filter(|(_, x)| o.modes.iter().any(|c| c.kind == x.0)).collect();
        if modes.len() > 1 {
            c.heading(t("scan.colour"));
            c.segment(tx, &modes.iter().map(|(i, x)| (t(x.1), None, Hit::Mode(*i as u8))).collect::<Vec<_>>(), modes.iter().position(|(_, x)| x.0 == s.mode).unwrap_or(0));
        }
        if o.resolutions.len() > 1 {
            c.heading(t("scan.resolution"));
            c.field(FIELD_H, 0.0, Hit::Dpi);
        }
        c.heading(t("scan.format"));
        c.segment(tx, &FORMATS.iter().enumerate().map(|(i, f)| (f.1, None, Hit::Format(i as u8))).collect::<Vec<_>>(), FORMATS.iter().position(|f| f.0 == s.format).unwrap_or(0));
        c.gap(4.0);
        let busy = s.busy.is_some();
        let mut b = Vec::new();
        if s.source == SourceKind::Flatbed {
            b.push((Button::new(t("scan.preview"), ButtonKind::Secondary).icon(icons::eye).disabled(busy), Hit::Preview));
        }
        b.push((Button::new(t("scan.scan"), ButtonKind::Primary).icon(icons::scanner).disabled(busy), Hit::Scan));
        c.buttons(tx, &b, &[]);
        if let Some(e) = s.error {
            c.para(tx, error_text(e), Ink::Danger);
        }
    }
}

/// The chosen printer of a list button: its label.
pub fn label_of(d: Option<&Device>) -> String {
    d.map(|d| d.label().to_string()).unwrap_or_default()
}
