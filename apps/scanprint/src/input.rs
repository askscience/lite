//! Scan & Print's pointer, keys and what each control does.

use lite_ui::app::{Cx, Pointer, BTN_LEFT};
use lite_ui::dialog::{DialogEvent, Prompt};
use lite_ui::field::FieldEvent;
use lite_ui::keys::{code, Key};
use lite_ui::menu::Menu;
use lite_ui::{i18n, inside};

use crate::scanner::{Hold, FORMATS, MODES, SOURCES};
use crate::{dialog, t, Choose, Hit, Pane, ScanPrint, Typed, Yes};

impl ScanPrint {
    /// Opens the list under a select button.
    fn choose(&mut self, cx: &mut Cx<Self>, what: Choose) {
        let (items, on, from): (Vec<String>, Option<usize>, Hit) = match what {
            Choose::Destination => {
                let list = self.devices.as_deref().unwrap_or_default();
                let on = self.print.as_ref().and_then(|p| p.printer.as_deref()).and_then(|id| list.iter().position(|d| d.id() == id));
                (list.iter().map(|d| d.label().to_string()).collect(), on, Hit::Destination)
            }
            Choose::Paper => {
                let list = self.dialog_device().map(dialog::papers).unwrap_or_default();
                let cur = self.dialog_paper().map(|p| p.0);
                (list.iter().map(|p| p.1.clone()).collect(), list.iter().position(|p| Some(&p.0) == cur.as_ref()), Hit::Paper)
            }
            Choose::Scanner => (self.scan.list.iter().map(|s| s.name.clone()).collect(), self.scan.list.iter().position(|s| Some(&s.device) == self.scan.device.as_ref()), Hit::PickScanner),
            Choose::Dpi => {
                let list = self.scan.ready.as_ref().map(|r| r.options.resolutions.clone()).unwrap_or_default();
                let on = list.iter().position(|d| *d == self.scan.dpi);
                (list.iter().map(|d| i18n::tf("plugin.scanprint.scan.dpi", &[("dpi", &d.to_string())])).collect(), on, Hit::Dpi)
            }
        };
        let (Some(r), false) = (self.rect_of(from), items.is_empty()) else { return };
        self.menu = Some((Menu::open(&self.text, &items, on, r, (self.w, self.h)), what));
        cx.mark(self.win);
    }

    fn chosen(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some((_, what)) = self.menu.take() else { return };
        match what {
            Choose::Destination => {
                let id = self.devices.as_deref().and_then(|l| l.get(i)).map(|d| d.id().to_string());
                if let Some(p) = &mut self.print {
                    (p.printer, p.paper) = (id, None);
                }
            }
            Choose::Paper => {
                let paper = self.dialog_device().and_then(|d| dialog::papers(d).into_iter().nth(i)).map(|p| p.0);
                if let Some(p) = &mut self.print {
                    p.paper = paper;
                }
            }
            Choose::Scanner => {
                if let Some(s) = self.scan.list.get(i).cloned() {
                    self.scan.area = None;
                    self.use_scanner(s.device);
                }
            }
            Choose::Dpi => {
                if let Some(d) = self.scan.ready.as_ref().and_then(|r| r.options.resolutions.get(i)) {
                    self.scan.dpi = *d;
                    self.scan.save();
                }
            }
        }
        self.relayout(cx);
    }

    fn typing(&mut self, cx: &mut Cx<Self>, msg: &str, value: &str, what: Typed) {
        let mut p = Prompt::new(msg.to_string(), value, i18n::t("print.save"), i18n::t("common.cancel"));
        p.layout(&self.text, self.w, self.h);
        self.prompt = Some((p, what));
        cx.mark(self.win);
    }

    pub fn press(&mut self, cx: &mut Cx<Self>, h: Hit, x: f32, _y: f32) {
        lite_ui::app::trace_input(format_args!("acted {h:?}"));
        match h {
            Hit::Section(i) => self.go(cx, i as usize),
            Hit::Refresh => {
                match self.section {
                    0 => {
                        self.read_printers();
                        self.look_for_printers();
                    }
                    1 => self.read_queue(),
                    _ => self.look_for_scanners(),
                }
                self.relayout(cx);
            }
            Hit::More => {
                let pages = self.pages();
                let fill = self.fill(&pages);
                self.top.toggle_menu(&self.text, &fill, (self.w, self.h));
                cx.mark(self.win);
            }
            Hit::MoreRow(_) | Hit::MenuRow(_) | Hit::Glass => {}
            Hit::Back => {
                self.panes.back();
                self.relayout(cx);
            }
            Hit::Printer(i) => {
                self.selected = self.devices.as_deref().and_then(|l| l.get(i as usize)).map(|d| d.id().to_string());
                self.detail.scroll.reset();
                self.panes.show(Pane::Detail);
                self.relayout(cx);
            }
            Hit::Add(i) => self.add(cx, i as usize),
            Hit::Scanner(i) => {
                if let Some(s) = self.scan.list.get(i as usize).cloned() {
                    self.go(cx, 2);
                    self.use_scanner(s.device);
                    self.relayout(cx);
                }
            }
            Hit::Test => {
                if let Some(d) = self.current().cloned() {
                    self.ask(cx, format!("{} \u{b7} {}", t("action.testPage"), d.label()), i18n::t("print.print"), false, Yes::Test(d));
                }
            }
            Hit::Default => {
                if let Some(d) = self.current().cloned() {
                    self.make_default(d);
                }
            }
            Hit::Pause | Hit::Resume => {
                if let Some(id) = self.current().filter(|d| d.is_cups()).map(|d| d.id().to_string()) {
                    let stop = h == Hit::Pause;
                    self.admin(String::new(), move || if stop { lite_scanprint_core::admin::pause(&id) } else { lite_scanprint_core::admin::resume(&id) });
                }
            }
            Hit::Web => {
                if let Some(u) = self.current().and_then(|d| d.web()) {
                    lite_core::open::later(u);
                }
            }
            Hit::Rename => {
                if let Some(d) = self.current().cloned() {
                    self.typing(cx, t("action.renamePrompt"), d.label(), Typed::Rename(d.id().into()));
                }
            }
            Hit::Place => {
                if let Some(d) = self.current().cloned() {
                    self.typing(cx, t("action.locationPrompt"), &d.printer.location, Typed::Place(d.id().into()));
                }
            }
            Hit::Remove => {
                if let Some(d) = self.current().cloned() {
                    let msg = i18n::tf("plugin.scanprint.action.removeConfirm", &[("name", d.label())]);
                    self.ask(cx, msg, t("action.remove"), true, Yes::Remove(d));
                }
            }
            Hit::JobPause(i) | Hit::JobResume(i) | Hit::JobCancel(i) => {
                if let Some(j) = self.job_at(i).cloned() {
                    self.job_step(j, h);
                }
            }
            Hit::JobAgain(i) => {
                if let Some(j) = self.job_at(i).cloned() {
                    self.ask(cx, format!("{} \u{b7} {}", t("action.again"), j.title), i18n::t("print.print"), false, Yes::Again(j));
                }
            }
            Hit::PickScanner => self.choose(cx, Choose::Scanner),
            Hit::Dpi => self.choose(cx, Choose::Dpi),
            Hit::Source(i) => {
                self.scan.source = SOURCES[(i as usize).min(2)].0;
                self.scan.save();
                self.relayout(cx);
            }
            Hit::Mode(i) => {
                self.scan.mode = MODES[(i as usize).min(2)].0;
                self.scan.save();
                self.relayout(cx);
            }
            Hit::Format(i) => {
                self.scan.format = FORMATS[(i as usize).min(2)].0;
                self.scan.save();
                self.relayout(cx);
            }
            Hit::Preview => {
                self.start_scan(true);
                self.relayout(cx);
            }
            Hit::Scan => {
                self.start_scan(false);
                self.relayout(cx);
            }
            Hit::CancelScan => self.stop_scan(),
            Hit::Save => {
                self.save_pages();
                self.relayout(cx);
            }
            Hit::Whole => {
                self.scan.area = None;
                self.relayout(cx);
            }
            Hit::Page(i) => {
                self.scan.strip.active = i as usize;
                self.scan.strip.begin_drag(i as usize);
                cx.mark(self.win);
            }
            Hit::PageBack | Hit::PageForward | Hit::PageDelete => self.page_step(h),
            Hit::PagesClear => self.ask(cx, t("scan.clearConfirm").into(), t("scan.clear"), true, Yes::ClearPages),
            Hit::ShowFiles => {
                if let Some(f) = self.scan.saved.first().and_then(|f| f.parent()) {
                    if let Ok(rel) = f.strip_prefix(crate::home()) {
                        lite_core::bus::send_or_start("lite-files", &format!("open {}", rel.display()));
                    }
                }
            }
            Hit::Destination => self.choose(cx, Choose::Destination),
            Hit::Paper => self.choose(cx, Choose::Paper),
            Hit::Copies(d) => {
                if let Some(p) = &mut self.print {
                    p.copies = (p.copies as i32 + d as i32).clamp(1, 99) as u32;
                }
                self.relayout(cx);
            }
            Hit::AllPages | Hit::SomePages | Hit::Colour(_) | Hit::TwoSided => {
                if let Some(p) = &mut self.print {
                    match h {
                        Hit::AllPages => p.some = false,
                        Hit::SomePages => (p.some, p.range.focused) = (true, true),
                        Hit::Colour(on) => p.color = on,
                        _ => p.two_sided = !p.two_sided,
                    }
                }
                self.relayout(cx);
            }
            Hit::PagesField => {
                let r = self.rect_of(h);
                if let (Some(p), Some(r)) = (&mut self.print, r) {
                    p.range.focused = true;
                    p.range.click(&self.text, r, x, 13.5);
                }
                cx.mark(self.win);
            }
            Hit::Print => self.print_now(cx),
            Hit::CancelPrint | Hit::CloseDialog => self.close_print(cx),
            Hit::PrevPage | Hit::NextPage => {
                if let Some(p) = &self.print {
                    let to = if h == Hit::PrevPage { p.page.saturating_sub(1) } else { (p.page + 1).min(p.pages.saturating_sub(1)) };
                    if to != p.page {
                        self.show_page(cx, to);
                    }
                }
            }
            Hit::DlgOk => {
                if self.prompt.is_some() {
                    self.typed(cx);
                } else {
                    self.answer_yes(cx);
                }
            }
            Hit::DlgCancel => {
                self.prompt = None;
                self.confirm = None;
                cx.mark(self.win);
            }
        }
    }

    pub fn on_pointer(&mut self, cx: &mut Cx<Self>, ev: Pointer) {
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                let g = self.scan.glass;
                if self.scan.hold != Hold::None {
                    self.scan.drag((x - g.0) / g.2, (y - g.1) / g.3);
                    cx.mark_area(self.win, self.detail_r);
                    return;
                }
                if self.scan.strip.dragging() {
                    self.scan.strip.drag_to(x, y);
                    cx.mark_area(self.win, self.scan.strip.view());
                    return;
                }
                let h = if let Some((m, _)) = &self.menu {
                    (0..64).find(|&i| m.row_rect(i).is_some_and(|r| inside(r, x, y))).map(|i| Hit::MenuRow(i as u16))
                } else if self.top.bar.menu_open() {
                    self.top.bar.menu_rows().find(|(r, _)| inside(*r, x, y)).map(|(_, i)| Hit::MoreRow(i as u8))
                } else {
                    self.hit_at(x, y)
                };
                self.hover(cx, h);
            }
            Pointer::Leave => self.hover(cx, None),
            Pointer::Scroll { dy } => {
                let Some((_, x, y)) = cx.pointer() else { return };
                let moved = if let Some((m, _)) = &mut self.menu {
                    m.scroll(dy)
                } else if let Some(p) = &mut self.print {
                    p.col.scroll.by(dy)
                } else if self.confirm.is_some() || self.prompt.is_some() {
                    false
                } else if self.section == 2 && inside(self.scan.strip.view(), x, y) {
                    self.scan.strip.scroll_by(dy)
                } else if inside(self.list_r, x, y) && self.shows(Pane::List) {
                    self.list.scroll.by(dy)
                } else {
                    self.detail.scroll.by(dy)
                };
                if moved {
                    cx.mark(self.win);
                }
            }
            Pointer::Press { button: BTN_LEFT, x, y } => self.pressed(cx, x, y),
            Pointer::Release { button: BTN_LEFT, .. } => {
                if self.scan.hold != Hold::None {
                    self.scan.drop_hold();
                    self.relayout(cx);
                }
                if let Some((from, to)) = self.scan.strip.end_drag() {
                    self.move_page(from, to);
                }
            }
            _ => {}
        }
    }

    fn hover(&mut self, cx: &mut Cx<Self>, h: Option<Hit>) {
        if self.fx.current() == h {
            return;
        }
        let rows: Vec<Hit> = self.fx.hover(h);
        for k in rows {
            match k {
                Hit::MenuRow(_) => cx.mark(self.win),
                k => self.mark_hit(cx, k),
            }
        }
        self.fx_running = true;
    }

    fn pressed(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        if self.panes.running() {
            self.panes.settle();
        }
        if let Some((m, _)) = &self.menu {
            let row = (0..64).find(|&i| m.row_rect(i).is_some_and(|r| inside(r, x, y)));
            match row {
                Some(i) => self.chosen(cx, i),
                None => self.menu = None,
            }
            return cx.mark(self.win);
        }
        if self.top.bar.menu_open() {
            let pages = self.pages();
            let fill = self.fill(&pages);
            let pick = self.top.bar.menu_rows().find(|(r, _)| inside(*r, x, y)).and_then(|(_, i)| self.top.menu_action(&fill, i));
            self.top.bar.close_menu();
            cx.mark(self.win);
            if let Some(k) = pick {
                self.press(cx, k, x, y);
            }
            return;
        }
        if let Some((p, _)) = &mut self.prompt {
            match p.press(&self.text, x, y) {
                DialogEvent::Submit => self.typed(cx),
                DialogEvent::Cancel => self.prompt = None,
                _ => {}
            }
            return cx.mark(self.win);
        }
        if let Some(p) = &mut self.print {
            p.range.focused = false;
        }
        match self.hit_at(x, y) {
            Some(Hit::Glass) => {
                let g = self.scan.glass;
                self.scan.grab(((x - g.0) / g.2).clamp(0.0, 1.0), ((y - g.1) / g.3).clamp(0.0, 1.0));
            }
            Some(h) => self.press(cx, h, x, y),
            None if y < lite_ui::top::H && self.confirm.is_none() => cx.begin_move(self.win),
            None => cx.mark(self.win),
        }
    }

    pub fn on_key(&mut self, cx: &mut Cx<Self>, key: Key) {
        if let Some((p, _)) = &mut self.prompt {
            match p.key(key) {
                DialogEvent::Submit => self.typed(cx),
                DialogEvent::Cancel => self.prompt = None,
                _ => {}
            }
            return cx.mark(self.win);
        }
        if self.confirm.is_some() {
            // Enter does not print: a key pressed as the question appears must
            // not spend paper.
            if key.code == code::ESC {
                self.press(cx, Hit::DlgCancel, 0.0, 0.0);
            }
            return;
        }
        if key.code == code::ESC {
            if self.menu.take().is_some() || self.top.bar.close_menu().is_some() {
                return cx.mark(self.win);
            }
            if self.print.is_some() {
                return self.close_print(cx);
            }
            if self.scan.busy.is_some() {
                return self.stop_scan();
            }
            if self.panes.is_stacked() && self.section == 0 {
                self.press(cx, Hit::Back, 0.0, 0.0);
            }
            return;
        }
        if let Some(p) = self.print.as_mut().filter(|p| p.range.focused) {
            if !matches!(p.range.key(key), FieldEvent::Ignored) {
                self.mark_hit(cx, Hit::PagesField);
            }
            return;
        }
        if self.section == 2 && self.print.is_none() {
            match key.code {
                code::DELETE if !self.scan.pictures.pages.is_empty() => self.page_step(Hit::PageDelete),
                code::LEFT => self.page_step(Hit::PageBack),
                code::RIGHT => self.page_step(Hit::PageForward),
                _ => {}
            }
        }
    }
}
