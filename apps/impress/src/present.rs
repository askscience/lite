//! Full screen: a slide at a time on black, transitions, bullets one by one, the
//! speaker's place in the deck. Each slide is drawn once into a picture the size of
//! the screen; a transition only moves or mixes two of them.

use std::time::Duration;

use lite_ui::anim::{Anim, Ease};
use lite_ui::app::{Cx, Pointer, BTN_LEFT, BTN_RIGHT};
use lite_ui::canvas::{fill_rect, Canvas};
use lite_ui::keys::code;
use lite_ui::pages;
use lite_ui::text::Weight;
use lite_ui::tiny_skia::{Color, Pixmap};
use lite_ui::{Key, R};
use lite_office::shell::HEADER;

use crate::stage::{self, Show};
use crate::Impress;

const TIME: Duration = Duration::from_millis(420);

pub struct Present {
    pub slide: usize,
    /// Bullets shown, when the slide builds them one by one.
    pub step: usize,
    now: Option<Pixmap>,
    was: Option<Pixmap>,
    go: Anim,
    kind: String,
    /// The window was full screen before.
    full: bool,
}

impl Present {
    pub fn running(&self) -> bool {
        self.go.running()
    }

    /// The screen has another size: the pictures are drawn again.
    pub fn resized(&mut self) {
        (self.now, self.was) = (None, None);
        self.go.set(1.0);
    }
}

fn builds(me: &Impress, i: usize) -> usize {
    let b = &me.d.st.slides[i].base;
    if b.reveal != "bullets" {
        return 0;
    }
    match b.layout.as_str() {
        "content" => b.bullets.len(),
        "two-column" => b.columns.iter().map(Vec::len).sum(),
        _ => 0,
    }
}

pub fn start(me: &mut Impress, cx: &mut Cx<Impress>, slide: usize) {
    crate::input::commit(me, cx);
    let full = cx.is_fullscreen(me.sh.id);
    let step = usize::from(builds(me, slide) > 0);
    me.show = Some(Present { slide, step, now: None, was: None, go: Anim::new(1.0), kind: String::new(), full });
    cx.set_window_controls(me.sh.id, None);
    if !full {
        cx.set_fullscreen(me.sh.id, true);
    }
    cx.mark(me.sh.id);
}

pub fn stop(me: &mut Impress, cx: &mut Cx<Impress>) {
    let Some(p) = me.show.take() else { return };
    cx.set_window_controls(me.sh.id, Some(HEADER / 2.0));
    if !p.full {
        cx.set_fullscreen(me.sh.id, false);
    }
    me.turn(cx, p.slide);
    me.relayout(cx);
}

fn on(me: &mut Impress, cx: &mut Cx<Impress>, forward: bool) {
    let n = me.d.st.slides.len();
    let Some(p) = &me.show else { return };
    let (slide, step) = (p.slide, p.step);
    let all = builds(me, slide);
    let (to, step) = if forward {
        if step < all {
            (slide, step + 1)
        } else if slide + 1 < n {
            (slide + 1, usize::from(builds(me, slide + 1) > 0))
        } else {
            return stop(me, cx);
        }
    } else if slide > 0 {
        (slide - 1, builds(me, slide - 1))
    } else {
        return;
    };
    let kind = if to > slide { me.d.st.slides[to].base.transition.clone() } else { "none".into() };
    let Some(p) = &mut me.show else { return };
    (p.slide, p.step) = (to, step);
    p.was = p.now.take();
    if to != slide && kind != "none" && p.was.is_some() {
        p.kind = kind;
        p.go.set(0.0);
        p.go.to(1.0, TIME, Ease::OutCubic);
    } else {
        p.was = None;
        p.go.set(1.0);
    }
    cx.mark(me.sh.id);
}

fn room(w: f32, h: f32) -> R {
    let k = (w / 16.0).min(h / 9.0);
    let (sw, sh) = ((k * 16.0).floor(), (k * 9.0).floor());
    (((w - sw) / 2.0).floor(), ((h - sh) / 2.0).floor(), sw, sh)
}

pub fn paint(me: &mut Impress, cv: &mut Canvas) {
    let (w, h) = (me.sh.w, me.sh.h);
    let r = room(w, h);
    let Some(mut p) = me.show.take() else { return };
    if p.now.is_none() {
        let s = cv.scale();
        if let Some(mut pm) = Pixmap::new((r.2 * s).round().max(1.0) as u32, (r.3 * s).round().max(1.0) as u32) {
            let mut c = Canvas::scaled(pm.as_mut(), 0, 0, r.2.ceil() as u32, r.3.ceil() as u32, s);
            let slide = &me.d.st.slides[p.slide];
            let show = Show { bullets: (slide.base.reveal == "bullets").then_some(p.step), ..Default::default() };
            me.stage.paint(&mut c, &mut me.sh.text, slide, &me.d.st.theme, &me.d.pictures, (0.0, 0.0, r.2, r.3), &show);
            p.now = Some(pm);
        }
    }
    fill_rect(cv, 0.0, 0.0, w, h, Color::BLACK);
    let t = p.go.value();
    match (&p.now, &p.was) {
        (Some(now), Some(was)) if t < 1.0 => stage::transition(cv, &p.kind, was, now, r, t),
        (Some(now), _) => pages::blit_scaled(cv, now.as_ref(), r, r),
        _ => {}
    }
    if r.1 > 18.0 || r.0 > 60.0 {
        let s = format!("{:02} / {:02}", p.slide + 1, me.d.st.slides.len());
        me.sh.text.draw_right(cv, &s, w - 12.0, h - 8.0, 11.0, Weight::Mono, Color::from_rgba8(150, 150, 156, 255));
    }
    me.show = Some(p);
}

pub fn tick(me: &mut Impress, cx: &mut Cx<Impress>) {
    let Some(p) = &mut me.show else { return };
    if p.go.running() {
        cx.mark(me.sh.id);
    } else if p.was.take().is_some() {
        // The last frame of the motion, then the old slide's picture goes.
        cx.mark(me.sh.id);
    }
}

pub fn pointer(me: &mut Impress, cx: &mut Cx<Impress>, ev: Pointer) {
    match ev {
        Pointer::Press { button: BTN_LEFT, .. } => on(me, cx, true),
        Pointer::Press { button: BTN_RIGHT, .. } => on(me, cx, false),
        Pointer::Scroll { dy } if dy.abs() > 4.0 => on(me, cx, dy > 0.0),
        _ => {}
    }
}

pub fn key(me: &mut Impress, cx: &mut Cx<Impress>, k: Key) {
    match k.code {
        code::ESC => stop(me, cx),
        code::RIGHT | code::DOWN | code::PAGE_DOWN | code::ENTER => on(me, cx, true),
        code::LEFT | code::UP | code::PAGE_UP | code::BACKSPACE => on(me, cx, false),
        code::HOME => {
            if let Some(p) = &mut me.show {
                (p.slide, p.step) = (0, 1);
                p.resized();
            }
            cx.mark(me.sh.id);
        }
        _ if k.text() == Some(' ') => on(me, cx, true),
        _ => {}
    }
}
