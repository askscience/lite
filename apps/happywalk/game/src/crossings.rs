//! Zebra crossings, traffic lights and bike lanes: where they are is a
//! function of the seed, like the rest of the city.
//!
//! A **crossing** is halfway along a block, level with the middle of the
//! lots either side; one street block in three has one. In the centre
//! (and in one block in two elsewhere) it has **traffic lights**: a post
//! on each kerb, before the crossing for the traffic on that side, with
//! a light for the cars and one for the people. All lights keep the same
//! cycle (green, yellow, red), each crossing at its own moment. Cars stop
//! at red and yellow, and for anyone on a crossing; passers-by cross at
//! green, or when no car is near (`npc.rs`).
//!
//! A **bike lane** runs along both edges of one street in four: painted,
//! with the cyclists riding in it and the cars a little nearer the middle
//! (`traffic.rs`).
//!
//! `CrossingsPlugin` lights the posts near the character: a lit box over
//! the lamp that is on.

use bevy::light::NotShadowCaster;
use bevy::prelude::*;

use crate::gen::{self, District, PAVED, PAVEMENT, PITCH};
use crate::player::Player;
use crate::traffic::Axis;

/// Half a street's width.
pub const STREET_HALF: f32 = (PITCH - PAVED) / 2.0;
/// Half a crossing's width along its street.
pub const CROSSING_HALF: f32 = 1.5;
/// How far before the crossing the light post stands, along the street,
/// and how far in from the kerb.
pub const POST_BEFORE: f32 = 2.4;
pub const POST_IN: f32 = 0.75;
/// The lights' cycle in seconds, and when in it the cars' light turns
/// yellow and red.
pub const CYCLE: f32 = 16.0;
const YELLOW_AT: f32 = 8.0;
const RED_AT: f32 = 10.0;
/// While the cars have red, people may start across between these times
/// (after the cars have stopped, with time to reach the other side).
const WALK_FROM: f32 = 10.6;
const WALK_UNTIL: f32 = 13.8;

/// Where the bike lane is, from the middle of its street: its inner edge,
/// and the cyclists' line. The cars on such a street keep `CAR_LANE`
/// from the middle instead of the usual 1.5 m.
pub const BIKE_LANE_INNER: f32 = 1.95;
pub const BIKE_LINE: f32 = 2.25;
pub const CAR_LANE_BESIDE_BIKES: f32 = 1.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crossing {
    /// Its middle, on the street's middle line.
    pub at: Vec2,
    /// Which way the street runs.
    pub axis: Axis,
    pub lit: bool,
    /// Where in the cycle it was at time 0.
    pub offset: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Light {
    Green,
    Yellow,
    Red,
}

impl Crossing {
    /// The cars' light at `time` seconds (green for good with no lights).
    pub fn light(&self, time: f32) -> Light {
        if !self.lit {
            return Light::Green;
        }
        let t = (time + self.offset).rem_euclid(CYCLE);
        if t < YELLOW_AT {
            Light::Green
        } else if t < RED_AT {
            Light::Yellow
        } else {
            Light::Red
        }
    }

    /// May people start across now (lit crossings only)?
    pub fn walk(&self, time: f32) -> bool {
        let t = (time + self.offset).rem_euclid(CYCLE);
        self.lit && (WALK_FROM..WALK_UNTIL).contains(&t)
    }

    /// Along and across its street, as unit vectors on the ground.
    pub fn directions(&self) -> (Vec2, Vec2) {
        match self.axis {
            Axis::X => (Vec2::X, Vec2::Y),
            Axis::Z => (Vec2::Y, Vec2::X),
        }
    }

    /// Its box on the ground: middle and half size (`x`, `z`).
    pub fn area(&self) -> (Vec2, Vec2) {
        let half = match self.axis {
            Axis::X => Vec2::new(CROSSING_HALF, STREET_HALF),
            Axis::Z => Vec2::new(STREET_HALF, CROSSING_HALF),
        };
        (self.at, half)
    }

    /// The two ends where people wait, on the passers-by's line round each
    /// lot (`track_in` metres in from the kerb).
    pub fn ends(&self, track_in: f32) -> [Vec2; 2] {
        let (_, across) = self.directions();
        let reach = STREET_HALF + track_in;
        [self.at - across * reach, self.at + across * reach]
    }

    /// Where its two light posts stand (none without lights), and which
    /// way each looks: before the crossing for the traffic on its side,
    /// facing that traffic.
    pub fn posts(&self) -> Vec<(Vec2, f32)> {
        if !self.lit {
            return Vec::new();
        }
        let (_, across) = self.directions();
        [-1.0f32, 1.0]
            .iter()
            .map(|side| {
                // The kerb on this side, seen from the middle.
                let kerb = across * *side;
                // Keeping right, the traffic by this kerb goes this way.
                let way = Vec2::new(kerb.y, -kerb.x);
                let at = self.at + kerb * (STREET_HALF + POST_IN) - way * POST_BEFORE;
                let look = -way;
                (at, (-look.x).atan2(-look.y))
            })
            .collect()
    }
}

/// The crossing of a block of street, if it has one. A block is named by
/// the lot on its `-x` (for a street along `z`) or `-z` (along `x`) side.
pub fn crossing_of(seed: u64, lot: IVec2, axis: Axis) -> Option<Crossing> {
    let salt = match axis {
        Axis::Z => 610,
        Axis::X => 620,
    };
    if !gen::chance(seed, lot, salt).is_multiple_of(3) {
        return None;
    }
    let centre = gen::centre(lot);
    let at = match axis {
        // The street on the lot's `+x` side, level with its middle.
        Axis::Z => Vec2::new(centre.x + PITCH / 2.0, centre.y),
        Axis::X => Vec2::new(centre.x, centre.y + PITCH / 2.0),
    };
    // No posts on the front of a square or a park: that pavement is kept
    // for stages and stalls (`gen::EVENT_GROUND`).
    let event_front = axis == Axis::X
        && matches!(
            gen::lot_kind(seed, lot + IVec2::Y),
            gen::LotKind::Square | gen::LotKind::Park
        );
    let lit = !event_front
        && (gen::district(seed, lot) == District::Centre
            || gen::chance(seed, lot, salt + 1).is_multiple_of(2));
    Some(Crossing {
        at,
        axis,
        lit,
        offset: (gen::chance(seed, lot, salt + 2) % 1000) as f32 / 1000.0 * CYCLE,
    })
}

/// The crossings on the four sides of a lot.
pub fn around(seed: u64, lot: IVec2) -> Vec<Crossing> {
    [
        crossing_of(seed, lot, Axis::Z),
        crossing_of(seed, lot - IVec2::X, Axis::Z),
        crossing_of(seed, lot, Axis::X),
        crossing_of(seed, lot - IVec2::Y, Axis::X),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Every crossing within `reach` lots of a point.
pub fn near(seed: u64, at: Vec2, reach: i32) -> Vec<Crossing> {
    let home = gen::chunk_of(at);
    let mut out = Vec::new();
    for dx in -reach..=reach {
        for dz in -reach..=reach {
            let lot = home + IVec2::new(dx, dz);
            out.extend(crossing_of(seed, lot, Axis::Z));
            out.extend(crossing_of(seed, lot, Axis::X));
        }
    }
    out
}

/// Does the street along `axis` through `line` (its `z` for a street along
/// `x`, its `x` for one along `z`) have bike lanes?
pub fn bike_lane(seed: u64, axis: Axis, line: f32) -> bool {
    let index = (line / PITCH - 0.5).round() as i32;
    let (key, salt) = match axis {
        Axis::X => (IVec2::new(0, index), 630),
        Axis::Z => (IVec2::new(index, 0), 640),
    };
    gen::chance(seed, key, salt).is_multiple_of(4)
}

/// The light posts' lamps, lit over the post near the character.
#[derive(Component)]
struct Lamp {
    crossing: Crossing,
    /// For the cars (red, yellow, green as the light is), or for people
    /// (red, or green while they may walk).
    cars: bool,
}

#[derive(Resource)]
struct LampLook {
    red: Handle<StandardMaterial>,
    yellow: Handle<StandardMaterial>,
    green: Handle<StandardMaterial>,
    /// One mesh for every lamp of a kind (for the cars, for people), so
    /// they are drawn together.
    cars_box: Handle<Mesh>,
    people_box: Handle<Mesh>,
}

/// Posts are lit within this distance of the character.
const LIT_WITHIN: f32 = 34.0;

pub struct CrossingsPlugin;

impl Plugin for CrossingsPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, looks)
            .add_systems(Update, (light_up, change).chain());
    }
}

fn looks(
    mut commands: Commands,
    materials: Option<ResMut<Assets<StandardMaterial>>>,
    meshes: Option<ResMut<Assets<Mesh>>>,
) {
    let (Some(mut materials), Some(mut meshes)) = (materials, meshes) else {
        return;
    };
    let lamps = crate::beacons::traffic_light_lamps();
    let [x, y, z] = lamps[0].2;
    let cars_box = meshes.add(Cuboid::new(x, y, z));
    let [x, y, z] = lamps[1].2;
    let people_box = meshes.add(Cuboid::new(x, y, z));
    let lit = |c: Color| StandardMaterial {
        base_color: c,
        unlit: true,
        ..default()
    };
    commands.insert_resource(LampLook {
        red: materials.add(lit(Color::srgb(1.0, 0.2, 0.2))),
        yellow: materials.add(lit(Color::srgb(1.0, 0.78, 0.2))),
        green: materials.add(lit(Color::srgb(0.25, 1.0, 0.45))),
        cars_box,
        people_box,
    });
}

/// The lamps of the posts near the character, made and taken away as it
/// goes.
fn light_up(
    mut commands: Commands,
    seed: Res<crate::city::CitySeed>,
    look: Option<Res<LampLook>>,
    inside: Res<crate::rooms::Inside>,
    players: Query<&Transform, With<Player>>,
    lamps: Query<(Entity, &Lamp)>,
    mut last: Local<Option<(IVec2, u64, bool)>>,
) {
    let Some(look) = look else { return };
    let Ok(player) = players.single() else { return };
    let at = Vec2::new(player.translation.x, player.translation.z);
    let cell = (at / 8.0).floor().as_ivec2();
    let indoors = inside.0.is_some();
    if *last == Some((cell, seed.0, indoors)) {
        return;
    }
    *last = Some((cell, seed.0, indoors));
    let wanted: Vec<Crossing> = if indoors {
        Vec::new()
    } else {
        near(seed.0, at, 2)
            .into_iter()
            .filter(|c| c.lit && c.at.distance(at) < LIT_WITHIN)
            .collect()
    };
    let mut have: Vec<Crossing> = Vec::new();
    for (entity, lamp) in &lamps {
        if wanted.contains(&lamp.crossing) {
            have.push(lamp.crossing);
        } else {
            commands.entity(entity).despawn();
        }
    }
    for crossing in wanted {
        if have.contains(&crossing) {
            continue;
        }
        for (post, facing) in crossing.posts() {
            let turn = Quat::from_rotation_y(facing);
            let base = Vec3::new(post.x, PAVEMENT, post.y);
            for (cars, local, _) in crate::beacons::traffic_light_lamps() {
                let mesh = if cars {
                    &look.cars_box
                } else {
                    &look.people_box
                };
                commands.spawn((
                    Lamp { crossing, cars },
                    Mesh3d(mesh.clone()),
                    MeshMaterial3d(look.red.clone()),
                    Transform::from_translation(base + turn * Vec3::from(local))
                        .with_rotation(turn),
                    NotShadowCaster,
                ));
            }
        }
    }
}

/// Each lit lamp shows the light as it is now: placed over the lamp that is
/// on, in its colour.
fn change(
    time: Res<Time>,
    look: Option<Res<LampLook>>,
    mut lamps: Query<(&Lamp, &mut MeshMaterial3d<StandardMaterial>, &mut Transform)>,
    mut was: Local<Vec<(Light, bool)>>,
) {
    let Some(look) = look else { return };
    let t = time.elapsed_secs();
    was.clear();
    for (lamp, mut material, mut transform) in &mut lamps {
        let (handle, lift) = if lamp.cars {
            match lamp.crossing.light(t) {
                Light::Red => (&look.red, crate::beacons::TL_RED_LIFT),
                Light::Yellow => (&look.yellow, crate::beacons::TL_YELLOW_LIFT),
                Light::Green => (&look.green, crate::beacons::TL_GREEN_LIFT),
            }
        } else if lamp.crossing.walk(t) {
            (&look.green, crate::beacons::TL_WALK_LIFT)
        } else {
            (&look.red, crate::beacons::TL_STOP_LIFT)
        };
        if material.0 != *handle {
            material.0 = handle.clone();
        }
        let y = PAVEMENT + lift;
        if (transform.translation.y - y).abs() > 1e-4 {
            transform.translation.y = y;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::city::seed_for;

    #[test]
    fn crossings_are_halfway_along_blocks_on_both_sides() {
        let seed = seed_for("Pastel Town");
        let all = near(seed, Vec2::ZERO, 6);
        assert!(all.len() > 30, "{}", all.len());
        let lit = all.iter().filter(|c| c.lit).count();
        assert!(lit > 5 && lit < all.len(), "{lit} lit of {}", all.len());
        for c in &all {
            // On a street's middle line, level with the lots' middles.
            let (along, across) = c.directions();
            let on_line = (c.at.dot(across) / PITCH - 0.5).round() + 0.5;
            assert!((c.at.dot(across) / PITCH - on_line).abs() < 1e-4, "{c:?}");
            assert!((c.at.dot(along) / PITCH).fract().abs() < 1e-4, "{c:?}");
            // Its ends are on the pavement of the lots either side.
            for end in c.ends(0.28) {
                let off = (end - gen::centre(gen::chunk_of(end))).abs();
                assert!(off.max_element() < PAVED / 2.0, "{c:?}: {end:?}");
            }
        }
        // Both lots see the same crossing.
        for c in &all {
            for end in c.ends(0.28) {
                assert!(around(seed, gen::chunk_of(end)).contains(c), "{c:?}");
            }
        }
    }

    #[test]
    fn the_lights_go_green_yellow_red_and_people_walk_on_red() {
        let c = Crossing {
            at: Vec2::new(11.0, 0.0),
            axis: Axis::Z,
            lit: true,
            offset: 0.0,
        };
        assert_eq!(c.light(1.0), Light::Green);
        assert_eq!(c.light(9.0), Light::Yellow);
        assert_eq!(c.light(12.0), Light::Red);
        assert_eq!(c.light(CYCLE + 1.0), Light::Green);
        let mut t = 0.0;
        while t < CYCLE * 2.0 {
            if c.walk(t) {
                // Only on red, and the red lasts until they are across
                // (5.8 m at the slowest walk, about 1.1 m/s).
                assert_eq!(c.light(t), Light::Red, "{t}");
                assert_eq!(
                    c.light(t + 5.8 / 1.1 - (WALK_UNTIL - WALK_FROM)),
                    Light::Red
                );
            }
            t += 0.1;
        }
        let plain = Crossing { lit: false, ..c };
        assert_eq!(plain.light(12.0), Light::Green);
        assert!(!plain.walk(12.0));
    }

    #[test]
    fn light_posts_stand_on_the_pavement_before_the_crossing() {
        let seed = seed_for("Pastel Town");
        let sizes = crate::vox::sizes();
        for c in near(seed, Vec2::ZERO, 6).into_iter().filter(|c| c.lit) {
            let posts = c.posts();
            assert_eq!(posts.len(), 2);
            for (post, facing) in posts {
                let off = (post - gen::centre(gen::chunk_of(post))).abs();
                assert!(off.max_element() < PAVED / 2.0 - 0.5, "{post:?}");
                // Facing the traffic that comes to it: that traffic is in
                // the lane on the post's side.
                let look = Vec2::new(-facing.sin(), -facing.cos());
                let (along, _) = c.directions();
                assert!(look.dot(along).abs() > 0.99);
                // Nothing the city put there is in the way.
                let chunk = gen::chunk(seed, gen::chunk_of(post));
                for solid in gen::chunk_solids(&chunk, &sizes) {
                    if solid.model == "traffic_light" {
                        continue;
                    }
                    assert!(!solid.touches(post, 0.15), "{post:?} in {solid:?}");
                }
            }
        }
    }

    #[test]
    fn some_streets_have_bike_lanes() {
        let seed = seed_for("Pastel Town");
        let lanes = (-20..20)
            .filter(|i| bike_lane(seed, Axis::Z, (*i as f32 + 0.5) * PITCH))
            .count();
        assert!((4..=20).contains(&lanes), "{lanes}");
        // A car beside a cyclist in the bike lane, and two cars passing,
        // keep clear of each other.
        const {
            assert!(BIKE_LINE - 0.3 >= CAR_LANE_BESIDE_BIKES + 0.9 - 1e-4);
            assert!(CAR_LANE_BESIDE_BIKES * 2.0 >= 1.8);
            assert!(BIKE_LINE + 0.3 <= STREET_HALF);
        }
    }
}
