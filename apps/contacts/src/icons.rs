//! The icons lite-contacts draws, as small vector paths (named after LiteAura's
//! `ui/*` icon catalogue). Each one is rasterized once per size and color and
//! kept, so a repaint only copies pixels. Every icon is also an `IconFn`
//! (`icons::star`), the shape lite-ui's toolbars and buttons take.

use std::cell::RefCell;
use std::collections::HashMap;
use std::f32::consts::PI;

use lite_ui::canvas::{blend_pixmap_px, paint};
use lite_ui::tiny_skia::{Color, LineCap, LineJoin, PathBuilder, Pixmap, Stroke, Transform};
use lite_ui::Canvas;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Icon {
    Search,
    Plus,
    Check,
    Close,
    Back,
    Star,
    User,
    Trash,
    Pencil,
    Download,
    Upload,
    Calendar,
    Layers,
    Gear,
    SelectAll,
    Link,
    Copy,
    Image,
    Refresh,
    Network,
    ChevronDown,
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

macro_rules! icon_fns {
    ($($name:ident => $icon:ident),* $(,)?) => {
        $(
            #[allow(dead_code)]
            pub fn $name(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
                draw(cv, Icon::$icon, cx, cy, s, color)
            }
        )*
    };
}

icon_fns! {
    search => Search, plus => Plus, check => Check, close => Close, back => Back, star => Star,
    user => User, trash => Trash, pencil => Pencil, download => Download, upload => Upload,
    calendar => Calendar, layers => Layers, gear => Gear, select_all => SelectAll, link => Link,
    copy => Copy, image => Image, refresh => Refresh, network => Network, chevron_down => ChevronDown,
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

/// An arrow along the vertical through `cx`, from `y0` to `y1` (head at `y1`).
fn arrow(pb: &mut PathBuilder, cx: f32, y0: f32, y1: f32, head: f32) {
    let dir = if y1 > y0 { 1.0 } else { -1.0 };
    pb.move_to(cx, y0);
    pb.line_to(cx, y1);
    pb.move_to(cx - head, y1 - dir * head);
    pb.line_to(cx, y1);
    pb.line_to(cx + head, y1 - dir * head);
}

fn render(cv: &mut Canvas, icon: Icon, cx: f32, cy: f32, s: f32, color: Color) {
    let lw = (s * 0.09).max(1.2);
    let mut pb = PathBuilder::new();
    match icon {
        Icon::Check => return lite_ui::icons::check(cv, cx, cy, s, color),
        Icon::Plus => return lite_ui::icons::plus(cv, cx, cy, s, color),
        Icon::Close => return lite_ui::icons::close(cv, cx, cy, s, color),
        Icon::Back => return lite_ui::icons::back(cv, cx, cy, s, color),
        Icon::Copy => return lite_ui::icons::copy(cv, cx, cy, s, color),
        Icon::Refresh => return lite_ui::icons::reload(cv, cx, cy, s, color),
        Icon::Gear => {
            // lite-ui's gear needs the color under it for its hole: draw a ring instead.
            let (ro, ri) = (s * 0.36, s * 0.27);
            for i in 0..16 {
                let a = i as f32 * PI / 8.0 + PI / 16.0;
                let r = if i % 2 == 0 { ro } else { ri };
                let a2 = a + PI / 8.0;
                let (x0, y0) = (cx + r * (a - PI / 16.0).cos(), cy + r * (a - PI / 16.0).sin());
                let (x1, y1) = (cx + r * (a2 - PI / 16.0).cos(), cy + r * (a2 - PI / 16.0).sin());
                if i == 0 {
                    pb.move_to(x0, y0);
                } else {
                    pb.line_to(x0, y0);
                }
                pb.line_to(x1, y1);
            }
            pb.close();
            circle(&mut pb, cx, cy, s * 0.11);
        }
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
        Icon::User => {
            circle(&mut pb, cx, cy - s * 0.13, s * 0.15);
            arc(&mut pb, cx, cy + s * 0.36, s * 0.3, PI * 1.1, PI * 1.9, true);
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
        Icon::Download | Icon::Upload => {
            // A tray with an arrow going into it (download) or out of it (upload).
            let (top, bottom) = (cy - s * 0.34, cy + s * 0.08);
            if icon == Icon::Download {
                arrow(&mut pb, cx, top, bottom, s * 0.15);
            } else {
                arrow(&mut pb, cx, bottom, top, s * 0.15);
            }
            pb.move_to(cx - s * 0.34, cy + s * 0.08);
            pb.line_to(cx - s * 0.34, cy + s * 0.32);
            pb.line_to(cx + s * 0.34, cy + s * 0.32);
            pb.line_to(cx + s * 0.34, cy + s * 0.08);
        }
        Icon::Layers => {
            // Two stacked diamonds.
            let (w, h) = (s * 0.38, s * 0.17);
            pb.move_to(cx, cy - s * 0.1 - h);
            pb.line_to(cx + w, cy - s * 0.1);
            pb.line_to(cx, cy - s * 0.1 + h);
            pb.line_to(cx - w, cy - s * 0.1);
            pb.close();
            pb.move_to(cx - w, cy + s * 0.08);
            pb.line_to(cx, cy + s * 0.08 + h);
            pb.line_to(cx + w, cy + s * 0.08);
        }
        Icon::SelectAll => {
            // A checked box over the corner of another.
            rrect(&mut pb, cx - s * 0.26, cy - s * 0.26, s * 0.52, s * 0.52, s * 0.08);
            pb.move_to(cx - s * 0.12, cy);
            pb.line_to(cx - s * 0.02, cy + s * 0.1);
            pb.line_to(cx + s * 0.14, cy - s * 0.08);
            pb.move_to(cx - s * 0.38, cy - s * 0.1);
            pb.line_to(cx - s * 0.38, cy + s * 0.38);
            pb.line_to(cx + s * 0.1, cy + s * 0.38);
        }
        Icon::Link => {
            // Two links of a chain.
            for (dx, dy) in [(-0.11, 0.11), (0.11, -0.11)] {
                let (x, y) = (cx + dx * s, cy + dy * s);
                let a = -PI / 4.0;
                let (ux, uy) = (a.cos(), a.sin());
                let (l, r) = (s * 0.16, s * 0.1);
                arc(&mut pb, x + ux * l, y + uy * l, r, a - PI / 2.0, a + PI / 2.0, true);
                arc(&mut pb, x - ux * l, y - uy * l, r, a + PI / 2.0, a + 1.5 * PI, false);
                pb.close();
            }
        }
        Icon::Image => {
            let (w, h) = (s * 0.72, s * 0.56);
            rrect(&mut pb, cx - w / 2.0, cy - h / 2.0, w, h, s * 0.07);
            pb.move_to(cx - w / 2.0 + s * 0.04, cy + h / 2.0 - s * 0.06);
            pb.line_to(cx - s * 0.08, cy - s * 0.02);
            pb.line_to(cx + s * 0.06, cy + s * 0.12);
            pb.line_to(cx + s * 0.14, cy + s * 0.04);
            pb.line_to(cx + w / 2.0 - s * 0.04, cy + h / 2.0 - s * 0.06);
            circle(&mut pb, cx + s * 0.16, cy - s * 0.1, s * 0.05);
        }
        Icon::Network => {
            // A globe.
            circle(&mut pb, cx, cy, s * 0.34);
            pb.move_to(cx - s * 0.34, cy);
            pb.line_to(cx + s * 0.34, cy);
            arc(&mut pb, cx + s * 0.3, cy, s * 0.42, PI * 0.72, PI * 1.28, true);
            arc(&mut pb, cx - s * 0.3, cy, s * 0.42, -PI * 0.28, PI * 0.28, true);
        }
        Icon::Search => {
            circle(&mut pb, cx - s * 0.06, cy - s * 0.06, s * 0.22);
            pb.move_to(cx + s * 0.1, cy + s * 0.1);
            pb.line_to(cx + s * 0.3, cy + s * 0.3);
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
