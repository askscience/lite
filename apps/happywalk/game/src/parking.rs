//! `ParkingPlugin`: where the character's own bike and car are when it is
//! not riding them. Both start at home (the car by the kerb, the bike on
//! the pavement by the door); the character gets on only next to one
//! (`ride.rs`), and gets off wherever it is: the ride stays there. Left in
//! the street, it is pulled to the kerb, so the traffic can go round it.
//! The map shows where they are.

use std::f32::consts::FRAC_PI_2;

use bevy::prelude::*;

use crate::city::{CitySeed, Solids};
use crate::gen::{self, SolidKind, PAVED, PITCH};
use crate::movers::{Mover, Movers};
use crate::mystery::Home;
use crate::player::Ride;
use crate::police::{patrol_spot, OFF_KERB};
use crate::vox::VoxLibrary;

/// Within this many metres of its ride the character can get on.
pub const GET_ON: f32 = 3.5;
/// Where the car sits from its driver: the driver is on the left (the
/// same as `ride.rs` draws it).
pub const CAR_FROM_DRIVER: Vec2 = Vec2::new(0.42, -0.05);
/// Half a street's width.
const STREET_HALF: f32 = (PITCH - PAVED) / 2.0;
/// Half a parked car and a parked bike, along and across.
const CAR_HALF: (f32, f32) = (1.8, 0.9);
const BIKE_HALF: (f32, f32) = (0.9, 0.3);

/// A ride left somewhere.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Parked {
    pub at: Vec2,
    /// Which way it looks (0 down `-z`).
    pub facing: f32,
}

/// Where the character's bike and car are; `None` while it rides one.
#[derive(Resource, Default, Debug)]
pub struct OwnRides {
    pub bike: Option<Parked>,
    pub car: Option<Parked>,
    /// The town they were put in (a new town puts them back home).
    seed: Option<u64>,
}

impl OwnRides {
    pub fn get(&self, ride: Ride) -> Option<Parked> {
        match ride {
            Ride::Bike => self.bike,
            Ride::Car => self.car,
            Ride::Walk => None,
        }
    }

    pub fn set(&mut self, ride: Ride, parked: Option<Parked>) {
        match ride {
            Ride::Bike => self.bike = parked,
            Ride::Car => self.car = parked,
            Ride::Walk => {}
        }
    }
}

/// The parked ride drawn in the street.
#[derive(Component)]
struct ParkedRide(Ride);

/// Ahead and to the right of something looking `facing`.
fn ahead(facing: f32) -> Vec2 {
    Vec2::new(-facing.sin(), -facing.cos())
}

fn right(facing: f32) -> Vec2 {
    Vec2::new(facing.cos(), -facing.sin())
}

fn facing_of(direction: Vec2) -> f32 {
    (-direction.x).atan2(-direction.y)
}

/// A point turned from something's own space (`x` right, `y` back) into
/// the town's.
fn turned(local: Vec2, facing: f32) -> Vec2 {
    right(facing) * local.x - ahead(facing) * local.y
}

/// Is a point on a lot (its pavement), not in a street?
pub fn on_a_lot(p: Vec2) -> bool {
    let off = (p - gen::centre(gen::chunk_of(p))).abs();
    off.x < PAVED / 2.0 && off.y < PAVED / 2.0
}

/// For a point in a street: the street's middle line (a point on it
/// level with `p`), and which way the near kerb is from it.
fn street_at(p: Vec2, facing: f32) -> (Vec2, Vec2) {
    let lot = gen::centre(gen::chunk_of(p));
    let off = p - lot;
    let in_z_street = off.x.abs() > PAVED / 2.0;
    let in_x_street = off.y.abs() > PAVED / 2.0;
    // At a crossing, the street it is driving along.
    let along_z = match (in_z_street, in_x_street) {
        (true, true) => ahead(facing).y.abs() > ahead(facing).x.abs(),
        (z, _) => z,
    };
    if along_z {
        let line = lot.x + off.x.signum() * PITCH / 2.0;
        let side = if p.x >= line { 1.0 } else { -1.0 };
        (Vec2::new(line, p.y), Vec2::new(side, 0.0))
    } else {
        let line = lot.y + off.y.signum() * PITCH / 2.0;
        let side = if p.y >= line { 1.0 } else { -1.0 };
        (Vec2::new(p.x, line), Vec2::new(0.0, side))
    }
}

/// A spot by the kerb of the street `p` is in, `from_middle` metres from
/// its middle line, kept off the crossings, looking the way the traffic
/// goes on that side.
fn by_the_kerb(p: Vec2, facing: f32, from_middle: f32, half_long: f32) -> Parked {
    let (middle, kerb) = street_at(p, facing);
    let along = kerb.perp();
    // Along the street: within the lots on either side, not in a crossing.
    let lot = gen::centre(gen::chunk_of(middle - kerb * 1.0));
    let room = PAVED / 2.0 - half_long - 0.2;
    let t = (middle - lot).dot(along).clamp(-room, room);
    let at = lot + along * t + kerb * ((middle - lot).dot(kerb) + from_middle);
    // Keeping right, the kerb on the right is `kerb`: the way is its perp.
    Parked {
        at,
        facing: facing_of(Vec2::new(kerb.y, -kerb.x)),
    }
}

/// Getting out of the car: where the car stays and where the character
/// steps out. On a lot it stays where it is; in the street it is pulled
/// to the kerb, two wheels on the pavement, and the character steps onto
/// the pavement.
pub fn park_car(driver: Vec2, facing: f32, solids: &Solids) -> (Parked, Vec2) {
    let car = driver + turned(CAR_FROM_DRIVER, facing);
    if on_a_lot(car) {
        let out = car - right(facing) * (CAR_HALF.1 + 0.55);
        return (Parked { at: car, facing }, out);
    }
    let parked = by_the_kerb(car, facing, STREET_HALF - OFF_KERB, CAR_HALF.0);
    let (_, kerb) = street_at(car, facing);
    let along = kerb.perp();
    let out = [0.0, 1.0, -1.0, 2.0, -2.0]
        .iter()
        .map(|s| parked.at + kerb * (OFF_KERB + 1.1) + along * *s)
        .find(|p| solids.hit(*p, 0.35).is_none())
        .unwrap_or(parked.at + kerb * (OFF_KERB + 1.1));
    (parked, out)
}

/// Getting off the bike: on a lot it stands beside the character; in the
/// street it is wheeled onto the pavement by the kerb.
pub fn park_bike(at: Vec2, facing: f32) -> Parked {
    let beside = at + right(facing) * 0.75;
    if on_a_lot(at) {
        return Parked { at: beside, facing };
    }
    by_the_kerb(at, facing, STREET_HALF + 0.45, BIKE_HALF.0)
}

/// Where the character goes to get on: into the driver's seat, or astride
/// the bike.
pub fn mount_at(ride: Ride, parked: Parked) -> Vec2 {
    match ride {
        Ride::Car => parked.at - turned(CAR_FROM_DRIVER, parked.facing),
        _ => parked.at,
    }
}

/// The box a parked ride takes on the ground.
pub fn half_of(ride: Ride, facing: f32) -> Vec2 {
    let (long, wide) = if ride == Ride::Car {
        CAR_HALF
    } else {
        BIKE_HALF
    };
    if ahead(facing).x.abs() > ahead(facing).y.abs() {
        Vec2::new(long, wide)
    } else {
        Vec2::new(wide, long)
    }
}

/// Where the car and the bike wait at home (or by any door gone in by):
/// the car by the kerb, the bike on the pavement beside the door, along
/// the front.
pub fn at_home(home: &crate::rooms::Space, solids: &Solids) -> (Parked, Parked) {
    let car = patrol_spot(solids, home.door, home.door)
        .map(|p| Parked {
            at: p.car,
            facing: p.facing,
        })
        .unwrap_or_else(|| {
            let out = ahead(home.out_facing);
            by_the_kerb(
                home.door + out * 4.0,
                home.out_facing,
                STREET_HALF - OFF_KERB,
                CAR_HALF.0,
            )
        });
    let along = right(home.out_facing);
    let bike = [1.3, -1.3, 2.4, -2.4]
        .iter()
        .map(|s| home.door + along * *s + ahead(home.out_facing) * 0.4)
        .find(|p| solids.hit(*p, 0.35).is_none())
        .unwrap_or(home.door + along * 1.3);
    (
        car,
        Parked {
            at: bike,
            facing: home.out_facing + FRAC_PI_2,
        },
    )
}

pub struct ParkingPlugin;

impl Plugin for ParkingPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<OwnRides>()
            .add_systems(Update, (settle, show).chain());
    }
}

/// In a new town, the bike and the car are at home.
fn settle(seed: Res<CitySeed>, home: Res<Home>, solids: Res<Solids>, mut rides: ResMut<OwnRides>) {
    if rides.seed == Some(seed.0) {
        return;
    }
    let Some(space) = home.0 else { return };
    let (car, bike) = at_home(&space, &solids);
    rides.car = Some(car);
    rides.bike = Some(bike);
    rides.seed = Some(seed.0);
}

/// The parked rides drawn where they are, and their boxes for the
/// character and the traffic to go round.
fn show(
    mut commands: Commands,
    library: Res<VoxLibrary>,
    rides: Res<OwnRides>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut movers: ResMut<Movers>,
    shown: Query<(Entity, &ParkedRide, &Transform)>,
) {
    for ride in [Ride::Bike, Ride::Car] {
        let want = rides.get(ride);
        let mut there = false;
        for (entity, parked, transform) in &shown {
            if parked.0 != ride {
                continue;
            }
            let same = want.is_some_and(|p| {
                Vec2::new(transform.translation.x, transform.translation.z).distance(p.at) < 0.01
            });
            if same {
                there = true;
            } else {
                commands.entity(entity).despawn();
            }
        }
        let Some(parked) = want else { continue };
        if there {
            continue;
        }
        let entity = match ride {
            Ride::Car => crate::traffic::parked_car(
                &mut commands,
                &library,
                &mut meshes,
                None,
                "car_sport",
                parked.at,
                parked.facing,
            ),
            _ => commands
                .spawn((
                    Transform::from_xyz(parked.at.x, 0.0, parked.at.y)
                        .with_rotation(Quat::from_rotation_y(parked.facing)),
                    Visibility::default(),
                ))
                .with_children(|bike| {
                    bike.spawn(library.place("bike_b", Vec3::ZERO, 0));
                })
                .id(),
        };
        commands.entity(entity).insert(ParkedRide(ride));
    }
    movers.own.clear();
    for ride in [Ride::Bike, Ride::Car] {
        if let Some(parked) = rides.get(ride) {
            movers.own.push(Mover {
                at: parked.at,
                half: half_of(ride, parked.facing),
                kind: if ride == Ride::Car {
                    SolidKind::Car
                } else {
                    SolidKind::Bike
                },
                model: if ride == Ride::Car {
                    "car_sport"
                } else {
                    "bike_b"
                },
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::city::seed_for;

    fn lanes_clear(parked: Parked, half: Vec2) {
        // Clear of the far half of the street: the oncoming lane.
        let (middle, kerb) = street_at(parked.at - kerb_dir(parked) * 0.5, parked.facing);
        let near = (parked.at - middle).dot(kerb) - half.dot(kerb.abs());
        assert!(near > 0.35, "{parked:?}: {near}");
    }

    fn kerb_dir(parked: Parked) -> Vec2 {
        // The kerb is on the right of the way it looks.
        right(parked.facing)
    }

    #[test]
    fn a_car_left_in_the_street_is_pulled_to_the_kerb() {
        let solids = Solids::new(seed_for("Pastel Town"));
        // Down the middle of a street along `z` (its line at x = 11), both
        // ways, and along `x`.
        for (driver, facing) in [
            (Vec2::new(10.6, -3.0), 0.0),
            (Vec2::new(11.3, 4.0), std::f32::consts::PI),
            (Vec2::new(3.0, 11.2), FRAC_PI_2),
            (Vec2::new(-5.0, -10.7), -FRAC_PI_2),
        ] {
            let (parked, out) = park_car(driver, facing, &solids);
            let half = half_of(Ride::Car, parked.facing);
            lanes_clear(parked, half);
            // Two wheels on the kerb: its outer side on the pavement.
            let (middle, kerb) = street_at(parked.at, parked.facing);
            let outer = (parked.at - middle).dot(kerb) + half.dot(kerb.abs());
            assert!(outer > STREET_HALF && outer < STREET_HALF + 0.9, "{outer}");
            // The character steps out onto the pavement, clear of the car.
            assert!(on_a_lot(out), "{out}");
            assert!(((out - parked.at).abs() - half).max_element() > 0.3);
            // And getting back in puts the car where it was.
            let back = mount_at(Ride::Car, parked);
            assert!((back + turned(CAR_FROM_DRIVER, parked.facing) - parked.at).length() < 1e-4);
        }
    }

    #[test]
    fn a_car_left_at_a_crossing_is_moved_out_of_it() {
        let solids = Solids::new(seed_for("Pastel Town"));
        let (parked, _) = park_car(Vec2::new(11.0, 11.0), 0.0, &solids);
        let lot = gen::centre(gen::chunk_of(parked.at));
        // Level with a lot, not in the crossing.
        let off = (parked.at - lot).abs();
        assert!(
            off.min_element() + CAR_HALF.0 <= PAVED / 2.0 + 0.01,
            "{parked:?}"
        );
    }

    #[test]
    fn a_bike_left_in_the_street_goes_on_the_pavement() {
        let parked = park_bike(Vec2::new(11.6, 2.0), 0.0);
        assert!(on_a_lot(parked.at), "{parked:?}");
        // On a lot it stays beside the character.
        let here = park_bike(Vec2::new(3.0, 2.0), 0.0);
        assert!((here.at - Vec2::new(3.75, 2.0)).length() < 1e-4);
    }

    #[test]
    fn at_home_the_rides_wait_by_the_door() {
        let seed = seed_for("Pastel Town");
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<StandardMaterial>()
            .add_plugins(crate::vox::VoxPlugin);
        app.update();
        let library = app.world().resource::<VoxLibrary>();
        let office = crate::rooms::office(seed, library);
        let home = crate::rooms::home(seed, library, office).expect("a home");
        assert_ne!(
            gen::chunk_of(home.door),
            gen::chunk_of(office.unwrap().door)
        );
        let solids = Solids::new(seed);
        let (car, bike) = at_home(&home, &solids);
        assert!(car.at.distance(home.door) < 10.0, "{car:?}");
        assert!(bike.at.distance(home.door) < 3.0, "{bike:?}");
        assert!(solids.hit(bike.at, 0.3).is_none());
        // Near enough to get on from the door.
        assert!(bike.at.distance(home.outside()) < GET_ON);
    }
}
