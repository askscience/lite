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

/// How many steps a slide has.
fn builds(me: &Impress, i: usize) -> usize {
    let s = &me.d.st.slides[i];
    if let Some(m) = &s.more {
        return m.builds.len();
    }
    let b = &s.base;
    if b.reveal != "bullets" {
        return 0;
    }
    match b.layout.as_str() {
        "content" => b.bullets.len(),
        "two-column" => b.columns.iter().map(Vec::len).sum(),
        _ => 0,
    }
}

/// The step a slide begins with: a list made here shows its first line at once, another
/// program's slide only what no click brings in.
fn first(me: &Impress, i: usize) -> usize {
    usize::from(me.d.st.slides[i].more.is_none() && builds(me, i) > 0)
}

/// The next slide that is not hidden, from `i` on.
fn next(me: &Impress, i: usize, forward: bool) -> Option<usize> {
    let shown = |i: &usize| me.d.st.slides[*i].more.as_ref().is_none_or(|m| !m.hidden);
    if forward { (i..me.d.st.slides.len()).find(shown) } else { (0..i).rev().find(shown) }
}

pub fn start(me: &mut Impress, cx: &mut Cx<Impress>, slide: usize) {
    crate::input::commit(me, cx);
    let full = cx.is_fullscreen(me.sh.id);
    // From the start: the first that shows. The one on the stage always does.
    let slide = if slide == 0 { next(me, 0, true).unwrap_or(0) } else { slide };
    let step = first(me, slide);
    crate::face::on_slide(me, slide);
    me.show = Some(Present { slide, step, now: None, was: None, go: Anim::new(1.0), kind: String::new(), full });
    cx.set_window_controls(me.sh.id, None);
    if !full {
        cx.set_fullscreen(me.sh.id, true);
    }
    cx.mark(me.sh.id);
}

pub fn stop(me: &mut Impress, cx: &mut Cx<Impress>) {
    let Some(p) = me.show.take() else { return };
    if me.face.is_none() {
        cx.set_window_controls(me.sh.id, Some(lite_ui::top::CY));
    }
    if !p.full {
        cx.set_fullscreen(me.sh.id, false);
    }
    me.turn(cx, p.slide);
    me.relayout(cx);
}

fn on(me: &mut Impress, cx: &mut Cx<Impress>, forward: bool) {
    let Some(p) = &me.show else { return };
    let (slide, step) = (p.slide, p.step);
    let all = builds(me, slide);
    let (to, step) = if forward {
        if step < all {
            (slide, step + 1)
        } else if let Some(to) = next(me, slide + 1, true) {
            (to, first(me, to))
        } else {
            return stop(me, cx);
        }
    } else if step > first(me, slide) && me.d.st.slides[slide].more.is_some() {
        (slide, step - 1)
    } else if let Some(to) = next(me, slide, false) {
        (to, builds(me, to))
    } else {
        return;
    };
    let kind = if to > slide { me.d.st.slides[to].base.transition.clone() } else { "none".into() };
    crate::face::on_slide(me, to);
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

pub fn paint(me: &mut Impress, cv: &mut Canvas) {
    let (w, h) = (me.sh.w, me.sh.h);
    let r: R = me.d.st.room(w, h);
    let Some(mut p) = me.show.take() else { return };
    if p.now.is_none() {
        let s = cv.scale();
        if let Some(mut pm) = Pixmap::new((r.2 * s).round().max(1.0) as u32, (r.3 * s).round().max(1.0) as u32) {
            let mut c = Canvas::scaled(pm.as_mut(), 0, 0, r.2.ceil() as u32, r.3.ceil() as u32, s);
            let slide = &me.d.st.slides[p.slide];
            // What later clicks bring in.
            let waits: Option<Vec<_>> = slide.more.as_ref().map(|m| m.builds.iter().skip(p.step).flatten().copied().collect());
            let show = Show { bullets: (slide.more.is_none() && slide.base.reveal == "bullets").then_some(p.step), builds: waits.as_deref(), ..Default::default() };
            // The room sees a slide with its pictures or none: they are waited for here, and
            // those of the next one are made meanwhile.
            let later = me.stage.later.take();
            me.stage.paint(&mut c, &mut me.sh.text, &me.d.st, p.slide, &me.d.pictures, (0.0, 0.0, r.2, r.3), &show);
            me.stage.later = later;
            p.now = Some(pm);
        }
        if let (Some(i), Some(mut dot)) = (next(me, p.slide + 1, true), Pixmap::new(1, 1)) {
            let mut c = Canvas::scaled(dot.as_mut(), 0, 0, 1, 1, s);
            me.stage.paint(&mut c, &mut me.sh.text, &me.d.st, i, &me.d.pictures, (0.0, 0.0, r.2, r.3), &Show::default());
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
            let to = next(me, 0, true).unwrap_or(0);
            let step = first(me, to);
            if let Some(p) = &mut me.show {
                (p.slide, p.step) = (to, step);
                p.resized();
            }
            cx.mark(me.sh.id);
        }
        _ if k.text() == Some(' ') => on(me, cx, true),
        _ => {}
    }
}
