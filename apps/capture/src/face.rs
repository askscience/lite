//! Capture's other face, in the experimental session (docs/thread.md): the same window,
//! state and actions as widgets over a thread ([`lite_ui::loom`]). What is recorded is
//! the large widget; the source, the webcam, the sounds, the live destinations and the
//! recordings are the tools around it. Every choice is a point one can go back to.

use lite_capture_core::session::{SourceKind, State};
use lite_ui::app::{Cx, Pointer};
use lite_ui::canvas::{fill_circle, shade_down};
use lite_ui::i18n::{self, t, tn};
use lite_ui::imageview::{self, Quality};
use lite_ui::loom::{hex, Grow, Knot, Look, Loom, Mark, Out, Pen, Tile, AMBER, BLUE, CORAL, GREEN, PINK, VIOLET};
use lite_ui::text::baseline;
use lite_ui::tiny_skia::Color;
use lite_ui::{icon, video, Canvas, Key, Text, Weight, R};

use crate::editor::{Editor, Side};
use crate::prefs::{Prefs, QUALITIES, SIZES};
use crate::{clock, meters, title_of, Capturer, Hit, MenuFor, View};

/// The session that has this face says so.
const ASKED: &str = "LITE_LOOM";
/// Points kept of the choices.
const MOST: usize = 40;
/// Bars of a sound that are remembered.
const HEARD: usize = 160;

const TILES: [Tile; 7] = [
    Tile::main("view", [0.0, 0.0, 4.0, 3.0], BLUE),
    Tile::tool("rec", [4.0, 0.0, 1.0, 1.0], CORAL).filled(),
    Tile::tool("what", [4.0, 1.0, 1.0, 1.0], AMBER).grows(Grow::Places(&[("what", [3.0, 0.0, 2.0, 3.0]), ("view", [0.0, 0.0, 3.0, 3.0]), ("rec", [0.0, 3.0, 5.0, 1.0])])),
    Tile::tool("cam", [4.0, 2.0, 1.0, 1.0], VIOLET).filled().grows(Grow::Places(&[("cam", [3.0, 0.0, 2.0, 4.0]), ("view", [0.0, 0.0, 3.0, 3.0]), ("rec", [0.0, 3.0, 3.0, 1.0])])),
    Tile::tool("live", [4.0, 3.0, 1.0, 1.0], PINK).grows(Grow::Places(&[("live", [3.0, 0.0, 2.0, 4.0]), ("view", [0.0, 0.0, 3.0, 3.0]), ("rec", [0.0, 3.0, 3.0, 1.0])])),
    Tile::tool("sound", [0.0, 3.0, 2.4, 1.0], GREEN).grows(Grow::Places(&[("sound", [2.5, 0.0, 2.5, 4.0]), ("view", [0.0, 0.0, 2.5, 3.0]), ("rec", [0.0, 3.0, 2.5, 1.0])])),
    Tile::tool("shelf", [2.4, 3.0, 1.6, 1.0], BLUE).grows(Grow::Beside(&["view", "rec"])),
];

pub struct Face {
    pub loom: Loom<Hit>,
    /// What the widget of the words shows when it has grown.
    pub page: Side,
    /// Where the timeline and the panel of the editor stand.
    pub live: [R; 2],
    /// The caption that was painted.
    caption: String,
    /// The film that is open: the last point.
    film: Option<Knot>,
    text: Text,
    /// The choices as they were at each point.
    kept: Vec<(Knot, Prefs)>,
    at: usize,
    heard: [Vec<f32>; 2],
    last: std::time::Instant,
}

impl Face {
    pub fn wanted() -> Option<Face> {
        std::env::var_os(ASKED).filter(|v| v == "1")?;
        let look = Look::load();
        look.dress(BLUE);
        Some(Face { loom: Loom::new(look), page: Side::Text, live: Default::default(), caption: String::new(), film: None, text: Text::new(), kept: Vec::new(), at: 0, heard: Default::default(), last: std::time::Instant::now() })
    }

    /// The peaks of the two inputs, for the bars and the thread.
    fn hear(&mut self, peaks: [f32; 2]) {
        for (v, p) in self.heard.iter_mut().zip(peaks) {
            v.push(p);
            let late = v.len().saturating_sub(HEARD);
            v.drain(..late);
        }
        self.sway(peaks[0].max(peaks[1]));
    }

    /// The thread moves with a sound this loud.
    fn sway(&mut self, peak: f32) {
        let p = (peak.clamp(0.0, 1.0).sqrt() * 110.0) as i8;
        // As many points as the thread shows in the time between two peaks.
        let wave: Vec<i8> = (0..18).map(|i| if i % 2 == 0 { p } else { -p }).collect();
        self.loom.sound.hear(&wave, true);
    }

    fn points(&mut self) {
        self.loom.knots(self.kept.iter().map(|k| k.0.clone()).chain(self.film.clone()).collect(), self.at);
    }
}

/// What a point is called after `h` was touched.
fn named(h: Hit) -> Option<(&'static str, u32)> {
    Some(match h {
        Hit::Screen => (t("plugin.capture.source.screen"), AMBER),
        Hit::Window => (t("plugin.capture.source.window"), AMBER),
        Hit::Region => (t("plugin.capture.source.region"), AMBER),
        Hit::Cursor => (t("plugin.capture.source.cursor"), AMBER),
        Hit::Fps(_) | Hit::Quality(_) => (t("plugin.capture.quality.label"), AMBER),
        Hit::Mic | Hit::Input(MenuFor::Mic, _) => (t("plugin.capture.audio.mic"), GREEN),
        Hit::Desktop | Hit::Input(MenuFor::Desktop, _) => (t("plugin.capture.audio.desktop"), GREEN),
        Hit::Webcam | Hit::Shape(_) | Hit::Round | Hit::Size | Hit::Mirror | Hit::Border | Hit::Input(MenuFor::Camera, _) => (t("plugin.capture.camera.label"), VIOLET),
        Hit::AlsoRecord => (t("plugin.capture.live.label"), PINK),
        _ => return None,
    })
}

impl Capturer {
    pub(crate) fn lay_out_face(&mut self) {
        if self.cutting() {
            return self.lay_out_cut();
        }
        let (w, h) = (self.w, self.h);
        let film = self.editor.as_ref().map(|e| Knot { name: e.p.title.clone(), hue: VIOLET });
        let Some(f) = &mut self.face else { return };
        f.live = Default::default();
        f.loom.set(&TILES);
        f.loom.resize(w, h);
        if f.kept.is_empty() {
            f.kept.push((Knot { name: t("plugin.capture.title").into(), hue: BLUE }, self.prefs.clone()));
        }
        f.film = film;
        f.points();
        // The picture is asked for at the size it is shown.
        if let Some(r) = f.loom.area("view") {
            self.stage = r;
        }
    }

    /// The board is up.
    pub(crate) fn faced(&self) -> bool {
        self.face.is_some()
    }

    fn over_face(&self) -> bool {
        !self.faced() || self.menu.is_some() || self.dialog.is_some() || self.form.is_some() || self.chooser.is_some()
    }

    /// The pointer on the board; false: it is for what stands over it.
    pub(crate) fn face_pointer(&mut self, cx: &mut Cx<Self>, ev: &Pointer) -> bool {
        if self.over_face() {
            return false;
        }
        let at = match *ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } | Pointer::Press { x, y, .. } | Pointer::Release { x, y, .. } => (x, y),
            Pointer::Scroll { .. } => self.at,
            Pointer::Leave => (-1.0, -1.0),
        };
        self.at = at;
        let live = self.on_live(at.0, at.1);
        let Some(f) = &mut self.face else { return false };
        if live && !f.loom.holding() {
            return false;
        }
        let was = f.loom.grown();
        let out = f.loom.pointer(ev);
        if was != f.loom.grown() {
            self.read_inputs();
            self.lay_out_face();
        }
        if let Some(o) = out {
            self.face_out(cx, o);
        }
        self.face_marks(cx);
        true
    }

    fn face_marks(&mut self, cx: &mut Cx<Self>) {
        let (Some(id), Some(f)) = (self.win, &mut self.face) else { return };
        for r in f.loom.dirty() {
            cx.mark_area(id, r);
        }
    }

    /// A key on the board; false: the board has nothing to do with it.
    pub(crate) fn face_key(&mut self, cx: &mut Cx<Self>, k: &Key) -> bool {
        if self.over_face() {
            return false;
        }
        if self.cutting() && !self.face.as_ref().is_some_and(|f| f.loom.writing()) {
            use lite_ui::keys::code;
            let e = self.editor.as_ref();
            if e.is_some_and(|e| e.writing() || e.dragging()) {
                return false;
            }
            let grown = self.face.as_ref().is_some_and(|f| f.loom.grown().is_some());
            if k.code == code::ESC && !grown {
                self.show(cx, View::Record);
                self.relayout(cx);
                return true;
            }
            // The arrows go along the thread, with Shift or Ctrl along the film.
            let board = match k.code {
                code::ESC => true,
                code::LEFT | code::RIGHT => !k.shift && !k.ctrl,
                code::BACKSPACE | code::ENTER => false,
                _ => !k.ctrl && !k.alt && k.text().is_some_and(|c| !c.is_whitespace()),
            };
            if !board {
                return false;
            }
        }
        let Some(Ok(out)) = self.face.as_mut().map(|f| f.loom.key(k)) else { return false };
        self.lay_out_face();
        if let Some(o) = out {
            self.face_out(cx, o);
        }
        self.face_marks(cx);
        true
    }

    fn face_out(&mut self, cx: &mut Cx<Self>, out: Out<Hit>) {
        if self.cutting() && self.cut_out(cx, &out) {
            return;
        }
        match out {
            Out::Press(h @ (Hit::Size | Hit::Round), at) | Out::Drag(h @ (Hit::Size | Hit::Round), at, false) => self.slide_to(cx, h, at.0),
            Out::Drag(h @ (Hit::Size | Hit::Round), _, true) => {
                self.prefs.save();
                self.face_mark(h);
            }
            Out::Press(h, _) => {
                if matches!(h, Hit::Record | Hit::GoLive) && (!self.can_record() || self.busy()) {
                    return;
                }
                self.press(cx, h, 0.0, 0.0);
                self.face_mark(h);
            }
            Out::Drag(..) => {}
            Out::Go(i) => self.face_go(cx, i),
            Out::Say(s) => crate::edit::ask_chat(&s),
        }
    }

    /// A new point when `h` changed a choice; the same thing changed again stays on its own.
    fn face_mark(&mut self, h: Hit) {
        let Some((name, hue)) = named(h) else { return };
        let now = self.prefs.clone();
        let Some(f) = &mut self.face else { return };
        if f.kept.get(f.at).is_some_and(|k| k.1 == now) {
            return;
        }
        f.kept.truncate(f.at + 1);
        if f.at > 0 && f.kept[f.at].0.name == name {
            f.kept[f.at].1 = now;
        } else {
            f.kept.push((Knot { name: name.into(), hue }, now));
            if f.kept.len() > MOST {
                f.kept.remove(0);
            }
        }
        f.at = f.kept.len() - 1;
        f.points();
    }

    /// The choices as they were at point `i`. A recording that runs keeps its own.
    fn face_go(&mut self, cx: &mut Cx<Self>, i: usize) {
        if self.busy() {
            return;
        }
        let Some(f) = &mut self.face else { return };
        if i >= f.kept.len() {
            if f.film.is_some() {
                self.show(cx, View::Edit);
                self.relayout(cx);
            }
            return;
        }
        let Some((_, p)) = f.kept.get(i).cloned() else { return };
        f.at = i;
        f.points();
        if p.source != self.prefs.source {
            self.pic = None;
        }
        self.set_look(cx, |now| *now = p);
        self.show_bubble(cx);
    }

    /// The meters moved.
    pub(crate) fn face_hears(&mut self, cx: &mut Cx<Self>) {
        let l = [meters::MIC, meters::DESKTOP].map(|i| self.meters.levels[i].peak());
        let (id, Some(f)) = (self.win, &mut self.face) else { return };
        f.hear(l);
        if let (Some(id), Some(r)) = (id, f.loom.area("sound")) {
            cx.mark_area(id, r);
        }
    }

    /// The board moves on.
    pub(crate) fn face_tick(&mut self, cx: &mut Cx<Self>) {
        let loud = self.editor.as_ref().filter(|e| self.view == View::Edit && e.player.playing()).map(Editor::loud_now);
        let listens = self.meters.on() || loud.is_some();
        if let (Some(p), Some(f)) = (loud, &mut self.face) {
            f.sway(p);
        }
        let caption = self.editor.as_ref().filter(|_| self.cutting()).and_then(|e| e.caption_now()).unwrap_or_default().to_string();
        let (id, Some(f)) = (self.win, &mut self.face) else { return };
        let dt = f.last.elapsed().as_secs_f32();
        f.last = std::time::Instant::now();
        if !listens {
            f.loom.sound.end();
        }
        if f.caption != caption {
            f.caption = caption;
            if let (Some(id), Some(r)) = (id, f.loom.area("title")) {
                cx.mark_area(id, r);
            }
        }
        let grows = f.loom.growing();
        if f.loom.tick(dt) {
            if let Some(id) = id {
                if grows { cx.mark(id) } else { cx.mark_area(id, f.loom.thread_area()) }
            }
        }
    }

    pub(crate) fn paint_face(&mut self, cv: &mut Canvas) {
        let Some(mut f) = self.face.take() else { return };
        let title = if let Some(e) = self.editor.as_ref().filter(|_| self.view == View::Edit) {
            e.title()
        } else if self.session.is_some() { t("plugin.capture.hud.recTitle").to_string() } else { t("plugin.capture.title").to_string() };
        let say = self.session.is_none().then(|| self.note()).flatten().unwrap_or_default();
        let cutting = self.view == View::Edit && self.editor.is_some();
        let say = if cutting { self.editor.as_ref().and_then(|e| e.p.proposals.first()).map(|p| p.summary.clone()).unwrap_or_default() } else { say };
        let (heard, text, page, live) = (&f.heard, &mut f.text, f.page, f.live);
        f.loom.paint(cv, text, &title, &say, |id, p| if cutting { self.draw_cut(id, p, page, &live) } else { self.draw_widget(id, p, heard) });
        self.face = Some(f);
    }

    fn draw_widget(&self, id: &str, p: &mut Pen<Hit>, heard: &[Vec<f32>; 2]) {
        match id {
            "view" => self.draw_view(p),
            "rec" => self.draw_rec(p),
            "what" => self.draw_what(p),
            "cam" => self.draw_cam(p),
            "live" => self.draw_live(p),
            "sound" => self.draw_sound(p, heard),
            _ => self.draw_shelf(p),
        }
    }

    fn draw_view(&self, p: &mut Pen<Hit>) {
        match &self.pic {
            Some(pic) => {
                let r = video::fit((0.0, 0.0, p.w, p.h), pic.width(), pic.height());
                imageview::paint_scaled(p.cv, pic.as_ref(), r, r, Quality::Fast);
            }
            None => {
                let name = match self.prefs.source {
                    SourceKind::Screen => "ui/monitor",
                    SourceKind::Window => "ui/window",
                    SourceKind::Region => "ui/marquee-rect",
                };
                icon::draw(p.cv, name, p.w / 2.0, p.h / 2.0, 44.0, p.skin.muted);
            }
        }
        shade_down(p.cv, (0.0, p.h - 90.0, p.w, 90.0), 0.0, 0.0, Color::BLACK, 0.75, 1.0);
        let (title, sub) = self.stats();
        let base = baseline(p.h - 40.0, 24.0, 17.0);
        let room = (p.w - 40.0) / 2.0;
        p.text.draw_fit(p.cv, &title, 20.0, base, 17.0, Weight::Medium, Color::WHITE, room);
        let sub = p.text.fit(&sub, 15.0, Weight::Regular, room - 10.0);
        p.text.draw_right(p.cv, &sub, p.w - 20.0, base, 15.0, Weight::Regular, hex(0xe2dfd9));
    }

    fn draw_rec(&self, p: &mut Pen<Hit>) {
        let on = self.session.is_some();
        let paused = self.status.state == State::Paused;
        let live = self.on_air();
        let title = match (on, paused, live) {
            (false, ..) => t("plugin.capture.action.record"),
            (_, true, _) => t("plugin.capture.widget.paused"),
            (_, _, true) => t("plugin.capture.hud.live"),
            _ => t("plugin.capture.hud.recTitle"),
        };
        p.title(title, "");
        let secs = if on { self.status.elapsed_us as f64 / 1e6 } else { 0.0 };
        p.number(&clock(secs));
        if !on {
            let off = !self.can_record() || self.busy();
            if off {
                p.skin.accent = p.skin.line;
            }
            return p.round(Mark::Record, t("plugin.capture.action.record"), Hit::Record);
        }
        p.round(Mark::Stop, t("plugin.capture.action.stop"), Hit::Stop);
        let (r, cy) = (17.0, p.h - p.pad - 23.0);
        let mut x = p.w - p.pad - 46.0 - 8.0 - r;
        if !live {
            let (mark, name) = if paused { (Mark::Play, "plugin.capture.action.resume") } else { (Mark::Pause, "plugin.capture.action.pause") };
            p.round_at((x, cy), r, mark, t(name), Hit::Pause);
            x -= 2.0 * r + 8.0;
        }
        p.round_at((x, cy), r, Mark::Icon("ui/pin"), t("plugin.capture.action.marker"), Hit::Marker);
    }

    fn draw_what(&self, p: &mut Pen<Hit>) {
        let kind = self.prefs.source;
        p.title(t("plugin.capture.source.label"), "");
        for (k, name, h) in [(SourceKind::Screen, "screen", Hit::Screen), (SourceKind::Window, "window", Hit::Window), (SourceKind::Region, "region", Hit::Region)] {
            p.choice(tn("plugin.capture.source", name), "", kind == k, h);
        }
        if !p.big {
            return;
        }
        p.choice(t("plugin.capture.source.cursor"), "", self.prefs.cursor, Hit::Cursor);
        p.y += 10.0;
        p.title(t("plugin.capture.quality.label"), "");
        let names: Vec<(&str, bool, Hit)> = QUALITIES.iter().enumerate().map(|(i, (n, _))| (tn("plugin.capture.quality", n), self.prefs.quality == *n, Hit::Quality(i as u8))).collect();
        p.chips(&names, false);
        let rates: &[u32] = if self.slow || self.prefs.fps == 15 { &[15, 30, 60] } else { &[30, 60] };
        let labels: Vec<String> = rates.iter().map(|n| format!("{n} fps")).collect();
        let v: Vec<(&str, bool, Hit)> = rates.iter().zip(&labels).map(|(n, l)| (l.as_str(), self.fps() == *n, Hit::Fps(*n))).collect();
        p.chips(&v, false);
        if kind != SourceKind::Screen {
            p.button(t("plugin.capture.source.repick"), false, Hit::Choose);
        }
    }

    fn draw_cam(&self, p: &mut Pen<Hit>) {
        let q = &self.prefs;
        if !p.big {
            // On or off is the whole widget's word; its shape below it.
            p.choice(t("plugin.capture.camera.enable"), "", q.camera, Hit::Webcam);
            if q.camera {
                let names = ["square", "rounded", "circle"].map(|n| tn("plugin.capture.camera", n));
                p.chips(&[(names[q.shape()], true, Hit::Shape(((q.shape() + 1) % 3) as u8))], true);
            }
            return;
        }
        p.title(t("plugin.capture.camera.label"), "");
        p.choice(t("plugin.capture.camera.enable"), "", q.camera, Hit::Webcam);
        if !q.camera {
            return;
        }
        let v: Vec<(&str, bool, Hit)> = ["square", "rounded", "circle"].iter().enumerate().map(|(i, n)| (tn("plugin.capture.camera", n), q.shape() == i, Hit::Shape(i as u8))).collect();
        p.y += 4.0;
        p.chips(&v, false);
        p.y += 4.0;
        p.slider(t("plugin.capture.camera.roundness"), &format!("{}%", (q.roundness * 100.0).round()), q.roundness, Hit::Round);
        p.slider(t("plugin.capture.camera.size"), &format!("{}", q.size.round()), (q.size - SIZES.0) / (SIZES.1 - SIZES.0), Hit::Size);
        p.choice(t("plugin.capture.camera.mirror"), "", q.mirror, Hit::Mirror);
        p.choice(t("plugin.capture.camera.border"), "", q.border, Hit::Border);
        self.draw_inputs(p, MenuFor::Camera, 0.0);
    }

    /// The devices to choose from, when there is a choice.
    fn draw_inputs(&self, p: &mut Pen<Hit>, of: MenuFor, low: f32) {
        let (list, at) = self.device_list(of);
        if list.len() < 2 {
            return;
        }
        let room = ((p.h - p.pad - low - p.y) / 32.0).max(0.0) as usize;
        for (i, (name, _)) in list.iter().enumerate().take(room.min(u8::MAX as usize)) {
            p.choice(name, "", i == at, Hit::Input(of, i as u8));
        }
    }

    fn draw_live(&self, p: &mut Pen<Hit>) {
        p.title(t("plugin.capture.live.label"), "");
        if self.on_air() {
            for l in self.status.live.iter().take(3) {
                p.words(&l.name, 16.0, p.pad);
            }
            return;
        }
        let list = &self.dests.list;
        let foot = if p.big { 92.0 } else { 0.0 };
        let room = ((p.h - p.pad - foot - p.y) / 32.0).max(1.0) as usize;
        for (i, d) in list.iter().enumerate().take(room) {
            let hint = if !p.big { "" } else if d.has_key() { d.hint.as_str() } else { t("plugin.capture.live.noKey") };
            p.choice(&d.name, hint, d.on, Hit::Dest(i as u8));
            if p.big {
                p.y -= 3.0;
                p.chips(&[(t("plugin.capture.live.edit"), false, Hit::DestEdit(i as u8)), (t("plugin.capture.live.remove"), false, Hit::DestRemove(i as u8))], false);
                p.y += 6.0;
            }
        }
        if !p.big {
            if list.is_empty() {
                p.button(t("plugin.capture.live.add"), false, Hit::DestAdd);
            }
            return;
        }
        if list.is_empty() {
            p.words(t("plugin.capture.live.empty"), 16.0, 110.0);
        }
        p.y = p.y.max(p.h - p.pad - 34.0 - 40.0);
        p.choice(t("plugin.capture.live.alsoRecord"), "", self.prefs.also_record, Hit::AlsoRecord);
        p.button(t("plugin.capture.live.add"), false, Hit::DestAdd);
        if list.iter().any(|d| d.on) {
            p.button(t("plugin.capture.action.live"), true, Hit::GoLive);
        }
    }

    fn draw_sound(&self, p: &mut Pen<Hit>, heard: &[Vec<f32>; 2]) {
        let q = &self.prefs;
        let rows = [
            (t("plugin.capture.audio.mic"), q.mic, Hit::Mic, MenuFor::Mic, &heard[0], p.skin.accent),
            (t("plugin.capture.audio.desktop"), q.desktop && self.sound_server, Hit::Desktop, MenuFor::Desktop, &heard[1], p.look.tone(hex(BLUE))),
        ];
        if p.big {
            p.title(t("plugin.capture.audio.label"), "");
            let half = (p.h - p.y - p.pad) / 2.0;
            for (i, (name, on, h, of, v, c)) in rows.into_iter().enumerate() {
                let end = p.y + half * 0.98;
                p.choice(name, "", on, h);
                if on {
                    p.bars((p.pad, p.y + 4.0, p.inner(), 44.0), v, c);
                    p.y += 56.0;
                    self.draw_inputs(p, of, if i == 0 { half } else { 0.0 });
                }
                p.y = end;
            }
            return;
        }
        // Side by side, each half to touch.
        let (pad, w) = (p.pad, p.w);
        for (i, (name, on, h, _, v, c)) in rows.into_iter().enumerate() {
            let wide = (w - 3.0 * pad) / 2.0;
            let x = pad + i as f32 * (wide + pad);
            let ink = if on { p.skin.ink } else { p.skin.muted };
            let base = baseline(pad * 0.75, 23.0, 17.0);
            if on { fill_circle(p.cv, x + 6.0, base - 6.0, 5.0, c) } else { lite_ui::loom::ring(p.cv, (x + 6.0, base - 6.0), 4.5, 0.0, 1.0, 1.6, c) }
            p.text.draw_fit(p.cv, name, x + 19.0, base, 17.0, Weight::Medium, ink, wide - 19.0);
            if on {
                p.bars((x, pad + 30.0, wide, (p.h - 2.0 * pad - 34.0).min(58.0)), v, c);
            }
            // The middle of the widget is left to make it grow.
            p.hit((x - 6.0, 0.0, wide * 0.9, 44.0), name, on, h);
        }
    }

    fn draw_shelf(&self, p: &mut Pen<Hit>) {
        let many = self.recs.len() + self.films.len();
        p.title(t("plugin.capture.view.library"), &if many > 0 { many.to_string() } else { String::new() });
        if many == 0 {
            return p.words(t("plugin.capture.library.empty"), 16.0, p.pad);
        }
        let row = |p: &mut Pen<Hit>, name: &str, sub: &str, h: Hit| {
            let (x, y, w) = (p.pad, p.y, p.inner());
            let base = baseline(y, 32.0, 16.0);
            let end = p.text.draw_right(p.cv, sub, x + w, base, 15.0, Weight::Regular, p.skin.muted);
            let _ = end;
            let room = p.text.width(sub, 15.0, Weight::Regular);
            p.text.draw_fit(p.cv, name, x, base, 16.0, Weight::Regular, p.skin.ink, w - room - 12.0);
            p.hit((x - 6.0, y, w + 12.0, 32.0), name, false, h);
            p.y += 32.0;
        };
        let room = |p: &Pen<Hit>, low: f32| ((p.h - p.pad - low - p.y) / 32.0).max(0.0) as usize;
        if !p.big {
            for (i, r) in self.recs.iter().enumerate().take(room(p, 0.0)) {
                row(p, &title_of(r), &when_short(r.modified), Hit::Row(i as u16));
            }
            return;
        }
        let low = if self.films.is_empty() { 44.0 } else { (p.h * 0.45).min(self.films.len() as f32 * 32.0 + 80.0) };
        for (i, r) in self.recs.iter().enumerate().take(room(p, low)) {
            row(p, &title_of(r), &crate::when(r.modified), Hit::Row(i as u16));
        }
        if !self.films.is_empty() {
            p.y += 10.0;
            p.title(t("plugin.capture.library.projects"), "");
            for (i, f) in self.films.iter().enumerate().take(room(p, 44.0)) {
                row(p, &f.title, &i18n::tf("plugin.capture.library.clips", &[]), Hit::Film(i as u16));
            }
        }
        p.button(t("plugin.capture.library.newProject"), false, Hit::NewProject);
    }
}

/// The day of a recording, without the year.
fn when_short(ms: u64) -> String {
    crate::when(ms).chars().skip(5).collect()
}
