//! Draws the map: vector tiles, routes and labels into one picture for a
//! camera ([`lite_ui::mapview`]). Runs on the map worker.
//!
//! LiteAura leaves this to MapLibre on the GPU. Here every fill and stroke is
//! tiny-skia's: all shapes of one class over all tiles go into one path, so a
//! city is some thirty fills whatever it holds. The three looks follow
//! OpenFreeMap's styles LiteAura uses: positron (light), dark and liberty
//! (colour).

use std::sync::Arc;

use lite_traveler_core::mvt::{land, place, road, usage, Feature, Geom, Layer, Tile, EXTENT};
use lite_traveler_core::tiles::{Key, MAX_ZOOM};
use lite_ui::canvas::{fill_circle, fill_rrect};
use lite_ui::mapview::{project, Camera, Picture, Wanted};
use lite_ui::tiny_skia::{Color, FillRule, FilterQuality, LineCap, LineJoin, Paint, PathBuilder, Pixmap, PixmapPaint, Shader, Stroke, StrokeDash, Transform};
use lite_ui::{Canvas, Text, Weight, R};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Look {
    Light,
    Dark,
    Color,
}

/// A line drawn on the map under its labels.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// `[lon, lat]` points.
    pub points: Arc<Vec<[f64; 2]>>,
    pub color: Color,
    pub width: f32,
    pub casing: Option<Color>,
}

struct Palette {
    ground: Color,
    homes: Color,
    work: Color,
    school: Color,
    hospital: Color,
    cemetery: Color,
    wood: Color,
    grass: Color,
    sand: Color,
    ice: Color,
    wetland: Color,
    park: Color,
    water: Color,
    building: Color,
    aeroway: Color,
    /// Per road class: fill and casing.
    roads: [(Color, Color); road::COUNT],
    border: Color,
    ink: Color,
    faint: Color,
    halo: Color,
    water_ink: Color,
    poi: Color,
    shield: (Color, Color),
}

fn hex(v: u32) -> Color {
    Color::from_rgba8((v >> 16) as u8, (v >> 8) as u8, v as u8, 255)
}

/// The colour of the open ground, for what no picture covers yet.
pub fn ground(look: Look) -> Color {
    hex(match look {
        Look::Light => 0xf2f3f0,
        Look::Dark => 0x15171b,
        Look::Color => 0xf8f4f0,
    })
}

fn palette(look: Look) -> Palette {
    let roads = |list: [(u32, u32); road::COUNT]| list.map(|(a, b)| (hex(a), hex(b)));
    match look {
        Look::Light => {
            let (white, edge) = (0xffffff, 0xd5d6d3);
            Palette {
                ground: ground(look),
                homes: hex(0xecece8),
                work: hex(0xe9e9e6),
                school: hex(0xeae9e2),
                hospital: hex(0xf0e8e7),
                cemetery: hex(0xe1e6de),
                wood: hex(0xdde2da),
                grass: hex(0xe4e8e0),
                sand: hex(0xefece0),
                ice: hex(0xfafafa),
                wetland: hex(0xdfe5e2),
                park: hex(0xe2e7de),
                water: hex(0xc6d0d5),
                building: hex(0xe0e1dd),
                aeroway: hex(0xe4e4e2),
                roads: roads([
                    (white, 0xb9bcbc),
                    (white, 0xc2c5c4),
                    (white, 0xc9cbc9),
                    (white, 0xd0d1cf),
                    (white, edge),
                    (white, 0xdcddda),
                    (white, 0xe0e1de),
                    (0xdcdcd8, 0),
                    (0xd6d7d3, 0),
                    (0xc8cac8, 0),
                    (0xaeb9c0, 0),
                ]),
                border: hex(0xa9adb3),
                ink: hex(0x4a4f57),
                faint: hex(0x7b8088),
                halo: hex(0xf7f8f6),
                water_ink: hex(0x7a8c98),
                poi: hex(0x6e7480),
                shield: (hex(0xffffff), hex(0x6a6f77)),
            }
        }
        Look::Dark => Palette {
            ground: ground(look),
            homes: hex(0x191b20),
            work: hex(0x1b1d22),
            school: hex(0x1d1e23),
            hospital: hex(0x221e22),
            cemetery: hex(0x1a201d),
            wood: hex(0x18201c),
            grass: hex(0x1a211d),
            sand: hex(0x24231f),
            ice: hex(0x2a2f36),
            wetland: hex(0x1a2224),
            park: hex(0x1a231d),
            water: hex(0x1b2935),
            building: hex(0x22252b),
            aeroway: hex(0x23262c),
            roads: roads([
                (0x5b6270, 0x101216),
                (0x515866, 0x101216),
                (0x4a505d, 0x101216),
                (0x414753, 0x101216),
                (0x3a3f4a, 0x101216),
                (0x31353e, 0x101216),
                (0x2b2f37, 0x101216),
                (0x2c3037, 0),
                (0x2e323a, 0),
                (0x343942, 0),
                (0x35495a, 0),
            ]),
            border: hex(0x5a6270),
            ink: hex(0xc3c9d3),
            faint: hex(0x8d95a2),
            halo: hex(0x101216),
            water_ink: hex(0x6f8ea8),
            poi: hex(0x9aa3b1),
            shield: (hex(0x2c313a), hex(0xaab2bf)),
        },
        Look::Color => Palette {
            ground: ground(look),
            homes: hex(0xf0ece4),
            work: hex(0xf0e9dd),
            school: hex(0xf0ecd2),
            hospital: hex(0xfbe3e0),
            cemetery: hex(0xdfe7d3),
            wood: hex(0xc6dfb4),
            grass: hex(0xd8e8c8),
            sand: hex(0xf6ecc8),
            ice: hex(0xffffff),
            wetland: hex(0xd3e6da),
            park: hex(0xcfe6bd),
            water: hex(0xa3c7ee),
            building: hex(0xe1dad1),
            aeroway: hex(0xe6e4e9),
            roads: roads([
                (0xffcc88, 0xe39a5c),
                (0xffdf9a, 0xe5ad68),
                (0xffe9a8, 0xe0b970),
                (0xfff3c4, 0xdcc389),
                (0xffffff, 0xd3ccc2),
                (0xffffff, 0xddd8cf),
                (0xffffff, 0xe3dfd7),
                (0xe5dcc8, 0),
                (0xd9c3b4, 0),
                (0xc2bfc4, 0),
                (0x7ba4cf, 0),
            ]),
            border: hex(0x9e8cad),
            ink: hex(0x33363c),
            faint: hex(0x6c6f76),
            halo: hex(0xfffefb),
            water_ink: hex(0x4b74a8),
            poi: hex(0x7a5c3e),
            shield: (hex(0xffffff), hex(0x5a5f68)),
        },
    }
}

/// The tiles a picture needs: at most a few dozen.
pub fn keys(want: &Wanted) -> Vec<Key> {
    let c = want.camera;
    let z = (c.zoom + 0.01).floor().clamp(0.0, MAX_ZOOM as f64) as u8;
    let n = 1i64 << z;
    let (hw, hh) = (want.w as f64 / 2.0, want.h as f64 / 2.0);
    let corners = [(-hw, -hh), (hw, -hh), (-hw, hh), (hw, hh)].map(|(x, y)| c.from_offset(x, y));
    let range = |v: [f64; 4]| {
        let (a, b) = v.iter().fold((f64::MAX, f64::MIN), |(a, b), &v| (a.min(v), b.max(v)));
        ((a * n as f64).floor() as i64, (b * n as f64).floor() as i64)
    };
    let (x0, x1) = range(corners.map(|c| c.0));
    let (y0, y1) = range(corners.map(|c| c.1));
    // Not more than once round the world.
    let x1 = x1.min(x0 + n - 1);
    let mut out = Vec::new();
    for y in y0.max(0)..=y1.min(n - 1) {
        for x in x0..=x1 {
            out.push(Key { z, x: x.rem_euclid(n) as u32, y: y as u32 });
        }
    }
    // The middle first: it is what the user looks at.
    let (cx, cy) = (c.x * n as f64 - 0.5, c.y * n as f64 - 0.5);
    let far = |k: &Key| {
        let dx = (k.x as f64 - cx + n as f64 / 2.0).rem_euclid(n as f64) - n as f64 / 2.0;
        dx * dx + (k.y as f64 - cy).powi(2)
    };
    out.sort_by(|a, b| far(a).total_cmp(&far(b)));
    out
}

/// A tile's place in the picture: tile units to device pixels.
struct Spot<'a> {
    tile: &'a Tile,
    ox: f32,
    oy: f32,
    /// Device pixels along the tile's axes per tile unit (turned).
    c: f32,
    s: f32,
    /// The part of the tile that shows, in tile units (a parent tile stands
    /// for its child, the picture may cover a corner).
    clip: [i16; 4],
}

impl Spot<'_> {
    #[inline]
    fn at(&self, p: (i16, i16)) -> (f32, f32) {
        let (x, y) = (p.0 as f32, p.1 as f32);
        (self.ox + x * self.c + y * self.s, self.oy + y * self.c - x * self.s)
    }

    fn shows(&self, b: &[i16; 4]) -> bool {
        b[2] >= self.clip[0] && b[0] <= self.clip[2] && b[3] >= self.clip[1] && b[1] <= self.clip[3]
    }
}

/// One tile to draw and the tile whose data stands for it (itself, or a
/// parent while it downloads).
pub struct Piece {
    pub key: Key,
    pub from: Key,
    pub tile: Arc<Tile>,
}

struct Map<'a> {
    spots: Vec<Spot<'a>>,
    pm: Pixmap,
    /// Device pixels per logical one.
    k: f32,
    zoom: f32,
    /// The least step between two points worth drawing, squared.
    step2: f32,
}

/// The road's width in logical pixels.
fn road_width(class: u8, zoom: f32) -> f32 {
    let at16 = match class {
        road::MOTORWAY => 13.0,
        road::TRUNK => 12.0,
        road::PRIMARY => 11.5,
        road::SECONDARY => 10.0,
        road::TERTIARY => 9.0,
        road::MINOR => 7.0,
        road::SERVICE => 4.0,
        road::TRACK | road::PATH => 1.6,
        road::RAIL => 1.8,
        _ => 1.2,
    };
    let base: f32 = if zoom > 16.0 { 1.7 } else { 1.42 };
    let w = at16 * base.powf(zoom - 16.0);
    if class >= road::TRACK {
        w.clamp(0.7, 3.0)
    } else {
        w.max(0.6)
    }
}

/// The zoom a road class appears at.
fn road_from(class: u8) -> f32 {
    match class {
        road::MOTORWAY => 4.5,
        road::TRUNK => 6.0,
        road::PRIMARY => 7.5,
        road::SECONDARY => 9.0,
        road::TERTIARY => 10.5,
        road::MINOR => 12.0,
        road::SERVICE => 14.0,
        road::RAIL => 11.0,
        road::FERRY => 9.0,
        road::TRACK => 14.0,
        _ => 14.5,
    }
}

fn paint(c: Color) -> Paint<'static> {
    Paint { shader: Shader::SolidColor(c), anti_alias: true, ..Paint::default() }
}

impl Map<'_> {
    /// The features of a layer that pass `pick`, over every tile, as one path.
    fn path(&self, layer: Layer, pick: impl Fn(&Feature) -> bool, area: bool) -> Option<lite_ui::tiny_skia::Path> {
        let mut pb = PathBuilder::new();
        let min = if area { 3 } else { 2 };
        for s in &self.spots {
            for f in s.tile.layer(layer) {
                if (f.geom == Geom::Polygon) != area || !pick(f) || !s.shows(&f.bbox) {
                    continue;
                }
                // A shape smaller than a pixel is nothing.
                let side = (f.bbox[2] as f32 - f.bbox[0] as f32).max(f.bbox[3] as f32 - f.bbox[1] as f32) * s.c.hypot(s.s);
                if area && side < 1.0 {
                    continue;
                }
                for ring in s.tile.rings(f) {
                    let last = ring.len() - 1;
                    let mut from = s.at(ring[0]);
                    let mut n = 1;
                    pb.move_to(from.0, from.1);
                    for (i, &p) in ring.iter().enumerate().skip(1) {
                        let to = s.at(p);
                        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
                        if dx * dx + dy * dy < self.step2 && (i != last || n + 1 >= min) {
                            continue;
                        }
                        pb.line_to(to.0, to.1);
                        from = to;
                        n += 1;
                    }
                    if area {
                        pb.close();
                    }
                }
            }
        }
        pb.finish()
    }

    fn area(&mut self, layer: Layer, color: Color, pick: impl Fn(&Feature) -> bool) {
        if let Some(p) = self.path(layer, pick, true) {
            self.pm.fill_path(&p, &paint(color), FillRule::Winding, Transform::identity(), None);
        }
    }

    fn stroke(&mut self, path: &lite_ui::tiny_skia::Path, color: Color, width: f32, dash: Option<[f32; 2]>) {
        let w = width * self.k;
        let st = Stroke {
            width: w,
            line_cap: if w > 2.5 && dash.is_none() { LineCap::Round } else { LineCap::Butt },
            line_join: if w > 2.5 { LineJoin::Round } else { LineJoin::Bevel },
            dash: dash.and_then(|d| StrokeDash::new(vec![d[0] * self.k, d[1] * self.k], 0.0)),
            ..Stroke::default()
        };
        self.pm.stroke_path(path, &paint(color), &st, Transform::identity(), None);
    }

    fn lines(&mut self, layer: Layer, color: Color, width: f32, dash: Option<[f32; 2]>, pick: impl Fn(&Feature) -> bool) {
        if let Some(p) = self.path(layer, pick, false) {
            self.stroke(&p, color, width, dash);
        }
    }
}

/// Draws the picture `want` asks for.
pub fn draw(want: &Wanted, scale: f32, look: Look, pieces: &[Piece], over: &[Line], text: &mut Text) -> Option<Picture> {
    let cam = want.camera;
    let (w, h) = ((want.w * scale).round().max(1.0) as u32, (want.h * scale).round().max(1.0) as u32);
    let pal = palette(look);
    let mut pm = Pixmap::new(w, h)?;
    pm.fill(pal.ground);
    let zoom = cam.zoom as f32;
    let mut m = Map { spots: spots(&cam, (w as f32, h as f32), scale, pieces), pm, k: scale, zoom, step2: 0.5 };
    m.ground_layers(&pal);
    m.road_layers(&pal);
    m.lines(Layer::Boundary, pal.border, if zoom < 6.0 { 0.9 } else { 1.4 }, None, |f| f.class == 0);
    if zoom >= 5.0 {
        m.lines(Layer::Boundary, lite_ui::color::fade(pal.border, 0.6), 0.8, Some([4.0, 3.0]), |f| f.class == 1);
    }
    for l in over {
        m.overlay(l, &cam, (w as f32 / 2.0, h as f32 / 2.0));
    }
    let Map { spots, pm: mut out, .. } = m;
    labels(&mut out, &spots, scale, zoom, &pal, text);
    Some(Picture { pm: out, camera: cam, scale })
}

fn spots<'a>(cam: &Camera, size: (f32, f32), scale: f32, pieces: &'a [Piece]) -> Vec<Spot<'a>> {
    let (sin, cos) = cam.bearing.to_radians().sin_cos();
    let mut out = Vec::with_capacity(pieces.len());
    for p in pieces {
        let n = (1u64 << p.from.z) as f64;
        let (dx, dy) = cam.offset(p.from.x as f64 / n, p.from.y as f64 / n);
        let unit = cam.world() / n / EXTENT as f64 * scale as f64;
        // The part of the source tile the wanted tile is.
        let up = p.key.z - p.from.z;
        let part = EXTENT as i32 >> up;
        let (px, py) = ((p.key.x - (p.from.x << up)) as i32 * part, (p.key.y - (p.from.y << up)) as i32 * part);
        let mut s = Spot {
            tile: &p.tile,
            ox: size.0 / 2.0 + dx as f32 * scale,
            oy: size.1 / 2.0 + dy as f32 * scale,
            c: (unit * cos) as f32,
            s: (unit * sin) as f32,
            clip: [i16::MIN; 4],
        };
        // The picture's corners in tile units, cut to that part.
        let d = s.c * s.c + s.s * s.s;
        let back = |x: f32, y: f32| ((x - s.ox) * s.c - (y - s.oy) * s.s, (y - s.oy) * s.c + (x - s.ox) * s.s);
        let c = [(0.0, 0.0), (size.0, 0.0), (0.0, size.1), size].map(|(x, y)| back(x, y));
        let lo = |v: [f32; 4]| v.iter().fold(f32::MAX, |a, &b| a.min(b)) / d;
        let hi = |v: [f32; 4]| v.iter().fold(f32::MIN, |a, &b| a.max(b)) / d;
        let q = |v: f32| v.clamp(-30_000.0, 30_000.0) as i16;
        let (xs, ys) = (c.map(|p| p.0), c.map(|p| p.1));
        s.clip = [q(lo(xs).max(px as f32) - 8.0), q(lo(ys).max(py as f32) - 8.0), q(hi(xs).min((px + part) as f32) + 8.0), q(hi(ys).min((py + part) as f32) + 8.0)];
        out.push(s);
    }
    out
}

impl Map<'_> {
    fn ground_layers(&mut self, p: &Palette) {
        let z = self.zoom;
        self.area(Layer::Landcover, p.ice, |f| f.class == land::ICE);
        if z >= 7.0 {
            self.area(Layer::Landcover, p.sand, |f| f.class == land::SAND);
            self.area(Layer::Landcover, p.wetland, |f| f.class == land::WETLAND);
        }
        self.area(Layer::Landcover, p.grass, |f| f.class == land::GRASS);
        if z >= 6.0 {
            for (class, c) in [(usage::HOMES, p.homes), (usage::WORK, p.work), (usage::SCHOOL, p.school), (usage::HOSPITAL, p.hospital), (usage::CEMETERY, p.cemetery), (usage::SPORT, p.grass)] {
                self.area(Layer::Landuse, c, |f| f.class == class);
            }
        }
        if z >= 8.0 {
            self.area(Layer::Park, p.park, |_| true);
        }
        self.area(Layer::Landcover, p.wood, |f| f.class == land::WOOD);
        self.area(Layer::Water, p.water, |_| true);
        if z >= 7.0 {
            self.lines(Layer::Waterway, p.water, (0.8 * 1.32f32.powf(z - 9.0)).clamp(0.6, 9.0), None, |f| f.class == 0);
        }
        if z >= 12.0 {
            self.lines(Layer::Waterway, p.water, (0.6 * 1.3f32.powf(z - 12.0)).min(5.0), None, |f| f.class == 1);
        }
        if z >= 10.5 {
            self.area(Layer::Aeroway, p.aeroway, |_| true);
            let w = 28.0 * 1.9f32.powf(z - 15.5);
            self.lines(Layer::Aeroway, p.aeroway, w.max(0.8), None, |f| f.class == 0);
            self.lines(Layer::Aeroway, p.aeroway, (w * 0.35).max(0.6), None, |f| f.class == 1);
        }
        if z >= 13.0 {
            self.area(Layer::Building, p.building, |_| true);
        }
    }

    fn road_layers(&mut self, p: &Palette) {
        let z = self.zoom;
        // Least important first, so the big ones are on top; all casings of a
        // group before its fills, so crossings join.
        for c in [road::FERRY, road::RAIL, road::PATH, road::TRACK] {
            if z >= road_from(c) {
                let dash = match c {
                    road::FERRY => Some([5.0, 4.0]),
                    road::PATH if z >= 15.0 => Some([3.0, 2.0]),
                    _ => None,
                };
                self.lines(Layer::Road, p.roads[c as usize].0, road_width(c, z), dash, |f| f.class == c && !f.flag);
            }
        }
        for group in [&[road::SERVICE, road::MINOR][..], &[road::TERTIARY, road::SECONDARY], &[road::PRIMARY, road::TRUNK, road::MOTORWAY]] {
            let paths: Vec<_> = group.iter().filter(|&&c| z >= road_from(c)).filter_map(|&c| Some((c, self.path(Layer::Road, |f| f.class == c, false)?))).collect();
            for (c, path) in &paths {
                let w = road_width(*c, z);
                if w >= 2.2 {
                    self.stroke(path, p.roads[*c as usize].1, w + if w > 6.0 { 2.0 } else { 1.4 }, None);
                } else if p.roads[0].0 == hex(0xffffff) {
                    // White on the light ground is lost when thin: the casing's grey.
                    self.stroke(path, p.roads[*c as usize].1, w, None);
                }
            }
            for (c, path) in &paths {
                let w = road_width(*c, z);
                if w >= 2.2 || p.roads[0].0 != hex(0xffffff) {
                    self.stroke(path, p.roads[*c as usize].0, w, None);
                }
            }
        }
    }

    /// A route or a track: near enough points only, its casing first.
    fn overlay(&mut self, l: &Line, cam: &Camera, mid: (f32, f32)) {
        let mut pb = PathBuilder::new();
        let mut from: Option<(f32, f32)> = None;
        let last = l.points.len().saturating_sub(1);
        for (i, p) in l.points.iter().enumerate() {
            let (x, y) = project(p[0], p[1]);
            let (dx, dy) = cam.offset(x, y);
            let to = (mid.0 + dx as f32 * self.k, mid.1 + dy as f32 * self.k);
            match from {
                None => pb.move_to(to.0, to.1),
                Some(f) => {
                    let (dx, dy) = (to.0 - f.0, to.1 - f.1);
                    if dx * dx + dy * dy < 2.0 && i != last {
                        continue;
                    }
                    // Far outside: lines there cost and never show, but the
                    // next one has to start from the right side.
                    let out = |p: (f32, f32)| p.0 < -3.0 * mid.0 || p.0 > 5.0 * mid.0 || p.1 < -3.0 * mid.1 || p.1 > 5.0 * mid.1;
                    if out(f) && out(to) && (f.0 < 0.0) == (to.0 < 0.0) && (f.1 < 0.0) == (to.1 < 0.0) {
                        pb.move_to(to.0, to.1);
                    } else {
                        pb.line_to(to.0, to.1);
                    }
                }
            }
            from = Some(to);
        }
        if let Some(path) = pb.finish() {
            if let Some(c) = l.casing {
                self.stroke(&path, c, l.width + 3.0, None);
            }
            self.stroke(&path, l.color, l.width, None);
        }
    }
}

// ---------- Labels ----------

/// Boxes already taken, in device pixels.
#[derive(Default)]
struct Taken(Vec<R>);

impl Taken {
    fn free(&self, r: R) -> bool {
        !self.0.iter().any(|o| lite_ui::overlaps(*o, r))
    }

    fn take(&mut self, r: R) -> bool {
        let ok = self.free(r);
        if ok {
            self.0.push(r);
        }
        ok
    }
}

struct Place<'a> {
    name: &'a str,
    class: u8,
    rank: u8,
    capital: bool,
    at: (f32, f32),
}

/// Text with a halo, centred on (`cx`, baseline `y`), logical pixels.
#[allow(clippy::too_many_arguments)]
fn halo(cv: &mut Canvas, text: &mut Text, s: &str, cx: f32, y: f32, size: f32, w: Weight, ink: Color, around: Color) {
    let x = cx - text.width(s, size, w) / 2.0;
    let d = 1.0;
    for (dx, dy) in [(-d, 0.0), (d, 0.0), (0.0, -d), (0.0, d), (-d, -d), (d, -d), (-d, d), (d, d)] {
        text.draw(cv, s, x + dx, y + dy, size, w, around);
    }
    text.draw(cv, s, x, y, size, w, ink);
}

/// Breaks a long name in two near its middle.
fn two_lines(s: &str) -> (&str, Option<&str>) {
    if s.chars().count() <= 16 {
        return (s, None);
    }
    let mid = s.len() / 2;
    let cut = s.char_indices().filter(|(_, c)| *c == ' ').min_by_key(|(i, _)| i.abs_diff(mid));
    match cut {
        Some((i, _)) if i > 3 && s.len() - i > 3 => (&s[..i], Some(&s[i + 1..])),
        _ => (s, None),
    }
}

fn place_size(class: u8, rank: u8, zoom: f32) -> Option<f32> {
    let near = |from: f32, to: f32, a: f32, b: f32| a + (b - a) * ((zoom - from) / (to - from)).clamp(0.0, 1.0);
    match class {
        place::COUNTRY => (zoom < 7.5 && (rank as f32) < 2.5 + zoom).then(|| near(2.0, 6.0, 11.0, 16.0)),
        place::STATE => ((5.0..8.0).contains(&zoom) && (rank as f32) < zoom).then_some(11.0),
        place::CITY => ((rank as f32) < 1.6 * zoom - 2.0 && zoom < 14.5).then(|| near(5.0, 12.0, 12.0, 19.0) - (rank as f32 - 4.0).clamp(0.0, 4.0) * 0.6),
        place::TOWN => (zoom >= 8.0 && (rank as f32) < 2.0 * zoom - 6.0 && zoom < 15.5).then(|| near(8.0, 14.0, 11.5, 16.0)),
        place::VILLAGE => (zoom >= 10.5).then(|| near(11.0, 15.0, 11.0, 14.0)),
        place::SUBURB => (zoom >= 11.5 && zoom < 16.5).then(|| near(12.0, 15.0, 10.5, 12.5)),
        _ => (zoom >= 13.0).then_some(11.0),
    }
}

fn labels(pm: &mut Pixmap, spots: &[Spot], k: f32, zoom: f32, pal: &Palette, text: &mut Text) {
    let (w, h) = ((pm.width() as f32 / k).ceil(), (pm.height() as f32 / k).ceil());
    let mut taken = Taken::default();
    let inside = |p: (f32, f32)| p.0 > 4.0 && p.1 > 4.0 && p.0 < w - 4.0 && p.1 < h - 4.0;
    // Everything below is in logical pixels.
    let points = |layer: Layer| {
        spots.iter().flat_map(move |s| {
            s.tile.layer(layer).iter().filter(|f| f.geom == Geom::Point && s.shows(&f.bbox)).filter_map(move |f| {
                let p = s.at(*s.tile.rings(f).next()?.first()?);
                Some((s, f, (p.0 / k, p.1 / k)))
            })
        })
    };
    let mut places: Vec<Place> = points(Layer::Place)
        .filter(|(_, _, p)| inside(*p))
        .filter_map(|(s, f, at)| Some(Place { name: s.tile.name(f.name)?, class: f.class, rank: f.rank, capital: f.flag, at }))
        .collect();
    places.sort_by_key(|p| (p.class, !p.capital, p.rank));
    let mut cv = Canvas::scaled(pm.as_mut(), 0, 0, w as u32, h as u32, k);
    for p in &places {
        let Some(size) = place_size(p.class, if p.capital { p.rank.min(1) } else { p.rank }, zoom) else { continue };
        let weight = if p.class <= place::TOWN { Weight::Medium } else { Weight::Regular };
        let ink = if p.class <= place::TOWN { pal.ink } else { pal.faint };
        // A place split over two tiles, or named twice, shows once.
        let (a, b) = two_lines(p.name);
        let lw = text.width(a, size, weight).max(b.map_or(0.0, |b| text.width(b, size, weight)));
        let lh = size * if b.is_some() { 2.3 } else { 1.2 };
        let r = (p.at.0 - lw / 2.0 - 4.0, p.at.1 - lh / 2.0 - 3.0, lw + 8.0, lh + 6.0);
        if !taken.take(r) {
            continue;
        }
        let y = p.at.1 - lh / 2.0 + size * 0.95;
        halo(&mut cv, text, a, p.at.0, y, size, weight, ink, pal.halo);
        if let Some(b) = b {
            halo(&mut cv, text, b, p.at.0, y + size * 1.12, size, weight, ink, pal.halo);
        }
    }
    if zoom >= 9.0 {
        for (s, f, p) in points(Layer::WaterName).filter(|(_, f, p)| inside(*p) && (f.class == 0 || zoom >= 16.0)) {
            let Some(name) = s.tile.name(f.name) else { continue };
            let lw = text.width(name, 12.0, Weight::Italic);
            if taken.take((p.0 - lw / 2.0 - 4.0, p.1 - 9.0, lw + 8.0, 18.0)) {
                halo(&mut cv, text, name, p.0, p.1 + 4.0, 12.0, Weight::Italic, pal.water_ink, pal.water);
            }
        }
    }
    shields(&mut cv, spots, (w, h), k, zoom, pal, text, &mut taken);
    if zoom >= 11.0 {
        for (s, f, p) in points(Layer::Peak).filter(|(_, f, p)| inside(*p) && (f.rank as f32) < zoom - 10.0) {
            let Some(name) = s.tile.name(f.name) else { continue };
            let lw = text.width(name, 11.0, Weight::Regular);
            if taken.take((p.0 - lw / 2.0 - 3.0, p.1 - 7.0, lw + 6.0, 24.0)) {
                lite_ui::icon::draw(&mut cv, "ui/chevron-up", p.0, p.1 - 1.0, 11.0, pal.faint);
                halo(&mut cv, text, name, p.0, p.1 + 14.0, 11.0, Weight::Regular, pal.faint, pal.halo);
            }
        }
    }
    if zoom >= 13.0 {
        street_names(&mut cv, spots, (w, h), k, zoom, pal, text, &mut taken);
    }
    if zoom >= 15.0 {
        // The well known ones first, more as the map comes nearer.
        let most = 6.0 * 2.2f32.powf(zoom - 14.5);
        let mut list: Vec<_> = points(Layer::Poi).filter(|(_, f, p)| inside(*p) && (f.rank as f32) <= most).collect();
        list.sort_by_key(|(_, f, _)| f.rank);
        for (s, f, p) in list {
            let Some(name) = s.tile.name(f.name) else { continue };
            let (a, b) = two_lines(name);
            let lw = text.width(a, 11.0, Weight::Regular).max(b.map_or(0.0, |b| text.width(b, 11.0, Weight::Regular)));
            let lh = if b.is_some() { 36.0 } else { 24.0 };
            if !taken.take((p.0 - lw / 2.0 - 5.0, p.1 - 5.0, lw + 10.0, lh)) {
                continue;
            }
            fill_circle(&mut cv, p.0, p.1, 3.5, pal.halo);
            fill_circle(&mut cv, p.0, p.1, 2.4, pal.poi);
            halo(&mut cv, text, a, p.0, p.1 + 14.0, 11.0, Weight::Regular, pal.poi, pal.halo);
            if let Some(b) = b {
                halo(&mut cv, text, b, p.0, p.1 + 26.0, 11.0, Weight::Regular, pal.poi, pal.halo);
            }
        }
    }
    if zoom >= 17.0 {
        for (s, f, p) in points(Layer::HouseNumber).filter(|(_, _, p)| inside(*p)) {
            let Some(n) = s.tile.name(f.name) else { continue };
            let lw = text.width(n, 10.0, Weight::Regular);
            if taken.take((p.0 - lw / 2.0 - 2.0, p.1 - 7.0, lw + 4.0, 13.0)) {
                text.draw_center(&mut cv, n, p.0, p.1 + 3.5, 10.0, Weight::Regular, pal.faint);
            }
        }
    }
}

/// The numbers of the big roads, on small plates, far enough from each other.
#[allow(clippy::too_many_arguments)]
fn shields(cv: &mut Canvas, spots: &[Spot], (w, h): (f32, f32), k: f32, zoom: f32, pal: &Palette, text: &mut Text, taken: &mut Taken) {
    if zoom < 7.0 {
        return;
    }
    let most = if zoom < 9.0 { road::MOTORWAY } else if zoom < 11.0 { road::TRUNK } else { road::PRIMARY };
    let mut done: Vec<(&str, f32, f32)> = Vec::new();
    for class in 0..=most {
        for s in spots {
            for f in s.tile.layer(Layer::RoadName).iter().filter(|f| f.class == class && s.shows(&f.bbox)) {
                let Some(name) = s.tile.name(f.refs).filter(|r| r.len() <= 8) else { continue };
                let Some(ring) = s.tile.rings(f).max_by_key(|r| r.len()) else { continue };
                let p = s.at(ring[ring.len() / 2]);
                let p = (p.0 / k, p.1 / k);
                if p.0 < 20.0 || p.1 < 20.0 || p.0 > w - 20.0 || p.1 > h - 20.0 {
                    continue;
                }
                if done.iter().any(|d| d.0 == name && (d.1 - p.0).hypot(d.2 - p.1) < 260.0) {
                    continue;
                }
                let lw = text.width(name, 10.0, Weight::Medium);
                let r = (p.0 - lw / 2.0 - 4.0, p.1 - 7.0, lw + 8.0, 14.0);
                if !taken.take(lite_ui::geom::inflate(r, 3.0)) {
                    continue;
                }
                done.push((name, p.0, p.1));
                fill_rrect(cv, r.0 - 1.0, r.1 - 1.0, r.2 + 2.0, r.3 + 2.0, 4.0, lite_ui::color::fade(pal.shield.1, 0.55));
                fill_rrect(cv, r.0, r.1, r.2, r.3, 3.0, pal.shield.0);
                text.draw_center(cv, name, p.0, p.1 + 3.6, 10.0, Weight::Medium, pal.shield.1);
            }
        }
    }
}

/// The longest nearly straight run of a line: its ends and length.
fn straight(points: &[(f32, f32)]) -> Option<((f32, f32), (f32, f32), f32)> {
    let mut best: Option<((f32, f32), (f32, f32), f32)> = None;
    let mut a = 0;
    for b in 1..points.len() {
        // Every point between must stay near the chord.
        loop {
            let (p, q) = (points[a], points[b]);
            let len = (q.0 - p.0).hypot(q.1 - p.1);
            let bent = len > 0.0 && points[a + 1..b].iter().any(|m| ((q.0 - p.0) * (p.1 - m.1) - (p.0 - m.0) * (q.1 - p.1)).abs() / len > 2.5);
            if !bent {
                if best.is_none_or(|x| len > x.2) {
                    best = Some((p, q, len));
                }
                break;
            }
            a += 1;
        }
    }
    best
}

/// Street names along their streets, where a straight run is long enough.
#[allow(clippy::too_many_arguments)]
fn street_names(cv: &mut Canvas, spots: &[Spot], (w, h): (f32, f32), k: f32, zoom: f32, pal: &Palette, text: &mut Text, taken: &mut Taken) {
    let mut found: Vec<(u8, &str, (f32, f32), (f32, f32), f32)> = Vec::new();
    let mut pts = Vec::new();
    for s in spots {
        for f in s.tile.layer(Layer::RoadName).iter().filter(|f| zoom >= road_from(f.class) + 1.0 && f.class <= road::PATH && s.shows(&f.bbox)) {
            let Some(name) = s.tile.name(f.name) else { continue };
            for ring in s.tile.rings(f) {
                pts.clear();
                pts.extend(ring.iter().map(|&p| s.at(p)).map(|p| (p.0 / k, p.1 / k)));
                if let Some((a, b, len)) = straight(&pts).filter(|s| s.2 > 40.0) {
                    found.push((f.class, name, a, b, len));
                }
            }
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0).then(b.4.total_cmp(&a.4)));
    let mut done: Vec<(&str, f32, f32)> = Vec::new();
    for (class, name, a, b, len) in found {
        let size = if class <= road::SECONDARY { 11.5 } else { 10.5 };
        let lw = text.width(name, size, Weight::Regular);
        if lw + 10.0 > len {
            continue;
        }
        let (cx, cy) = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
        if cx < 0.0 || cy < 0.0 || cx > w || cy > h || done.iter().any(|d| d.0 == name && (d.1 - cx).hypot(d.2 - cy) < 220.0) {
            continue;
        }
        let mut angle = (b.1 - a.1).atan2(b.0 - a.0).to_degrees();
        if angle > 90.0 {
            angle -= 180.0;
        } else if angle <= -90.0 {
            angle += 180.0;
        }
        let (sin, cos) = angle.to_radians().sin_cos();
        let (bw, bh) = (lw * cos.abs() + size * sin.abs() + 4.0, lw * sin.abs() + size * cos.abs() + 4.0);
        let r = (cx - bw / 2.0, cy - bh / 2.0, bw, bh);
        // A slanted name's box is mostly empty: its middle parts are what
        // must be free.
        let n = (lw / 14.0).ceil().max(1.0) as i32;
        let part = |i: i32| {
            let t = (i as f32 + 0.5) / n as f32 - 0.5;
            (cx + t * lw * cos - 8.0, cy + t * lw * sin - 8.0, 16.0, 16.0)
        };
        if angle.abs() < 3.0 {
            if !taken.take(r) {
                continue;
            }
            halo(cv, text, name, cx, (cy + size * 0.36).round(), size, Weight::Regular, pal.faint, pal.halo);
        } else {
            if !(0..n).all(|i| taken.free(part(i))) {
                continue;
            }
            (0..n).for_each(|i| {
                taken.take(part(i));
            });
            slanted(cv, text, name, (cx, cy), angle, size, lw, pal);
        }
        done.push((name, cx, cy));
    }
}

/// A name drawn level on a scrap of its own, then turned.
#[allow(clippy::too_many_arguments)]
fn slanted(cv: &mut Canvas, text: &mut Text, s: &str, at: (f32, f32), angle: f32, size: f32, lw: f32, pal: &Palette) {
    let k = cv.scale();
    // Twice as fine at scale 1: turning softens the letters.
    let fine = if k < 1.5 { 2.0 } else { 1.0 };
    let q = k * fine;
    let (w, h) = (lw + 8.0, size * 1.6 + 4.0);
    let Some(mut scrap) = Pixmap::new((w * q).ceil() as u32, (h * q).ceil() as u32) else { return };
    {
        let mut sub = Canvas::scaled(scrap.as_mut(), 0, 0, w.ceil() as u32, h.ceil() as u32, q);
        halo(&mut sub, text, s, w / 2.0, h / 2.0 + size * 0.36, size, Weight::Regular, pal.faint, pal.halo);
    }
    let t = Transform::from_scale(1.0 / q, 1.0 / q).post_translate(-w / 2.0, -h / 2.0).post_rotate(angle).post_translate(at.0, at.1);
    let t = t.post_concat(cv.offset());
    cv.pixmap_mut().draw_pixmap(0, 0, scrap.as_ref(), &PixmapPaint { quality: FilterQuality::Bilinear, ..PixmapPaint::default() }, t, None);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn want(zoom: f64, bearing: f64) -> Wanted {
        Wanted { camera: Camera { bearing, ..Camera::at(9.19, 45.4642, zoom) }, w: 1000.0, h: 700.0 }
    }

    #[test]
    fn a_picture_needs_few_tiles_its_middle_first() {
        for z in [3.0, 8.5, 13.9, 14.0, 17.5] {
            let k = keys(&want(z, 0.0));
            assert!((1..=20).contains(&k.len()), "{} tiles at {z}", k.len());
            assert!(k.iter().all(|k| k.z == (z.floor() as u8).min(14)));
        }
        let k = keys(&want(12.0, 0.0));
        let n = (1u32 << 12) as f64;
        let c = want(12.0, 0.0).camera;
        assert_eq!((k[0].x, k[0].y), ((c.x * n) as u32, (c.y * n) as u32));
        // The whole world, no tile twice.
        let w = keys(&Wanted { camera: Camera::at(179.0, 0.0, 1.0), w: 3000.0, h: 1000.0 });
        assert_eq!(w.len(), 4);
    }

    #[test]
    fn the_longest_straight_run_carries_the_name() {
        let (a, b, len) = straight(&[(0.0, 0.0), (10.0, 0.0), (10.0, 50.0), (10.5, 90.0), (60.0, 90.0)]).unwrap();
        assert_eq!((a, b), ((10.0, 0.0), (10.5, 90.0)));
        assert!((len - 90.0).abs() < 0.1);
        assert!(straight(&[(0.0, 0.0)]).is_none());
    }

    #[test]
    fn long_names_break_near_the_middle() {
        assert_eq!(two_lines("Duomo"), ("Duomo", None));
        assert_eq!(two_lines("Pinacoteca di Brera e museo"), ("Pinacoteca di", Some("Brera e museo")));
        assert_eq!(two_lines("Donaudampfschifffahrt"), ("Donaudampfschifffahrt", None));
    }

    #[test]
    fn a_road_is_where_it_should_be_turned_or_not() {
        // One primary road through the middle of the tile, west to east.
        let mut t = Tile { points: vec![(0, 2048), (4096, 2048)], parts: vec![(0, 2)], ..Tile::default() };
        t.features.push(Feature { layer: Layer::Road, class: road::PRIMARY, geom: Geom::Line, rank: 255, flag: false, name: None, refs: None, parts: (0, 1), bbox: [0, 2048, 4096, 2048] });
        let key = Key { z: 14, x: 8000, y: 6000 };
        let n = (1u32 << 14) as f64;
        let cam = Camera { x: (key.x as f64 + 0.5) / n, y: (key.y as f64 + 0.5) / n, zoom: 16.0, bearing: 0.0 };
        let mut text = Text::new();
        let tile = Arc::new(t);
        for (bearing, on, off) in [(0.0, (10, 60), (60, 10)), (90.0, (60, 10), (10, 60))] {
            let w = Wanted { camera: Camera { bearing, ..cam }, w: 120.0, h: 120.0 };
            let p = draw(&w, 1.0, Look::Color, &[Piece { key, from: key, tile: tile.clone() }], &[], &mut text).unwrap();
            let is_road = |(x, y): (u32, u32)| p.pm.pixel(x, y).unwrap().demultiply() != hex(0xf8f4f0).to_color_u8();
            assert!(is_road(on) && !is_road(off), "bearing {bearing}");
        }
        // The parent's data stands in for a missing child.
        let child = Key { z: 15, x: 16000, y: 12000 };
        let w = Wanted { camera: Camera { zoom: 16.0, ..cam }, w: 120.0, h: 120.0 };
        let p = draw(&w, 1.0, Look::Color, &[Piece { key: child, from: key, tile }], &[], &mut text).unwrap();
        assert!(p.pm.pixel(10, 60).unwrap().demultiply() != hex(0xf8f4f0).to_color_u8());
    }
}
