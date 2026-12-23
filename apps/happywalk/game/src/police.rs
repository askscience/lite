//! `PolicePlugin`: while a case is open, a police car is parked at the
//! scene, beacons flashing, and an officer stands by it. Go up to the
//! officer to talk: they tell what was found there and give a lead (a
//! neighbour who saw something, an alibi worth checking), never the
//! answer. The car and the officer are there only while the character is
//! near the scene and outdoors.

use bevy::prelude::*;

use crate::case::{Case, Clue};
use crate::city::{CitySeed, Solids};
use crate::figure::Look;
use crate::gen::{self, SolidKind, PAVED};
use crate::movers::{Mover, Movers};
use crate::mystery::{pavement_spot, spawn_person, Mystery, MysterySet, Phase};
use crate::player::Player;
use crate::rooms::Inside;
use crate::traffic::{self, BeaconLook};
use crate::vox::VoxLibrary;

/// Within this many metres of the scene, the police are there.
const SHOWN_WITHIN: f32 = 80.0;
/// How far into the street the car's middle is from the kerb: two wheels
/// up on the pavement, clear of the lamps and the wares, the rest in the
/// lane (the traffic swerves round it, `traffic.rs`).
pub const OFF_KERB: f32 = 0.4;
/// Half a police car's length, and a little room round it.
const CAR_HALF: Vec2 = Vec2::new(0.9, 1.8);

/// The officer at the scene.
#[derive(Component)]
pub struct Officer;

/// The car parked at the scene.
#[derive(Component)]
struct PoliceCar;

/// Where the police stand at a scene.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Patrol {
    /// The car's middle, and which way it looks (0 down `-z`).
    pub car: Vec2,
    pub facing: f32,
    /// Its half size along `x` and `z`.
    pub half: Vec2,
    /// Where the officer stands, and which way they look.
    pub officer: Vec2,
    pub officer_facing: f32,
}

/// Where the police park at a scene: by the nearest kerb, along it, two
/// wheels on the pavement, clear of lamps, trees and wares and of the
/// clue's marker.
pub fn patrol_spot(solids: &Solids, scene: Vec2, marker: Vec2) -> Option<Patrol> {
    let lot = gen::centre(gen::chunk_of(scene));
    let off = scene - lot;
    // `across` points from the middle of the lot to the kerb; `along` runs
    // with the kerb.
    let across = if off.x.abs() > off.y.abs() {
        Vec2::new(off.x.signum(), 0.0)
    } else {
        Vec2::new(0.0, if off.y == 0.0 { 1.0 } else { off.y.signum() })
    };
    let along = across.perp();
    let line = lot + across * (PAVED / 2.0 + OFF_KERB);
    let scene_along = (scene - lot).dot(along);
    for step in [4.5, -4.5, 6.0, -6.0, 3.0, -3.0, 7.5, -7.5, 1.5, -1.5, 0.0] {
        let t = scene_along + step;
        // Not round the corner into the street.
        if t.abs() + CAR_HALF.y + 0.3 > PAVED / 2.0 {
            continue;
        }
        let car = line + along * t;
        let clear = [-1.35, -0.45, 0.45, 1.35]
            .iter()
            .all(|s| solids.hit(car + along * *s, CAR_HALF.x + 0.05).is_none());
        if !clear {
            continue;
        }
        let half = if along.x != 0.0 {
            Vec2::new(CAR_HALF.y, CAR_HALF.x)
        } else {
            CAR_HALF
        };
        // The marker stays in sight, with room to reach it.
        let gap = ((marker - car).abs() - half).max_element();
        if gap < 0.8 {
            continue;
        }
        // The officer: on the pavement beside the car, at its end nearer
        // the scene, turned towards it.
        let end = if step > 0.0 { -1.0 } else { 1.0 };
        let Some(officer) = [
            (1.2, 1.2),
            (0.35, 2.6),
            (1.2, 0.0),
            (2.0, 1.2),
            (0.35, -2.6),
            (1.2, -1.2),
        ]
        .iter()
        .map(|(a, b)| car - across * (OFF_KERB + *a) + along * end * *b)
        .find(|p| solids.hit(*p, 0.3).is_none()) else {
            continue;
        };
        let look = marker - officer;
        // The car faces the way traffic goes on its side of the street:
        // keeping right, the kerb on its right is `along`.
        let ahead = along;
        return Some(Patrol {
            car,
            facing: (-ahead.x).atan2(-ahead.y),
            half,
            officer,
            officer_facing: (-look.x).atan2(-look.y),
        });
    }
    None
}

/// The officer of a case's scene.
pub fn officer_name(number: u32) -> &'static str {
    const NAMES: [&str; 8] = [
        "Greta Bruni",
        "Ottavio Sala",
        "Nina Ferro",
        "Rocco Lupi",
        "Ilaria Neri",
        "Saverio Gallo",
        "Tea Marini",
        "Bruno Conti",
    ];
    NAMES[(number as usize * 5 + 3) % NAMES.len()]
}

/// An officer in uniform: blue cap and jacket, dark trousers.
pub fn officer_look(seed: u64, number: u32) -> Look {
    let mut look = Look::random(seed ^ 0x9011_CE00 ^ (number as u64).wrapping_mul(0x2545_F491));
    look.hat = 3;
    look.hat_colour = 4;
    look.top = 2;
    look.top_colour = 4;
    look.accent = 10;
    look.scarf = 0;
    look.bottom = 0;
    look.bottom_colour = 11;
    look.shoes = 11;
    look.backpack = 0;
    look
}

/// The lead the officer gives.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lead {
    /// A suspect was about and may have seen the culprit.
    Witness(usize),
    /// `of` says they were with `by`: ask `by`.
    Alibi { of: usize, by: usize },
    /// Nothing more: look at what each suspect carries.
    Traces,
}

pub fn lead(case: &Case) -> Lead {
    let witness = case.clues.iter().find_map(|c| match c {
        Clue::Sighting { by: Some(b), .. } => Some(*b),
        _ => None,
    });
    let alibi = case.clues.iter().find_map(|c| match c {
        Clue::AlibiCheck { of, by } => Some(Lead::Alibi { of: *of, by: *by }),
        _ => None,
    });
    witness.map(Lead::Witness).or(alibi).unwrap_or(Lead::Traces)
}

/// The trace found at the scene, if the case has one.
fn trace(case: &Case) -> Option<crate::case::Trace> {
    case.clues.iter().find_map(|c| match c {
        Clue::Trace(t) => Some(*t),
        _ => None,
    })
}

/// Who the officer is, for the model.
pub fn officer_persona(case: &Case, city: &str, lang: &str) -> String {
    let town = if city.is_empty() {
        "a small pastel town"
    } else {
        city
    };
    let found = trace(case)
        .map(|t| {
            format!(
                "At the scene you found {}: whoever did it must carry it. ",
                t.at_scene()
            )
        })
        .unwrap_or_default();
    let lead = match lead(case) {
        Lead::Witness(b) => format!(
            "Your lead: {} was about when it happened and may have seen the culprit; the detective should ask them what they saw.",
            case.suspects[b].name
        ),
        Lead::Alibi { of, by } => format!(
            "Your lead: {} says they were with {} when it happened; the detective should ask {} whether that is true.",
            case.suspects[of].name, case.suspects[by].name, case.suspects[by].name
        ),
        Lead::Traces => {
            "Your lead: the detective should look at what each suspect carries on them.".to_string()
        }
    };
    format!(
        "You are {name}, a police officer of {town} in a funny detective game, friendly, a little pompous and fond of procedure. \
         You are guarding the scene of this: {what}. The detective's assistant comes to ask you about it. {found}{lead} \
         You do not know who did it, and you never invent other clues (objects, smells, sounds, people seen). Answer in character, \
         in a few short sentences, as in a real conversation, in {lang}. Never mention being a game character.",
        name = officer_name(case.number),
        what = case.crime.what,
    )
}

/// What the notebook writes down once the officer has spoken.
pub fn officer_notes(case: &Case, lang: &str) -> Vec<String> {
    let it = lang.starts_with("it");
    let name = officer_name(case.number);
    let mut out = Vec::new();
    out.push(match lead(case) {
        Lead::Witness(b) if it => format!(
            "Agente {name}: {} era lì vicino, forse ha visto il colpevole",
            case.suspects[b].name
        ),
        Lead::Witness(b) => format!(
            "Officer {name}: {} was about and may have seen the culprit",
            case.suspects[b].name
        ),
        Lead::Alibi { of, by } if it => format!(
            "Agente {name}: {} dice di essere stato con {}, chiedilo a {}",
            case.suspects[of].name, case.suspects[by].name, case.suspects[by].name
        ),
        Lead::Alibi { of, by } => format!(
            "Officer {name}: {} says they were with {}; ask {}",
            case.suspects[of].name, case.suspects[by].name, case.suspects[by].name
        ),
        Lead::Traces if it => format!("Agente {name}: guarda cosa hanno addosso gli indiziati"),
        Lead::Traces => format!("Officer {name}: look at what the suspects carry"),
    });
    out
}

/// The money a solved case of a level brings.
pub fn reward(level: u32) -> u32 {
    40 + 20 * level
}

pub struct PolicePlugin;

impl Plugin for PolicePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, stand_by.after(MysterySet));
    }
}

/// The police turn up at the scene when the character is near, and leave
/// when it goes, goes indoors, or the case is over.
#[allow(clippy::too_many_arguments)]
fn stand_by(
    mut commands: Commands,
    seed: Res<CitySeed>,
    mystery: Res<Mystery>,
    inside: Res<Inside>,
    solids: Res<Solids>,
    library: Res<VoxLibrary>,
    beacon_look: Option<Res<BeaconLook>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut movers: ResMut<Movers>,
    players: Query<&Transform, With<Player>>,
    police: Query<Entity, Or<(With<PoliceCar>, With<Officer>)>>,
    mut here: Local<Option<(u32, Patrol)>>,
) {
    let Ok(player) = players.single() else { return };
    let at = Vec2::new(player.translation.x, player.translation.z);
    let case = mystery
        .case
        .as_ref()
        .filter(|_| mystery.phase == Phase::Investigating)
        .filter(|_| inside.0.is_none() && at.distance(mystery.scene) < SHOWN_WITHIN)
        .map(|case| case.number);
    if here.map(|(number, _)| number) != case {
        for entity in &police {
            commands.entity(entity).despawn();
        }
        *here = None;
        if let Some(number) = case {
            let marker = pavement_spot(&solids, mystery.scene);
            if let Some(patrol) = patrol_spot(&solids, mystery.scene, marker) {
                let car = traffic::parked_car(
                    &mut commands,
                    &library,
                    &mut meshes,
                    beacon_look.as_deref(),
                    "car_police",
                    patrol.car,
                    patrol.facing,
                );
                commands.entity(car).insert(PoliceCar);
                let officer = spawn_person(
                    &mut commands,
                    &mut meshes,
                    &library,
                    &officer_look(seed.0, number),
                    patrol.officer,
                    patrol.officer_facing,
                );
                commands.entity(officer).insert(Officer);
                *here = Some((number, patrol));
            }
        }
    }
    movers.parked.clear();
    if let Some((_, patrol)) = *here {
        movers.parked.push(Mover {
            at: patrol.car,
            half: patrol.half,
            kind: SolidKind::Car,
            model: "car_police",
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::case::case;
    use crate::city::seed_for;
    use crate::gen::PITCH;

    #[test]
    fn the_police_park_on_the_pavement_clear_of_everything() {
        let seed = seed_for("Pastel Town");
        let solids = Solids::new(seed);
        let mut found = 0;
        for number in 0..24 {
            let case = case(seed, number, 1 + number % 4);
            let near = Vec2::new(number as f32 * 31.0, number as f32 * -17.0);
            let Some(place) = gen::nearest_place(seed, near, case.crime.at, 6) else {
                continue;
            };
            let marker = pavement_spot(&solids, place.at);
            let Some(patrol) = patrol_spot(&solids, place.at, marker) else {
                continue;
            };
            found += 1;
            // By the kerb, two wheels on the pavement, the rest in the
            // lane: not in the other half of the street.
            let lot = gen::centre(gen::chunk_of(place.at));
            let off = (patrol.car - lot).abs();
            let (near, far) = if patrol.half.x < patrol.half.y {
                (off.x - patrol.half.x, off.x + patrol.half.x)
            } else {
                (off.y - patrol.half.y, off.y + patrol.half.y)
            };
            assert!(
                near < PAVED / 2.0 && far < PITCH / 2.0,
                "case {number}: {patrol:?}"
            );
            // Nothing under it, and the marker not covered.
            assert!(solids.hit(patrol.car, 0.85).is_none());
            assert!(solids.hit(patrol.officer, 0.3).is_none());
            assert!(((marker - patrol.car).abs() - patrol.half).max_element() >= 0.8);
            // The officer is a few steps from the car, on the pavement.
            assert!(patrol.officer.distance(patrol.car) < 3.0);
            let o = (patrol.officer - gen::centre(gen::chunk_of(patrol.officer))).abs();
            assert!(o.max_element() < PAVED / 2.0, "case {number}");
        }
        assert!(found >= 22, "only {found} scenes had room for the police");
    }

    #[test]
    fn the_officer_gives_a_lead_not_the_answer() {
        let seed = seed_for("Pastel Town");
        for number in 0..20 {
            let case = case(seed, number, 1 + number % 6);
            let persona = officer_persona(&case, "", "Italian");
            let notes = officer_notes(&case, "it").join(" ");
            match lead(&case) {
                Lead::Witness(b) => {
                    assert_ne!(b, case.culprit);
                    assert!(notes.contains(case.suspects[b].name));
                }
                Lead::Alibi { by, .. } => assert!(notes.contains(case.suspects[by].name)),
                Lead::Traces => assert!(notes.contains("addosso")),
            }
            assert!(!persona.contains("did it:"), "{persona}");
            assert!(persona.contains(officer_name(number)));
        }
    }

    #[test]
    fn harder_cases_pay_more() {
        assert!(reward(1) < reward(4));
        assert_eq!(reward(1), 60);
    }

    #[test]
    fn an_officer_is_in_uniform() {
        for number in 0..5 {
            let look = officer_look(7, number);
            assert_eq!((look.top, look.top_colour, look.hat), (2, 4, 3));
            assert_eq!(look, look.checked());
        }
    }
}
