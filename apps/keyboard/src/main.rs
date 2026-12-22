//! lite-keyboard: the on-screen keyboard.
//!
//! Ported from LiteAura's Keyboard plugin: 27 layouts, accents behind a long
//! press, word suggestions from a dictionary per language, a row of desktop
//! controls. It is a layer surface at the bottom of the screen that never takes
//! the keyboard focus, and types into whatever has it through the compositor's
//! virtual keyboard (`lite_ui::typing`).
//!
//! `lite-keyboard [toggle]` shows or hides it, `open`, `close`, `settings` do
//! what they say. `--daemon` (the session starts it so) stays only when the
//! keyboard is on in its settings: then it opens by itself when a text field
//! takes the focus, in programs that say so (text-input), and the bar has its
//! button. Otherwise it leaves a minute after it was hidden.

mod engine;
mod keys;
mod lift;
mod settings;

use std::os::fd::{AsFd, BorrowedFd};
use std::time::{Duration, Instant};

use lite_core::theme::BAR_H;
use lite_core::{bus, sway};
use lite_keyboard_core::layouts::{self, Layout};
use lite_keyboard_core::prefs::Prefs;
use lite_keyboard_core::store::store;
use lite_keyboard_core::typist::{Edit, Field, Typist};
use lite_keyboard_core::languages;
use lite_ui::anim::{self, Anim, Ease, Fades};
use lite_ui::app::{self, Anchor, App, Cx, Id, KeyboardInteractivity, Layer, LayerSpec, Pointer, BTN_LEFT};
use lite_ui::canvas::fill_ring;
use lite_ui::keypad::{self, Cap, Look, Slot, Variants};
use lite_ui::typing::Typer;
use lite_ui::{glass, i18n, theme, Canvas, Text, R};

use engine::Engine;
use keys::{KeyBox, Sizes, Tool, K};
use lift::Lift;
use settings::{Hit, Panel};

const APP: &str = bus::KEYBOARD;
/// Holding a letter this long opens its accents.
const LONG_PRESS: Duration = Duration::from_millis(380);
/// Holding Backspace: the wait, then the pace.
const REPEAT_DELAY: Duration = Duration::from_millis(400);
const REPEAT_EVERY: Duration = Duration::from_millis(60);
/// A pressed key stays lit at least this long, so a quick tap shows.
const LIT: Duration = Duration::from_millis(90);
/// The focus passes from one field to the next through none.
const CLOSE_AFTER: Duration = Duration::from_millis(200);
/// Hidden and not on in the settings, it leaves after this.
const LEAVE_AFTER: Duration = Duration::from_secs(60);

/// A key held down.
struct Held {
    key: usize,
    since: Instant,
    /// It types when let go (it has accents); Backspace instead repeats.
    on_release: bool,
    /// When Backspace deletes again.
    repeat: Option<Instant>,
}

pub struct Keyboard {
    text: Text,
    prefs: Prefs,
    locale: &'static str,
    layout: &'static Layout,
    typer: Typer,
    /// Moves with each text field that takes the focus.
    activations: u32,
    /// Lost: the compositor closed the typing connection.
    gone: bool,
    engine: Engine,
    typist: Typist,
    /// The word last asked about.
    asked: String,
    /// Open only while the keyboard shows: no event wakes a hidden one.
    ipc: Option<sway::Ipc>,
    lift: Lift,

    bar: Option<Id>,
    sizes: Sizes,
    screen: (u32, u32),
    strip: bool,
    keys: Vec<KeyBox>,
    shift: bool,
    symbols: bool,
    /// Opened by hand: it does not close with the text field.
    pinned: bool,
    closing: bool,
    /// 0 up, 1 below the edge.
    slide: Anim,
    margin: i32,
    held: Option<Held>,
    lit: Option<(usize, Instant)>,
    accents: Option<Variants>,
    fx: Fades<usize>,
    fx_running: bool,
    close_at: Option<Instant>,
    leave_at: Option<Instant>,
    /// The bar did not hear: when to tell it again, and how often still.
    tell_again: Option<(Instant, u8)>,
    panel: Option<Panel>,
}

impl Keyboard {
    fn shown(&self) -> bool {
        self.bar.is_some() && !self.closing
    }

    // ---------- open and close ----------

    fn open(&mut self, cx: &mut Cx<Self>, pinned: bool) {
        self.pinned |= pinned;
        self.close_at = None;
        if self.shown() {
            return;
        }
        if let (true, Some(id)) = (self.closing, self.bar) {
            // Back up from where it was sliding to.
            self.closing = false;
            self.slide.to(0.0, anim::NORMAL, Ease::OutCubic);
            cx.mark(id);
            self.tell_bar();
            return;
        }
        self.ipc = sway::Ipc::connect_to(r#"["window"]"#);
        self.screen = self.ipc.as_mut().and_then(|i| i.output_size()).unwrap_or((1280, 800));
        self.sizes = Sizes::of(self.screen.0, self.screen.1);
        (self.shift, self.symbols) = (false, false);
        self.strip = self.wants_strip();
        self.engine.load(self.layout.code);
        self.fetch_dictionary();
        self.typist.reset();
        self.sync_field();
        self.relayout();
        let h = self.sizes.height(self.strip).round() as i32;
        self.slide.set(1.0);
        self.slide.to(0.0, anim::SLOW, Ease::OutCubic);
        self.margin = -h;
        // A new surface each time: it goes over the ones already in its layer.
        let id = cx.create(LayerSpec {
            layer: Layer::Overlay,
            namespace: APP,
            anchor: Anchor::Bottom,
            size: (self.sizes.w as u32, h as u32),
            exclusive: zone(h, -h),
            margin: (0, 0, -h, 0),
            keyboard: KeyboardInteractivity::None,
        });
        glass::set_region(cx, id, &[((0.0, 0.0, self.sizes.w, h as f32), 0.0)]);
        self.bar = Some(id);
        app::trace_input(format_args!("shown {} {h}", self.sizes.w));
        self.raise();
        self.tell_bar();
    }

    fn close(&mut self) {
        self.pinned = false;
        self.close_at = None;
        if !self.shown() {
            return;
        }
        self.closing = true;
        self.held = None;
        self.accents = None;
        self.slide.to(1.0, anim::NORMAL, Ease::InCubic);
        self.typist.reset();
        self.asked.clear();
        self.engine.rest();
        if let Some(ipc) = self.ipc.as_mut() {
            self.lift.restore(ipc);
        }
        self.tell_bar();
    }

    fn toggle(&mut self, cx: &mut Cx<Self>) {
        if self.shown() {
            self.close();
        } else {
            self.open(cx, true);
        }
    }

    /// Its button in the bar: `keyboard 1` shown, `0` hidden, `off` no button.
    /// A bar that is still starting is told again, for a while.
    fn tell_bar(&mut self) {
        self.tell(10);
    }

    fn tell(&mut self, tries: u8) {
        let state = match (self.prefs.is_enabled(), self.shown()) {
            (false, _) => "off",
            (true, false) => "0",
            (true, true) => "1",
        };
        let heard = bus::send(bus::BAR, &format!("keyboard {state}"));
        self.tell_again = (!heard && tries > 0 && state != "off").then(|| (Instant::now() + Duration::from_secs(1), tries - 1));
    }

    /// Moves the surface to where its slide is, by its margin: the compositor
    /// moves the picture and nothing is drawn again.
    fn slide_to_place(&mut self, cx: &mut Cx<Self>) {
        let Some(id) = self.bar else { return };
        if self.closing && !self.slide.running() {
            cx.destroy(id);
            self.bar = None;
            self.closing = false;
            self.ipc = None;
            self.lit = None;
            self.fx.reset();
            app::trace_input(format_args!("hidden"));
            return;
        }
        let qh = cx.qh.clone();
        let Some(w) = cx.win(id).filter(|w| w.configured && w.ui.shown()) else { return };
        let h = w.ui.size().1 as i32;
        // One step per frame; below the edge there are no frame callbacks, so
        // the first step does not wait for one.
        if w.ui.frame_pending() && self.margin > -h {
            return;
        }
        let m = -((h as f32) * self.slide.value()).round() as i32;
        if m == self.margin {
            return;
        }
        self.margin = m;
        w.layer().set_margin(0, 0, m, 0);
        w.layer().set_exclusive_zone(zone(h, m));
        if w.ui.frame_pending() {
            w.ui.wl.commit();
        } else {
            w.ui.commit_frame(&qh);
        }
    }

    fn raise(&mut self) {
        let h = self.sizes.height(self.strip).round() as i32;
        if let Some(ipc) = self.ipc.as_mut() {
            self.lift.raise(ipc, BAR_H as i32, h);
        }
    }

    // ---------- layout ----------

    fn wants_strip(&self) -> bool {
        self.prefs.suggestions && store().installed(self.layout.code)
    }

    fn relayout(&mut self) {
        keys::place(&self.sizes, self.layout, self.symbols, self.shift, self.strip, &mut self.keys);
        // The keys are others now: nothing is held, lit or hovered.
        self.held = None;
        self.lit = None;
        self.accents = None;
        self.fx.reset();
        if app::tracing_input() {
            // For scripts/keyboard-test.py: where to click.
            for k in &self.keys {
                app::trace_input(format_args!("key {:?} {} {}", k.k, k.r.0 + k.r.2 / 2.0, k.r.1 + k.r.3 / 2.0));
            }
        }
    }

    /// Places the keys again and repaints; the surface follows a strip that
    /// came or went.
    fn refresh(&mut self, cx: &mut Cx<Self>) {
        let strip = self.wants_strip();
        let resized = std::mem::replace(&mut self.strip, strip) != strip;
        self.relayout();
        let Some(id) = self.bar else { return };
        if resized {
            let h = self.sizes.height(strip).round() as i32;
            let m = self.margin;
            app::trace_input(format_args!("shown {} {h}", self.sizes.w));
            glass::set_region(cx, id, &[((0.0, 0.0, self.sizes.w, h as f32), 0.0)]);
            if let Some(w) = cx.win(id) {
                w.layer().set_size(self.sizes.w as u32, h as u32);
                w.layer().set_exclusive_zone(zone(h, m));
                w.ui.wl.commit();
            }
        }
        cx.mark(id);
    }

    fn set_layout(&mut self) {
        self.layout = self.prefs.current(self.locale);
        self.typer.set_characters(&layouts::characters(self.layout));
        self.engine.load(self.layout.code);
        self.asked.clear();
    }

    fn mark_key(&self, cx: &mut Cx<Self>, key: usize) {
        if let (Some(id), Some(k)) = (self.bar, self.keys.get(key)) {
            cx.mark_area(id, k.r);
        }
    }

    fn mark_strip(&self, cx: &mut Cx<Self>) {
        for i in 0..self.keys.len().min(3) {
            if matches!(self.keys[i].k, K::Slot(_)) {
                self.mark_key(cx, i);
            }
        }
    }

    // ---------- typing ----------

    /// Shift changed: only faces of letters differ, so the keys keep their place.
    fn set_shift(&mut self, cx: &mut Cx<Self>, on: bool) {
        if self.shift == on {
            return;
        }
        self.shift = on;
        let mut keys = std::mem::take(&mut self.keys);
        keys::place(&self.sizes, self.layout, self.symbols, on, self.strip, &mut keys);
        self.keys = keys;
        for i in 0..self.keys.len() {
            if matches!(self.keys[i].k, K::Char(_) | K::Shift) {
                self.mark_key(cx, i);
            }
        }
    }

    fn apply(&mut self, cx: &mut Cx<Self>, e: Edit) {
        self.typer.backspace(e.back);
        self.typer.text(&e.text);
        if let Some(word) = e.learn {
            self.learn(word);
        }
        self.word_changed(cx);
    }

    /// Only with suggestions on and a dictionary, as LiteAura does.
    fn learn(&self, word: String) {
        if self.strip {
            self.engine.learn(self.layout.code, word);
        }
    }

    /// Asks about the word as it is now, once.
    fn word_changed(&mut self, cx: &mut Cx<Self>) {
        let word = if self.strip && self.typist.field != Field::Private { self.typist.word() } else { "" };
        if word == self.asked {
            return;
        }
        self.asked = word.to_string();
        if self.asked.is_empty() {
            self.mark_strip(cx);
        } else {
            self.engine.suggest(self.layout.code, &self.asked);
        }
    }

    fn type_text(&mut self, cx: &mut Cx<Self>, s: &str) {
        let e = self.typist.text(s);
        self.apply(cx, e);
        self.set_shift(cx, false);
    }

    fn act(&mut self, cx: &mut Cx<Self>, k: K) {
        match k {
            K::Char(c) if self.shift && !self.symbols => self.type_text(cx, &c.to_uppercase()),
            K::Char(c) => self.type_text(cx, c),
            K::Shift => self.set_shift(cx, !self.shift),
            K::Backspace => {
                let e = self.typist.backspace();
                self.apply(cx, e);
            }
            K::Space => {
                let e = self.typist.space();
                self.apply(cx, e);
                self.set_shift(cx, false);
            }
            K::Enter => {
                if let Some(word) = self.typist.enter() {
                    self.learn(word);
                }
                self.typer.enter(self.shift);
                self.set_shift(cx, false);
                self.word_changed(cx);
            }
            K::Slot(i) => {
                let word = self.typist.strip().0[i].to_string();
                if !word.is_empty() {
                    let e = self.typist.pick(&word);
                    self.apply(cx, e);
                    self.set_shift(cx, false);
                }
            }
            K::Symbols => {
                self.symbols = !self.symbols;
                self.shift = false;
                self.refresh(cx);
            }
            K::Lang => {
                self.prefs.next_layout(self.locale);
                self.prefs.save();
                self.shift = false;
                self.set_layout();
                self.refresh(cx);
                self.word_changed(cx);
            }
            K::Tool(t) => self.tool(cx, t),
        }
    }

    fn tool(&mut self, cx: &mut Cx<Self>, t: Tool) {
        // The steps are the bar's own (the gestures run them the same way).
        let step = |dir: &str| {
            let _ = std::process::Command::new(bus::BAR).args(["workspace", dir]).status();
        };
        match t {
            Tool::Settings => self.open_panel(cx),
            Tool::Hide => self.close(),
            Tool::PrevWorkspace => step("prev"),
            Tool::NextWorkspace => step("next"),
            Tool::NewWorkspace => step("new"),
            Tool::Fullscreen => {
                if let Some(ipc) = self.ipc.as_mut() {
                    ipc.command("fullscreen toggle");
                }
            }
            Tool::RemoveWorkspace => {
                if let Some(ipc) = self.ipc.as_mut() {
                    if let Some(to) = neighbour(&ipc.workspaces()) {
                        let to = to.replace('\\', "\\\\").replace('"', "\\\"");
                        ipc.command(&format!("[workspace=__focused__] move container to workspace \"{to}\""));
                        ipc.command(&format!("workspace \"{to}\""));
                    }
                }
            }
            Tool::FocusNext => {
                if let Some(ipc) = self.ipc.as_mut() {
                    let list: Vec<_> = ipc.windows().into_iter().filter(|w| w.visible).collect();
                    let next = list.iter().position(|w| w.focused).map_or(0, |i| (i + 1) % list.len());
                    if let Some(w) = list.get(next) {
                        ipc.command(&format!("[con_id={}] focus", w.id));
                    }
                }
            }
        }
    }

    // ---------- the text field ----------

    /// Takes what the program says about its field. True when the word is
    /// another one.
    fn sync_field(&mut self) -> bool {
        self.typist.autocorrect = self.prefs.autocorrect;
        match self.typer.field() {
            None => {
                self.typist.field = Field::Unknown;
                false
            }
            Some(f) => {
                self.typist.field = if f.private { Field::Private } else { Field::Prose };
                f.text.as_ref().is_some_and(|(text, cursor, anchor)| self.typist.caret(text, *cursor, *anchor))
            }
        }
    }

    fn field_event(&mut self, cx: &mut Cx<Self>) {
        let field = self.typer.field().is_some();
        let again = std::mem::replace(&mut self.activations, self.typer.activations()) != self.typer.activations();
        if again {
            self.typist.reset();
            if field && self.prefs.is_enabled() {
                self.open(cx, false);
            }
        }
        if field {
            self.close_at = None;
        } else if self.shown() && !self.pinned && self.close_at.is_none() {
            self.close_at = Some(Instant::now() + CLOSE_AFTER);
        }
        if self.shown() {
            self.sync_field();
            self.word_changed(cx);
        }
    }

    /// The caret may have moved in a field that does not tell: the word typed
    /// so far is forgotten.
    fn lose_track(&mut self, cx: &mut Cx<Self>) {
        if self.typer.field().is_none_or(|f| f.text.is_none()) {
            self.typist.reset();
            self.word_changed(cx);
        }
    }

    // ---------- dictionaries and settings ----------

    /// The interface language's dictionary comes on its own, once: one the user
    /// deletes is not fetched again.
    fn fetch_dictionary(&mut self) {
        let lang = self.locale;
        if !self.prefs.suggestions || languages::find(lang).is_none() || self.prefs.auto_downloaded.iter().any(|l| l == lang) {
            return;
        }
        if store().installed(lang) {
            self.prefs.auto_downloaded.push(lang.to_string());
            self.prefs.save();
        } else {
            self.engine.download(lang);
        }
    }

    fn dictionaries_changed(&mut self, cx: &mut Cx<Self>) {
        let lang = self.locale;
        if store().installed(lang) && !self.prefs.auto_downloaded.iter().any(|l| l == lang) {
            self.prefs.auto_downloaded.push(lang.to_string());
            self.prefs.save();
        }
        if self.shown() {
            self.engine.load(self.layout.code);
            if self.strip != self.wants_strip() {
                self.refresh(cx);
                self.asked.clear();
                self.word_changed(cx);
            }
        }
        self.panel_changed(cx);
    }

    fn open_panel(&mut self, cx: &mut Cx<Self>) {
        if self.panel.is_some() {
            sway::run_once(&format!("[app_id=\"{APP}\"] focus"));
            return;
        }
        let mut p = Panel::open(cx);
        p.layout(&self.text, &self.prefs, self.locale);
        self.panel = Some(p);
    }

    fn panel_changed(&mut self, cx: &mut Cx<Self>) {
        if let Some(p) = self.panel.as_mut() {
            p.layout(&self.text, &self.prefs, self.locale);
            cx.mark(p.id);
        }
    }

    fn setting(&mut self, cx: &mut Cx<Self>, hit: Hit) {
        match hit {
            Hit::Enabled => {
                self.prefs.enabled = Some(!self.prefs.is_enabled());
                if self.prefs.is_enabled() {
                    self.fetch_dictionary();
                } else {
                    self.close();
                }
            }
            Hit::Suggestions => self.prefs.suggestions = !self.prefs.suggestions,
            Hit::Autocorrect => self.prefs.autocorrect = !self.prefs.autocorrect,
            Hit::Layout(code) => {
                let on = self.prefs.enabled_layouts(self.locale).iter().any(|c| c == code);
                self.prefs.use_layout(code, !on, self.locale);
            }
            Hit::Download(code) => self.engine.download(code),
            Hit::Delete(code) => {
                store().remove(code);
                if !self.prefs.auto_downloaded.iter().any(|l| l == code) {
                    self.prefs.auto_downloaded.push(code.to_string());
                }
            }
        }
        self.prefs.save();
        self.tell_bar();
        self.set_layout();
        if self.shown() {
            self.sync_field();
            self.refresh(cx);
            self.word_changed(cx);
        }
        self.panel_changed(cx);
    }

    // ---------- the pointer ----------

    fn press(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        let Some(i) = keys::at(&self.keys, x, y) else { return };
        let k = self.keys[i].k;
        if matches!(k, K::Slot(s) if self.typist.strip().0[s].is_empty()) {
            return;
        }
        let now = Instant::now();
        if let Some((old, _)) = self.lit.replace((i, now + LIT)) {
            self.mark_key(cx, old);
        }
        self.mark_key(cx, i);
        let on_release = !keys::accents(self.layout, k, self.symbols, self.shift).is_empty();
        let repeat = (k == K::Backspace).then(|| now + REPEAT_DELAY);
        self.held = Some(Held { key: i, since: now, on_release, repeat });
        if !on_release {
            self.act(cx, k);
        }
    }

    fn release(&mut self, cx: &mut Cx<Self>) {
        let Some(h) = self.held.take() else { return };
        self.mark_key(cx, h.key);
        if let Some(v) = self.accents.take() {
            if let Some(id) = self.bar {
                cx.mark_area(id, v.area());
            }
            if let Some(s) = v.chosen() {
                self.type_text(cx, s);
            }
        } else if h.on_release {
            if let Some(k) = self.keys.get(h.key).map(|k| k.k) {
                self.act(cx, k);
            }
        }
    }

    /// The timers of a held key: accents after a while, Backspace again.
    fn hold(&mut self, cx: &mut Cx<Self>, now: Instant) {
        let Some(h) = self.held.as_mut() else { return };
        if h.on_release && self.accents.is_none() && now >= h.since + LONG_PRESS {
            let key = &self.keys[h.key];
            let v = Variants::open(&self.text, key.r, self.sizes.w, keys::accents(self.layout, key.k, self.symbols, self.shift));
            if let Some(id) = self.bar {
                cx.mark_area(id, v.area());
            }
            self.accents = Some(v);
        } else if h.repeat.is_some_and(|at| now >= at) {
            h.repeat = Some(now + REPEAT_EVERY);
            self.act(cx, K::Backspace);
        }
    }

    fn bar_pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if self.closing {
            return;
        }
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                if let Some(v) = self.accents.as_mut() {
                    if v.slide(x, y) {
                        cx.mark_area(id, v.area());
                    }
                    return;
                }
                let at = keys::at(&self.keys, x, y);
                // Sliding off Backspace stops it.
                if self.held.as_ref().is_some_and(|h| h.repeat.is_some() && at != Some(h.key)) {
                    self.release(cx);
                }
                self.fx.hover(at);
            }
            Pointer::Leave => {
                self.fx.hover(None);
                if let Some(h) = self.held.take() {
                    self.mark_key(cx, h.key);
                }
                if let Some(v) = self.accents.take() {
                    cx.mark_area(id, v.area());
                }
                self.lose_track(cx);
            }
            Pointer::Press { button: BTN_LEFT, x, y } => self.press(cx, x, y),
            Pointer::Release { button: BTN_LEFT, .. } => self.release(cx),
            _ => {}
        }
    }

    fn paint_bar(&mut self, cv: &mut Canvas) {
        let th = theme::current();
        let (w, h) = (cv.width() as f32, cv.height() as f32);
        let radius = if self.sizes.full { 0.0 } else { th.num("style.radius").round() };
        // The bottom corners are below the edge: the body goes on under it.
        let body: R = (0.0, 0.0, w, h + radius);
        glass::set_origin(Some((((self.screen.0 as f32 - w) / 2.0).round(), self.screen.1 as f32 - h)));
        glass::fill(cv, glass::Kind::Panel, body, radius, th.color("palette.panel"));
        glass::set_origin(None);
        fill_ring(cv, (0.0, 0.0, w, h + radius + 2.0, radius), (1.0, 1.0, w - 2.0, h + radius, (radius - 1.0).max(0.0)), th.color("style.edge"));

        let (slots, fix) = self.typist.strip();
        let words = slots.iter().any(|w| !w.is_empty());
        let size = self.sizes.text;
        for (i, k) in self.keys.iter().enumerate() {
            let hover = self.fx.get(i);
            let down = self.lit.is_some_and(|(l, _)| l == i) || self.held.as_ref().is_some_and(|h| h.key == i) || (k.k == K::Shift && self.shift);
            let c = match k.k {
                K::Slot(s) => {
                    let slot = Slot { word: slots[s], best: s == 1, fix: s == 1 && fix, line: words && s > 0 };
                    keypad::slot(cv, &mut self.text, k.r, &slot, hover, down);
                    continue;
                }
                K::Tool(_) => Cap::icon(&k.label, Look::Bare, 16.0),
                _ if k.is_icon() => Cap::icon(&k.label, Look::Function, 18.0),
                K::Lang | K::Symbols => Cap { label: &k.label, icon: "", look: Look::Function, size: 12.0 },
                K::Enter => Cap { label: &k.label, icon: "", look: Look::Ink, size: 18.0 },
                _ => Cap::letter(&k.label, if self.layout.rtl { size + 4.0 } else { size }),
            };
            keypad::cap(cv, &mut self.text, k.r, &c, hover, down);
        }
        if let Some(v) = &self.accents {
            v.paint(cv, &mut self.text);
        }
    }
}

/// The exclusive zone that keeps `h` px free whatever the margin is: the
/// compositor adds the two, so sliding never makes the windows move twice.
fn zone(h: i32, margin: i32) -> i32 {
    h - margin
}

/// The workspace that takes the windows of a removed one: the one before it,
/// else the one after.
fn neighbour(list: &[sway::Workspace]) -> Option<String> {
    let i = list.iter().position(|w| w.focused)?;
    let to = if i > 0 { list.get(i - 1) } else { list.get(1) };
    to.map(|w| w.name.clone())
}

impl App for Keyboard {
    fn paint(&mut self, id: Id, cv: &mut Canvas) {
        if self.bar == Some(id) {
            self.paint_bar(cv);
        } else if let Some(p) = &self.panel {
            p.paint(cv, &mut self.text);
        }
    }

    fn configured(&mut self, cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {
        if let Some(p) = self.panel.as_mut().filter(|p| p.id == id) {
            p.resize(w, h);
            p.layout(&self.text, &self.prefs, self.locale);
            cx.mark(id);
        }
    }

    fn closed(&mut self, _cx: &mut Cx<Self>, id: Id) {
        if self.bar == Some(id) {
            // The output went away.
            self.bar = None;
            self.closing = false;
            self.pinned = false;
            self.held = None;
            self.ipc = None;
            self.tell_bar();
        }
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, id: Id) {
        if self.panel.as_ref().is_some_and(|p| p.id == id) {
            self.panel = None;
            cx.destroy(id);
        }
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if self.bar == Some(id) {
            self.bar_pointer(cx, id, ev);
        } else if let Some(hit) = self.panel.as_mut().filter(|p| p.id == id).and_then(|p| p.pointer(cx, ev)) {
            self.setting(cx, hit);
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        match msg {
            "toggle" => self.toggle(cx),
            "open" => self.open(cx, true),
            "close" => self.close(),
            "settings" => self.open_panel(cx),
            "state" => self.tell_bar(),
            "forget" => self.engine.forget(),
            "reload" => {
                self.prefs = Prefs::load();
                self.set_layout();
                self.tell_bar();
                if self.shown() {
                    self.refresh(cx);
                }
                self.panel_changed(cx);
            }
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        if self.gone {
            return cx.quit();
        }
        let now = Instant::now();
        self.hold(cx, now);
        if let Some((i, _)) = self.lit.filter(|(_, at)| now >= *at) {
            self.lit = None;
            self.mark_key(cx, i);
        }
        if self.close_at.is_some_and(|at| now >= at) {
            self.close();
        }
        if let Some((_, tries)) = self.tell_again.filter(|t| now >= t.0) {
            self.tell(tries);
        }
        self.slide_to_place(cx);
        let running = self.fx.running();
        self.fx_running = !running.is_empty();
        for i in running {
            self.mark_key(cx, i);
        }
        if let Some(p) = self.panel.as_mut() {
            p.tick(cx);
        }
        let idle = self.bar.is_none() && self.panel.is_none() && !self.prefs.is_enabled() && !store().downloading();
        match (idle, self.leave_at) {
            (false, _) => self.leave_at = None,
            (true, None) => self.leave_at = Some(now + LEAVE_AFTER),
            (true, Some(at)) if now >= at => cx.quit(),
            _ => {}
        }
    }

    fn animating(&self, id: Id) -> bool {
        if self.bar == Some(id) {
            self.fx_running || self.slide.running()
        } else {
            self.panel.as_ref().is_some_and(|p| p.moving)
        }
    }

    fn wake_in(&self) -> Option<Duration> {
        let long = self.held.as_ref().filter(|h| h.on_release && self.accents.is_none()).map(|h| h.since + LONG_PRESS);
        let repeat = self.held.as_ref().and_then(|h| h.repeat);
        let lit = self.lit.map(|l| l.1);
        let tell = self.tell_again.map(|t| t.0);
        [long, repeat, lit, tell, self.close_at, self.leave_at].into_iter().flatten().min().map(|at| at.saturating_duration_since(Instant::now()) + Duration::from_millis(1))
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        let mut v = vec![self.typer.fd(), self.engine.fd()];
        v.extend(self.ipc.as_ref().map(|i| i.events.as_fd()));
        v
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, index: usize) {
        match index {
            0 => match self.typer.dispatch() {
                Ok(true) => self.field_event(cx),
                Ok(false) => {}
                Err(e) => {
                    eprintln!("{APP}: cannot type any more: {e}");
                    self.gone = true;
                }
            },
            1 => {
                let (answer, downloaded) = self.engine.ready();
                if let Some(s) = answer {
                    self.typist.suggested(s);
                    self.mark_strip(cx);
                }
                if downloaded {
                    self.dictionaries_changed(cx);
                }
            }
            _ => {
                let Some(ipc) = self.ipc.as_mut() else { return };
                let mut moved = false;
                let alive = ipc.drain_each(|_, body| moved |= sway::window_event(body).is_some_and(|(change, _)| change == "focus"));
                if !alive {
                    self.ipc = None;
                } else if moved && self.shown() {
                    // Another window: another caret.
                    self.lose_track(cx);
                    self.raise();
                }
            }
        }
    }
}

fn main() {
    let arg = std::env::args().nth(1);
    let command = match arg.as_deref() {
        None => "toggle",
        Some("--daemon") => "",
        Some(c @ ("toggle" | "open" | "close" | "settings" | "forget")) => c,
        Some(_) => {
            eprintln!("usage: {APP} [toggle|open|close|settings|forget|--daemon]");
            std::process::exit(2);
        }
    };
    if bus::send(APP, if command.is_empty() { "state" } else { command }) || command == "close" {
        return;
    }
    if command == "forget" {
        lite_keyboard_core::learned::Learned::new(lite_keyboard_core::data_dir().join("learned")).forget();
        return;
    }
    let prefs = Prefs::load();
    if command.is_empty() && !prefs.is_enabled() {
        return;
    }
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    lite_ui::chrome::load_strings();
    let locale = i18n::language();
    let layout = prefs.current(locale);
    let Some(typer) = Typer::connect(&layouts::characters(layout)) else {
        eprintln!("{APP}: the compositor has no virtual keyboard (zwp_virtual_keyboard_v1)");
        std::process::exit(1);
    };
    let engine = match Engine::start() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("{APP}: {e}");
            std::process::exit(1);
        }
    };
    app::run(APP, |cx: &mut Cx<Keyboard>| {
        let mut kb = Keyboard {
            text: Text::new(),
            prefs,
            locale,
            layout,
            activations: typer.activations(),
            typer,
            gone: false,
            engine,
            typist: Typist::default(),
            asked: String::new(),
            ipc: None,
            lift: Lift::default(),
            bar: None,
            sizes: Sizes::of(1280, 800),
            screen: (1280, 800),
            strip: false,
            keys: Vec::new(),
            shift: false,
            symbols: false,
            pinned: false,
            closing: false,
            slide: Anim::new(1.0),
            margin: 0,
            held: None,
            lit: None,
            accents: None,
            fx: Fades::default(),
            fx_running: false,
            close_at: None,
            leave_at: None,
            tell_again: None,
            panel: None,
        };
        match command {
            "" => {
                kb.fetch_dictionary();
                kb.tell_bar();
            }
            "settings" => kb.open_panel(cx),
            _ => kb.open(cx, true),
        }
        kb
    });
    bus::send(bus::BAR, "keyboard off");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws(focused: usize, n: usize) -> Vec<sway::Workspace> {
        (0..n).map(|i| sway::Workspace { num: i as i32 + 1, name: (i + 1).to_string(), focused: i == focused, visible: i == focused, urgent: false, windows: true }).collect()
    }

    #[test]
    fn a_removed_workspace_gives_its_windows_to_the_one_before() {
        assert_eq!(neighbour(&ws(1, 3)).as_deref(), Some("1"));
        assert_eq!(neighbour(&ws(0, 3)).as_deref(), Some("2"));
        assert_eq!(neighbour(&ws(0, 1)), None, "the last one stays");
    }

    #[test]
    fn the_free_space_is_the_same_all_along_the_slide() {
        for m in [-270, -100, 0] {
            assert_eq!(zone(270, m) + m, 270);
        }
    }
}
