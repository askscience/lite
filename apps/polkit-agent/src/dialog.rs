//! The password window (`lite-polkit-agent --dialog`): what is asked, who
//! answers (a choice when several administrators can), the password, Cancel
//! and Authenticate. The request comes on stdin from the agent; the exit
//! status is the answer (0 authenticated). The conversation with polkit's
//! helper runs here, so the password never leaves this process; it is not
//! logged, and the field is emptied once it is sent.

use std::os::fd::{AsFd, BorrowedFd};
use std::sync::atomic::{AtomicI32, Ordering};

use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec, BTN_LEFT};
use lite_ui::button::{Button, ButtonKind};
use lite_ui::canvas::fill_circle;
use lite_ui::field::{FieldEvent, TextField};
use lite_ui::menu::{Menu, Select};
use lite_ui::{feedback, i18n, icon, inside, keys, Canvas, Key, Text, Weight, R};

use crate::helper::{Line, Session};
use crate::{Request, APP};

static RESULT: AtomicI32 = AtomicI32::new(1);

const PAD: f32 = 22.0;
const W: f32 = 420.0;
const FIELD_H: f32 = 36.0;
const BUTTON_H: f32 = 34.0;
const TEXT: f32 = 14.0;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Hit {
    User,
    Field,
    Cancel,
    Ok,
    MenuRow(usize),
}

struct Dialog {
    id: Id,
    w: f32,
    h: f32,
    text: Text,
    req: Request,
    user: usize,
    field: TextField,
    /// PAM's question when it asked something else than the password.
    prompt: String,
    error: String,
    info: String,
    session: Option<Session>,
    /// The password typed before the helper asked for it.
    pending: Option<String>,
    menu: Option<Menu>,
    hits: Vec<(R, Hit)>,
    fx: Fades<Hit>,
    fx_running: bool,
    msg_lines: Vec<(usize, usize)>,
    spin: f32,
}

impl Dialog {
    fn busy(&self) -> bool {
        self.session.is_some() && self.pending.is_some() || self.session.is_some() && self.prompt.is_empty()
    }

    fn layout_height(&mut self) -> f32 {
        self.text.wrap(&self.req.message, TEXT, Weight::Regular, self.w - 2.0 * PAD, &mut self.msg_lines);
        let mut y = 76.0 + self.msg_lines.len() as f32 * lite_ui::theme::line(19.0) + 10.0;
        if !self.req.program.is_empty() {
            y += 28.0;
        }
        if self.req.users.len() > 1 {
            y += 22.0 + FIELD_H + 10.0;
        }
        y += 22.0 + FIELD_H + 8.0 + 20.0 + 14.0 + BUTTON_H + PAD;
        y
    }

    fn paint_all(&mut self, cv: &mut Canvas) {
        let th = lite_ui::theme::current();
        let (fg, muted, accent, danger) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"), th.color("palette.danger"));
        lite_ui::glass::fill_window(cv, th.color("palette.panel"));
        if lite_ui::glass::mode() == lite_ui::glass::Mode::Off {
            // In the tone at the top, as the menus of the bar.
            lite_ui::canvas::tone_body(cv, (0.0, 0.0, self.w, self.h), 0.0, 230.0, th.color("palette.tone"), th.color("palette.panel"));
        }
        self.hits.clear();
        let inner = self.w - 2.0 * PAD;
        // The lock and the title.
        fill_circle(cv, PAD + 20.0, PAD + 20.0, 20.0, th.color("palette.soft"));
        icon::draw(cv, "ui/lock", PAD + 20.0, PAD + 20.0, 20.0, th.accent_ink());
        lite_ui::media::heading(cv, &mut self.text, PAD + 54.0, PAD + 27.0, i18n::t("polkit.title"), inner - 54.0);
        let mut y = 76.0;
        for &(s, e) in &self.msg_lines {
            if let Some(line) = self.req.message.get(s..e) {
                self.text.draw(cv, line, PAD, y + TEXT, TEXT, Weight::Regular, fg);
            }
            y += lite_ui::theme::line(19.0);
        }
        y += 10.0;
        if !self.req.program.is_empty() {
            let line = i18n::tf("polkit.program", &[("program", &self.req.program)]);
            self.text.draw_fit(cv, &line, PAD, y + 12.0, 12.5, Weight::Regular, muted, inner);
            y += 28.0;
        }
        let u = &self.req.users[self.user];
        let who = if u.display == u.name { u.name.clone() } else { format!("{} ({})", u.display, u.name) };
        if self.req.users.len() > 1 {
            self.text.draw_fit(cv, i18n::t("polkit.as"), PAD, y + 13.0, 12.5, Weight::Regular, muted, inner);
            y += 22.0;
            let r = (PAD, y, inner, FIELD_H);
            Select::new(&who).open(self.menu.is_some()).paint(cv, &mut self.text, r, self.fx.get(Hit::User));
            self.hits.push((r, Hit::User));
            y += FIELD_H + 10.0;
        }
        let label = if !self.prompt.is_empty() {
            self.prompt.trim_end_matches(':').to_string()
        } else if self.req.users.len() > 1 {
            i18n::t("polkit.password").to_string()
        } else {
            i18n::tf("polkit.passwordFor", &[("user", &who)])
        };
        self.text.draw_fit(cv, &label, PAD, y + 13.0, 12.5, Weight::Regular, muted, inner);
        y += 22.0;
        let fr = (PAD, y, inner, FIELD_H);
        self.field.paint(cv, &mut self.text, fr, TEXT, "");
        self.hits.push((fr, Hit::Field));
        y += FIELD_H + 8.0;
        let (line, color) = if !self.error.is_empty() { (self.error.as_str(), danger) } else { (self.info.as_str(), muted) };
        if !line.is_empty() {
            self.text.draw_fit(cv, line, PAD, y + 13.0, 12.5, if self.error.is_empty() { Weight::Regular } else { Weight::Medium }, color, inner);
        }
        // Buttons at the bottom right; a spinner while the helper checks.
        let by = self.h - PAD - BUTTON_H;
        let ok_label = i18n::t("polkit.authenticate");
        let cancel_label = i18n::t("polkit.cancel");
        let ok = Button::new(ok_label, ButtonKind::Primary).disabled(self.busy() || self.field.is_empty());
        let cancel = Button::new(cancel_label, ButtonKind::Secondary);
        let ow = ok.width(&self.text).max(110.0);
        let cw = cancel.width(&self.text).max(90.0);
        let okr = (self.w - PAD - ow, by, ow, BUTTON_H);
        let cr = (okr.0 - 8.0 - cw, by, cw, BUTTON_H);
        cancel.paint(cv, &mut self.text, cr, self.fx.get(Hit::Cancel));
        ok.paint(cv, &mut self.text, okr, self.fx.get(Hit::Ok));
        if self.busy() {
            feedback::spinner(cv, PAD + 10.0, by + BUTTON_H / 2.0, 9.0, self.spin, accent);
        }
        self.hits.push((cr, Hit::Cancel));
        self.hits.push((okr, Hit::Ok));
        if let Some(m) = &self.menu {
            let fx = &self.fx;
            m.paint(cv, &mut self.text, |i| fx.get(Hit::MenuRow(i)));
            for i in 0..m.items.len() {
                if let Some(r) = m.row_rect(i) {
                    self.hits.push((r, Hit::MenuRow(i)));
                }
            }
        }
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        if let Some(m) = &self.menu {
            return (0..m.items.len()).find(|&i| m.row_rect(i).is_some_and(|r| inside(r, x, y))).map(Hit::MenuRow);
        }
        self.hits.iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }

    fn finish(&mut self, cx: &mut Cx<Self>, ok: bool) {
        RESULT.store(if ok { 0 } else { 1 }, Ordering::Relaxed);
        self.session = None;
        cx.quit();
    }

    fn submit(&mut self, cx: &mut Cx<Self>) {
        if self.busy() || self.field.is_empty() {
            return;
        }
        let answer = self.field.text().to_string();
        self.field.set("");
        self.error.clear();
        self.info.clear();
        match self.session.as_mut() {
            // PAM asked something: this is the answer.
            Some(s) => {
                self.prompt.clear();
                if s.answer(answer).is_err() {
                    self.session = None;
                    self.error = i18n::t("polkit.failed").to_string();
                }
            }
            None => {
                let user = self.req.users[self.user].name.clone();
                match Session::start(&user, &self.req.cookie) {
                    Ok(s) => {
                        self.session = Some(s);
                        self.pending = Some(answer);
                    }
                    Err(e) => {
                        eprintln!("{APP}: polkit's helper: {e}");
                        self.error = i18n::t("polkit.noHelper").to_string();
                    }
                }
            }
        }
        self.field.secret = true;
        cx.mark(self.id);
    }

    fn line(&mut self, cx: &mut Cx<Self>, l: Line) {
        match l {
            Line::Prompt { text, echo } => {
                if let (false, Some(p)) = (echo, self.pending.take()) {
                    if let Some(s) = self.session.as_mut() {
                        if s.answer(p).is_err() {
                            self.session = None;
                            self.error = i18n::t("polkit.failed").to_string();
                        }
                    }
                } else {
                    // A second question (a code, a user name): ask it.
                    self.pending = None;
                    self.prompt = text;
                    self.field.secret = !echo;
                    self.field.set("");
                }
            }
            Line::Error(t) => self.info = t,
            Line::Info(t) => self.info = t,
            Line::Success => return self.finish(cx, true),
            Line::Failure => {
                self.session = None;
                self.pending = None;
                self.prompt.clear();
                self.info.clear();
                self.error = i18n::t("polkit.wrong").to_string();
                self.field.secret = true;
            }
        }
        cx.mark(self.id);
    }
}

impl App for Dialog {
    fn targets(&self, _id: Id, out: &mut lite_ui::nav::Targets) {
        out.hits(&self.hits);
    }

    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        self.paint_all(cv);
    }

    fn configured(&mut self, _cx: &mut Cx<Self>, _id: Id, w: u32, h: u32) {
        self.w = w as f32;
        self.h = h as f32;
        self.layout_height();
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, _id: Id) {
        self.finish(cx, false);
    }

    fn key_repeat(&self) -> bool {
        true
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                let h = self.hit_at(x, y);
                self.fx.hover(h);
            }
            Pointer::Leave => {
                self.fx.hover(None);
            }
            Pointer::Press { button: BTN_LEFT, x, y } => {
                let hit = self.hit_at(x, y);
                if self.menu.is_some() {
                    if let Some(Hit::MenuRow(i)) = hit {
                        if i != self.user {
                            self.user = i;
                            self.session = None;
                            self.pending = None;
                            self.prompt.clear();
                            self.error.clear();
                        }
                    }
                    self.menu = None;
                    self.fx.reset();
                    cx.mark(id);
                    return;
                }
                match hit {
                    Some(Hit::Cancel) => self.finish(cx, false),
                    Some(Hit::Ok) => self.submit(cx),
                    Some(Hit::User) if !self.busy() => {
                        let names: Vec<String> = self.req.users.iter().map(|u| if u.display == u.name { u.name.clone() } else { format!("{} ({})", u.display, u.name) }).collect();
                        let anchor = self.hits.iter().find(|(_, h)| *h == Hit::User).map(|(r, _)| *r).unwrap_or((0.0, 0.0, 0.0, 0.0));
                        self.menu = Some(Menu::open(&self.text, &names, Some(self.user), anchor, (self.w, self.h)));
                        cx.mark(id);
                    }
                    Some(Hit::Field) => {
                        if let Some((r, _)) = self.hits.iter().find(|(_, h)| *h == Hit::Field) {
                            let r = *r;
                            self.field.click(&self.text, r, x, TEXT);
                            cx.mark(id);
                        }
                    }
                    _ if y < 70.0 => cx.begin_move(id),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if self.menu.is_some() {
            if k.code == keys::code::ESC {
                self.menu = None;
                cx.mark(self.id);
            }
            return;
        }
        match k.code {
            keys::code::ESC => self.finish(cx, false),
            _ if self.busy() => {}
            _ => match self.field.key(k) {
                FieldEvent::Submit => self.submit(cx),
                FieldEvent::Changed | FieldEvent::Moved => {
                    if !self.error.is_empty() {
                        self.error.clear();
                    }
                    cx.mark(self.id);
                }
                FieldEvent::Ignored => {}
            },
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        for h in self.fx.running() {
            if let Some((r, _)) = self.hits.iter().find(|(_, x)| *x == h) {
                cx.mark_area(self.id, lite_ui::geom::inflate(*r, 2.0));
            }
        }
        self.fx_running = !self.fx.running().is_empty();
        if self.busy() {
            self.spin = (self.spin + 0.12) % std::f32::consts::TAU;
            cx.mark_area(self.id, (PAD - 2.0, self.h - PAD - BUTTON_H - 2.0, 24.0, BUTTON_H + 4.0));
        }
    }

    fn animating(&self, _id: Id) -> bool {
        self.fx_running || self.busy()
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        self.session.as_ref().map(|s| vec![s.wake.as_fd()]).unwrap_or_default()
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, _index: usize) {
        let mut got = Vec::new();
        if let Some(s) = &self.session {
            s.drain_wake();
            while let Ok(l) = s.lines.try_recv() {
                got.push(l);
            }
        }
        for l in got {
            if self.session.is_none() {
                break;
            }
            self.line(cx, l);
        }
    }
}

/// Runs the dialog for the request on stdin; the process's exit status.
pub fn run() -> i32 {
    let mut line = String::new();
    if std::io::stdin().read_line(&mut line).is_err() {
        return 2;
    }
    let Ok(req) = serde_json::from_str::<Request>(line.trim()) else { return 2 };
    if req.users.is_empty() {
        return 2;
    }
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    app::run(APP, |cx: &mut Cx<Dialog>| {
        let mut d = Dialog {
            id: 0,
            w: W,
            h: 300.0,
            text: Text::new(),
            req,
            user: 0,
            field: TextField::new(""),
            prompt: String::new(),
            error: String::new(),
            info: String::new(),
            session: None,
            pending: None,
            menu: None,
            hits: Vec::new(),
            fx: Fades::default(),
            fx_running: false,
            msg_lines: Vec::new(),
            spin: 0.0,
        };
        d.field.secret = true;
        d.field.focused = true;
        let h = d.layout_height().ceil() as u32;
        d.h = h as f32;
        d.id = cx.open_window(WindowSpec { app_id: APP, title: i18n::t("polkit.title").to_string(), size: (W as u32, h), min_size: (320, h.min(360)) });
        d
    });
    RESULT.load(Ordering::Relaxed)
}
