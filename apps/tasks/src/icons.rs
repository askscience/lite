//! The icons lite-tasks draws, as small vector paths (the names follow LiteAura's
//! `ui/*` icon catalogue). Each one is rasterized once per size and color and kept,
//! so a repaint only copies pixels.

use std::cell::RefCell;
use std::collections::HashMap;
use std::f32::consts::PI;

use lite_ui::canvas::{blend_pixmap_px, fill_circle, paint};
use lite_ui::tiny_skia::{Color, LineCap, LineJoin, PathBuilder, Pixmap, Stroke, Transform};
use lite_ui::Canvas;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Icon {
    Calendar,
    Forward,
    Warning,
    Check,
    List,
    Archive,
    Star,
    Home,
    User,
    Mail,
    Music,
    Car,
    Bulb,
    Repeat,
    Reminder,
    Doc,
    Trash,
    Pencil,
    FolderPlus,
    Search,
    Undo,
    Plus,
    Close,
    Back,
    ChevronRight,
    ChevronDown,
}

impl Icon {
    /// The icon for a list's catalogue name (`ui/star`), as LiteAura stores it.
    pub fn from_name(name: &str) -> Icon {
        match name {
            "ui/star" => Icon::Star,
            "ui/home" => Icon::Home,
            "ui/user" => Icon::User,
            "ui/mail" => Icon::Mail,
            "ui/music" => Icon::Music,
            "ui/car" => Icon::Car,
            "ui/brain" => Icon::Bulb,
            "ui/archive" => Icon::Archive,
            _ => Icon::List,
        }
    }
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
            if cache.len() > 300 {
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

/// A rounded rectangle outline.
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

fn circle(pb: &mut PathBuilder, cx: f32, cy: f32, r: f32) {
    arc(pb, cx, cy, r, 0.0, 2.0 * PI, true);
    pb.close();
}

fn render(cv: &mut Canvas, icon: Icon, cx: f32, cy: f32, s: f32, color: Color) {
    let lw = (s * 0.09).max(1.2);
    let mut pb = PathBuilder::new();
    match icon {
        Icon::Check => return lite_ui::icons::check(cv, cx, cy, s, color),
        Icon::Plus => return lite_ui::icons::plus(cv, cx, cy, s, color),
        Icon::Close => return lite_ui::icons::close(cv, cx, cy, s, color),
        Icon::Back => return lite_ui::icons::back(cv, cx, cy, s, color),
        Icon::Reminder => return lite_ui::icons::history(cv, cx, cy, s, color),
        Icon::Calendar => {
            let (w, h) = (s * 0.7, s * 0.62);
            rrect(&mut pb, cx - w / 2.0, cy - h / 2.0 + s * 0.04, w, h, s * 0.08);
            pb.move_to(cx - w / 2.0, cy - s * 0.1);
            pb.line_to(cx + w / 2.0, cy - s * 0.1);
            for dx in [-0.18, 0.18] {
                pb.move_to(cx + dx * s, cy - h / 2.0 - s * 0.06);
                pb.line_to(cx + dx * s, cy - h / 2.0 + s * 0.1);
            }
        }
        Icon::Forward => {
            pb.move_to(cx - s * 0.3, cy);
            pb.line_to(cx + s * 0.3, cy);
            pb.move_to(cx + s * 0.08, cy - s * 0.22);
            pb.line_to(cx + s * 0.3, cy);
            pb.line_to(cx + s * 0.08, cy + s * 0.22);
        }
        Icon::Warning => {
            pb.move_to(cx, cy - s * 0.34);
            pb.line_to(cx + s * 0.36, cy + s * 0.3);
            pb.line_to(cx - s * 0.36, cy + s * 0.3);
            pb.close();
            pb.move_to(cx, cy - s * 0.1);
            pb.line_to(cx, cy + s * 0.08);
            stroke(cv, pb, lw, color);
            fill_circle(cv, cx, cy + s * 0.18, lw * 0.6, color);
            return;
        }
        Icon::List => {
            for dy in [-0.22, 0.0, 0.22] {
                pb.move_to(cx - s * 0.12, cy + dy * s);
                pb.line_to(cx + s * 0.34, cy + dy * s);
            }
            stroke(cv, pb, lw, color);
            for dy in [-0.22, 0.0, 0.22] {
                fill_circle(cv, cx - s * 0.3, cy + dy * s, lw * 0.7, color);
            }
            return;
        }
        Icon::Archive => {
            // An inbox tray.
            let (w, h) = (s * 0.72, s * 0.56);
            let (l, t) = (cx - w / 2.0, cy - h / 2.0);
            pb.move_to(l + s * 0.1, t);
            pb.line_to(l + w - s * 0.1, t);
            pb.line_to(l + w, t + h * 0.55);
            pb.line_to(l + w, t + h);
            pb.line_to(l, t + h);
            pb.line_to(l, t + h * 0.55);
            pb.close();
            pb.move_to(l, t + h * 0.55);
            pb.line_to(l + w * 0.3, t + h * 0.55);
            pb.line_to(l + w * 0.38, t + h * 0.75);
            pb.line_to(l + w * 0.62, t + h * 0.75);
            pb.line_to(l + w * 0.7, t + h * 0.55);
            pb.line_to(l + w, t + h * 0.55);
        }
        Icon::Star => {
            let (ro, ri) = (s * 0.4, s * 0.17);
            for i in 0..10 {
                let a = -PI / 2.0 + i as f32 * PI / 5.0;
                let r = if i % 2 == 0 { ro } else { ri };
                let (x, y) = (cx + r * a.cos(), cy + s * 0.03 + r * a.sin());
                if i == 0 {
                    pb.move_to(x, y);
                } else {
                    pb.line_to(x, y);
                }
            }
            pb.close();
        }
        Icon::Home => {
            pb.move_to(cx - s * 0.36, cy - s * 0.02);
            pb.line_to(cx, cy - s * 0.34);
            pb.line_to(cx + s * 0.36, cy - s * 0.02);
            pb.move_to(cx - s * 0.26, cy - s * 0.1);
            pb.line_to(cx - s * 0.26, cy + s * 0.32);
            pb.line_to(cx + s * 0.26, cy + s * 0.32);
            pb.line_to(cx + s * 0.26, cy - s * 0.1);
            pb.move_to(cx - s * 0.07, cy + s * 0.32);
            pb.line_to(cx - s * 0.07, cy + s * 0.1);
            pb.line_to(cx + s * 0.07, cy + s * 0.1);
            pb.line_to(cx + s * 0.07, cy + s * 0.32);
        }
        Icon::User => {
            circle(&mut pb, cx, cy - s * 0.13, s * 0.15);
            arc(&mut pb, cx, cy + s * 0.36, s * 0.3, PI * 1.1, PI * 1.9, true);
        }
        Icon::Mail => {
            let (w, h) = (s * 0.74, s * 0.52);
            rrect(&mut pb, cx - w / 2.0, cy - h / 2.0, w, h, s * 0.06);
            pb.move_to(cx - w / 2.0 + s * 0.04, cy - h / 2.0 + s * 0.06);
            pb.line_to(cx, cy + s * 0.04);
            pb.line_to(cx + w / 2.0 - s * 0.04, cy - h / 2.0 + s * 0.06);
        }
        Icon::Music => {
            pb.move_to(cx - s * 0.08, cy + s * 0.22);
            pb.line_to(cx - s * 0.08, cy - s * 0.32);
            pb.line_to(cx + s * 0.28, cy - s * 0.38);
            pb.line_to(cx + s * 0.28, cy + s * 0.14);
            stroke(cv, pb, lw, color);
            fill_circle(cv, cx - s * 0.18, cy + s * 0.24, s * 0.11, color);
            fill_circle(cv, cx + s * 0.18, cy + s * 0.16, s * 0.11, color);
            return;
        }
        Icon::Car => {
            pb.move_to(cx - s * 0.38, cy + s * 0.14);
            pb.line_to(cx - s * 0.38, cy);
            pb.line_to(cx - s * 0.26, cy - s * 0.04);
            pb.line_to(cx - s * 0.16, cy - s * 0.24);
            pb.line_to(cx + s * 0.16, cy - s * 0.24);
            pb.line_to(cx + s * 0.26, cy - s * 0.04);
            pb.line_to(cx + s * 0.38, cy);
            pb.line_to(cx + s * 0.38, cy + s * 0.14);
            pb.close();
            stroke(cv, pb, lw, color);
            fill_circle(cv, cx - s * 0.2, cy + s * 0.18, s * 0.09, color);
            fill_circle(cv, cx + s * 0.2, cy + s * 0.18, s * 0.09, color);
            return;
        }
        Icon::Bulb => {
            arc(&mut pb, cx, cy - s * 0.08, s * 0.24, PI * 0.75, PI * 2.25, true);
            pb.line_to(cx + s * 0.1, cy + s * 0.2);
            pb.line_to(cx - s * 0.1, cy + s * 0.2);
            pb.close();
            pb.move_to(cx - s * 0.09, cy + s * 0.32);
            pb.line_to(cx + s * 0.09, cy + s * 0.32);
        }
        Icon::Repeat => {
            let r = s * 0.28;
            arc(&mut pb, cx, cy, r, PI * 1.15, PI * 1.85, true);
            arc(&mut pb, cx, cy, r, PI * 0.15, PI * 0.85, true);
            // Arrow heads at the ends of both arcs.
            for a in [PI * 1.85, PI * 0.85] {
                let (x, y) = (cx + r * a.cos(), cy + r * a.sin());
                let (tx, ty) = (-a.sin(), a.cos());
                let d = s * 0.12;
                pb.move_to(x - tx * d - ty * d * 0.8, y - ty * d + tx * d * 0.8);
                pb.line_to(x, y);
                pb.line_to(x - tx * d + ty * d * 0.8, y - ty * d - tx * d * 0.8);
            }
        }
        Icon::Doc => {
            let (w, h) = (s * 0.56, s * 0.72);
            let (l, t) = (cx - w / 2.0, cy - h / 2.0);
            pb.move_to(l, t);
            pb.line_to(l + w * 0.62, t);
            pb.line_to(l + w, t + h * 0.28);
            pb.line_to(l + w, t + h);
            pb.line_to(l, t + h);
            pb.close();
            for k in [0.5, 0.72] {
                pb.move_to(l + w * 0.2, t + h * k);
                pb.line_to(l + w * 0.8, t + h * k);
            }
        }
        Icon::Trash => {
            pb.move_to(cx - s * 0.34, cy - s * 0.22);
            pb.line_to(cx + s * 0.34, cy - s * 0.22);
            pb.move_to(cx - s * 0.1, cy - s * 0.22);
            pb.line_to(cx - s * 0.08, cy - s * 0.34);
            pb.line_to(cx + s * 0.08, cy - s * 0.34);
            pb.line_to(cx + s * 0.1, cy - s * 0.22);
            pb.move_to(cx - s * 0.25, cy - s * 0.22);
            pb.line_to(cx - s * 0.2, cy + s * 0.34);
            pb.line_to(cx + s * 0.2, cy + s * 0.34);
            pb.line_to(cx + s * 0.25, cy - s * 0.22);
            pb.move_to(cx - s * 0.07, cy - s * 0.08);
            pb.line_to(cx - s * 0.06, cy + s * 0.2);
            pb.move_to(cx + s * 0.07, cy - s * 0.08);
            pb.line_to(cx + s * 0.06, cy + s * 0.2);
        }
        Icon::Pencil => {
            pb.move_to(cx - s * 0.3, cy + s * 0.3);
            pb.line_to(cx - s * 0.26, cy + s * 0.12);
            pb.line_to(cx + s * 0.16, cy - s * 0.3);
            pb.line_to(cx + s * 0.3, cy - s * 0.16);
            pb.line_to(cx - s * 0.12, cy + s * 0.26);
            pb.close();
            pb.move_to(cx + s * 0.06, cy - s * 0.2);
            pb.line_to(cx + s * 0.2, cy - s * 0.06);
        }
        Icon::FolderPlus => {
            let (w, h) = (s * 0.76, s * 0.58);
            let (l, t) = (cx - w / 2.0, cy - h / 2.0);
            pb.move_to(l, t + h);
            pb.line_to(l, t);
            pb.line_to(l + w * 0.36, t);
            pb.line_to(l + w * 0.46, t + h * 0.16);
            pb.line_to(l + w, t + h * 0.16);
            pb.line_to(l + w, t + h);
            pb.close();
            pb.move_to(cx - s * 0.12, cy + s * 0.08);
            pb.line_to(cx + s * 0.12, cy + s * 0.08);
            pb.move_to(cx, cy - s * 0.04);
            pb.line_to(cx, cy + s * 0.2);
        }
        Icon::Search => {
            circle(&mut pb, cx - s * 0.06, cy - s * 0.06, s * 0.22);
            pb.move_to(cx + s * 0.1, cy + s * 0.1);
            pb.line_to(cx + s * 0.3, cy + s * 0.3);
        }
        Icon::Undo => {
            arc(&mut pb, cx + s * 0.02, cy + s * 0.04, s * 0.26, PI * 1.25, PI * 2.5, true);
            pb.move_to(cx - s * 0.32, cy - s * 0.26);
            pb.line_to(cx - s * 0.17, cy - s * 0.15);
            pb.line_to(cx - s * 0.06, cy - s * 0.32);
        }
        Icon::ChevronRight => {
            let d = s * 0.22;
            pb.move_to(cx - d * 0.6, cy - d * 1.4);
            pb.line_to(cx + d * 0.8, cy);
            pb.line_to(cx - d * 0.6, cy + d * 1.4);
        }
        Icon::ChevronDown => {
            let d = s * 0.22;
            pb.move_to(cx - d * 1.4, cy - d * 0.6);
            pb.line_to(cx, cy + d * 0.8);
            pb.line_to(cx + d * 1.4, cy - d * 0.6);
        }
    }
    stroke(cv, pb, lw, color);
}
