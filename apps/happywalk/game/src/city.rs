//! `CityPlugin`: the city around the player.
//!
//! The city itself is written by the generator (`gen.rs`) from a seed, one
//! chunk at a time, and has no edge. This plugin keeps the chunks near the
//! player on screen: it spawns the ones that come within reach, a few per
//! frame, and drops the ones left behind. Fog (`sky.rs`) hides the border.
//!
//! [`Solids`] answers "is there something here?" for any place in the city,
//! loaded or not: the chunks on screen are remembered, any other is worked
//! out from the seed on the spot.

use std::collections::HashMap;

use bevy::prelude::*;

use crate::crossings;
use crate::gen::{self, LotKind};
pub use crate::gen::{Solid, SolidKind, PAVED, PAVEMENT, PITCH};
use crate::player::Player;
use crate::traffic::Axis;
use crate::vox::{Detail, Geometry, VoxLibrary, VOXEL};
use bevy::camera::visibility::VisibilityRange;
use bevy::light::NotShadowCaster;

/// What the player called their city.
#[derive(Resource, Clone, Debug, Default)]
pub struct CityName(pub String);

/// The player named their city (or renamed it).
#[derive(Message, Clone, Debug)]
pub struct CityNamed(pub String);

/// The seed of the city a name stands for: the same name, the same city,
/// whatever the case or the spaces around it.
pub fn seed_for(name: &str) -> u64 {
    let name = name.trim().to_lowercase();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in name.bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    // Never 0: the generator's dice want a nonzero start.
    hash | 1
}

/// The seed the city grows from.
#[derive(Resource, Clone, Copy, Debug)]
pub struct CitySeed(pub u64);

/// Where the walk starts: the middle of a crossing, looking up a street.
pub const START: Vec3 = Vec3::new(PITCH / 2.0, 0.0, PITCH / 2.0);

/// Chunks this many steps from the player's are on screen...
const NEAR: i32 = 2;
/// ...and are dropped once they are this far.
const FAR: i32 = 3;
/// A lot whose nearest edge is within this many metres of the character is
/// drawn at full detail (4 cm voxels)...
const FULL_WITHIN: f32 = 7.0;
/// ...within this many at half (8 cm), farther at a quarter (16 cm) and
/// only what shows from a distance (buildings, trees, lamp posts).
const MID_WITHIN: f32 = 26.0;
/// A lot changes detail only this far past the line, so walking along it
/// does not rebuild it back and forth.
const DETAIL_MARGIN: f32 = 2.0;
/// The details are looked at again when the character has come this far.
const RECHECK_AFTER: f32 = 1.5;
/// Chunks built in one frame, so walking never stutters (merging a
/// chunk's geometry takes a moment).
const PER_FRAME: usize = 1;

/// Everything that stops the character, anywhere in the city.
#[derive(Resource)]
pub struct Solids {
    seed: u64,
    sizes: HashMap<&'static str, UVec3>,
    loaded: HashMap<IVec2, Vec<Solid>>,
    /// The walls and furniture of the room the character is in: while there
    /// are any, they are all there is.
    room: Vec<Solid>,
}

impl Solids {
    pub fn new(seed: u64) -> Self {
        Self {
            seed,
            sizes: crate::vox::sizes(),
            loaded: HashMap::new(),
            room: Vec::new(),
        }
    }

    /// The solids of the room the character is in (none: back in the city).
    pub fn set_room(&mut self, room: Vec<Solid>) {
        self.room = room;
    }

    fn of(&self, chunk: &gen::Chunk) -> Vec<Solid> {
        gen::chunk_solids(chunk, &self.sizes)
    }

    /// Remember a chunk's solids while it is on screen.
    pub fn load(&mut self, chunk: &gen::Chunk) {
        let solids = self.of(chunk);
        self.loaded.insert(chunk.coord, solids);
    }

    pub fn unload(&mut self, coord: IVec2) {
        self.loaded.remove(&coord);
    }

    /// The first solid a square at `at` would touch.
    pub fn hit(&self, at: Vec2, radius: f32) -> Option<SolidKind> {
        self.what(at, radius).map(|solid| solid.kind)
    }

    /// The first solid a square at `at` would touch, whole.
    pub fn what(&self, at: Vec2, radius: f32) -> Option<Solid> {
        self.find(at, radius, |_| true)
    }

    /// Is there a solid of this kind within the square?
    pub fn any(&self, at: Vec2, radius: f32, kind: SolidKind) -> bool {
        self.find(at, radius, |s| s.kind == kind).is_some()
    }

    /// Every solid of the chunks between two corners, or of the room.
    pub fn within(&self, low: Vec2, high: Vec2) -> Vec<Solid> {
        if !self.room.is_empty() {
            return self.room.clone();
        }
        let (from, to) = (gen::chunk_of(low), gen::chunk_of(high));
        let mut out = Vec::new();
        for x in from.x..=to.x {
            for z in from.y..=to.y {
                let coord = IVec2::new(x, z);
                match self.loaded.get(&coord) {
                    Some(solids) => out.extend(solids),
                    None => out.extend(self.of(&gen::chunk(self.seed, coord))),
                }
            }
        }
        out
    }

    fn find(&self, at: Vec2, radius: f32, wanted: impl Fn(&Solid) -> bool) -> Option<Solid> {
        // A lot's solids stay on its pavement, so only the chunks the square
        // itself lies in can matter.
        let low = gen::chunk_of(at - Vec2::splat(radius));
        let high = gen::chunk_of(at + Vec2::splat(radius));
        let fits = |s: &Solid| s.touches(at, radius) && wanted(s);
        if !self.room.is_empty() {
            return self.room.iter().find(|s| fits(s)).copied();
        }
        for x in low.x..=high.x {
            for z in low.y..=high.y {
                let coord = IVec2::new(x, z);
                let found = match self.loaded.get(&coord) {
                    Some(solids) => solids.iter().find(|s| fits(s)).copied(),
                    None => self
                        .of(&gen::chunk(self.seed, coord))
                        .into_iter()
                        .find(|s| fits(s)),
                };
                if found.is_some() {
                    return found;
                }
            }
        }
        None
    }
}

/// A name from the player: the city it stands for replaces this one.
fn rename(
    mut named: MessageReader<CityNamed>,
    mut name: ResMut<CityName>,
    mut seed: ResMut<CitySeed>,
) {
    for new in named.read() {
        let clean = new.0.trim();
        if clean.is_empty() || clean == name.0 {
            continue;
        }
        name.0 = clean.to_string();
        let next = seed_for(clean);
        if seed.0 != next {
            seed.0 = next;
        }
    }
}

/// The chunks on screen, and what was spawned for each.
#[derive(Resource, Default)]
struct Loaded(HashMap<IVec2, (Detail, Vec<Entity>)>);

/// How far the nearest edge of a chunk's lot is from `at`.
pub fn lot_distance(coord: IVec2, at: Vec2) -> f32 {
    let off = (at - gen::centre(coord)).abs() - Vec2::splat(PAVED / 2.0);
    off.max(Vec2::ZERO).length()
}

/// The detail a lot `distance` metres away is drawn at, given the one it has
/// (if any): it keeps it until well past the line.
pub fn detail_for(distance: f32, now: Option<Detail>) -> Detail {
    let pick = |full: f32, mid: f32| {
        if distance < full {
            Detail::Full
        } else if distance < mid {
            Detail::Mid
        } else {
            Detail::Far
        }
    };
    let wanted = pick(FULL_WITHIN, MID_WITHIN);
    match now {
        Some(now) if now != wanted => {
            // Only past the line by the margin, in the direction of travel.
            let finer = (now as u8) > (wanted as u8);
            let margin = if finer { -DETAIL_MARGIN } else { DETAIL_MARGIN };
            let past = pick(FULL_WITHIN + margin, MID_WITHIN + margin);
            if past == wanted {
                wanted
            } else {
                now
            }
        }
        _ => wanted,
    }
}

/// The dashes down the middle of the two streets a chunk owns (the one along
/// its `+x` side and the one along its `+z` side): centre and half size,
/// around the middle of the lot; none over a zebra crossing on either
/// street (`zebra`: on the `+x` street, on the `+z` one).
fn dashes(zebra: [bool; 2]) -> Vec<(Vec2, Vec2)> {
    let mut out = Vec::new();
    let street = PITCH / 2.0;
    let mut along = -PITCH / 2.0 + 1.1;
    let clear = crossings::CROSSING_HALF + 0.9;
    while along < PITCH / 2.0 {
        // Not across the street corner.
        if along < PAVED / 2.0 {
            let on_zebra = along.abs() < clear;
            if !(zebra[0] && on_zebra) {
                out.push((Vec2::new(street, along), Vec2::new(0.08, 0.7)));
            }
            if !(zebra[1] && on_zebra) {
                out.push((Vec2::new(along, street), Vec2::new(0.7, 0.08)));
            }
        }
        along += 3.3;
    }
    out
}

/// The paint of the chunk's two streets other than the dashes: zebra
/// crossings with their stop lines, and bike lanes. Boxes on the ground
/// around the middle of the lot (middle, half size) and their colour.
fn street_paint(chunk: &gen::Chunk) -> Vec<(Vec2, Vec2, f32, [f32; 4])> {
    let lot = gen::centre(chunk.coord);
    let white = rgb(247, 245, 230);
    let terracotta = rgb(196, 112, 96);
    let mut out = Vec::new();
    for crossing in &chunk.crossings {
        let (along, across) = crossing.directions();
        let at = crossing.at - lot;
        // Bars along the street, side by side across it.
        for k in -3..3 {
            let off = (k as f32 + 0.5) * 0.9;
            let half = along * crossings::CROSSING_HALF + across * 0.25;
            out.push((at + across * off, half.abs(), 0.014, white));
        }
        if crossing.lit {
            // A stop line before the crossing in each lane.
            for side in [-1.0f32, 1.0] {
                let kerb = across * side;
                let way = Vec2::new(kerb.y, -kerb.x);
                let middle = at + kerb * (crossings::STREET_HALF / 2.0)
                    - way * (crossings::CROSSING_HALF + 0.6);
                let half = along * 0.12 + across * (crossings::STREET_HALF / 2.0 - 0.05);
                out.push((middle, half.abs(), 0.014, white));
            }
        }
    }
    let street = PITCH / 2.0;
    let width = (crossings::STREET_HALF - crossings::BIKE_LANE_INNER) / 2.0;
    let middle = crossings::BIKE_LANE_INNER + width;
    for side in [-1.0f32, 1.0] {
        if chunk.bike_lanes[0] {
            out.push((
                Vec2::new(street + side * middle, 0.0),
                Vec2::new(width, PAVED / 2.0),
                0.010,
                terracotta,
            ));
        }
        if chunk.bike_lanes[1] {
            out.push((
                Vec2::new(0.0, street + side * middle),
                Vec2::new(PAVED / 2.0, width),
                0.010,
                terracotta,
            ));
        }
    }
    out
}

/// How deep a pond's basin goes below the street, and where its water is.
pub const POND_BOTTOM: f32 = -0.35;
pub const POND_WATER: f32 = 0.03;

/// A pond lot's ground: the grass round a hole, a stone rim (open where
/// the footbridge lands), the basin's floor and lily pads on the water.
fn pond_ground(ground: &mut Geometry, grass: [f32; 4], coord: IVec2) {
    let (p, rim) = (gen::POND_HALF, gen::POND_RIM);
    let hole = p + Vec2::splat(rim);
    let edge = PAVED / 2.0;
    let top = PAVEMENT;
    // The grass, in four pieces round the hole.
    for (min, max) in [
        (Vec2::new(-edge, -edge), Vec2::new(edge, -hole.y)),
        (Vec2::new(-edge, hole.y), Vec2::new(edge, edge)),
        (Vec2::new(-edge, -hole.y), Vec2::new(-hole.x, hole.y)),
        (Vec2::new(hole.x, -hole.y), Vec2::new(edge, hole.y)),
    ] {
        ground.block(
            Vec3::new(min.x, 0.0, min.y),
            Vec3::new(max.x, top, max.y),
            grass,
        );
    }
    let stone = rgb(214, 206, 192);
    let rim_top = top + 0.06;
    let [b0, b1] = gen::BRIDGE_X;
    // The long sides, open under the bridge's ends; the short ones whole.
    for z in [-1.0f32, 1.0] {
        let (z0, z1) = if z < 0.0 {
            (-hole.y, -p.y)
        } else {
            (p.y, hole.y)
        };
        for (x0, x1) in [(-hole.x, b0), (b1, hole.x)] {
            ground.block(
                Vec3::new(x0, POND_BOTTOM, z0),
                Vec3::new(x1, rim_top, z1),
                stone,
            );
        }
        ground.block(
            Vec3::new(b0, POND_BOTTOM, z0),
            Vec3::new(b1, top, z1),
            stone,
        );
    }
    for x in [-1.0f32, 1.0] {
        let (x0, x1) = if x < 0.0 {
            (-hole.x, -p.x)
        } else {
            (p.x, hole.x)
        };
        ground.block(
            Vec3::new(x0, POND_BOTTOM, -p.y),
            Vec3::new(x1, rim_top, p.y),
            stone,
        );
    }
    ground.floor(-p, p, POND_BOTTOM, rgb(58, 96, 110));
    // Lily pads, from the lot's own numbers.
    let pad = rgb(92, 170, 96);
    for i in 0..7u32 {
        let roll = |salt: u32| gen::chance(0, coord, 400 + i * 3 + salt) as f32 / u32::MAX as f32;
        let at = Vec2::new(
            -p.x + 0.4 + roll(0) * (p.x * 2.0 - 0.8),
            -p.y + 0.4 + roll(1) * (p.y * 2.0 - 0.8),
        );
        if at.x > b0 - 0.4 && at.x < b1 + 0.4 {
            continue;
        }
        let half = Vec2::splat(0.16 + roll(2) * 0.12);
        ground.floor(at - half, at + half, POND_WATER + 0.008, pad);
    }
}

/// A colour from sRGB bytes, as a vertex colour.
fn rgb(r: u8, g: u8, b: u8) -> [f32; 4] {
    let c = Color::srgb_u8(r, g, b).to_linear();
    [c.red, c.green, c.blue, 1.0]
}

/// Everything of a chunk that stands still, around the middle of its lot:
/// the ground (the street, the pavement of stone, grass or the square's
/// paving, the dashes) and every prop standing on it, its night lights
/// marked in the same mesh. A coarser chunk takes coarser models; a far one takes the halved models and
/// leaves the small things out.
pub struct ChunkGeometry {
    pub ground: Geometry,
    pub things: Geometry,
}

pub fn chunk_geometry(chunk: &gen::Chunk, library: &VoxLibrary, detail: Detail) -> ChunkGeometry {
    let far = detail == Detail::Far;
    let lot = gen::centre(chunk.coord);
    let mut ground = Geometry::default();
    let half = PITCH / 2.0;
    ground.floor(
        Vec2::splat(-half),
        Vec2::splat(half),
        0.0,
        rgb(122, 126, 144),
    );
    let paving = match chunk.kind {
        LotKind::Park | LotKind::Pond => rgb(134, 206, 128),
        LotKind::Square => rgb(240, 218, 180),
        LotKind::Villas => rgb(214, 220, 196),
        LotKind::Parking => rgb(158, 162, 178),
        _ => rgb(222, 214, 200),
    };
    if chunk.kind == LotKind::Pond {
        pond_ground(&mut ground, paving, chunk.coord);
    } else {
        ground.block(
            Vec3::new(-PAVED / 2.0, 0.0, -PAVED / 2.0),
            Vec3::new(PAVED / 2.0, PAVEMENT, PAVED / 2.0),
            paving,
        );
    }
    let line = rgb(247, 245, 230);
    let zebra = [Axis::Z, Axis::X].map(|axis| chunk.crossings.iter().any(|c| c.axis == axis));
    for (centre, size) in dashes(zebra) {
        ground.floor(centre - size, centre + size, 0.012, line);
    }
    for (centre, size, lift, colour) in street_paint(chunk) {
        ground.floor(centre - size, centre + size, lift, colour);
    }
    if chunk.kind == LotKind::Parking {
        // The bays' lines.
        let top = PAVEMENT + 0.012;
        for row in [-1.0f32, 1.0] {
            for i in 0..7 {
                let x = (i as f32 - 3.0) * gen::BAY_WIDTH;
                let z = row * gen::BAY_ROW;
                let half = Vec2::new(0.05, gen::BAY_HALF_LONG);
                let at = Vec2::new(x, z);
                ground.floor(at - half, at + half, top, line);
            }
        }
    }
    let mut things = Geometry::default();
    for prop in chunk
        .props
        .iter()
        .filter(|prop| !far || prop.shows_from_afar())
    {
        let Some(model) = library.geometry(prop.model, detail) else {
            continue;
        };
        let voxel = VOXEL * detail.scale();
        let place = Transform::from_xyz(prop.at.x - lot.x, prop.lift, prop.at.y - lot.y)
            .with_rotation(Quat::from_rotation_y(
                prop.quarter_turns as f32 * std::f32::consts::FRAC_PI_2,
            ))
            .with_scale(Vec3::splat(voxel));
        things.append(model, &place);
    }
    ChunkGeometry { ground, things }
}

/// Chunks whose middle is farther than this from the camera are not drawn:
/// all of them is in the fog by then.
const DRAWN_WITHIN: f32 = 72.0;

pub struct CityPlugin;

impl Plugin for CityPlugin {
    fn build(&self, app: &mut App) {
        let seed = app
            .world()
            .get_resource::<CitySeed>()
            .map(|s| s.0)
            .unwrap_or(1);
        app.insert_resource(CitySeed(seed))
            .insert_resource(Solids::new(seed))
            .init_resource::<Loaded>()
            .init_resource::<CityName>()
            .add_message::<CityNamed>()
            .add_systems(PreUpdate, rename)
            .add_systems(Update, stream);
    }
}

/// Keep the chunks around the player on screen.
fn stream(
    mut commands: Commands,
    seed: Res<CitySeed>,
    library: Res<VoxLibrary>,
    mut meshes: ResMut<Assets<Mesh>>,
    players: Query<&Transform, With<Player>>,
    mut loaded: ResMut<Loaded>,
    mut solids: ResMut<Solids>,
    mut here: Local<Option<(IVec2, Vec2)>>,
    wardrobe: Res<crate::bridge::Wardrobe>,
    inside: Res<crate::rooms::Inside>,
) {
    // A new name is a new city: everything of the old one goes.
    if seed.is_changed() && !seed.is_added() {
        for (_, (_, entities)) in loaded.0.drain() {
            for entity in entities {
                commands.entity(entity).despawn();
            }
        }
        *solids = Solids::new(seed.0);
        *here = None;
    }
    // While the character is being dressed (in the studio) or is in a room,
    // it is far away: the city stays as it is.
    if wardrobe.0 || inside.0.is_some() {
        return;
    }
    let at = players
        .single()
        .map(|t| Vec2::new(t.translation.x, t.translation.z))
        .unwrap_or(Vec2::new(START.x, START.z));
    let home = gen::chunk_of(at);
    let first = loaded.0.is_empty();
    // Nothing to do while the player stays near where everything was last
    // put right.
    if here.is_some_and(|(chunk, seen)| chunk == home && seen.distance(at) < RECHECK_AFTER) {
        return;
    }

    // Drop what is too far.
    let gone: Vec<IVec2> = loaded
        .0
        .keys()
        .filter(|coord| (**coord - home).abs().max_element() > FAR)
        .copied()
        .collect();
    for coord in gone {
        for entity in loaded.0.remove(&coord).map(|(_, e)| e).unwrap_or_default() {
            commands.entity(entity).despawn();
        }
        solids.unload(coord);
    }

    // What is missing, or on screen at the wrong detail: nearest first.
    let mut wanted: Vec<(IVec2, Detail)> = (-NEAR..=NEAR)
        .flat_map(|x| (-NEAR..=NEAR).map(move |z| home + IVec2::new(x, z)))
        .filter_map(|coord| {
            let now = loaded.0.get(&coord).map(|(detail, _)| *detail);
            let detail = detail_for(lot_distance(coord, at), now);
            (now != Some(detail)).then_some((coord, detail))
        })
        .collect();
    wanted.sort_by(|a, b| lot_distance(a.0, at).total_cmp(&lot_distance(b.0, at)));
    // Everything at once the first time (the game is still loading), then a
    // few a frame, nearest first.
    let budget = if first { wanted.len() } else { PER_FRAME };
    if wanted.len() <= budget {
        *here = Some((home, at));
    }
    for (coord, detail) in wanted.into_iter().take(budget) {
        let chunk = gen::chunk(seed.0, coord);
        let lot = gen::centre(coord);
        // The whole chunk in two draws: the ground, which casts no shadow
        // (on itself it would only darken everything), and what stands on
        // it, its night lights included.
        let parts = chunk_geometry(&chunk, &library, detail);
        let mut entities = Vec::with_capacity(2);
        for (geometry, casts) in [(parts.ground, false), (parts.things, true)] {
            if geometry.indices.is_empty() {
                continue;
            }
            let mut entity = commands.spawn((
                Mesh3d(meshes.add(geometry.mesh())),
                MeshMaterial3d(library.material.clone()),
                Transform::from_xyz(lot.x, 0.0, lot.y),
                VisibilityRange::abrupt(0.0, DRAWN_WITHIN),
                crate::vox::Triangles(geometry.triangles() as u32),
            ));
            if !casts {
                entity.insert(NotShadowCaster);
            }
            entities.push(entity.id());
        }
        // The new version replaces the old in the same frame: nothing
        // blinks.
        if let Some((_, old)) = loaded.0.insert(coord, (detail, entities)) {
            for entity in old {
                commands.entity(entity).despawn();
            }
        } else {
            solids.load(&chunk);
        }
    }
}

/// A lot with buildings near the start, for tests: its chunk.
#[cfg(test)]
pub fn a_built_lot(seed: u64) -> IVec2 {
    (0..40)
        .flat_map(|x| (0..40).map(move |z| IVec2::new(x, z)))
        .find(|c| matches!(gen::lot_kind(seed, *c), LotKind::Homes | LotKind::Shops))
        .expect("a city with no buildings")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_always_the_same_city() {
        assert_eq!(seed_for("Borgo Pastello"), seed_for("  borgo pastello "));
        assert_ne!(seed_for("Borgo Pastello"), seed_for("Villa Confetto"));
        assert_ne!(seed_for(""), 0);
        // Every name gives a city the walk can start in.
        for name in [
            "Borgo Pastello",
            "Villa Confetto",
            "Pandolce",
            "Marshmallow Bay",
            "Zzz",
        ] {
            assert_eq!(
                Solids::new(seed_for(name)).hit(Vec2::new(START.x, START.z), 0.4),
                None,
                "{name}"
            );
        }
    }

    #[test]
    fn near_lots_are_fine_and_far_ones_coarse() {
        let at = Vec2::new(PITCH / 2.0, 3.0);
        // On the pavement of its own lot, and across the street.
        assert_eq!(lot_distance(IVec2::ZERO, Vec2::new(2.0, 1.0)), 0.0);
        let across = lot_distance(IVec2::new(1, 0), at);
        assert!((across - (PITCH - PAVED) / 2.0).abs() < 1e-4);
        assert_eq!(detail_for(across, None), Detail::Full);
        assert_eq!(detail_for(15.0, None), Detail::Mid);
        assert_eq!(detail_for(40.0, None), Detail::Far);
        // A lot keeps its detail until well past the line, either way.
        assert_eq!(
            detail_for(FULL_WITHIN + 1.0, Some(Detail::Full)),
            Detail::Full
        );
        assert_eq!(
            detail_for(FULL_WITHIN + 2.5, Some(Detail::Full)),
            Detail::Mid
        );
        assert_eq!(
            detail_for(FULL_WITHIN - 1.0, Some(Detail::Mid)),
            Detail::Mid
        );
        assert_eq!(
            detail_for(FULL_WITHIN - 2.5, Some(Detail::Mid)),
            Detail::Full
        );
        assert_eq!(detail_for(MID_WITHIN + 1.0, Some(Detail::Mid)), Detail::Mid);
        assert_eq!(detail_for(MID_WITHIN - 1.0, Some(Detail::Far)), Detail::Far);
    }

    #[test]
    fn the_walk_starts_in_the_open() {
        for seed in [1, 2, 3] {
            assert_eq!(
                Solids::new(seed).hit(Vec2::new(START.x, START.z), 0.4),
                None
            );
        }
    }

    #[test]
    fn streets_are_clear_and_built_lots_are_not() {
        let seed = 11;
        let city = Solids::new(seed);
        // Down the middle of a street, a long way.
        let mut z = -200.0;
        while z < 200.0 {
            assert_eq!(city.hit(Vec2::new(PITCH / 2.0, z), 0.4), None, "z = {z}");
            assert_eq!(city.hit(Vec2::new(z, -PITCH / 2.0), 0.4), None, "x = {z}");
            z += 0.5;
        }
        let lot = gen::centre(a_built_lot(seed));
        assert_eq!(
            city.hit(lot + Vec2::splat(3.5), 0.4),
            Some(SolidKind::Building)
        );
    }

    #[test]
    fn a_loaded_chunk_answers_like_the_generator() {
        let seed = 5;
        let fresh = Solids::new(seed);
        let mut warm = Solids::new(seed);
        for x in -1..=1 {
            for z in -1..=1 {
                warm.load(&gen::chunk(seed, IVec2::new(x, z)));
            }
        }
        let mut x = -40.0;
        while x < 40.0 {
            let mut z = -40.0;
            while z < 40.0 {
                let at = Vec2::new(x, z);
                assert_eq!(warm.hit(at, 0.38), fresh.hit(at, 0.38), "{at:?}");
                z += 0.9;
            }
            x += 0.9;
        }
        warm.unload(IVec2::ZERO);
        assert_eq!(warm.hit(Vec2::ZERO, 0.38), fresh.hit(Vec2::ZERO, 0.38));
    }

    #[test]
    fn the_dashes_stay_out_of_the_crossing() {
        let dashes = dashes([false, false]);
        assert!(!dashes.is_empty());
        for (centre, half) in dashes {
            let far = centre + half;
            assert!(!(far.x > PAVED / 2.0 && far.y > PAVED / 2.0), "{centre:?}");
        }
        // With zebras on both streets, none is drawn over them.
        for (centre, half) in super::dashes([true, true]) {
            let along = if half.x < half.y { centre.y } else { centre.x };
            assert!(along.abs() - 0.7 > crossings::CROSSING_HALF, "{centre:?}");
        }
    }

    #[test]
    fn zebras_and_bike_lanes_are_painted_on_the_street() {
        let seed = seed_for("Pastel Town");
        let (mut zebras, mut lanes) = (0, 0);
        for x in -6..6 {
            for z in -6..6 {
                let chunk = gen::chunk(seed, IVec2::new(x, z));
                for (centre, half, _, _) in street_paint(&chunk) {
                    // On the street, never on the pavement.
                    let near = centre.abs() - half;
                    assert!(
                        near.max_element() > PAVED / 2.0 - 1e-3,
                        "{centre:?} {half:?}"
                    );
                }
                zebras += chunk.crossings.len();
                lanes += chunk.bike_lanes.iter().filter(|b| **b).count();
            }
        }
        assert!(zebras > 20 && lanes > 4, "{zebras} zebras, {lanes} lanes");
    }
}
