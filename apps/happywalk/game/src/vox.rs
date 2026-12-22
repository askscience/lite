//! `VoxPlugin`: voxel models. Everything in the game that is made of voxels
//! is drawn from them, and every voxel is the same size ([`VOXEL`], 4 cm):
//! a building's bricks, a car's lights and a person's nose.
//!
//! * **Models are found by name.** The city's models are recipes in
//!   `src/models.rs` (and any MagicaVoxel file dropped in `assets/vox/`),
//!   meshed once **at build time** by `build.rs` (`voxmesh.rs` does the
//!   work); the game embeds the faces and only turns them into vertex
//!   arrays. `VoxLibrary::mesh("lamp")` is all a module needs.
//! * **Greedy meshing.** Neighbouring faces of one colour and one shading
//!   are merged into a single rectangle, so a building is a few thousand
//!   quads instead of millions.
//! * **Soft ambient occlusion**, baked into the vertex colours: corners and
//!   creases are a little darker, which is most of the voxel look.
//! * **One material.** Colour comes from the vertices, so all models share
//!   one material and the same model placed many times shares its mesh.
//!   What glows at night (lit windows, lamps, headlights) is in the same
//!   mesh, marked by its texture coordinates: they point at the white texel
//!   of a two-texel emissive texture, the rest at the black one, and
//!   `sky.rs` turns the material's emission up after sunset ([`NightGlow`]).
//!   One mesh fewer per chunk and per car: on WebGL2 the engine's cost per
//!   mesh, not the triangles, is what a frame pays most for.
//!
//! The figures (`figure.rs`) are sculpted at run time from a look and meshed
//! here with the same code.
//!
//! A model's axes follow the game: `x` right, `y` up, `-z` the front. Its
//! origin is the centre of its base, and its unit is the voxel.

use std::collections::HashMap;

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;

pub use crate::voxmesh::VOXEL;

/// How many voxels of a model a voxel of its far version stands for.
pub const FAR_SCALE: f32 = 4.0;

/// How finely a model is drawn: what the city's chunks pick by how far they
/// are from the character.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Detail {
    /// 4 cm a voxel: the lots right by the character.
    Full,
    /// 8 cm: across the street and a little beyond.
    Mid,
    /// 16 cm: far away, without the small things.
    Far,
}

impl Detail {
    /// How many of the model's voxels a voxel of this version stands for.
    pub fn scale(self) -> f32 {
        match self {
            Detail::Full => 1.0,
            Detail::Mid => 2.0,
            Detail::Far => FAR_SCALE,
        }
    }
}
use crate::voxmesh::{Baked, Face, Grid};

include!(concat!(env!("OUT_DIR"), "/vox_baked.rs"));

/// How dark a vertex is with 0, 1, 2 or 3 of its three neighbours filled.
const SHADE: [f32; 4] = [1.0, 0.88, 0.76, 0.64];

/// A box of voxels made in the game (a figure), with its palette.
#[derive(Clone, Debug, PartialEq)]
pub struct VoxModel {
    /// Voxels along `x`, `y` (up) and `z`.
    pub size: UVec3,
    grid: Grid,
}

impl VoxModel {
    pub fn empty(size: UVec3) -> Self {
        Self {
            size,
            grid: Grid::empty(size.to_array()),
        }
    }

    pub fn set(&mut self, x: u32, y: u32, z: u32, colour: u8) {
        self.grid.set(x, y, z, colour);
    }

    /// A model from its cells (`x + size.x * (y + size.y * z)`) and its
    /// palette of 256 colours.
    pub fn from_parts(size: UVec3, cells: Vec<u8>, palette: Vec<[u8; 3]>) -> Self {
        debug_assert_eq!(cells.len(), (size.x * size.y * size.z) as usize);
        debug_assert_eq!(palette.len(), 256);
        Self {
            size,
            grid: Grid {
                size: size.to_array(),
                cells,
                palette,
                glow: vec![false; 256],
            },
        }
    }

    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let grid = Grid::parse_vox(bytes)?;
        Ok(Self {
            size: UVec3::from_array(grid.size),
            grid,
        })
    }

    /// The sRGB colour of the voxel at a position, if there is one.
    pub fn colour_at(&self, x: i32, y: i32, z: i32) -> Option<[u8; 3]> {
        match self.grid.at(x, y, z) {
            0 => None,
            index => Some(self.grid.palette[index as usize]),
        }
    }

    pub fn filled(&self) -> usize {
        self.grid.filled()
    }

    pub fn at(&self, x: i32, y: i32, z: i32) -> u8 {
        self.grid.at(x, y, z)
    }

    /// The model's faces as merged rectangles.
    pub fn quads(&self) -> Vec<Face> {
        self.grid.faces()
    }

    pub fn halved(&self) -> VoxModel {
        let grid = self.grid.halved();
        Self {
            size: UVec3::from_array(grid.size),
            grid,
        }
    }

    pub fn mesh(&self) -> Mesh {
        self.geometry().mesh()
    }

    /// The model's faces as vertex arrays, around the centre of its base,
    /// in voxels.
    pub fn geometry(&self) -> Geometry {
        geometry_of(
            &self.grid.faces(),
            self.grid.size,
            &self.grid.palette,
            &self.grid.glow,
        )
    }
}

/// Linear colour of an sRGB triple.
fn linear(srgb: [u8; 3]) -> [f32; 3] {
    let c = Color::srgb_u8(srgb[0], srgb[1], srgb[2]).to_linear();
    [c.red, c.green, c.blue]
}

/// Faces as vertex arrays, around the centre of the base; what glows at
/// night is marked ([`GLOWS`]).
pub fn geometry_of(faces: &[Face], size: [u32; 3], palette: &[[u8; 3]], glow: &[bool]) -> Geometry {
    let centre = [size[0] as f32 / 2.0, 0.0, size[2] as f32 / 2.0];
    let mut out = Geometry::default();
    for face in faces {
        // What glows goes in with the rest, marked: see `Geometry::mesh`.
        let glows = glow[face.colour as usize];
        let target = &mut out;
        let first = target.positions.len() as u32;
        let base = linear(palette[face.colour as usize]);
        let normal = face.normal();
        for (corner, shade) in face.corners().iter().zip(face.shade) {
            target.positions.push([
                corner[0] - centre[0],
                corner[1] - centre[1],
                corner[2] - centre[2],
            ]);
            target.normals.push(normal);
            let s = SHADE[shade as usize];
            target.colours.push([
                base[0] * s,
                base[1] * s,
                base[2] * s,
                if glows { GLOWS } else { 1.0 },
            ]);
        }
        // Split along the diagonal that keeps the shading smooth.
        let split = if face.shade[0] + face.shade[2] > face.shade[1] + face.shade[3] {
            [1, 2, 3, 1, 3, 0]
        } else {
            [0, 1, 2, 0, 2, 3]
        };
        for i in split.chunks_exact(3) {
            let tri = if face.positive {
                [i[0], i[1], i[2]]
            } else {
                [i[0], i[2], i[1]]
            };
            target.indices.extend(tri.map(|k| first + k));
        }
    }
    out
}

/// The alpha of a vertex colour that glows at night. The material is
/// opaque, so alpha is free to say it; `Geometry::mesh` turns it into the
/// texture coordinate of the emissive texture's white texel.
pub const GLOWS: f32 = 0.0;

/// Vertex arrays to draw: positions, normals, colours (linear, with the
/// shading in them; alpha [`GLOWS`] for what glows at night) and triangles. Several are merged into one mesh to draw
/// many things in one go.
#[derive(Clone, Debug, Default)]
pub struct Geometry {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub colours: Vec<[f32; 4]>,
    pub indices: Vec<u32>,
}

impl Geometry {
    pub fn with_capacity(quads: usize) -> Self {
        Self {
            positions: Vec::with_capacity(quads * 4),
            normals: Vec::with_capacity(quads * 4),
            colours: Vec::with_capacity(quads * 4),
            indices: Vec::with_capacity(quads * 6),
        }
    }

    pub fn triangles(&self) -> usize {
        self.indices.len() / 3
    }

    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    /// Add `other`, placed by `transform`.
    pub fn append(&mut self, other: &Geometry, transform: &Transform) {
        let first = self.positions.len() as u32;
        let matrix = transform.to_matrix();
        let turn = transform.rotation;
        self.positions.extend(
            other
                .positions
                .iter()
                .map(|p| matrix.transform_point3(Vec3::from(*p)).to_array()),
        );
        self.normals.extend(
            other
                .normals
                .iter()
                .map(|n| (turn * Vec3::from(*n)).to_array()),
        );
        self.colours.extend_from_slice(&other.colours);
        self.indices.extend(other.indices.iter().map(|i| i + first));
    }

    /// A flat rectangle facing up, from `min` to `max` (x, z) at height `y`.
    pub fn floor(&mut self, min: Vec2, max: Vec2, y: f32, colour: [f32; 4]) {
        self.quad(
            [
                [min.x, y, min.y],
                [min.x, y, max.y],
                [max.x, y, max.y],
                [max.x, y, min.y],
            ],
            [0.0, 1.0, 0.0],
            colour,
        );
    }

    /// A box's top and four sides (no bottom: it stands on the ground).
    pub fn block(&mut self, min: Vec3, max: Vec3, colour: [f32; 4]) {
        self.floor(
            Vec2::new(min.x, min.z),
            Vec2::new(max.x, max.z),
            max.y,
            colour,
        );
        let (a, b) = (min, max);
        self.quad(
            [
                [a.x, a.y, b.z],
                [b.x, a.y, b.z],
                [b.x, b.y, b.z],
                [a.x, b.y, b.z],
            ],
            [0.0, 0.0, 1.0],
            colour,
        );
        self.quad(
            [
                [b.x, a.y, a.z],
                [a.x, a.y, a.z],
                [a.x, b.y, a.z],
                [b.x, b.y, a.z],
            ],
            [0.0, 0.0, -1.0],
            colour,
        );
        self.quad(
            [
                [b.x, a.y, b.z],
                [b.x, a.y, a.z],
                [b.x, b.y, a.z],
                [b.x, b.y, b.z],
            ],
            [1.0, 0.0, 0.0],
            colour,
        );
        self.quad(
            [
                [a.x, a.y, a.z],
                [a.x, a.y, b.z],
                [a.x, b.y, b.z],
                [a.x, b.y, a.z],
            ],
            [-1.0, 0.0, 0.0],
            colour,
        );
    }

    /// One rectangle, corners anticlockwise seen from where it faces.
    fn quad(&mut self, corners: [[f32; 3]; 4], normal: [f32; 3], colour: [f32; 4]) {
        let first = self.positions.len() as u32;
        self.positions.extend(corners);
        self.normals.extend([normal; 4]);
        self.colours.extend([colour; 4]);
        self.indices
            .extend([first, first + 1, first + 2, first, first + 2, first + 3]);
    }

    pub fn mesh(&self) -> Mesh {
        // The emissive texture is two texels, black then white: a vertex
        // that glows samples the middle of the white one.
        let uvs: Vec<[f32; 2]> = self
            .colours
            .iter()
            .map(|c| {
                if c[3] == GLOWS {
                    [0.75, 0.5]
                } else {
                    [0.25, 0.5]
                }
            })
            .collect();
        let colours: Vec<[f32; 4]> = self
            .colours
            .iter()
            .map(|c| [c[0], c[1], c[2], 1.0])
            .collect();
        Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::RENDER_WORLD,
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, self.positions.clone())
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals.clone())
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
        .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, colours)
        .with_inserted_indices(Indices::U32(self.indices.clone()))
    }
}

/// How many triangles a voxel mesh has, carried by what shows it (the mesh
/// data itself is on the GPU), for counting what is drawn.
#[derive(Component, Clone, Copy, Debug)]
pub struct Triangles(pub u32);

struct Entry {
    size: UVec3,
    mesh: Handle<Mesh>,
    triangles: u32,
    full: Geometry,
    mid: Geometry,
    half: Geometry,
}

/// Every voxel model, by name, meshed once.
#[derive(Resource)]
pub struct VoxLibrary {
    models: HashMap<&'static str, Entry>,
    /// The one material all voxel models share.
    pub material: Handle<StandardMaterial>,
}

/// The material of lit windows, lamps and lights: its emission is turned up
/// at night by `sky.rs`, and is nothing by day.
#[derive(Resource, Clone)]
pub struct NightGlow(pub Handle<StandardMaterial>);

impl VoxLibrary {
    /// The mesh of a model (what the day lights). A missing model is a
    /// programming error: it is logged and drawn as nothing.
    pub fn mesh(&self, name: &str) -> Handle<Mesh> {
        match self.models.get(name) {
            Some(entry) => entry.mesh.clone(),
            None => {
                error!("no voxel model named {name:?}");
                Handle::default()
            }
        }
    }

    /// The model's size in voxels (`x`, `y` up, `z`).
    pub fn size(&self, name: &str) -> UVec3 {
        self.models
            .get(name)
            .map(|entry| entry.size)
            .unwrap_or(UVec3::ONE)
    }

    /// What to spawn to show `name` standing on `at`, turned `quarter_turns`
    /// quarter turns. Its night lights are in the same mesh.
    pub fn place(&self, name: &str, at: Vec3, quarter_turns: i32) -> impl Bundle {
        (
            Mesh3d(self.mesh(name)),
            MeshMaterial3d(self.material.clone()),
            Triangles(self.models.get(name).map(|m| m.triangles).unwrap_or(0)),
            Transform::from_translation(at)
                .with_rotation(Quat::from_rotation_y(
                    quarter_turns as f32 * std::f32::consts::FRAC_PI_2,
                ))
                .with_scale(Vec3::splat(VOXEL)),
        )
    }

    /// A model's vertex arrays (in voxels, around the centre of its base),
    /// at a detail: a coarser version's voxels count [`Detail::scale`] times.
    pub fn geometry(&self, name: &str, detail: Detail) -> Option<&Geometry> {
        self.models.get(name).map(|entry| match detail {
            Detail::Full => &entry.full,
            Detail::Mid => &entry.mid,
            Detail::Far => &entry.half,
        })
    }
}

/// Every built-in model as baked at build time, by name.
pub fn baked() -> impl Iterator<Item = (&'static str, Baked)> {
    VOX_BAKED
        .iter()
        .filter_map(|(name, bytes)| Baked::decode(bytes).ok().map(|b| (*name, b)))
}

/// The size in voxels of every built-in model, without a renderer: for code
/// that lays things out (and its tests).
pub fn sizes() -> HashMap<&'static str, UVec3> {
    VOX_SIZES
        .iter()
        .map(|(name, size)| (*name, UVec3::from_array(*size)))
        .collect()
}

pub struct VoxPlugin;

impl Plugin for VoxPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(PreStartup, load);
    }
}

fn load(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    // Absent in the tests' bare app, where nothing is drawn.
    images: Option<ResMut<Assets<Image>>>,
) {
    let mut models = HashMap::new();
    let mut quads = 0;
    for (name, baked) in baked() {
        let parts =
            |faces: &[Face], size: [u32; 3]| geometry_of(faces, size, &baked.palette, &baked.glow);
        let full = parts(&baked.full, baked.size);
        let mid = parts(&baked.mid, baked.mid_size());
        let half = parts(&baked.half, baked.far_size());
        quads += baked.full.len();
        let triangles = full.triangles() as u32;
        models.insert(
            name,
            Entry {
                size: UVec3::from_array(baked.size),
                mesh: meshes.add(full.mesh()),
                triangles,
                full,
                mid,
                half,
            },
        );
    }
    info!("voxel models: {} with {quads} quads", models.len());
    // Black where nothing glows, white where it does (see `Geometry::mesh`).
    let lights = images.map(|mut images| {
        images.add(Image::new(
            bevy::render::render_resource::Extent3d {
                width: 2,
                height: 1,
                depth_or_array_layers: 1,
            },
            bevy::render::render_resource::TextureDimension::D2,
            vec![0, 0, 0, 255, 255, 255, 255, 255],
            bevy::render::render_resource::TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::RENDER_WORLD,
        ))
    });
    let material = materials.add(StandardMaterial {
        base_color: Color::WHITE,
        perceptual_roughness: 1.0,
        reflectance: 0.05,
        emissive: LinearRgba::BLACK,
        emissive_texture: lights,
        ..default()
    });
    commands.insert_resource(NightGlow(material.clone()));
    commands.insert_resource(VoxLibrary { models, material });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(size: UVec3) -> VoxModel {
        let mut model = VoxModel::empty(size);
        for x in 0..size.x {
            for y in 0..size.y {
                for z in 0..size.z {
                    model.set(x, y, z, 1);
                }
            }
        }
        model
    }

    #[test]
    fn a_solid_block_is_five_quads() {
        // Four sides and the top; the underside stands on the ground.
        let quads = solid(UVec3::new(8, 5, 3)).quads();
        assert_eq!(quads.len(), 5);
        assert!(!quads.iter().any(|q| q.normal() == [0.0, -1.0, 0.0]));
        assert!(quads.iter().all(|q| q.shade == [0; 4]));
    }

    #[test]
    fn faces_point_outwards() {
        // Each triangle's winding agrees with its quad's normal.
        let model = solid(UVec3::new(2, 3, 4));
        let mesh = model.mesh();
        let positions = mesh
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .unwrap()
            .as_float3()
            .unwrap()
            .to_vec();
        let normals = mesh
            .attribute(Mesh::ATTRIBUTE_NORMAL)
            .unwrap()
            .as_float3()
            .unwrap()
            .to_vec();
        let Some(Indices::U32(indices)) = mesh.indices() else {
            panic!("no indices")
        };
        for tri in indices.chunks_exact(3) {
            let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| Vec3::from(positions[i as usize]));
            let facing = (b - a).cross(c - a).normalize();
            assert!(facing.dot(Vec3::from(normals[tri[0] as usize])) > 0.99);
        }
    }

    #[test]
    fn two_colours_do_not_merge_and_a_step_casts_shade() {
        let mut model = solid(UVec3::new(4, 1, 1));
        model.set(3, 0, 0, 2);
        let tops: Vec<_> = model
            .quads()
            .into_iter()
            .filter(|q| q.normal() == [0.0, 1.0, 0.0])
            .collect();
        assert_eq!(tops.len(), 2);

        let mut step = VoxModel::empty(UVec3::new(3, 2, 3));
        for x in 0..3 {
            for z in 0..3 {
                step.set(x, 0, z, 1);
            }
        }
        step.set(1, 1, 1, 1);
        let floor: Vec<_> = step
            .quads()
            .into_iter()
            .filter(|q| q.normal() == [0.0, 1.0, 0.0] && q.plane == 1)
            .collect();
        assert!(floor.iter().any(|q| q.shade.iter().any(|s| *s > 0)));
    }

    #[test]
    fn the_built_in_models_are_baked_and_stand_the_right_way_up() {
        let sizes = sizes();
        assert!(sizes.len() >= 30, "{}", sizes.len());
        // A lamp post is tall, not long.
        let lamp = sizes["lamp"];
        assert!(lamp.y > lamp.x * 3 && lamp.y > lamp.z * 3, "{lamp:?}");
        for (name, baked) in baked() {
            assert!(!baked.full.is_empty(), "{name}");
            assert!(!baked.half.is_empty(), "{name}");
            assert_eq!(UVec3::from_array(baked.size), sizes[name], "{name}");
        }
    }

    #[test]
    fn the_front_of_a_car_faces_minus_z() {
        // Headlights (which glow) are at the front, the low-z half.
        let (_, car) = baked().find(|(name, _)| *name == "car_small_red").unwrap();
        let half = car.size[2] as f32 / 2.0;
        let lights: Vec<_> = car
            .full
            .iter()
            .filter(|f| car.glow[f.colour as usize])
            .collect();
        assert!(!lights.is_empty());
        assert!(lights.iter().all(|f| f.corners()[0][2] < half));
    }

    #[test]
    fn greedy_meshing_keeps_buildings_within_budget() {
        let mut seen = 0;
        for (name, baked) in baked().filter(|(name, _)| {
            name.starts_with("home_") || name.starts_with("shop_") || name.starts_with("villa_")
        }) {
            let quads = baked.full.len();
            assert!(quads < 6000, "{name}: {quads} quads");
            assert!(
                baked.half.len() * 2 < quads,
                "{name}: halved {} of {quads}",
                baked.half.len()
            );
            seen += 1;
        }
        assert!(seen >= 13);
    }

    #[test]
    fn merged_geometry_keeps_every_triangle_where_it_was_put() {
        let model = solid(UVec3::new(2, 2, 2));
        let one = model.geometry();
        let mut merged = Geometry::default();
        merged.append(&one, &Transform::from_xyz(10.0, 0.0, 0.0));
        merged.append(
            &one,
            &Transform::from_xyz(-10.0, 0.0, 0.0).with_scale(Vec3::splat(0.5)),
        );
        assert_eq!(merged.triangles(), one.triangles() * 2);
        assert!(merged.positions[..one.positions.len()]
            .iter()
            .all(|p| p[0] >= 9.0));
        assert!(merged.positions[one.positions.len()..]
            .iter()
            .all(|p| p[0] <= -9.5));
        let mut ground = Geometry::default();
        ground.block(Vec3::ZERO, Vec3::ONE, [1.0; 4]);
        assert_eq!(ground.triangles(), 10);
    }

    #[test]
    fn rubbish_is_refused() {
        assert!(VoxModel::parse(b"nope").is_err());
        assert!(VoxModel::parse(b"VOX \x96\0\0\0").is_err());
    }
}
