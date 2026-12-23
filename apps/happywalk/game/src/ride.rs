//! `RidePlugin`: the character's own bicycle and car. The player gets on
//! with `B` (bicycle) or `M` (car, "macchina"), or the page's buttons
//! (`hw_ride`), and off the same way; going through a door, or into the
//! wardrobe, is always on foot. Getting on takes being next to the ride
//! (`parking.rs` keeps where each is: at home to begin with); getting off
//! leaves it where the character is.
//!
//! The ride is drawn under the character (`car_sport`, red, open-topped, so
//! the driver shows; or a bicycle with a basket), its wheels turning with
//! the distance gone. How it moves, how fast and how wide it is to bump is
//! the character's own business (`player::Ride`).

use bevy::prelude::*;

use crate::control::Order;
use crate::parking::{at_home, mount_at, park_bike, park_car, OwnRides, GET_ON};
pub use crate::player::Ride;
use crate::player::{Player, PlayerSet};
use crate::vox::VoxLibrary;

/// The player chose how to go about.
#[derive(Message, Clone, Copy, Debug)]
pub struct RideChosen(pub Ride);

/// The ride drawn under the character.
#[derive(Component)]
struct RideModel;

/// A wheel of the character's car (or bicycle), turning.
#[derive(Component)]
struct RideWheel {
    radius: f32,
}

pub struct RidePlugin;

impl Plugin for RidePlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<RideChosen>()
            .add_systems(Update, (choose, keep_down).chain().after(PlayerSet));
    }
}

/// Where the car sits from its driver: the driver is on the left.
const CAR_FROM_DRIVER: Vec3 = Vec3::new(
    crate::parking::CAR_FROM_DRIVER.x,
    0.0,
    crate::parking::CAR_FROM_DRIVER.y,
);

#[allow(clippy::too_many_arguments)]
fn choose(
    mut commands: Commands,
    library: Res<VoxLibrary>,
    mut orders: MessageReader<Order>,
    mut chosen: MessageReader<RideChosen>,
    mut players: Query<(Entity, &mut Player, &Transform)>,
    models: Query<Entity, With<RideModel>>,
    inside: Res<crate::rooms::Inside>,
    wardrobe: Res<crate::bridge::Wardrobe>,
    (solids, status, mut rides, mut placed, mut said, mut away): (
        Res<crate::city::Solids>,
        Res<crate::bridge::HostStatus>,
        ResMut<OwnRides>,
        MessageWriter<crate::bridge::Placed>,
        MessageWriter<crate::hud::OtherSaid>,
        Option<ResMut<crate::studio::Away>>,
    ),
) {
    let Ok((entity, mut player, transform)) = players.single_mut() else {
        return;
    };
    let here = Vec2::new(transform.translation.x, transform.translation.z);
    let mut want = None;
    for order in orders.read() {
        want = match order {
            Order::Bike => Some(if player.ride == Ride::Bike {
                Ride::Walk
            } else {
                Ride::Bike
            }),
            Order::Car => Some(if player.ride == Ride::Car {
                Ride::Walk
            } else {
                Ride::Car
            }),
            _ => want,
        };
    }
    for choice in chosen.read() {
        want = Some(choice.0);
    }
    // Indoors and in the studio, always on foot.
    if inside.0.is_some() || wardrobe.0 {
        want = (player.ride != Ride::Walk).then_some(Ride::Walk);
    }
    let Some(mut ride) = want else { return };
    if ride == player.ride && !models.is_empty() == (ride != Ride::Walk) {
        return;
    }
    // Getting off: the ride stays where the character is (indoors: by the
    // door it went in by; dressing: where it was in town).
    let in_town = away.as_ref().and_then(|a| a.0);
    let (at, facing) = match in_town {
        Some((was, _)) if wardrobe.0 => (Vec2::new(was.x, was.z), player.facing),
        _ => (here, player.facing),
    };
    if let (Some(room), true) = (
        inside.0.as_ref(),
        player.ride != ride && player.ride != Ride::Walk,
    ) {
        // Gone in by a door: the ride waits by it, out of the way.
        let (car, bike) = at_home(&room.space, &solids);
        let left = if player.ride == Ride::Car { car } else { bike };
        rides.set(player.ride, Some(left));
    } else if player.ride != ride && player.ride != Ride::Walk {
        let left = player.ride;
        match left {
            Ride::Car => {
                let (parked, out) = park_car(at, facing, &solids);
                rides.set(Ride::Car, Some(parked));
                if wardrobe.0 {
                    // Back from the studio, it is beside the car.
                    if let Some(away) = away.as_mut() {
                        if let Some((was, _)) = away.0.as_mut() {
                            *was = Vec3::new(out.x, was.y, out.y);
                        }
                    }
                } else if inside.0.is_none() {
                    placed.write(crate::bridge::Placed { at: out, facing });
                }
            }
            _ => rides.set(Ride::Bike, Some(park_bike(at, facing))),
        }
    }
    // Getting on: only next to it.
    if ride != Ride::Walk && ride != player.ride {
        match rides.get(ride) {
            Some(parked) if parked.at.distance(here) < GET_ON => {
                rides.set(ride, None);
                placed.write(crate::bridge::Placed {
                    at: mount_at(ride, parked),
                    facing: parked.facing,
                });
            }
            far => {
                let it = status.lang.starts_with("it");
                let what = match (ride, it) {
                    (Ride::Bike, true) => "La bici",
                    (Ride::Bike, false) => "The bike",
                    (_, true) => "L'auto",
                    (_, false) => "The car",
                };
                let away = far.map(|p| p.at.distance(here).round() as u32).unwrap_or(0);
                said.write(crate::hud::OtherSaid {
                    text: if it {
                        format!("{what} è a {away} m: guarda la mappa.")
                    } else {
                        format!("{what} is {away} m away: see the map.")
                    },
                    at: transform.translation + Vec3::Y * 2.2,
                });
                ride = Ride::Walk;
            }
        }
    }
    player.ride = ride;
    for model in &models {
        commands.entity(model).despawn();
    }
    let place = |name: &str, at: Vec3| library.place(name, at, 0);
    match ride {
        Ride::Walk => {}
        Ride::Bike => {
            commands.entity(entity).with_children(|rider| {
                rider
                    .spawn((RideModel, Transform::default(), Visibility::default()))
                    .with_children(|bike| {
                        bike.spawn(place("bike_b", Vec3::new(0.0, 0.0, 0.18)));
                    });
            });
        }
        Ride::Car => {
            let shape = crate::traffic::car_shape("car_sport");
            commands.entity(entity).with_children(|driver| {
                driver
                    .spawn((
                        RideModel,
                        Transform::from_translation(CAR_FROM_DRIVER),
                        Visibility::default(),
                    ))
                    .with_children(|car| {
                        car.spawn(place("car_sport", Vec3::ZERO));
                        for z in shape.axles {
                            for x in [-0.775, 0.775] {
                                car.spawn((
                                    RideWheel { radius: 0.325 },
                                    Transform::from_xyz(x, 0.325, z),
                                    Visibility::default(),
                                ))
                                .with_children(|wheel| {
                                    wheel.spawn(place("car_wheel", Vec3::new(0.0, -0.325, 0.0)));
                                });
                            }
                        }
                    });
            });
        }
    }
}

/// The figure is lifted onto the saddle or lowered into the seat; the ride
/// stays on the ground, and its wheels turn.
fn keep_down(
    players: Query<(&Player, &Transform), Without<RideModel>>,
    mut models: Query<&mut Transform, (With<RideModel>, Without<Player>, Without<RideWheel>)>,
    mut wheels: Query<(&RideWheel, &mut Transform), (Without<RideModel>, Without<Player>)>,
) {
    let Ok((player, root)) = players.single() else {
        return;
    };
    for mut model in &mut models {
        model.translation.y = -root.translation.y;
    }
    for (wheel, mut transform) in &mut wheels {
        transform.rotation = Quat::from_rotation_x(-player.travelled / wheel.radius);
    }
}
