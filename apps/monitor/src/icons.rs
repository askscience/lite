//! The icons lite-monitor draws, as small vector paths (the names follow
//! LiteAura's `ui/*` and `hud/*` icon catalogue). Each one is rasterized once per
//! size and color and kept, so a repaint only copies pixels. Every icon is also
//! an `IconFn` (the functions at the end) for the controls that take one.

use std::cell::RefCell;
use std::collections::HashMap;
use std::f32::consts::PI;

use lite_ui::canvas::{blend_pixmap_px, fill_rect, paint};
use lite_ui::tiny_skia::{Color, LineCap, LineJoin, PathBuilder, Pixmap, Stroke, Transform};
use lite_ui::Canvas;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Icon {
    Monitor,
    List,
    Layers,
    Pause,
    Play,
    Refresh,
    Stop,
    Close,
    Warning,
    Drive,
    Burn,
    Network,
    /// A battery filled to 0..=4 quarters.
    Battery(u8),
    BatteryCharging,
    Search,
}

type CacheKey = (Icon, u32, [u8; 4]);

thread_local! {
    static CACHE: RefCell<HashMap<CacheKey, Pixmap>> = RefCell::new(HashMap::new());
}

/// Forgets every rasterized icon (the theme changed).
pub fn clear() {
    CACHE.with(|c| c.borrow_mut().clear());
}

/// Draws `icon` in a square of side `s` centered on (cx, cy).
pub fn draw(cv: &mut Canvas, icon: Icon, cx: f32, cy: f32, s: f32, color: Color) {
    let n = (s.ceil() as u32 + 4).max(4);
    let (x, y) = ((cx - n as f32 / 2.0).round() as i32, (cy - n as f32 / 2.0).round() as i32);
    if !cv.visible(x as f32, y as f32, n as f32, n as f32) {
        return;
    }
    let c = color.to_color_u8();
    let key = (icon, (s * 4.0).round() as u32, [c.red(), c.green(), c.blue(), c.alpha()]);
    CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if !cache.contains_key(&key) {
            if cache.len() > 200 {
                cache.clear();
            }
            let Some(mut pm) = Pixmap::new(n, n) else { return };
            {
                let mut c = Canvas::new(pm.as_mut(), 0, 0, n, n);
                let h = n as f32 / 2.0;
                render(&mut c, icon, h, h, s, color);
            }
            cache.insert(key, pm);
        }
        if let Some(pm) = cache.get(&key) {
            blend_pixmap_px(cv, pm.as_ref(), 0, 0, n, n, x, y);
        }
    });
}

fn stroke(cv: &mut Canvas, pb: PathBuilder, width: f32, color: Color) {
    if let Some(path) = pb.finish() {
        let st = Stroke { width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() };
        cv.stroke_path(&path, &paint(color), &st, Transform::identity(), None);
    }
}

fn fill(cv: &mut Canvas, pb: PathBuilder, color: Color) {
    if let Some(path) = pb.finish() {
        cv.fill_path(&path, &paint(color), lite_ui::tiny_skia::FillRule::Winding, Transform::identity(), None);
    }
}

fn rrect(pb: &mut PathBuilder, x: f32, y: f32, w: f32, h: f32, r: f32) {
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
}

/// An arc (radians, y down) as cubic segments of at most 90 degrees.
fn arc(pb: &mut PathBuilder, cx: f32, cy: f32, r: f32, a0: f32, a1: f32, start: bool) {
    let n = ((a1 - a0).abs() / (PI / 2.0)).ceil().max(1.0) as usize;
    let step = (a1 - a0) / n as f32;
    let (x0, y0) = (cx + r * a0.cos(), cy + r * a0.sin());
    if start {
        pb.move_to(x0, y0);
    } else {
        pb.line_to(x0, y0);
    }
    let k = 4.0 / 3.0 * (step / 4.0).tan();
    for i in 0..n {
        let a = a0 + step * i as f32;
        let b = a + step;
        let (p0x, p0y) = (cx + r * a.cos(), cy + r * a.sin());
        let (p3x, p3y) = (cx + r * b.cos(), cy + r * b.sin());
        pb.cubic_to(p0x - k * r * a.sin(), p0y + k * r * a.cos(), p3x + k * r * b.sin(), p3y - k * r * b.cos(), p3x, p3y);
    }
}

fn render(cv: &mut Canvas, icon: Icon, cx: f32, cy: f32, s: f32, color: Color) {
    let lw = (s * 0.09).max(1.2);
    let mut pb = PathBuilder::new();
    match icon {
        Icon::Close => return lite_ui::icons::close(cv, cx, cy, s, color),
        Icon::Refresh => return lite_ui::icons::reload(cv, cx, cy, s, color),
        Icon::Stop => {
            let d = s * 0.5;
            rrect(&mut pb, cx - d / 2.0, cy - d / 2.0, d, d, s * 0.08);
        }
        Icon::Monitor => {
            let (w, h) = (s * 0.76, s * 0.5);
            rrect(&mut pb, cx - w / 2.0, cy - s * 0.32, w, h, s * 0.07);
            pb.move_to(cx, cy + s * 0.18);
            pb.line_to(cx, cy + s * 0.32);
            pb.move_to(cx - s * 0.18, cy + s * 0.34);
            pb.line_to(cx + s * 0.18, cy + s * 0.34);
        }
        Icon::List => {
            for dy in [-0.22, 0.0, 0.22] {
                pb.move_to(cx - s * 0.12, cy + dy * s);
                pb.line_to(cx + s * 0.34, cy + dy * s);
            }
            stroke(cv, pb, lw, color);
            for dy in [-0.22, 0.0, 0.22] {
                lite_ui::canvas::fill_circle(cv, cx - s * 0.3, cy + dy * s, lw * 0.7, color);
            }
            return;
        }
        Icon::Layers => {
            // Three stacked diamonds, the top one closed.
            let (w, h) = (s * 0.38, s * 0.18);
            pb.move_to(cx, cy - s * 0.32);
            pb.line_to(cx + w, cy - s * 0.32 + h);
            pb.line_to(cx, cy - s * 0.32 + 2.0 * h);
            pb.line_to(cx - w, cy - s * 0.32 + h);
            pb.close();
            for dy in [0.14, 0.3] {
                let y = cy - s * 0.32 + h + dy * s;
                pb.move_to(cx - w, y);
                pb.line_to(cx, y + h);
                pb.line_to(cx + w, y);
            }
        }
        Icon::Pause => {
            for dx in [-0.13, 0.13] {
                let x = cx + dx * s;
                pb.move_to(x, cy - s * 0.26);
                pb.line_to(x, cy + s * 0.26);
            }
            return stroke(cv, pb, (s * 0.12).max(1.6), color);
        }
        Icon::Play => {
            pb.move_to(cx - s * 0.18, cy - s * 0.28);
            pb.line_to(cx + s * 0.28, cy);
            pb.line_to(cx - s * 0.18, cy + s * 0.28);
            pb.close();
            let mut f = PathBuilder::new();
            f.move_to(cx - s * 0.18, cy - s * 0.28);
            f.line_to(cx + s * 0.28, cy);
            f.line_to(cx - s * 0.18, cy + s * 0.28);
            f.close();
            fill(cv, f, color);
        }
        Icon::Warning => {
            pb.move_to(cx, cy - s * 0.34);
            pb.line_to(cx + s * 0.36, cy + s * 0.3);
            pb.line_to(cx - s * 0.36, cy + s * 0.3);
            pb.close();
            pb.move_to(cx, cy - s * 0.1);
            pb.line_to(cx, cy + s * 0.08);
            stroke(cv, pb, lw, color);
            lite_ui::canvas::fill_circle(cv, cx, cy + s * 0.18, lw * 0.6, color);
            return;
        }
        Icon::Drive => {
            let (w, h) = (s * 0.76, s * 0.4);
            rrect(&mut pb, cx - w / 2.0, cy - h / 2.0, w, h, s * 0.08);
            stroke(cv, pb, lw, color);
            lite_ui::canvas::fill_circle(cv, cx + w / 2.0 - s * 0.14, cy, lw * 0.75, color);
            return;
        }
        Icon::Burn => {
            // A thermometer: the bulb and the tube.
            let r = s * 0.13;
            let by = cy + s * 0.2;
            arc(&mut pb, cx, by, r, -PI * 0.3, PI * 1.3, true);
            pb.line_to(cx - s * 0.07, cy - s * 0.26);
            arc(&mut pb, cx, cy - s * 0.26, s * 0.07, PI, 2.0 * PI, false);
            pb.close();
            stroke(cv, pb, lw, color);
            lite_ui::canvas::fill_circle(cv, cx, by, r * 0.5, color);
            fill_rect(cv, (cx - lw * 0.5).round(), cy - s * 0.12, lw.round().max(1.0), s * 0.26, color);
            return;
        }
        Icon::Network => {
            // Down and up arrows.
            for (x, down) in [(cx - s * 0.14, true), (cx + s * 0.14, false)] {
                let (a, b) = if down { (cy - s * 0.3, cy + s * 0.3) } else { (cy + s * 0.3, cy - s * 0.3) };
                pb.move_to(x, a);
                pb.line_to(x, b);
                let d = if down { -1.0 } else { 1.0 };
                pb.move_to(x - s * 0.11, b + d * s * 0.11);
                pb.line_to(x, b);
                pb.line_to(x + s * 0.11, b + d * s * 0.11);
            }
        }
        Icon::Battery(level) => {
            let (w, h) = (s * 0.66, s * 0.38);
            let x = cx - w / 2.0 - s * 0.04;
            rrect(&mut pb, x, cy - h / 2.0, w, h, s * 0.07);
            stroke(cv, pb, lw, color);
            fill_rect(cv, x + w + lw * 0.5, cy - h * 0.2, s * 0.06, h * 0.4, color);
            let inner = w - lw * 2.0 - s * 0.06;
            let fw = (inner * level.min(4) as f32 / 4.0).round();
            if fw > 0.0 {
                fill_rect(cv, x + lw + s * 0.03, cy - h / 2.0 + lw + s * 0.03, fw, h - 2.0 * lw - s * 0.06, color);
            }
            return;
        }
        Icon::BatteryCharging => {
            let (w, h) = (s * 0.66, s * 0.38);
            let x = cx - w / 2.0 - s * 0.04;
            rrect(&mut pb, x, cy - h / 2.0, w, h, s * 0.07);
            stroke(cv, pb, lw, color);
            fill_rect(cv, x + w + lw * 0.5, cy - h * 0.2, s * 0.06, h * 0.4, color);
            let mut f = PathBuilder::new();
            f.move_to(cx + s * 0.02, cy - h * 0.42);
            f.line_to(cx - s * 0.12, cy + s * 0.02);
            f.line_to(cx - s * 0.01, cy + s * 0.02);
            f.line_to(cx - s * 0.06, cy + h * 0.42);
            f.line_to(cx + s * 0.1, cy - s * 0.03);
            f.line_to(cx - s * 0.01, cy - s * 0.03);
            f.close();
            return fill(cv, f, color);
        }
        Icon::Search => {
            pb.push_circle(cx - s * 0.06, cy - s * 0.06, s * 0.22);
            pb.move_to(cx + s * 0.1, cy + s * 0.1);
            pb.line_to(cx + s * 0.3, cy + s * 0.3);
        }
    }
    stroke(cv, pb, lw, color);
}

// The icons as `IconFn`s, for tabs, toolbars and empty states.

pub fn monitor(cv: &mut Canvas, cx: f32, cy: f32, s: f32, c: Color) {
    draw(cv, Icon::Monitor, cx, cy, s, c)
}
pub fn list(cv: &mut Canvas, cx: f32, cy: f32, s: f32, c: Color) {
    draw(cv, Icon::List, cx, cy, s, c)
}
pub fn layers(cv: &mut Canvas, cx: f32, cy: f32, s: f32, c: Color) {
    draw(cv, Icon::Layers, cx, cy, s, c)
}
pub fn pause(cv: &mut Canvas, cx: f32, cy: f32, s: f32, c: Color) {
    draw(cv, Icon::Pause, cx, cy, s, c)
}
pub fn play(cv: &mut Canvas, cx: f32, cy: f32, s: f32, c: Color) {
    draw(cv, Icon::Play, cx, cy, s, c)
}
pub fn refresh(cv: &mut Canvas, cx: f32, cy: f32, s: f32, c: Color) {
    draw(cv, Icon::Refresh, cx, cy, s, c)
}
pub fn stop(cv: &mut Canvas, cx: f32, cy: f32, s: f32, c: Color) {
    draw(cv, Icon::Stop, cx, cy, s, c)
}
pub fn close(cv: &mut Canvas, cx: f32, cy: f32, s: f32, c: Color) {
    draw(cv, Icon::Close, cx, cy, s, c)
}
pub fn search(cv: &mut Canvas, cx: f32, cy: f32, s: f32, c: Color) {
    draw(cv, Icon::Search, cx, cy, s, c)
}
