//! The icons lite-calendar draws: LiteAura's `ui/*` icons, the same SVG, rendered
//! with resvg once per size and color and kept, so a repaint only copies pixels.
//! Each one has the `IconFn` shape, for the controls that take an icon.

use std::cell::RefCell;

use lite_ui::canvas::blend_pixmap_px;
use lite_ui::resvg::{self, usvg};
use lite_ui::text::FxMap;
use lite_ui::tiny_skia::{Color, Pixmap, Transform};
use lite_ui::Canvas;

const GRID: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="currentColor"><path d="M 9.25,9 H 14.75 C 14.75,9 15,9 15,9.25 V 14.75 C 15,14.75 15,15 14.75,15 H 9.25 C 9.25,15 9,15.015 9,14.75 V 9.25 C 9,9.25 9,9 9.25,9 Z M 1.25,9 H 6.75 C 6.75,9 7,9 7,9.25 V 14.75 C 7,14.75 7,15 6.75,15 H 1.25 C 1.25,15 1,15.015 1,14.75 V 9.25 C 1,9.25 1,9 1.25,9 Z M 9.25,1 H 14.75 C 14.75,1 15,1 15,1.25 V 6.75 C 15,6.75 15,7 14.75,7 H 9.25 C 9.25,7 9,7.0154 9,6.75 V 1.25 C 9,1.25 9,1 9.25,1 Z M 1.25,1 H 6.75 C 6.75,1 7,1 7,1.25 V 6.75 C 7,6.75 7,7 6.75,7 H 1.25 C 1.25,7 1,7.0154 1,6.75 V 1.25 C 1,1.25 1,1 1.25,1 Z" /></svg>"#;
const ARRANGER: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="18" height="18" rx="2"/><path d="M3 8h18"/><path d="M3 13h18"/><rect x="6" y="9" width="6" height="3" rx="0.5"/><rect x="10" y="14" width="6" height="3" rx="0.5"/><path d="M15 4v16"/></svg>"#;
const CALENDAR: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="18" rx="2"/><line x1="3" y1="9" x2="21" y2="9"/><line x1="8" y1="2" x2="8" y2="6"/><line x1="16" y1="2" x2="16" y2="6"/><line x1="7" y1="13" x2="9" y2="13"/><line x1="11" y1="13" x2="13" y2="13"/><line x1="15" y1="13" x2="17" y2="13"/><line x1="7" y1="17" x2="9" y2="17"/><line x1="11" y1="17" x2="13" y2="17"/></svg>"#;
const LIST: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="currentColor"><path d="M 1.25,6 C 1,6 1,6.25 1,6.25 V 9.75 C 1,10 1.25,10 1.25,10 H 4.75 C 5,10 5,9.75 5,9.75 V 6.25 C 5,6 4.75,6 4.75,6 Z M 7,7 V 9 H 15 V 7 Z M 1.25,1 C 1,1 1,1.25 1,1.25 V 4.75 C 1,5 1.25,5 1.25,5 H 4.75 C 5,5 5,4.75 5,4.75 V 1.25 C 5,1 4.75,1 4.75,1 Z M 7,2 V 4 H 15 V 2 Z M 1.25,11 C 1,11 1,11.25 1,11.25 V 14.75 C 1,15 1.25,15 1.25,15 H 4.75 C 5,15 5,14.75 5,14.75 V 11.25 C 5,11 4.75,11 4.75,11 Z M 7,12 V 14 H 15 V 12 Z" /></svg>"#;
const PLUS: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M12 5v14M5 12h14"/></svg>"#;
const CHEVRON_LEFT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="currentColor"><path d="M 14,7 H 6 L 9.5,3.5 8,2 2,8 8,14 9.5,12.5 6,9 H 14 Z" /></svg>"#;
const CHEVRON_RIGHT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="currentColor"><path d="M 2,9 H 10 L 6.5,12.5 8,14 14,8 8,2 6.5,3.5 10,7 H 2 Z" /></svg>"#;
const HISTORY: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M3 12a9 9 0 1 0 3-6.7L3 8"/><path d="M3 4v4h4M12 7v5l3 2"/></svg>"#;
const LAYERS: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="m12 3 9 5-9 5-9-5z"/><path d="m3 13 9 5 9-5M3 17l9 5 9-5"/></svg>"#;
const CLOSE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="currentColor"><path d="M 5,4 C 4.4477,4 4,4.4477 4,5 4,5.2652 4.1055,5.5195 4.293,5.707 L 10.293,11.707 C 10.48,11.895 10.735,12 11,12 11.552,12 12,11.552 12,11 12,10.735 11.895,10.48 11.707,10.293 L 5.707,4.293 C 5.5195,4.1055 5.2652,4 5,4 Z" /><path d="M 5,12 C 4.4477,12 4,11.552 4,11 4,10.735 4.1055,10.48 4.293,10.293 L 10.293,4.293 C 10.48,4.105 10.735,4 11,4 11.552,4 12,4.448 12,5 12,5.265 11.895,5.52 11.707,5.707 L 5.707,11.707 C 5.5195,11.895 5.2652,12 5,12 Z" /></svg>"#;
const PENCIL: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M4 20h4L18.5 9.5a2.12 2.12 0 0 0-3-3L5 17z"/><path d="m13.5 6.5 4 4"/></svg>"#;
const TRASH: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 22 22" fill="currentColor"><path d="M 10,4 C 9,4 9,5 9,5 H 6 C 6,5 5,5 5,6 V 7 H 18 V 6 C 18,5 17,5 17,5 H 14 C 14,5 14,4 13,4 Z M 6,8 v 9 c 0,0.52 0.48,1 1,1 h 9 c 0.52,0 1,-0.48 1,-1 V 8 Z" /></svg>"#;
const DOWNLOAD: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="currentColor"><path d="M 10,0 V 6 H 12.5 L 8,13 3.5,6 H 6 V 0 Z M 2,14 H 14 V 16 H 2 Z" /></svg>"#;
const UPLOAD: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M12 16V4M7 9l5-5 5 5"/><path d="M4 20h16"/></svg>"#;
const NETWORK: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="M3 12h18"/><path d="M12 3a15.3 15.3 0 0 1 4 9 15.3 15.3 0 0 1-4 9 15.3 15.3 0 0 1-4-9 15.3 15.3 0 0 1 4-9z"/></svg>"#;
const REFRESH: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><polyline points="23 4 23 10 17 10"/><polyline points="1 20 1 14 7 14"/><path d="M3.51 9a9 9 0 0 1 14.85-3.36L23 10M1 14l4.64 4.36A9 9 0 0 0 20.49 15"/></svg>"#;
const LOOP: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M17 2l4 4-4 4"/><path d="M3 11v-1a4 4 0 0 1 4-4h14"/><path d="M7 22l-4-4 4-4"/><path d="M21 13v1a4 4 0 0 1-4 4H3"/></svg>"#;
const CHECK: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 12.5l5 5L20 6.5"/></svg>"#;
const CHEVRON_DOWN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M6 9l6 6 6-6"/></svg>"#;


type Key = (usize, u32, [u8; 4]);

thread_local! {
    static CACHE: RefCell<FxMap<Key, Option<Pixmap>>> = RefCell::new(FxMap::default());
}

/// Forgets every rendered icon (the theme changed).
pub fn clear() {
    CACHE.with(|c| c.borrow_mut().clear());
}

fn render(svg: &str, n: u32, s: f32, color: Color) -> Option<Pixmap> {
    let c = color.to_color_u8();
    let hex = format!("#{:02x}{:02x}{:02x}", c.red(), c.green(), c.blue());
    let text = svg.replace("currentColor", &hex);
    let tree = usvg::Tree::from_data(text.as_bytes(), &usvg::Options::default()).ok()?;
    let mut pm = Pixmap::new(n, n)?;
    let size = tree.size();
    let k = s / size.width().max(size.height());
    let off = (n as f32 - s) / 2.0;
    resvg::render(&tree, Transform::from_row(k, 0.0, 0.0, k, off, off), &mut pm.as_mut());
    if c.alpha() < 255 {
        let a = c.alpha() as f32 / 255.0;
        for p in pm.pixels_mut() {
            let q = *p;
            *p = lite_ui::tiny_skia::PremultipliedColorU8::from_rgba(
                (q.red() as f32 * a) as u8,
                (q.green() as f32 * a) as u8,
                (q.blue() as f32 * a) as u8,
                (q.alpha() as f32 * a) as u8,
            )
            .unwrap_or(q);
        }
    }
    Some(pm)
}

/// Draws an icon in a square of side `s` centered on (cx, cy).
fn draw(cv: &mut Canvas, svg: &'static str, cx: f32, cy: f32, s: f32, color: Color) {
    let n = s.ceil() as u32 + 2;
    let (x, y) = ((cx - n as f32 / 2.0).round() as i32, (cy - n as f32 / 2.0).round() as i32);
    if !cv.visible(x as f32, y as f32, n as f32, n as f32) {
        return;
    }
    let c = color.to_color_u8();
    let key = (svg.as_ptr() as usize, (s * 4.0).round() as u32, [c.red(), c.green(), c.blue(), c.alpha()]);
    CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() > 400 {
            cache.clear();
        }
        let pm = cache.entry(key).or_insert_with(|| render(svg, n, s, color));
        if let Some(pm) = pm {
            blend_pixmap_px(cv, pm.as_ref(), 0, 0, n, n, x, y);
        }
    });
}

pub fn grid(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    draw(cv, GRID, cx, cy, s, color);
}

pub fn arranger(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    draw(cv, ARRANGER, cx, cy, s, color);
}

pub fn calendar(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    draw(cv, CALENDAR, cx, cy, s, color);
}

pub fn list(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    draw(cv, LIST, cx, cy, s, color);
}

pub fn plus(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    draw(cv, PLUS, cx, cy, s, color);
}

pub fn chevron_left(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    draw(cv, CHEVRON_LEFT, cx, cy, s, color);
}

pub fn chevron_right(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    draw(cv, CHEVRON_RIGHT, cx, cy, s, color);
}

pub fn history(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    draw(cv, HISTORY, cx, cy, s, color);
}

pub fn layers(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    draw(cv, LAYERS, cx, cy, s, color);
}

pub fn close(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    draw(cv, CLOSE, cx, cy, s, color);
}

pub fn pencil(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    draw(cv, PENCIL, cx, cy, s, color);
}

pub fn trash(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    draw(cv, TRASH, cx, cy, s, color);
}

pub fn download(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    draw(cv, DOWNLOAD, cx, cy, s, color);
}

pub fn upload(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    draw(cv, UPLOAD, cx, cy, s, color);
}

pub fn network(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    draw(cv, NETWORK, cx, cy, s, color);
}

pub fn refresh(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    draw(cv, REFRESH, cx, cy, s, color);
}

pub fn repeat(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    draw(cv, LOOP, cx, cy, s, color);
}

pub fn check(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    draw(cv, CHECK, cx, cy, s, color);
}


pub fn chevron_down(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    draw(cv, CHEVRON_DOWN, cx, cy, s, color);
}
