//! Voxel geometry without an engine: grids of voxels, greedy meshing with
//! baked ambient occlusion, halving for distance, MagicaVoxel files, and the
//! compact "baked" form the build writes.
//!
//! It is shared by the game (`vox.rs`, for the figures sculpted at run time)
//! and by `build.rs`, which meshes every model of the city once, at build
//! time, so the browser never meshes a building: a building at 4 cm a voxel
//! is millions of cells, and meshing it is work for the build machine.
//!
//! Axes are the game's: `x` right, `y` up, `z` back (a model's front is its
//! low-`z` side, which faces `-z` in the world).

// Also compiled into the build script, outside the crate's own lints.
#![allow(clippy::chunks_exact_to_as_chunks)]

/// Metres to a voxel, for everything: buildings, cars, trees and people.
pub const VOXEL: f32 = 0.04;

/// A box of voxels. `0` is empty; other values index the palette.
#[derive(Clone, Debug, PartialEq)]
pub struct Grid {
    /// Voxels along `x`, `y` (up) and `z`.
    pub size: [u32; 3],
    pub cells: Vec<u8>,
    /// sRGB colours; index 0 is unused. Always 256 entries.
    pub palette: Vec<[u8; 3]>,
    /// Which palette entries glow at night (lit windows, lamps, lights).
    pub glow: Vec<bool>,
}

/// One merged face: a rectangle on the plane `plane` across axis `axis`,
/// from (`a`, `b`) over `wide` by `tall` cells on the two other axes
/// (`(axis + 1) % 3` and `(axis + 2) % 3`), facing `+axis` when `positive`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Face {
    pub axis: u8,
    pub positive: bool,
    pub plane: u16,
    pub a: u16,
    pub b: u16,
    pub wide: u16,
    pub tall: u16,
    pub colour: u8,
    /// Occlusion at each corner, 0 (open) to 3, anticlockwise from (a, b).
    pub shade: [u8; 4],
}

impl Grid {
    pub fn empty(size: [u32; 3]) -> Self {
        Self {
            size,
            cells: vec![0; (size[0] * size[1] * size[2]) as usize],
            palette: vec![[255, 255, 255]; 256],
            glow: vec![false; 256],
        }
    }

    #[inline]
    fn index(&self, x: u32, y: u32, z: u32) -> usize {
        (x + self.size[0] * (y + self.size[1] * z)) as usize
    }

    pub fn set(&mut self, x: u32, y: u32, z: u32, colour: u8) {
        let index = self.index(x, y, z);
        self.cells[index] = colour;
    }

    /// The voxel at a position, `0` outside the grid.
    #[inline]
    pub fn at(&self, x: i32, y: i32, z: i32) -> u8 {
        if x >= 0
            && y >= 0
            && z >= 0
            && (x as u32) < self.size[0]
            && (y as u32) < self.size[1]
            && (z as u32) < self.size[2]
        {
            self.cells[self.index(x as u32, y as u32, z as u32)]
        } else {
            0
        }
    }

    pub fn filled(&self) -> usize {
        self.cells.iter().filter(|c| **c != 0).count()
    }

    /// The grid's faces as merged rectangles, with soft ambient occlusion
    /// baked into their corners. The underside of the bottom layer stands on
    /// the ground and is never seen: it is left out.
    pub fn faces(&self) -> Vec<Face> {
        self.faces_with(true)
    }

    /// The faces, with or without ambient occlusion. Without, faces merge
    /// into far bigger rectangles: at 4 cm a voxel, a building's every
    /// window frame and sill would otherwise cut its walls into strips of
    /// shading (about three times the faces).
    pub fn faces_with(&self, ao: bool) -> Vec<Face> {
        let size = [
            self.size[0] as i32,
            self.size[1] as i32,
            self.size[2] as i32,
        ];
        let mut faces = Vec::new();
        for d in 0..3usize {
            let (u, v) = ((d + 1) % 3, (d + 2) % 3);
            let mut mask: Vec<Option<(u8, [u8; 4])>> = vec![None; (size[u] * size[v]) as usize];
            for side in [-1i32, 1] {
                for slice in 0..size[d] {
                    if d == 1 && side < 0 && slice == 0 {
                        continue;
                    }
                    let cell = |a: i32, b: i32, layer: i32| {
                        let mut p = [0; 3];
                        p[d] = layer;
                        p[u] = a;
                        p[v] = b;
                        self.at(p[0], p[1], p[2])
                    };
                    let front = slice + side;
                    let mut any = false;
                    for b in 0..size[v] {
                        for a in 0..size[u] {
                            let slot = (a + b * size[u]) as usize;
                            let colour = cell(a, b, slice);
                            if colour == 0 || cell(a, b, front) != 0 {
                                mask[slot] = None;
                                continue;
                            }
                            // For each corner, how many of the three cells
                            // around it, in the layer in front, are filled.
                            let filled =
                                |da: i32, db: i32| (cell(a + da, b + db, front) != 0) as u8;
                            let corner = |da: i32, db: i32| {
                                let (s1, s2) = (filled(da, 0), filled(0, db));
                                if s1 + s2 == 2 {
                                    3
                                } else {
                                    s1 + s2 + filled(da, db)
                                }
                            };
                            let shade = if ao {
                                [corner(-1, -1), corner(1, -1), corner(1, 1), corner(-1, 1)]
                            } else {
                                [0; 4]
                            };
                            mask[slot] = Some((colour, shade));
                            any = true;
                        }
                    }
                    if !any {
                        continue;
                    }
                    let plane = if side > 0 { slice + 1 } else { slice };
                    for b in 0..size[v] {
                        let mut a = 0;
                        while a < size[u] {
                            let Some(key) = mask[(a + b * size[u]) as usize] else {
                                a += 1;
                                continue;
                            };
                            let mut wide = 1;
                            while a + wide < size[u]
                                && mask[(a + wide + b * size[u]) as usize] == Some(key)
                            {
                                wide += 1;
                            }
                            let mut tall = 1;
                            'grow: while b + tall < size[v] {
                                for k in 0..wide {
                                    if mask[(a + k + (b + tall) * size[u]) as usize] != Some(key) {
                                        break 'grow;
                                    }
                                }
                                tall += 1;
                            }
                            for db in 0..tall {
                                for da in 0..wide {
                                    mask[(a + da + (b + db) * size[u]) as usize] = None;
                                }
                            }
                            faces.push(Face {
                                axis: d as u8,
                                positive: side > 0,
                                plane: plane as u16,
                                a: a as u16,
                                b: b as u16,
                                wide: wide as u16,
                                tall: tall as u16,
                                colour: key.0,
                                shade: key.1,
                            });
                            a += wide;
                        }
                    }
                }
            }
        }
        faces
    }

    /// The same grid at half the resolution: each block of 2×2×2 voxels
    /// becomes one, of the colour most of them have, if at least two are
    /// filled. About a quarter of the faces: what far chunks are drawn with.
    pub fn halved(&self) -> Grid {
        let size = self.size.map(|s| s.div_ceil(2));
        let mut out = Grid {
            size,
            cells: vec![0; (size[0] * size[1] * size[2]) as usize],
            palette: self.palette.clone(),
            glow: self.glow.clone(),
        };
        for z in 0..size[2] {
            for y in 0..size[1] {
                for x in 0..size[0] {
                    let mut counts: [(u8, u8); 8] = [(0, 0); 8];
                    let mut filled = 0;
                    for k in 0..8u32 {
                        let colour = self.at(
                            (x * 2 + (k & 1)) as i32,
                            (y * 2 + ((k >> 1) & 1)) as i32,
                            (z * 2 + ((k >> 2) & 1)) as i32,
                        );
                        if colour == 0 {
                            continue;
                        }
                        filled += 1;
                        if let Some(slot) = counts.iter_mut().find(|(c, n)| *c == colour || *n == 0)
                        {
                            *slot = (colour, slot.1 + 1);
                        }
                    }
                    if filled >= 2 {
                        let colour = counts
                            .iter()
                            .max_by_key(|(_, n)| *n)
                            .map(|(c, _)| *c)
                            .unwrap_or(0);
                        out.set(x, y, z, colour);
                    }
                }
            }
        }
        out
    }

    /// Read a MagicaVoxel file: the first model in it and its palette.
    ///
    /// MagicaVoxel's axes are `x` right, `y` into the screen, `z` up; the
    /// model is turned to the game's (`y` up, front towards `-z`) without
    /// mirroring it.
    pub fn parse_vox(bytes: &[u8]) -> Result<Self, String> {
        let word = |at: usize| -> Result<u32, String> {
            bytes
                .get(at..at + 4)
                .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                .ok_or_else(|| "truncated".to_string())
        };
        if bytes.get(0..4) != Some(b"VOX ") {
            return Err("not a .vox file".into());
        }
        let mut at = 8;
        let mut size = None;
        let mut voxels: Vec<[u8; 4]> = Vec::new();
        let mut palette = vec![[255u8, 255, 255]; 256];
        while at + 12 <= bytes.len() {
            let id = &bytes[at..at + 4];
            let content = word(at + 4)? as usize;
            let body = at + 12;
            if id == b"MAIN" {
                at = body;
                continue;
            }
            let end = body
                .checked_add(content)
                .filter(|end| *end <= bytes.len())
                .ok_or("truncated chunk")?;
            match id {
                b"SIZE" if size.is_none() => {
                    size = Some([word(body)?, word(body + 4)?, word(body + 8)?])
                }
                b"XYZI" if voxels.is_empty() => {
                    let count = word(body)? as usize;
                    let data = bytes
                        .get(body + 4..body + 4 + count * 4)
                        .ok_or("truncated voxels")?;
                    voxels = data
                        .chunks_exact(4)
                        .map(|v| [v[0], v[1], v[2], v[3]])
                        .collect();
                }
                b"RGBA" => {
                    for (i, rgba) in bytes[body..end].chunks_exact(4).take(255).enumerate() {
                        palette[i + 1] = [rgba[0], rgba[1], rgba[2]];
                    }
                }
                _ => {}
            }
            at = end;
        }
        let file = size.ok_or("no SIZE chunk")?;
        let mut grid = Self::empty([file[0], file[2], file[1]]);
        grid.palette = palette;
        for [x, y, z, colour] in voxels {
            let (x, y, z) = (x as u32, y as u32, z as u32);
            if x < file[0] && y < file[1] && z < file[2] {
                grid.set(file[0] - 1 - x, z, y, colour);
            }
        }
        Ok(grid)
    }
}

/// A model meshed at build time: its size, palette, and faces at full, half
/// and a quarter of the resolution (`half` is the far model).
#[derive(Clone, Debug, PartialEq)]
pub struct Baked {
    pub size: [u32; 3],
    pub palette: Vec<[u8; 3]>,
    pub glow: Vec<bool>,
    pub full: Vec<Face>,
    /// At half the resolution (8 cm a voxel): the lots a street away.
    pub mid: Vec<Face>,
    /// At a quarter (16 cm a voxel): far away.
    pub half: Vec<Face>,
}

const MAGIC: &[u8; 4] = b"HWB2";

/// Above this many faces with occlusion, a model is meshed without.
pub const AO_BUDGET: usize = 2500;

impl Baked {
    /// Mesh a model: at full resolution, at half (8 cm a voxel) for the
    /// lots across the street, and at a quarter (16 cm) for far away. Small models keep their ambient occlusion; big ones
    /// (houses, trees) give it up for far fewer faces, the sun's shadows
    /// doing that work for them.
    pub fn of(grid: &Grid) -> Self {
        let halved = grid.halved();
        let mut full = grid.faces_with(true);
        let ao = full.len() <= AO_BUDGET;
        if !ao {
            full = grid.faces_with(false);
        }
        Self {
            size: grid.size,
            palette: grid.palette.clone(),
            glow: grid.glow.clone(),
            full,
            mid: halved.faces_with(ao),
            half: halved.halved().faces_with(ao),
        }
    }

    /// The size of the middle model, in its own (twice bigger) voxels.
    pub fn mid_size(&self) -> [u32; 3] {
        self.size.map(|s| s.div_ceil(2))
    }

    /// The size of the far model, in its own (four times bigger) voxels.
    pub fn far_size(&self) -> [u32; 3] {
        self.size.map(|s| s.div_ceil(2).div_ceil(2))
    }

    /// The bytes the game embeds: 13 a face.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(
            16 + 256 * 4 + (self.full.len() + self.mid.len() + self.half.len()) * 13,
        );
        out.extend_from_slice(MAGIC);
        for s in self.size {
            out.extend_from_slice(&(s as u16).to_le_bytes());
        }
        let used = self
            .full
            .iter()
            .chain(&self.mid)
            .chain(&self.half)
            .map(|f| f.colour as usize)
            .max()
            .unwrap_or(0)
            + 1;
        out.extend_from_slice(&(used as u16).to_le_bytes());
        for i in 0..used {
            out.extend_from_slice(&self.palette[i]);
            out.push(self.glow[i] as u8);
        }
        for faces in [&self.full, &self.mid, &self.half] {
            out.extend_from_slice(&(faces.len() as u32).to_le_bytes());
            for f in faces {
                out.push(f.axis | (f.positive as u8) << 2);
                for n in [f.plane, f.a, f.b, f.wide, f.tall] {
                    out.extend_from_slice(&n.to_le_bytes());
                }
                out.push(f.colour);
                out.push(f.shade[0] | f.shade[1] << 2 | f.shade[2] << 4 | f.shade[3] << 6);
            }
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        let mut at = 0;
        let mut take = |n: usize| -> Result<&[u8], String> {
            let slice = bytes.get(at..at + n).ok_or("truncated")?;
            at += n;
            Ok(slice)
        };
        if take(4)? != MAGIC {
            return Err("not a baked model".into());
        }
        let u16_of = |b: &[u8]| u16::from_le_bytes([b[0], b[1]]);
        let mut size = [0u32; 3];
        for s in &mut size {
            *s = u16_of(take(2)?) as u32;
        }
        let used = u16_of(take(2)?) as usize;
        let mut palette = vec![[255u8, 255, 255]; 256];
        let mut glow = vec![false; 256];
        for i in 0..used.min(256) {
            let e = take(4)?;
            palette[i] = [e[0], e[1], e[2]];
            glow[i] = e[3] != 0;
        }
        let mut lists = [Vec::new(), Vec::new(), Vec::new()];
        for list in &mut lists {
            let n = take(4)?;
            let n = u32::from_le_bytes([n[0], n[1], n[2], n[3]]) as usize;
            list.reserve(n);
            for _ in 0..n {
                let e = take(13)?;
                let n = |i: usize| u16_of(&e[1 + i * 2..]);
                list.push(Face {
                    axis: e[0] & 3,
                    positive: e[0] & 4 != 0,
                    plane: n(0),
                    a: n(1),
                    b: n(2),
                    wide: n(3),
                    tall: n(4),
                    colour: e[11],
                    shade: [e[12] & 3, (e[12] >> 2) & 3, (e[12] >> 4) & 3, e[12] >> 6],
                });
            }
        }
        let [full, mid, half] = lists;
        Ok(Self {
            size,
            palette,
            glow,
            full,
            mid,
            half,
        })
    }
}

impl Face {
    /// The face's corners, in voxels from the grid's corner, anticlockwise
    /// in (a, b).
    pub fn corners(&self) -> [[f32; 3]; 4] {
        let d = self.axis as usize;
        let (u, v) = ((d + 1) % 3, (d + 2) % 3);
        let point = |a: u16, b: u16| {
            let mut p = [0.0; 3];
            p[d] = self.plane as f32;
            p[u] = a as f32;
            p[v] = b as f32;
            p
        };
        [
            point(self.a, self.b),
            point(self.a + self.wide, self.b),
            point(self.a + self.wide, self.b + self.tall),
            point(self.a, self.b + self.tall),
        ]
    }

    pub fn normal(&self) -> [f32; 3] {
        let mut n = [0.0; 3];
        n[self.axis as usize] = if self.positive { 1.0 } else { -1.0 };
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(size: [u32; 3]) -> Grid {
        let mut g = Grid::empty(size);
        g.cells.iter_mut().for_each(|c| *c = 1);
        g
    }

    #[test]
    fn baking_round_trips() {
        let mut g = solid([5, 4, 3]);
        g.set(2, 3, 1, 7);
        g.glow[7] = true;
        g.palette[7] = [1, 2, 3];
        let baked = Baked::of(&g);
        let back = Baked::decode(&baked.encode()).unwrap();
        assert_eq!(back.full, baked.full);
        assert_eq!(back.mid, baked.mid);
        assert_eq!(back.half, baked.half);
        assert_eq!(back.size, [5, 4, 3]);
        assert!(back.glow[7] && !back.glow[1]);
        assert_eq!(back.palette[7], [1, 2, 3]);
        assert!(Baked::decode(b"nope").is_err());
    }
}
