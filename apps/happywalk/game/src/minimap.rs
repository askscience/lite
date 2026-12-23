//! `MinimapPlugin`: the map the page draws in a corner (`hw_map`). A few
//! times a second it says what is around the character: the lots by kind,
//! where the character is and which way it looks, where to go next (the
//! office, the scene, the suspects not yet questioned), where home, the
//! office and the character's bike and car are, the way a tap set, and
//! what is going on in town.
//!
//! The lots come from the city's seed alone, so the page gets one letter a
//! lot and draws the streets between them itself.

use bevy::prelude::*;
use serde::Serialize;

use crate::bridge::publish_map;
use crate::city::{CitySeed, PAVED, PITCH};
use crate::events::Happenings;
use crate::gen::{self, LotKind};
use crate::mystery::{Home, Mystery, Office, Phase};
use crate::nav::Route;
use crate::parking::OwnRides;
use crate::player::Player;
use crate::rooms::Inside;

/// How many lots each way the map covers.
pub const REACH: i32 = 7;
/// Seconds between two maps.
const EVERY: f32 = 0.15;

pub struct MinimapPlugin;

impl Plugin for MinimapPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(PostUpdate, publish);
    }
}

#[derive(Serialize, Debug)]
pub struct Map {
    /// Where the character is, and which way it looks (0 looks down `-z`,
    /// turning left is positive).
    pub x: f32,
    pub z: f32,
    pub facing: f32,
    /// The lot in the middle of the map, and how many lots each way.
    pub chunk: [i32; 2],
    pub reach: i32,
    /// Metres from one lot's middle to the next, and a lot's width.
    pub pitch: f32,
    pub paved: f32,
    /// One letter a lot, a row of `x` after another going down `z`:
    /// `H` homes, `S` shops, `P` park, `Q` square, `V` villas, `K` a car
    /// park.
    pub lots: String,
    /// Where to go.
    pub targets: Vec<Target>,
    /// The way being walked after a tap, from the character on.
    pub route: Vec<[f32; 2]>,
    /// What is going on in town.
    pub events: Vec<Spot>,
    /// Indoors there is no map to show.
    pub inside: bool,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Target {
    /// `"office"`, `"scene"`, `"suspect"`, `"home"`, `"bike"` or `"car"`.
    pub kind: &'static str,
    pub x: f32,
    pub z: f32,
    /// A suspect's name; empty for the rest.
    pub label: &'static str,
    /// Where to go next: pointed at from the rim when off the map. The
    /// rest (home, the office during a case, the rides) only show on it.
    pub goal: bool,
}

#[derive(Serialize, Debug)]
pub struct Spot {
    pub kind: &'static str,
    pub x: f32,
    pub z: f32,
}

/// The letter a lot is drawn by.
pub fn letter(kind: LotKind) -> char {
    match kind {
        LotKind::Homes => 'H',
        LotKind::Shops => 'S',
        LotKind::Park => 'P',
        LotKind::Square => 'Q',
        LotKind::Villas => 'V',
        LotKind::Parking => 'K',
        LotKind::Pond => 'W',
    }
}

/// The lots around `middle`, one letter each.
pub fn lots(seed: u64, middle: IVec2, reach: i32) -> String {
    let mut out = String::with_capacity(((reach * 2 + 1) * (reach * 2 + 1)) as usize);
    for z in -reach..=reach {
        for x in -reach..=reach {
            out.push(letter(gen::lot_kind(seed, middle + IVec2::new(x, z))));
        }
    }
    out
}

/// Where the case says to go: the office while no case is open (or once it
/// is over), otherwise the scene until every clue there is found, and the
/// doors of the suspects not yet questioned. The office is always there,
/// a goal or not.
pub fn targets(mystery: &Mystery, office: Option<Vec2>) -> Vec<Target> {
    let mut out = Vec::new();
    let investigating = mystery.phase == Phase::Investigating && mystery.case.is_some();
    if let Some(door) = office {
        out.push(Target {
            kind: "office",
            x: door.x,
            z: door.y,
            label: "",
            goal: !investigating,
        });
    }
    if let (Phase::Investigating, Some(case)) = (mystery.phase, mystery.case.as_ref()) {
        if mystery.found.iter().any(|found| !found) {
            out.push(Target {
                kind: "scene",
                x: mystery.scene.x,
                z: mystery.scene.y,
                label: "",
                goal: true,
            });
        }
        for (s, space) in mystery.spaces.iter().enumerate() {
            if mystery.talked.get(s).copied().unwrap_or(false) {
                continue;
            }
            out.push(Target {
                kind: "suspect",
                x: space.door.x,
                z: space.door.y,
                label: case.suspects.get(s).map(|who| who.name).unwrap_or(""),
                goal: true,
            });
        }
    }
    out
}

/// Home, and the bike and the car where they were left.
pub fn own_places(home: Option<Vec2>, rides: &OwnRides) -> Vec<Target> {
    let mut out = Vec::new();
    let mut add = |kind, at: Vec2| {
        out.push(Target {
            kind,
            x: at.x,
            z: at.y,
            label: "",
            goal: false,
        })
    };
    if let Some(door) = home {
        add("home", door);
    }
    if let Some(bike) = rides.bike {
        add("bike", bike.at);
    }
    if let Some(car) = rides.car {
        add("car", car.at);
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn publish(
    time: Res<Time>,
    seed: Res<CitySeed>,
    mystery: Res<Mystery>,
    office: Res<Office>,
    (home, rides): (Res<Home>, Res<OwnRides>),
    route: Res<Route>,
    happenings: Res<Happenings>,
    inside: Res<Inside>,
    players: Query<(&Transform, &Player)>,
    mut wait: Local<f32>,
    mut lots_of: Local<Option<(u64, IVec2, String)>>,
) {
    *wait -= time.delta_secs();
    if *wait > 0.0 {
        return;
    }
    *wait = EVERY;
    let Ok((transform, player)) = players.single() else {
        return;
    };
    let at = Vec2::new(transform.translation.x, transform.translation.z);
    let middle = gen::chunk_of(at);
    // The lots change only when the character crosses into another one.
    if lots_of
        .as_ref()
        .is_none_or(|(s, m, _)| *s != seed.0 || *m != middle)
    {
        *lots_of = Some((seed.0, middle, lots(seed.0, middle, REACH)));
    }
    let lots = lots_of
        .as_ref()
        .map(|(_, _, l)| l.clone())
        .unwrap_or_default();
    let map = Map {
        x: at.x,
        z: at.y,
        facing: player.facing,
        chunk: [middle.x, middle.y],
        reach: REACH,
        pitch: PITCH,
        paved: PAVED,
        lots,
        targets: own_places(home.0.map(|space| space.door), &rides)
            .into_iter()
            .chain(targets(&mystery, office.0.map(|space| space.door)))
            .collect(),
        route: route.points().map(|p| [p.x, p.y]).collect(),
        events: happenings
            .on
            .iter()
            .map(|(kind, at)| Spot {
                kind: kind.name(),
                x: at.x,
                z: at.y,
            })
            .collect(),
        inside: inside.0.is_some(),
    };
    if let Ok(json) = serde_json::to_string(&map) {
        publish_map(json);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_map_has_a_letter_for_every_lot() {
        let map = lots(2026, IVec2::new(3, -2), REACH);
        let side = (REACH * 2 + 1) as usize;
        assert_eq!(map.chars().count(), side * side);
        assert!(map.chars().all(|c| "HSPQVKW".contains(c)), "{map}");
        // Row by row: the first letter is the lot at the corner.
        let corner = gen::lot_kind(2026, IVec2::new(3 - REACH, -2 - REACH));
        assert_eq!(map.chars().next(), Some(letter(corner)));
    }

    #[test]
    fn with_no_case_the_way_is_to_the_office() {
        let mystery = Mystery::default();
        let office = Vec2::new(5.0, -3.0);
        assert_eq!(
            targets(&mystery, Some(office)),
            vec![Target {
                kind: "office",
                x: 5.0,
                z: -3.0,
                label: "",
                goal: true,
            }]
        );
        assert!(targets(&mystery, None).is_empty());
    }
}
