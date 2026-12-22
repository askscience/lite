//! The city's voxel models, as recipes: houses, villas and shops, trees and
//! street furniture, cars and bicycles, stages and screens.
//!
//! Every model is drawn at the game's one voxel size, 4 cm ([`VOXEL`]), the
//! size the people are sculpted at, so a window frame, a bench slat and a
//! nose are made of the same little cubes.
//!
//! This file is not part of the game: `build.rs` compiles it, runs every
//! recipe and meshes the result once (`voxmesh.rs`), and the game embeds the
//! faces. A recipe works in MagicaVoxel's axes, which read well for
//! buildings: `x` right, `y` back (the front of a model is its low-`y`
//! side), `z` up; [`B::grid`] turns the result to the game's.
//!
//! To add a model: write a function that returns a [`B`], add it to
//! [`all`].

#![allow(clippy::too_many_arguments)]

use crate::beacons::{CAB_BEACONS, CAR_K, CAR_W, POLICE_BEACONS, TL_LAMPS_Z, TL_PEOPLE_Z, TL_SIZE};
use crate::voxmesh::{Grid, VOXEL};

// ── The palette ──────────────────────────────────────────────────────────
//
// One pastel family. Index 0 is "no voxel". Entries marked `true` glow at
// night (windows with the light on, lamps, headlights, the cinema screen).

macro_rules! palette {
    ($($name:ident = $rgb:expr, $glow:expr;)*) => {
        palette!(@index 1u8; $($name,)*);
        const PALETTE: &[([u8; 3], bool)] = &[$(($rgb, $glow),)*];
    };
    (@index $n:expr; $first:ident, $($rest:ident,)*) => {
        pub const $first: u8 = $n;
        palette!(@index $n + 1; $($rest,)*);
    };
    (@index $n:expr;) => {};
}

palette! {
    ROSE = [246, 168, 182], false;
    PEACH = [252, 196, 140], false;
    SKY = [150, 200, 245], false;
    LILAC = [184, 168, 240], false;
    MINT = [140, 220, 186], false;
    CREAM = [252, 224, 150], false;
    ROOF_RED = [226, 104, 112], false;
    ROOF_BLUE = [92, 146, 214], false;
    ROOF_GREEN = [96, 180, 136], false;
    GLASS = [110, 170, 224], false;
    GLASS_LIT = [124, 178, 226], true;
    DOOR = [140, 92, 80], false;
    TRIM = [255, 250, 244], false;
    STONE = [222, 214, 200], false;
    ASPHALT = [122, 126, 144], false;
    LINE = [247, 245, 230], false;
    METAL = [86, 92, 120], false;
    LAMP = [255, 246, 200], true;
    LEAF = [110, 196, 110], false;
    LEAF_DARK = [72, 160, 90], false;
    BARK = [150, 104, 80], false;
    WOOD = [206, 146, 96], false;
    INK = [52, 52, 68], false;
    AWNING = [250, 160, 80], false;
    FLOWER = [246, 110, 160], false;
    ROOF_RED_DARK = [200, 86, 98], false;
    ROOF_BLUE_DARK = [76, 124, 192], false;
    ROOF_GREEN_DARK = [78, 156, 116], false;
    POLICE = [52, 92, 196], false;
    WHITE = [250, 250, 252], false;
    BLACK = [44, 44, 56], false;
    SIREN_RED = [246, 72, 86], false;
    SIREN_BLUE = [70, 136, 252], false;
    CHROME = [206, 212, 224], false;
    HEADLIGHT = [255, 250, 226], true;
    TAILLIGHT = [232, 64, 76], false;
    GRASS = [134, 206, 128], false;
    HEDGE = [84, 168, 104], false;
    STAGE = [86, 80, 110], false;
    SCREEN = [240, 242, 252], true;
    GOLD = [244, 204, 96], false;
    DOOR_DARK = [112, 72, 64], false;
    WATER = [138, 196, 240], false;
    YELLOW = [255, 214, 90], false;
    BULB = [255, 226, 150], true;
    LIME = [190, 230, 120], false;
    DIM_RED = [118, 52, 62], false;
    DIM_YELLOW = [124, 104, 56], false;
    DIM_GREEN = [52, 104, 72], false;
    KOI = [246, 124, 64], false;
    DUCK_BROWN = [156, 116, 88], false;
    DUCK_GREEN = [52, 128, 92], false;
    PIGEON = [150, 156, 178], false;
    PIGEON_DARK = [112, 118, 146], false;
    GULL_GREY = [196, 202, 214], false;
    SQUIRREL = [196, 112, 64], false;
}

/// How many voxels make `metres`.
pub fn v(metres: f32) -> i32 {
    (metres / VOXEL).round() as i32
}

// ── The builder ──────────────────────────────────────────────────────────

/// A box of voxels being built, addressed (`x` right, `y` back, `z` up).
pub struct B {
    pub sx: i32,
    pub sy: i32,
    pub sz: i32,
    cells: Vec<u8>,
}

impl B {
    pub fn new(sx: i32, sy: i32, sz: i32) -> Self {
        Self {
            sx,
            sy,
            sz,
            cells: vec![0; (sx * sy * sz) as usize],
        }
    }

    fn inside(&self, x: i32, y: i32, z: i32) -> bool {
        x >= 0 && y >= 0 && z >= 0 && x < self.sx && y < self.sy && z < self.sz
    }

    pub fn set(&mut self, x: i32, y: i32, z: i32, c: u8) {
        if self.inside(x, y, z) {
            let i = (x + self.sx * (y + self.sy * z)) as usize;
            self.cells[i] = c;
        }
    }

    pub fn get(&self, x: i32, y: i32, z: i32) -> u8 {
        if self.inside(x, y, z) {
            self.cells[(x + self.sx * (y + self.sy * z)) as usize]
        } else {
            0
        }
    }

    /// Fill the box between two corners (inclusive), `0` to clear.
    pub fn fill(&mut self, x0: i32, y0: i32, z0: i32, x1: i32, y1: i32, z1: i32, c: u8) {
        let (xa, xb) = (x0.min(x1).max(0), x0.max(x1).min(self.sx - 1));
        let (ya, yb) = (y0.min(y1).max(0), y0.max(y1).min(self.sy - 1));
        let (za, zb) = (z0.min(z1).max(0), z0.max(z1).min(self.sz - 1));
        for z in za..=zb {
            for y in ya..=yb {
                let row = (self.sx * (y + self.sy * z)) as usize;
                for x in xa..=xb {
                    self.cells[row + x as usize] = c;
                }
            }
        }
    }

    /// Fill where `keep` holds, within a box; points are voxel centres.
    pub fn shape(
        &mut self,
        lo: [i32; 3],
        hi: [i32; 3],
        c: u8,
        keep: impl Fn(f32, f32, f32) -> bool,
    ) {
        for z in lo[2].max(0)..=hi[2].min(self.sz - 1) {
            for y in lo[1].max(0)..=hi[1].min(self.sy - 1) {
                for x in lo[0].max(0)..=hi[0].min(self.sx - 1) {
                    if keep(x as f32 + 0.5, y as f32 + 0.5, z as f32 + 0.5) {
                        self.set(x, y, z, c);
                    }
                }
            }
        }
    }

    /// An ellipsoid about `c` (in voxels) with radii `r`.
    pub fn ball(&mut self, c: [f32; 3], r: [f32; 3], col: u8) {
        let lo = [0, 1, 2].map(|i| (c[i] - r[i]).floor() as i32);
        let hi = [0, 1, 2].map(|i| (c[i] + r[i]).ceil() as i32);
        self.shape(lo, hi, col, |x, y, z| {
            let d = [(x - c[0]) / r[0], (y - c[1]) / r[1], (z - c[2]) / r[2]];
            d[0] * d[0] + d[1] * d[1] + d[2] * d[2] <= 1.0
        });
    }

    /// A rounded box: a "superellipsoid" with flat faces and soft edges.
    /// Leaves and bushes are made of these: their faces merge into big
    /// rectangles, where a ball would be a staircase of thousands.
    pub fn lump(&mut self, c: [f32; 3], r: [f32; 3], col: u8) {
        let lo = [0, 1, 2].map(|i| (c[i] - r[i]).floor() as i32);
        let hi = [0, 1, 2].map(|i| (c[i] + r[i]).ceil() as i32);
        self.shape(lo, hi, col, |x, y, z| {
            let d = [(x - c[0]) / r[0], (y - c[1]) / r[1], (z - c[2]) / r[2]];
            d[0].powi(4) + d[1].powi(4) + d[2].powi(4) <= 1.0
        });
    }

    /// An upright cylinder about (`cx`, `cy`) from `z0` to `z1`.
    pub fn cyl_z(&mut self, cx: f32, cy: f32, r: f32, z0: i32, z1: i32, col: u8) {
        let lo = [(cx - r).floor() as i32, (cy - r).floor() as i32, z0];
        let hi = [(cx + r).ceil() as i32, (cy + r).ceil() as i32, z1];
        self.shape(lo, hi, col, |x, y, _| {
            (x - cx).powi(2) + (y - cy).powi(2) <= r * r
        });
    }

    /// A ring (an upright tube) between radii `inner` and `outer`.
    pub fn ring_z(&mut self, cx: f32, cy: f32, inner: f32, outer: f32, z0: i32, z1: i32, col: u8) {
        let lo = [(cx - outer).floor() as i32, (cy - outer).floor() as i32, z0];
        let hi = [(cx + outer).ceil() as i32, (cy + outer).ceil() as i32, z1];
        self.shape(lo, hi, col, |x, y, _| {
            let d = (x - cx).powi(2) + (y - cy).powi(2);
            d <= outer * outer && d >= inner * inner
        });
    }

    /// A cylinder lying along `x`, about (`cy`, `cz`).
    pub fn cyl_x(&mut self, cy: f32, cz: f32, r: f32, x0: i32, x1: i32, col: u8) {
        let lo = [x0, (cy - r).floor() as i32, (cz - r).floor() as i32];
        let hi = [x1, (cy + r).ceil() as i32, (cz + r).ceil() as i32];
        self.shape(lo, hi, col, |_, y, z| {
            (y - cy).powi(2) + (z - cz).powi(2) <= r * r
        });
    }

    /// A box with its upright edges rounded off.
    pub fn rounded(
        &mut self,
        x0: i32,
        y0: i32,
        z0: i32,
        x1: i32,
        y1: i32,
        z1: i32,
        col: u8,
        r: f32,
    ) {
        let (fx0, fy0, fx1, fy1) = (x0 as f32, y0 as f32, x1 as f32 + 1.0, y1 as f32 + 1.0);
        self.shape([x0, y0, z0], [x1, y1, z1], col, |x, y, _| {
            let dx = (fx0 + r - x).max(x - (fx1 - r)).max(0.0);
            let dy = (fy0 + r - y).max(y - (fy1 - r)).max(0.0);
            dx * dx + dy * dy <= r * r
        });
    }

    /// A straight bar from `a` to `b`, `thick` voxels each way across.
    pub fn bar(&mut self, a: [f32; 3], b: [f32; 3], thick: i32, col: u8) {
        let steps = (0..3).map(|k| (b[k] - a[k]).abs()).fold(0.0, f32::max) as i32 * 2 + 1;
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let p = [0, 1, 2].map(|k| (a[k] + (b[k] - a[k]) * t).floor() as i32);
            self.fill(
                p[0] - thick,
                p[1] - thick,
                p[2] - thick,
                p[0] + thick,
                p[1] + thick,
                p[2] + thick,
                col,
            );
        }
    }

    /// Recolour every filled voxel for which `pick` gives a colour.
    pub fn repaint(&mut self, pick: impl Fn(i32, i32, i32, u8) -> Option<u8>) {
        for z in 0..self.sz {
            for y in 0..self.sy {
                for x in 0..self.sx {
                    let c = self.get(x, y, z);
                    if c != 0 {
                        if let Some(n) = pick(x, y, z, c) {
                            self.set(x, y, z, n);
                        }
                    }
                }
            }
        }
    }

    /// Copy another model in, moved by (`dx`, `dy`, `dz`).
    pub fn paste(&mut self, other: &B, dx: i32, dy: i32, dz: i32) {
        for z in 0..other.sz {
            for y in 0..other.sy {
                for x in 0..other.sx {
                    let c = other.get(x, y, z);
                    if c != 0 {
                        self.set(x + dx, y + dy, z + dz, c);
                    }
                }
            }
        }
    }

    /// The model in the game's axes (`y` up, front towards `-z`), with the
    /// palette.
    pub fn grid(&self) -> Grid {
        let mut grid = Grid::empty([self.sx as u32, self.sz as u32, self.sy as u32]);
        for (i, (rgb, glow)) in PALETTE.iter().enumerate() {
            grid.palette[i + 1] = *rgb;
            grid.glow[i + 1] = *glow;
        }
        for z in 0..self.sz {
            for y in 0..self.sy {
                for x in 0..self.sx {
                    let c = self.get(x, y, z);
                    if c != 0 {
                        grid.set(x as u32, z as u32, y as u32, c);
                    }
                }
            }
        }
        grid
    }
}

/// A small, fixed hash for recipes that want variety (which windows are
/// lit, where a flower goes) without chance.
fn hash(a: i32, b: i32, c: i32) -> u32 {
    let mut h = (a as u32).wrapping_mul(0x9E37_79B1)
        ^ (b as u32).wrapping_mul(0x85EB_CA77)
        ^ (c as u32).wrapping_mul(0xC2B2_AE3D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^ (h >> 12)
}

/// A designed shape drawn at a coarser unit: boxes and curves are given in
/// design voxels (`k` fine voxels each) and land on the fine grid. Used for
/// small things whose proportions were drawn on a coarse grid; the curves
/// come out smooth at 4 cm.
struct D<'a> {
    b: &'a mut B,
    k: f32,
}

impl D<'_> {
    fn lo(&self, a: i32) -> i32 {
        (a as f32 * self.k).round() as i32
    }

    fn hi(&self, a: i32) -> i32 {
        ((a + 1) as f32 * self.k).round() as i32 - 1
    }

    fn bx(&mut self, x0: i32, y0: i32, z0: i32, x1: i32, y1: i32, z1: i32, c: u8) {
        let (x0, x1) = (x0.min(x1), x0.max(x1));
        let (y0, y1) = (y0.min(y1), y0.max(y1));
        let (z0, z1) = (z0.min(z1), z0.max(z1));
        let (a, b, cz) = (self.lo(x0), self.lo(y0), self.lo(z0));
        let (d, e, f) = (self.hi(x1), self.hi(y1), self.hi(z1));
        self.b.fill(a, b, cz, d, e, f, c);
    }

    fn set(&mut self, x: i32, y: i32, z: i32, c: u8) {
        self.bx(x, y, z, x, y, z, c);
    }

    /// Fill where `keep` holds for the point in design units (a design
    /// voxel's centre is at its integer coordinates, as in the old recipes).
    fn shape(&mut self, lo: [i32; 3], hi: [i32; 3], c: u8, keep: impl Fn(f32, f32, f32) -> bool) {
        let k = self.k;
        let flo = [self.lo(lo[0]), self.lo(lo[1]), self.lo(lo[2])];
        let fhi = [self.hi(hi[0]), self.hi(hi[1]), self.hi(hi[2])];
        self.b.shape(flo, fhi, c, |x, y, z| {
            keep(x / k - 0.5, y / k - 0.5, z / k - 0.5)
        });
    }
}

// ── Buildings ────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum Roof {
    /// A flat roof behind a parapet.
    Flat,
    /// Two slopes of tiles, the ridge along the front.
    Gable,
}

#[derive(Clone)]
struct House {
    wall: u8,
    roof: u8,
    /// Storeys above the ground floor.
    floors: i32,
    width: i32,
    depth: i32,
    shop: bool,
    awning: u8,
    sign: Option<u8>,
    boxes: Option<u8>,
    balconies: &'static [(i32, i32)],
    shutters: Option<u8>,
    climber: Option<bool>,
    chimney: bool,
    garden: bool,
    band: u8,
    roof_kind: Roof,
    /// Which windows have the light on at night (out of 10).
    lit: u32,
    /// A number of its own, for variety.
    salt: i32,
}

impl House {
    fn new(wall: u8, roof: u8, floors: i32) -> Self {
        Self {
            wall,
            roof,
            floors,
            width: 160,
            depth: 150,
            shop: false,
            awning: AWNING,
            sign: None,
            boxes: None,
            balconies: &[],
            shutters: None,
            climber: None,
            chimney: false,
            garden: false,
            band: TRIM,
            roof_kind: Roof::Flat,
            lit: 4,
            salt: 0,
        }
    }
}

fn dark_of(roof: u8) -> u8 {
    match roof {
        ROOF_RED => ROOF_RED_DARK,
        ROOF_BLUE => ROOF_BLUE_DARK,
        ROOF_GREEN => ROOF_GREEN_DARK,
        other => other,
    }
}

/// Room in front of the wall for awnings, balconies, sills and steps.
const FRONT: i32 = 18;
const GROUND: i32 = 62;
const STOREY: i32 = 54;
const OVER: i32 = 3;

/// A window in the front wall: a frame standing out, glass set back with a
/// cross of glazing bars, a stone sill. `(x, z)` is the opening's lower
/// left corner; `y0` the wall's face.
fn window(b: &mut B, x: i32, z: i32, w: i32, h: i32, y0: i32, glass: u8, frame: u8, outward: i32) {
    // `outward` is -1 for a wall facing low y (the front), +1 for the back.
    let face = |d: i32| y0 + outward * d;
    // The opening, three voxels deep, then the glass.
    b.fill(x, face(0), z, x + w - 1, face(-2), z + h - 1, 0);
    b.fill(x, face(-3), z, x + w - 1, face(-3), z + h - 1, glass);
    // Glazing bars.
    let mid = x + w / 2;
    b.fill(mid, face(-2), z, mid, face(-2), z + h - 1, frame);
    let bar = z + h * 2 / 3;
    b.fill(x, face(-2), bar, x + w - 1, face(-2), bar, frame);
    // The frame: two voxels round the opening, one proud of the wall.
    b.fill(x - 2, face(1), z - 1, x - 1, face(1), z + h + 1, frame);
    b.fill(x + w, face(1), z - 1, x + w + 1, face(1), z + h + 1, frame);
    b.fill(x - 2, face(1), z + h, x + w + 1, face(1), z + h + 1, frame);
    // The sill.
    b.fill(x - 3, face(1), z - 3, x + w + 2, face(3), z - 2, STONE);
}

/// A plain window in a side wall (along y at `x0`, facing `outward` in x).
fn side_window(b: &mut B, x0: i32, y: i32, z: i32, w: i32, h: i32, glass: u8, outward: i32) {
    let face = |d: i32| x0 + outward * d;
    b.fill(face(0), y, z, face(-2), y + w - 1, z + h - 1, 0);
    b.fill(face(-3), y, z, face(-3), y + w - 1, z + h - 1, glass);
    b.fill(face(-2), y + w / 2, z, face(-2), y + w / 2, z + h - 1, TRIM);
    b.fill(face(0), y - 2, z - 3, face(2), y + w + 1, z - 2, STONE);
}

fn building(h: &House) -> B {
    let roof_room = match h.roof_kind {
        Roof::Flat => {
            if h.garden || h.chimney {
                44
            } else {
                14
            }
        }
        Roof::Gable => h.depth / 2 + 16,
    };
    let top = GROUND + h.floors * STOREY;
    let mut b = B::new(h.width + 2 * OVER, h.depth + FRONT + OVER, top + roof_room);
    let (x0, y0, x1, y1) = (OVER, FRONT, OVER + h.width - 1, FRONT + h.depth - 1);
    // Solid: only faces next to air are meshed, so a hollow building would
    // be drawn twice, outside and in.
    b.fill(x0, y0, 0, x1, y1, top - 1, h.wall);
    // A plinth of stone.
    b.fill(x0 - 1, y0 - 1, 0, x1 + 1, y1 + 1, 5, STONE);
    // Bands between storeys, standing out a voxel all round.
    for f in 0..=h.floors {
        let z = GROUND - 3 + f * STOREY;
        if f == h.floors && h.roof_kind == Roof::Flat {
            break;
        }
        b.fill(x0 - 1, y0 - 1, z, x1 + 1, y1 + 1, z + 2, h.band);
        b.fill(x0, y0, z, x1, y1, z + 2, h.band);
    }
    // Upper storeys: windows on every side.
    let (ww, wh) = (24, 32);
    let columns: Vec<i32> = {
        let n = (h.width - 20) / 44;
        let n = n.max(2);
        let step = h.width / n;
        (0..n).map(|i| x0 + step * i + (step - ww) / 2).collect()
    };
    let sides: Vec<i32> = {
        let n = ((h.depth - 30) / 50).max(1);
        let step = h.depth / (n + 1);
        (1..=n).map(|i| y0 + step * i - ww / 2).collect()
    };
    for f in 0..h.floors {
        let floor = GROUND + f * STOREY;
        let z = floor + 12;
        for (i, &c) in columns.iter().enumerate() {
            let lit = hash(h.salt, f, i as i32) % 10 < h.lit;
            let glass = if lit { GLASS_LIT } else { GLASS };
            let balcony = h.balconies.contains(&(f, i as i32));
            if balcony {
                // A French window down to the floor, a slab, a railing and pots.
                window(&mut b, c, floor + 3, ww, wh + 9, y0, glass, TRIM, -1);
                let (bx0, bx1) = (c - 8, c + ww + 7);
                b.fill(bx0, y0 - 14, floor, bx1, y0 - 1, floor + 2, STONE);
                let rail = floor + 3 + 17;
                b.fill(bx0, y0 - 14, rail, bx1, y0 - 14, rail, METAL);
                b.fill(bx0, y0 - 14, rail, bx0, y0 - 1, rail, METAL);
                b.fill(bx1, y0 - 14, rail, bx1, y0 - 1, rail, METAL);
                for x in (bx0..=bx1).step_by(4) {
                    b.fill(x, y0 - 14, floor + 3, x, y0 - 14, rail, METAL);
                }
                for y in (y0 - 14..y0).step_by(4) {
                    b.fill(bx0, y, floor + 3, bx0, y, rail, METAL);
                    b.fill(bx1, y, floor + 3, bx1, y, rail, METAL);
                }
                for (px, bloom) in [(bx0 + 4, FLOWER), (bx1 - 4, YELLOW)] {
                    b.fill(
                        px - 2,
                        y0 - 8,
                        floor + 3,
                        px + 2,
                        y0 - 4,
                        floor + 8,
                        ROOF_RED,
                    );
                    b.lump(
                        [px as f32 + 0.5, (y0 - 6) as f32 + 0.5, (floor + 12) as f32],
                        [4.0, 4.0, 4.0],
                        LEAF,
                    );
                    b.fill(px, y0 - 9, floor + 14, px + 1, y0 - 8, floor + 15, bloom);
                }
            } else {
                window(&mut b, c, z, ww, wh, y0, glass, TRIM, -1);
                if let Some(colour) = h.shutters {
                    for sx in [c - 14, c + ww + 2] {
                        b.fill(sx, y0 - 2, z - 1, sx + 11, y0 - 1, z + wh, colour);
                        for k in (z + 4..z + wh - 2).step_by(9) {
                            b.fill(
                                sx + 2,
                                y0 - 2,
                                k,
                                sx + 9,
                                y0 - 2,
                                k + 1,
                                dark_of(colour).max(colour),
                            );
                        }
                    }
                }
                if let Some(bloom) = h.boxes {
                    b.fill(c - 3, y0 - 6, z - 8, c + ww + 2, y0 - 1, z - 4, WOOD);
                    b.fill(c - 2, y0 - 5, z - 3, c + ww + 1, y0 - 2, z - 1, LEAF);
                    for k in 0..4 {
                        let x = c + k * (ww - 2) / 3;
                        b.fill(x, y0 - 5, z, x + 1, y0 - 4, z + 1, bloom);
                    }
                }
            }
            // The back.
            let back_lit = hash(h.salt + 7, f, i as i32) % 10 < h.lit;
            window(
                &mut b,
                c,
                z,
                ww,
                wh,
                y1,
                if back_lit { GLASS_LIT } else { GLASS },
                TRIM,
                1,
            );
        }
        for (i, &y) in sides.iter().enumerate() {
            for (xs, out, salt) in [(x0, -1, 3), (x1, 1, 5)] {
                let lit = hash(h.salt + salt, f, i as i32) % 10 < h.lit;
                side_window(
                    &mut b,
                    xs,
                    y,
                    z,
                    ww,
                    wh,
                    if lit { GLASS_LIT } else { GLASS },
                    out,
                );
            }
        }
    }
    // The ground floor: a door in the middle, with steps and two lanterns.
    let door_w = 32;
    let door_x = OVER + (h.width - door_w) / 2;
    b.fill(door_x, y0, 6, door_x + door_w - 1, y0 + 3, 53, 0);
    b.fill(door_x, y0 + 4, 6, door_x + door_w - 1, y0 + 4, 53, DOOR);
    // Two panels and a handle.
    for px in [door_x + 3, door_x + door_w / 2 + 2] {
        b.fill(px, y0 + 3, 12, px + door_w / 2 - 6, y0 + 3, 26, DOOR_DARK);
        b.fill(px, y0 + 3, 30, px + door_w / 2 - 6, y0 + 3, 44, DOOR_DARK);
    }
    b.fill(
        door_x + door_w - 6,
        y0 + 3,
        28,
        door_x + door_w - 5,
        y0 + 2,
        29,
        GOLD,
    );
    // The fanlight over the door.
    b.fill(door_x, y0, 46, door_x + door_w - 1, y0 + 3, 53, 0);
    b.fill(
        door_x,
        y0 + 4,
        47,
        door_x + door_w - 1,
        y0 + 4,
        53,
        GLASS_LIT,
    );
    b.fill(door_x, y0 + 3, 46, door_x + door_w - 1, y0 + 3, 46, TRIM);
    // The surround and a small canopy.
    b.fill(door_x - 4, y0 - 2, 0, door_x - 1, y0 - 1, 57, TRIM);
    b.fill(
        door_x + door_w,
        y0 - 2,
        0,
        door_x + door_w + 3,
        y0 - 1,
        57,
        TRIM,
    );
    b.fill(
        door_x - 6,
        y0 - 9,
        56,
        door_x + door_w + 5,
        y0 - 1,
        58,
        STONE,
    );
    // Steps.
    b.fill(door_x - 4, y0 - 8, 0, door_x + door_w + 3, y0 - 1, 2, STONE);
    b.fill(door_x - 2, y0 - 4, 3, door_x + door_w + 1, y0 - 1, 5, STONE);
    if h.shop {
        // Shop windows each side, lit at night, under a striped awning.
        for (a, z) in [(x0 + 8, door_x - 9), (door_x + door_w + 9, x1 - 8)] {
            b.fill(a, y0, 10, z, y0 + 3, 48, 0);
            b.fill(a, y0 + 4, 10, z, y0 + 4, 48, GLASS_LIT);
            b.fill(a - 2, y0 - 1, 8, z + 2, y0 - 1, 9, h.band);
            b.fill(a - 2, y0 - 1, 8, a - 1, y0 - 1, 50, h.band);
            b.fill(z + 1, y0 - 1, 8, z + 2, y0 - 1, 50, h.band);
            b.fill(a - 2, y0 - 1, 49, z + 2, y0 - 1, 50, h.band);
            // A display shelf behind the glass, with wares.
            b.fill(a, y0 + 4, 10, z, y0 + 6, 12, WOOD);
        }
        // The awning slopes from the wall out over the pavement.
        for step in 0..16 {
            let y = y0 - 1 - step;
            let z = 62 - step / 2;
            for x in x0 - 2..=x1 + 2 {
                let stripe = if ((x - x0) / 10) % 2 == 0 {
                    h.awning
                } else {
                    TRIM
                };
                b.fill(x, y, z - 1, x, y, z, stripe);
            }
        }
        // A scalloped valance along its edge.
        for x in x0 - 2..=x1 + 2 {
            let stripe = if ((x - x0) / 10) % 2 == 0 {
                h.awning
            } else {
                TRIM
            };
            let drop = if (x - x0).rem_euclid(10) < 5 { 6 } else { 4 };
            b.fill(x, y0 - 16, 54 - drop, x, y0 - 16, 54, stripe);
        }
        if let Some(sign) = h.sign {
            b.fill(x0 + 18, y0 - 3, 66, x1 - 18, y0 - 1, 80, sign);
            b.fill(x0 + 18, y0 - 3, 66, x1 - 18, y0 - 3, 66, TRIM);
            // Letters: little strokes standing out of the board.
            let mut x = x0 + 26;
            let mut k = 0;
            while x < x1 - 26 {
                let tall = 6 + (hash(h.salt, k, 3) % 4) as i32;
                let wide = 2 + (hash(h.salt, k, 5) % 3) as i32;
                b.fill(x, y0 - 4, 69, x + wide - 1, y0 - 4, 69 + tall, TRIM);
                b.fill(x, y0 - 4, 69, x + wide + 1, y0 - 4, 70, TRIM);
                x += wide + 4;
                k += 1;
            }
        }
    } else {
        // Two windows beside the door, and lanterns.
        for x in [x0 + 18, x1 - 18 - ww + 1] {
            let lit = hash(h.salt, 99, x) % 10 < h.lit + 2;
            window(
                &mut b,
                x,
                16,
                ww,
                wh,
                y0,
                if lit { GLASS_LIT } else { GLASS },
                TRIM,
                -1,
            );
        }
        for lx in [door_x - 10, door_x + door_w + 8] {
            b.fill(lx, y0 - 3, 40, lx + 2, y0 - 1, 41, METAL);
            b.fill(lx, y0 - 4, 34, lx + 2, y0 - 2, 39, LAMP);
            b.fill(lx - 1, y0 - 5, 42, lx + 3, y0 - 1, 43, METAL);
        }
    }
    if let Some(left) = h.climber {
        // Up one corner of the front: clumps of leaves, a few flowers.
        let base = if left { x1 - 6 } else { x0 + 6 };
        let mut z = 4;
        let mut k = 0;
        while z < top - 6 {
            let wander = (hash(h.salt, k, 11) % 9) as f32 - 4.0;
            let r = 6.0 + (hash(h.salt, k, 13) % 4) as f32;
            let colour = if k % 3 == 0 { LEAF } else { LEAF_DARK };
            b.lump(
                [base as f32 + wander, (y0 - 2) as f32, z as f32],
                [r, 2.5, r * 1.2],
                colour,
            );
            if k % 2 == 1 {
                let fx = base + wander as i32 + 2;
                b.fill(fx, y0 - 5, z + 2, fx + 1, y0 - 4, z + 3, FLOWER);
            }
            z += 14;
            k += 1;
        }
        b.cyl_z(base as f32, (y0 - 1) as f32, 1.5, 0, top - 8, BARK);
    }
    match h.roof_kind {
        Roof::Flat => {
            // A cornice, the roof, a parapet, and what stands on it.
            b.fill(
                x0 - OVER,
                y0 - OVER,
                top,
                x1 + OVER,
                y1 + OVER,
                top + 3,
                h.band,
            );
            b.fill(
                x0 - OVER,
                y0 - OVER,
                top + 4,
                x1 + OVER,
                y1 + OVER,
                top + 5,
                h.roof,
            );
            for (ax, ay, bx, by) in [
                (x0 - OVER, y0 - OVER, x1 + OVER, y0 - OVER + 2),
                (x0 - OVER, y1 + OVER - 2, x1 + OVER, y1 + OVER),
                (x0 - OVER, y0 - OVER, x0 - OVER + 2, y1 + OVER),
                (x1 + OVER - 2, y0 - OVER, x1 + OVER, y1 + OVER),
            ] {
                b.fill(ax, ay, top + 6, bx, by, top + 11, h.roof);
                b.fill(ax, ay, top + 12, bx, by, top + 12, TRIM);
            }
            // The stair's hut.
            b.fill(x0 + 14, y1 - 40, top + 6, x0 + 44, y1 - 14, top + 34, STONE);
            b.fill(
                x0 + 12,
                y1 - 42,
                top + 35,
                x0 + 46,
                y1 - 12,
                top + 37,
                h.roof,
            );
            b.fill(x0 + 24, y1 - 41, top + 6, x0 + 34, y1 - 41, top + 26, DOOR);
            if h.chimney {
                b.fill(x1 - 30, y0 + 20, top + 6, x1 - 18, y0 + 32, top + 38, DOOR);
                b.fill(
                    x1 - 32,
                    y0 + 18,
                    top + 39,
                    x1 - 16,
                    y0 + 34,
                    top + 41,
                    STONE,
                );
            }
            if h.garden {
                // Beds of plants, a little tree, a bench.
                b.fill(x0 + 60, y0 + 12, top + 6, x1 - 12, y0 + 52, top + 10, WOOD);
                for k in 0..14 {
                    let x = x0 + 64 + (hash(h.salt, k, 21) % ((h.width - 80) as u32)) as i32;
                    let y = y0 + 16 + (hash(h.salt, k, 23) % 32) as i32;
                    let colour = if k % 3 == 0 { LEAF_DARK } else { LEAF };
                    b.lump(
                        [x as f32, y as f32, (top + 12) as f32],
                        [5.0, 5.0, 4.0],
                        colour,
                    );
                    if k % 3 == 1 {
                        b.fill(
                            x,
                            y - 2,
                            top + 16,
                            x + 1,
                            y - 1,
                            top + 17,
                            if k % 2 == 0 { FLOWER } else { YELLOW },
                        );
                    }
                }
                b.cyl_z(
                    (x0 + 30) as f32,
                    (y0 + 30) as f32,
                    2.5,
                    top + 6,
                    top + 26,
                    BARK,
                );
                b.lump(
                    [(x0 + 30) as f32, (y0 + 30) as f32, (top + 32) as f32],
                    [11.0, 11.0, 9.0],
                    LEAF_DARK,
                );
            }
        }
        Roof::Gable => {
            // Tiles in rows, each a step in from the last; the ends are wall.
            let rise = h.depth / 2 + 6;
            for k in 0..rise {
                let z = top + k;
                let (ya, yb) = (y0 - 6 + k, y1 + 6 - k);
                if ya > yb {
                    break;
                }
                let tile = if (k / 3) % 2 == 0 {
                    h.roof
                } else {
                    dark_of(h.roof)
                };
                b.fill(x0 - 6, ya, z, x1 + 6, yb, z, tile);
                // The gable walls under the tiles.
                if ya + 2 <= yb - 2 {
                    b.fill(x0, ya + 2, z, x1, yb - 2, z, h.wall);
                }
            }
            // A small window in each gable.
            let mid = (y0 + y1) / 2;
            for (xs, out) in [(x0, -1), (x1, 1)] {
                side_window(&mut b, xs, mid - 6, top + 12, 12, 14, GLASS_LIT, out);
            }
            b.fill(
                x0 - 7,
                mid - 1,
                top + rise - 1,
                x1 + 7,
                mid + 1,
                top + rise + 1,
                dark_of(h.roof),
            );
            if h.chimney {
                let cz = top + (rise * 2) / 3;
                b.fill(x1 - 34, mid + 6, cz - 20, x1 - 22, mid + 18, cz + 22, DOOR);
                b.fill(x1 - 36, mid + 4, cz + 23, x1 - 20, mid + 20, cz + 25, STONE);
            }
        }
    }
    b
}

/// A detached house with a garden: a hedge round it, a gate in the middle
/// of the front, a lawn, a path to the porch, a tree behind.
fn villa(wall: u8, roof: u8, floors: i32, salt: i32, porch: bool) -> B {
    let (sx, sy) = (166, 171);
    let house = House {
        width: 112,
        depth: 96,
        roof_kind: Roof::Gable,
        shutters: Some(if salt % 2 == 0 { ROOF_GREEN } else { WHITE }),
        boxes: if salt % 3 == 0 { Some(FLOWER) } else { None },
        chimney: true,
        climber: if salt % 2 == 1 { Some(true) } else { None },
        lit: 5,
        salt,
        band: WHITE,
        ..House::new(wall, roof, floors)
    };
    let body = building(&house);
    let mut b = B::new(sx, sy, body.sz.max(80));
    // The lawn.
    b.fill(2, 2, 0, sx - 3, sy - 3, 1, GRASS);
    // The house, set back behind a front garden.
    let hx = (sx - body.sx) / 2;
    let hy = 34;
    b.paste(&body, hx, hy, 0);
    // The path from the gate to the steps.
    b.fill(sx / 2 - 10, 0, 0, sx / 2 + 9, hy + FRONT, 2, STONE);
    for y in (2..hy + FRONT).step_by(8) {
        b.fill(sx / 2 - 10, y, 2, sx / 2 + 9, y, 2, TRIM);
    }
    // The hedge round the garden, a gate in front.
    let hedge = |b: &mut B, x0: i32, y0: i32, x1: i32, y1: i32| {
        b.fill(x0, y0, 0, x1, y1, 22, HEDGE);
        b.fill(x0 + 1, y0 + 1, 23, x1 - 1, y1 - 1, 24, HEDGE);
    };
    hedge(&mut b, 0, 0, sx / 2 - 18, 7);
    hedge(&mut b, sx / 2 + 17, 0, sx - 1, 7);
    hedge(&mut b, 0, 0, 7, sy - 1);
    hedge(&mut b, sx - 8, 0, sx - 1, sy - 1);
    hedge(&mut b, 0, sy - 8, sx - 1, sy - 1);
    // Gate posts and a low white gate, open.
    for px in [sx / 2 - 17, sx / 2 + 13] {
        b.fill(px, 0, 0, px + 3, 6, 30, WHITE);
        b.fill(px - 1, -1, 31, px + 4, 7, 32, STONE);
    }
    for x in (sx / 2 - 13..sx / 2 - 2).step_by(3) {
        b.fill(x, 0, 2, x, 1, 18, WHITE);
    }
    b.fill(sx / 2 - 13, 0, 6, sx / 2 - 3, 1, 7, WHITE);
    b.fill(sx / 2 - 13, 0, 15, sx / 2 - 3, 1, 16, WHITE);
    // Flower beds along the front garden.
    for k in 0..10 {
        let side = if k % 2 == 0 { 1 } else { -1 };
        let x = sx / 2 + side * (24 + (k / 2) * 11);
        let y = 14 + (hash(salt, k, 3) % 10) as i32;
        b.lump([x as f32, y as f32, 4.0], [5.0, 4.0, 4.0], LEAF_DARK);
        b.fill(
            x - 1,
            y - 2,
            8,
            x + 1,
            y,
            9,
            [FLOWER, YELLOW, LILAC, WHITE][k as usize % 4],
        );
    }
    if porch {
        // A porch: a roof on two columns over the steps.
        let (px0, px1) = (sx / 2 - 30, sx / 2 + 29);
        let py = hy + FRONT - 22;
        for x in [px0, px1 - 4] {
            b.fill(x, py, 0, x + 4, py + 4, 58, WHITE);
        }
        b.fill(px0 - 3, py - 3, 59, px1 + 3, hy + FRONT - 1, 61, roof);
        b.fill(px0 - 3, py - 3, 62, px1 + 3, py - 1, 63, WHITE);
        b.fill(px0, py, 0, px1, hy + FRONT - 1, 3, STONE);
    }
    // A tree in the back garden, and a bench.
    let (tx, ty) = (28.0 + (salt % 3) as f32 * 50.0, sy as f32 - 26.0);
    b.cyl_z(tx, ty, 3.5, 0, 46, BARK);
    b.lump(
        [tx, ty, 62.0],
        [18.0, 16.0, 15.0],
        if salt % 2 == 0 { LEAF } else { LEAF_DARK },
    );
    b.lump([tx + 9.0, ty - 5.0, 52.0], [11.0, 10.0, 9.0], LEAF);
    b
}

// ── Trees ────────────────────────────────────────────────────────────────

fn tree(crown: u8, salt: i32) -> B {
    let other = if crown == LEAF { LEAF_DARK } else { LEAF };
    let mut b = B::new(80, 80, 124);
    let (cx, cy) = (40.0, 40.0);
    // A trunk that forks into two boughs.
    b.cyl_z(cx, cy, 5.0, 0, 50, BARK);
    b.cyl_z(cx, cy, 6.5, 0, 3, BARK);
    b.bar([cx, cy, 44.0], [cx - 12.0, cy + 4.0, 66.0], 2, BARK);
    b.bar([cx, cy, 46.0], [cx + 11.0, cy - 5.0, 70.0], 2, BARK);
    // A crown of overlapping rounded masses of leaves, two greens.
    let clouds: [([f32; 3], [f32; 3], bool); 4] = [
        ([0.0, 0.0, 84.0], [27.0, 26.0, 21.0], false),
        ([-12.0, 7.0, 72.0], [17.0, 16.0, 12.0], true),
        ([11.0, -8.0, 100.0], [18.0, 17.0, 13.0], true),
        ([3.0, 10.0, 104.0], [13.0, 12.0, 11.0], false),
    ];
    for (i, (c, r, alt)) in clouds.iter().enumerate() {
        let jitter = (hash(salt, i as i32, 1) % 5) as f32 - 2.0;
        b.lump(
            [cx + c[0] + jitter, cy + c[1], c[2]],
            *r,
            if *alt { other } else { crown },
        );
    }
    b
}

/// A slim, upright tree for the pavements of the centre.
fn tree_slim(salt: i32) -> B {
    let mut b = B::new(50, 50, 130);
    b.cyl_z(25.0, 25.0, 3.5, 0, 50, BARK);
    for k in 0..5 {
        let z = 50.0 + k as f32 * 15.0;
        let r = 17.0 - (k as f32 - 1.5).abs() * 3.0;
        let colour = if (k + salt) % 2 == 0 {
            LEAF_DARK
        } else {
            HEDGE
        };
        b.lump([25.0, 25.0, z], [r, r, 9.0], colour);
    }
    b
}

// ── Street furniture ─────────────────────────────────────────────────────

fn lamp() -> B {
    let mut b = B::new(16, 16, 92);
    b.cyl_z(8.0, 8.0, 5.0, 0, 4, METAL);
    b.cyl_z(8.0, 8.0, 3.5, 5, 10, METAL);
    b.cyl_z(8.0, 8.0, 1.6, 11, 76, METAL);
    b.cyl_z(8.0, 8.0, 2.6, 40, 42, METAL);
    // The lantern: a dark frame round a glowing glass, a cap.
    b.fill(4, 4, 77, 11, 11, 78, METAL);
    b.fill(5, 5, 79, 10, 10, 86, LAMP);
    for (x, y) in [(4, 4), (11, 4), (4, 11), (11, 11)] {
        b.fill(x, y, 79, x, y, 86, METAL);
    }
    b.fill(3, 3, 87, 12, 12, 88, METAL);
    b.fill(5, 5, 89, 10, 10, 90, METAL);
    b.fill(7, 7, 91, 8, 8, 91, METAL);
    b
}

fn bench() -> B {
    let mut b = B::new(44, 16, 26);
    // Cast-iron ends.
    for x in [3, 38] {
        b.fill(x, 2, 0, x + 2, 3, 10, METAL);
        b.fill(x, 11, 0, x + 2, 12, 24, METAL);
        b.fill(x, 2, 10, x + 2, 12, 11, METAL);
    }
    // Slats: three for the seat, two for the back.
    for y in [1, 5, 9] {
        b.fill(0, y, 12, 43, y + 2, 13, WOOD);
    }
    for z in [16, 21] {
        b.fill(0, 13, z, 43, 14, z + 2, WOOD);
    }
    b
}

fn planter(size: i32) -> B {
    let mut b = B::new(size, size, size / 2 + 8);
    let h = size / 3;
    b.fill(0, 0, 0, size - 1, size - 1, h, STONE);
    b.fill(0, 0, h - 2, size - 1, size - 1, h, TRIM);
    b.fill(2, 2, h - 1, size - 3, size - 3, h, BARK);
    let n = size / 5;
    for k in 0..n * 2 {
        let x = 4 + (hash(size, k, 1) % (size as u32 - 8)) as i32;
        let y = 4 + (hash(size, k, 2) % (size as u32 - 8)) as i32;
        b.lump(
            [x as f32, y as f32, (h + 3) as f32],
            [4.0, 4.0, 3.5],
            if k % 3 == 0 { LEAF_DARK } else { LEAF },
        );
        if k % 2 == 0 {
            let bloom = [FLOWER, YELLOW, LILAC, WHITE][(k / 2) as usize % 4];
            b.fill(x - 1, y - 1, h + 6, x, y, h + 7, bloom);
        }
    }
    b
}

fn fountain(size: i32) -> B {
    let r = size as f32 / 2.0;
    let mut b = B::new(size, size, size / 2 + 20);
    let c = r;
    let wall = (size / 22).max(3) as f32;
    b.cyl_z(c, c, r, 0, 4, STONE);
    b.ring_z(c, c, r - wall, r, 5, 12, STONE);
    b.cyl_z(c, c, r - wall, 5, 8, WATER);
    // The column and its bowl, water falling from it.
    let top = size / 3 + 10;
    b.cyl_z(c, c, r * 0.12, 5, top, STONE);
    b.cyl_z(c, c, r * 0.32, top, top + 2, STONE);
    b.ring_z(c, c, r * 0.28, r * 0.32, top + 3, top + 5, STONE);
    b.cyl_z(c, c, r * 0.28, top + 3, top + 3, WATER);
    b.cyl_z(c, c, r * 0.06, top + 3, top + 14, WATER);
    b.ball([c, c, (top + 15) as f32], [r * 0.1, r * 0.1, 2.5], SKY);
    b.ring_z(c, c, r * 0.32, r * 0.35, 9, top, WATER);
    b
}

/// A newsstand: a small booth with papers on its counter.
fn kiosk() -> B {
    let mut b = B::new(50, 38, 48);
    let mut d = D {
        b: &mut b,
        k: 3.125,
    };
    d.bx(1, 2, 0, 14, 10, 11, MINT);
    d.bx(2, 3, 1, 13, 9, 10, 0);
    d.bx(3, 2, 5, 12, 2, 9, GLASS_LIT);
    d.bx(2, 1, 4, 13, 1, 4, WOOD);
    for (i, x) in (3..13).step_by(2).enumerate() {
        d.set(x, 1, 5, [ROOF_RED, ROOF_BLUE, YELLOW, FLOWER, TRIM][i % 5]);
    }
    d.bx(0, 0, 12, 15, 11, 12, ROOF_GREEN);
    for x in 0..16 {
        d.set(x, 0, 11, if (x / 2) % 2 == 0 { ROOF_GREEN } else { TRIM });
    }
    d.bx(5, 4, 13, 10, 7, 14, ROOF_GREEN);
    // A little lamp over the counter.
    b.fill(23, 3, 30, 26, 5, 31, LAMP);
    b
}

/// A round table with two chairs and a cup on it.
fn cafe_table() -> B {
    let mut b = B::new(35, 18, 20);
    b.cyl_z(17.5, 9.0, 1.2, 0, 14, METAL);
    b.cyl_z(17.5, 9.0, 4.0, 0, 1, METAL);
    b.cyl_z(17.5, 9.0, 7.0, 15, 16, TRIM);
    b.cyl_z(16.0, 8.0, 1.3, 17, 18, ROOF_RED);
    for x in [1, 28] {
        b.fill(x, 5, 0, x, 5, 8, METAL);
        b.fill(x + 5, 5, 0, x + 5, 5, 8, METAL);
        b.fill(x, 12, 0, x, 12, 8, METAL);
        b.fill(x + 5, 12, 0, x + 5, 12, 8, METAL);
        b.fill(x, 5, 8, x + 5, 12, 9, WOOD);
        let back = if x == 1 { x } else { x + 5 };
        b.fill(back, 5, 10, back, 12, 18, WOOD);
    }
    b
}

/// Crates of fruit, as outside a greengrocer's.
fn crates() -> B {
    let mut b = B::new(30, 15, 18);
    for (x0, fruit) in [(0, ROOF_RED), (15, AWNING)] {
        b.fill(x0, 0, 0, x0 + 14, 14, 6, WOOD);
        b.fill(x0 + 1, 1, 6, x0 + 13, 13, 6, 0);
        for k in 0..9 {
            let x = x0 as f32 + 3.0 + (k % 3) as f32 * 4.5;
            let y = 3.0 + (k / 3) as f32 * 4.5;
            b.ball([x, y, 6.0], [2.3, 2.3, 2.0], fruit);
        }
        for z in [2, 4] {
            b.fill(x0, 0, z, x0 + 14, 0, z, BARK);
        }
    }
    b.fill(8, 3, 7, 21, 12, 12, WOOD);
    b.fill(9, 4, 12, 20, 11, 12, 0);
    for k in 0..6 {
        b.ball(
            [
                10.5 + (k % 3) as f32 * 4.0,
                6.0 + (k / 3) as f32 * 3.5,
                12.5,
            ],
            [2.2, 2.0, 2.0],
            if k % 2 == 0 { LEAF } else { LIME },
        );
    }
    b
}

fn flower_buckets() -> B {
    let mut b = B::new(30, 13, 22);
    for (i, bloom) in [FLOWER, YELLOW, ROOF_RED].into_iter().enumerate() {
        let x = 5.0 + i as f32 * 10.0;
        b.cyl_z(x, 6.5, 4.0, 0, 8, METAL);
        b.cyl_z(x, 6.5, 3.0, 8, 8, BARK);
        for k in 0..5 {
            let a = k as f32 * 1.3;
            b.bar(
                [x, 6.5, 8.0],
                [x + a.cos() * 2.5, 6.5 + a.sin() * 2.0, 15.0],
                0,
                LEAF_DARK,
            );
            b.ball(
                [x + a.cos() * 2.8, 6.5 + a.sin() * 2.2, 16.5],
                [1.8, 1.8, 1.6],
                bloom,
            );
        }
    }
    b
}

/// An A-frame board on the pavement.
fn sign_board() -> B {
    let mut b = B::new(15, 13, 23);
    let mut d = D { b: &mut b, k: 2.5 };
    d.bx(0, 1, 0, 5, 1, 8, WOOD);
    d.bx(0, 3, 0, 5, 3, 6, WOOD);
    d.bx(1, 0, 3, 4, 0, 7, INK);
    b.fill(4, 1, 15, 10, 1, 15, TRIM);
    b.fill(4, 1, 11, 9, 1, 11, TRIM);
    b.fill(4, 1, 13, 7, 1, 13, YELLOW);
    b
}

// ── Traffic ──────────────────────────────────────────────────────────────
//
// Cars were drawn at 5 cm a voxel, 36 wide and 72 long (1.8 by 3.6 m); the
// recipes keep those design units and land on the 4 cm grid (k = 1.25),
// with the roof two units higher so a driver of the street's own size fits.
// Front on the low-y side, no wheels: the wheels are a model of their own
// that the game turns, and they sit in the arches left for them here. The
// side windows and the rear window are open, so the driver can be seen.

const WHEEL_Y: [i32; 2] = [14, 57];
const WHEEL_Z: f32 = 6.0;

fn rounded_d(d: &mut D, x0: i32, y0: i32, z0: i32, x1: i32, y1: i32, z1: i32, c: u8, r: f32) {
    let (fx0, fy0, fx1, fy1) = (x0 as f32, y0 as f32, x1 as f32, y1 as f32);
    d.shape([x0, y0, z0], [x1, y1, z1], c, |x, y, _| {
        let dx = (fx0 + r - x).max(x - (fx1 - r)).max(0.0);
        let dy = (fy0 + r - y).max(y - (fy1 - r)).max(0.0);
        dx * dx + dy * dy <= r * r + 0.25
    });
}

fn arches(d: &mut D, length: i32, wheel_y: [i32; 2]) {
    let _ = length;
    for wy in wheel_y {
        let wy = wy as f32;
        d.shape(
            [0, wy as i32 - 9, 0],
            [CAR_W - 1, wy as i32 + 9, 15],
            0,
            |x, y, z| {
                let side = x < 6.5 || x > CAR_W as f32 - 7.5;
                side && (y - wy).powi(2) + (z - WHEEL_Z).powi(2) <= 7.6 * 7.6
            },
        );
    }
}

fn car_ends(d: &mut D, length: i32) {
    for x0 in [4, CAR_W - 9] {
        d.bx(x0, 0, 11, x0 + 4, 0, 13, HEADLIGHT);
        d.bx(x0, length - 1, 11, x0 + 4, length - 1, 13, TAILLIGHT);
    }
    d.bx(13, 0, 8, 22, 0, 11, METAL);
    d.bx(2, 0, 4, CAR_W - 3, 0, 6, CHROME);
    d.bx(2, length - 1, 4, CAR_W - 3, length - 1, 6, CHROME);
    d.bx(14, 0, 7, 21, 0, 7, TRIM);
    d.bx(14, length - 1, 8, 21, length - 1, 9, TRIM);
}

fn cabin(d: &mut D, paint: u8, y0: i32, y1: i32, roof: i32, pillars_mid: &[i32]) {
    let belt = 17;
    let mut pillars = vec![y0, y0 + 1, y1 - 1, y1];
    pillars.extend_from_slice(pillars_mid);
    for y in pillars {
        for x in [2, 3, CAR_W - 4, CAR_W - 3] {
            d.bx(x, y, belt, x, y, roof - 1, paint);
        }
    }
    rounded_d(d, 2, y0, roof, CAR_W - 3, y1, roof + 1, paint, 2.0);
    for z in belt..roof {
        let y = y0 + (z - belt) / 3;
        d.bx(4, y, z, CAR_W - 5, y, z, GLASS);
    }
    d.bx(4, y0 + 2, belt - 1, CAR_W - 5, y1 - 2, belt - 1, INK);
    for x0 in [5, CAR_W - 15] {
        d.bx(x0, y0 + 13, belt, x0 + 9, y0 + 17, belt + 3, DOOR);
        d.bx(x0, y0 + 18, belt, x0 + 9, y0 + 19, belt + 9, DOOR);
    }
    d.bx(0, y0 + 2, belt + 1, 1, y0 + 3, belt + 2, paint);
    d.bx(
        CAR_W - 2,
        y0 + 2,
        belt + 1,
        CAR_W - 1,
        y0 + 3,
        belt + 2,
        paint,
    );
}

/// The model box for a car `length` design units long.
fn car_box(length: i32) -> B {
    B::new(
        (CAR_W as f32 * CAR_K).round() as i32,
        (length as f32 * CAR_K).round() as i32,
        (44.0 * CAR_K).round() as i32,
    )
}

#[derive(Clone, Copy, PartialEq)]
enum Car {
    Small,
    Taxi,
    Police,
    Van,
    IceCream,
    Limo,
    Sport,
    Ambulance,
    Fire,
}

fn car(paint: u8, kind: Car, accent: u8) -> B {
    let length = match kind {
        Car::Limo | Car::Fire => 104,
        _ => 72,
    };
    let wheel_y = match kind {
        Car::Limo | Car::Fire => [16, 87],
        _ => WHEEL_Y,
    };
    let mut b = car_box(length);
    let mut d = D {
        b: &mut b,
        k: CAR_K,
    };
    let l = length;
    match kind {
        Car::Small | Car::Taxi | Car::Police | Car::Limo | Car::Sport => {
            let roof = if kind == Car::Sport { 27 } else { 31 };
            rounded_d(&mut d, 1, 1, 3, CAR_W - 2, l - 2, 16, paint, 4.0);
            rounded_d(&mut d, 2, 2, 16, CAR_W - 3, 20, 16, paint, 3.0);
            rounded_d(&mut d, 2, l - 16, 16, CAR_W - 3, l - 3, 16, paint, 3.0);
            if kind == Car::Sport {
                // An open top: a windscreen, two seats, a roll bar.
                for z in 17..24 {
                    let y = 21 + (z - 17) / 2;
                    d.bx(4, y, z, CAR_W - 5, y, z, GLASS);
                }
                d.bx(4, 23, 15, CAR_W - 5, l - 18, 15, INK);
                for x0 in [5, CAR_W - 15] {
                    d.bx(x0, 34, 16, x0 + 9, 38, 18, BLACK);
                    d.bx(x0, 39, 16, x0 + 9, 41, 26, BLACK);
                }
                d.bx(4, 44, 16, CAR_W - 5, 45, roof, CHROME);
                // Racing stripes.
                d.bx(15, 1, 17, 20, 20, 17, WHITE);
                d.bx(15, l - 16, 17, 20, l - 3, 17, WHITE);
            } else {
                let mid: Vec<i32> = if kind == Car::Limo {
                    vec![36, 37, 56, 57, 72, 73]
                } else {
                    vec![(21 + l - 17) / 2]
                };
                cabin(&mut d, paint, 21, l - 17, roof, &mid);
            }
            // Door lines and handles.
            let doors: Vec<i32> = if kind == Car::Limo {
                vec![22, 38, 58, 74]
            } else {
                vec![22, 38]
            };
            for &y in &doors {
                d.bx(1, y, 6, 1, y, 15, METAL);
                d.bx(CAR_W - 2, y, 6, CAR_W - 2, y, 15, METAL);
                d.bx(0, y + 10, 14, 0, y + 12, 14, CHROME);
                d.bx(CAR_W - 1, y + 10, 14, CAR_W - 1, y + 12, 14, CHROME);
            }
            match kind {
                Car::Taxi => {
                    d.bx(12, 34, roof + 2, 23, 40, roof + 4, TRIM);
                    d.bx(14, 34, roof + 3, 21, 34, roof + 3, INK);
                    for y in (4..l - 4).step_by(2) {
                        d.set(1, y, 10, INK);
                        d.set(CAR_W - 2, y, 10, INK);
                    }
                }
                Car::Police => {
                    // White doors, a band, and the light bar on the roof.
                    for x in [1, CAR_W - 2] {
                        d.bx(x, 22, 4, x, 48, 15, WHITE);
                        d.bx(x, 4, 9, x, l - 5, 10, accent);
                    }
                    d.bx(9, 36, roof + 2, 26, 41, roof + 2, METAL);
                    d.bx(17, 36, roof + 3, 18, 41, roof + 4, TRIM);
                    for (b, blue, _) in POLICE_BEACONS {
                        let colour = if blue { SIREN_BLUE } else { SIREN_RED };
                        d.bx(b[0], b[1], b[2], b[3], b[4], b[5], colour);
                    }
                }
                Car::Limo => {
                    // Chrome along the sides, a small flag on the bonnet.
                    for x in [0, CAR_W - 1] {
                        d.bx(x, 4, 12, x, l - 5, 12, CHROME);
                    }
                    d.bx(28, 3, 17, 28, 3, 21, CHROME);
                    d.bx(29, 3, 20, 31, 3, 21, ROOF_RED);
                }
                _ => {}
            }
        }
        Car::Van | Car::IceCream | Car::Ambulance | Car::Fire => {
            rounded_d(&mut d, 1, 1, 3, CAR_W - 2, 14, 16, paint, 4.0);
            rounded_d(&mut d, 1, 12, 3, CAR_W - 2, l - 2, 33, paint, 3.0);
            for z in 17..31 {
                let y = 12 + (z - 17) / 3;
                d.bx(4, y, z, CAR_W - 5, y, z, GLASS);
            }
            for x in [1, 2, CAR_W - 3, CAR_W - 2] {
                d.bx(x, 17, 18, x, 26, 29, 0);
            }
            d.bx(3, 14, 16, CAR_W - 4, 26, 31, 0);
            d.bx(4, 14, 15, CAR_W - 5, 26, 15, INK);
            for x0 in [5, CAR_W - 15] {
                d.bx(x0, 19, 16, x0 + 9, 22, 18, DOOR);
                d.bx(x0, 23, 16, x0 + 9, 24, 26, DOOR);
            }
            d.bx(0, 15, 19, 1, 16, 20, paint);
            d.bx(CAR_W - 2, 15, 19, CAR_W - 1, 16, 20, paint);
            if kind == Car::Ambulance {
                // A band along the sides and a cross on each.
                for x in [1, CAR_W - 2] {
                    d.bx(x, 14, 10, x, l - 3, 12, accent);
                    d.bx(x, 44, 18, x, 48, 28, accent);
                    d.bx(x, 41, 21, x, 51, 25, accent);
                }
            } else if kind == Car::Fire {
                // A white line, the lockers' shutters, a ladder on the roof.
                for x in [1, CAR_W - 2] {
                    d.bx(x, 3, 10, x, l - 3, 10, accent);
                    for y in (30..l - 8).step_by(12) {
                        d.bx(x, y, 13, x, y, 31, METAL);
                        d.bx(x, y + 1, 30, x, y + 10, 30, METAL);
                    }
                }
                d.bx(8, l - 14, 34, 27, l - 6, 34, METAL);
                for x in [10, 25] {
                    d.bx(x, 20, 35, x, l - 4, 36, CHROME);
                }
                for y in (21..l - 4).step_by(4) {
                    d.bx(11, y, 35, 24, y, 35, CHROME);
                }
                // A hose reel on the back.
                d.shape([10, l - 2, 12], [25, l - 1, 28], INK, |x, _, z| {
                    (x - 17.5).powi(2) + (z - 20.0).powi(2) <= 7.0 * 7.0
                });
            }
            if matches!(kind, Car::Ambulance | Car::Fire) {
                for (b, blue, _) in CAB_BEACONS {
                    let colour = if blue { SIREN_BLUE } else { SIREN_RED };
                    d.bx(b[0], b[1], b[2], b[3], b[4], b[5], colour);
                }
                d.bx(4, 13, 33, CAR_W - 5, 16, 33, METAL);
            }
            if kind == Car::Van {
                for x in [1, CAR_W - 2] {
                    d.bx(x, 30, 18, x, l - 6, 24, accent);
                    d.bx(x, 44, 19, x, 54, 23, WOOD);
                    d.bx(x, 46, 24, x, 52, 24, WOOD);
                    d.bx(x, 45, 20, x, 53, 20, AWNING);
                }
                d.bx(17, l - 2, 4, 18, l - 2, 32, METAL);
            } else if kind == Car::IceCream {
                for x in [1, CAR_W - 2] {
                    for y in 28..l - 3 {
                        if (y / 3) % 2 == 0 {
                            d.bx(x, y, 4, x, y, 12, TRIM);
                        }
                    }
                }
                d.bx(0, 32, 17, 2, 58, 26, 0);
                d.bx(1, 32, 16, 3, 58, 16, TRIM);
                for y in 31..60 {
                    d.set(0, y, 27, if (y / 2) % 2 == 0 { FLOWER } else { TRIM });
                }
                d.shape([10, 36, 34], [26, 52, 40], WOOD, |x, y, z| {
                    let r = (z - 33.0) * 0.5;
                    (x - 17.5).powi(2) + (y - 44.0).powi(2) <= r * r
                });
                d.shape([10, 36, 40], [26, 52, 42], FLOWER, |x, y, z| {
                    z < 41.0 && (x - 17.5).powi(2) + (y - 44.0).powi(2) <= 3.6 * 3.6
                });
                d.shape([10, 36, 41], [26, 52, 42], YELLOW, |x, y, z| {
                    z >= 41.0 && (x - 17.5).powi(2) + (y - 44.0).powi(2) <= 3.0 * 3.0
                });
            }
            if kind != Car::Fire {
                d.bx(1, l - 1, 4, CAR_W - 2, l - 1, 32, paint);
            }
            if kind == Car::Ambulance {
                d.bx(16, l - 1, 14, 19, l - 1, 26, accent);
                d.bx(12, l - 1, 18, 23, l - 1, 22, accent);
            }
        }
    }
    car_ends(&mut d, l);
    arches(&mut d, l, wheel_y);
    b
}

/// A wheel standing on its edge: tyre, rim, hub. The game hangs it from its
/// axle and turns it.
fn car_wheel() -> B {
    let mut b = B::new(6, 17, 17);
    let c = 8.5;
    b.shape([0, 0, 0], [5, 16, 16], INK, |_, y, z| {
        (y - c).powi(2) + (z - c).powi(2) <= 8.2 * 8.2
    });
    b.shape([0, 0, 0], [5, 16, 16], CHROME, |x, y, z| {
        let d = (y - c).powi(2) + (z - c).powi(2);
        d <= 5.2 * 5.2 && !(1.0..5.0).contains(&x)
    });
    b.shape([0, 0, 0], [5, 16, 16], METAL, |x, y, z| {
        let d = (y - c).powi(2) + (z - c).powi(2);
        d <= 2.0 * 2.0 && !(1.0..5.0).contains(&x)
    });
    // A spoke, so the turning shows.
    b.fill(0, 8, 3, 0, 8, 13, TRIM);
    b.fill(5, 8, 3, 5, 8, 13, TRIM);
    b
}

/// A bicycle, front on the low-y side, no rider: the game sits a person on
/// it. Drawn on the old 5 cm design (k = 1.25).
fn bike(frame: u8, basket: bool) -> B {
    let mut b = B::new(11, 45, 28);
    let k = CAR_K;
    let f = |p: [f32; 3]| [p[0] * k + 0.6, p[1] * k + 0.6, p[2] * k + 0.6];
    let x = 4.0;
    let (front, rear, hub_z) = (6.0, 29.0, 6.0);
    for wy in [front, rear] {
        let (cy, cz) = (wy * k + 0.6, hub_z * k + 0.6);
        b.shape([0, 0, 0], [10, 44, 17], INK, |px, y, z| {
            let d = ((y - cy).powi(2) + (z - cz).powi(2)).sqrt();
            (px - (x * k + 0.6)).abs() < 0.6 && (6.2..=8.0).contains(&d)
        });
        b.shape([0, 0, 0], [10, 44, 17], TRIM, |px, y, z| {
            let d = ((y - cy).powi(2) + (z - cz).powi(2)).sqrt();
            (px - (x * k + 0.6)).abs() < 0.6
                && d < 6.2
                && ((y - cy).abs() < 0.6 || (z - cz).abs() < 0.6)
        });
        b.shape([0, 0, 0], [10, 44, 17], METAL, |px, y, z| {
            (px - (x * k + 0.6)).abs() < 1.6 && (y - cy).powi(2) + (z - cz).powi(2) < 2.0
        });
    }
    let bracket = [x, 18.0, 5.0];
    let seat = [x, 21.0, 11.0];
    let head = [x, 9.0, 12.0];
    let rear_hub = [x, rear, hub_z];
    let front_hub = [x, front, hub_z];
    for (a, c, col) in [
        (bracket, seat, frame),
        (seat, rear_hub, frame),
        (bracket, rear_hub, frame),
        (bracket, head, frame),
        (seat, head, frame),
        (head, front_hub, METAL),
    ] {
        b.bar(f(a), f(c), 0, col);
    }
    let mut d = D { b: &mut b, k };
    d.bx(3, 19, 12, 5, 23, 12, INK);
    d.bx(4, 9, 13, 4, 9, 14, METAL);
    d.bx(0, 8, 14, 8, 8, 14, METAL);
    d.bx(0, 8, 14, 1, 8, 14, INK);
    d.bx(7, 8, 14, 8, 8, 14, INK);
    d.bx(3, 18, 5, 5, 18, 5, METAL);
    d.set(4, 7, 12, HEADLIGHT);
    d.bx(4, 30, 12, 4, 33, 13, TAILLIGHT);
    if basket {
        d.bx(1, 1, 13, 7, 5, 17, WOOD);
        d.bx(2, 2, 14, 6, 4, 17, 0);
        b.ball([4.5, 4.5, 19.0], [2.0, 2.0, 2.0], LEAF);
        b.ball([7.0, 5.5, 20.0], [1.8, 1.8, 1.8], AWNING);
    }
    b
}

/// A crank and its pedal, pointing up from the axle: the game turns it
/// about its base.
fn crank() -> B {
    let mut b = B::new(4, 4, 4);
    b.fill(1, 1, 0, 2, 2, 2, METAL);
    b.fill(0, 0, 3, 3, 3, 3, INK);
    b
}

fn glyph(rows: &[&str], k: f32, front: u8, back: u8) -> B {
    let w = rows[0].len() as i32;
    let h = rows.len() as i32;
    let mut b = B::new(
        (w as f32 * k).ceil() as i32,
        (3.0 * k).ceil() as i32,
        ((h + 3) as f32 * k).ceil() as i32,
    );
    let mut d = D { b: &mut b, k };
    for (row, line) in rows.iter().enumerate() {
        let z = h + 2 - row as i32;
        for (x, ch) in line.chars().enumerate() {
            if ch == '#' {
                d.bx(x as i32, 0, z, x as i32, 2, z, back);
                d.set(x as i32, 0, z, front);
            }
        }
    }
    b
}

/// A big question mark that floats over a crime scene.
fn clue() -> B {
    glyph(
        &[
            "..#####..",
            ".##...##.",
            ".##...##.",
            "......##.",
            ".....##..",
            "....##...",
            "...##....",
            "...##....",
            "...##....",
            ".........",
            "...##....",
            "...##....",
        ],
        1.5,
        AWNING,
        LAMP,
    )
}

/// A traffic cone, for closed streets.
fn cone() -> B {
    let mut b = B::new(10, 10, 14);
    b.fill(0, 0, 0, 9, 9, 1, AWNING);
    b.shape([0, 0, 2], [9, 9, 13], AWNING, |x, y, z| {
        let r = 4.5 - (z - 2.0) * 0.28;
        (x - 5.0).powi(2) + (y - 5.0).powi(2) <= r * r
    });
    b.repaint(|_, _, z, _| (z == 6 || z == 7 || z == 10).then_some(TRIM));
    b
}

/// A car park's sign: a blue square with a white P on a post.
fn parking_sign() -> B {
    let (w, h) = (15, v(2.6));
    let mut b = B::new(w, 3, h);
    b.fill(6, 1, 0, 8, 1, h - 15, METAL);
    let base = h - 15;
    b.fill(0, 0, base, w - 1, 2, h - 1, ROOF_BLUE);
    // The P on both faces, each drawn to read right from its side (the
    // model's `x` runs leftwards seen from the front).
    for (y, m) in [(0, true), (2, false)] {
        let x = |x: i32| if m { w - 1 - x } else { x };
        b.fill(x(4), y, base + 2, x(5), y, base + 12, WHITE);
        b.fill(x(4), y, base + 11, x(9), y, base + 12, WHITE);
        b.fill(x(9), y, base + 7, x(10), y, base + 12, WHITE);
        b.fill(x(4), y, base + 7, x(9), y, base + 8, WHITE);
    }
    b
}

/// A traffic light: a post with a head of three lamps for the cars on its
/// front and a small head for people on each side. The lamps are dim; the
/// game lights the one that is on (`crossings.rs`, `beacons.rs`).
fn traffic_light() -> B {
    let [w, d, h] = TL_SIZE;
    let mut b = B::new(w, d, h);
    b.fill(3, 3, 0, 8, 8, 2, METAL);
    b.fill(5, 5, 3, 6, 6, 64, METAL);
    // The cars' head, held out in front of the post.
    b.fill(5, 3, 58, 6, 4, 60, METAL);
    b.fill(3, 0, 52, 8, 2, 72, INK);
    for ([z0, z1], c) in TL_LAMPS_Z.into_iter().zip([DIM_RED, DIM_YELLOW, DIM_GREEN]) {
        b.fill(4, 0, z0, 7, 0, z1, c);
    }
    b.fill(4, 1, 73, 7, 2, 73, INK);
    // People's heads on both sides.
    b.fill(2, 5, 44, 9, 6, 45, METAL);
    for x in [0, w - 2] {
        b.fill(x, 4, 40, x + 1, 7, 48, INK);
        let face = if x == 0 { 0 } else { w - 1 };
        for ([z0, z1], c) in TL_PEOPLE_Z.into_iter().zip([DIM_RED, DIM_GREEN]) {
            b.fill(face, 4, z0, face, 7, z1, c);
        }
    }
    b
}

// ── The park with a pond, and its animals ────────────────────────────────

/// A flat wooden footbridge over a pond: planks, posts and two rails each
/// side. Its deck lies nearly flush with the paths (`gen.rs`).
fn footbridge() -> B {
    let (w, l, h) = (v(1.6), v(7.2), 30);
    let mut b = B::new(w, l, h);
    b.fill(0, 0, 0, w - 1, l - 1, 2, WOOD);
    // The gaps between planks.
    for y in (4..l).step_by(5) {
        b.fill(2, y, 2, w - 3, y, 2, DOOR);
    }
    // Beams under the edges.
    for x in [1, w - 2] {
        b.fill(x - 1, 0, 0, x, l - 1, 0, DOOR);
    }
    for x in [0, w - 2] {
        for y in (0..l).step_by(20).chain([l - 2]) {
            b.fill(x, y, 3, x + 1, y + 1, 27, DOOR);
        }
        b.fill(x, 0, 26, x + 1, l - 1, 28, WOOD);
        b.fill(x, 0, 14, x, l - 1, 15, WOOD);
    }
    b
}

/// Reeds at a pond's corner: green stalks, some with a brown head.
fn reeds() -> B {
    let mut b = B::new(14, 14, 32);
    for i in 0..18 {
        let (x, y) = (hash(i, 1, 7) % 14, hash(i, 2, 7) % 14);
        let top = 16 + (hash(i, 3, 7) % 16) as i32;
        let (x, y) = (x as i32, y as i32);
        b.fill(
            x,
            y,
            0,
            x,
            y,
            top,
            if i % 3 == 0 { LEAF } else { LEAF_DARK },
        );
        if i % 4 == 0 && top > 20 {
            b.fill(x, y, top - 5, x, y, top - 2, BARK);
        }
    }
    b
}

/// A goldfish (a koi), head to the front.
fn fish() -> B {
    let mut b = B::new(4, 11, 3);
    b.ball([2.0, 4.5, 1.5], [1.9, 4.2, 1.5], KOI);
    b.fill(1, 8, 1, 2, 10, 1, KOI);
    b.fill(0, 9, 1, 3, 10, 1, KOI);
    b.set(2, 4, 2, WHITE);
    b.set(1, 1, 2, INK);
    b.set(2, 1, 2, INK);
    b
}

/// A mallard: brown, a green head, a yellow bill, a white collar.
fn duck() -> B {
    let mut b = B::new(7, 12, 10);
    b.lump([3.5, 6.5, 3.0], [3.4, 5.0, 2.9], DUCK_BROWN);
    b.fill(2, 10, 4, 4, 11, 5, DUCK_BROWN);
    b.fill(0, 5, 3, 0, 9, 4, PIGEON_DARK);
    b.fill(6, 5, 3, 6, 9, 4, PIGEON_DARK);
    b.fill(2, 2, 5, 4, 3, 5, WHITE);
    b.ball([3.5, 2.5, 7.3], [1.9, 1.9, 2.0], DUCK_GREEN);
    b.fill(3, 0, 6, 3, 0, 7, YELLOW);
    b.set(2, 1, 8, INK);
    b.set(4, 1, 8, INK);
    b
}

/// A duckling: a little yellow ball with a head.
fn duckling() -> B {
    let mut b = B::new(4, 6, 6);
    b.ball([2.0, 3.6, 1.8], [1.8, 2.4, 1.8], YELLOW);
    b.ball([2.0, 1.6, 3.8], [1.3, 1.3, 1.3], YELLOW);
    b.set(1, 0, 3, PEACH);
    b.set(2, 0, 3, PEACH);
    b
}

/// A pigeon: grey, a darker head, a green sheen on the neck.
fn pigeon() -> B {
    let mut b = B::new(5, 9, 7);
    b.ball([2.5, 4.8, 3.0], [2.2, 3.4, 2.1], PIGEON);
    b.fill(1, 7, 2, 3, 8, 3, PIGEON_DARK);
    b.fill(1, 2, 4, 3, 2, 4, MINT);
    b.ball([2.5, 1.8, 5.2], [1.4, 1.4, 1.4], PIGEON_DARK);
    b.set(2, 0, 5, ROSE);
    b.fill(1, 4, 0, 1, 4, 1, ROSE);
    b.fill(3, 4, 0, 3, 4, 1, ROSE);
    b
}

/// A gull's body; its wings are separate pieces that flap.
fn gull_body() -> B {
    let mut b = B::new(5, 12, 4);
    b.ball([2.5, 5.5, 2.0], [2.0, 5.0, 1.8], WHITE);
    b.fill(1, 10, 2, 3, 11, 2, GULL_GREY);
    b.ball([2.5, 1.6, 2.6], [1.4, 1.5, 1.3], WHITE);
    b.set(2, 0, 2, YELLOW);
    b
}

/// A gull's right wing, from its root in the middle of the model (so it
/// turns about the root); the left wing is the same turned round.
fn gull_wing() -> B {
    let mut b = B::new(26, 5, 1);
    b.fill(13, 0, 0, 25, 4, 0, GULL_GREY);
    b.fill(22, 1, 0, 25, 4, 0, BLACK);
    b
}

/// A squirrel with its bushy tail up.
fn squirrel() -> B {
    let mut b = B::new(4, 11, 10);
    b.ball([2.0, 4.0, 2.5], [1.6, 2.8, 2.2], SQUIRREL);
    b.ball([2.0, 1.6, 4.2], [1.4, 1.4, 1.3], SQUIRREL);
    b.set(1, 1, 6, SQUIRREL);
    b.set(2, 1, 6, SQUIRREL);
    b.lump([2.0, 8.5, 5.5], [1.5, 1.7, 3.8], PEACH);
    b.set(1, 0, 4, INK);
    b
}

/// A car park's pay machine: a grey box with a lit screen and a slot.
fn pay_machine() -> B {
    let (w, d, h) = (v(0.5), v(0.36), v(1.45));
    let mut b = B::new(w, d, h);
    b.fill(1, 1, 0, w - 2, d - 2, 2, INK);
    b.fill(0, 0, 3, w - 1, d - 1, h - 1, METAL);
    b.fill(0, 0, h - 4, w - 1, d - 1, h - 1, ROOF_BLUE);
    b.fill(3, 0, h - 14, w - 4, 0, h - 8, GLASS_LIT);
    b.fill(4, 0, h - 19, w - 5, 0, h - 18, YELLOW);
    b.fill(2, 0, 10, w - 3, 0, 13, INK);
    b
}

// ── For the town's events ────────────────────────────────────────────────

/// A stage for a concert: a deck on legs, a truss with lights, speakers.
fn stage() -> B {
    let (w, d, h) = (v(6.4), v(3.6), v(4.2));
    let mut b = B::new(w, d, h);
    let deck = v(0.9);
    b.fill(0, 0, 0, w - 1, d - 1, deck, STAGE);
    b.fill(0, 0, deck - 2, w - 1, d - 1, deck, WOOD);
    // A skirt of stripes round the front.
    for x in 0..w {
        if (x / 6) % 2 == 0 {
            b.fill(x, 0, 2, x, 0, deck - 4, LILAC);
        }
    }
    // Steps at one side.
    for s in 0..4 {
        b.fill(
            w - 1 - s * 4,
            d - 18,
            0,
            w - 1 - s * 4,
            d - 2,
            deck - s * 6,
            STONE,
        );
    }
    // The truss: two towers and a beam across, of crossed bars.
    for x in [2, w - 8] {
        b.fill(x, d - 8, deck, x + 5, d - 3, h - 9, METAL);
        b.fill(x + 1, d - 7, deck, x + 4, d - 4, h - 9, 0);
        for z in (deck..h - 9).step_by(8) {
            b.bar(
                [x as f32, (d - 8) as f32, z as f32],
                [x as f32 + 5.0, (d - 8) as f32, z as f32 + 7.0],
                0,
                METAL,
            );
        }
    }
    b.fill(2, d - 8, h - 9, w - 3, d - 3, h - 4, METAL);
    b.fill(3, d - 7, h - 8, w - 4, d - 4, h - 5, 0);
    // Spotlights under the beam, glowing.
    for x in (12..w - 12).step_by(18) {
        b.fill(x, d - 10, h - 14, x + 4, d - 6, h - 10, BLACK);
        b.fill(x + 1, d - 11, h - 13, x + 3, d - 11, h - 11, BULB);
    }
    // A backdrop with stars.
    b.fill(8, d - 2, deck, w - 9, d - 1, h - 12, LILAC);
    for k in 0..24 {
        let x = 12 + (hash(1, k, 1) % (w as u32 - 24)) as i32;
        let z = deck + 6 + (hash(1, k, 2) % (h as u32 - deck as u32 - 24)) as i32;
        b.fill(
            x,
            d - 3,
            z,
            x + 2,
            d - 3,
            z + 2,
            if k % 3 == 0 { YELLOW } else { WHITE },
        );
    }
    // Speakers each side of the deck.
    for x in [0, w - 18] {
        b.fill(x, 4, deck, x + 17, 18, deck + 40, BLACK);
        for (z, r) in [(deck + 12, 5.0), (deck + 30, 3.5)] {
            b.shape([x, 3, z - 6], [x + 17, 4, z + 6], METAL, |px, _, pz| {
                (px - x as f32 - 9.0).powi(2) + (pz - z as f32).powi(2) <= r * r
            });
        }
    }
    b
}

/// An open-air cinema's screen on two posts, glowing at night.
fn screen() -> B {
    let (w, h) = (v(7.2), v(5.0));
    let mut b = B::new(w, 16, h);
    for x in [4, w - 10] {
        b.fill(x, 6, 0, x + 5, 11, h - 1, METAL);
        b.fill(x - 4, 2, 0, x + 9, 15, 3, STONE);
    }
    b.fill(0, 4, v(1.4), w - 1, 6, h - 4, BLACK);
    b.fill(3, 3, v(1.4) + 3, w - 4, 3, h - 7, SCREEN);
    b
}

/// A deck chair for the cinema in the park.
fn deck_chair(cloth: u8) -> B {
    let mut b = B::new(16, 26, 22);
    b.bar([1.0, 2.0, 0.0], [1.0, 22.0, 18.0], 0, WOOD);
    b.bar([14.0, 2.0, 0.0], [14.0, 22.0, 18.0], 0, WOOD);
    b.bar([1.0, 20.0, 0.0], [1.0, 10.0, 9.0], 0, WOOD);
    b.bar([14.0, 20.0, 0.0], [14.0, 10.0, 9.0], 0, WOOD);
    for k in 0..20 {
        let y = 4 + k;
        let z = 4 + (k * 7) / 10 + if k < 8 { 0 } else { (k - 8) / 2 };
        b.fill(
            2,
            y,
            z,
            13,
            y,
            z,
            if (k / 3) % 2 == 0 { cloth } else { WHITE },
        );
    }
    b
}

/// A market stall: a table of wares under a striped canopy.
fn stall(canopy: u8, wares: [u8; 3]) -> B {
    let (w, d, h) = (v(2.4), v(1.4), v(2.4));
    let mut b = B::new(w, d, h);
    b.fill(0, 4, 0, w - 1, d - 1, 22, WOOD);
    b.fill(1, 5, 0, w - 2, d - 2, 20, DOOR_DARK);
    b.fill(0, 4, 21, w - 1, d - 1, 22, TRIM);
    for (i, colour) in wares.iter().enumerate() {
        let x0 = 4 + i as i32 * (w - 8) / 3;
        for k in 0..6 {
            b.ball(
                [
                    (x0 + 3 + (k % 3) * 5) as f32,
                    (10 + (k / 3) * 7) as f32,
                    24.0,
                ],
                [2.6, 2.6, 2.2],
                *colour,
            );
        }
    }
    for x in [0, w - 3] {
        b.fill(x, 2, 0, x + 2, 4, h - 6, WOOD);
        b.fill(x, d - 3, 0, x + 2, d - 1, h - 6, WOOD);
    }
    for k in 0..12 {
        let z = h - 7 + k / 3;
        let y = k * 3;
        for x in 0..w {
            b.fill(
                x,
                y,
                z,
                x,
                y + 2,
                z,
                if (x / 6) % 2 == 0 { canopy } else { WHITE },
            );
        }
    }
    // A string of bulbs along the front.
    for x in (3..w - 3).step_by(8) {
        b.fill(x, 0, h - 8, x + 1, 1, h - 7, BULB);
    }
    b
}

/// A placard on a stick, as carried in a march.
fn placard(colour: u8) -> B {
    let mut b = B::new(18, 3, 40);
    b.fill(8, 1, 0, 9, 2, 28, WOOD);
    b.fill(0, 0, 20, 17, 1, 39, colour);
    b.fill(1, 0, 21, 16, 0, 38, WHITE);
    for (k, z) in [26, 30, 34].into_iter().enumerate() {
        let len = 10 + (hash(colour as i32, k as i32, 0) % 4) as i32;
        b.fill(3, 0, z, 3 + len, 0, z + 1, colour);
    }
    b
}

/// A banner across a street on two poles, for a march or a fair.
fn banner(colour: u8) -> B {
    let (w, h) = (v(4.8), v(3.2));
    let mut b = B::new(w, 4, h);
    for x in [0, w - 3] {
        b.fill(x, 1, 0, x + 2, 3, h - 1, WOOD);
    }
    b.fill(3, 1, h - 30, w - 4, 1, h - 4, colour);
    b.fill(5, 0, h - 28, w - 6, 0, h - 6, WHITE);
    let mut x = 10;
    let mut k = 0;
    while x < w - 14 {
        let wide = 4 + (hash(colour as i32, k, 9) % 4) as i32;
        b.fill(x, 0, h - 22, x + wide, 0, h - 12, colour);
        b.fill(x + 1, 0, h - 20, x + wide - 1, 0, h - 14, WHITE);
        x += wide + 3;
        k += 1;
    }
    b
}

/// A street musician's little platform: a box to stand on, an open case.
fn busker_spot() -> B {
    let mut b = B::new(30, 24, 30);
    b.fill(0, 6, 0, 18, 22, 8, WOOD);
    b.fill(20, 2, 0, 29, 14, 3, BLACK);
    b.fill(21, 3, 2, 28, 13, 3, ROOF_RED);
    for k in 0..4 {
        b.fill(22 + k * 2, 5 + k * 2, 3, 23 + k * 2, 5 + k * 2, 3, GOLD);
    }
    // A microphone stand.
    b.fill(9, 4, 9, 9, 4, 28, METAL);
    b.fill(8, 3, 26, 10, 5, 29, INK);
    b
}

/// Every model, by name.
pub fn all() -> Vec<(&'static str, B)> {
    let home = House::new;
    vec![
        // The old centre: warm walls, tiled roofs, balconies with pots, shutters.
        (
            "home_old_a",
            building(&House {
                balconies: &[(0, 1), (1, 0), (1, 2)],
                shutters: Some(ROOF_GREEN),
                chimney: true,
                roof_kind: Roof::Gable,
                salt: 1,
                ..home(CREAM, ROOF_RED, 2)
            }),
        ),
        (
            "home_old_b",
            building(&House {
                balconies: &[(0, 0), (0, 2)],
                shutters: Some(DOOR),
                boxes: Some(FLOWER),
                salt: 2,
                ..home(PEACH, ROOF_RED, 2)
            }),
        ),
        (
            "home_old_c",
            building(&House {
                width: 150,
                balconies: &[(1, 1), (2, 0), (2, 1)],
                shutters: Some(TRIM),
                chimney: true,
                roof_kind: Roof::Gable,
                salt: 3,
                ..home(ROSE, ROOF_RED, 3)
            }),
        ),
        // The town: cool colours, taller, flower boxes, climbers.
        (
            "home_town_a",
            building(&House {
                boxes: Some(YELLOW),
                climber: Some(true),
                salt: 4,
                ..home(SKY, ROOF_BLUE, 3)
            }),
        ),
        (
            "home_town_b",
            building(&House {
                boxes: Some(FLOWER),
                chimney: true,
                band: STONE,
                salt: 5,
                ..home(LILAC, ROOF_BLUE, 2)
            }),
        ),
        (
            "home_town_c",
            building(&House {
                width: 150,
                balconies: &[(1, 1), (3, 1)],
                climber: Some(false),
                salt: 6,
                ..home(CREAM, ROOF_BLUE, 4)
            }),
        ),
        // The green side: low houses, plants up the walls and on the roofs.
        (
            "home_garden_a",
            building(&House {
                width: 150,
                depth: 140,
                climber: Some(true),
                garden: true,
                boxes: Some(FLOWER),
                salt: 7,
                ..home(MINT, ROOF_GREEN, 1)
            }),
        ),
        (
            "home_garden_b",
            building(&House {
                climber: Some(false),
                shutters: Some(ROOF_GREEN),
                roof_kind: Roof::Gable,
                chimney: true,
                salt: 8,
                ..home(CREAM, ROOF_GREEN, 1)
            }),
        ),
        (
            "home_garden_c",
            building(&House {
                balconies: &[(0, 1)],
                climber: Some(true),
                garden: true,
                shutters: Some(LEAF_DARK),
                salt: 9,
                ..home(PEACH, ROOF_GREEN, 2)
            }),
        ),
        // Villas: detached houses in their gardens.
        ("villa_a", villa(CREAM, ROOF_RED, 1, 10, true)),
        ("villa_b", villa(SKY, ROOF_BLUE, 1, 11, false)),
        ("villa_c", villa(ROSE, ROOF_RED, 2, 12, true)),
        ("villa_d", villa(MINT, ROOF_GREEN, 1, 13, true)),
        // Shops: what they sell is in their name, and in the generator's table.
        (
            "shop_bakery",
            building(&House {
                shop: true,
                awning: AWNING,
                sign: Some(WOOD),
                shutters: Some(DOOR),
                chimney: true,
                salt: 14,
                ..home(CREAM, ROOF_RED, 1)
            }),
        ),
        (
            "shop_florist",
            building(&House {
                shop: true,
                awning: FLOWER,
                sign: Some(LEAF_DARK),
                boxes: Some(FLOWER),
                climber: Some(false),
                salt: 15,
                ..home(MINT, ROOF_GREEN, 2)
            }),
        ),
        (
            "shop_cafe",
            building(&House {
                shop: true,
                awning: ROOF_RED,
                sign: Some(DOOR),
                balconies: &[(1, 0), (1, 2)],
                salt: 16,
                ..home(ROSE, ROOF_BLUE, 2)
            }),
        ),
        (
            "shop_grocer",
            building(&House {
                depth: 130,
                shop: true,
                awning: LEAF,
                sign: Some(BARK),
                boxes: Some(YELLOW),
                salt: 17,
                ..home(PEACH, ROOF_GREEN, 1)
            }),
        ),
        ("cafe_table", cafe_table()),
        ("crates", crates()),
        ("flower_buckets", flower_buckets()),
        ("sign_board", sign_board()),
        ("fountain", fountain(v(3.6))),
        ("fountain_small", fountain(v(2.4))),
        ("kiosk", kiosk()),
        ("lamp", lamp()),
        ("traffic_light", traffic_light()),
        ("footbridge", footbridge()),
        ("reeds", reeds()),
        ("fish", fish()),
        ("duck", duck()),
        ("duckling", duckling()),
        ("pigeon", pigeon()),
        ("gull_body", gull_body()),
        ("gull_wing", gull_wing()),
        ("squirrel", squirrel()),
        ("tree", tree(LEAF, 1)),
        ("tree_dark", tree(LEAF_DARK, 2)),
        ("tree_slim", tree_slim(3)),
        ("bench", bench()),
        ("planter", planter(v(1.5))),
        ("planter_small", planter(v(0.8))),
        ("car_small_red", car(ROOF_RED, Car::Small, TRIM)),
        ("car_small_blue", car(ROOF_BLUE, Car::Small, TRIM)),
        ("car_small_cream", car(CREAM, Car::Small, TRIM)),
        ("car_small_mint", car(MINT, Car::Small, TRIM)),
        ("car_taxi", car(YELLOW, Car::Taxi, TRIM)),
        ("car_police", car(POLICE, Car::Police, WHITE)),
        ("car_limo", car(BLACK, Car::Limo, CHROME)),
        ("car_sport", car(ROOF_RED, Car::Sport, WHITE)),
        ("car_van_cream", car(CREAM, Car::Van, ROOF_RED)),
        ("car_van_sky", car(SKY, Car::Van, TRIM)),
        ("car_icecream", car(ROSE, Car::IceCream, TRIM)),
        ("car_ambulance", car(WHITE, Car::Ambulance, ROOF_RED)),
        ("car_fire", car(ROOF_RED, Car::Fire, WHITE)),
        ("car_wheel", car_wheel()),
        ("bike_a", bike(ROOF_RED, false)),
        ("bike_b", bike(ROOF_BLUE, true)),
        ("bike_c", bike(MINT, false)),
        ("bike_crank", crank()),
        ("clue", clue()),
        ("cone", cone()),
        ("stage", stage()),
        ("screen", screen()),
        ("deck_chair_a", deck_chair(ROOF_RED)),
        ("deck_chair_b", deck_chair(ROOF_BLUE)),
        ("stall_fruit", stall(ROOF_GREEN, [ROOF_RED, YELLOW, LIME])),
        ("stall_flowers", stall(FLOWER, [FLOWER, LILAC, YELLOW])),
        ("placard_a", placard(ROOF_RED)),
        ("placard_b", placard(ROOF_BLUE)),
        ("placard_c", placard(ROOF_GREEN)),
        ("banner", banner(ROOF_RED)),
        ("busker_spot", busker_spot()),
        ("parking_sign", parking_sign()),
        ("pay_machine", pay_machine()),
    ]
}
