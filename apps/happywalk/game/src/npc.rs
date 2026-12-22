//! `NpcPlugin`: passers-by. Each walks round the pavement of its lot at its
//! own pace, waits when the character is in the way, and stops with a hop
//! when walked into or greeted. They are the same figure as the
//! character in other clothes, drawn in three pieces each.
//!
//! Two coming towards each other make room: one steps in towards the
//! buildings (or waits, if something stands there), the other towards the
//! kerb; one catching up with a slower one keeps behind. Now and then one
//! stops to look in a shop window, or goes across the street at a zebra
//! crossing (`crossings.rs`): at the green man where there are lights,
//! else when no car is near, and walks on round the lot on the other side.
//!
//! Who lives where comes from the city's seed, so a lot has the same people
//! every time; they exist only in the chunks next to the player.

use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_2, PI};

use bevy::camera::visibility::VisibilityRange;
use bevy::prelude::*;

use crate::city::{CitySeed, PAVED};
use crate::crossings::Crossing;
use crate::figure::Look;
use crate::gen::{self, SolidKind};
use crate::movers::{Dice, Mover, Movers};
use crate::player::{Bumped, Player, PlayerSet, Waved};
use crate::vox::VoxLibrary;

/// Passers-by live in chunks this near the player.
const NEAR: i32 = 1;
/// How far from the middle of a lot its people walk: along the kerb.
const TRACK: f32 = PAVED / 2.0 - 0.28;

/// How far in from its line a passer-by steps to let someone by, and how
/// far out the other one does (further when the first could not step in).
const STEP_IN: f32 = 0.6;
const STEP_OUT: f32 = 0.25;
const STEP_OUT_FAR: f32 = 0.55;
/// How fast it steps aside, in metres a second.
const SIDESTEP_SPEED: f32 = 1.2;
/// Who is near enough ahead to make room for or keep behind.
const LOOK_AHEAD: f32 = 1.8;
const KEEP_BEHIND: f32 = 0.9;
/// One in this many walkers goes across at a crossing it comes to; one in
/// this many stops at a shop window.
const CROSS_ONE_IN: u32 = 3;
const WINDOW_ONE_IN: u32 = 3;
/// At a crossing without lights it goes when no car is this near, and
/// gives up after waiting this long.
const CAR_CLEAR: f32 = 16.0;
const GIVE_UP: f32 = 30.0;
/// The slowest it walks across a street.
const CROSS_SPEED: f32 = 1.2;
/// Half a passer-by's size, for whoever must avoid it.
const HALF: f32 = 0.28;

/// Somewhere on a lot's kerb a walker may stop: a crossing to go over,
/// a shop window to look in.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Stop {
    Crossing(Crossing),
    Window,
}

/// Going over a street at a crossing.
#[derive(Clone, Copy, Debug)]
struct Across {
    crossing: Crossing,
    from: Vec2,
    to: Vec2,
    walked: f32,
    waited: f32,
    going: bool,
}

#[derive(Component, Clone, Debug)]
pub struct Npc {
    lot: Vec2,
    /// Metres along the lot's kerb, from its `-x -z` corner, clockwise.
    along: f32,
    /// +1 or -1: which way round.
    way: f32,
    speed: f32,
    /// Seconds it stands still for (someone in the way, or just spoken to).
    pause: f32,
    stride: f32,
    hop: f32,
    /// How far it has stepped in from its line (out, below zero) to let
    /// someone by, and how far it means to.
    side: f32,
    /// Where it looks while it stands at a window (else at the character).
    gaze: Option<f32>,
    /// Its places to stop on this lot's kerb, `along` it.
    stops: Vec<(f32, Stop)>,
    /// Metres walked since it last stopped somewhere.
    since: f32,
    across: Option<Across>,
    dice: Dice,
    /// It stood still this step (for those behind it).
    still: bool,
}

impl Npc {
    fn new(seed: u64, coord: IVec2, resident: &Resident, salt: u64) -> Self {
        Self {
            lot: gen::centre(coord),
            along: resident.along,
            way: resident.way,
            speed: resident.speed,
            pause: 0.0,
            stride: resident.along,
            hop: 0.0,
            side: 0.0,
            gaze: None,
            stops: stops_of(seed, coord),
            since: 0.0,
            across: None,
            dice: Dice(0x9e37_79b9_7f4a_7c15 ^ (seed.rotate_left(17) ^ salt).max(1)),
            still: false,
        }
    }

    /// Where on its lot's line it is, and which way that goes.
    fn on_line(&self) -> (Vec2, f32) {
        on_track(self.lot, self.along, self.way)
    }

    /// Where it is, and which way it faces as it walks.
    pub fn at(&self) -> (Vec2, f32) {
        if let Some(a) = &self.across {
            let towards = a.to - a.from;
            let at = a.from + towards.normalize_or_zero() * a.walked;
            return (at, (-towards.x).atan2(-towards.y));
        }
        let (at, facing) = self.on_line();
        (at + inward(self.lot, at) * self.side, facing)
    }

    /// Is it on its way over a street?
    pub fn crossing(&self) -> bool {
        self.across.is_some()
    }
}

/// Towards the middle of the lot from a point on its kerb line.
fn inward(lot: Vec2, at: Vec2) -> Vec2 {
    let off = at - lot;
    if off.x.abs() > off.y.abs() {
        Vec2::new(-off.x.signum(), 0.0)
    } else {
        Vec2::new(0.0, -off.y.signum())
    }
}

/// How far along a lot's kerb line a point on it is: the inverse of
/// [`on_track`].
pub fn along_of(lot: Vec2, at: Vec2) -> f32 {
    let side = TRACK * 2.0;
    let o = (at - lot).clamp(Vec2::splat(-TRACK), Vec2::splat(TRACK));
    // The leg it is on: the side its point is nearest.
    let legs = [
        (o.y + TRACK).abs(),
        (o.x - TRACK).abs(),
        (o.y - TRACK).abs(),
        (o.x + TRACK).abs(),
    ];
    let leg = (0..4)
        .min_by(|a, b| legs[*a].total_cmp(&legs[*b]))
        .unwrap_or(0);
    match leg {
        0 => o.x + TRACK,
        1 => side + o.y + TRACK,
        2 => side * 2.0 + TRACK - o.x,
        _ => side * 3.0 + TRACK - o.y,
    }
}

/// Where a lot's walkers may stop: the crossings at the middle of its
/// sides, the windows of its shops.
fn stops_of(seed: u64, coord: IVec2) -> Vec<(f32, Stop)> {
    let lot = gen::centre(coord);
    let mut out: Vec<(f32, Stop)> = crate::crossings::around(seed, coord)
        .into_iter()
        .map(|c| {
            let [a, b] = c.ends(PAVED / 2.0 - TRACK);
            let end = if gen::chunk_of(a) == coord { a } else { b };
            (along_of(lot, end), Stop::Crossing(c))
        })
        .collect();
    for place in gen::chunk(seed, coord).places {
        use gen::PlaceKind::*;
        if matches!(place.kind, Bakery | Florist | Cafe | Grocer | Newsstand) {
            let off = place.at - lot;
            let on_line = if off.x.abs() > off.y.abs() {
                Vec2::new(off.x.signum() * TRACK, off.y.clamp(-TRACK, TRACK))
            } else {
                Vec2::new(off.x.clamp(-TRACK, TRACK), off.y.signum() * TRACK)
            };
            out.push((along_of(lot, lot + on_line), Stop::Window));
        }
    }
    out
}

/// What a step of the passers-by takes into account around them.
pub struct Around<'a> {
    pub time: f32,
    pub player: Vec2,
    pub vehicles: &'a [Mover],
    /// Is there something standing here (a square of this half size)?
    pub blocked: &'a dyn Fn(Vec2, f32) -> bool,
    pub seed: u64,
}

/// One step of `dt` seconds for every passer-by: round their lots, making
/// room for each other, stopping at windows and going over at crossings.
pub fn walk(people: &mut [Npc], dt: f32, around: &Around) {
    let lap = TRACK * 8.0;
    // Where everyone was, on their lines: who makes room is worked out
    // from there, so stepping aside does not undo itself.
    let before: Vec<(Vec2, Vec2, f32, bool, bool)> = people
        .iter()
        .map(|p| {
            let (line, facing) = p.on_line();
            (
                line,
                Vec2::new(-facing.sin(), -facing.cos()),
                p.side,
                p.crossing(),
                p.still,
            )
        })
        .collect();
    for (i, npc) in people.iter_mut().enumerate() {
        npc.pause = (npc.pause - dt).max(0.0);
        npc.hop = (npc.hop - dt * 2.5).max(0.0);
        if npc.pause == 0.0 {
            npc.gaze = None;
        }
        if npc.across.is_some() {
            cross(npc, dt, around);
            continue;
        }
        let (line, facing) = npc.on_line();
        let ahead = Vec2::new(-facing.sin(), -facing.cos());
        let (at, _) = npc.at();
        let to_player = around.player - at;
        let mut wait = to_player.length() < 1.3 && to_player.dot(ahead) > 0.0;
        // Someone in the way: make room, or keep behind.
        let mut want_side = 0.0;
        for (j, (other, other_ahead, other_side, busy, other_still)) in before.iter().enumerate() {
            if i == j || *busy {
                continue;
            }
            let d = *other - line;
            let fwd = d.dot(ahead);
            let lateral = (d - ahead * fwd).length();
            if !(-0.3..LOOK_AHEAD).contains(&fwd) || lateral > 0.75 {
                continue;
            }
            if other_ahead.dot(ahead) < -0.3 {
                if npc.way > 0.0 {
                    let spot = line + inward(npc.lot, line) * STEP_IN;
                    let free = !(around.blocked)(spot, 0.22)
                        && !(around.blocked)(spot + ahead * 0.6, 0.22);
                    if free {
                        want_side = STEP_IN;
                    } else {
                        wait = true;
                    }
                } else {
                    want_side = if *other_side > 0.3 {
                        -STEP_OUT
                    } else {
                        -STEP_OUT_FAR
                    };
                }
            } else if fwd > 0.0 && fwd < KEEP_BEHIND && (*other_still || fwd < KEEP_BEHIND * 0.7) {
                wait = true;
            }
        }
        let step = SIDESTEP_SPEED * dt;
        npc.side += (want_side - npc.side).clamp(-step, step);
        npc.still = wait || npc.pause > 0.0;
        if npc.still {
            continue;
        }
        let before_along = npc.along;
        let walked = npc.speed * dt;
        npc.along = (npc.along + npc.way * walked).rem_euclid(lap);
        npc.stride += npc.speed * dt * 2.6;
        npc.since += walked;
        if npc.since < 2.0 {
            continue;
        }
        // Passed somewhere to stop?
        let passed = npc.stops.iter().copied().find(|(along, _)| {
            let d = if npc.way > 0.0 {
                (along - before_along).rem_euclid(lap)
            } else {
                (before_along - along).rem_euclid(lap)
            };
            d <= walked + 1e-4
        });
        let Some((along, stop)) = passed else {
            continue;
        };
        npc.since = 0.0;
        match stop {
            Stop::Window => {
                if npc.dice.below(WINDOW_ONE_IN) == 0 {
                    npc.along = along;
                    npc.pause = 2.5 + npc.dice.unit() * 2.0;
                    let (spot, _) = npc.on_line();
                    let look = inward(npc.lot, spot);
                    npc.gaze = Some((-look.x).atan2(-look.y));
                }
            }
            Stop::Crossing(crossing) => {
                if npc.dice.below(CROSS_ONE_IN) == 0 {
                    npc.along = along;
                    let (from, _) = npc.on_line();
                    let [a, b] = crossing.ends(PAVED / 2.0 - TRACK);
                    let to = if a.distance(from) > b.distance(from) {
                        a
                    } else {
                        b
                    };
                    npc.side = 0.0;
                    npc.across = Some(Across {
                        crossing,
                        from,
                        to,
                        walked: 0.0,
                        waited: 0.0,
                        going: false,
                    });
                }
            }
        }
    }
}

/// A step at a crossing: waiting at the kerb, then over.
fn cross(npc: &mut Npc, dt: f32, around: &Around) {
    let Some(mut a) = npc.across else { return };
    if !a.going {
        a.waited += dt;
        let (middle, half) = a.crossing.area();
        let in_it = around
            .vehicles
            .iter()
            .any(|v| ((v.at - middle).abs() - half - v.half).max_element() < 0.0);
        let clear = if a.crossing.lit {
            a.crossing.walk(around.time)
        } else {
            !around
                .vehicles
                .iter()
                .any(|v| v.at.distance(a.crossing.at) < CAR_CLEAR)
        };
        if clear && !in_it {
            a.going = true;
        } else if a.waited > GIVE_UP {
            npc.across = None;
            return;
        }
        npc.still = true;
    } else {
        let walked = npc.speed.max(CROSS_SPEED) * dt;
        a.walked += walked;
        npc.stride += walked * 2.6;
        npc.still = false;
        if a.walked >= a.from.distance(a.to) {
            // Over: round the lot on this side now.
            let coord = gen::chunk_of(a.to);
            npc.lot = gen::centre(coord);
            npc.along = along_of(npc.lot, a.to);
            npc.way = if npc.dice.below(2) == 0 { 1.0 } else { -1.0 };
            npc.stops = stops_of(around.seed, coord);
            npc.since = 0.0;
            npc.across = None;
            return;
        }
    }
    npc.across = Some(a);
}

/// Where a walker is on a lot's kerb, and which way it faces (radians, 0
/// looks down `-z`), `along` metres from the `-x -z` corner going clockwise
/// seen from above (`+x` first).
pub fn on_track(lot: Vec2, along: f32, way: f32) -> (Vec2, f32) {
    let side = TRACK * 2.0;
    let along = along.rem_euclid(side * 4.0);
    let (leg, t) = ((along / side) as usize % 4, along % side);
    // Clockwise seen from above with z towards the viewer: +x, +z, -x, -z.
    let (at, heading) = match leg {
        0 => (Vec2::new(-TRACK + t, -TRACK), -FRAC_PI_2),
        1 => (Vec2::new(TRACK, -TRACK + t), PI),
        2 => (Vec2::new(TRACK - t, TRACK), FRAC_PI_2),
        _ => (Vec2::new(-TRACK, TRACK - t), 0.0),
    };
    (lot + at, if way > 0.0 { heading } else { heading + PI })
}

/// A passer-by as the seed makes it: where on the kerb, which way round,
/// how fast, and what it looks like.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Resident {
    pub along: f32,
    pub way: f32,
    pub speed: f32,
    pub look: Look,
}

/// The passers-by of a chunk: none, one or two, from the seed. Each is a
/// person of its own (`figure.rs`): the same lot has the same people.
pub fn residents(seed: u64, chunk: IVec2) -> Vec<Resident> {
    let count = gen::chance(seed, chunk, 700) % 3;
    (0..count)
        .map(|i| {
            let roll = |salt: u32| gen::chance(seed, chunk, 710 + i * 10 + salt);
            Resident {
                along: (roll(0) % 1000) as f32 / 1000.0 * TRACK * 8.0,
                way: if roll(1) % 2 == 0 { 1.0 } else { -1.0 },
                speed: 0.9 + (roll(2) % 100) as f32 / 100.0 * 0.9,
                look: Look::random(((roll(3) as u64) << 32) | roll(4) as u64),
            }
        })
        .collect()
}

/// A leg of a passer-by (or of anyone in a crowd, `events.rs`).
#[derive(Component)]
pub struct NpcLeg {
    side: f32,
    /// Where the hip is, and how long the leg.
    hip: Vec3,
    length: f32,
}

impl NpcLeg {
    /// The leg swung `swing` radians forward from straight down, about the
    /// hip (its model's origin is the foot). A quarter turn is sitting.
    pub fn posed(&self, swing: f32) -> (Vec3, Quat) {
        let turn = Quat::from_rotation_x(self.side * swing);
        (self.hip + turn * Vec3::new(0.0, -self.length, 0.0), turn)
    }

    /// Both legs forward, as someone sitting.
    pub fn seated(&self) -> (Vec3, Quat) {
        let turn = Quat::from_rotation_x(FRAC_PI_2);
        (self.hip + turn * Vec3::new(0.0, -self.length, 0.0), turn)
    }

    /// How high the hip is above the feet, standing.
    pub fn hip_height(&self) -> f32 {
        self.hip.y
    }
}

#[derive(Component)]
struct NpcBody;

/// A person's pieces under `figure`: everything above the hips, and a leg
/// used twice. Two meshes a person.
pub fn dress(
    figure: &mut ChildSpawnerCommands,
    look: &Look,
    meshes: &mut Assets<Mesh>,
    library: &VoxLibrary,
) {
    let voxel = look.voxel();
    let (body, leg) = (look.body(), look.leg());
    let size = leg.size.as_vec3() * voxel;
    let hip = size.y - 0.02;
    let piece = |mesh: Handle<Mesh>, at: Vec3| {
        (
            Mesh3d(mesh),
            MeshMaterial3d(library.material.clone()),
            Transform::from_translation(at).with_scale(Vec3::splat(voxel)),
        )
    };
    let (body, leg) = (meshes.add(body.mesh()), meshes.add(leg.mesh()));
    // The body's model is deeper behind (hair, a bag) than in front: its
    // middle is not the figure's.
    figure.spawn((NpcBody, piece(body, Vec3::new(0.0, hip, 3.0 * voxel))));
    for side in [-1.0, 1.0] {
        let leg_of = NpcLeg {
            side,
            hip: Vec3::new(side * (size.x / 2.0 + 0.02), hip, -0.02),
            length: size.y,
        };
        let (at, turn) = leg_of.posed(0.0);
        let mut placed = piece(leg.clone(), at);
        placed.2.rotation = turn;
        figure.spawn((leg_of, placed));
    }
}

#[derive(Resource, Default)]
struct Housed(HashMap<IVec2, Vec<Entity>>);

pub struct NpcPlugin;

impl Plugin for NpcPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Housed>()
            .add_systems(Update, (populate, stroll).chain().before(PlayerSet))
            .add_systems(Update, (react, animate).chain().after(PlayerSet))
            .add_systems(PostUpdate, hide_far_movers);
    }
}

/// People and vehicles farther than this from the camera are not drawn: the
/// fog is thick by 54 m and they are small.
pub const MOVERS_DRAWN_WITHIN: f32 = 56.0;

/// Every piece of a passer-by, a car or a cyclist stops being drawn beyond
/// `MOVERS_DRAWN_WITHIN`. The range goes on each mesh (it is not inherited),
/// as soon as it appears.
fn hide_far_movers(
    mut commands: Commands,
    added: Query<Entity, (Added<Mesh3d>, Without<VisibilityRange>)>,
    parents: Query<&ChildOf>,
    movers: Query<
        (),
        Or<(
            With<Npc>,
            With<crate::traffic::Vehicle>,
            With<crate::events::Crowd>,
        )>,
    >,
) {
    for piece in &added {
        if parents.iter_ancestors(piece).any(|up| movers.contains(up)) {
            commands
                .entity(piece)
                .insert(VisibilityRange::abrupt(0.0, MOVERS_DRAWN_WITHIN));
        }
    }
}

/// Keep the people of the chunks around the player on screen.
fn populate(
    mut commands: Commands,
    seed: Res<CitySeed>,
    library: Res<VoxLibrary>,
    mut meshes: ResMut<Assets<Mesh>>,
    players: Query<&Transform, With<Player>>,
    mut housed: ResMut<Housed>,
    mut here: Local<Option<IVec2>>,
    wardrobe: Res<crate::bridge::Wardrobe>,
    inside: Res<crate::rooms::Inside>,
) {
    if seed.is_changed() && !seed.is_added() {
        for (_, people) in housed.0.drain() {
            for entity in people {
                commands.entity(entity).despawn();
            }
        }
        *here = None;
    }
    if wardrobe.0 || inside.0.is_some() {
        return;
    }
    let Ok(player) = players.single() else { return };
    let home = gen::chunk_of(Vec2::new(player.translation.x, player.translation.z));
    if *here == Some(home) {
        return;
    }
    *here = Some(home);
    let gone: Vec<IVec2> = housed
        .0
        .keys()
        .copied()
        .filter(|c| (*c - home).abs().max_element() > NEAR)
        .collect();
    for coord in gone {
        for entity in housed.0.remove(&coord).unwrap_or_default() {
            commands.entity(entity).despawn();
        }
    }
    for x in -NEAR..=NEAR {
        for z in -NEAR..=NEAR {
            let coord = home + IVec2::new(x, z);
            if housed.0.contains_key(&coord) {
                continue;
            }
            let people = residents(seed.0, coord)
                .into_iter()
                .enumerate()
                .map(|(i, resident)| {
                    let salt = ((coord.x as u64) << 40) ^ ((coord.y as u64) << 8) ^ i as u64;
                    commands
                        .spawn((
                            Npc::new(seed.0, coord, &resident, salt),
                            Transform::default(),
                            Visibility::default(),
                        ))
                        .with_children(|figure| {
                            dress(figure, &resident.look, &mut meshes, &library);
                        })
                        .id()
                })
                .collect();
            housed.0.insert(coord, people);
        }
    }
}

/// Everyone takes a step (`walk`), and is put where it now is.
fn stroll(
    time: Res<Time>,
    seed: Res<CitySeed>,
    solids: Res<crate::city::Solids>,
    players: Query<&Transform, (With<Player>, Without<Npc>)>,
    mut people: Query<(&mut Npc, &mut Transform)>,
    mut movers: ResMut<Movers>,
) {
    let dt = time.delta_secs().min(0.05);
    let player = players
        .single()
        .map(|t| Vec2::new(t.translation.x, t.translation.z))
        .unwrap_or(Vec2::splat(f32::MAX));
    let blocked = |at: Vec2, half: f32| solids.hit(at, half).is_some();
    let around = Around {
        time: time.elapsed_secs(),
        player,
        vehicles: &movers.vehicles,
        blocked: &blocked,
        seed: seed.0,
    };
    let mut all: Vec<Npc> = people.iter().map(|(npc, _)| npc.clone()).collect();
    walk(&mut all, dt, &around);
    movers.people.clear();
    for ((mut npc, mut transform), now) in people.iter_mut().zip(all) {
        *npc = now;
        let (at, walking) = npc.at();
        // Stopped by the character or spoken to, it turns to look at them;
        // at a window, in at it.
        let to_player = player - at;
        let facing = match npc.gaze {
            Some(gaze) => gaze,
            None if npc.pause > 0.0 => (-to_player.x).atan2(-to_player.y),
            None => walking,
        };
        let ground = if crate::traffic::in_the_road(at) {
            0.0
        } else {
            gen::PAVEMENT
        };
        transform.translation = Vec3::new(at.x, ground + (npc.hop * PI).sin() * 0.18, at.y);
        transform.rotation = transform
            .rotation
            .slerp(Quat::from_rotation_y(facing), (dt * 10.0).min(1.0));
        movers.people.push(Mover {
            at,
            half: Vec2::splat(HALF),
            kind: SolidKind::Person,
            model: "person",
        });
    }
}

/// Walked into, or greeted: the nearest passer-by answers.
/// Walked into or greeted, a passer-by stops and hops; nobody says a word.
fn react(
    mut bumps: MessageReader<Bumped>,
    mut waves: MessageReader<Waved>,
    mut people: Query<(&mut Npc, &Transform)>,
) {
    let startle = |from: Vec2, within: f32, people: &mut Query<(&mut Npc, &Transform)>| {
        let nearest = people
            .iter_mut()
            .map(|(npc, at)| {
                (
                    Vec2::new(at.translation.x, at.translation.z).distance(from),
                    npc,
                )
            })
            .filter(|(distance, _)| *distance < within)
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, mut npc)) = nearest {
            npc.pause = 2.6;
            npc.hop = 1.0;
        }
    };
    for bump in bumps.read() {
        if bump.into == SolidKind::Person {
            startle(bump.at, 1.6, &mut people);
        }
    }
    for wave in waves.read() {
        startle(wave.at, 7.0, &mut people);
    }
}

fn animate(people: Query<(&Npc, &Children)>, mut legs: Query<(&NpcLeg, &mut Transform)>) {
    for (npc, children) in &people {
        let swing = if npc.pause > 0.0 || npc.still {
            0.0
        } else {
            npc.stride.sin() * 0.6
        };
        for child in children.iter() {
            if let Ok((leg, mut transform)) = legs.get_mut(child) {
                (transform.translation, transform.rotation) = leg.posed(swing);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_track_goes_round_the_lot_on_the_pavement() {
        let lot = Vec2::new(22.0, -44.0);
        let lap = TRACK * 8.0;
        let mut last = on_track(lot, 0.0, 1.0).0;
        let mut walked = 0.0;
        let mut along = 0.0;
        while along < lap {
            along += 0.25;
            let (at, _) = on_track(lot, along, 1.0);
            let off = (at - lot).abs();
            assert!((off.x.max(off.y) - TRACK).abs() < 1e-3, "{at:?}");
            walked += at.distance(last);
            last = at;
        }
        assert!((walked - lap).abs() < 0.5, "{walked} of {lap}");
        assert!(
            on_track(lot, lap, 1.0)
                .0
                .distance(on_track(lot, 0.0, 1.0).0)
                < 1e-3
        );
    }

    #[test]
    fn a_walker_faces_where_it_goes() {
        let lot = Vec2::ZERO;
        for way in [1.0, -1.0] {
            for along in [1.0, TRACK * 2.0 + 1.0, TRACK * 4.0 + 1.0, TRACK * 6.0 + 1.0] {
                let (at, facing) = on_track(lot, along, way);
                let (next, _) = on_track(lot, along + way * 0.1, way);
                let ahead = Vec2::new(-facing.sin(), -facing.cos());
                assert!(
                    (next - at).normalize().dot(ahead) > 0.99,
                    "along {along} way {way}"
                );
            }
        }
    }

    #[test]
    fn people_stay_clear_of_what_stands_on_the_pavement() {
        let sizes = crate::vox::sizes();
        for seed in [1u64, 2] {
            for x in -4..=4 {
                for z in -4..=4 {
                    let coord = IVec2::new(x, z);
                    let solids = gen::chunk_solids(&gen::chunk(seed, coord), &sizes);
                    let mut along = 0.0;
                    while along < TRACK * 8.0 {
                        let (at, _) = on_track(gen::centre(coord), along, 1.0);
                        assert!(
                            !solids.iter().any(|s| s.touches(at, 0.2)),
                            "seed {seed} {coord} at {at:?}"
                        );
                        along += 0.2;
                    }
                }
            }
        }
    }

    fn walker(lot: Vec2, along: f32, way: f32, speed: f32) -> Npc {
        Npc {
            lot,
            along,
            way,
            speed,
            pause: 0.0,
            stride: 0.0,
            hop: 0.0,
            side: 0.0,
            gaze: None,
            stops: Vec::new(),
            since: 0.0,
            across: None,
            dice: Dice(12345),
            still: false,
        }
    }

    fn open_street(blocked: &dyn Fn(Vec2, f32) -> bool, f: impl FnOnce(&Around)) {
        let around = Around {
            time: 0.0,
            player: Vec2::splat(1e6),
            vehicles: &[],
            blocked,
            seed: 1,
        };
        f(&around);
    }

    #[test]
    fn along_undoes_on_track() {
        let lot = Vec2::new(-44.0, 22.0);
        let mut along = 0.05;
        while along < TRACK * 8.0 {
            let (at, _) = on_track(lot, along, 1.0);
            assert!((along_of(lot, at) - along).abs() < 1e-3, "{along}");
            along += 0.37;
        }
    }

    #[test]
    fn two_walkers_make_room_for_each_other() {
        // Coming towards each other on a side of the lot, with room to step
        // in, and with something in the way where one would.
        for wall in [false, true] {
            let lot = Vec2::ZERO;
            let blocked =
                |at: Vec2, half: f32| wall && (at - lot).abs().max_element() + half > TRACK - 0.4;
            open_street(&blocked, |around| {
                let mut people = vec![walker(lot, 3.0, 1.0, 1.2), walker(lot, 10.0, -1.0, 1.0)];
                let mut closest = f32::MAX;
                for _ in 0..600 {
                    walk(&mut people, 1.0 / 60.0, around);
                    let (a, b) = (people[0].at().0, people[1].at().0);
                    closest = closest.min(a.distance(b));
                }
                assert!(closest > HALF * 1.9, "wall {wall}: {closest}");
                // Both went on their way, past each other.
                let lap = TRACK * 8.0;
                let b = people[1].along;
                assert!(
                    people[0].along > 10.0 && (b < 3.0 || b > lap - 5.0),
                    "wall {wall}: {people:?}"
                );
                // And back on their line.
                assert!(people.iter().all(|p| p.side.abs() < 0.01), "{people:?}");
            });
        }
    }

    #[test]
    fn a_walker_keeps_behind_a_slower_one() {
        let lot = Vec2::ZERO;
        let blocked = |_: Vec2, _: f32| false;
        open_street(&blocked, |around| {
            let mut people = vec![walker(lot, 3.0, 1.0, 1.7), walker(lot, 4.5, 1.0, 0.9)];
            for _ in 0..300 {
                walk(&mut people, 1.0 / 60.0, around);
                let (a, b) = (people[0].at().0, people[1].at().0);
                assert!(a.distance(b) > HALF * 1.9);
            }
            assert!(people[0].along < people[1].along);
        });
    }

    #[test]
    fn walkers_cross_at_the_green_man_and_go_on_round_the_next_lot() {
        let seed = crate::city::seed_for("Pastel Town");
        let crossing = crate::crossings::near(seed, Vec2::ZERO, 6)
            .into_iter()
            .find(|c| c.lit)
            .expect("a crossing with lights");
        let [a, b] = crossing.ends(PAVED / 2.0 - TRACK);
        let coord = gen::chunk_of(a);
        let lot = gen::centre(coord);
        let mut npc = walker(lot, along_of(lot, a), 1.0, 1.0);
        npc.across = Some(Across {
            crossing,
            from: a,
            to: b,
            walked: 0.0,
            waited: 0.0,
            going: false,
        });
        let blocked = |_: Vec2, _: f32| false;
        let mut t = 0.0;
        let mut started = None;
        let mut people = vec![npc];
        while t < 40.0 && people[0].crossing() {
            let around = Around {
                time: t,
                player: Vec2::splat(1e6),
                vehicles: &[],
                blocked: &blocked,
                seed,
            };
            walk(&mut people, 1.0 / 30.0, &around);
            if started.is_none() && people[0].across.is_some_and(|x| x.going) {
                started = Some(t);
            }
            // Never in the road while the cars have green or yellow.
            let (at, _) = people[0].at();
            if crate::traffic::in_the_road(at) {
                assert_eq!(crossing.light(t), crate::crossings::Light::Red, "{t}");
            }
            t += 1.0 / 30.0;
        }
        let started = started.expect("it went");
        assert!(crossing.walk(started), "{started}");
        // On the far lot's line, with its stops.
        let p = &people[0];
        assert!(!p.crossing());
        assert_eq!(gen::chunk_of(p.lot), gen::chunk_of(b));
        assert!(p.at().0.distance(b) < 0.05, "{:?} vs {b:?}", p.at().0);
        assert!(p.stops.iter().any(|(_, s)| *s == Stop::Crossing(crossing)));
    }

    #[test]
    fn without_lights_walkers_wait_for_the_cars() {
        let crossing = Crossing {
            at: Vec2::new(11.0, 0.0),
            axis: crate::traffic::Axis::Z,
            lit: false,
            offset: 0.0,
        };
        let [a, b] = crossing.ends(PAVED / 2.0 - TRACK);
        let mut npc = walker(gen::centre(gen::chunk_of(a)), 0.0, 1.0, 1.0);
        npc.across = Some(Across {
            crossing,
            from: a,
            to: b,
            walked: 0.0,
            waited: 0.0,
            going: false,
        });
        let car = Mover {
            at: Vec2::new(12.5, -9.0),
            half: Vec2::new(0.9, 1.8),
            kind: SolidKind::Car,
            model: "car_small_red",
        };
        let blocked = |_: Vec2, _: f32| false;
        let mut people = vec![npc];
        for (vehicles, goes) in [(vec![car], false), (vec![], true)] {
            let around = Around {
                time: 0.0,
                player: Vec2::splat(1e6),
                vehicles: &vehicles,
                blocked: &blocked,
                seed: 1,
            };
            for _ in 0..30 {
                walk(&mut people, 1.0 / 30.0, &around);
            }
            assert_eq!(people[0].across.is_some_and(|x| x.going), goes);
        }
    }

    #[test]
    fn a_lot_s_stops_are_on_its_line() {
        let seed = crate::city::seed_for("Pastel Town");
        let mut windows = 0;
        for x in -4..4 {
            for z in -4..4 {
                let coord = IVec2::new(x, z);
                let lot = gen::centre(coord);
                for (along, stop) in stops_of(seed, coord) {
                    let (at, _) = on_track(lot, along, 1.0);
                    if let Stop::Crossing(c) = stop {
                        assert!(c
                            .ends(PAVED / 2.0 - TRACK)
                            .iter()
                            .any(|e| e.distance(at) < 1e-3));
                    } else {
                        windows += 1;
                    }
                }
            }
        }
        assert!(windows > 10, "{windows}");
    }

    #[test]
    fn nobody_looks_like_anybody_else() {
        // Everyone in a wide stretch of city, for two seeds: no two alike.
        for seed in [3u64, 2026] {
            let people: Vec<Look> = (-30..30)
                .flat_map(|x| (-30..30).map(move |z| IVec2::new(x, z)))
                .flat_map(|chunk| residents(seed, chunk))
                .map(|r| r.look.visible())
                .collect();
            let different: std::collections::HashSet<&Look> = people.iter().collect();
            assert!(people.len() > 3000, "{} people", people.len());
            assert_eq!(
                different.len(),
                people.len(),
                "seed {seed}: {} alike among {}",
                people.len() - different.len(),
                people.len()
            );
        }
    }

    #[test]
    fn residents_come_from_the_seed() {
        assert_eq!(
            residents(3, IVec2::new(2, 5)),
            residents(3, IVec2::new(2, 5))
        );
        let total: usize = (0..100).map(|i| residents(3, IVec2::new(i, 0)).len()).sum();
        assert!((60..=140).contains(&total), "{total}");
    }
}
