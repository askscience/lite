//! `TrafficPlugin`: cars and bikes. They keep to the right-hand lane of the
//! streets, give way at crossings, and **always stop** for the character:
//! being in the road gets a hoot, never a hit. Walking into one is a bump
//! like any other.
//!
//! Traffic is not part of the city's seed: a handful of vehicles is kept
//! around the player, each new one arriving from beyond the fog.
//!
//! Now and then an ambulance, a fire engine or a police car comes by with
//! its siren on: faster, down the middle of the street, its beacons
//! flashing (and lighting the street at night). Everything on that street
//! pulls over to the kerb and slows down until it has gone by, and the
//! cars at a crossing let it through.
//!
//! At a zebra crossing (`crossings.rs`) the traffic stops for anyone on
//! it, and at red and yellow where there are lights (a siren only for
//! people). On a street with bike lanes the cyclists ride in them and the
//! cars keep a little nearer the middle.

use std::f32::consts::{FRAC_PI_2, PI};

use bevy::prelude::*;

use crate::city::{CitySeed, PITCH};
use crate::crossings::{Crossing, Light};
use crate::figure::{self, Look};
use crate::gen::SolidKind;
use crate::hud::OtherSaid;
use crate::movers::{Dice, Mover, Movers};
use crate::player::{Player, PlayerSet, RADIUS};
use crate::vox::VoxLibrary;
use bevy::light::NotShadowCaster;

/// A car had to stop because the character is in its way.
#[derive(Message, Clone, Copy, Debug)]
pub struct Hooted {
    pub by: SolidKind,
    /// Which vehicle (its model).
    pub what: &'static str,
}

/// From the page (tests, screenshots): send this emergency vehicle down
/// the character's street with its siren on.
#[derive(Message, Clone, Debug)]
pub struct CallSiren(pub String);

/// The cars on the streets, the small ones most often.
const CARS_MODELS: [&str; 16] = [
    "car_small_red",
    "car_small_blue",
    "car_small_cream",
    "car_small_mint",
    "car_small_red",
    "car_small_blue",
    "car_taxi",
    "car_taxi",
    "car_van_cream",
    "car_van_sky",
    "car_icecream",
    "car_police",
    "car_limo",
    "car_sport",
    "car_ambulance",
    "car_fire",
];

/// Vehicles that can come by with their siren on.
pub fn emergency(model: &str) -> bool {
    matches!(model, "car_police" | "car_ambulance" | "car_fire")
}

/// What a siren sounds like, written out.
pub fn siren_sound(model: &str) -> &'static str {
    match model {
        "car_police" => "UIIII-UOOO!",
        "car_fire" => "NII-NOO NII-NOO!",
        _ => "NI-NO NI-NO!",
    }
}

/// How fast a vehicle with its siren on goes, in m/s.
const SIREN_CRUISE: f32 = 9.5;
/// Where it drives: a little right of the middle of the street.
const SIREN_LANE: f32 = 0.15;
/// How far a vehicle pulls over towards the kerb for a siren (onto the
/// kerb a little: the streets are narrow), how fast it gets there, and
/// how far along the street a siren is heeded.
const ASIDE: f32 = 0.95;
const ASIDE_SPEED: f32 = 1.4;
const HEED_WITHIN: f32 = 38.0;
/// How slowly it goes while it has pulled over.
const ASIDE_CRUISE: f32 = 2.0;
/// Round a car parked half in the lane (the police at a scene) the
/// traffic swerves towards the middle of the street, this far from its
/// lane, slowly, from this far before it.
const SWERVE: f32 = -1.12;
/// The inner edge of a car parked half in the lane, from the middle of
/// the street: what [`SWERVE`] steers a car in the usual lane round.
const PARKED_INNER: f32 = LANE + SWERVE + 0.9 + 0.02;
const SWERVE_CRUISE: f32 = 3.5;
const SWERVE_FROM: f32 = 22.0;
/// Seconds between two "NI-NO"s written over a siren.
const SIREN_EVERY: f32 = 3.2;

/// The shape of a car of a model: half its length, where its two axles
/// are along it, and where the driver sits along it (from its middle,
/// `-z` the front).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CarShape {
    pub half_long: f32,
    pub axles: [f32; 2],
    pub driver: f32,
}

pub fn car_shape(model: &str) -> CarShape {
    match model {
        // A stretched limousine, 5.2 m long.
        "car_limo" => CarShape {
            half_long: 2.6,
            axles: [-1.775, 1.775],
            driver: -0.75,
        },
        // A fire engine is as long, the crew up front in the cab.
        "car_fire" => CarShape {
            half_long: 2.6,
            axles: [-1.775, 1.775],
            driver: -1.6,
        },
        // Vans: the driver in the cab, under the windscreen.
        "car_ambulance" | "car_icecream" | "car_van_cream" | "car_van_sky" => CarShape {
            half_long: 1.8,
            axles: [-1.075, 1.075],
            driver: -0.8,
        },
        _ => CarShape {
            half_long: 1.8,
            axles: [-1.075, 1.075],
            driver: 0.05,
        },
    }
}

/// What a vehicle says when it has to stop for the character.
pub fn horn(model: &str) -> &'static str {
    match model {
        m if m.starts_with("bike") => "DRIN DRIN!",
        "car_icecream" => "♪ DIN DON DAN ♪",
        "car_police" => "UIIII-UOOO!",
        "car_ambulance" => "NI-NO! Fate largo!",
        "car_fire" => "NII-NOO! Largo!",
        "car_limo" => "HONK HONK... prego!",
        "car_sport" => "VROOM!",
        "car_taxi" => "PEEP PEEP!",
        m if m.starts_with("car_van") => "HOOONK!",
        _ => "BEEP!",
    }
}

/// A car's wheel, turning about its axle.
#[derive(Component)]
struct Wheel;

/// How far the wheels are from the middle of a car, each side.
const TRACK: f32 = 0.775;
const WHEEL_RADIUS: f32 = 0.325;
/// Where the driver sits: on the left, the side away from the kerb, low
/// enough for a head of the street's own size to fit under the roof.
const DRIVER: Vec3 = Vec3::new(-0.42, 0.30, 0.0);

/// How many vehicles are kept around the player.
const CARS: usize = 4;
const BIKES: usize = 2;
/// New vehicles appear this far along a street (beyond the fog), and are
/// taken away past [`GONE`].
const ARRIVE: f32 = 58.0;
const GONE: f32 = 66.0;
/// How far from the middle of the street a lane's middle is.
const LANE: f32 = 1.5;
/// Where a cyclist sits, from the middle of the bicycle's base.
const SADDLE: Vec3 = Vec3::new(0.0, 0.65, 0.175);
/// The crank's axle (the bottom bracket), and how long a crank is.
const BRACKET: Vec3 = Vec3::new(0.0, 0.275, 0.025);
const CRANK: f32 = 0.1;
/// How far apart the feet are, each side of the middle.
const STANCE: f32 = 0.1;
/// A cyclist's thigh and shin: long enough to reach the pedal at the bottom
/// of its turn with the knee still a little bent.
const THIGH: f32 = 0.25;
const SHIN: f32 = 0.27;
/// How far a cyclist leans forward, in radians.
const LEAN: f32 = 0.7;
/// Where a cyclist's hands hold the handlebars (left, right).
const GRIPS: [Vec3; 2] = [
    Vec3::new(-0.17, 0.725, -0.475),
    Vec3::new(0.17, 0.725, -0.475),
];

/// A cyclist's leg piece (thigh or shin) or crank, on one side.
#[derive(Component, Clone, Copy)]
enum Pedalling {
    Thigh(f32),
    Shin(f32),
    Crank(f32),
}

/// Where a crank's pedal is on `side`, `turn` radians into its circle (0 at
/// the top, going forward, the two sides half a turn apart).
pub fn pedal_at(turn: f32, side: f32) -> Vec3 {
    let turn = if side > 0.0 {
        turn
    } else {
        turn + std::f32::consts::PI
    };
    BRACKET + Vec3::new(side * STANCE, CRANK * turn.cos(), -CRANK * turn.sin())
}

/// The knee of a leg from `hip` to `foot` with a thigh and a shin of these
/// lengths, bent forward (towards `-z`). Out of reach, the leg is as straight
/// (or as folded) as it goes.
pub fn knee(hip: Vec3, foot: Vec3, thigh: f32, shin: f32) -> Vec3 {
    let towards = foot - hip;
    let reach = towards
        .length()
        .clamp((thigh - shin).abs() + 1e-3, thigh + shin - 1e-3);
    let along = towards.normalize_or(Vec3::NEG_Y);
    // The angle at the hip between the line to the foot and the thigh.
    let bend = ((thigh * thigh + reach * reach - shin * shin) / (2.0 * thigh * reach))
        .clamp(-1.0, 1.0)
        .acos();
    hip + Quat::from_rotation_x(bend) * along * thigh
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Axis {
    /// Along `x` (a street at a fixed `z`).
    X,
    /// Along `z` (a street at a fixed `x`).
    Z,
}

#[derive(Component, Clone, Copy, Debug)]
pub struct Vehicle {
    pub kind: SolidKind,
    pub axis: Axis,
    /// The street's line: its `z` for an `X` street, its `x` for a `Z` one.
    pub street: f32,
    /// +1 or -1 along the axis.
    pub way: f32,
    /// Where it is along the axis.
    pub along: f32,
    pub speed: f32,
    pub cruise: f32,
    /// Seconds since it last hooted (it does not lean on the horn).
    quiet: f32,
    /// The model it is drawn with.
    pub model: &'static str,
    /// Where a cyclist's pedals are in their turn.
    pedal: f32,
    /// Metres driven: how far the wheels have turned.
    travelled: f32,
    /// Its siren is on.
    pub siren: bool,
    /// How far it has pulled over towards the kerb, in metres.
    pub aside: f32,
    /// Its lane's distance from the middle of the street: [`LANE`], or
    /// nearer the middle (cars) and in the bike lane (cyclists) on a
    /// street with bike lanes.
    pub base: f32,
}

impl Vehicle {
    /// Half its width and half its length.
    pub fn half(&self) -> (f32, f32) {
        match self.kind {
            SolidKind::Bike => (0.3, 0.9),
            _ => (0.9, car_shape(self.model).half_long),
        }
    }

    /// The middle of its lane: traffic keeps to the right.
    pub fn lane(&self) -> f32 {
        // Going `-z` the right-hand side is `+x`; going `+x` it is `+z`.
        let right = match self.axis {
            Axis::Z => -self.way,
            Axis::X => self.way,
        };
        if self.siren {
            self.street + right * SIREN_LANE
        } else {
            self.street + right * (self.base + self.aside)
        }
    }

    /// Is `siren` on its street, near enough to pull over for?
    pub fn heeds(&self, siren: &Vehicle) -> bool {
        siren.siren
            && !self.siren
            && siren.axis == self.axis
            && (siren.street - self.street).abs() < 0.1
            && (siren.along - self.along).abs() < HEED_WITHIN
    }

    /// Is a car parked at `at` (half `half`) half in its lane, ahead or
    /// alongside, so that it has to swerve round it?
    pub fn swerves_for(&self, at: Vec2, half: Vec2) -> bool {
        if self.siren {
            return false;
        }
        let (along, across, half_along) = match self.axis {
            Axis::X => (at.x, at.y, half.x),
            Axis::Z => (at.y, at.x, half.y),
        };
        let right = match self.axis {
            Axis::Z => -self.way,
            Axis::X => self.way,
        };
        let side = (across - self.street) * right;
        let ahead = (along - self.along) * self.way;
        let (_, long) = self.half();
        side > 0.5 && side < LANE + 2.5 && ahead > -(long + half_along + 0.5) && ahead < SWERVE_FROM
    }

    /// Steer a step of `dt` towards the kerb for a siren (`over`), towards
    /// the middle round a parked car (`round`), or back into the lane.
    pub fn steer(&mut self, dt: f32, over: bool, round: bool) {
        let (wide, _) = self.half();
        let want = if round {
            // Just clear of the parked car.
            PARKED_INNER - wide - 0.02 - self.base
        } else if over {
            // A car onto the kerb a little; a cyclist to the bike lane's
            // line, where there is room beside it.
            let to = if self.kind == SolidKind::Bike {
                crate::crossings::BIKE_LINE
            } else {
                LANE + ASIDE
            };
            (to - self.base).max(0.0)
        } else {
            0.0
        };
        let step = ASIDE_SPEED * dt;
        self.aside += (want - self.aside).clamp(-step, step);
    }

    /// Pull over towards the kerb (or back into the lane) a step of `dt`.
    pub fn pull_over(&mut self, dt: f32, over: bool) {
        self.steer(dt, over, false);
    }

    pub fn at(&self) -> Vec2 {
        match self.axis {
            Axis::X => Vec2::new(self.along, self.lane()),
            Axis::Z => Vec2::new(self.lane(), self.along),
        }
    }

    /// Radians round the vertical; 0 looks down `-z`.
    pub fn facing(&self) -> f32 {
        match (self.axis, self.way > 0.0) {
            (Axis::Z, false) => 0.0,
            (Axis::Z, true) => PI,
            (Axis::X, false) => FRAC_PI_2,
            (Axis::X, true) => -FRAC_PI_2,
        }
    }

    pub fn mover(&self) -> Mover {
        let (wide, long) = self.half();
        let half = match self.axis {
            Axis::X => Vec2::new(long, wide),
            Axis::Z => Vec2::new(wide, long),
        };
        Mover {
            at: self.at(),
            half,
            kind: self.kind,
            model: self.model,
        }
    }

    /// How far ahead of its nose a box is, if the box is in its lane.
    pub fn gap_to(&self, at: Vec2, half: Vec2) -> Option<f32> {
        let (wide, long) = self.half();
        let (along, across, half_along, half_across) = match self.axis {
            Axis::X => (at.x, at.y, half.x, half.y),
            Axis::Z => (at.y, at.x, half.y, half.x),
        };
        if (across - self.lane()).abs() >= wide + half_across {
            return None;
        }
        let ahead = (along - self.along) * self.way - long - half_along;
        (ahead > -(long + half_along)).then_some(ahead)
    }

    /// One step of `dt` seconds with `gap` metres free ahead (`None`: the
    /// road is clear). It brakes to stand a little short of what is ahead
    /// and never moves into it.
    pub fn drive(&mut self, dt: f32, gap: Option<f32>) {
        // Pulled over for a siren, it creeps along.
        let cruise = if self.aside > 0.05 {
            self.cruise.min(ASIDE_CRUISE)
        } else if self.aside < -0.05 {
            self.cruise.min(SWERVE_CRUISE)
        } else {
            self.cruise
        };
        let want = match gap {
            Some(gap) if gap < KEEP + 0.2 => 0.0,
            // Slower the nearer: it can always stop in the room it has.
            Some(gap) => cruise.min((gap - KEEP) * 1.6),
            None => cruise,
        };
        let change = if want < self.speed { 14.0 } else { 3.0 } * dt;
        self.speed += (want - self.speed).clamp(-change, change);
        // About one turn of the pedals for every four metres.
        self.pedal += self.speed * dt * 1.6;
        let mut step = self.speed * dt;
        if let Some(gap) = gap {
            step = step.min((gap - 0.05).max(0.0));
        }
        self.along += self.way * step;
        self.travelled += step;
    }
}

/// How far short of what is ahead a vehicle stops.
const KEEP: f32 = 1.2;
/// At yellow a vehicle stops only if it has this much room before the
/// line; nearer, it goes on through.
const YELLOW_ROOM: f32 = 3.0;

impl Vehicle {
    /// The road free ahead of it before the crossings on its street: up
    /// to the stop line at red (and at yellow with room to stop), or with
    /// anyone on a crossing. `people` are where the passers-by are.
    pub fn crossings_gap(
        &self,
        crossings: &[Crossing],
        time: f32,
        people: &[Mover],
    ) -> Option<f32> {
        let (_, long) = self.half();
        let mut gap: Option<f32> = None;
        for c in crossings {
            let (along, across) = match self.axis {
                Axis::X => (c.at.x, c.at.y),
                Axis::Z => (c.at.y, c.at.x),
            };
            if c.axis != self.axis || (across - self.street).abs() > 0.1 {
                continue;
            }
            let line = along - self.way * (crate::crossings::CROSSING_HALF + 0.6);
            let room = (line - self.along) * self.way - long;
            // Already over the line, or too far to care yet.
            if !(-0.3..40.0).contains(&room) {
                continue;
            }
            let light = c.light(time);
            let red = !self.siren
                && (light == Light::Red || (light == Light::Yellow && room > YELLOW_ROOM));
            let (middle, half) = c.area();
            let someone = people.iter().any(|p| {
                ((p.at - middle).abs() - half - p.half - Vec2::splat(0.5)).max_element() < 0.0
            });
            if red || someone {
                // `drive` stops `KEEP` short of the gap: the nose at the line.
                let g = (room + KEEP - 0.2).max(0.0);
                gap = Some(gap.map_or(g, |old: f32| old.min(g)));
            }
        }
        gap
    }
}

/// Is a point off the pavements, in a street?
pub fn in_the_road(at: Vec2) -> bool {
    let lot = crate::gen::centre(crate::gen::chunk_of(at));
    (at - lot).abs().max_element() > crate::gen::PAVED / 2.0
}

/// Where a vehicle's lane is on a street: cars nearer the middle beside a
/// bike lane, where the cyclists ride.
pub fn base_lane(seed: u64, kind: SolidKind, axis: Axis, street: f32) -> f32 {
    if !crate::crossings::bike_lane(seed, axis, street) {
        LANE
    } else if kind == SolidKind::Bike {
        crate::crossings::BIKE_LINE
    } else {
        crate::crossings::CAR_LANE_BESIDE_BIKES
    }
}

/// The street lines nearest to a coordinate.
fn street_near(v: f32, offset: i32) -> f32 {
    ((v / PITCH - 0.5).round() + 0.5 + offset as f32) * PITCH
}

#[derive(Resource)]
struct Garage(Dice);

/// The flashing beacons' colours, lit (they are drawn over the beacons'
/// own voxels while they flash).
#[derive(Resource)]
pub struct BeaconLook {
    red: Handle<StandardMaterial>,
    blue: Handle<StandardMaterial>,
}

/// A beacon drawn lit, and the half of the flashing it lights in.
#[derive(Component)]
struct Flash(u8);

/// The light a siren throws on the street at night.
#[derive(Component)]
struct SirenLight {
    /// Red and blue in turn (a police car), or blue only.
    red_too: bool,
}

pub struct TrafficPlugin;

impl Plugin for TrafficPlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<Hooted>()
            .add_message::<CallSiren>()
            .add_systems(Startup, open_garage)
            .add_systems(
                Update,
                (arrivals, drive, pedal, roll, flash)
                    .chain()
                    .before(PlayerSet),
            );
    }
}

fn open_garage(
    mut commands: Commands,
    seed: Res<CitySeed>,
    materials: Option<ResMut<Assets<StandardMaterial>>>,
) {
    commands.insert_resource(Garage(Dice(seed.0 ^ 0x7AFF_1C5E_ED00_0001 | 1)));
    if let Some(mut materials) = materials {
        let lit = |colour: Color| StandardMaterial {
            base_color: colour,
            unlit: true,
            ..default()
        };
        commands.insert_resource(BeaconLook {
            red: materials.add(lit(Color::srgb(1.0, 0.18, 0.24))),
            blue: materials.add(lit(Color::srgb(0.25, 0.55, 1.0))),
        });
    }
}

/// Keep the streets around the player busy; take away what drove off.
fn arrivals(
    mut commands: Commands,
    library: Res<VoxLibrary>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut garage: ResMut<Garage>,
    players: Query<&Transform, With<Player>>,
    vehicles: Query<(Entity, &Vehicle)>,
    wardrobe: Res<crate::bridge::Wardrobe>,
    inside: Res<crate::rooms::Inside>,
    beacon_look: Option<Res<BeaconLook>>,
    mut called: MessageReader<CallSiren>,
    seed: Res<CitySeed>,
) {
    let called: Option<&'static str> = called.read().last().and_then(|c| {
        CARS_MODELS
            .iter()
            .copied()
            .find(|m| *m == c.0 && emergency(m))
    });
    if wardrobe.0 || inside.0.is_some() {
        return;
    }
    let Ok(player) = players.single() else { return };
    let player = Vec2::new(player.translation.x, player.translation.z);
    let (mut cars, mut bikes) = (0, 0);
    for (entity, vehicle) in &vehicles {
        let (along, across) = match vehicle.axis {
            Axis::X => (player.x, player.y),
            Axis::Z => (player.y, player.x),
        };
        if (vehicle.along - along).abs() > GONE || (vehicle.street - across).abs() > GONE {
            commands.entity(entity).despawn();
        } else if vehicle.kind == SolidKind::Bike {
            bikes += 1;
        } else {
            cars += 1;
        }
    }
    // One arrival a frame is plenty.
    let kind = if called.is_some() || cars < CARS {
        SolidKind::Car
    } else if bikes < BIKES {
        SolidKind::Bike
    } else {
        return;
    };
    let dice = &mut garage.0;
    let axis = if dice.below(2) == 0 { Axis::X } else { Axis::Z };
    let (along, across) = match axis {
        Axis::X => (player.x, player.y),
        Axis::Z => (player.y, player.x),
    };
    let way = if dice.below(2) == 0 { 1.0 } else { -1.0 };
    let (model, cruise) = match kind {
        SolidKind::Bike => (
            ["bike_a", "bike_b", "bike_c"][dice.below(3) as usize],
            3.2 + dice.unit() * 1.2,
        ),
        _ => (
            CARS_MODELS[dice.below(CARS_MODELS.len() as u32) as usize],
            5.0 + dice.unit() * 2.5,
        ),
    };
    let vehicle = Vehicle {
        kind,
        axis,
        street: street_near(across, dice.below(3) as i32 - 1),
        way,
        // It comes towards the player from beyond the fog.
        along: along - way * (ARRIVE + dice.unit() * 4.0),
        speed: cruise,
        cruise,
        quiet: 10.0,
        model,
        pedal: 0.0,
        travelled: 0.0,
        siren: false,
        aside: 0.0,
        base: LANE,
    };
    let mut vehicle = vehicle;
    if let Some(model) = called {
        // Down the street the character is by, towards it.
        vehicle.model = model;
        vehicle.axis = Axis::Z;
        vehicle.street = street_near(player.x, 0);
        vehicle.way = -1.0;
        vehicle.along = player.y + 30.0;
        vehicle.siren = true;
        vehicle.cruise = SIREN_CRUISE;
        vehicle.speed = SIREN_CRUISE;
        vehicle.quiet = SIREN_EVERY;
    }
    vehicle.base = base_lane(seed.0, vehicle.kind, vehicle.axis, vehicle.street);
    let model = vehicle.model;
    // Two in five emergency vehicles come with the siren on, one at a time.
    if called.is_none()
        && emergency(model)
        && dice.below(5) < 2
        && !vehicles.iter().any(|(_, v)| v.siren)
    {
        vehicle.siren = true;
        vehicle.cruise = SIREN_CRUISE;
        vehicle.speed = SIREN_CRUISE;
        vehicle.quiet = SIREN_EVERY;
    }
    // Not on top of one already there.
    if vehicles
        .iter()
        .any(|(_, other)| other.mover().touches(vehicle.at(), 4.0))
    {
        return;
    }
    let at = vehicle.at();
    if kind != SolidKind::Bike {
        // A car: the body, four wheels on their axles, and someone at the
        // wheel (a passer-by's look, sat down).
        let driver = Look::random(((dice.roll() as u64) << 32) | dice.roll() as u64);
        let driver = meshes.add(driver.body().mesh());
        commands
            .spawn((
                vehicle,
                Transform::from_xyz(at.x, 0.0, at.y),
                Visibility::default(),
            ))
            .with_children(|car| {
                let shape = car_shape(model);
                car.spawn(library.place(model, Vec3::ZERO, 0));
                wheels(car, &library, shape);
                car.spawn((
                    Mesh3d(driver),
                    MeshMaterial3d(library.material.clone()),
                    Transform::from_translation(DRIVER + Vec3::new(0.0, 0.0, shape.driver))
                        .with_scale(Vec3::splat(crate::vox::VOXEL)),
                ));
                if let (true, Some(look)) = (vehicle.siren, beacon_look.as_ref()) {
                    siren_lamps(car, model, look, &mut meshes);
                }
            });
        return;
    }
    // A cyclist is a person like the passers-by, sat on the saddle.
    let look = Look::random(((dice.roll() as u64) << 32) | dice.roll() as u64);
    let voxel = look.voxel();
    let piece = |mesh: Handle<Mesh>, at: Vec3| {
        (
            Mesh3d(mesh),
            MeshMaterial3d(library.material.clone()),
            Transform::from_translation(at).with_scale(Vec3::splat(voxel)),
        )
    };
    let arm_model = look.arm();
    let arm_length = arm_model.size.y as f32 * voxel;
    let (body, arm) = (
        meshes.add(look.body_without_arms().mesh()),
        meshes.add(arm_model.mesh()),
    );
    commands
        .spawn((
            vehicle,
            Transform::from_xyz(at.x, 0.0, at.y),
            Visibility::default(),
        ))
        .with_children(|bike| {
            bike.spawn(library.place(model, Vec3::ZERO, 0));
            // Leaning well over the handlebars, sat on the saddle.
            let lean = Quat::from_rotation_x(-LEAN);
            let seat_at = Vec3::new(0.0, SADDLE.y, SADDLE.z + 2.0 * voxel);
            let mut seat = piece(body, seat_at);
            seat.2.rotation = lean;
            bike.spawn(seat);
            // Each arm from its shoulder to its grip: turned to point there,
            // and as long as it takes (a voxel figure's arms are short).
            for (shoulder, grip) in figure::SHOULDERS.iter().zip(GRIPS) {
                let shoulder = seat_at + lean * (*shoulder * voxel);
                let reach = grip - shoulder;
                let mut hold = piece(arm.clone(), grip);
                hold.2.rotation = Quat::from_rotation_arc(Vec3::Y, -reach.normalize());
                hold.2.scale.y *= (reach.length() / arm_length).clamp(0.8, 1.5);
                bike.spawn(hold);
            }
            // Legs in two pieces each, and the cranks they turn: placed every
            // frame by `pedal`.
            let (thigh, shin) = (
                meshes.add(look.thigh(THIGH).mesh()),
                meshes.add(look.shin(SHIN).mesh()),
            );
            for side in [-1.0, 1.0] {
                bike.spawn((Pedalling::Thigh(side), piece(thigh.clone(), SADDLE)));
                bike.spawn((Pedalling::Shin(side), piece(shin.clone(), SADDLE)));
                bike.spawn((
                    Pedalling::Crank(side),
                    library.place("bike_crank", BRACKET, 0),
                ));
            }
        });
}

/// A car standing still at `at`, looking `facing`: its body, its wheels,
/// and its beacons flashing if it has any.
pub fn parked_car(
    commands: &mut Commands,
    library: &VoxLibrary,
    meshes: &mut Assets<Mesh>,
    look: Option<&BeaconLook>,
    model: &'static str,
    at: Vec2,
    facing: f32,
) -> Entity {
    commands
        .spawn((
            Transform::from_xyz(at.x, 0.0, at.y).with_rotation(Quat::from_rotation_y(facing)),
            Visibility::default(),
        ))
        .with_children(|car| {
            car.spawn(library.place(model, Vec3::ZERO, 0));
            wheels(car, library, car_shape(model));
            if let Some(look) = look {
                siren_lamps(car, model, look, meshes);
            }
        })
        .id()
}

/// A car's four wheels on their axles.
fn wheels(car: &mut ChildSpawnerCommands, library: &VoxLibrary, shape: CarShape) {
    for z in shape.axles {
        for x in [-TRACK, TRACK] {
            car.spawn((
                Wheel,
                Transform::from_xyz(x, WHEEL_RADIUS, z),
                Visibility::default(),
            ))
            .with_children(|wheel| {
                wheel.spawn(library.place("car_wheel", Vec3::new(0.0, -WHEEL_RADIUS, 0.0), 0));
            });
        }
    }
}

/// A siren's lit beacons, over the model's own, and the light it throws.
fn siren_lamps(
    car: &mut ChildSpawnerCommands,
    model: &str,
    look: &BeaconLook,
    meshes: &mut Assets<Mesh>,
) {
    let (beacons, length) = crate::beacons::beacons(model);
    let mut top = 0.0f32;
    for (b, blue, half) in beacons {
        let (middle, size) = crate::beacons::design_box(*b, length);
        top = top.max(middle[1] + size[1] / 2.0);
        car.spawn((
            Flash(*half),
            Mesh3d(meshes.add(Cuboid::new(size[0] + 0.02, size[1] + 0.02, size[2] + 0.02))),
            MeshMaterial3d(if *blue {
                look.blue.clone()
            } else {
                look.red.clone()
            }),
            Transform::from_translation(Vec3::from(middle)),
            Visibility::Hidden,
            NotShadowCaster,
        ));
    }
    let red_too = beacons.iter().any(|(_, blue, _)| !blue);
    let along = beacons
        .first()
        .map(|(b, _, _)| crate::beacons::design_box(*b, length).0[2])
        .unwrap_or(0.0);
    car.spawn((
        SirenLight { red_too },
        PointLight {
            color: Color::srgb(0.3, 0.5, 1.0),
            intensity: 0.0,
            range: 10.0,
            radius: 0.2,
            shadow_maps_enabled: false,
            ..default()
        },
        Transform::from_xyz(0.0, top + 0.3, along),
        Visibility::Hidden,
    ));
}

/// Beacons flash in two halves, about three times a second; at night the
/// siren lights the street, red and blue in turn.
fn flash(
    time: Res<Time>,
    daylight: Res<crate::sky::Daylight>,
    inside: Res<crate::rooms::Inside>,
    mut beacons: Query<(&Flash, &mut Visibility), Without<SirenLight>>,
    mut lights: Query<(&SirenLight, &mut PointLight, &mut Visibility), Without<Flash>>,
) {
    let t = time.elapsed_secs();
    // A double blink each half: on, off, on, then the other half.
    let beat = (t * 6.0) as u32 % 6;
    let half = (beat / 3) as u8;
    let lit = beat % 3 != 1;
    for (flash, mut visibility) in &mut beacons {
        visibility.set_if_neq(if lit && flash.0 == half {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }
    let night = daylight.night > 0.25 && inside.0.is_none();
    for (light, mut point, mut visibility) in &mut lights {
        if !night {
            visibility.set_if_neq(Visibility::Hidden);
            continue;
        }
        visibility.set_if_neq(Visibility::Inherited);
        point.color = if light.red_too && half == 0 {
            Color::srgb(1.0, 0.2, 0.25)
        } else {
            Color::srgb(0.3, 0.5, 1.0)
        };
        let strength = ((daylight.night - 0.25) / 0.5).clamp(0.0, 1.0);
        point.intensity = if lit { 900_000.0 * strength } else { 0.0 };
    }
}

/// Everything drives on, braking for what is ahead and giving way.
fn drive(
    time: Res<Time>,
    seed: Res<CitySeed>,
    players: Query<(&Transform, &Player), Without<Vehicle>>,
    mut vehicles: Query<(&mut Vehicle, &mut Transform)>,
    mut movers: ResMut<Movers>,
    mut hooted: MessageWriter<Hooted>,
    mut said: MessageWriter<OtherSaid>,
    mut near_crossings: Local<(Option<(IVec2, u64)>, Vec<Crossing>)>,
) {
    let dt = time.delta_secs().min(0.05);
    let player = players
        .single()
        .map(|(t, _)| Vec2::new(t.translation.x, t.translation.z))
        .ok();
    // How far the character reaches: further in its car.
    let reach = players
        .single()
        .map(|(_, p)| p.ride.reach())
        .unwrap_or(RADIUS);
    let before: Vec<Vehicle> = vehicles.iter().map(|(vehicle, _)| *vehicle).collect();
    // The crossings round the character, found again when it changes lot.
    if let Some(at) = player {
        let key = (crate::gen::chunk_of(at), seed.0);
        if near_crossings.0 != Some(key) {
            *near_crossings = (Some(key), crate::crossings::near(seed.0, at, 3));
        }
    }
    let crossings = &near_crossings.1;
    let now = time.elapsed_secs();
    let people = movers.people.clone();
    movers.vehicles.clear();
    for (index, (mut vehicle, mut transform)) in vehicles.iter_mut().enumerate() {
        let mut gap: Option<f32> = None;
        let mut nearer = |g: Option<f32>| {
            if let Some(g) = g {
                gap = Some(gap.map_or(g, |old: f32| old.min(g)));
            }
        };
        // A siren on the street: over to the kerb until it has gone by.
        // A car parked half in the lane: round it, towards the middle.
        let heed = before.iter().any(|other| vehicle.heeds(other));
        let round = movers
            .parked
            .iter()
            .chain(&movers.own)
            .any(|p| vehicle.swerves_for(p.at, p.half));
        vehicle.steer(dt, heed, round);
        for (other_index, other) in before.iter().enumerate() {
            if other_index == index {
                continue;
            }
            let mover = other.mover();
            if other.axis == vehicle.axis {
                nearer(vehicle.gap_to(mover.at, mover.half));
            } else if vehicle.axis == Axis::X {
                // At a crossing the streets along `x` give way: anything on
                // the other street near the crossing counts as in the way.
                // A siren only waits for what is in the crossing already.
                let crossing = Vec2::new(other.street, vehicle.lane());
                let near = if vehicle.siren { 3.0 } else { 9.0 };
                if (mover.at.y - vehicle.street).abs() < near {
                    nearer(vehicle.gap_to(crossing, Vec2::splat(2.6)));
                }
            } else if other.siren && !vehicle.siren {
                // The streets along `z` have the way, but not over a siren.
                let crossing = Vec2::new(vehicle.lane(), other.street);
                if (mover.at.x - vehicle.street).abs() < 14.0 {
                    nearer(vehicle.gap_to(crossing, Vec2::splat(2.6)));
                }
            }
        }
        // A march, a stall, someone in the road: stopped for too.
        for thing in movers.crowd.iter().chain(&movers.parked).chain(&movers.own) {
            nearer(vehicle.gap_to(thing.at, thing.half));
        }
        for person in people.iter().filter(|p| in_the_road(p.at)) {
            nearer(vehicle.gap_to(person.at, person.half + Vec2::splat(0.3)));
        }
        // Red lights, and people on the zebra crossings.
        nearer(vehicle.crossings_gap(crossings, now, &people));
        // The character: always stopped for, with room to spare.
        let for_player = player.and_then(|at| vehicle.gap_to(at, Vec2::splat(reach + 0.5)));
        nearer(for_player);
        vehicle.quiet += dt;
        if for_player.is_some_and(|g| g < 3.5) && vehicle.speed > 0.6 && vehicle.quiet > 6.0 {
            vehicle.quiet = 0.0;
            hooted.write(Hooted {
                by: vehicle.kind,
                what: vehicle.model,
            });
            let at = vehicle.at();
            let text = horn(vehicle.model);
            said.write(OtherSaid {
                text: text.into(),
                at: Vec3::new(at.x, 2.0, at.y),
            });
        }
        // A siren is written out over it now and then, near the character.
        let near_player = player.is_some_and(|p| p.distance(vehicle.at()) < 45.0);
        if vehicle.siren && near_player && vehicle.quiet > SIREN_EVERY {
            vehicle.quiet = 0.0;
            let at = vehicle.at();
            said.write(OtherSaid {
                text: siren_sound(vehicle.model).into(),
                at: Vec3::new(at.x, 2.6, at.y),
            });
        }
        vehicle.drive(dt, gap);
        let at = vehicle.at();
        transform.translation = Vec3::new(at.x, 0.0, at.y);
        transform.rotation = Quat::from_rotation_y(vehicle.facing());
        movers.vehicles.push(vehicle.mover());
    }
    // Where everything is, for tests and screenshots.
    if !crate::bridge::TRAFFIC_ASKED.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let sirens: Vec<Vec2> = vehicles
        .iter()
        .filter(|(v, _)| v.siren)
        .map(|(v, _)| v.at())
        .collect();
    let list: Vec<String> = movers
        .vehicles
        .iter()
        .map(|v| {
            format!(
                r#"{{"model":"{}","x":{:.2},"z":{:.2},"siren":{}}}"#,
                v.model,
                v.at.x,
                v.at.y,
                sirens.iter().any(|s| s.distance(v.at) < 0.01)
            )
        })
        .collect();
    crate::bridge::publish_traffic(format!("[{}]", list.join(",")));
}

/// Car wheels turn as far as the car has gone.
fn roll(vehicles: Query<(&Vehicle, &Children)>, mut wheels: Query<&mut Transform, With<Wheel>>) {
    for (vehicle, children) in &vehicles {
        // Rolling forward (towards -z) turns the top of the wheel forward.
        let turn = Quat::from_rotation_x(-vehicle.travelled / WHEEL_RADIUS);
        for child in children.iter() {
            if let Ok(mut transform) = wheels.get_mut(child) {
                transform.rotation = turn;
            }
        }
    }
}

/// Cyclists' legs go round with the pedals.
fn pedal(vehicles: Query<(&Vehicle, &Children)>, mut parts: Query<(&Pedalling, &mut Transform)>) {
    for (vehicle, children) in &vehicles {
        for child in children.iter() {
            let Ok((part, mut transform)) = parts.get_mut(child) else {
                continue;
            };
            let side = match *part {
                Pedalling::Thigh(side) | Pedalling::Shin(side) | Pedalling::Crank(side) => side,
            };
            let foot = pedal_at(vehicle.pedal, side);
            let hip = Vec3::new(side * STANCE, SADDLE.y, SADDLE.z);
            let knee = knee(hip, foot, THIGH, SHIN);
            // A piece's model stands on its base and rises along `+y`: put
            // the base at one end and turn `+y` towards the other.
            let (base, top) = match *part {
                Pedalling::Thigh(_) => (knee, hip),
                Pedalling::Shin(_) => (foot, knee),
                Pedalling::Crank(_) => (Vec3::new(side * STANCE, BRACKET.y, BRACKET.z), foot),
            };
            transform.translation = base;
            transform.rotation =
                Quat::from_rotation_arc(Vec3::Y, (top - base).normalize_or(Vec3::Y));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn car(axis: Axis, way: f32) -> Vehicle {
        Vehicle {
            kind: SolidKind::Car,
            axis,
            street: 11.0,
            way,
            along: 0.0,
            speed: 6.0,
            cruise: 6.0,
            quiet: 10.0,
            model: "car_small_red",
            pedal: 0.0,
            travelled: 0.0,
            siren: false,
            aside: 0.0,
            base: LANE,
        }
    }

    #[test]
    fn traffic_keeps_to_the_right() {
        // Going up the street (`-z`), the right is `+x`.
        assert!(car(Axis::Z, -1.0).lane() > 11.0);
        assert!(car(Axis::Z, 1.0).lane() < 11.0);
        // Going `+x`, the right is `+z`.
        assert!(car(Axis::X, 1.0).lane() > 11.0);
        assert!(car(Axis::X, -1.0).lane() < 11.0);
    }

    #[test]
    fn a_vehicle_faces_the_way_it_drives() {
        for (axis, way) in [
            (Axis::Z, -1.0),
            (Axis::Z, 1.0),
            (Axis::X, -1.0),
            (Axis::X, 1.0),
        ] {
            let mut vehicle = car(axis, way);
            let from = vehicle.at();
            let ahead = Vec2::new(-vehicle.facing().sin(), -vehicle.facing().cos());
            vehicle.drive(0.1, None);
            assert!(
                (vehicle.at() - from).normalize().dot(ahead) > 0.99,
                "{axis:?} {way}"
            );
        }
    }

    #[test]
    fn the_middle_of_the_street_is_not_in_a_lane() {
        // The character walking down the middle line is in nobody's way.
        let vehicle = car(Axis::Z, -1.0);
        assert_eq!(
            vehicle.gap_to(Vec2::new(11.0, -20.0), Vec2::splat(RADIUS)),
            None
        );
        assert!(vehicle
            .gap_to(Vec2::new(vehicle.lane(), -20.0), Vec2::splat(RADIUS))
            .is_some());
        // What is behind does not count.
        assert_eq!(
            vehicle.gap_to(Vec2::new(vehicle.lane(), 20.0), Vec2::splat(RADIUS)),
            None
        );
    }

    #[test]
    fn it_always_stops_short_of_the_character() {
        for cruise in [3.0, 6.0, 7.5] {
            for start in [30.0, 6.0, 2.5] {
                let mut vehicle = car(Axis::Z, -1.0);
                (vehicle.speed, vehicle.cruise) = (cruise, cruise);
                let player = Vec2::new(vehicle.lane(), -start);
                let half = Vec2::splat(RADIUS + 0.5);
                for _ in 0..1800 {
                    let gap = vehicle.gap_to(player, half);
                    vehicle.drive(1.0 / 60.0, gap);
                    assert!(
                        !vehicle.mover().touches(player, RADIUS),
                        "cruise {cruise} from {start}"
                    );
                }
                assert!(vehicle.speed < 0.05);
                // Then the character steps aside and it drives on.
                for _ in 0..240 {
                    vehicle.drive(1.0 / 60.0, None);
                }
                assert!(vehicle.speed > cruise * 0.9);
            }
        }
    }

    #[test]
    fn a_cyclist_reaches_the_handlebars() {
        // For every height, the arm stretched from the shoulder ends on the
        // grip without being pulled out of shape.
        for height in 0..3u8 {
            let look = Look {
                height,
                ..Look::default()
            };
            let voxel = look.voxel();
            let arm = look.arm().size.y as f32 * voxel;
            let seat = Vec3::new(0.0, SADDLE.y, SADDLE.z + 2.0 * voxel);
            for (shoulder, grip) in figure::SHOULDERS.iter().zip(GRIPS) {
                let shoulder = seat + Quat::from_rotation_x(-LEAN) * (*shoulder * voxel);
                let stretch = (grip - shoulder).length() / arm;
                assert!(
                    (0.8..=1.5).contains(&stretch),
                    "height {height}: stretch {stretch}"
                );
                assert!(
                    shoulder.z > grip.z,
                    "the hands are in front of the shoulders"
                );
                assert!(shoulder.y > grip.y, "and below them");
            }
        }
    }

    #[test]
    fn feet_stay_on_the_pedals_all_the_way_round() {
        for step in 0..64 {
            let turn = step as f32 / 64.0 * std::f32::consts::TAU;
            for side in [-1.0, 1.0] {
                let foot = pedal_at(turn, side);
                assert!(
                    (foot - Vec3::new(side * STANCE, BRACKET.y, BRACKET.z)).length() - CRANK < 1e-4
                );
                let hip = Vec3::new(side * STANCE, SADDLE.y, SADDLE.z);
                // The pedal is always within reach: the leg is never pulled
                // off it.
                let reach = (foot - hip).length();
                assert!(
                    reach < THIGH + SHIN && reach > (THIGH - SHIN).abs(),
                    "turn {turn}: {reach}"
                );
                let knee = knee(hip, foot, THIGH, SHIN);
                assert!(((knee - hip).length() - THIGH).abs() < 1e-3, "thigh");
                assert!(((foot - knee).length() - SHIN).abs() < 1e-3, "shin");
                // The knee bends forward, in front of the line from hip to foot.
                let line = hip.z + (foot.z - hip.z) * ((knee.y - hip.y) / (foot.y - hip.y));
                assert!(knee.z < line, "turn {turn}: knee behind the leg");
            }
            // The two pedals are always opposite.
            let (left, right) = (pedal_at(turn, -1.0), pedal_at(turn, 1.0));
            assert!((left.y + right.y - 2.0 * BRACKET.y).abs() < 1e-4);
        }
    }

    #[test]
    fn the_pedals_go_round_forward() {
        // A quarter turn after the top, the right pedal is at the front.
        let top = pedal_at(0.0, 1.0);
        let quarter = pedal_at(std::f32::consts::FRAC_PI_2, 1.0);
        assert!(top.y > quarter.y && quarter.z < top.z);
    }

    #[test]
    fn every_car_on_the_street_is_a_model_with_a_horn() {
        let sizes = crate::vox::sizes();
        for model in CARS_MODELS {
            let size = sizes
                .get(model)
                .unwrap_or_else(|| panic!("no model {model}"));
            // As big as the box the traffic gives a car.
            let long = size.z as f32 * crate::vox::VOXEL;
            assert!(
                (long / 2.0 - car_shape(model).half_long).abs() < 0.05,
                "{model}: {long}"
            );
            assert!(
                (size.x as f32 * crate::vox::VOXEL - 1.8).abs() < 0.05,
                "{model}"
            );
            assert!(!horn(model).is_empty());
        }
        assert_eq!(horn("car_icecream"), "♪ DIN DON DAN ♪");
        assert!(sizes.contains_key("car_wheel"));
    }

    /// A step of a few vehicles on one street, as `drive` does it (without
    /// the crossings).
    fn step(vehicles: &mut [Vehicle], dt: f32) {
        let before = vehicles.to_vec();
        for (i, vehicle) in vehicles.iter_mut().enumerate() {
            let heed = before.iter().any(|other| vehicle.heeds(other));
            vehicle.pull_over(dt, heed);
            let mut gap: Option<f32> = None;
            for (j, other) in before.iter().enumerate() {
                if i == j {
                    continue;
                }
                let mover = other.mover();
                if let Some(g) = vehicle.gap_to(mover.at, mover.half) {
                    gap = Some(gap.map_or(g, |old: f32| old.min(g)));
                }
            }
            vehicle.drive(dt, gap);
        }
    }

    #[test]
    fn everything_pulls_over_for_a_siren() {
        // A car ahead going the same way, one coming the other way, and an
        // ambulance behind with its siren on.
        let mut ahead = car(Axis::Z, -1.0);
        ahead.along = -12.0;
        let mut oncoming = car(Axis::Z, 1.0);
        oncoming.along = -70.0;
        let mut siren = car(Axis::Z, -1.0);
        (siren.siren, siren.model) = (true, "car_ambulance");
        (siren.cruise, siren.speed) = (SIREN_CRUISE, SIREN_CRUISE);
        siren.along = 20.0;
        let mut all = [ahead, oncoming, siren];
        let mut slowest = f32::MAX;
        for _ in 0..600 {
            step(&mut all, 1.0 / 60.0);
            let [a, o, s] = &all;
            for other in [a, o] {
                let (m, n) = (s.mover(), other.mover());
                let overlap = ((m.at - n.at).abs() - (m.half + n.half)).max_element() < 0.0;
                assert!(!overlap, "the siren ran into {other:?}");
            }
            slowest = slowest.min(s.speed);
        }
        let [a, o, s] = &all;
        // It went by both without having to stop.
        assert!(s.along < a.along && s.along < o.along, "{s:?}");
        assert!(slowest > 4.0, "the siren had to brake to {slowest}");
        // And once it has gone, they are back in their lanes.
        all[2].along = -500.0;
        for _ in 0..120 {
            step(&mut all, 1.0 / 60.0);
        }
        assert!(all[0].aside < 0.01 && all[1].aside < 0.01);
    }

    #[test]
    fn a_siren_and_a_car_pulled_over_do_not_overlap() {
        let mut parked = car(Axis::Z, 1.0);
        parked.aside = ASIDE;
        let mut siren = car(Axis::Z, -1.0);
        siren.siren = true;
        let (w, _) = siren.half();
        assert!((parked.lane() - siren.lane()).abs() > 2.0 * w);
        let mut same_way = car(Axis::Z, -1.0);
        same_way.aside = ASIDE;
        assert!((same_way.lane() - siren.lane()).abs() > 2.0 * w);
        // Pulled over, it is still mostly in the street, not in the lamps.
        assert!((same_way.lane() - 11.0).abs() + w < (PITCH - crate::gen::PAVED) / 2.0 + 0.95);
    }

    #[test]
    fn traffic_swerves_round_a_car_parked_half_in_the_lane() {
        // The police at a scene: 0.4 m into the street from the kerb.
        let kerb = 11.0 + (PITCH - crate::gen::PAVED) / 2.0;
        for (way, parked_x) in [
            (-1.0, kerb + crate::police::OFF_KERB),
            (1.0, 22.0 - kerb - crate::police::OFF_KERB),
        ] {
            let parked = Vec2::new(parked_x, -30.0);
            let half = Vec2::new(0.9, 1.8);
            let mut vehicle = car(Axis::Z, way);
            vehicle.along = if way < 0.0 { 0.0 } else { -60.0 };
            // In its lane, it would have hit it.
            assert!(vehicle.gap_to(parked, half).is_some());
            let mut oncoming = car(Axis::Z, -way);
            oncoming.along = -30.0;
            let mut slowest = f32::MAX;
            for _ in 0..900 {
                let round = vehicle.swerves_for(parked, half);
                vehicle.steer(1.0 / 60.0, false, round);
                let gap = vehicle.gap_to(parked, half);
                vehicle.drive(1.0 / 60.0, gap);
                let m = vehicle.mover();
                assert!(
                    ((m.at - parked).abs() - (m.half + half)).max_element() >= 0.0,
                    "hit it"
                );
                // And never into the other lane's traffic.
                let o = oncoming.mover();
                assert!(
                    ((m.at.x - o.at.x).abs() - (m.half.x + o.half.x)) >= 0.0,
                    "into the other lane"
                );
                slowest = slowest.min(vehicle.speed);
            }
            assert!(
                (vehicle.along - parked.y) * way > 10.0,
                "it went by: {vehicle:?}"
            );
            assert!(slowest > 1.0, "it had to stop: {slowest}");
            assert!(vehicle.aside.abs() < 0.01, "back in its lane");
        }
    }

    #[test]
    fn traffic_stops_at_red_and_for_people_on_the_crossing() {
        // A crossing ahead of a car going `-z` on the street at x = 11.
        let crossing = Crossing {
            at: Vec2::new(11.0, -30.0),
            axis: Axis::Z,
            lit: true,
            offset: 0.0,
        };
        let line = -30.0 + crate::crossings::CROSSING_HALF + 0.6;
        // Red from 10 s to 16 s: it stops with its nose at the line.
        let mut v = car(Axis::Z, -1.0);
        v.along = -12.0;
        let mut t = 10.0;
        for _ in 0..340 {
            let gap = v.crossings_gap(&[crossing], t, &[]);
            v.drive(1.0 / 60.0, gap);
            t += 1.0 / 60.0;
        }
        let (_, long) = v.half();
        let nose = v.along - long;
        assert!(v.speed < 0.01, "{v:?}");
        assert!(
            nose > line - 0.05 && nose < line + 1.0,
            "nose {nose}, line {line}"
        );
        // Green: on it goes, over the crossing.
        let mut t = 16.5;
        for _ in 0..300 {
            let gap = v.crossings_gap(&[crossing], t, &[]);
            v.drive(1.0 / 60.0, gap);
            t += 1.0 / 60.0;
        }
        assert!(v.along < -32.0, "{v:?}");
        // Someone on a crossing without lights: it stops before it, and a
        // siren does too.
        let plain = Crossing {
            lit: false,
            ..crossing
        };
        let person = Mover {
            at: Vec2::new(10.0, -30.0),
            half: Vec2::splat(0.28),
            kind: SolidKind::Person,
            model: "person",
        };
        for siren in [false, true] {
            let mut v = car(Axis::Z, -1.0);
            v.siren = siren;
            for _ in 0..400 {
                let gap = v.crossings_gap(&[plain], 0.0, &[person]);
                v.drive(1.0 / 60.0, gap);
            }
            assert!(v.along - long > line - 0.05, "{v:?}");
            // And a siren goes through a red light.
            if siren {
                assert!(v.crossings_gap(&[crossing], 12.0, &[]).is_none());
            }
        }
        // On the other street, or past the line, the light is not its own.
        let mut other = car(Axis::X, 1.0);
        other.street = -30.0;
        assert!(other.crossings_gap(&[crossing], 12.0, &[]).is_none());
        let mut past = car(Axis::Z, -1.0);
        past.along = -31.0;
        assert!(past.crossings_gap(&[crossing], 12.0, &[]).is_none());
    }

    #[test]
    fn cyclists_ride_in_the_bike_lane_and_cars_pass_them() {
        let seed = crate::city::seed_for("Pastel Town");
        let street = (0..40)
            .map(|i| (i as f32 + 0.5) * PITCH)
            .find(|x| crate::crossings::bike_lane(seed, Axis::Z, *x))
            .expect("a street with bike lanes");
        let mut bike = car(Axis::Z, -1.0);
        (bike.kind, bike.model, bike.street) = (SolidKind::Bike, "bike_a", street);
        bike.base = base_lane(seed, bike.kind, Axis::Z, street);
        bike.along = -10.0;
        let mut cab = car(Axis::Z, -1.0);
        cab.street = street;
        cab.base = base_lane(seed, cab.kind, Axis::Z, street);
        assert_eq!(bike.base, crate::crossings::BIKE_LINE);
        assert_eq!(cab.base, crate::crossings::CAR_LANE_BESIDE_BIKES);
        // The car is not held up by the cyclist ahead.
        let m = bike.mover();
        assert!(cab.gap_to(m.at, m.half).is_none());
        // The cyclist is in the painted lane, on the street.
        let (w, _) = bike.half();
        let off = (bike.lane() - street).abs();
        assert!(off - w >= crate::crossings::BIKE_LANE_INNER - 0.05);
        assert!(off + w <= crate::crossings::STREET_HALF);
        // Pulled over for a siren, a cyclist stays in the street.
        for _ in 0..200 {
            bike.pull_over(1.0 / 60.0, true);
        }
        assert!((bike.lane() - street).abs() + w <= crate::crossings::STREET_HALF);
        // Elsewhere both keep the usual lane.
        let plain = (0..40)
            .map(|i| (i as f32 + 0.5) * PITCH)
            .find(|x| !crate::crossings::bike_lane(seed, Axis::Z, *x))
            .unwrap();
        assert_eq!(base_lane(seed, SolidKind::Bike, Axis::Z, plain), LANE);
    }

    #[test]
    fn people_in_the_road_are_stopped_for_and_on_the_pavement_not() {
        assert!(in_the_road(Vec2::new(11.0, 3.0)));
        assert!(!in_the_road(Vec2::new(8.12, 3.0)));
        let v = car(Axis::Z, -1.0);
        // Someone walking by the kerb is not in its lane.
        let kerbside = Vec2::new(11.0 + 2.88, -10.0);
        assert!(v.gap_to(kerbside, Vec2::splat(0.28)).is_none() || !in_the_road(kerbside));
    }

    #[test]
    fn beacons_sit_on_the_roof() {
        let sizes = crate::vox::sizes();
        for model in ["car_police", "car_ambulance", "car_fire"] {
            assert!(emergency(model));
            let size = sizes[model].as_vec3() * crate::vox::VOXEL;
            let (beacons, length) = crate::beacons::beacons(model);
            assert_eq!(beacons.len(), 2, "{model}");
            for (b, _, _) in beacons {
                let (middle, half) = crate::beacons::design_box(*b, length);
                assert!(
                    middle[0].abs() + half[0] / 2.0 <= size.x / 2.0 + 1e-3,
                    "{model}"
                );
                assert!(
                    middle[2].abs() + half[2] / 2.0 <= size.z / 2.0 + 1e-3,
                    "{model}"
                );
                assert!(middle[1] > 1.5 && middle[1] < size.y, "{model}: {middle:?}");
            }
            // Both halves of the flashing are used.
            assert!(beacons.iter().any(|(_, _, h)| *h == 0));
            assert!(beacons.iter().any(|(_, _, h)| *h == 1));
        }
        assert!(!emergency("car_taxi"));
    }

    #[test]
    fn streets_are_found_from_anywhere() {
        assert_eq!(street_near(3.0, 0), 11.0);
        assert_eq!(street_near(-3.0, 0), -11.0);
        assert_eq!(street_near(12.0, 1), 33.0);
        assert_eq!(street_near(11.0, -1), -11.0);
    }
}
