//! The print dialog (LiteAura's `printDialog.js`): the document's first page,
//! the printer and its choices, and the Print button, the only way a file
//! reaches a printer.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use lite_scanprint_core::doc::{self, Kind};
use lite_scanprint_core::printers::{self, Device};
use lite_scanprint_core::{media_label, parse_pages, PrintOptions, Sides};
use lite_ui::app::Cx;
use lite_ui::button::{Button, ButtonKind};
use lite_ui::column::{Column, Ink, FIELD_H};
use lite_ui::field::TextField;
use lite_ui::i18n;
use lite_ui::overlay::Modal;
use lite_ui::tiny_skia::{IntSize, Pixmap};
use serde_json::Value;

use crate::{icons, status, Done, Hit, ScanPrint};

/// The row of the dialog's buttons.
const FOOT: f32 = 74.0;

pub struct PrintDialog {
    pub path: PathBuf,
    pub title: String,
    pdf: Option<Arc<Vec<u8>>>,
    pub pages: usize,
    /// Why it cannot be printed (an i18n key).
    pub error: Option<&'static str>,
    /// The chosen printer's id.
    pub printer: Option<String>,
    want: String,
    pub copies: u32,
    pub some: bool,
    pub range: TextField,
    pub color: bool,
    pub two_sided: bool,
    pub paper: Option<String>,
    /// The assistant asks: said over the choices.
    pub assistant: bool,
    /// The page shown and its picture.
    pub page: usize,
    pub picture: Option<(usize, Pixmap)>,
    /// Under way: pages made, of all.
    pub sending: Option<(usize, usize)>,
    stop: Arc<AtomicBool>,
    pub col: Column<Hit>,
    /// Its buttons, always in sight under the choices.
    pub foot: Column<Hit>,
    pub modal: Option<Modal>,
    /// Where the page's picture goes (in the window).
    pub picture_r: Option<lite_ui::R>,
}

impl PrintDialog {
    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

/// The papers worth offering: known ones, each once.
pub fn papers(d: &Device) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for m in &d.printer.media {
        let label = media_label(m);
        if doc::media_size(m).is_some() && !out.iter().any(|(_, l)| *l == label) {
            out.push((m.clone(), label));
        }
    }
    out.truncate(24);
    out
}

/// A file as a PDF, and its pages.
fn load(path: &Path) -> Result<(Arc<Vec<u8>>, usize), &'static str> {
    let big = std::fs::metadata(path).map_or(true, |m| !m.is_file() || m.len() > doc::MAX);
    let kind = doc::kind(path).filter(|_| !big).ok_or("lite.scanprint.cannotPrint")?;
    let failed = "print.failed";
    let pdf = match kind {
        Kind::Pdf => std::fs::read(path).map_err(|_| failed)?,
        Kind::Image => doc::picture(path, doc::A4).map_err(|e| {
            eprintln!("{}: {e}", crate::APP);
            failed
        })?,
        Kind::Text => crate::text::pdf(&String::from_utf8_lossy(&std::fs::read(path).map_err(|_| failed)?), doc::A4),
    };
    let pdf = Arc::new(pdf);
    let n = doc::page_count(&pdf);
    if n == 0 { Err("lite.scanprint.cannotPrint") } else { Ok((pdf, n)) }
}

impl ScanPrint {
    /// Opens the dialog for a file; `ask` holds what the assistant chose.
    pub fn open_print(&mut self, cx: &mut Cx<Self>, path: &Path, ask: Option<Value>) {
        // One under way is not replaced.
        if self.print.as_ref().is_some_and(|p| p.sending.is_some()) {
            return;
        }
        let v = ask.clone().unwrap_or(Value::Null);
        let pages = v["pages"].as_str().unwrap_or("").trim().to_string();
        self.print = Some(PrintDialog {
            path: path.to_path_buf(),
            title: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            pdf: None,
            pages: 0,
            error: None,
            printer: None,
            want: v["printer"].as_str().map(String::from).or_else(|| self.book.last.clone()).unwrap_or_default(),
            copies: v["copies"].as_u64().unwrap_or(1).clamp(1, 99) as u32,
            some: !pages.is_empty(),
            range: TextField::new(&pages),
            color: v["grey"].as_bool() != Some(true),
            two_sided: v["two_sided"].as_bool() == Some(true),
            paper: None,
            assistant: ask.is_some(),
            page: 0,
            picture: None,
            sending: None,
            stop: Arc::default(),
            col: Column::default(),
            foot: Column::default(),
            modal: None,
            picture_r: None,
        });
        self.dialog_printers();
        let path = path.to_path_buf();
        self.spawn(move |done| {
            let r = load(&path);
            lite_core::print::done(&path);
            done(Done::Document(path, r));
        });
        self.relayout(cx);
    }

    pub fn document_ready(&mut self, cx: &mut Cx<Self>, path: PathBuf, r: Result<(Arc<Vec<u8>>, usize), &'static str>) {
        let Some(p) = self.print.as_mut().filter(|p| p.path == path) else { return };
        match r {
            Ok((pdf, n)) => (p.pdf, p.pages) = (Some(pdf), n),
            Err(key) => p.error = Some(key),
        }
        self.show_page(cx, 0);
    }

    /// Draws a page for the dialog, off the UI thread.
    pub fn show_page(&mut self, cx: &mut Cx<Self>, page: usize) {
        let Some(p) = &mut self.print else { return };
        let Some(pdf) = p.pdf.clone() else { return };
        p.page = page.min(p.pages.saturating_sub(1));
        let page = p.page;
        let width = 170.0 * lite_ui::canvas::paint_scale();
        self.spawn(move |done| {
            let pm = doc::picture_of(&pdf, page, width).and_then(|(w, h, rgba)| Pixmap::from_vec(rgba, IntSize::from_wh(w, h)?));
            done(Done::PagePicture(page, pm));
        });
        self.relayout(cx);
    }

    /// The printers are known (again): one is chosen when none is.
    pub fn dialog_printers(&mut self) {
        let Some(p) = &mut self.print else { return };
        let Some(list) = &self.devices else { return };
        if p.printer.as_deref().is_none_or(|id| !list.iter().any(|d| d.id() == id)) {
            let d = printers::pick(list, &p.want).or_else(|| printers::pick(list, ""));
            p.printer = d.map(|d| d.id().to_string());
        }
    }

    pub fn dialog_device(&self) -> Option<&Device> {
        self.print.as_ref().and_then(|p| p.printer.as_deref()).and_then(|id| self.device(id))
    }

    /// The paper that will be used.
    pub fn dialog_paper(&self) -> Option<(String, String)> {
        let (p, d) = (self.print.as_ref()?, self.dialog_device()?);
        let list = papers(d);
        let want = p.paper.as_ref().or(d.printer.media_default.as_ref());
        want.and_then(|w| list.iter().find(|(m, _)| m == w)).or(list.first()).cloned()
    }

    /// Print was pressed.
    pub fn print_now(&mut self, cx: &mut Cx<Self>) {
        let paper = self.dialog_paper().map(|p| p.0);
        let Some(d) = self.dialog_device().cloned() else { return };
        let Some(p) = &mut self.print else { return };
        let (Some(pdf), None) = (p.pdf.clone(), p.sending) else { return };
        let pages = match if p.some { parse_pages(p.range.text()) } else { Ok(Vec::new()) } {
            Ok(r) if !p.some || !doc::chosen(&r, p.pages).is_empty() && !r.is_empty() => r,
            _ => {
                p.range.focused = true;
                return self.say(cx, i18n::t("print.pageRange"), true);
            }
        };
        let o = PrintOptions {
            title: p.title.clone(),
            copies: p.copies,
            pages,
            sides: d.printer.duplex.then_some(if p.two_sided { Sides::LongEdge } else { Sides::One }),
            color: d.printer.color.then_some(p.color),
            media: paper,
        };
        p.sending = Some((0, 0));
        let stop = p.stop.clone();
        self.send(d, pdf, o, stop);
        self.relayout(cx);
    }

    /// Cancel or Escape: stops what is under way, else closes.
    pub fn close_print(&mut self, cx: &mut Cx<Self>) {
        if let Some(p) = &self.print {
            if p.sending.is_some() {
                p.stop.store(true, Ordering::Relaxed);
                return;
            }
        }
        self.print = None;
        self.menu = None;
        if self.only_print {
            return cx.quit();
        }
        self.relayout(cx);
    }

    /// Lays the dialog out for the window.
    pub fn build_dialog(&mut self) {
        let Some(p) = self.print.take() else { return };
        let wide = self.w >= 560.0;
        let bw = Modal::body_width(self.w, wide);
        // The page beside the choices when there is room, else none: the
        // choices matter more on a phone.
        let show = wide && p.error.is_none();
        let left = if show { 186.0 } else { 0.0 };
        let device = p.printer.as_deref().and_then(|id| self.device(id)).cloned();
        self.print = Some(p);
        let paper = self.dialog_paper();
        let Some(mut p) = self.print.take() else { return };
        let mut c = std::mem::take(&mut p.col);
        let mut foot = std::mem::take(&mut p.foot);
        let ready = p.error.is_none() && device.is_some();
        // Twice: once for the height, once in its place.
        for pass in 0..2 {
            let h = c.height() + FOOT - 2.0 * lite_ui::column::PAD;
            let m = Modal::place((self.w, self.h), wide, if show { h.max(300.0) } else { h });
            if pass == 1 {
                p.modal = Some(m);
            }
            let pad = lite_ui::column::PAD;
            let r = (m.body.0 + left - pad, m.body.1 - pad, bw - left + 2.0 * pad, m.body.3 + 2.0 * pad);
            c.begin((r.0, r.1, r.2, r.3 - FOOT));
            foot.begin((r.0, r.1 + r.3 - FOOT, r.2, FOOT));
            let cancel = Button::new(i18n::t("common.cancel"), ButtonKind::Secondary);
            if ready {
                let go = Button::new(i18n::t("print.print"), ButtonKind::Primary).icon(icons::printer).disabled(p.pdf.is_none() || p.sending.is_some());
                foot.buttons(&self.text, &[(go, Hit::Print), (cancel, Hit::CancelPrint)], &[]);
            } else {
                foot.buttons(&self.text, &[(cancel, Hit::CancelPrint)], &[]);
            }
            foot.end();
            let t = &self.text;
            if p.assistant {
                let on = device.as_ref().map(|d| d.label().to_string()).unwrap_or_default();
                let copies = p.copies.to_string();
                let key = if p.copies > 1 { "plugin.scanprint.agent.confirmCopies" } else { "plugin.scanprint.agent.confirm" };
                c.para(t, &i18n::tf(key, &[("name", &p.title), ("printer", &on), ("copies", &copies)]), Ink::Text);
            }
            if let Some(key) = p.error {
                c.empty(t, icons::warning, i18n::t("print.failed"), i18n::t(key));
                c.end();
                continue;
            }
            let Some(d) = &device else {
                if self.devices.is_some() {
                    c.empty(t, icons::printer, i18n::t("print.noPrinters"), i18n::t("print.noPrintersHint"));
                } else {
                    c.spinner();
                }
                c.end();
                continue;
            };
            c.heading(i18n::t("print.printer"));
            c.field(FIELD_H, 0.0, Hit::Destination);
            let (state, bad) = status(&d.printer);
            let line = if d.printer.location.is_empty() { state.to_string() } else { format!("{state} \u{b7} {}", d.printer.location) };
            c.para(t, &line, if bad { Ink::Danger } else { Ink::Muted });
            // The number and its buttons on one line.
            c.gap(8.0);
            let y = c.height() - pad;
            c.tool_at(c.width() - 28.0, y + 8.0, "ui/minus", false, Hit::Copies(-1));
            c.tool_at(c.width() + 6.0, y + 8.0, "ui/plus", false, Hit::Copies(1));
            c.para(t, &format!("{}: {}", i18n::t("print.copies"), p.copies), Ink::Text);
            c.gap(6.0);
            if p.pages != 1 {
                c.heading(i18n::t("print.pages"));
                c.segment(t, &[(i18n::t("print.pagesAll"), None, Hit::AllPages), (i18n::t("print.pagesRange"), None, Hit::SomePages)], p.some as usize);
                if p.some {
                    c.field(FIELD_H, 0.0, Hit::PagesField);
                }
            }
            if d.printer.color {
                c.heading(i18n::t("print.color"));
                c.segment(t, &[(i18n::t("print.colorOn"), None, Hit::Colour(true)), (i18n::t("print.colorOff"), None, Hit::Colour(false))], !p.color as usize);
            }
            if paper.is_some() && papers(d).len() > 1 {
                c.heading(i18n::t("print.paper"));
                c.field(FIELD_H, 0.0, Hit::Paper);
            }
            if d.printer.duplex && p.pages != 1 {
                c.toggle(t, i18n::t("print.twoSided"), "", p.two_sided, Hit::TwoSided);
            }
            if let Some((i, n)) = p.sending {
                c.progress(if n == 0 { 0.03 } else { (i as f32 / n as f32).max(0.03) });
            }
            c.end();
        }
        p.picture_r = p.modal.filter(|_| show).map(|m| (m.body.0, m.body.1, 170.0, 240.0));
        p.col = c;
        p.foot = foot;
        self.print = Some(p);
    }
}
