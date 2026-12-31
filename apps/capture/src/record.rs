//! The Record view (a live picture of the source beside its choices), the
//! webcam bubble's part in it, and the pill of a running recording.

use std::time::{Duration, Instant};

use lite_capture_core::session::{SourceKind, State};
use lite_capture_core::{camera, devices, jpeg, nv12::Nv12, picture};
use lite_ui::app::{Cx, Pointer, BTN_LEFT};
use lite_ui::button::IconButton;
use lite_ui::button::{KEY, ROUND};
use lite_ui::canvas::{fill_circle, fill_rrect, round_corners};
use lite_ui::color::fade;
use lite_ui::column::Ink;
use lite_ui::imageview::{self, Quality};
use lite_ui::parts;
use lite_ui::menu::{ContextMenu, Entry, Item};
use lite_ui::tiny_skia::{Color, IntSize, Pixmap};
use lite_ui::{fader, i18n, icon, inside, theme, top, video, Canvas, Weight, R};

use crate::bubble::Bubble;
use crate::look::Look;
use crate::prefs::{Prefs, QUALITIES, SIZES};
use crate::{clock, live, frame_path, icons, meters, screen_scale, sway_windows, to_layout, Capturer, Hit, Inputs, MenuFor, PickFor, Target, View, APP, HUD_H, HUD_W, MENU_DEVICE};

/// From this width on the choices stand beside the picture, else under it.
const WIDE: f32 = 700.0;
const SIDE_W: f32 = 300.0;
/// The row under the picture: the buttons, and what is recorded beside them.
const ROW_H: f32 = 86.0;
const CORNER: f32 = 15.0;
/// A window whose last picture was not shown for this long is hidden.
const HIDDEN: Duration = Duration::from_secs(2);
/// How often the meters move, and how often a silent one makes sure the window
/// still shows.
const METERS_EVERY: Duration = Duration::from_millis(66);
const BEAT: Duration = Duration::from_secs(5);
/// The widget's picture: its width.
const WIDGET_W: usize = 320;

impl Capturer {
    // ---------- layout ----------

    pub(crate) fn lay_out_record(&mut self) {
        self.keys.clear();
        if self.view != View::Record {
            return;
        }
        let (w, h) = (self.w, self.h);
        let wide = w >= WIDE;
        let pad = if wide { 24.0 } else { parts::page_pad(w) };
        let page = if wide { w - SIDE_W } else { w };
        let mut y = top::H + 2.0;
        if let Some(n) = self.note() {
            self.text.wrap(&n, 12.5, Weight::Regular, page - 2.0 * pad - 48.0, &mut self.note);
            let nh = self.note.len() as f32 * theme::line(17.0) + 14.0;
            self.note_r = (pad, y, page - 2.0 * pad, nh);
            y += nh + 12.0;
        }
        let foot = if wide { h - ROW_H } else { y + ((h - y) * 0.36).clamp(100.0, 280.0).min((h - y - ROW_H).max(0.0)).round() };
        self.stage = (pad, y, page - 2.0 * pad, (foot - y).max(0.0));
        let side = if wide { (w - SIDE_W, top::H, SIDE_W, h - top::H) } else { (0.0, foot + ROW_H, w, (h - foot - ROW_H).max(0.0)) };
        // The buttons: recording, or what rules the one that runs.
        let cy = foot + ROW_H / 2.0;
        let mut x = pad;
        let on = self.session.is_some();
        let mut v = vec![if on { Hit::Stop } else { Hit::Record }];
        if on {
            v.extend(self.running().into_iter().map(|a| a.id));
        } else {
            v.extend([Hit::GoLive, Hit::Folder]);
        }
        for (i, k) in v.into_iter().enumerate() {
            let s = if i == 0 { KEY } else { ROUND };
            self.keys.push(((x, cy - s / 2.0, s, s), k));
            x += s + 8.0;
        }
        self.stats_r = (x + 8.0, cy - 24.0, (page - pad - x - 8.0).max(0.0), 48.0);
        self.lay_out_side(side);
    }

    fn lay_out_side(&mut self, r: R) {
        let running = self.session.is_some();
        let p = &self.prefs;
        let t = &self.text;
        let c = &mut self.side;
        let tr = i18n::t;
        c.begin(r);
        if !running {
            c.heading(tr("plugin.capture.source.label"));
            let kinds = [
                (tr("plugin.capture.source.screen"), Some(icons::monitor as lite_ui::icons::IconFn), Hit::Screen),
                (tr("plugin.capture.source.window"), Some(icons::window as _), Hit::Window),
                (tr("plugin.capture.source.region"), Some(icons::marquee as _), Hit::Region),
            ];
            let at = match p.source {
                SourceKind::Screen => 0,
                SourceKind::Window => 1,
                SourceKind::Region => 2,
            };
            c.segment(t, &kinds, at);
            if at > 0 {
                c.wide_button(lite_ui::button::Button::new(tr("plugin.capture.source.repick"), lite_ui::button::ButtonKind::Secondary).icon(icons::crop), Hit::Choose);
            }
            c.toggle(t, tr("plugin.capture.source.cursor"), "", p.cursor, Hit::Cursor);
        }
        c.heading(tr("plugin.capture.camera.label"));
        c.toggle(t, tr("plugin.capture.camera.enable"), "", p.camera, Hit::Webcam);
        if p.camera {
            let cams = &self.inputs.cameras;
            let name = cams.iter().find(|d| d.path.to_string_lossy() == p.camera_device).or(cams.first()).map_or("", |d| d.name.as_str());
            let open = matches!(self.menu, Some((_, MenuFor::Camera)));
            c.select(name, open, cams.len() < 2, Hit::CameraDevice);
            let shapes = [
                (tr("plugin.capture.camera.square"), Some(icons::square as lite_ui::icons::IconFn), Hit::Shape(0)),
                (tr("plugin.capture.camera.rounded"), Some(icons::marquee as _), Hit::Shape(1)),
                (tr("plugin.capture.camera.circle"), Some(icons::circle as _), Hit::Shape(2)),
            ];
            c.segment(t, &shapes, p.shape());
            c.slider(tr("plugin.capture.camera.roundness"), &format!("{}%", (p.roundness * 100.0).round()), p.roundness, Hit::Round);
            c.slider(tr("plugin.capture.camera.size"), &format!("{}", p.size.round()), (p.size - SIZES.0) / (SIZES.1 - SIZES.0), Hit::Size);
            c.toggle(t, tr("plugin.capture.camera.mirror"), "", p.mirror, Hit::Mirror);
            c.toggle(t, tr("plugin.capture.camera.border"), "", p.border, Hit::Border);
        }
        if !running {
            c.heading(tr("plugin.capture.audio.label"));
            let sounds = &self.inputs.sounds;
            let rows = [
                ("plugin.capture.audio.mic", p.mic, true, &p.mic_device, false, MenuFor::Mic, [Hit::Mic, Hit::MicDevice, Hit::MicMeter]),
                ("plugin.capture.audio.desktop", p.desktop && self.sound_server, self.sound_server, &p.desktop_device, true, MenuFor::Desktop, [Hit::Desktop, Hit::DesktopDevice, Hit::DesktopMeter]),
            ];
            for (label, on, there, device, monitor, of, [toggle, select, meter]) in rows {
                c.toggle(t, tr(label), "", on, toggle);
                let name = sounds.iter().find(|s| s.name == *device && s.monitor == monitor).map_or(tr("plugin.capture.audio.default"), |s| s.description.as_str());
                let open = matches!(self.menu, Some((_, m)) if m == of);
                c.select(name, open, !there || !on || sounds.is_empty(), select);
                c.field(8.0, 0.0, meter);
            }
            c.heading(tr("plugin.capture.quality.label"));
            let slow = self.slow || p.fps == 15;
            let rates: &[u32] = if slow { &[15, 30, 60] } else { &[30, 60] };
            let labels: Vec<String> = rates.iter().map(|n| format!("{n} fps")).collect();
            let fps = match p.fps {
                0 if self.slow => 15,
                0 => 30,
                n => n,
            };
            let choices: Vec<_> = rates.iter().zip(&labels).map(|(n, l)| (l.as_str(), None, Hit::Fps(*n))).collect();
            c.segment(t, &choices, rates.iter().position(|n| *n == fps).unwrap_or(0));
            let names: Vec<&str> = QUALITIES.iter().map(|(n, _)| i18n::tn("plugin.capture.quality", n)).collect();
            let choices: Vec<_> = names.iter().enumerate().map(|(i, n)| (*n, None, Hit::Quality(i as u8))).collect();
            c.segment(t, &choices, QUALITIES.iter().position(|(n, _)| *n == p.quality).unwrap_or(1));
            if let Some(b) = &self.backend {
                c.para(t, &b.friendly(), Ink::Muted);
            }
            live::lay_out(c, t, &self.dests.list, p.also_record);
        } else if !self.status.live.is_empty() {
            live::lay_out_links(c, &self.status.live);
        }
        c.end();
    }

    // ---------- choices ----------

    pub(crate) fn show(&mut self, cx: &mut Cx<Self>, v: View) {
        if self.view != v {
            self.view = v;
            if v != View::Edit {
                if let Some(e) = &mut self.editor {
                    e.blur();
                    e.rest();
                }
                self.edited(cx);
            }
            if v == View::Library {
                self.load();
            }
            if v != View::Record {
                (self.look, self.pic) = (None, None);
                self.meters.stop();
            }
            self.fx.reset();
            self.relayout(cx);
        }
    }

    /// Another kind of source; a window or a region not chosen yet is asked at once.
    pub(crate) fn set_source(&mut self, cx: &mut Cx<Self>, kind: SourceKind) {
        self.pic = None;
        self.set_prefs(cx, |p| p.source = kind);
        if kind != SourceKind::Screen && self.target_now(kind).is_none() && self.can_screen {
            let p = self.prefs.clone();
            self.start(cx, p, None, PickFor::Choose);
        }
    }

    /// The chosen window or region, when it is of this kind; a window is looked
    /// up again, for it moves and closes.
    pub(crate) fn target_now(&mut self, kind: SourceKind) -> Option<&Target> {
        let t = self.target.as_mut().filter(|t| t.kind == kind)?;
        if let Some(id) = t.id {
            let found = sway_windows().into_iter().find(|w| w.2 == id);
            match found {
                Some((r, title, _)) => (t.rect, t.title) = (to_layout(r, screen_scale()), title),
                // On another workspace it still exists: where it was stays.
                None if !window_exists(id) => self.target = None,
                None => {}
            }
        }
        self.target.as_ref()
    }

    pub(crate) fn mark_moment(&mut self, cx: &mut Cx<Self>) {
        if let Some(s) = &self.session {
            s.marker(String::new());
            if self.win.is_some() {
                self.toast(cx, format!("{} \u{00b7} {}", i18n::t("plugin.capture.action.marker"), clock(self.status.elapsed_us as f64 / 1e6)), false);
            }
        }
    }

    /// Reads the sound inputs, and the cameras once the webcam is on, off the loop.
    pub(crate) fn read_inputs(&mut self) {
        let (out, waker, webcam) = (self.fresh_inputs.clone(), self.wake.waker(), self.prefs.camera);
        std::thread::spawn(move || {
            let inputs = Inputs { sounds: devices::audio_sources(), cameras: if webcam { camera::devices() } else { Vec::new() } };
            *out.lock().unwrap() = Some(inputs);
            waker.wake();
        });
    }

    /// The names to choose from and their devices, the current one's place.
    pub(crate) fn device_list(&self, of: MenuFor) -> (Vec<(String, String)>, usize) {
        let p = &self.prefs;
        let mut v = Vec::new();
        let now = match of {
            MenuFor::Camera => {
                v.extend(self.inputs.cameras.iter().map(|d| (d.name.clone(), d.path.to_string_lossy().into_owned())));
                &p.camera_device
            }
            _ => {
                let monitor = of == MenuFor::Desktop;
                v.push((i18n::t("plugin.capture.audio.default").to_string(), String::new()));
                v.extend(self.inputs.sounds.iter().filter(|s| s.monitor == monitor).map(|s| (s.description.clone(), s.name.clone())));
                if monitor {
                    &p.desktop_device
                } else {
                    &p.mic_device
                }
            }
        };
        let at = v.iter().position(|(_, d)| d == now).unwrap_or(0);
        (v, at)
    }

    pub(crate) fn open_devices(&mut self, cx: &mut Cx<Self>, h: Hit, of: MenuFor) {
        let Some(r) = self.side.rect_of(h) else { return };
        let (list, at) = self.device_list(of);
        let entries = list.into_iter().enumerate().map(|(i, (name, _))| Entry::Item(Item { id: MENU_DEVICE + i as u32, label: name, checked: i == at, ..Item::default() })).collect();
        self.menu = Some((ContextMenu::open(&self.text, entries, r, (self.w, self.h)), of));
        self.relayout(cx);
    }

    pub(crate) fn choose_device(&mut self, cx: &mut Cx<Self>, of: MenuFor, i: usize) {
        let Some((_, name)) = self.device_list(of).0.into_iter().nth(i) else { return };
        match of {
            MenuFor::Camera => self.set_look(cx, |p| p.camera_device = name),
            MenuFor::Desktop => self.set_prefs(cx, |p| p.desktop_device = name),
            _ => self.set_prefs(cx, |p| p.mic_device = name),
        }
    }

    // ---------- the webcam bubble ----------

    /// Opens or closes the bubble as the choices say.
    pub(crate) fn show_bubble(&mut self, cx: &mut Cx<Self>) {
        match (self.prefs.camera, self.bubble.is_some()) {
            (true, false) => {
                let p = self.prefs.clone();
                self.open_bubble(cx, &p);
            }
            (false, true) => self.close_bubble(cx),
            _ => {}
        }
    }

    pub(crate) fn open_bubble(&mut self, cx: &mut Cx<Self>, p: &Prefs) {
        let out = lite_core::sway::Ipc::connect_to("[]").and_then(|mut i| i.focused_output()).map(|o| (o.0 as f32, o.1 as f32, o.2 as f32, o.3 as f32));
        let screen = cx.screen_size();
        let out = out.unwrap_or((0.0, 0.0, screen.0.max(320) as f32, screen.1.max(240) as f32));
        self.bubble = Some(Bubble::open(cx, p, out, screen_scale(), self.wake.waker()));
        self.tell_camera();
    }

    pub(crate) fn close_bubble(&mut self, cx: &mut Cx<Self>) {
        if let Some(b) = self.bubble.take() {
            cx.destroy(b.id);
            self.tell_camera();
        }
    }

    /// The recording draws the bubble where and as it is now.
    fn tell_camera(&self) {
        if let Some(s) = &self.session {
            s.set_camera(self.bubble.as_ref().map(|b| b.plan(&self.prefs)));
        }
    }

    pub(crate) fn set_look(&mut self, cx: &mut Cx<Self>, f: impl FnOnce(&mut Prefs)) {
        self.set_prefs(cx, f);
        self.apply_look(cx);
    }

    fn apply_look(&mut self, cx: &mut Cx<Self>) {
        if let Some(b) = &mut self.bubble {
            b.restyle(cx, &self.prefs);
        }
        self.tell_camera();
    }

    /// A slider follows the pointer; saved when it is let go.
    pub(crate) fn slide(&mut self, cx: &mut Cx<Self>, h: Hit, x: f32) {
        if let Some(at) = self.side.slider_at(h, x) {
            self.slide_to(cx, h, at);
        }
    }

    /// The slider `h` stands at `at` of its length.
    pub(crate) fn slide_to(&mut self, cx: &mut Cx<Self>, h: Hit, at: f32) {
        let at = at.clamp(0.0, 1.0);
        let p = &mut self.prefs;
        match h {
            Hit::Round => p.roundness = (at * 100.0).round() / 100.0,
            _ => p.size = ((SIZES.0 + at * (SIZES.1 - SIZES.0)) / 10.0).round() * 10.0,
        }
        self.apply_look(cx);
        self.relayout(cx);
    }

    pub(crate) fn bubble_pointer(&mut self, cx: &mut Cx<Self>, ev: Pointer) {
        let Some(b) = &mut self.bubble else { return };
        let id = b.id;
        match ev {
            Pointer::Enter { .. } | Pointer::Leave => {
                b.hover = !matches!(ev, Pointer::Leave);
                cx.mark(id);
            }
            Pointer::Press { button: BTN_LEFT, x, y } => b.press(x, y),
            Pointer::Motion { x, y } => {
                let size = b.size;
                if b.motion(cx, &self.prefs, x, y) {
                    if b.size != size {
                        cx.mark(id);
                    }
                    self.tell_camera();
                }
            }
            Pointer::Release { button: BTN_LEFT, .. } => {
                if b.release() {
                    let (at, size) = (b.place(), b.size);
                    self.set_look(cx, |p| (p.at, p.size) = (Some(at), size));
                }
            }
            _ => {}
        }
    }

    // ---------- what comes from the threads ----------

    /// The picture in the stage's device pixels, with round corners.
    fn show_picture(&mut self, cx: &mut Cx<Self>, w: u32, h: u32, px: Vec<u8>) {
        let Some(mut p) = IntSize::from_wh(w, h).and_then(|s| Pixmap::from_vec(px, s)) else { return };
        let r = video::fit(self.stage, w, h);
        if self.face.is_none() {
            round_corners(&mut p, CORNER * w as f32 / r.2.max(1.0));
        }
        let same = self.pic.as_ref().is_some_and(|o| (o.width(), o.height()) == (w, h));
        self.pic = Some(p);
        self.mark(cx, if same { r } else { self.stage });
    }

    pub(crate) fn woken(&mut self, cx: &mut Cx<Self>) {
        let inputs = self.fresh_inputs.lock().unwrap().take();
        if let Some(i) = inputs {
            self.inputs = i;
            self.relayout(cx);
        }
        match self.look.as_mut().and_then(Look::take) {
            Some(Ok(p)) => {
                if let Some(f) = &mut self.face {
                    f.of = p.of;
                }
                self.show_picture(cx, p.w, p.h, p.px)
            }
            Some(Err(e)) => {
                eprintln!("{APP}: no preview: {e}");
                (self.look, self.blind) = (None, true);
            }
            None => {}
        }
        if let Some(b) = &mut self.bubble {
            match b.take() {
                Ok(true) => cx.mark(b.id),
                Ok(false) => {}
                Err(e) => {
                    eprintln!("{APP}: webcam: {e}");
                    self.close_bubble(cx);
                    self.set_prefs(cx, |p| p.camera = false);
                    self.toast(cx, format!("{}: {e}", i18n::t("plugin.capture.camera.label")), true);
                }
            }
        }
        self.meters_ring = true;
        self.recorded_picture(cx);
        if let Some(e) = &mut self.editor {
            e.woken();
            self.edited(cx);
            // An export outlived the window.
            if self.win.is_none() && self.idle() {
                self.quit(cx);
            }
        }
    }

    /// The recording's own picture, for the stage and the widget. Asked for only
    /// while one of them shows it.
    fn recorded_picture(&mut self, cx: &mut Cx<Self>) {
        let now = Instant::now();
        let widget = self.widget_until.is_some_and(|t| now < t);
        let window = self.win.is_some() && self.view == View::Record && self.unseen.is_none();
        if !(widget || window) {
            return;
        }
        let Some(f) = self.session.as_ref().and_then(|s| s.picture()) else { return };
        if widget {
            write_frame(&f);
        }
        if window {
            let mut px = Vec::new();
            picture::to_rgba(&f, &mut px);
            self.show_picture(cx, f.w as u32, f.h as u32, px);
        }
    }

    pub(crate) fn tick_record(&mut self, cx: &mut Cx<Self>, now: Instant) {
        if let Some(b) = &self.bubble {
            b.ask(cx);
        }
        self.recorded_picture(cx);
        let Some((waits, scale)) = self.win.and_then(|id| cx.win(id)).map(|w| (!w.configured || w.ui.frame_pending(), w.ui.scale())) else { return };
        if waits {
            // Not drawn yet, or hidden: nothing new is worth making.
            if now.saturating_duration_since(*self.unseen.get_or_insert(now)) > HIDDEN {
                self.meters.stop();
                if let Some(e) = self.editing() {
                    e.rest();
                }
            }
            return;
        }
        self.unseen = None;
        if let Some(e) = self.editing() {
            e.tick(now);
            e.show_at(scale);
            return self.edited(cx);
        }
        if self.view != View::Record || self.pick.is_some() || self.pending.is_some() {
            return;
        }
        if self.session.is_some() {
            self.look = None;
            self.meters.stop();
            return;
        }
        if self.can_screen && !self.blind {
            let kind = self.prefs.source;
            if kind == SourceKind::Window && now >= self.target_due && self.look.as_ref().is_none_or(|l| !l.waiting()) {
                self.target_due = now + Duration::from_secs(1);
                self.target_now(kind);
            }
            // One that was just chosen shows where it is on the screen.
            let rect = if self.unsure().is_some() { None } else { self.target.as_ref().filter(|t| t.kind == kind).map(|t| t.rect) };
            let max = ((self.stage.2 * scale) as u32, (self.stage.3 * scale) as u32);
            let waker = self.wake.waker();
            self.look.get_or_insert_with(|| Look::new(waker)).ask(rect, max);
        }
        let p = &self.prefs;
        let want = [p.mic.then_some(p.mic_device.as_str()), (p.desktop && self.sound_server).then_some(p.desktop_device.as_str())];
        let listens = want.iter().any(Option::is_some);
        self.meters.listen(want, &self.wake.waker());
        if (self.meters_ring || self.meters.moving()) && now >= self.meters_due {
            (self.meters_ring, self.meters_due) = (false, now + METERS_EVERY);
            let moved = self.meters.update(now);
            self.face_hears(cx);
            for (m, h) in moved.into_iter().zip([Hit::MicMeter, Hit::DesktopMeter]) {
                if let Some(r) = self.side.rect_of(h).filter(|_| m) {
                    self.mark(cx, r);
                    self.beat = now + BEAT;
                }
            }
        }
        // Silence draws nothing: a hidden window would listen on.
        if listens && now >= self.beat {
            self.beat = now + BEAT;
            self.mark(cx, self.stats_r);
        }
    }

    /// When the next tick is due.
    pub(crate) fn record_wait(&self, now: Instant) -> Option<Duration> {
        let left = |t: Instant| t.saturating_duration_since(now) + Duration::from_millis(1);
        if self.win.is_none() || !self.meters.on() {
            return None;
        }
        if let Some(t) = self.unseen {
            return Some(left(t + HIDDEN));
        }
        let beat = left(self.beat);
        Some(if self.meters_ring || self.meters.moving() { left(self.meters_due).min(beat) } else { beat })
    }

    // ---------- painting ----------

    fn describe(&self) -> String {
        let chosen = self.target.as_ref().filter(|t| t.kind == self.prefs.source);
        match (self.prefs.source, chosen) {
            (SourceKind::Screen, _) => i18n::t("plugin.capture.source.screenIs").to_string(),
            (SourceKind::Window, Some(t)) => i18n::tf("plugin.capture.source.windowIs", &[("name", &t.title)]),
            (SourceKind::Window, None) => i18n::t("plugin.capture.source.windowPick").to_string(),
            (SourceKind::Region, Some(t)) => i18n::tf("plugin.capture.source.regionIs", &[("w", &t.rect.w.to_string()), ("h", &t.rect.h.to_string())]),
            (SourceKind::Region, None) => i18n::t("plugin.capture.source.regionPick").to_string(),
        }
    }

    /// The two lines under the picture: what will be recorded and how, or how it goes.
    pub(crate) fn stats(&self) -> (String, String) {
        if self.session.is_none() {
            let quality = QUALITIES.iter().find(|(n, _)| *n == self.prefs.quality).map_or("", |(n, _)| i18n::tn("plugin.capture.quality", n));
            return (self.describe(), format!("{} fps \u{00b7} {quality}", self.fps()));
        }
        let st = &self.status;
        let time = clock(st.elapsed_us as f64 / 1e6);
        let title = if self.on_air() { format!("{} {time}", i18n::t("plugin.capture.hud.live")) } else { time };
        let mut v = vec![format!("{}\u{00d7}{}", st.width, st.height), format!("{} fps", st.fps), st.encoder.clone()];
        v.push(i18n::tf("plugin.capture.stats.cpu", &[("n", &((st.cpu + st.encoder_cpu).round() as u32).to_string())]));
        if st.health.dropped > 0 {
            v.push(i18n::tf("plugin.capture.stats.dropped", &[("n", &st.health.dropped.to_string())]));
        }
        v.retain(|s| !s.is_empty());
        (title, v.join(" \u{00b7} "))
    }

    pub(crate) fn paint_time(&mut self, cv: &mut Canvas) {
        let th = theme::current();
        let r = self.time_r;
        let c = th.color(if self.status.state == State::Paused { "palette.muted" } else { "palette.danger" });
        fill_circle(cv, r.0 + 8.0, r.1 + r.3 / 2.0, 5.0, c);
        self.text.draw_fit(cv, &clock(self.status.elapsed_us as f64 / 1e6), r.0 + 20.0, r.1 + 21.0, 14.0, Weight::Medium, th.color("palette.text"), r.2 - 22.0);
    }

    pub(crate) fn paint_record(&mut self, cv: &mut Canvas) {
        let th = theme::current();
        let s = self.stage;
        if cv.visible(s.0, s.1, s.2, s.3) {
            if self.pic.is_none() {
                parts::tile(cv, s);
            }
            match &self.pic {
                Some(p) => {
                    let r = video::fit(s, p.width(), p.height());
                    imageview::paint_scaled(cv, p.as_ref(), r, r, Quality::Fast);
                }
                None => {
                    let name = match self.prefs.source {
                        SourceKind::Screen => "ui/monitor",
                        SourceKind::Window => "ui/window",
                        SourceKind::Region => "ui/marquee-rect",
                    };
                    icon::draw(cv, name, s.0 + s.2 / 2.0, s.1 + s.3 / 2.0, 44.0, th.color("palette.faint"));
                }
            }
        }
        self.paint_note(cv);
        let running = self.session.is_some();
        let off = !running && (!self.can_record() || self.busy());
        for (r, k) in self.keys.clone() {
            let hover = self.fx.get(k);
            let b = match k {
                Hit::Record => IconButton::new("ui/record").key().disabled(off),
                Hit::Stop => IconButton::new("ui/stop").fill(th.color("palette.danger")).color(th.color("palette.on_accent")),
                Hit::GoLive => IconButton::new("ui/broadcast").soft().disabled(off),
                Hit::Folder => IconButton::new("ui/folder-open").soft(),
                Hit::Marker => IconButton::new("ui/pin").soft(),
                _ => IconButton::new(if self.status.state == State::Paused { "ui/play" } else { "ui/pause" }).soft(),
            };
            b.paint(cv, r, hover);
        }
        let l = self.stats_r;
        if cv.visible(l.0, l.1, l.2, l.3) {
            let (title, small) = self.stats();
            let mut x = l.0;
            if running {
                let c = th.color(if self.status.state == State::Paused { "palette.muted" } else { "palette.danger" });
                fill_circle(cv, x + 5.0, l.1 + 14.0, 5.0, c);
                x += 18.0;
            }
            self.text.draw_fit(cv, &title, x, l.1 + 20.0, 17.0, Weight::Bold, th.color("palette.text"), l.2 - (x - l.0));
            self.text.draw_fit(cv, &small, l.0, l.1 + 41.0, parts::SMALL, Weight::Regular, th.color("palette.muted"), l.2);
        }
        let v = self.side.view();
        if v.0 > 0.0 {
            parts::side_ground(cv, (v.0, 0.0, v.2, self.h));
        }
        let (fx, levels) = (&self.fx, &self.meters.levels);
        self.side.paint(
            cv,
            &mut self.text,
            |k| fx.get(k),
            |cv, _, k, r| {
                let m = if k == Hit::MicMeter { meters::MIC } else { meters::DESKTOP };
                fader::paint_meter(cv, r, &levels[m], false);
            },
        );
    }

    /// The pill's buttons; a stream has no pause.
    fn hud_parts(&self) -> Vec<(R, Hit)> {
        let (w, h) = (HUD_W as f32, HUD_H as f32);
        let all = [Hit::HudMarker, Hit::HudPause, Hit::HudStop, Hit::HudOpen];
        let n = all.len() - self.on_air() as usize;
        let at = |i: usize| (w - 10.0 - 36.0 * (n - i) as f32 + 4.0, 6.0, 32.0, h - 12.0);
        all.into_iter().filter(|k| *k != Hit::HudPause || !self.on_air()).enumerate().map(|(i, k)| (at(i), k)).collect()
    }

    pub(crate) fn hud_hit(&self, x: f32, y: f32) -> Option<Hit> {
        self.hud_parts().into_iter().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| h)
    }

    pub(crate) fn paint_hud(&mut self, cv: &mut Canvas) {
        let th = theme::current();
        let (w, h) = (HUD_W as f32, HUD_H as f32);
        cv.fill(Color::TRANSPARENT);
        fill_rrect(cv, 0.0, 0.0, w, h, h / 2.0, fade(th.color("palette.panel"), 0.94));
        let st = &self.status;
        let paused = st.state == State::Paused;
        let dot = if paused { th.color("palette.muted") } else { th.color("palette.danger") };
        fill_circle(cv, 22.0, h / 2.0, 6.0, dot);
        let label = match st.state {
            State::Starting => i18n::t("plugin.capture.hud.recTitle").to_string(),
            State::Finishing => "\u{2026}".to_string(),
            _ if self.on_air() => format!("{} {}", i18n::t("plugin.capture.hud.live"), clock(st.elapsed_us as f64 / 1e6)),
            _ => clock(st.elapsed_us as f64 / 1e6),
        };
        let parts = self.hud_parts();
        self.text.draw_fit(cv, &label, 36.0, h / 2.0 + 6.0, 16.0, Weight::Medium, th.color("palette.text"), parts[0].0 .0 - 42.0);
        for (r, hit) in parts {
            let name = match hit {
                Hit::HudMarker => "ui/pin",
                Hit::HudPause if paused => "ui/play",
                Hit::HudPause => "ui/pause",
                Hit::HudStop => "ui/stop",
                _ => "ui/window",
            };
            let c = if hit == Hit::HudStop { th.color("palette.danger") } else { th.color("palette.text") };
            IconButton::new(name).corner(8.0).size(18.0).color(c).paint(cv, r, if self.hud_hover == Some(hit) { 1.0 } else { 0.0 });
        }
    }
}

fn window_exists(id: i64) -> bool {
    lite_core::sway::Ipc::connect_to("[]").is_some_and(|mut i| i.windows().iter().any(|w| w.id == id))
}

/// Leaves the picture for the widget and tells it.
fn write_frame(f: &Nv12) {
    let Some(p) = frame_path() else { return };
    let Some(j) = jpeg::Preview::new(WIDGET_W).jpeg(f, 75) else { return };
    let part = p.with_extension("part");
    if std::fs::write(&part, j).and_then(|_| std::fs::rename(&part, &p)).is_ok() {
        lite_core::bus::send(&lite_core::widgets::bus_name(APP), "frame");
    }
}
