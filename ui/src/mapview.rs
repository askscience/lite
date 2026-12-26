//! The viewport of a map: where it looks and how a picture of it moves.
//!
//! [`Camera`] is a centre, a zoom (one unit doubles the scale; the world is
//! `512 * 2^zoom` pixels wide, as in MapLibre) and a bearing, in the Web
//! Mercator projection. [`MapView`] holds the camera, the area it fills and one
//! rendered [`Picture`], somewhat larger than the view: moving the map only
//! copies pixels, and the app draws a new picture (on a worker, from any
//! source) when [`MapView::wants`] says so. Between two pictures a zoom shows
//! the old one stretched, a turn shows it rotated.
//!
//! Drawing roads and labels is the app's; this has no idea what is on the map.
//! What sits on top (pins, the traveller) is placed with [`MapView::to_screen`].
//!
//! ```ignore
//! view.layout(area);                                 // on resize
//! view.pan(dx, dy); view.zoom_at(1.0, x, y);          // drag, wheel
//! if let Some(p) = view.wants() { worker.render(p) }  // p.camera, p.w, p.h (logical)
//! view.set_picture(Picture { pm, camera, scale });
//! view.paint(cv, background);
//! let (x, y) = view.to_screen(lon, lat);
//! ```

use std::f64::consts::PI;
use std::time::Duration;

use resvg::tiny_skia::{Color, FilterQuality, Pixmap, PixmapPaint, Transform};

use crate::anim::{Anim, Ease};
use crate::canvas::{clipped, fill_rect, Canvas};
use crate::geom::R;
use crate::imageview::{paint_scaled, Quality};

/// The world's width in pixels at zoom 0.
pub const TILE: f64 = 512.0;
pub const ZOOM_MAX: f64 = 19.5;
/// Room around the view in a picture, on each side.
const MARGIN: f32 = 160.0;

/// Web Mercator, the world as 0..1 in both directions.
pub fn project(lon: f64, lat: f64) -> (f64, f64) {
    let s = lat.clamp(-85.051_128, 85.051_128).to_radians().sin();
    ((lon + 180.0) / 360.0, 0.5 - ((1.0 + s) / (1.0 - s)).ln() / (4.0 * PI))
}

/// The longitude and latitude of a projected point.
pub fn unproject(x: f64, y: f64) -> (f64, f64) {
    let lon = x.rem_euclid(1.0) * 360.0 - 180.0;
    (lon, (PI * (1.0 - 2.0 * y)).sinh().atan().to_degrees())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    /// The centre, projected.
    pub x: f64,
    pub y: f64,
    pub zoom: f64,
    /// The direction that is up, degrees from north.
    pub bearing: f64,
}

impl Camera {
    pub fn at(lon: f64, lat: f64, zoom: f64) -> Camera {
        let (x, y) = project(lon, lat);
        Camera { x, y, zoom, bearing: 0.0 }
    }

    /// The centre's longitude and latitude.
    pub fn center(&self) -> (f64, f64) {
        unproject(self.x, self.y)
    }

    /// The world's width in logical pixels.
    pub fn world(&self) -> f64 {
        TILE * self.zoom.exp2()
    }

    /// A projected point in logical pixels from the centre of the view, by the
    /// shorter way round the world.
    pub fn offset(&self, x: f64, y: f64) -> (f64, f64) {
        let w = self.world();
        let dx = ((x - self.x + 0.5).rem_euclid(1.0) - 0.5) * w;
        let dy = (y - self.y) * w;
        if self.bearing == 0.0 {
            return (dx, dy);
        }
        let (s, c) = self.bearing.to_radians().sin_cos();
        (dx * c + dy * s, dy * c - dx * s)
    }

    /// The projected point `dx`, `dy` logical pixels from the centre.
    pub fn from_offset(&self, dx: f64, dy: f64) -> (f64, f64) {
        let (s, c) = self.bearing.to_radians().sin_cos();
        let w = self.world();
        (self.x + (dx * c - dy * s) / w, self.y + (dx * s + dy * c) / w)
    }
}

/// A map drawn for a camera: `pm` is centred on it, `scale` device pixels per
/// logical one.
pub struct Picture {
    pub pm: Pixmap,
    pub camera: Camera,
    pub scale: f32,
}

/// What to draw next: a picture of `w` by `h` logical pixels centred on
/// `camera`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wanted {
    pub camera: Camera,
    pub w: f32,
    pub h: f32,
}

pub struct MapView {
    view: R,
    camera: Camera,
    picture: Option<Picture>,
    fly: Option<(Camera, Camera, Anim)>,
}

impl Default for MapView {
    fn default() -> MapView {
        MapView { view: (0.0, 0.0, 0.0, 0.0), camera: Camera { x: 0.5, y: 0.5, zoom: 2.0, bearing: 0.0 }, picture: None, fly: None }
    }
}

impl MapView {
    /// Sets the area the map fills.
    pub fn layout(&mut self, view: R) {
        self.view = view;
        self.camera = self.clamp(self.camera);
    }

    pub fn view(&self) -> R {
        self.view
    }

    pub fn camera(&self) -> Camera {
        self.camera
    }

    pub fn picture(&self) -> Option<&Picture> {
        self.picture.as_ref()
    }

    pub fn set_picture(&mut self, p: Picture) {
        self.picture = Some(p);
    }

    /// Forgets the picture's freshness (the style or what it shows changed):
    /// it stays on screen until the next one.
    pub fn stale(&mut self) {
        if let Some(p) = &mut self.picture {
            p.camera.zoom += 1e-7;
        }
    }

    /// The world never shows above its top or below its bottom.
    fn clamp(&self, mut c: Camera) -> Camera {
        let (w, h) = (self.view.2.max(1.0) as f64, self.view.3.max(1.0) as f64);
        c.zoom = c.zoom.clamp((h / TILE).log2().max((w / TILE / 2.0).log2()).max(0.0), ZOOM_MAX);
        let half = (h / 2.0 / c.world()).min(0.5);
        c.y = c.y.clamp(half, 1.0 - half);
        c.x = c.x.rem_euclid(1.0);
        c.bearing = c.bearing.rem_euclid(360.0);
        c
    }

    /// Looks somewhere else at once, or glides there when it is near enough for
    /// the way to make sense.
    pub fn go(&mut self, to: Camera, glide: bool) {
        let to = self.clamp(to);
        let (dx, dy) = self.camera.offset(to.x, to.y);
        let near = dx.hypot(dy) < 3.0 * self.view.2.max(self.view.3) as f64 && (to.zoom - self.camera.zoom).abs() < 3.0;
        self.fly = None;
        if !glide || !near || crate::theme::anim_factor() <= 0.0 {
            self.camera = to;
            return;
        }
        let mut a = Anim::new(0.0);
        a.to(1.0, Duration::from_millis(320), Ease::OutCubic);
        self.fly = Some((self.camera, to, a));
    }

    /// The camera that shows a box (`[west, south, east, north]`) with `pad`
    /// logical pixels around it.
    pub fn fitting(&self, b: [f64; 4], pad: f32) -> Camera {
        let ((x0, y1), (x1, y0)) = (project(b[0], b[1]), project(b[2], b[3]));
        let room = |v: f32| (v - 2.0 * pad).max(40.0) as f64;
        let zoom = (room(self.view.2) / ((x1 - x0).abs().max(1e-9) * TILE)).min(room(self.view.3) / ((y1 - y0).abs().max(1e-9) * TILE)).log2();
        Camera { x: (x0 + x1) / 2.0, y: (y0 + y1) / 2.0, zoom: zoom.min(17.0), bearing: 0.0 }
    }

    /// Moves the map by a drag of `dx`, `dy`.
    pub fn pan(&mut self, dx: f32, dy: f32) {
        self.fly = None;
        let (x, y) = self.camera.from_offset(-dx as f64, -dy as f64);
        self.camera = self.clamp(Camera { x, y, ..self.camera });
    }

    /// Zooms by `dz` keeping the point under (`px`, `py`) where it is. False
    /// at the end of the range.
    pub fn zoom_at(&mut self, dz: f64, px: f32, py: f32) -> bool {
        self.fly = None;
        let c = self.camera;
        let (dx, dy) = ((px - self.view.0 - self.view.2 / 2.0) as f64, (py - self.view.1 - self.view.3 / 2.0) as f64);
        let (wx, wy) = c.from_offset(dx, dy);
        let mut n = self.clamp(Camera { zoom: c.zoom + dz, ..c });
        if (n.zoom - c.zoom).abs() < 1e-9 {
            return false;
        }
        let (nx, ny) = n.from_offset(dx, dy);
        n.x += wx - nx;
        n.y += wy - ny;
        self.camera = self.clamp(n);
        true
    }

    /// Where a longitude and latitude is on the surface.
    pub fn to_screen(&self, lon: f64, lat: f64) -> (f32, f32) {
        let (x, y) = project(lon, lat);
        let (dx, dy) = self.camera.offset(x, y);
        (self.view.0 + self.view.2 / 2.0 + dx as f32, self.view.1 + self.view.3 / 2.0 + dy as f32)
    }

    /// The longitude and latitude under a point of the surface.
    pub fn to_geo(&self, px: f32, py: f32) -> (f64, f64) {
        let (x, y) = self.camera.from_offset((px - self.view.0 - self.view.2 / 2.0) as f64, (py - self.view.1 - self.view.3 / 2.0) as f64);
        unproject(x, y)
    }

    /// Whether a glide is under way.
    pub fn running(&self) -> bool {
        self.fly.is_some()
    }

    /// Moves a glide on. True when the camera moved.
    pub fn tick(&mut self) -> bool {
        let Some((from, to, a)) = &self.fly else { return false };
        let t = a.value() as f64;
        let turn = (to.bearing - from.bearing + 540.0).rem_euclid(360.0) - 180.0;
        let side = (to.x - from.x + 0.5).rem_euclid(1.0) - 0.5;
        let c = Camera { x: from.x + side * t, y: from.y + (to.y - from.y) * t, zoom: from.zoom + (to.zoom - from.zoom) * t, bearing: from.bearing + turn * t };
        let done = !a.running();
        let end = *to;
        self.camera = self.clamp(if done { end } else { c });
        if done {
            self.fly = None;
        }
        true
    }

    fn drawn_for(&self, p: &Picture) -> bool {
        let turn = (p.camera.bearing - self.camera.bearing + 540.0).rem_euclid(360.0) - 180.0;
        p.camera.zoom == self.camera.zoom && turn.abs() < 1e-6
    }

    /// The picture to draw next, or `None` while the one there is covers the
    /// view as it stands. A glide waits for its end unless the picture has run
    /// out.
    pub fn wants(&self) -> Option<Wanted> {
        let (vw, vh) = (self.view.2, self.view.3);
        if vw < 1.0 || vh < 1.0 {
            return None;
        }
        // Where a glide goes is what to draw.
        let c = self.fly.as_ref().map_or(self.camera, |f| f.1);
        let ok = self.picture.as_ref().is_some_and(|p| {
            let turn = (p.camera.bearing - c.bearing + 540.0).rem_euclid(360.0) - 180.0;
            if p.camera.zoom != c.zoom || turn.abs() > 1e-6 {
                return false;
            }
            let (dx, dy) = c.offset(p.camera.x, p.camera.y);
            let (pw, ph) = (p.pm.width() as f32 / p.scale, p.pm.height() as f32 / p.scale);
            // A little room left, so the next picture is there before the edge.
            let slack = MARGIN * 0.3;
            dx.abs() as f32 <= (pw - vw) / 2.0 - slack && dy.abs() as f32 <= (ph - vh) / 2.0 - slack
        });
        (!ok).then_some(Wanted { camera: c, w: vw + 2.0 * MARGIN, h: vh + 2.0 * MARGIN })
    }

    /// Paints the map in its area: the picture where the camera has it, over
    /// `background`.
    pub fn paint(&self, cv: &mut Canvas, background: Color) {
        let v = self.view;
        if !cv.visible(v.0, v.1, v.2, v.3) {
            return;
        }
        crate::touch::grabs(cv, v);
        let Some(p) = &self.picture else { return fill_rect(cv, v.0, v.1, v.2, v.3, background) };
        let ratio = (self.camera.zoom - p.camera.zoom).exp2() as f32;
        let (dx, dy) = self.camera.offset(p.camera.x, p.camera.y);
        let (cx, cy) = (v.0 + v.2 / 2.0 + dx as f32, v.1 + v.3 / 2.0 + dy as f32);
        let (w, h) = (p.pm.width() as f32 / p.scale * ratio, p.pm.height() as f32 / p.scale * ratio);
        let turn = ((p.camera.bearing - self.camera.bearing + 540.0).rem_euclid(360.0) - 180.0) as f32;
        if turn.abs() < 0.01 {
            let d = (cx - w / 2.0, cy - h / 2.0, w, h);
            if d.0 > v.0 || d.1 > v.1 || d.0 + d.2 < v.0 + v.2 || d.1 + d.3 < v.1 + v.3 {
                fill_rect(cv, v.0, v.1, v.2, v.3, background);
            }
            // The very pixels when nothing is stretched.
            let q = if self.drawn_for(p) { Quality::Best } else { Quality::Fast };
            return paint_scaled(cv, p.pm.as_ref(), d, v, q);
        }
        let k = ratio / p.scale;
        let t = Transform::from_translate(-(p.pm.width() as f32) / 2.0, -(p.pm.height() as f32) / 2.0).post_scale(k, k).post_rotate(turn).post_translate(cx, cy);
        clipped(cv, v, |cv| {
            cv.fill(background);
            cv.draw_pixmap(0, 0, p.pm.as_ref(), &PixmapPaint { quality: FilterQuality::Nearest, ..PixmapPaint::default() }, t, None);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> MapView {
        let mut m = MapView::default();
        m.layout((100.0, 50.0, 800.0, 600.0));
        m.go(Camera::at(9.19, 45.46, 12.0), false);
        m
    }

    #[test]
    fn places_go_to_the_screen_and_back() {
        let mut m = view();
        for bearing in [0.0, 37.0, 180.0, 300.0] {
            m.go(Camera { bearing, ..m.camera() }, false);
            let (x, y) = m.to_screen(9.19, 45.46);
            assert!((x - 500.0).abs() < 0.01 && (y - 350.0).abs() < 0.01, "the centre");
            let (lon, lat) = m.to_geo(220.0, 510.0);
            let (x, y) = m.to_screen(lon, lat);
            assert!((x - 220.0).abs() < 0.05 && (y - 510.0).abs() < 0.05, "{x} {y} at {bearing}");
        }
        // Heading east, what lies east is up.
        m.go(Camera { bearing: 90.0, ..Camera::at(9.19, 45.46, 12.0) }, false);
        let (x, y) = m.to_screen(9.20, 45.46);
        assert!((x - 500.0).abs() < 0.1 && y < 340.0);
    }

    #[test]
    fn a_zoom_keeps_the_point_under_the_pointer() {
        let mut m = view();
        let before = m.to_geo(300.0, 200.0);
        assert!(m.zoom_at(1.3, 300.0, 200.0));
        let after = m.to_geo(300.0, 200.0);
        assert!((before.0 - after.0).abs() < 1e-7 && (before.1 - after.1).abs() < 1e-7);
        assert!(!{
            m.zoom_at(40.0, 300.0, 200.0);
            m.zoom_at(1.0, 300.0, 200.0)
        });
    }

    #[test]
    fn the_poles_stay_out_of_the_view_and_the_world_goes_round() {
        let mut m = view();
        m.zoom_at(-30.0, 500.0, 350.0);
        assert!(m.camera().world() >= 600.0);
        m.pan(0.0, 5000.0);
        assert!(m.to_geo(500.0, 50.0).1 <= 85.1);
        m.go(Camera::at(179.9, 0.0, 6.0), false);
        let (x, _) = m.to_screen(-179.9, 0.0);
        assert!((500.0..600.0).contains(&x), "just past the date line: {x}");
    }

    #[test]
    fn a_picture_lasts_until_its_margin_is_used() {
        let mut m = view();
        let w = m.wants().expect("nothing drawn yet");
        assert_eq!((w.w, w.h), (1120.0, 920.0));
        m.set_picture(Picture { pm: Pixmap::new(1120, 920).unwrap(), camera: w.camera, scale: 1.0 });
        assert!(m.wants().is_none());
        m.pan(60.0, 0.0);
        assert!(m.wants().is_none());
        m.pan(80.0, 0.0);
        assert!(m.wants().is_some());
        m.pan(-140.0, 0.0);
        m.zoom_at(0.5, 500.0, 350.0);
        assert!(m.wants().is_some());
        m.zoom_at(-0.5, 500.0, 350.0);
        m.stale();
        assert!(m.wants().is_some());
    }

    #[test]
    fn a_box_fits_with_room() {
        let m = view();
        let c = m.fitting([9.0, 45.0, 9.5, 45.6], 40.0);
        let mut m = m;
        m.go(c, false);
        let (x0, y0) = m.to_screen(9.0, 45.6);
        let (x1, y1) = m.to_screen(9.5, 45.0);
        assert!(x0 >= 139.0 && y0 >= 89.0 && x1 <= 861.0 && y1 <= 611.0);
        assert!(x1 - x0 > 700.0 || y1 - y0 > 500.0);
    }

    #[test]
    fn the_picture_moves_with_the_camera() {
        let mut m = MapView::default();
        m.layout((0.0, 0.0, 20.0, 20.0));
        m.go(Camera::at(9.0, 45.0, 10.0), false);
        let mut pm = Pixmap::new(40, 40).unwrap();
        pm.fill(Color::WHITE);
        // One black pixel at the picture's centre.
        pm.data_mut()[(20 * 40 + 20) * 4..(20 * 40 + 20) * 4 + 3].copy_from_slice(&[0, 0, 0]);
        m.set_picture(Picture { pm, camera: m.camera(), scale: 1.0 });
        m.pan(5.0, 3.0);
        let mut out = Pixmap::new(20, 20).unwrap();
        m.paint(&mut Canvas::new(out.as_mut(), 0, 0, 20, 20), Color::BLACK);
        assert_eq!(out.pixel(15, 13).unwrap().red(), 0);
        assert_eq!(out.pixel(10, 10).unwrap().red(), 255);
    }
}
