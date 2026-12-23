//! `lite-scanprint --widgets`: the "Printer" desktop widget (LiteAura's
//! `widget.js`).
//!
//! * 2x1: the default printer and how it is (ready, printing, or what it
//!   needs);
//! * 2x2: its ink or toner too;
//! * 4x2: the jobs under way and a Scan button too.
//!
//! LiteAura asks every 5 to 30 seconds. Here a job under way is asked about
//! every 5 s; an idle printer only every 10 minutes, and at once when the
//! window or a tool says something changed. A tap opens the window.

use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use lite_core::widgets::{self as lw, Host, Item};
use lite_scanprint_core::printers::{self, Device};
use lite_scanprint_core::Job;
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::canvas::Canvas;
use lite_ui::icons::IconFn;
use lite_ui::{i18n, inside, theme, widget as wui, Text, Weight, R};

use crate::panel::job_state;
use crate::{icons, load_book, load_jobs, status, t, APP};

const BUSY: Duration = Duration::from_secs(5);
const CALM: Duration = Duration::from_secs(600);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Open,
    Scan,
}

struct Surf {
    id: Id,
    item: Item,
    w: f32,
    h: f32,
    hover: Option<Hit>,
    empty: Option<wui::EmptyBox>,
}

type Answer = (Option<Device>, Vec<Job>);

struct Widgets {
    host: Host,
    text: Text,
    printer: Option<Device>,
    jobs: Vec<Job>,
    known: bool,
    asking: bool,
    surfs: Vec<Surf>,
    next: Option<Instant>,
    tx: Sender<Answer>,
    rx: Receiver<Answer>,
    wake: UnixStream,
    tell: UnixStream,
}

fn card(s: &Surf) -> R {
    let f = lw::FRAME as f32;
    (f, f, s.w - 2.0 * f, s.h - 2.0 * f)
}

fn scan_r(s: &Surf) -> Option<R> {
    let c = card(s);
    (s.item.w >= 4).then_some((c.0 + c.2 - 16.0 - wui::ACTION, c.1 + (c.3 - wui::ACTION) / 2.0, wui::ACTION, wui::ACTION))
}

impl Widgets {
    /// Asks the printer and the queue off the UI thread.
    fn ask(&mut self) {
        self.next = None;
        if std::mem::replace(&mut self.asking, true) {
            return;
        }
        let tx = self.tx.clone();
        let Ok(tell) = self.tell.try_clone() else { return };
        std::thread::spawn(move || {
            let book = load_book();
            let list = book.list();
            let _ = tx.send((printers::pick(&list, "").cloned(), printers::queue(&book, &mut load_jobs(), false)));
            let _ = (&tell).write_all(b"1");
        });
    }

    fn layout(&mut self, i: usize) {
        let s = &mut self.surfs[i];
        s.empty = None;
        if s.w > 0.0 && self.known && self.printer.is_none() {
            let b = wui::body(card(s));
            let top = b.1 + wui::HEAD_H + wui::GAP;
            s.empty = Some(wui::empty_layout(&self.text, (b.0, top, b.2, b.1 + b.3 - top), None));
        }
    }

    fn layout_all(&mut self, cx: &mut Cx<Self>) {
        for i in 0..self.surfs.len() {
            self.layout(i);
            cx.mark(self.surfs[i].id);
        }
    }

    fn sync(&mut self, cx: &mut Cx<Self>) {
        self.host.sync(cx, APP);
        if self.host.shown.is_empty() {
            return cx.quit();
        }
        self.surfs.retain(|s| self.host.item(s.id).is_some());
        for (id, item) in &self.host.shown {
            match self.surfs.iter_mut().find(|s| s.id == *id) {
                Some(s) => s.item = item.clone(),
                None => self.surfs.push(Surf { id: *id, item: item.clone(), w: 0.0, h: 0.0, hover: None, empty: None }),
            }
        }
    }

    fn paint_surf(&mut self, i: usize, cv: &mut Canvas) {
        let th = theme::current();
        let (fg, muted, danger) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.danger"));
        cv.fill(lite_ui::tiny_skia::Color::TRANSPARENT);
        let s = &self.surfs[i];
        lw::paint_card(cv, s.w, s.h);
        let b = wui::body(card(s));
        let text = &mut self.text;
        let top = wui::head(cv, text, b, Some(icons::printer as IconFn), &String::from(t("widget.title")), "", s.hover == Some(Hit::Open));
        let Some(d) = &self.printer else {
            if let Some(e) = &s.empty {
                wui::empty(cv, text, e, icons::printer, i18n::t("print.noPrinters"), None, false);
            }
            return;
        };
        let scan = scan_r(s);
        let left = scan.map_or(b.2, |r| r.0 - b.0 - 14.0);
        let (state, bad) = status(&d.printer);
        text.draw_fit(cv, d.label(), b.0, top + 14.0, 15.0, Weight::Medium, fg, left);
        text.draw_fit(cv, state, b.0, top + 32.0, 12.5, Weight::Regular, if bad { danger } else { muted }, left);
        if s.item.h >= 2 {
            let mut y = top + 50.0;
            if s.item.w >= 4 && !self.jobs.is_empty() {
                let n = i18n::tf("plugin.scanprint.widget.jobs", &[("count", &self.jobs.len().to_string())]);
                text.draw_fit(cv, &n, b.0, y + 4.0, 12.0, Weight::Medium, muted, left);
                for j in self.jobs.iter().take(((b.1 + b.3 - y - 8.0) / 18.0).max(0.0) as usize) {
                    y += 18.0;
                    text.draw_fit(cv, &format!("{} \u{b7} {}", job_state(j.state), j.title), b.0, y + 4.0, 12.5, Weight::Regular, fg, left);
                }
            } else {
                // Only the levels the printer knows.
                let list: Vec<_> = d.printer.markers.iter().filter_map(|m| Some((m, m.level?))).collect();
                let step = 22.0;
                for (m, level) in list.iter().take(((b.1 + b.3 - y + 8.0) / step).max(0.0) as usize) {
                    let color = m.color.as_deref().and_then(|c| lite_ui::theme::parse_hex(c).ok()).unwrap_or(fg);
                    // A ring, so black ink shows on a dark card.
                    lite_ui::canvas::fill_circle(cv, b.0 + 4.0, y + 1.0, 5.0, muted);
                    lite_ui::canvas::fill_circle(cv, b.0 + 4.0, y + 1.0, 4.0, color);
                    text.draw_fit(cv, &m.name, b.0 + 14.0, y + 5.0, 11.5, Weight::Regular, muted, left * 0.45 - 14.0);
                    let x = b.0 + left * 0.48;
                    wui::meter(cv, (x, y - 1.0, left * 0.52, 4.0), *level as f32 / 100.0);
                    y += step;
                }
            }
        }
        if let Some(r) = scan {
            wui::action(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, icons::scanner, wui::Tone::Accent, s.hover == Some(Hit::Scan));
        }
    }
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
        if (s.w, s.h) != (w as f32, h as f32) {
            (s.w, s.h) = (w as f32, h as f32);
            self.layout(i);
        }
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        let Some(s) = self.surfs.iter_mut().find(|s| s.id == id) else { return };
        let at = |x: f32, y: f32| if scan_r(s).is_some_and(|r| inside(r, x, y)) { Some(Hit::Scan) } else { inside(card(s), x, y).then_some(Hit::Open) };
        let on = match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => at(x, y),
            Pointer::Release { button: BTN_LEFT, x, y } => {
                let h = at(x, y);
                match h {
                    Some(Hit::Scan) => lw::open_app(APP, Some("scan")),
                    Some(Hit::Open) => lw::open_app(APP, Some(if self.jobs.is_empty() { "devices" } else { "queue" })),
                    None => {}
                }
                h
            }
            Pointer::Leave => None,
            _ => return,
        };
        if s.hover != on {
            s.hover = on;
            cx.mark(id);
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        if matches!(msg, "reload" | "refresh") {
            if msg == "reload" {
                self.sync(cx);
                self.layout_all(cx);
            }
            self.ask();
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let mut buf = [0u8; 16];
        while matches!(self.wake.read(&mut buf), Ok(n) if n > 0) {}
        if let Some((p, j)) = self.rx.try_iter().last() {
            self.asking = false;
            self.known = true;
            self.next = Some(Instant::now() + if j.is_empty() { CALM } else { BUSY });
            if p != self.printer || j != self.jobs || self.surfs.iter().any(|s| s.empty.is_none()) {
                (self.printer, self.jobs) = (p, j);
                self.layout_all(cx);
            }
        }
        if self.next.is_some_and(|t| Instant::now() >= t) {
            self.ask();
        }
    }

    fn wake_in(&self) -> Option<Duration> {
        self.next.map(|t| t.saturating_duration_since(Instant::now()))
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        vec![self.wake.as_fd()]
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.layout_all(cx);
    }
}

pub fn run() {
    if app::send(&lw::bus_name(APP), "reload") {
        return;
    }
    let Ok((wake, tell)) = UnixStream::pair() else { return };
    let _ = wake.set_nonblocking(true);
    let _ = tell.set_nonblocking(true);
    app::run(&lw::bus_name(APP), move |cx: &mut Cx<Widgets>| {
        let (tx, rx) = channel();
        let mut w = Widgets { host: Host::default(), text: Text::new(), printer: None, jobs: Vec::new(), known: false, asking: false, surfs: Vec::new(), next: None, tx, rx, wake, tell };
        w.sync(cx);
        w.ask();
        w
    });
}
